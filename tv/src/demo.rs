//! Screens with fake data, debug build only.
//! MATERIALFY_TV_DEMO=home,playing… (or `all`) takes pictures; MATERIALFY_TV_FILM=browse,lyrics… records with ffmpeg.
//! MATERIALFY_TV_DEMO=play doesn't take pictures: it lets you use it.
//! MATERIALFY_TV_PHOTO is the folder with the covers 0.jpg to 5.jpg and the results; MATERIALFY_TV_SETTING="size=115,theme=green" changes settings.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use sdl2::pixels::PixelFormatEnum;

use crate::settings::Settings;
use crate::app_data::{ArtistPage, Load, Card, AppData, RowStyle, Lyrics, Section, Verse};
use crate::drawing::{Painter, icon};
use crate::images::Images;
use crate::social::{Friend, sample_jam};
use crate::spotify::{Device, State, Queued};
use crate::screens::{Interface, Key};

const TITLES: [(&str, &str); 9] = [
    ("Discover Weekly", "Made for you every Monday"),
    ("Evidências", "Chitãozinho & Xororó"),
    ("Country roots for the morning coffee", "Tião Carreiro, Almir Sater and more"),
    ("Группа крови", "Кино"),
    ("夜に駆ける", "YOASOBI"),
    ("Construção", "Chico Buarque"),
    ("MPB Mix", "Djavan, Marisa Monte, Gilberto Gil"),
    ("Release Radar", "New music from artists you follow"),
    ("Tempo Perdido", "Legião Urbana"),
];

const SCENES: &str = "sign-in,connecting,home,radio,shortcut,row,mini,hint,menu,options,lists,search,recents,result,nothing-found,library,filter,list,row-more,podcast,\
artist,albums,playing,canvas,smart,verse,cover-only,opening,by-line,progress,queue,queue-more,sleep,rest,remote,devices,no-lyrics,lyrics-failed,rest-no-lyrics,paused,nothing-playing,sleeping,sleeping-queue,rest-paused,settings,lyrics-setting,choice,friends,friends-empty,friends-error,conversas,conversa,wrapped,wrapped-list,wrapped-cover,wrapped-panel,wrapped-facts,wrapped-year,jam,folder,new-playlist,account,account-top,account-sign-out,loading,error,empty,offline,offline-later,close";

fn cards(kind: &str, how_many: usize, covers: &str) -> Vec<Card> {
    (0..how_many)
        .map(|i| {
            let (title, subtitle) = TITLES[i % TITLES.len()];
            let subtitle = if kind == "artist" { "Artist" } else { subtitle };
            Card {
                uri: format!("spotify:{kind}:{i}"),
                title: title.into(),
                subtitle: subtitle.into(),
                cover: format!("file://{covers}/{}.jpg", i % 6),
                duration_ms: 180_000 + i as u32 * 7_300,
                album_uri: if kind == "track" { "spotify:album:1".into() } else { String::new() },
                artist_uri: if kind == "track" { "spotify:artist:1".into() } else { String::new() },
                owner_name: if kind == "playlist" && i % 2 == 0 && i > 0 { "me".into() } else { String::new() },
                stopped_ms: if kind == "episode" && i == 1 { 90_000 } else { 0 },
                heard: kind == "episode" && i == 2,
                ..Default::default()
            }
        })
        .collect()
}

fn lyrics(by_word: bool) -> Lyrics {
    let verses = ["The living room went dark", "and the sound stayed lit", "nobody leaves the couch", "while the night goes by", "", "a neighbor sings along", "the windows are wide open", "and this line is long on purpose to show how it wraps into two of them"];
    let verses = verses.iter().enumerate().map(|(i, text)| {
        let start_ms = i as u32 * 4000;
        let count = text.split(' ').count() as u32;
        let words = text.split(' ').enumerate().filter(|(_, p)| !p.is_empty());
        let words = words.map(|(j, p)| (start_ms + j as u32 * 3400 / count, start_ms + (j as u32 + 1) * 3400 / count, format!("{p} ")));
        Verse { start_ms, end_ms: start_ms + 3600, text: (*text).into(), words: words.collect() }
    });
    Lyrics { verses: verses.collect(), synced: true, by_word, source: "Spotify".into() }
}

/// MATERIALFY_TV_CANVAS=video.mp4 puts a video behind the Now Playing screen.
fn test_canvas() -> Vec<(String, Load<Vec<u8>>)> {
    let mp4 = std::env::var("MATERIALFY_TV_CANVAS").ok().and_then(|file| std::fs::read(file).ok()).unwrap_or_default();
    vec![("spotify:track:1".into(), Load::Loaded(Arc::new(mp4)))]
}

fn full(covers: &str) -> AppData {
    let section = |title: &str, kind: &str| Section { title: title.into(), cards: cards(kind, 12, covers), ..Default::default() };
    let block = |title: &str, style, kind: &str, how_many| Section { title: title.into(), style, cards: cards(kind, how_many, covers) };
    let ready = |kind: &str, how_many| Load::Loaded(Arc::new(cards(kind, how_many, covers)));
    let mut library = cards("playlist", 20, covers);
    library.extend(cards("album", 6, covers));
    library.insert(2, Card { uri: FOLDER.into(), title: "Viagens".into(), subtitle: "Folder".into(), ..Default::default() });
    library.insert(0, Card { uri: "spotify:user:me:collection".into(), title: "Liked songs".into(), subtitle: "Everything you liked".into(), count: 1284, ..Default::default() });
    let chats = crate::chat::samples(|i| format!("file://{covers}/{i}.jpg"));
    AppData {
        home: Load::Loaded(Arc::new(vec![
            block("Your top songs", RowStyle::Radio, "track", 6),
            block("Your artists", RowStyle::Radio, "artist", 6),
            block("Albums and playlists", RowStyle::Radio, "album", 6),
            Section { cards: library[..4].to_vec(), ..block("Quick access", RowStyle::Shortcut, "playlist", 0) },
            block("Quick access", RowStyle::Shortcut, "album", 4),
            section("Made for you", "playlist"), section("Recently played", "album"), section("Your artists", "artist")])),
        library: Load::Loaded(Arc::new(library)),
        search: ("a".into(), Load::Loaded(Arc::new(vec![section("Songs", "track"), section("Artists", "artist")]))),
        tracks: ("spotify:playlist:0".into(), ready("track", 30)),
        lyrics: ("1".into(), Load::Loaded(Arc::new(lyrics(true)))),
        artist: (
            "spotify:artist:1".into(),
            Load::Loaded(Arc::new(ArtistPage { photo: String::new(), listeners: 6_482_913, albums: cards("album", 11, covers), singles: cards("album", 5, covers), similar: cards("artist", 9, covers) })),
        ),
        saved_items: [("spotify:track:1".to_owned(), true), ("spotify:artist:1".into(), true)].into(),
        current: ("spotify:track:1".into(), Load::Loaded(Arc::new(cards("track", 2, covers).remove(1)))),
        queue: (Vec::new(), ready("track", 9)),
        canvas: test_canvas(),
        video_clip: ("spotify:track:1".into(), "spotify:track:2".into()),
        top_played: ("SHORT_TERM".into(), Load::Loaded(Arc::new((cards("artist", 8, covers), cards("track", 8, covers))))),
        folder: (FOLDER.into(), ready("playlist", 5)),
        friends: Load::Loaded(Arc::new(friends(covers))),
        wrapped: Load::Loaded(Arc::new(crate::wrapped::example(|i| format!("file://{covers}/{i}.jpg")))),
        chats: Load::Loaded(Arc::new(chats.clone())),
        chat_open: ("1".into(), Load::Loaded(Arc::new(chats[0].clone()))),
        jam: Load::Loaded(Arc::default()),
        avoided: Default::default(),
        notice: None,
    }
}

const FOLDER: &str = "spotify:user:eu:folder:1";

fn friends(covers: &str) -> Vec<Friend> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let people = [("Bia Nogueira", 2), ("Rafa", 25), ("Aunt Celia", 190), ("Jonathan Peter Albuquerque Cavalcanti", 1500), ("Lu", 4000), ("Tiago", 9000), ("Nanda", 9100), ("Caio", 9200)];
    let songs = cards("track", people.len(), covers);
    people.into_iter().zip(songs).enumerate().map(|(i, ((name, min), listening_to))| Friend { name: name.into(), photo: format!("file://{covers}/{}.jpg", (i + 2) % 6), at: now - min * 60_000, listening_to }).collect()
}

fn sample_listening() -> Vec<u32> {
    [0, 40, 95, 0, 60, 130, 20, 75, 0, 45, 110, 160, 30, 85].map(|minutes| minutes * 60).to_vec()
}

/// Sets the scene up: data, state and the keys that lead to it.
fn set_up(scene: &str, covers: &str, screen: &mut Interface, state: &Mutex<State>, app_data: &Mutex<AppData>) {
    use Key::{Down as B, Up as C, Right as D, Left as E, Lyrics as L, Ok as O, Menu, Back as V};
    let mut d = full(covers);
    let mut e = State { connected: true, user: "me".into(), account: "Ana".into(), photo: format!("file://{covers}/3.jpg"), premium: true, followers: 12, notice_text: String::new(), listening: sample_listening(), listening_total: (412_000, 20_780), ..Default::default() };
    (e.uri, e.id, e.title, e.artist, e.album) = ("spotify:track:1".into(), "1".into(), "Evidências".into(), "Chitãozinho & Xororó".into(), "Cowboy do Asfalto".into());
    (e.cover, e.duration_ms, e.shuffle) = (format!("file://{covers}/1.jpg"), 32_000, true);
    e.queue = (0..9).map(|i| Queued { uri: format!("spotify:track:{i}"), suggested: scene == "smart" && i % 3 == 1, ..Default::default() }).collect();
    e.smart = scene == "smart";
    e.set_position(13_800, true);
    let settings_down_to = |n: usize| [vec![V, B, B, B, B, B, O], vec![B; n]].concat();
    let playing = |tail: &[Key]| [&[V, B, B, B, O], tail].concat();
    let keys: Vec<Key> = match scene {
        "home" => vec![D],
        "radio" => vec![B, D, D, D, D, D],
        "shortcut" => vec![B, B, B, B, D],
        "row" => vec![B, B, B, B, B, B, D, D, D, D, D, D, D],
        "mini" => vec![B; 8],
        "menu" => vec![V],
        "options" => vec![V, B, O, L('a'), B, B, B, B, B, D, D, D, D, D, D, Menu],
        "lists" => vec![V, B, O, L('a'), D, D, D, D, D, D, Menu, B, B, O],
        "search" => vec![V, B, O, D, B],
        "recents" => vec![V, B, O, D, D, D, D, D, D, B],
        "result" => vec![V, B, O, L('a'), D, D, D, D, D, D, D],
        "nothing-found" => vec![V, B, O, L('x')],
        "library" => vec![V, B, B, O, D],
        "filter" => vec![V, B, B, O, C, D],
        "list" | "row-more" => [vec![B, B, B, B, B, O, D, B], if scene == "row-more" { vec![D] } else { vec![] }].concat(),
        "podcast" => vec![O, D, B],
        "artist" => vec![B, B, B, B, B, B, B, D, O, B, B],
        "albums" => vec![B, B, B, B, B, B, B, D, O, D, C, D, B, D],
        "nothing-playing" | "playing" | "canvas" | "by-line" | "rest" | "rest-paused" | "no-lyrics" | "lyrics-failed" | "rest-no-lyrics" | "paused" | "remote" => playing(&[]),
        "progress" => playing(&[C]),
        "verse" => playing(&[]),
        "devices" => playing(&[B, D, O]),
        "cover-only" => playing(&[B, E, O]),
        "opening" => vec![B, B, B, B, B, O, D, B, O],
        "smart" => playing(&[E, E]),
        "queue" => playing(&[B, O, B]),
        "queue-more" => playing(&[B, O, B, D, O]),
        "sleep" => playing(&[Menu, B, B, O, B]),
        "sleeping" | "sleeping-queue" => playing(&[Menu, B, B, O, B, O]),
        "settings" => settings_down_to(0),
        "lyrics-setting" => settings_down_to(6),
        "account" => [vec![V, B, B, B, B, B, B, O], vec![B, D]].concat(),
        "account-top" => vec![V, B, B, B, B, B, B, O, B, B, D],
        "account-sign-out" => vec![V, B, B, B, B, B, B, O, O],
        "friends" | "friends-empty" | "friends-error" => vec![V, B, B, B, B, O, B],
        "wrapped" => vec![V, B, B, B, B, B, B, O, B, B, D, D, D, D, O],
        "wrapped-list" => vec![V, B, B, B, B, B, B, O, B, B, D, D, D, D, O, D, B],
        "wrapped-cover" => vec![V, B, B, B, B, B, B, O, B, B, D, D, D, D, O, D, D],
        "wrapped-panel" => vec![V, B, B, B, B, B, B, O, B, B, D, D, D, D, O, D, D, D],
        "wrapped-facts" => vec![V, B, B, B, B, B, B, O, B, B, D, D, D, D, O, D, D, D, D],
        "wrapped-year" => vec![V, B, B, B, B, B, B, O, B, B, D, D, D, D, O, D, D, D, D, D],
        "conversas" => vec![V, B, B, B, B, O, C, D, B],
        "conversa" => vec![V, B, B, B, B, O, C, D, B, O, O],
        "jam" => vec![V, B, B, B, B, O, D],
        "folder" => vec![V, B, B, O],
        "new-playlist" => playing(&[Menu, B, B, B, B, O, O]),
        "choice" => [settings_down_to(11), vec![O]].concat(),
        "empty" => vec![V, B, B, O, C, D, D, D, D],
        "error" | "offline" => vec![],
        "close" => vec![V, V],
        _ => vec![],
    };
    match scene {
        "sign-in" => e = State { notice_text: String::new(), qr: Some(crate::sign_in::example()), ..Default::default() },
        "connecting" => e = State { notice_text: "Connecting…".into(), ..Default::default() },
        "by-line" => d.lyrics.1 = Load::Loaded(Arc::new(lyrics(false))),
        "lyrics-failed" => d.lyrics.1 = Load::Failed,
        "no-lyrics" | "rest-no-lyrics" | "sleeping-queue" | "smart" => d.lyrics.1 = Load::Loaded(Arc::default()),
        "paused" | "rest-paused" => e.set_position(13_800, false),
        "nothing-found" => d.search = ("x".into(), Load::Loaded(Arc::default())),
        "loading" => d.home = Load::Pending,
        "error" => d.home = Load::Failed,
        "offline" | "offline-later" => e.offline = true,
        "remote" | "devices" => {
            e.remote = Some("Office PC".into());
            let device = |id: &str, name: &str, icon, active| Device { id: id.into(), name: name.into(), icon, active, here: id == "tv" };
            e.devices = vec![device("tv", "TV", icon::TV, false), device("a", "Phone", icon::PHONE, false), device("b", "Office PC", icon::LAPTOP, true)];
        }
        "nothing-playing" => e = State { connected: true, user: "me".into(), account: "Ana".into(), notice_text: String::new(), ..Default::default() },
        "podcast" => {
            d.home = Load::Loaded(Arc::new(vec![Section { title: "Podcasts".into(), cards: cards("show", 9, covers), ..Default::default() }]));
            d.tracks = ("spotify:show:0".into(), Load::Loaded(Arc::new(cards("episode", 12, covers))));
        }
        "friends-empty" => d.friends = Load::Loaded(Arc::default()),
        "friends-error" => d.friends = Load::Failed,
        "jam" => d.jam = Load::Loaded(Arc::new(Some(sample_jam(|i| format!("file://{covers}/{i}.jpg"))))),
        "artist" => d.tracks.0 = "spotify:artist:1".into(),
        _ => {}
    }
    *state.lock().unwrap() = e;
    *app_data.lock().unwrap() = d;
    *screen = screen.reset();
    if scene == "recents" {
        screen.already_searched(&["chico buarque", "country roots", "yoasobi", "70s mpb"]);
    }
    for key in keys {
        screen.key(key);
    }
    if scene == "folder" {
        screen.pick_in_library(3);
    }
    if scene == "account-top" {
        screen.focus_top_played(2);
    }
    if scene.starts_with("sleeping") || scene == "offline-later" {
        screen.after();
    }
    if scene.starts_with("rest") || scene == "hint" {
        screen.rest();
    }
}

/// MATERIALFY_TV_DEMO=play: the real app, on the remote, with fake data and no account.
pub fn play_with(screen: &mut Interface, state: &Mutex<State>, app_data: &Mutex<AppData>) {
    set_up("home", &std::env::var("MATERIALFY_TV_PHOTO").unwrap_or_default(), screen, state, app_data);
}

fn frame(p: &mut Painter, images: &mut Images, screen: &mut Interface, before: &mut Instant) -> Result<Duration> {
    images.rx(p.creator())?;
    let beginning = Instant::now();
    let dt = before.elapsed().as_secs_f32().min(0.1);
    *before = beginning;
    screen.draw_frame(p, images, dt)?;
    Ok(beginning.elapsed())
}

fn read_rgba(p: &Painter) -> Result<((u32, u32), Vec<u8>)> {
    let size = p.screen.output_size().map_err(|e| anyhow!(e))?;
    Ok((size, p.screen.read_pixels(None, PixelFormatEnum::ABGR8888).map_err(|e| anyhow!(e))?))
}

fn fit_rows(screen: &mut Interface) {
    let request = std::env::var("MATERIALFY_TV_SETTING").unwrap_or_default();
    let json: serde_json::Map<_, _> = request.split(',').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_owned(), v.into())).collect();
    *screen.settings_mut() = Settings::from_json(&serde_json::Value::Object(json).to_string());
}

pub fn run_loop(p: &mut Painter, images: &mut Images, screen: &mut Interface, state: &Mutex<State>, app_data: &Mutex<AppData>) -> Result<()> {
    let folder = std::env::var("MATERIALFY_TV_PHOTO").context("set MATERIALFY_TV_PHOTO to the folder with the covers")?;
    fit_rows(screen);
    if let Ok(films) = std::env::var("MATERIALFY_TV_FILM") {
        return films.split(',').try_for_each(|film| record_film(film, &folder, p, images, screen, state, app_data));
    }
    let scenes = std::env::var("MATERIALFY_TV_DEMO").unwrap_or_default();
    for scene in if scenes == "all" { SCENES } else { &scenes }.split(',') {
        set_up(scene, &folder, screen, state, app_data);
        if scene == "verse" {
            // focus only enters the lyrics after they show up
            frame(p, images, screen, &mut Instant::now())?;
            for key in [Key::Right, Key::Right, Key::Right, Key::Down] {
                screen.key(key);
            }
        }
        let (beginning, mut frames, mut spent, mut before) = (Instant::now(), 0, Duration::ZERO, Instant::now());
        // the video is decoded in the background, and it takes a while unoptimized
        let canvas_missing = |screen: &Interface| scene == "canvas" && !screen.canvas_visible() && beginning.elapsed() < Duration::from_secs(50);
        while beginning.elapsed() < Duration::from_millis(1100) || images.arriving() || canvas_missing(screen) {
            spent += frame(p, images, screen, &mut before)?;
            frames += 1;
            p.screen.present();
            std::thread::sleep(Duration::from_millis(8));
        }
        frame(p, images, screen, &mut before)?;
        let ((width, height), pixels) = read_rgba(p)?;
        let photo = image::RgbaImage::from_raw(width, height, pixels).ok_or_else(|| anyhow!("picture without a size"))?;
        image::DynamicImage::ImageRgba8(photo).to_rgb8().save(Path::new(&folder).join(format!("tv-{scene}.png")))?;
        println!("{scene}: {:.1} ms per frame", spent.as_secs_f64() * 1000.0 / f64::from(frames));
    }
    Ok(())
}

/// Records by pressing real keys, one every half second; `None` just waits.
fn record_film(film: &str, folder: &str, p: &mut Painter, images: &mut Images, screen: &mut Interface, state: &Mutex<State>, app_data: &Mutex<AppData>) -> Result<()> {
    use Key::{Down as B, Up as C, Right as D, Left as E, Ok as O, Back as V};
    let (scene, script): (&str, Vec<Option<Key>>) = match film {
        "browse" => ("home", [D, D, D, B, D, B, O, D, B, B, V, E, B, B, O, C, D, D].map(Some).to_vec()),
        "playing" => ("playing", [vec![None; 6], [B, D, O, B, D, O, V, V, E, O, O].map(Some).to_vec()].concat()),
        "lyrics" => ("playing", vec![None; 16]),
        "home" => ("home", [D, D, B, D, B, B, D, B, B, D, D, C].map(Some).to_vec()),
        "change" => ("playing", vec![None; 9]),
        _ => ("lyrics-setting", [vec![None; 6], [O, B, O, C, O].map(Some).to_vec(), vec![None; 3]].concat()),
    };
    set_up(scene, folder, screen, state, app_data);
    let mut before = Instant::now();
    let warm_up = Instant::now();
    while warm_up.elapsed() < Duration::from_millis(700) {
        frame(p, images, screen, &mut before)?;
    }
    let ((width, height), _) = read_rgba(p)?;
    let target_ms = Path::new(folder).join(format!("film-{film}.mp4"));
    let mut ffmpeg = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-r", "30", "-s", &format!("{width}x{height}"), "-i", "-", "-pix_fmt", "yuv420p"])
        .arg(target_ms)
        .stdin(Stdio::piped())
        .spawn()?;
    let mut sign_in = ffmpeg.stdin.take().context("ffmpeg without stdin")?;
    let beginning = Instant::now();
    let mut frames = 0;
    for (step, key) in script.iter().enumerate() {
        if let Some(key) = key {
            screen.key(*key);
        }
        if film == "change" && step == 3 {
            let mut e = state.lock().unwrap();
            (e.uri, e.id, e.title, e.artist, e.album) = ("spotify:track:5".into(), "5".into(), "Construção".into(), "Chico Buarque".into(), "Construção".into());
            e.cover = format!("file://{folder}/0.jpg");
            e.set_position(0, true);
        }
        while beginning.elapsed() < Duration::from_millis(500 * (step as u64 + 1)) {
            frame(p, images, screen, &mut before)?;
            sign_in.write_all(&read_rgba(p)?.1)?;
            frames += 1;
            std::thread::sleep((beginning + Duration::from_millis(frames * 1000 / 30)).saturating_duration_since(Instant::now()));
        }
    }
    drop(sign_in);
    ffmpeg.wait()?;
    println!("{film}: {frames} frames in {:.1} s", beginning.elapsed().as_secs_f32());
    Ok(())
}
