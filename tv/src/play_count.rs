//! Counts on Spotify what played here: minutes, top songs, history and Wrapped. librespot sends none of this.
//! The same report as Materialfy for desktop (sf-player/src/engine/play_report.rs), with the fields of Spotify's desktop app.
use std::sync::LazyLock;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use librespot_core::{Session, SpotifyUri};
use librespot_metadata::audio::{AudioFileFormat, AudioItem};
use librespot_playback::player::PlayerEvent;
use librespot_protocol::extension_kind::ExtensionKind;

use crate::proto::{bytes_field, send, set_up};

const EVENTS: &str = "/gabo-receiver-service/v3/events/";
const HISTORY: &str = "/herodotus/spotify.resumption.v1.ResumePointRevisionService/CreateResumePointRevision";
// with librespot's version Spotify accepts the report and doesn't count it (librespot-org/librespot#1759)
const VERSION: (&str, i64, i64) = ("1.2.96.518", 129600518, 6005400000002005);
const SDK: &str = "0.9.4-rl-essopt-loginsend-onlinesend-bcdsend-heartbeat300.0s/30.0s-modern-payload125kB-batch100";
const NO_POSITION: u64 = u64::MAX;
/// less than this is a song that was only passed by
const MINIMUM: Duration = Duration::from_secs(1);

struct Opening {
    sequence: [u8; 20],
    app: [u8; 16],
    clock: i64,
    since: Instant,
}

static OPENING: LazyLock<Opening> =
    LazyLock::new(|| Opening { sequence: rand::random(), app: rand::random(), clock: i64::from(rand::random::<u32>()), since: Instant::now() });

/// A song that played here, whole or just a piece.
#[derive(Clone, Debug, PartialEq)]
pub struct Listen {
    pub uri: String,
    context: String,
    heard_ms: u32,
    duration_ms: u32,
    started: i64,
    finished: i64,
    /// the previous one ended by itself
    ran_on: bool,
    to_the_end: bool,
    /// no pause or seek
    whole: bool,
}

/// The player's modes when the song ended.
#[derive(Clone, Copy, Default)]
pub struct Modes {
    pub kbps: u16,
    pub shuffle: bool,
    pub repeat_one: bool,
    pub repeat_all: bool,
}

struct NowDetails {
    uri: String,
    context: String,
    started: i64,
    playing: Option<Instant>,
    heard: Duration,
    /// how much still fits since the last play: an app the TV froze hears nothing
    room: Duration,
    whole: bool,
    duration_ms: u32,
}

#[derive(Default)]
pub struct PlayCount {
    current: Option<NowDetails>,
    /// the last one that arrived, before playing
    duration: (String, u32),
    ran_on: bool,
}

fn now() -> i64 {
    std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64
}

impl NowDetails {
    fn stop_all(&mut self) {
        if let Some(since) = self.playing.take() {
            self.heard += since.elapsed().min(self.room);
        }
    }

    fn play_card(&mut self, position_now: u32) {
        self.stop_all();
        self.room = if self.duration_ms == 0 { Duration::MAX } else { Duration::from_millis(self.duration_ms.saturating_sub(position_now).into()) };
        self.playing = Some(Instant::now());
    }
}

impl PlayCount {
    /// Returns the song that just ended, if one did.
    pub fn apply(&mut self, event: &PlayerEvent, context: &str) -> Option<Listen> {
        match event {
            PlayerEvent::TrackChanged { audio_item } => {
                self.duration = (audio_item.uri.clone(), audio_item.duration_ms);
                None
            }
            PlayerEvent::Playing { track_id, position_ms, .. } => self.play_card(&track_id.to_uri(), *position_ms, context),
            PlayerEvent::Paused { .. } => {
                if let Some(current) = &mut self.current {
                    current.stop_all();
                    current.whole = false;
                }
                None
            }
            PlayerEvent::Seeked { position_ms, .. } => {
                if let Some(current) = &mut self.current {
                    current.whole = false;
                    if current.playing.is_some() {
                        current.play_card(*position_ms);
                    }
                }
                None
            }
            PlayerEvent::EndOfTrack { .. } => self.close(true),
            PlayerEvent::Stopped { .. } => self.close(false),
            _ => None,
        }
    }

    fn play_card(&mut self, uri: &str, position_now: u32, context: &str) -> Option<Listen> {
        let came_out = if self.current.as_ref().is_some_and(|a| a.uri != uri) { self.close(false) } else { None };
        let duration_ms = if self.duration.0 == uri { self.duration.1 } else { 0 };
        self.current
            .get_or_insert_with(|| NowDetails {
                uri: uri.into(),
                context: context.into(),
                started: now(),
                playing: None,
                heard: Duration::ZERO,
                room: Duration::MAX,
                whole: position_now < 1000,
                duration_ms,
            })
            .play_card(position_now);
        came_out
    }

    /// The new context only arrives after the song has started.
    pub fn fix_context(&mut self, uri: &str, context: &str) {
        if let Some(current) = self.current.as_mut().filter(|a| a.uri == uri) {
            current.context = context.into();
        }
    }

    /// When the open one started and how much of it was heard.
    pub fn partial(&self) -> Option<(i64, u32)> {
        let current = self.current.as_ref()?;
        let now = current.playing.map_or(Duration::ZERO, |since| since.elapsed().min(current.room));
        Some((current.started, (current.heard + now).as_millis() as u32))
    }

    /// The TV closed the app during this one: what had been heard adds up with the rest.
    pub fn resume_from(&mut self, uri: &str, context: &str, duration_ms: u32, (started, heard_ms): (i64, u32)) {
        let heard = Duration::from_millis(heard_ms.into());
        self.current = Some(NowDetails { uri: uri.into(), context: context.into(), started, playing: None, heard, room: Duration::MAX, whole: false, duration_ms });
    }

    /// Closes the open one: it changed, stopped, or the app is leaving.
    pub fn close(&mut self, to_the_end: bool) -> Option<Listen> {
        let mut current = self.current.take()?;
        current.stop_all();
        let ran_on = std::mem::replace(&mut self.ran_on, to_the_end);
        let whole = to_the_end && current.whole && current.duration_ms > 0;
        // the player finishes reading before the speaker finishes playing, even more so with a crossfade
        let heard_ms = if whole { current.duration_ms } else { current.heard.as_millis() as u32 };
        let finished = now();
        (whole || current.heard >= MINIMUM).then(|| Listen {
            uri: current.uri,
            context: current.context,
            heard_ms,
            duration_ms: current.duration_ms,
            started: current.started.min(finished - i64::from(heard_ms)),
            finished,
            ran_on,
            to_the_end,
            whole,
        })
    }
}

struct Audio {
    file: Vec<u8>,
    format: &'static str,
    id: Vec<u8>,
}

/// The same file choice as librespot (playback/src/player.rs).
async fn played_file(session: &Session, uri: &str, kbps: u16) -> Option<Audio> {
    use AudioFileFormat as F;
    let order = match kbps {
        96 => [F::OGG_VORBIS_96, F::MP3_96, F::OGG_VORBIS_160, F::MP3_160, F::MP3_256, F::OGG_VORBIS_320, F::MP3_320],
        320 => [F::OGG_VORBIS_320, F::MP3_320, F::MP3_256, F::OGG_VORBIS_160, F::MP3_160, F::OGG_VORBIS_96, F::MP3_96],
        _ => [F::OGG_VORBIS_160, F::MP3_160, F::OGG_VORBIS_96, F::MP3_96, F::MP3_256, F::OGG_VORBIS_320, F::MP3_320],
    };
    let uri = SpotifyUri::from_uri(uri).ok()?;
    let item = AudioItem::get_file(session, uri.clone()).await.ok()?;
    let (format, file) = order.iter().find_map(|f| Some((*f, item.files.get(f)?)))?;
    let format = match format {
        F::OGG_VORBIS_96 => "Vorbis 96 kbps",
        F::OGG_VORBIS_160 => "Vorbis 160 kbps",
        F::OGG_VORBIS_320 => "Vorbis 320 kbps",
        F::MP3_96 => "MP3 96 kbps",
        F::MP3_160 => "MP3 160 kbps",
        F::MP3_256 => "MP3 256 kbps",
        _ => "MP3 320 kbps",
    };
    let extra = session.spclient().get_metadata(ExtensionKind::AUDIO_FILES, &uri).await.ok();
    Some(Audio { file: file.0.to_vec(), format, id: extra.and_then(|b| bytes_field(&b, 4)).unwrap_or_default() })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Vec<u8> {
    text.as_bytes().as_chunks::<2>().0.iter().filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()).collect()
}

impl Listen {
    fn context(&self) -> &str {
        if self.context.is_empty() { &self.uri } else { &self.context }
    }

    /// playlist, album, artist, collection…
    fn origin(&self) -> &str {
        let context = self.context();
        if context.ends_with(":collection") { "collection" } else { context.split(':').nth(1).unwrap_or("unknown") }
    }

    fn why_started(&self) -> &'static str {
        if self.ran_on { "trackdone" } else { "clickrow" }
    }

    fn why_ended(&self) -> &'static str {
        if self.to_the_end { "trackdone" } else { "endplay" }
    }

    fn opened(&self, id: &[u8; 16]) -> Vec<u8> {
        set_up(|s| {
            s.write_string(1, "open")?;
            s.write_bytes(4, id)?;
            s.write_uint64(7, 0)?;
            s.write_bool(8, false)?;
            s.write_uint64(9, 1)?;
            [10, 11, 13].into_iter().try_for_each(|n| s.write_uint64(n, NO_POSITION))
        })
    }

    fn closed(&self, id: &[u8; 16]) -> Vec<u8> {
        set_up(|s| {
            s.write_string(1, "close")?;
            s.write_bytes(4, id)?;
            s.write_string(5, self.why_ended())?;
            s.write_string(6, self.origin())
        })
    }

    /// RawCoreStream: this is the one that adds to the minutes.
    fn summary(&self, audio: Option<&Audio>, modes: Modes, session: &str, id: &[u8; 16], stream: &[u8; 16]) -> Vec<u8> {
        set_up(|s| {
            s.write_bytes(1, id)?;
            s.write_bytes(2, &[0; 16])?;
            s.write_string(3, "")?;
            if let Some(audio) = audio {
                s.write_bytes(4, &audio.file)?;
                s.write_string(22, audio.format)?;
                if !audio.id.is_empty() {
                    s.write_string(63, &hex(&audio.id))?;
                }
            }
            s.write_string(5, "audio")?;
            s.write_string(9, self.origin())?;
            s.write_string(10, self.why_started())?;
            s.write_string(11, self.origin())?;
            s.write_string(12, self.why_ended())?;
            s.write_int64(13, self.started)?;
            s.write_int32(14, self.heard_ms as i32)?;
            s.write_int32(15, self.heard_ms as i32)?;
            [16, 17, 19, 40, 46, 50, 51, 67].into_iter().try_for_each(|n| s.write_int32(n, 0))?;
            [20, 26, 27, 42, 43].into_iter().try_for_each(|n| s.write_bool(n, false))?;
            s.write_bool(21, modes.shuffle)?;
            s.write_string(23, self.context())?;
            s.write_string(24, &self.uri)?;
            s.write_string(25, "")?;
            s.write_string(28, "context")?;
            s.write_string(29, "unknown")?;
            s.write_string(32, "none")?;
            s.write_int64(37, VERSION.2)?;
            s.write_string(38, "full")?;
            s.write_bool(39, true)?;
            s.write_string(44, "local")?;
            s.write_string(45, "boombox")?;
            s.write_bytes(53, stream)?;
            s.write_bool(54, modes.repeat_one)?;
            s.write_bool(55, modes.repeat_all)?;
            s.write_int64(56, self.finished)?;
            s.write_string(59, session)?;
            s.write_string(64, "")?;
            s.write_string(69, "boombox")?;
            s.write_string(71, "context-player")?;
            s.write_string(78, "librespot")?;
            s.write_string(79, "librespot")?;
            s.write_string(80, "computer")
        })
    }

    /// Only for a song with no pause or seek: then the segment is all of it.
    fn preview(&self, audio: Option<&Audio>, id: &[u8; 16], stream: &[u8; 16]) -> Vec<u8> {
        let heard = self.heard_ms as i32;
        set_up(|s| {
            s.write_bytes(1, id)?;
            s.write_int64(2, 0)?;
            s.write_int64(3, heard.into())?;
            s.write_int32(4, heard)?;
            s.write_string(5, self.why_started())?;
            s.write_string(6, self.why_ended())?;
            s.write_double(7, 1.0)?;
            s.write_int64(8, self.started)?;
            s.write_int64(9, self.finished)?;
            s.write_string(13, "audio")?;
            s.write_string(15, &self.uri)?;
            s.write_bool(18, true)?;
            s.write_string(19, "context")?;
            s.write_bytes(22, stream)?;
            s.write_string(25, self.context())?;
            s.write_int32(33, heard)?;
            s.write_int32(34, heard)?;
            if let Some(audio) = audio {
                s.write_string(56, audio.format)?;
            }
            s.write_string(58, "none")?;
            s.write_string(62, self.origin())?;
            s.write_string(63, self.origin())?;
            s.write_int64(73, self.started)
        })
    }

    /// For "Recently played" on the other devices.
    fn in_history(&self) -> Vec<u8> {
        let song = set_up(|s| s.write_string(6, &self.uri));
        let at = set_up(|s| {
            s.write_int64(1, self.started.div_euclid(1000))?;
            s.write_int32(2, (self.started.rem_euclid(1000) * 1_000_000) as i32)
        });
        let record = set_up(|s| {
            s.write_bytes(2, &song)?;
            s.write_bytes(3, &at)
        });
        set_up(|s| {
            s.write_string(2, "spotify:list:play-history:v1")?;
            s.write_bytes(4, &record)
        })
    }
}

/// Each event's number counts separately by name, from 1.
static NUMBERS: [(&str, AtomicI64); 3] =
    [("AudioSessionEvent", AtomicI64::new(0)), ("RawCoreStreamSegment", AtomicI64::new(0)), ("RawCoreStream", AtomicI64::new(0))];

fn envelope(session: &Session, name: &'static str, message: &[u8], at: i64) -> Vec<u8> {
    let opening = &*OPENING;
    let number = NUMBERS.iter().find(|n| n.0 == name).map_or(1, |n| n.1.fetch_add(1, Ordering::Relaxed) + 1);
    let behind = (now() - at).max(0);
    let device = session.device_id();
    let mut installation = from_hex(device);
    installation.truncate(16);
    let parts = [
        ("message", message.to_vec()),
        ("context_client_id", set_up(|s| s.write_bytes(1, &from_hex(&session.client_id())))),
        ("context_installation_id", set_up(|s| s.write_bytes(1, &installation))),
        (
            "context_application_desktop",
            set_up(|s| {
                s.write_string(1, VERSION.0)?;
                s.write_int64(2, VERSION.1)?;
                s.write_bytes(3, &opening.app)
            }),
        ),
        (
            "context_device_desktop",
            set_up(|s| {
                s.write_string(1, "linux")?;
                s.write_string(4, device)
            }),
        ),
        ("context_time", set_up(|s| s.write_int64(1, at))),
        (
            "context_monotonic_clock",
            set_up(|s| {
                s.write_int64(1, opening.clock)?;
                s.write_int64(2, (opening.since.elapsed().as_millis() as i64 - behind).max(0))
            }),
        ),
        (
            "context_sdk",
            set_up(|s| {
                s.write_string(1, SDK)?;
                s.write_string(2, "cpp")
            }),
        ),
        ("context_client_context_id", Vec::new()),
    ];
    set_up(|s| {
        s.write_string(2, name)?;
        for (name, body) in &parts {
            s.write_bytes(
                3,
                &set_up(|s| {
                    s.write_string(1, name)?;
                    s.write_bytes(2, body)
                }),
            )?;
        }
        s.write_bytes(4, &opening.sequence)?;
        s.write_int64(5, number)
    })
}

async fn clusters_tx(session: &Session, listen: &Listen, modes: Modes) -> Result<()> {
    let (id, stream): ([u8; 16], [u8; 16]) = (rand::random(), rand::random());
    let audio = played_file(session, &listen.uri, modes.kbps).await;
    let mut events = vec![envelope(session, "AudioSessionEvent", &listen.opened(&id), listen.started)];
    if listen.whole {
        events.push(envelope(session, "RawCoreStreamSegment", &listen.preview(audio.as_ref(), &id, &stream), listen.finished));
    }
    events.push(envelope(session, "AudioSessionEvent", &listen.closed(&id), listen.finished));
    let summary = listen.summary(audio.as_ref(), modes, &session.session_id(), &id, &stream);
    events.push(envelope(session, "RawCoreStream", &summary, listen.finished));
    let reply = send(session, EVENTS, &set_up(|s| events.iter().try_for_each(|e| s.write_bytes(1, e)))).await.context("minutes")?;
    if bytes_field(&reply, 1).is_some() {
        bail!("Spotify refused one of the events");
    }
    // Spotify only adds to the history from 30 s
    if listen.heard_ms >= 30_000 || listen.to_the_end {
        send(session, HISTORY, &listen.in_history()).await.context("history")?;
    }
    Ok(())
}

impl Listen {
    /// The video just watched in the web app.
    #[cfg(webos)]
    pub fn from_video(uri: &str, seen_ms: u32) -> Self {
        let finished = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64;
        Self { uri: uri.to_owned(), context: String::new(), heard_ms: seen_ms, duration_ms: 0, started: finished - i64::from(seen_ms), finished, ran_on: false, to_the_end: false, whole: false }
    }
}

pub async fn notify(session: Session, listen: Listen, modes: Modes) {
    match clusters_tx(&session, &listen, modes).await {
        Ok(()) => log::info!("counted on Spotify: {} s", listen.heard_ms / 1000),
        Err(e) => log::warn!("not counted on Spotify: {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
    const B: &str = "spotify:track:6fPALIGFkjmlHKuiiZLRl6";

    fn go_back(play_count: &mut PlayCount, seconds: u64) {
        let current = play_count.current.as_mut().unwrap();
        current.playing = current.playing.map(|t| t - Duration::from_secs(seconds));
    }

    fn uri(u: &str) -> SpotifyUri {
        SpotifyUri::from_uri(u).unwrap()
    }

    fn pause_at(play_count: &mut PlayCount) {
        play_count.apply(&PlayerEvent::Paused { play_request_id: 1, track_id: uri(A), position_ms: 0 }, "");
    }

    #[test]
    fn a_pause_does_not_count_and_skipping_closes_the_previous() {
        let mut play_count = PlayCount { duration: (A.into(), 200_000), ..Default::default() };
        assert_eq!(play_count.play_card(A, 0, "spotify:playlist:p"), None);
        go_back(&mut play_count, 40);
        pause_at(&mut play_count);
        assert_eq!(play_count.play_card(A, 40_000, ""), None);
        go_back(&mut play_count, 20);
        let listen = play_count.play_card(B, 0, "").unwrap();
        assert_eq!((listen.heard_ms / 1000, listen.whole, listen.to_the_end, listen.origin()), (60, false, false, "playlist"));
        assert_eq!(play_count.play_card(A, 0, ""), None, "one that was only passed by doesn't count");
    }

    #[test]
    fn a_whole_song_counts_its_length_and_a_frozen_one_never_more() {
        let mut play_count = PlayCount { duration: (A.into(), 200_000), ..Default::default() };
        play_count.play_card(A, 0, "");
        go_back(&mut play_count, 193);
        let end = play_count.apply(&PlayerEvent::EndOfTrack { play_request_id: 1, track_id: uri(A) }, "").unwrap();
        assert_eq!((end.heard_ms, end.whole, end.why_started(), end.why_ended()), (200_000, true, "clickrow", "trackdone"));
        play_count.play_card(A, 150_000, "");
        go_back(&mut play_count, 9_000);
        let frozen = play_count.close(false).unwrap();
        assert_eq!((frozen.heard_ms, frozen.why_started()), (50_000, "trackdone"));
        assert_eq!(play_count.close(false), None, "doesn't count twice");
    }

    #[test]
    fn closed_by_the_tv_midway_adds_up_with_the_rest() {
        let mut before = PlayCount { duration: (A.into(), 200_000), ..Default::default() };
        before.play_card(A, 0, "spotify:playlist:p");
        go_back(&mut before, 70);
        let partial = before.partial().unwrap();
        let mut after = PlayCount::default();
        after.resume_from(A, "spotify:playlist:p", 200_000, partial);
        after.duration = (A.into(), 200_000);
        assert_eq!(after.play_card(A, 70_000, ""), None);
        go_back(&mut after, 30);
        let listen = after.close(true).unwrap();
        assert_eq!((listen.heard_ms / 1000, listen.whole, listen.origin()), (100, false, "playlist"));
    }

    #[test]
    fn the_summary_carries_the_song_and_the_time() {
        let listen = Listen { uri: A.into(), context: String::new(), heard_ms: 61_000, duration_ms: 200_000, started: 1_790_000_000_250, finished: 1_790_000_061_250, ran_on: false, to_the_end: false, whole: false };
        let summary = listen.summary(None, Modes::default(), "s", &[1; 16], &[2; 16]);
        assert_eq!(bytes_field(&summary, 24).unwrap(), A.as_bytes());
        assert_eq!(bytes_field(&summary, 9).unwrap(), b"track");
        assert_eq!(crate::proto::number(&summary, 14), 61_000);
        assert_eq!(bytes_field(&listen.in_history(), 2).unwrap(), b"spotify:list:play-history:v1");
    }
}
