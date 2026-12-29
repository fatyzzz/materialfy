//! Spotify's side: announces the TV on the network, gets the account from the phone (and remembers it) and plays through librespot.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::StreamExt;
use librespot_connect::{ConnectConfig, LoadContextOptions, LoadRequest, LoadRequestOptions, Options, PlaybackSnapshot, PlayingTrack, Spirc};
use librespot_core::cache::Cache;
use librespot_core::config::{DeviceType, SessionConfig};
use librespot_core::error::ErrorKind;
use librespot_core::{Session, SpotifyUri, authentication::Credentials};
use librespot_discovery::Discovery;
use librespot_metadata::audio::UniqueFields;
use librespot_playback::config::{Bitrate, PlaybackReport, PlayerConfig};
use librespot_playback::mixer::{Mixer, MixerConfig, softmixer::SoftMixer};
use librespot_playback::player::{Player, PlayerEvent};
use librespot_protocol::connect::Cluster;
use librespot_protocol::player::{PlayerState, ProvidedTrack};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;

use crate::play_count::{self, PlayCount, Modes, Listen};
use crate::settings::{Settings, Item, write_file};
use crate::app_data::{self, AppData, Source, JamChange, Request};
use crate::sign_in::{self, Qr};
use crate::output::{Clock, SdlOutput};

mod shuffle;
mod devices;
mod commands;
mod listening;
mod avoided;
mod stops;
mod resume;
use shuffle::*;
pub use shuffle::enhanced;
pub use devices::Device;
use devices::{Incoming, remote_body, target_ms};
use commands::*;
use listening::Listening;
use avoided::Avoided;
use stops::Stops;

pub const NAME: &str = "Materialfy TV";
const QUEUE_ROWS: usize = 40;
/// How often to note where the podcast is.
const NOTE_EVERY: Duration = Duration::from_secs(10);
/// With less than this to the end, the episode counts as played.
const EPISODE_END_MS: u32 = 30_000;
/// Time for Spotify to understand that the TV is the one playing now.
const TAKEOVER: Duration = Duration::from_secs(4);
const SAVED_STOPS: usize = 200;

/// What can be done with a queue row; the number is its position in `State::queue`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum QueueChange {
    PlayNow(usize),
    Remove(usize),
    MoveUp(usize),
    MoveDown(usize),
}

#[derive(Clone, Debug)]
pub enum PlayerCommand {
    PlayPause,
    NextTrack,
    Previous,
    Shuffle,
    RepeatKey,
    /// moves inside the song, in ms
    Seek(i32),
    /// song inside a playlist, album…; without a track it plays from the start (or picks one, on shuffle)
    Play { context: String, track: Option<String>, shuffle: bool },
    Fetch(Request),
    AddToQueue(String),
    /// refreshes the device list
    ShowDevices,
    /// id of the device that will take over
    MoveTo(String),
    QueueChange(QueueChange),
    /// true: this song doesn't come up by itself on this TV anymore
    Avoid(String, bool),
    /// setting that only applies to a new player; the song resumes from where it was
    Restart(Box<Settings>),
    /// uri of the watched video and for how long, in ms
    WatchedVideo(String, u32),
    /// forgets the saved account and goes back to the sign-in screen
    SignOut,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

/// Next song, with its place in Spotify's full list (which has delimiters in the middle).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queued {
    pub uri: String,
    pub uid: String,
    pub place: usize,
    /// Smart Shuffle put it here
    pub suggested: bool,
    /// added to the queue by hand or as similar music: it isn't in the list being played
    pub loose: bool,
}

#[derive(Clone, Debug)]
pub struct State {
    pub notice_text: String,
    /// the account got in: browsing works from here on, even if the internet drops later
    pub connected: bool,
    /// dropped and trying to come back
    pub offline: bool,
    /// name of who signed in, only to show on screen
    pub account: String,
    pub user: String,
    pub photo: String,
    pub followers: u32,
    pub premium: bool,
    /// seconds listened on this TV on each of the last days; today is the last
    pub listening: Vec<u32>,
    /// seconds in total, and the first day (since 1970)
    pub listening_total: (u32, i64),
    /// sign-in code on the sign-in screen
    pub qr: Option<Qr>,
    pub uri: String,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: String,
    pub duration_ms: u32,
    pub playing: bool,
    pub shuffle: bool,
    /// the loaded list has Spotify's suggestions in it; with shuffle on, that's Smart Shuffle
    pub with_suggestions: bool,
    pub smart: bool,
    /// where the song came from, without the request for suggestions, and which row of it
    pub context: String,
    pub uid: String,
    /// the one playing is a suggestion: it isn't in the real playlist
    pub suggested: bool,
    pub loose: bool,
    pub repeat_mode: RepeatMode,
    pub queue: Vec<Queued>,
    pub devices: Vec<Device>,
    /// name of the other device that is playing; the screen shows and controls it
    pub remote: Option<String>,
    /// how many songs have started: tells when the chosen one arrived
    pub changes: u32,
    pub position_now: u32,
    pub measured_at: Instant,
}

impl Default for State {
    fn default() -> Self {
        Self {
            notice_text: "Starting…".into(),
            connected: false,
            offline: false,
            account: String::new(),
            user: String::new(),
            photo: String::new(),
            followers: 0,
            premium: false,
            listening: Vec::new(),
            listening_total: (0, 0),
            qr: None,
            uri: String::new(),
            id: String::new(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            cover: String::new(),
            duration_ms: 0,
            playing: false,
            shuffle: false,
            with_suggestions: false,
            smart: false,
            context: String::new(),
            uid: String::new(),
            suggested: false,
            loose: false,
            repeat_mode: RepeatMode::Off,
            queue: Vec::new(),
            devices: Vec::new(),
            remote: None,
            changes: 0,
            position_now: 0,
            measured_at: Instant::now(),
        }
    }
}

impl State {
    pub fn position_now(&self) -> u32 {
        let moved = if self.playing { self.measured_at.elapsed().as_millis() as u32 } else { 0 };
        self.position_now.saturating_add(moved).min(self.duration_ms)
    }

    pub fn set_position(&mut self, position_now: u32, playing: bool) {
        self.position_now = position_now;
        self.measured_at = Instant::now();
        self.playing = playing;
    }

    pub fn apply(&mut self, event: PlayerEvent) {
        match event {
            PlayerEvent::TrackChanged { audio_item } => {
                self.changes = self.changes.wrapping_add(1);
                self.id = audio_item.uri.rsplit(':').next().unwrap_or_default().to_owned();
                self.uri = audio_item.uri;
                self.title = audio_item.name;
                self.duration_ms = audio_item.duration_ms;
                self.cover = audio_item.covers.first().map(|c| c.url.clone()).unwrap_or_default();
                (self.artist, self.album) = match audio_item.unique_fields {
                    UniqueFields::Track { artists, album, .. } => {
                        (artists.0.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "), album)
                    }
                    UniqueFields::Episode { show_name, .. } => (show_name, String::new()),
                    UniqueFields::Local { artists, .. } => (artists.unwrap_or_default(), String::new()),
                };
                self.set_position(0, false);
            }
            PlayerEvent::Loading { position_ms, .. } | PlayerEvent::Paused { position_ms, .. } => {
                self.set_position(position_ms, false)
            }
            PlayerEvent::Playing { position_ms, .. } => {
                self.notice_text.clear();
                self.set_position(position_ms, true);
            }
            PlayerEvent::Seeked { position_ms, .. } | PlayerEvent::PositionCorrection { position_ms, .. } => {
                self.set_position(position_ms, self.playing)
            }
            PlayerEvent::Stopped { .. } => self.set_position(0, false),
            PlayerEvent::AudioKeyUnavailable { .. } => {
                self.notice_text = "Spotify refused the key for this song".into();
                self.set_position(0, false);
            }
            PlayerEvent::Unavailable { .. } => self.notice_text = "Song unavailable".into(),
            _ => {}
        }
    }

    /// Modes and queue the way Spotify was told, same as on the phone.
    fn publish(&mut self, state: &PlayerState) {
        self.shuffle = state.options.shuffling_context;
        self.with_suggestions = state.context_uri.ends_with(WITH_SUGGESTIONS);
        self.smart = self.shuffle && self.with_suggestions;
        self.context = state.context_uri.split('?').next().unwrap_or_default().to_owned();
        (self.uid, self.suggested, self.loose) = (state.track.uid.clone(), is_suggestion(&state.track), is_loose(&state.track));
        self.repeat_mode = match (state.options.repeating_track, state.options.repeating_context) {
            (true, _) => RepeatMode::One,
            (_, true) => RepeatMode::All,
            _ => RepeatMode::Off,
        };
        let tracks = state.next_tracks.iter().enumerate().filter(|(_, t)| is_playable(&t.uri));
        self.queue = tracks.take(QUEUE_ROWS).map(|(place, t)| Queued { uri: t.uri.clone(), uid: t.uid.clone(), place, suggested: is_suggestion(t), loose: is_loose(t) }).collect();
    }
}

fn is_loose(track: &ProvidedTrack) -> bool {
    matches!(track.provider.as_str(), "queue" | "autoplay")
}

fn is_playable(uri: &str) -> bool {
    uri.starts_with("spotify:track:") || uri.starts_with("spotify:episode:")
}

fn notify(state: &Mutex<State>, notice_text: impl Into<String>) {
    let notice_text = notice_text.into();
    if !notice_text.is_empty() {
        log::info!("{notice_text}");
    }
    state.lock().unwrap().notice_text = notice_text;
}

/// First folder the TV allows writing to. Each webOS version opens a different one.
pub fn writable_folder() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        unsafe extern "C" {
            fn SDL_AndroidGetInternalStoragePath() -> *const std::ffi::c_char;
        }
        // SAFETY: returns a C string that lives as long as the app, or null
        let folder = unsafe { SDL_AndroidGetInternalStoragePath() };
        if !folder.is_null() {
            // SAFETY: not null, checked above
            let folder = unsafe { std::ffi::CStr::from_ptr(folder) };
            return Some(PathBuf::from(folder.to_string_lossy().into_owned()));
        }
    }
    let house = std::env::var_os("HOME").map(PathBuf::from);
    let here = std::env::current_exe().ok().and_then(|p| p.parent()?.parent().map(Path::to_owned));
    let fixed = ["/media/internal", "/media/developer/temp"].map(PathBuf::from);
    let found_one = house.into_iter().chain(here).chain(fixed).filter(|p| p.as_os_str().len() > 1).map(|p| p.join(".materialfy-tv")).find(|folder| {
        let probe = folder.join("probe");
        let recorded = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&probe, b"ok")).is_ok();
        let _ = std::fs::remove_file(probe);
        recorded
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&found_one, std::fs::Permissions::from_mode(0o700));
    }
    Some(found_one)
}

/// Drawn once and kept: the same on every start (otherwise it would be a new device on the account) and different between
/// two TVs in the same house. With nowhere to store it, it's fixed.
fn identity(folder: Option<&Path>) -> String {
    let valid = |id: &String| id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit());
    let in_hex = |seed: &[u8]| Sha1::digest(seed).iter().map(|b| format!("{b:02x}")).collect::<String>();
    let Some(file) = folder.map(|p| p.join("device")) else { return in_hex(NAME.as_bytes()) };
    if let Some(id) = std::fs::read_to_string(&file).ok().map(|id| id.trim().to_owned()).filter(valid) {
        return id;
    }
    let draw_lots = std::fs::read("/proc/sys/kernel/random/uuid").unwrap_or_default();
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let id = in_hex(&[draw_lots.as_slice(), &when.to_ne_bytes()].concat());
    if std::fs::write(&file, &id).is_ok() { id } else { in_hex(NAME.as_bytes()) }
}

/// What outlives a session.
struct House {
    folder: Option<PathBuf>,
    id: String,
    settings: Settings,
    cache: Option<Cache>,
    http: reqwest::Client,
    state: Arc<Mutex<State>>,
    app_data: Arc<Mutex<AppData>>,
    clock: Clock,
    stops: Arc<Mutex<Stops>>,
    commands: UnboundedReceiver<PlayerCommand>,
    /// None only while the name is changing
    discovery: Option<Discovery>,
}

/// Runs until `close`. The goodbye is in order: libmdns panics if the runtime dies before the network announcement does.
pub async fn run_loop(
    folder: Option<PathBuf>,
    settings: Settings,
    state: Arc<Mutex<State>>,
    app_data: Arc<Mutex<AppData>>,
    clock: Clock,
    commands: UnboundedReceiver<PlayerCommand>,
    close: oneshot::Receiver<()>,
) -> Result<()> {
    log::info!("account stored in {folder:?}");
    if let Some(folder) = &folder {
        app_data::prune_lyrics(folder);
    }
    let mut house = House {
        id: identity(folder.as_deref()),
        cache: folder.as_ref().and_then(|p| Cache::new(Some(p), Some(p), None, None).ok()),
        http: app_data::http_client()?,
        stops: Arc::new(Mutex::new(Stops::load_from(folder.as_deref()))),
        folder,
        settings,
        state,
        app_data,
        clock,
        commands,
        discovery: None,
    };
    house.announce().await;
    let end = tokio::select! {
        end = house.keep_session() => end,
        // the deadline is for the session to tell Spotify the TV left
        () = async { let _ = close.await; tokio::time::sleep(Duration::from_secs(2)).await } => Ok(()),
    };
    if let Some(discovery) = house.discovery.take() {
        discovery.shutdown().await;
    }
    end
}

/// What interrupted a wait.
enum Waited {
    Overdue,
    OtherAccount(Credentials),
    Leave,
    Close,
}

impl House {
    /// Puts the TV in the phone's device list. A network that doesn't allow announcing doesn't stop playing with the saved account.
    async fn announce(&mut self) {
        if let Some(old_one) = self.discovery.take() {
            old_one.shutdown().await;
        }
        let announcement = Discovery::builder(self.id.clone(), SessionConfig::default().client_id)
            .name(self.settings.name())
            .device_type(DeviceType::Tv)
            .launch();
        match announcement {
            Ok(discovery) => self.discovery = Some(discovery),
            Err(e) => log::warn!("the TV didn't show up on the network: {e}"),
        }
    }

    async fn keep_session(&mut self) -> Result<()> {
        let mut account = match self.cache.as_ref().and_then(Cache::credentials) {
            Some(account) => account,
            None => self.enter("").await?,
        };
        let mut failures: u32 = 0;
        let mut resume = None;
        loop {
            if !self.state.lock().unwrap().connected {
                notify(&self.state, "Connecting…");
            }
            let started = Instant::now();
            let end = self.play_card(account.clone(), &mut resume).await;
            failures = if started.elapsed() > Duration::from_secs(60) { 0 } else { failures + 1 };
            let refused = end.as_ref().is_err_and(|e| {
                e.downcast_ref::<librespot_core::Error>().is_some_and(|e| matches!(e.kind, ErrorKind::PermissionDenied | ErrorKind::Unauthenticated))
            });
            let mut leave = false;
            match end {
                Ok(Ending::OtherAccount(new)) => {
                    self.forget();
                    (account, resume) = (new, None);
                }
                Ok(Ending::Close) => return Ok(()),
                Ok(Ending::Leave) => leave = true,
                Ok(Ending::Restart(photo)) => (resume, failures) = (photo, 0),
                Err(e) if refused => {
                    log::warn!("account refused: {e:#}");
                    self.forget();
                    account = self.enter("Spotify asked you to sign in again").await?;
                    (resume, failures) = (None, 0);
                }
                // Wi-Fi that takes a while to come up with the TV also ends up here
                Ok(Ending::Dropped(_)) | Err(_) => {
                    match end {
                        Ok(Ending::Dropped(photo)) => resume = photo.or(resume.take()),
                        Err(e) => log::warn!("didn't connect: {e:#}"),
                        _ => {}
                    }
                    {
                        let mut state = self.state.lock().unwrap();
                        state.offline = true;
                        let position = state.position_now();
                        state.set_position(position, false);
                        if !state.connected {
                            state.notice_text = "No internet. Trying again…".into();
                        }
                    }
                    match self.wait_for(Duration::from_secs(u64::from((3 * failures.max(1)).min(30)))).await {
                        Waited::Overdue => {}
                        Waited::OtherAccount(new) => account = new,
                        Waited::Leave => leave = true,
                        Waited::Close => return Ok(()),
                    }
                }
            }
            if leave {
                if let Some(folder) = &self.folder {
                    let _ = std::fs::remove_file(folder.join("credentials.json"));
                }
                self.forget();
                account = self.enter("").await?;
                (resume, failures) = (None, 0);
            }
        }
    }

    fn forget(&self) {
        *self.app_data.lock().unwrap() = AppData::default();
        *self.state.lock().unwrap() = State::default();
        self.clock.stop_all();
    }

    /// Without a session, buttons answer with a notice instead of piling up commands to fire all at once later.
    async fn wait_for(&mut self, amount: Duration) -> Waited {
        let deadline = tokio::time::Instant::now() + amount;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => return Waited::Overdue,
                Some(new) = next_account(&mut self.discovery) => return Waited::OtherAccount(new),
                command = self.commands.recv() => match command {
                    None => return Waited::Close,
                    Some(PlayerCommand::SignOut) => return Waited::Leave,
                    Some(PlayerCommand::Restart(new_ones)) => self.change_settings(*new_ones).await,
                    // screens ask for data on their own; the notice is only for buttons
                    Some(PlayerCommand::Fetch(Request::SetSaved(..) | Request::AddToList(..) | Request::RemoveFromList(..) | Request::CreatePlaylist(..) | Request::Jam(JamChange::Start | JamChange::Leave))) => self.no_internet(),
                    Some(PlayerCommand::Fetch(request)) => app_data::without_session(&self.app_data, request),
                    Some(_) => self.no_internet(),
                },
            }
        }
    }

    fn no_internet(&self) {
        self.app_data.lock().unwrap().notice = Some("No internet right now");
    }

    async fn change_settings(&mut self, new_ones: Settings) {
        let name_changed = new_ones.name() != self.settings.name();
        self.settings = new_ones;
        if name_changed {
            self.announce().await;
        }
    }

    /// Waits for the QR to be approved or for someone to pick the TV on the phone, whichever comes first.
    async fn enter(&mut self, notice_text: &str) -> Result<Credentials> {
        notify(&self.state, notice_text);
        let (http, state) = (&self.http, &self.state);
        let by_qr = async {
            loop {
                match sign_in::with_qr(http, |qr| state.lock().unwrap().qr = qr).await {
                    Ok(account) => return account,
                    // no internet yet, or Spotify closed this door: the phone still works
                    Err(e) => log::warn!("QR sign-in: {e:#}"),
                }
                state.lock().unwrap().qr = None;
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        };
        let account = tokio::select! {
            account = by_qr => account,
            Some(account) = next_account(&mut self.discovery) => account,
        };
        state.lock().unwrap().qr = None;
        // what was pressed before signing in doesn't count
        while self.commands.try_recv().is_ok() {}
        Ok(account)
    }

    /// Plays until the session drops, the account changes or a setting asks for a restart.
    async fn play_card(&mut self, account: Credentials, resume: &mut Option<Arc<PlaybackSnapshot>>) -> Result<Ending> {
        let config = SessionConfig {
            device_id: self.id.clone(),
            autoplay: Some(self.settings.is_on(Item::KeepPlaying)),
            ..Default::default()
        };
        let volume = self.cache.as_ref().and_then(Cache::volume);
        let session = Session::new(config, self.cache.clone());
        let (clusters_tx, mut clusters) = tokio::sync::mpsc::unbounded_channel();
        devices::listen(&session, clusters_tx.clone());
        let mixer = Arc::new(SoftMixer::open(MixerConfig::default())?);
        let report = Arc::new(PlaybackReport::default());
        let settings = PlayerConfig {
            bitrate: self.settings.quality(),
            normalisation: self.settings.is_on(Item::Normalize),
            playback_report: Some(report.clone()),
            narration: self.clock.dj_voice(),
            ..Default::default()
        };
        let clock = self.clock.clone();
        let player = Player::new(settings, session.clone(), mixer.get_soft_volume(), move || Box::new(SdlOutput::new(report, clock)));
        let mut events = player.get_player_event_channel();
        let mut connection = ConnectConfig { name: self.settings.name().into(), device_type: DeviceType::Tv, ..Default::default() };
        if let Some(volume) = volume {
            connection.initial_volume = volume;
        }
        let (spirc, task) = Spirc::new(connection, session.clone(), account, player, mixer).await?;
        let spirc = Arc::new(spirc);
        let mut published = spirc.playback_state();
        let was_browsing = {
            let mut state = self.state.lock().unwrap();
            log::info!("connected");
            (state.offline, state.user) = (false, session.username());
            state.drop_remote();
            state.devices.clear();
            state.notice_text.clear();
            std::mem::replace(&mut state.connected, true)
        };
        let source = Source { app_data: self.app_data.clone(), http: self.http.clone(), session: session.clone(), folder: self.folder.clone() };
        let ask = |request| drop(tokio::spawn(app_data::answer(source.clone(), request)));
        if !was_browsing || self.app_data.lock().unwrap().home.ready().is_none() {
            ask(Request::Home);
        }
        ask(Request::Library);
        tokio::spawn(profile(session.clone(), self.state.clone()));
        tokio::spawn(devices::ask_cluster(session.clone(), clusters_tx.clone()));
        // right after reopening, Spotify may still think the TV is the one playing
        tokio::spawn(devices::ask_cluster_later(session.clone(), clusters_tx.clone()));
        // what was playing elsewhere in the last update; until the TV plays something, a new update rules
        let (mut elsewhere, mut played_here_at, mut incoming) = (Cluster::default(), None::<Instant>, None::<Incoming>);
        let mut listening = Listening::load_from(self.folder.as_deref(), &session.username());
        listening.show_in(&mut self.state.lock().unwrap());
        let mut play_count = PlayCount::default();
        let mut avoided = Avoided::load_from(self.folder.as_deref());
        self.app_data.lock().unwrap().avoided = avoided.all_uris();
        if let Some(photo) = resume.take()
            && let Err(e) = spirc.restore_playback(photo)
        {
            log::warn!("didn't resume the song: {e}");
        }
        // the TV closed the app mid-song: wait to know whether another device took over meanwhile
        let mut resume = resume::file().and_then(|a| resume::load_from(&a, &session.username()));
        if let Some((before, Some(partial))) = &resume {
            play_count.resume_from(&before.uri, &before.context, before.duration_ms, *partial);
        }
        #[cfg(webos)]
        {
            // the session may drop and come back: what the video brought is good for one use
            static ARRIVED: std::sync::Once = std::sync::Once::new();
            ARRIVED.call_once(|| {
                let seen = crate::video_clip::returned::seen().filter(|(_, ms)| *ms >= 1000);
                if let Some(notice_text) = self.clusters_tx(&session, seen.map(|(video_clip, ms)| Listen::from_video(video_clip, *ms))) {
                    tokio::spawn(notice_text);
                }
            });
        }
        let mut cleaning = false;
        let mut note = tokio::time::interval_at(tokio::time::Instant::now() + NOTE_EVERY, NOTE_EVERY);
        // an app frozen by the TV doesn't count the time it was stopped
        note.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tokio::pin!(task);
        loop {
            tokio::select! {
                () = &mut task => {
                    self.count_the_last(&session, &mut play_count).await;
                    return Ok(Ending::Dropped(spirc.disconnected_playback()));
                }
                Some(event) = events.recv() => {
                    if matches!(event, PlayerEvent::Paused { .. } | PlayerEvent::TrackChanged { .. }) {
                        self.note_stop();
                    }
                    if let PlayerEvent::Playing { track_id, position_ms, .. } = &event
                        && let Some(right_position) = incoming.take().and_then(|t| t.correct(&track_id.to_uri(), *position_ms))
                    {
                        let _ = spirc.set_position_ms(right_position);
                    }
                    if let PlayerEvent::TrackChanged { audio_item } = &event
                        && avoided.seek(&audio_item.uri)
                        && let Err(e) = spirc.next()
                    {
                        log::warn!("avoided song not skipped: {e}");
                    }
                    let listen = play_count.apply(&event, &self.state.lock().unwrap().context);
                    if let Some(notice_text) = self.clusters_tx(&session, listen) {
                        tokio::spawn(notice_text);
                    }
                    let mut state = self.state.lock().unwrap();
                    if matches!(event, PlayerEvent::Loading { .. } | PlayerEvent::TrackChanged { .. } | PlayerEvent::Playing { .. }) {
                        played_here_at = Some(Instant::now());
                        if state.remote.take().is_some()
                            && let Some(ours) = published.borrow().as_deref()
                        {
                            // queue and modes were still the other device's
                            state.publish(ours);
                        }
                    }
                    let stopped_at = matches!(event, PlayerEvent::Paused { .. } | PlayerEvent::Stopped { .. });
                    let started = matches!(event, PlayerEvent::Playing { .. });
                    // the TV stopped because another device took over: the screen is already the other's
                    if state.remote.is_none() {
                        state.apply(event);
                    }
                    drop(state);
                    if stopped_at {
                        forget_resume();
                    } else if started {
                        self.store_resume(play_count.partial());
                    }
                }
                Some(cluster) = clusters.recv() => {
                    if let Some((before, _)) = resume.take()
                        && played_here_at.is_none()
                    {
                        let playing = &cluster.player_state;
                        let la = !cluster.active_device_id.is_empty() && cluster.active_device_id != self.id;
                        if la && playing.is_playing && !playing.is_paused {
                            self.count_the_last(&session, &mut play_count).await;
                        } else {
                            log::info!("resuming where the TV closed it: {} s", before.position_now / 1000);
                            if let Err(e) = take_over(&spirc, &PlayerCommand::PlayPause, &before) {
                                log::warn!("didn't resume: {e}");
                            }
                        }
                    }
                    // may be a late update, from before the TV took over: ask again in a moment
                    if played_here_at.is_some_and(|at| at.elapsed() < TAKEOVER) && cluster.active_device_id != self.id {
                        tokio::spawn(devices::ask_cluster_later(session.clone(), clusters_tx.clone()));
                        continue;
                    }
                    let missing = self.state.lock().unwrap().apply_cluster(&cluster, &self.id);
                    if let Some(uri) = missing {
                        tokio::spawn(devices::complete(source.clone(), self.state.clone(), uri));
                    }
                    elsewhere = cluster;
                }
                _ = note.tick() => if self.plays_here() {
                    self.note_stop();
                    self.store_resume(play_count.partial());
                    listening.listened(NOTE_EVERY);
                    let mut state = self.state.lock().unwrap();
                    listening.show_in(&mut state);
                    play_count.fix_context(&state.uri, &state.context);
                },
                Ok(()) = published.changed() => {
                    let Some(new_value) = published.borrow_and_update().clone() else { continue };
                    let now = {
                        let mut state = self.state.lock().unwrap();
                        if state.remote.is_some() {
                            continue;
                        }
                        state.publish(&new_value);
                        state.clone()
                    };
                    if !suggestion_left_over(&now) {
                        cleaning = false;
                    } else if !cleaning && time_to_clean(&now) {
                        match spirc.load(reload(&now, false)) {
                            Ok(()) => cleaning = true,
                            Err(e) => log::warn!("suggestions stay in the list: {e}"),
                        }
                    }
                }
                command = self.commands.recv() => match command {
                    None => {
                        self.note_stop();
                        // this part was already counted: whoever resumes counts only the rest
                        self.store_resume(None);
                        self.count_the_last(&session, &mut play_count).await;
                        let _ = spirc.shutdown();
                        let _ = tokio::time::timeout(Duration::from_secs(2), &mut task).await;
                        return Ok(Ending::Close);
                    }
                    Some(PlayerCommand::Fetch(request)) => ask(request),
                    Some(PlayerCommand::WatchedVideo(video_clip, ms)) => {
                        if let Some(notice_text) = self.clusters_tx(&session, (ms >= 1000).then(|| Listen::from_video(&video_clip, ms))) {
                            tokio::spawn(notice_text);
                        }
                    }
                    Some(PlayerCommand::SignOut) => {
                        forget_resume();
                        self.count_the_last(&session, &mut play_count).await;
                        let _ = spirc.shutdown();
                        let _ = tokio::time::timeout(Duration::from_secs(3), &mut task).await;
                        return Ok(Ending::Leave);
                    }
                    Some(PlayerCommand::Restart(new_ones)) => {
                        self.count_the_last(&session, &mut play_count).await;
                        // dropping on purpose is what makes librespot keep the song, the position and the queue
                        session.shutdown();
                        let _ = tokio::time::timeout(Duration::from_secs(4), &mut task).await;
                        self.change_settings(*new_ones).await;
                        return Ok(Ending::Restart(spirc.disconnected_playback()));
                    }
                    Some(PlayerCommand::Avoid(uri, yes)) => {
                        avoided.set_position(&uri, yes);
                        {
                            let mut app_data = self.app_data.lock().unwrap();
                            app_data.avoided = avoided.all_uris();
                            app_data.notice = Some(if yes { "It won't come up on this TV anymore" } else { "Back to playing normally" });
                        }
                        if yes && self.plays_here() && self.state.lock().unwrap().uri == uri {
                            self.clock.cut_short();
                            let _ = spirc.next();
                        }
                    }
                    Some(PlayerCommand::QueueChange(change)) => {
                        let queue = self.state.lock().unwrap().queue.clone();
                        if let QueueChange::PlayNow(i) = change {
                            self.clock.cut_short();
                            avoided.choose(queue.get(i).map_or("", |f| &f.uri));
                        }
                        let remote = self.state.lock().unwrap().remote.is_some();
                        let (body, who) = if remote {
                            (queue_command(&elsewhere.player_state, &queue, change), elsewhere.active_device_id.clone())
                        } else {
                            (published.borrow().as_deref().and_then(|p| queue_command(p, &queue, change)), self.id.clone())
                        };
                        tokio::spawn(send_command(session.clone(), self.id.clone(), who, body, self.app_data.clone()));
                    }
                    Some(PlayerCommand::Play { context, track, shuffle }) => {
                        incoming = None;
                        self.clock.cut_short();
                        avoided.choose(track.as_deref().unwrap_or(&context));
                        let repeat_mode = self.state.lock().unwrap().repeat_mode == RepeatMode::All;
                        let modes = Options { shuffle, repeat: repeat_mode, repeat_track: false };
                        let (spirc, source, stops) = (spirc.clone(), source.clone(), self.stops.clone());
                        tokio::spawn(async move {
                            if let Err(e) = load_context(&spirc, &source, &stops, context, track, modes).await {
                                log::warn!("didn't play: {e}");
                                source.app_data.lock().unwrap().notice = Some("Couldn't play that");
                            }
                        });
                    }
                    Some(PlayerCommand::ShowDevices) => drop(tokio::spawn(devices::ask_cluster(session.clone(), clusters_tx.clone()))),
                    Some(PlayerCommand::MoveTo(to)) if to == self.id => {
                        incoming = Incoming::new(&self.state.lock().unwrap());
                        if let Err(e) = spirc.transfer(None) {
                            log::warn!("didn't bring the song: {e}");
                        }
                    }
                    Some(PlayerCommand::MoveTo(to)) => {
                        let remote = self.state.lock().unwrap().remote.is_some();
                        let from = if remote { elsewhere.active_device_id.clone() } else { self.id.clone() };
                        tokio::spawn(devices::move_to(session.clone(), from, to, self.app_data.clone()));
                    }
                    Some(command) => {
                        let now = self.state.lock().unwrap().clone();
                        if now.remote.is_some() {
                            self.send_to_other(&session, &command, &now, elsewhere.active_device_id.clone());
                            continue;
                        }
                        if matches!(command, PlayerCommand::NextTrack | PlayerCommand::Previous | PlayerCommand::Seek(_)) {
                            self.clock.cut_short();
                        }
                        // stopped on another device and nobody kept the song: the TV takes over from where it was
                        let orphan = published.borrow().is_none() && !now.uri.is_empty();
                        let done = match command {
                            PlayerCommand::PlayPause | PlayerCommand::NextTrack | PlayerCommand::Previous | PlayerCommand::Seek(_) if orphan => take_over(&spirc, &command, &now),
                            PlayerCommand::Shuffle | PlayerCommand::RepeatKey | PlayerCommand::AddToQueue(_) if published.borrow().is_none() => {
                                self.app_data.lock().unwrap().notice = Some("Play something first");
                                continue;
                            }
                            _ => run_command(&spirc, &command, &now),
                        };
                        match done {
                            Ok(()) if matches!(command, PlayerCommand::AddToQueue(_)) => self.app_data.lock().unwrap().notice = Some("Added to queue"),
                            Ok(()) => {}
                            Err(e) => log::warn!("command failed: {e}"),
                        }
                    }
                },
                Some(new) = next_account(&mut self.discovery) => {
                    // the phone sends the account again on every pick; if it's the same, the session will do
                    if new.username.as_deref() == Some(session.username().as_str()) && !session.is_invalid() {
                        continue;
                    }
                    self.count_the_last(&session, &mut play_count).await;
                    let _ = spirc.shutdown();
                    let _ = tokio::time::timeout(Duration::from_secs(3), &mut task).await;
                    return Ok(Ending::OtherAccount(new));
                }
            }
        }
    }

    fn plays_here(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.playing && state.remote.is_none()
    }

    /// The report ready to send; None if nothing ended or if it is turned off.
    fn clusters_tx(&self, session: &Session, listen: Option<Listen>) -> Option<impl Future<Output = ()> + Send + use<>> {
        let listen = listen.filter(|_| self.settings.is_on(Item::CountOnSpotify))?;
        let state = self.state.lock().unwrap();
        let modes = Modes {
            kbps: match self.settings.quality() {
                Bitrate::Bitrate96 => 96,
                Bitrate::Bitrate160 => 160,
                Bitrate::Bitrate320 => 320,
            },
            shuffle: state.shuffle,
            repeat_one: state.repeat_mode == RepeatMode::One,
            repeat_all: state.repeat_mode == RepeatMode::All,
        };
        Some(play_count::notify(session.clone(), listen, modes))
    }

    /// Before leaving or switching accounts: the song in progress counts too, on the account that heard it.
    async fn count_the_last(&self, session: &Session, play_count: &mut PlayCount) {
        if let Some(notice_text) = self.clusters_tx(session, play_count.close(false)) {
            let _ = tokio::time::timeout(Duration::from_secs(2), notice_text).await;
        }
    }

    fn store_resume(&self, counted: Option<(i64, u32)>) {
        if let Some(file) = resume::file()
            && self.plays_here()
        {
            resume::store_result(&file, &self.state.lock().unwrap(), counted);
        }
    }

    fn note_stop(&self) {
        let (uri, position, duration, remote) = {
            let state = self.state.lock().unwrap();
            (state.uri.clone(), state.position_now(), state.duration_ms, state.remote.clone())
        };
        if remote.is_none() && uri.starts_with("spotify:episode:") && position > 0 {
            self.stops.lock().unwrap().note(&uri, position, duration);
        }
    }
}

/// Stopped or closed because the person wanted to: if it opens again, it stays quiet.
pub fn forget_resume() {
    if let Some(file) = resume::file() {
        let _ = std::fs::remove_file(file);
    }
}

/// Without a network announcement no account comes this way.
async fn next_account(discovery: &mut Option<Discovery>) -> Option<Credentials> {
    match discovery {
        Some(discovery) => discovery.next().await,
        None => std::future::pending().await,
    }
}

async fn profile(session: Session, state: Arc<Mutex<State>>) {
    let user = session.username();
    let reply = session.spclient().get_user_profile(&user, None, None).await;
    let profile: Option<Value> = reply.ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let mut state = state.lock().unwrap();
    // the account type arrives right after connecting; by now it's here
    state.premium = session.get_user_attribute("type").is_some_and(|kind| kind == "premium");
    // without an answer what was on screen stays
    let Some(profile) = profile else { return };
    if let Some(name) = profile["name"].as_str() {
        state.account = name.to_owned();
    }
    state.photo = profile["image_url"].as_str().filter(|url| url.starts_with("https://")).unwrap_or_default().to_owned();
    state.followers = profile["followers_count"].as_u64().unwrap_or(0) as u32;
}

enum Ending {
    /// with what was playing, to resume from there
    Dropped(Option<Arc<PlaybackSnapshot>>),
    Restart(Option<Arc<PlaybackSnapshot>>),
    OtherAccount(Credentials),
    Leave,
    /// the screen closed
    Close,
}

#[cfg(test)]
mod tests;
