mod settings;
mod canvas;
mod chat;
mod video_clip;
mod collection;
mod play_count;
mod app_data;
#[cfg(debug_assertions)]
mod demo;
mod drawing;
mod sign_in;
mod graphql;
mod language;
mod images;
mod gamepad;
mod memory;
mod playlist;
mod proto;
mod wrapped;
mod output;
mod social;
mod spotify;
mod screens;
mod crossfade;
mod preview;

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use sdl2::sys;

use settings::Settings;
use app_data::AppData;
use drawing::{HEIGHT, WIDTH, Painter};
use images::Images;
use gamepad::Gamepad;
use spotify::State;
use screens::{Interface, Pace, Key};

/// Idle, the screen only checks whether something changed.
const IDLE: Duration = Duration::from_millis(200);
/// Only the song moving: 30 frames are enough and leave CPU for audio.
const CALM: Duration = Duration::from_millis(33);
/// Things changing place, or a TV that draws with room to spare.
const LIVELY: Duration = Duration::from_millis(16);
const SLACK_MS: f32 = 5.0;
/// How often the log reports how the frames are doing.
const COUNT_FRAMES: Duration = Duration::from_secs(60);

/// Where the scancode is in SDL_KeyboardEvent. webOS's SDL (build.rs turns `webos` on) has one more field, inputSource,
/// before the state; Android's on 32-bit ARM doesn't.
const SCANCODE: usize = if cfg!(webos) { 20 } else { 16 };
const REPEATED: usize = SCANCODE - 3;

enum SignIn {
    Leave,
    /// the key and whether it's a repeat from holding it
    Key(Key, bool),
    OkReleased,
    /// position in the window and whether it clicked
    Pointer(i32, i32, bool),
    /// Android threw the textures away while the app was hidden
    Recreate,
}

/// SDL scancode (webOS's includes the remote's) → app key.
fn translate(code: i32) -> Option<Key> {
    use sdl2::keyboard::Scancode as S;
    Some(match code {
        // Back on the webOS remote, Esc on a PC, AC_BACK on Android TV and the like
        482 | 41 | 270 => Key::Back,
        // Menu on Android and on the keyboard, yellow button on the LG
        488 => Key::Menu,
        c if c == S::Menu as i32 || c == S::Application as i32 => Key::Menu,
        c if c == S::Up as i32 => Key::Up,
        c if c == S::Down as i32 => Key::Down,
        c if c == S::Left as i32 => Key::Left,
        c if c == S::Right as i32 => Key::Right,
        c if c == S::Return as i32 || c == S::KpEnter as i32 || c == S::Select as i32 => Key::Ok,
        // on the LG remote play and pause are separate buttons; elsewhere it's a single one
        c if c == S::AudioPlay as i32 => if cfg!(webos) { Key::Play } else { Key::PlayPause },
        c if c == S::Pause as i32 || c == S::AudioStop as i32 => Key::PauseOnly,
        c if c == S::AudioNext as i32 || c == 286 => Key::NextTrack,
        c if c == S::AudioPrev as i32 || c == 285 => Key::Previous,
        c if c == S::Backspace as i32 => Key::Erase,
        c if c == S::Space as i32 => Key::Lyrics(' '),
        c @ 4..=29 => Key::Lyrics((b'a' + (c - 4) as u8) as char),
        39 => Key::Lyrics('0'),
        c @ 30..=38 => Key::Lyrics((b'1' + (c - 30) as u8) as char),
        _ => return None,
    })
}

/// Reads the raw event: the LG remote's keys don't exist in rust-sdl2's enum and would arrive as None.
fn next_entry(gamepad: &mut Gamepad) -> Option<SignIn> {
    #[repr(C, align(8))]
    struct RawEvent([u8; 128]);
    let mut raw = RawEvent([0; 128]);
    // SAFETY: SDL_Event has 56 bytes; the buffer is bigger and aligned
    while unsafe { sys::SDL_PollEvent(raw.0.as_mut_ptr().cast()) } != 0 {
        let field = |i: usize| u32::from_ne_bytes(raw.0[i..i + 4].try_into().unwrap());
        match field(0) {
            0x100 => return Some(SignIn::Leave),
            0x300 => {
                let code = field(SCANCODE) as i32;
                match translate(code) {
                    // holding only repeats what moves; Back counts once per press
                    Some(Key::Back | Key::Menu | Key::PlayPause) if raw.0[REPEATED] != 0 => {}
                    Some(key) => return Some(SignIn::Key(key, raw.0[REPEATED] != 0)),
                    None => log::info!("unused key: {code}"),
                }
            }
            0x301 if translate(field(SCANCODE) as i32) == Some(Key::Ok) => return Some(SignIn::OkReleased),
            // SDL_MOUSEBUTTONUP: the Magic Remote's OK with the pointer on screen
            0x402 => return Some(SignIn::OkReleased),
            // SDL_RENDER_DEVICE_RESET
            0x2001 => return Some(SignIn::Recreate),
            // SDL_MOUSEMOTION and SDL_MOUSEBUTTONDOWN have x and y in the same place
            kind @ (0x400 | 0x401) => return Some(SignIn::Pointer(field(20) as i32, field(24) as i32, kind == 0x401)),
            // SDL_MOUSEWHEEL: the Magic Remote's wheel
            0x403 => {
                let y = field(20) as i32;
                if y != 0 {
                    return Some(SignIn::Key(if y > 0 { Key::Up } else { Key::Down }, false));
                }
            }
            // SDL_CONTROLLERAXISMOTION
            0x650 => {
                let value = i32::from(i16::from_ne_bytes([raw.0[16], raw.0[17]]));
                if let Some(key) = gamepad.stick(usize::from(raw.0[12]), value, Instant::now()) {
                    return Some(SignIn::Key(key, false));
                }
            }
            // SDL_CONTROLLERBUTTONDOWN and UP
            kind @ (0x651 | 0x652) => match (gamepad::button(raw.0[12]), kind) {
                (Some(key), 0x651) => {
                    gamepad.was_pressed(key, Instant::now());
                    return Some(SignIn::Key(key, false));
                }
                (Some(Key::Ok), _) => return Some(SignIn::OkReleased),
                (Some(key), _) => gamepad.released(key),
                _ => {}
            },
            // SDL_CONTROLLERDEVICEADDED: only sends buttons once opened; SDL closes it by itself at the end
            // SAFETY: the index came from SDL itself
            0x653 => drop(unsafe { sys::SDL_GameControllerOpen(field(8) as i32) }),
            _ => {}
        }
    }
    gamepad.due_repeat(Instant::now()).map(|key| SignIn::Key(key, true))
}

/// There is no terminal to look at on a TV: the log goes to a file. The app's folder is usually read-only, then it falls back to /tmp.
fn start_log() {
    // librespot writes the account name at info level
    let filter = env_logger::Env::default().default_filter_or("warn,materialfy_tv=info,librespot_playback=info");
    let mut log = env_logger::Builder::from_env(filter);
    let house = std::env::var_os("HOME").unwrap_or_default();
    let mut folders = if cfg!(webos) { vec![house.into(), "/tmp".into()] } else { Vec::new() };
    if cfg!(target_os = "android") {
        folders.extend(spotify::writable_folder());
    }
    let open_card = |folder: &std::path::PathBuf| {
        let file = folder.join("materialfy-tv.log");
        // if the TV closed the app, the reason is in the previous one
        let _ = std::fs::rename(&file, folder.join("materialfy-tv.previous.log"));
        std::fs::File::create(file).ok()
    };
    if let Some(file) = folders.iter().find_map(open_card) {
        log.target(env_logger::Target::Pipe(Box::new(file)));
    }
    let _ = log.try_init();
}

/// The whole app; returns when it closes. false: closed with an error (it's in the log).
pub fn start_app() -> bool {
    memory::prepare();
    start_log();
    std::panic::set_hook(Box::new(|spot| log::error!("{spot}")));
    let end = run_loop();
    if let Err(e) = &end {
        log::error!("{e:#}");
    }
    end.is_ok()
}

/// On Android SDLActivity is what starts, loads libmain.so and calls this.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn SDL_main(_count: std::ffi::c_int, _args: *mut *mut std::ffi::c_char) -> std::ffi::c_int {
    let closed_well = start_app();
    // Android reuses the process, and librespot's statics can't take a second start
    std::process::exit(i32::from(!closed_well))
}

/// How long drawing takes, to pick the pace and report in the log.
struct Frames {
    media_ms: f32,
    worst_ms: f32,
    late: u32,
    total: u32,
    since: Instant,
}

impl Frames {
    fn note(&mut self, spent: Duration) {
        let ms = spent.as_secs_f32() * 1000.0;
        self.media_ms += (ms - self.media_ms) * 0.05;
        self.worst_ms = self.worst_ms.max(ms);
        self.late += u32::from(spent > CALM);
        self.total += 1;
        if self.since.elapsed() > COUNT_FRAMES {
            log::info!("frames: {} in 1 min, average {:.1} ms, worst {:.0} ms, {} above 33 ms; {}", self.total, self.media_ms, self.worst_ms, self.late, memory::summary());
            *self = Self { media_ms: self.media_ms, ..Self::new_value() };
        }
    }

    fn new_value() -> Self {
        Self { media_ms: 10.0, worst_ms: 0.0, late: 0, total: 0, since: Instant::now() }
    }
}

/// MATERIALFY_TV_SIZE=1280x720: a window of another size, to check the screens on a PC.
fn asked_size() -> Option<(u32, u32)> {
    let request = std::env::var("MATERIALFY_TV_SIZE").ok()?;
    let (width, height) = request.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn run_loop() -> Result<()> {
    // without this the TV closes the app on Back before we know about it
    sdl2::hint::set("SDL_WEBOS_ACCESS_POLICY_KEYS_BACK", "true");
    sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "1");
    // otherwise Android TV's remote arrives twice, as a key and as a gamepad
    sdl2::hint::set("SDL_TV_REMOTE_AS_JOYSTICK", "0");
    let sdl = sdl2::init().map_err(|e| anyhow!(e))?;
    let _audio = sdl.audio().map_err(|e| anyhow!(e))?;
    let video = sdl.video().map_err(|e| anyhow!(e))?;
    // on the LG the remote itself can show up as a gamepad
    let _gamepads = if cfg!(webos) { None } else { sdl.game_controller().inspect_err(|e| log::warn!("no gamepad: {e}")).ok() };
    // the TV's screen saver still applies: a cover sitting still for hours burns an OLED
    video.enable_screen_saver();
    let (width, height) = asked_size().unwrap_or((WIDTH as u32, HEIGHT as u32));
    let mut window = video.window(spotify::NAME, width, height);
    if !cfg!(debug_assertions) {
        window.fullscreen_desktop();
    }
    let screen = window.build()?.into_canvas().present_vsync().build()?;
    let info = screen.info();
    log::info!("screen {:?}, {} (textures up to {}px)", screen.output_size(), info.name, info.max_texture_width);
    let mut painter = Painter::new_value(screen)?;

    let state = Arc::new(Mutex::new(State::default()));
    let app_data = Arc::new(Mutex::new(AppData::default()));
    let (tx, commands) = tokio::sync::mpsc::unbounded_channel();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).max_blocking_threads(4).enable_all().build()?;
    let mut images = Images::new(rt.handle().clone(), app_data::http_client()?);
    let folder = spotify::writable_folder();
    let settings = Settings::load_from(folder.as_deref());
    let clock = output::Clock::default();
    clock.fit_rows(&settings);
    let mut interface = Interface::new(tx, state.clone(), app_data.clone(), clock.clone(), folder.clone(), settings.clone());
    #[cfg(debug_assertions)]
    let set_pace = std::env::var("MATERIALFY_TV_DEMO").is_ok_and(|d| d == "play");
    #[cfg(debug_assertions)]
    if set_pace {
        demo::play_with(&mut interface, &state, &app_data);
    } else if ["MATERIALFY_TV_DEMO", "MATERIALFY_TV_FILME"].iter().any(|v| std::env::var_os(v).is_some()) {
        return demo::run_loop(&mut painter, &mut images, &mut interface, &state, &app_data);
    }
    let (close, closed) = tokio::sync::oneshot::channel();
    let session = rt.spawn({
        let state = state.clone();
        async move {
            #[cfg(debug_assertions)]
            if set_pace {
                return drop(closed.await);
            }
            if let Err(e) = spotify::run_loop(folder, settings, state.clone(), app_data, clock, commands, closed).await {
                log::error!("{e:#}");
                state.lock().unwrap().notice_text = "Something went wrong. Close and reopen the app".into();
            }
        }
    });

    let mut before = Instant::now();
    let mut frames = Frames::new_value();
    let mut held = 0;
    let mut gamepad = Gamepad::default();
    // the TV also asks to close when short on memory: then the music comes back by itself
    let mut person_closed = false;
    let mut hidden = false;
    let mut watcher = memory::Watcher::new_value();
    'app: loop {
        let frame = Instant::now();
        let mut touched = false;
        while let Some(sign_in) = next_entry(&mut gamepad) {
            touched = true;
            match sign_in {
                SignIn::Leave => break 'app,
                SignIn::Key(key, due_repeat) => {
                    held = if due_repeat { held + 1 } else { 0 };
                    let close = if key == Key::Ok { interface.press_ok(due_repeat) } else { interface.hold_arrow(key, held) };
                    if close {
                        person_closed = true;
                        break 'app;
                    }
                }
                SignIn::OkReleased => {
                    if interface.release_ok() {
                        person_closed = true;
                        break 'app;
                    }
                }
                SignIn::Pointer(x, y, click) => {
                    let (x, y) = painter.pointed(x, y);
                    if interface.point_at(x, y, click) {
                        person_closed = true;
                        break 'app;
                    }
                }
                SignIn::Recreate => {
                    painter.forget();
                    images.forget();
                    interface.forget_textures();
                }
            }
        }
        // with the video on top nobody sees this app: it pauses, frees the memory the video needs and stays on its last picture.
        // A key that gets here means the window is gone without telling.
        if touched {
            video_clip::OPEN.store(false, Relaxed);
        }
        if hidden != video_clip::OPEN.load(Relaxed) {
            hidden = !hidden;
            log::info!("video {}: {}", if hidden { "open" } else { "closed" }, memory::summary());
            if hidden {
                interface.yield_priority();
                interface.drop_canvas();
                images.drop_off_screen();
                memory::give_back();
            } else {
                interface.resume();
            }
        }
        if hidden {
            if video_clip::HAS_PICTURE.load(Relaxed) {
                painter.vanish();
            }
            // SAFETY: a null pointer is accepted and leaves the event in the queue
            unsafe { sys::SDL_WaitEventTimeout(std::ptr::null_mut(), 100) };
            continue;
        }
        let dt = before.elapsed().as_secs_f32().min(0.1);
        before = frame;
        if watcher.was_pressed() {
            log::warn!("low memory, dropping covers and video: {}", memory::summary());
            images.drop_off_screen();
            interface.drop_canvas();
            memory::give_back();
        }
        let arrived = images.rx(painter.creator())?;
        let mut pace = interface.draw_frame(&mut painter, &mut images, dt)?;
        if arrived || touched || gamepad.holding() {
            pace = Pace::Lively;
        }
        frames.note(frame.elapsed());
        painter.screen.present();
        let interval = match pace {
            Pace::Idle => IDLE,
            Pace::Calm if frames.media_ms > SLACK_MS => CALM,
            _ => LIVELY,
        };
        // waits but wakes up on every key, otherwise the remote feels slow with an idle screen
        while frame.elapsed() < interval {
            // SAFETY: a null pointer is accepted and leaves the event in the queue
            let remaining = (interval - frame.elapsed().min(interval)).as_millis() as i32;
            if unsafe { sys::SDL_WaitEventTimeout(std::ptr::null_mut(), remaining.max(1)) } != 0 {
                break;
            }
        }
    }
    // without the interface the command channel closes, and the session says goodbye to Spotify
    drop(interface);
    let _ = close.send(());
    let _ = rt.block_on(async { tokio::time::timeout(Duration::from_secs(5), session).await });
    if person_closed {
        spotify::forget_resume();
    }
    rt.shutdown_timeout(Duration::from_secs(1));
    Ok(())
}
