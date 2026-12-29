//! Now playing: cover, lyrics or queue, progress and buttons. When nobody touches it, the controls go away and the music stays.
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use sdl2::rect::Rect;

use super::lyrics::{LyricsView, current_verse};
use super::controls::{Layout, step_down};
use super::pieces::{Stage, TRACK_LINE, rect_of, grow, ease, scroll_to};
use super::theme::{DIM_TEXT, Smooth, TEXT};
use crate::canvas::Canvas;
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Pace, Key};
use crate::settings::Item;
use crate::app_data::{Load, Card, Lyrics, SongInfo, Request};
use crate::drawing::{Weight, with_alpha, icon};
use crate::language::t;
use crate::images::Shape;
use crate::spotify::{PlayerCommand, State, QueueChange};

const SKIP_MS: i32 = 10_000;
const REST: Duration = Duration::from_secs(15);
/// While paused the person may still be looking at the buttons.
const REST_PAUSED: Duration = Duration::from_secs(300);
const SONG_CHANGE_S: f32 = 0.55;
/// Slow internet: after this the new cover comes in empty anyway.
/// The old cover leaves spinning and the new one comes in, like on the desktop.
const EXIT_S: f32 = 0.3;
const ENTER_S: f32 = 0.54;
const PREFETCH_CANVAS: Duration = Duration::from_secs(15);
const COVER_WAIT: Duration = Duration::from_millis(2500);
/// How long a cover takes to light up after downloading.
const FADE_IN: Duration = Duration::from_millis(200);
/// Idle on a verse, focus goes back to the buttons and the lyrics move again.
const VERSE_TIME: Duration = Duration::from_secs(12);
/// A song that didn't open within this won't open.
const OPEN_WAIT: Duration = Duration::from_secs(15);

pub const PLAY_PAUSE: usize = 2;
const REPEAT: usize = 4;
pub const LIKE: usize = 5;
pub const LYRICS: usize = 6;
pub const QUEUE: usize = 7;
pub const DEVICES: usize = 8;
pub const MORE: usize = 9;
/// only shows when the song has a video
pub const VIDEO_CLIP: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayingFocus {
    Button(usize),
    Progress,
    /// the queue row, and whether it's on its three dots
    Queue(usize, bool),
    /// choosing which verse the song goes on from
    Verse(usize),
}

impl Default for PlayingFocus {
    fn default() -> Self {
        Self::Button(PLAY_PAUSE)
    }
}

pub struct NowPlaying {
    pub focus: PlayingFocus,
    /// the right side shows the queue instead of the lyrics
    pub show_queue: bool,
    /// neither lyrics nor queue: the column goes to the middle of the screen
    pub cover_only: bool,
    /// 1: the column is already in the middle
    center: Smooth,
    /// what the person chose and hasn't started yet, with the `changes` of that moment
    pub opening: Option<(Card, u32, Instant)>,
    /// timed lyrics that are on screen
    sung: Option<Arc<Lyrics>>,
    /// transport button the focus came down from, so ▲ goes back to it
    above_button: usize,
    /// button the focus entered the lyrics from, so ◀ goes back to it
    pub output: usize,
    verse_hint: bool,
    /// average volume and how swollen the cover is from the beat
    volume: f32,
    beat: Smooth,
    /// the song's video, moving behind everything
    canvas: Option<Canvas>,
    canvas_asked: String,
    /// song left without video for lack of memory
    canvas_denied: String,
    /// uri of the next one, with its video already requested
    canvas_prefetched: String,
    /// degrees of the cover's frame, how square it became on pause and where the background is
    frame_angle: f32,
    squareness: Smooth,
    drift: f32,
    /// degrees of the play button
    pub spin: f32,
    /// the queue is on screen in place of the lyrics
    pub queue_visible: bool,
    lyrics: LyricsView,
    scroll: Smooth,
    /// uri of what already had lyrics and details requested
    asked: String,
    queue_asked: Vec<String>,
    /// previous cover and when it changed
    covers: (String, String, Instant),
    /// the song on screen and when it came in
    song: (String, Instant),
    pub touched_at: Instant,
    /// 1: controls off screen
    resting: Smooth,
    pub wave: Smooth,
}

impl Default for NowPlaying {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            focus: PlayingFocus::default(),
            show_queue: false,
            cover_only: false,
            center: Smooth::default(),
            opening: None,
            sung: None,
            above_button: PLAY_PAUSE,
            output: LYRICS,
            verse_hint: false,
            volume: 0.0,
            beat: Smooth::default(),
            canvas: None,
            canvas_asked: String::new(),
            canvas_denied: String::new(),
            canvas_prefetched: String::new(),
            frame_angle: 0.0,
            squareness: Smooth::default(),
            drift: 0.0,
            spin: 0.0,
            queue_visible: false,
            lyrics: LyricsView::default(),
            scroll: Smooth::default(),
            asked: String::new(),
            queue_asked: Vec::new(),
            covers: (String::new(), String::new(), now),
            song: (String::new(), now),
            touched_at: now,
            resting: Smooth::default(),
            wave: Smooth::default(),
        }
    }
}

impl NowPlaying {
    pub fn in_queue(&self) -> bool {
        matches!(self.focus, PlayingFocus::Queue(..))
    }

    pub(super) fn drop_canvas(&mut self) {
        if let Some(canvas) = self.canvas.take() {
            self.canvas_denied.clone_from(&canvas.uri);
        }
    }

    #[cfg(debug_assertions)]
    pub fn canvas_visible(&self) -> bool {
        self.canvas.as_ref().is_some_and(|v| v.visible >= 1.0)
    }

    #[cfg(debug_assertions)]
    pub fn get_tired(&mut self) {
        self.touched_at = Instant::now().checked_sub(REST_PAUSED * 2).unwrap_or(self.touched_at);
    }

    pub fn shows_lyrics(&self) -> bool {
        !self.cover_only && !self.show_queue
    }

    #[cfg(test)]
    pub fn by_letter(&mut self, lyrics: Lyrics) {
        self.sung = Some(Arc::new(lyrics));
    }

    pub fn hidden(&self) -> bool {
        self.resting.0 > 0.6
    }
}

impl Interface {
    pub(super) fn playing_key(&mut self, key: Key) {
        if self.state.lock().unwrap().title.is_empty() {
            if matches!(key, Key::Left) {
                self.open_menu();
            } else if key == Key::Ok && self.playing.opening.is_none() {
                self.notify("Looking for another device…");
                self.send(PlayerCommand::PlayPause);
            }
            return;
        }
        let in_queue = self.state.lock().unwrap().queue.len();
        let shows_lyrics = self.playing.shows_lyrics();
        let last_one = if self.video_clip().is_some() { VIDEO_CLIP } else { MORE };
        let focus = &mut self.playing.focus;
        match (*focus, key) {
            (_, Key::Menu) if !matches!(focus, PlayingFocus::Queue(..)) => self.playing_options(),
            (PlayingFocus::Progress, Key::Down) => *focus = PlayingFocus::default(),
            (PlayingFocus::Progress, Key::Left) => self.send(PlayerCommand::Seek(-SKIP_MS)),
            (PlayingFocus::Progress, Key::Right) => self.send(PlayerCommand::Seek(SKIP_MS)),
            (PlayingFocus::Progress, Key::Ok) => self.send(PlayerCommand::PlayPause),
            (PlayingFocus::Button(i), Key::Up) => *focus = if i >= LIKE { PlayingFocus::Button(self.playing.above_button) } else { PlayingFocus::Progress },
            (PlayingFocus::Button(i), Key::Down) if i < LIKE => {
                *focus = PlayingFocus::Button(step_down(i));
                self.playing.above_button = i;
            }
            (PlayingFocus::Button(_), Key::Down) => {}
            (PlayingFocus::Button(0 | LIKE), Key::Left) => self.open_menu(),
            // at the end of each row, ▶ enters what is beside it: the queue or the lyrics
            (PlayingFocus::Button(i), Key::Right) if i == REPEAT || i >= last_one => {
                if self.playing.queue_visible && !self.playing.cover_only && in_queue > 0 {
                    *focus = PlayingFocus::Queue(0, false);
                } else if shows_lyrics {
                    self.enter_lyrics(i);
                }
            }
            (PlayingFocus::Verse(i), _) => self.verse_key(i, key),
            (PlayingFocus::Button(i), Key::Left) => *focus = PlayingFocus::Button(i - 1),
            (PlayingFocus::Button(i), Key::Right) => {
                *focus = PlayingFocus::Button(i + 1);
                if (i + 1 == REPEAT || i + 1 == last_one) && shows_lyrics && self.playing.sung.is_some() && !self.playing.verse_hint {
                    self.playing.verse_hint = true;
                    self.notify("▶ again picks a line");
                }
            }
            (PlayingFocus::Button(i), Key::Ok) => self.press(i),
            (PlayingFocus::Queue(i, _), Key::Up) => *focus = PlayingFocus::Queue(i.saturating_sub(1), false),
            (PlayingFocus::Queue(i, _), Key::Down) if i + 1 < in_queue => *focus = PlayingFocus::Queue(i + 1, false),
            (PlayingFocus::Queue(..), Key::Down) => {}
            (PlayingFocus::Queue(i, _), Key::Right) => *focus = PlayingFocus::Queue(i, true),
            (PlayingFocus::Queue(i, true), Key::Left) => *focus = PlayingFocus::Queue(i, false),
            (PlayingFocus::Queue(..), Key::Left) => *focus = PlayingFocus::Button(QUEUE),
            (PlayingFocus::Queue(i, false), Key::Ok) => self.send(PlayerCommand::QueueChange(QueueChange::PlayNow(i))),
            (PlayingFocus::Queue(i, _), Key::Ok | Key::Menu) => self.queue_options(i),
            _ => {}
        }
    }

    fn lyrics_ms(&self) -> u32 {
        // the same lead as the desktop: the eye expects to see the word a touch before hearing it
        (self.position_now + 80.0 - f64::from(self.settings.lyrics_offset_ms())).max(0.0) as u32
    }

    /// Starts at the verse being sung; in the middle of a pause, at the last one before it.
    fn enter_lyrics(&mut self, output: usize) {
        let Some(lyrics) = self.playing.sung.clone() else { return };
        let with_text = |i: &usize| !lyrics.verses[*i].text.is_empty();
        let current = current_verse(&lyrics, self.lyrics_ms()).unwrap_or(0);
        if let Some(verse) = (0..=current).rev().find(with_text).or_else(|| (current + 1..lyrics.verses.len()).find(with_text)) {
            (self.playing.focus, self.playing.output) = (PlayingFocus::Verse(verse), output);
        }
    }

    fn verse_key(&mut self, verse: usize, key: Key) {
        // the song changed and the lyrics left the screen
        let Some(lyrics) = self.playing.sung.clone() else { return self.playing.focus = PlayingFocus::default() };
        let with_text = |i: &usize| lyrics.verses.get(*i).is_some_and(|v| !v.text.is_empty());
        let new_value = match key {
            Key::Up => (0..verse).rev().find(with_text),
            Key::Down => (verse + 1..lyrics.verses.len()).find(with_text),
            Key::Left => return self.playing.focus = PlayingFocus::Button(self.playing.output),
            Key::Ok => {
                let Some(chosen) = lyrics.verses.get(verse) else { return self.playing.focus = PlayingFocus::default() };
                let target_ms = i64::from(chosen.start_ms) + i64::from(self.settings.lyrics_offset_ms());
                return self.send(PlayerCommand::Seek((target_ms - self.position_now as i64) as i32));
            }
            _ => None,
        };
        self.playing.focus = PlayingFocus::Verse(new_value.unwrap_or(verse));
    }

    fn press(&mut self, button: usize) {
        match button {
            0 => self.send(PlayerCommand::Shuffle),
            1 => self.send(PlayerCommand::Previous),
            PLAY_PAUSE => self.send(PlayerCommand::PlayPause),
            3 => self.send(PlayerCommand::NextTrack),
            REPEAT => self.send(PlayerCommand::RepeatKey),
            LIKE => {
                let uri = self.state.lock().unwrap().uri.clone();
                let liked_one = self.app_data.lock().unwrap().saved_items.get(&uri).copied();
                if let Some(yes) = liked_one {
                    self.ask(Request::SetSaved(uri, !yes));
                }
            }
            LYRICS => (self.playing.cover_only, self.playing.show_queue) = (self.playing.shows_lyrics(), false),
            DEVICES => self.show_devices(),
            QUEUE => {
                (self.playing.cover_only, self.playing.show_queue) = (false, true);
                if !self.state.lock().unwrap().queue.is_empty() {
                    self.playing.focus = PlayingFocus::Queue(0, false);
                }
            }
            VIDEO_CLIP => self.watch_video(),
            _ => self.playing_options(),
        }
    }

    pub(super) fn has_video(&self, uri: &str) -> bool {
        let app_data = self.app_data.lock().unwrap();
        app_data.video_clip.0 == uri && !app_data.video_clip.1.is_empty()
    }

    /// The video of what is playing.
    fn video_clip(&self) -> Option<String> {
        let uri = self.state.lock().unwrap().uri.clone();
        self.has_video(&uri).then(|| self.app_data.lock().unwrap().video_clip.1.clone())
    }

    fn watch_video(&mut self) {
        let Some(video_clip) = self.video_clip() else { return };
        let (playing, title) = { let e = self.state.lock().unwrap(); (e.playing, e.title.clone()) };
        // on Android this app stays alive behind the other, and both would play. On LG it closes, and it only comes back by itself if it was playing
        if playing && !cfg!(webos) {
            self.send(PlayerCommand::PlayPause);
        }
        self.notify("Opening the video…");
        self.ask(Request::WatchVideo(video_clip, title));
    }

    /// Lyrics, like, album and queue of what just started.
    fn ask_for_playing(&mut self, state: &State) {
        if self.playing.asked != state.uri {
            self.playing.asked.clone_from(&state.uri);
            // the chosen verse belonged to the previous song
            self.playing.sung = None;
            if matches!(self.playing.focus, PlayingFocus::Verse(_) | PlayingFocus::Button(VIDEO_CLIP)) {
                self.playing.focus = PlayingFocus::default();
            }
            if state.uri.starts_with("spotify:track:") {
                let song = SongInfo {
                    id: state.id.clone(),
                    title: state.title.clone(),
                    artist: state.artist.clone(),
                    album: state.album.clone(),
                    duration_ms: state.duration_ms,
                };
                self.ask(Request::Lyrics(song, self.settings.is_on(Item::LyricsSources)));
                self.ask(Request::VideoClip(state.uri.clone()));
            }
            self.ask(Request::NowDetails(state.uri.clone()));
            self.ask(Request::IsSaved(state.uri.clone()));
        }
        let queue: Vec<String> = state.queue.iter().map(|f| f.uri.clone()).collect();
        if self.playing.queue_asked != queue && !queue.is_empty() {
            self.ask(Request::Queue(queue.clone()));
            self.playing.queue_asked = queue;
        }
    }

    /// What to show: what plays or, until it starts, what the person just chose.
    pub(super) fn on_screen(&mut self, state: &State) -> State {
        let arrived = |(_, changes, since): &(Card, u32, Instant)| *changes != state.changes || since.elapsed() > OPEN_WAIT || state.offline;
        if self.playing.opening.as_ref().is_some_and(arrived) {
            self.playing.opening = None;
        }
        let mut shows = state.clone();
        if let Some((chosen, ..)) = &self.playing.opening {
            (shows.uri, shows.id, shows.album) = Default::default();
            (shows.title, shows.artist, shows.cover) = (chosen.title.clone(), chosen.subtitle.clone(), chosen.cover.clone());
            (shows.duration_ms, shows.playing) = (chosen.duration_ms, false);
            self.position_now = 0.0;
            self.set_pace(Pace::Calm);
        }
        shows.cover = large_cover(&shows.cover);
        shows
    }

    fn nothing_playing(&mut self, c: &mut Stage) -> Result<()> {
        let (width, middle) = (c.p.width, c.p.height / 2);
        let circle = rect_of(width / 2 - 70, middle - 270, 140, 140);
        c.p.rounded(circle, 70, self.theme.surface)?;
        c.p.text_centered(icon::SONG, circle, 72, Weight::Icon, self.theme.primary)?;
        c.p.text_centered(t("Nothing playing"), rect_of(0, middle - 100, width, 90), 56, Weight::Bold, TEXT)?;
        c.p.text_centered(t("Pick a song here or on your phone"), rect_of(0, middle - 5, width, 60), 32, Weight::Normal, DIM_TEXT)?;
        let name = t("Bring over what is playing elsewhere");
        let room = c.p.measure_text(name, 32, Weight::Bold) + 150;
        let focused = self.in_content();
        self.button(c, icon::PLAY, name, rect_of((width - room) / 2, middle + 90, room, 80), Hit::Button(PLAY_PAUSE), focused)
    }

    pub(super) fn draw_playing(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let state = &self.on_screen(state);
        if state.title.is_empty() {
            return self.nothing_playing(c);
        }
        if !state.uri.is_empty() {
            self.ask_for_playing(state);
        }
        let animate = self.settings.animate();
        let wait = if state.playing { REST } else { REST_PAUSED };
        let rest = self.in_content() && self.playing.touched_at.elapsed() > wait;
        if self.playing.resting.fraction(if rest { 1.0 } else { 0.0 }, c.dt, if rest { 5.0 } else { 18.0 }) {
            self.set_pace(Pace::Lively);
        }
        if self.playing.center.fraction(if self.playing.cover_only { 1.0 } else { 0.0 }, c.dt, 11.0) {
            self.set_pace(Pace::Lively);
        }
        let (resting, center) = (self.playing.resting.0, self.playing.center.0);
        let layout = Layout::new(c.p.width, c.p.height);
        self.change_cover(c, state, layout.cover);
        let swapped = if animate { ease(self.playing.covers.2, SONG_CHANGE_S) } else { 1.0 };
        let entered = if animate { ease(self.playing.song.1, SONG_CHANGE_S) } else { 1.0 };
        if swapped.min(entered) < 1.0 {
            self.set_pace(Pace::Lively);
        }
        self.draw_backdrop(c, state, swapped, resting)?;

        // with lyrics or queue beside it the column stays on the left; with only the cover, in the middle
        let x = layout.x + ((c.p.width / 2 - layout.column / 2 - layout.x) as f32 * center) as i32;
        let full_height = c.p.height - 2 * MARGIN_Y;
        // at rest the controls leave and the column goes down to the middle of the height; the lyrics beside it stay still.
        // The cover still drifts a few pixels very slowly, starting from zero, so it doesn't burn into an OLED TV
        let stop = self.playing.touched_at.elapsed().saturating_sub(wait).as_secs_f32();
        let drift_px = (stop / 40.0).sin() * 10.0 * resting;
        let lowered = (layout.space_below(c.p.height) as f32 * resting) as i32;
        let area = rect_of(x + (layout.column - layout.cover) / 2, MARGIN_Y + lowered + drift_px.round() as i32, layout.cover, layout.cover);
        let prepared = layout.cover;
        let beat = self.beat(c, state);
        self.draw_cover(c, state, grow(area, (beat * 16.0) as i32), prepared, swapped, resting)?;
        self.draw_name(c, state, rect_of(x, area.bottom() + 22, layout.column, layout.name), layout.with_album, entered)?;

        if center < 0.98 {
            let xd = layout.x + layout.column + 96;
            let before = c.p.offset;
            c.p.offset.0 += ((c.p.width - xd) as f32 * center) as i32;
            self.draw_right(c, state, rect_of(xd, MARGIN_Y, c.p.width - MARGIN_X - xd, full_height))?;
            c.p.offset = before;
        }
        self.draw_controls(c, state, &layout, x, lowered, 1.0 - resting)
    }

    fn wants_canvas(&self) -> bool {
        self.settings.is_on(Item::Canvas) && self.settings.animate() && !self.settings.black_background()
    }

    pub(super) fn forget_canvas(&mut self) {
        if let Some(canvas) = &mut self.playing.canvas {
            canvas.forget();
        }
    }

    /// Blurred cover filling the screen, moving slowly, and the Canvas on top when the song has one.
    fn draw_backdrop(&mut self, c: &mut Stage, state: &State, swapped: f32, resting: f32) -> Result<()> {
        if self.settings.black_background() {
            return Ok(());
        }
        if self.settings.animate() && state.playing {
            self.playing.drift += c.dt * 0.16;
        }
        let (t, l, a) = (self.playing.drift, c.p.width as f32, c.p.height as f32);
        // two copies moving at different paces: the color blobs mix without repeating
        let place = |phase: f32, size: f32| {
            let (width, height) = (l * size, a * size);
            let moves = (size - 1.0) * 0.46;
            let (x, y) = ((t + phase).sin() * l * moves, (t * 0.77 + phase * 2.0).cos() * a * moves);
            rect_of(((l - width) / 2.0 + x) as i32, ((a - height) / 2.0 + y) as i32, width as i32, height as i32)
        };
        for (url, alpha) in [(self.playing.covers.0.clone(), 1.0), (self.playing.covers.1.clone(), swapped)] {
            if alpha <= 0.0 || swapped >= 1.0 && url != self.playing.covers.1 {
                continue;
            }
            if let Some(background) = c.img.ask(&url, Shape::Backdrop) {
                c.p.copy_rotated(&mut background.texture, place(0.0, 1.35), alpha, 0.0, false)?;
                c.p.copy_rotated(&mut background.texture, place(2.1, 1.7), alpha * 0.5, 0.0, true)?;
            }
        }
        let video = self.draw_canvas(c, state)?;
        // alone with the cover the video shows more; with lyrics or queue on top, reading comes first
        let free = video * (0.04 + 0.2 * self.playing.center.0);
        c.p.cover_all(with_alpha(self.theme.background, 0.66 - free + 0.1 * resting))
    }

    /// Returns how much the video has shown up, from 0 to 1.
    fn draw_canvas(&mut self, c: &mut Stage, state: &State) -> Result<f32> {
        if !self.wants_canvas() || self.playing.canvas.as_ref().is_some_and(|v| v.uri != state.uri) {
            self.playing.canvas = None;
        }
        if self.playing.canvas.is_none() && state.uri.starts_with("spotify:track:") && self.wants_canvas() && self.playing.canvas_denied != state.uri {
            if self.playing.canvas_asked != state.uri {
                self.playing.canvas_asked.clone_from(&state.uri);
                self.ask(Request::Canvas(state.uri.clone()));
            }
            let mp4 = self.app_data.lock().unwrap().canvas_of(&state.uri).ready().filter(|mp4| !mp4.is_empty()).cloned();
            if let Some(mp4) = mp4 {
                self.playing.canvas = Some(Canvas::new_value(state.uri.clone(), mp4));
            }
        }
        self.prefetch_canvas(state);
        let Some(canvas) = self.playing.canvas.as_mut().filter(|v| v.uri == state.uri) else { return Ok(0.0) };
        let moving = canvas.draw_frame(c.p, c.dt, state.playing, 0.62)?;
        let visible = canvas.visible;
        if moving {
            self.set_pace(if visible < 1.0 { Pace::Lively } else { Pace::Calm });
        }
        Ok(visible)
    }

    /// Downloads the next song's video once this one is under way, so it doesn't fight the start of it for bandwidth.
    fn prefetch_canvas(&mut self, state: &State) {
        let Some(upcoming) = state.queue.first().filter(|f| f.uri.starts_with("spotify:track:")) else { return };
        if self.wants_canvas() && state.playing && self.playing.song.1.elapsed() > PREFETCH_CANVAS && self.playing.canvas_prefetched != upcoming.uri {
            self.playing.canvas_prefetched.clone_from(&upcoming.uri);
            self.ask(Request::Canvas(upcoming.uri.clone()));
        }
    }

    /// `prepared`: the size the cover is downloaded at, the same at rest and otherwise.
    fn draw_cover(&mut self, c: &mut Stage, state: &State, area: Rect, prepared: i32, swapped: f32, resting: f32) -> Result<()> {
        let (old_one, current) = (self.playing.covers.0.clone(), self.playing.covers.1.clone());
        let elapsed = self.playing.covers.2.elapsed().as_secs_f32();
        let swapping = self.settings.animate() && elapsed < 0.1 + ENTER_S && !old_one.is_empty();
        if swapping {
            self.set_pace(Pace::Lively);
            (self.playing.frame_angle, self.playing.squareness) = (0.0, Smooth::default());
            let leaving = (elapsed / EXIT_S).min(1.0).powi(3);
            self.loose_cover(c, &old_one, area, prepared, 1.0 - 0.85 * leaving, -90.0 * f64::from(leaving), 1.0 - leaving)?;
            let enters = ((elapsed - 0.1) / ENTER_S).clamp(0.0, 1.0);
            // goes a bit past its size and comes back
            let lap = 1.0 + 2.25 * (enters - 1.0).powi(3) + 1.25 * (enters - 1.0).powi(2);
            self.loose_cover(c, &current, area, prepared, 0.2 + 0.8 * lap, 120.0 * f64::from((1.0 - enters).powi(3)), (enters * 2.6).min(1.0))?;
        } else {
            self.live_cover(c, state, &current, area, prepared, if old_one.is_empty() { 1.0 } else { swapped })?;
        }
        if state.playing || resting == 0.0 {
            return Ok(());
        }
        // resting while paused: without this the screen looks frozen
        let disc = rect_of(area.center().x - 70, area.center().y - 70, 140, 140);
        c.p.rounded(disc, 70, with_alpha(self.theme.container, 0.85 * resting))?;
        c.p.text_centered(icon::PAUSE, disc, 76, Weight::Icon, with_alpha(self.theme.primary, resting))
    }

    fn loose_cover(&mut self, c: &mut Stage, url: &str, area: Rect, prepared: i32, size: f32, degrees: f64, alpha: f32) -> Result<()> {
        let Some(cover) = c.img.ask(url, Shape::Cookie(c.p.px(prepared).max(1) as u32)).filter(|_| alpha > 0.01) else { return Ok(()) };
        let fades = (area.width() as f32 * (size - 1.0) / 2.0) as i32;
        c.p.copy_rotated(&mut cover.texture, grow(area, fades), alpha, degrees, false)
    }

    /// While playing, the frame spins around a still picture; on pause it becomes a square.
    fn live_cover(&mut self, c: &mut Stage, state: &State, url: &str, area: Rect, prepared: i32, alpha: f32) -> Result<()> {
        let animate = self.settings.animate();
        let paused = !state.playing && self.playing.opening.is_none();
        if self.playing.squareness.fraction(if paused { 1.0 } else { 0.0 }, c.dt, 9.0) {
            self.set_pace(Pace::Lively);
        }
        let squareness = self.playing.squareness.0;
        if squareness < 1.0 {
            let mut spun = false;
            if animate && alpha >= 1.0 && let Some(photo) = c.img.ask(url, Shape::Whole(c.p.px(prepared).max(1) as u32)) {
                spun = c.p.spinning_cover(&mut photo.texture, area, prepared, f64::from(self.playing.frame_angle))?;
            }
            if !spun {
                self.cover(c, url, area, prepared, Shape::Cookie, icon::SONG, alpha)?;
            } else if state.playing {
                self.playing.frame_angle = (self.playing.frame_angle + c.dt * 8.0) % 360.0;
            }
        }
        if squareness > 0.0 {
            self.cover(c, url, area, prepared, Shape::Card, icon::SONG, alpha * squareness)?;
        }
        Ok(())
    }

    /// How far the song went above its average, from 0 to 1: the cover swells on the beat, like on the desktop.
    fn beat(&mut self, c: &Stage, state: &State) -> f32 {
        if !self.settings.animate() || !state.playing {
            self.playing.beat = Smooth::default();
            return 0.0;
        }
        // at rest there may be nothing else asking for frames
        self.set_pace(Pace::Calm);
        let volume = self.clock.volume();
        self.playing.volume += (volume - self.playing.volume) * (c.dt * 1.8).min(1.0);
        let hit = ((volume - self.playing.volume) * 4.0).clamp(0.0, 1.0);
        self.playing.beat.fraction(hit, c.dt, 16.0);
        self.playing.beat.0
    }

    /// Song, artist and album on the column's axis; what doesn't fit runs.
    fn draw_name(&mut self, c: &mut Stage, state: &State, area: Rect, with_album: bool, entered: f32) -> Result<()> {
        let (x, y, column) = (area.x, area.y + ((1.0 - entered) * 16.0) as i32, area.width() as i32);
        // playing on another device, saying where is worth more than the album
        let spot = state.remote.as_ref().map(|name| format!("{} {name}", t("Playing on")));
        let artist = if with_album { state.artist.clone() } else { state.artist_and_where() };
        let album = match &spot {
            Some(spot) if with_album => spot,
            None if with_album && state.album != state.title => state.album.as_str(),
            _ => "",
        };
        let lines = [(state.title.as_str(), 0, 46, Weight::Bold, TEXT), (&artist, 60, 31, Weight::Normal, TEXT), (album, 102, 28, if spot.is_some() { Weight::Bold } else { Weight::Normal }, if spot.is_some() { self.theme.primary } else { DIM_TEXT })];
        for (text, lowered, px, weight, color) in lines {
            let wide = c.p.measure_text(text, px, weight).min(column);
            self.marquee(c, text, x + (column - wide) / 2, y + lowered, wide, px, weight, with_alpha(color, entered * if px == 31 { 0.86 } else { 1.0 }), wide == column)?;
        }
        Ok(())
    }

    /// The previous cover stays until the new one is ready: swapping right away would leave a dark screen in between.
    fn change_cover(&mut self, c: &mut Stage, state: &State, column: i32) {
        if self.playing.song.0 != state.uri {
            self.playing.song = (state.uri.clone(), Instant::now());
            // a long name runs again
            self.focus_since = Instant::now();
        }
        if self.playing.covers.1 == state.cover {
            return;
        }
        let ready_one = |c: &mut Stage, shape| c.img.ask(&state.cover, shape).is_some_and(|cover| cover.arrived.elapsed() > FADE_IN);
        let cover = ready_one(c, Shape::Cookie(c.p.px(column).max(1) as u32));
        let background = self.settings.black_background() || ready_one(c, Shape::Backdrop);
        if cover && background || self.playing.covers.1.is_empty() || state.cover.is_empty() || self.playing.song.1.elapsed() > COVER_WAIT {
            let before = std::mem::replace(&mut self.playing.covers.1, state.cover.clone());
            (self.playing.covers.0, self.playing.covers.2) = (before, Instant::now());
        } else {
            self.set_pace(Pace::Calm);
        }
    }

    /// Lyrics or queue. A song without lyrics says so: the queue only shows when asked for.
    fn draw_right(&mut self, c: &mut Stage, state: &State, area: Rect) -> Result<()> {
        (self.playing.queue_visible, self.playing.sung) = (self.playing.show_queue, None);
        if self.playing.show_queue {
            return self.draw_queue(c, state, area);
        }
        self.no_queue();
        let (id, lyrics) = self.app_data.lock().unwrap().lyrics.clone();
        let podcast = !state.uri.starts_with("spotify:track:");
        match lyrics {
            Load::Loaded(lyrics) if id == state.id && !lyrics.verses.is_empty() => {
                if state.playing {
                    // the word fills up gradually, even with nothing else moving on screen
                    self.set_pace(Pace::Calm);
                }
                self.playing.sung = Some(lyrics.clone()).filter(|l| l.synced);
                if matches!(self.playing.focus, PlayingFocus::Verse(_)) && self.playing.touched_at.elapsed() > VERSE_TIME {
                    self.playing.focus = PlayingFocus::Button(self.playing.output);
                }
                let focus = if let PlayingFocus::Verse(i) = self.playing.focus { Some(i) } else { None };
                let mut screen = std::mem::take(&mut self.playing.lyrics);
                let ms = self.lyrics_ms();
                self.draw_lyrics(c, &mut screen, &lyrics, &state.id, ms, state.duration_ms, area, focus)?;
                self.lyrics_badge(c, &lyrics, area)?;
                self.playing.lyrics = screen;
                Ok(())
            }
            _ if state.uri.is_empty() => self.waiting_lyrics(c, area),
            _ if podcast => self.no_lyrics(c, "Podcasts have no lyrics", "", area),
            Load::Loaded(_) if id == state.id => self.no_lyrics(c, "This song has no lyrics", "", area),
            Load::Failed if id == state.id => self.no_lyrics(c, "Could not load the lyrics", "It will be looked up again next time the song plays", area),
            _ => self.waiting_lyrics(c, area),
        }
    }

    /// Where the lyrics came from and whether they move by word: explains why some fill up gradually and others don't.
    fn lyrics_badge(&mut self, c: &mut Stage, lyrics: &Lyrics, area: Rect) -> Result<()> {
        let visible = 1.0 - self.playing.resting.0;
        if lyrics.source.is_empty() || visible < 0.02 {
            return Ok(());
        }
        let moves = if !lyrics.synced {
            "not synced"
        } else if lyrics.by_word {
            "word by word"
        } else {
            "approximate timing"
        };
        let text = format!("{}, {}", lyrics.source, t(moves));
        let width = c.p.measure_text(&text, 28, Weight::Normal);
        c.p.text(&text, area.right() - width, area.bottom() - 6, width + 4, 28, Weight::Normal, with_alpha(DIM_TEXT, 0.8 * visible))?;
        Ok(())
    }

    fn no_lyrics(&self, c: &mut Stage, title: &'static str, detail: &'static str, area: Rect) -> Result<()> {
        let middle = area.center().y;
        let width = area.width() as i32;
        c.p.text_centered(icon::LYRICS, rect_of(area.x, middle - 130, width, 100), 84, Weight::Icon, with_alpha(TEXT, 0.32))?;
        c.p.text_centered(t(title), rect_of(area.x, middle - 10, width, 64), 40, Weight::Bold, with_alpha(TEXT, 0.86))?;
        if !detail.is_empty() {
            c.p.text_centered(t(detail), rect_of(area.x, middle + 54, width, 44), 28, Weight::Normal, DIM_TEXT)?;
        }
        Ok(())
    }

    fn waiting_lyrics(&mut self, c: &mut Stage, area: Rect) -> Result<()> {
        let color = with_alpha(TEXT, 0.12);
        for (i, wide) in [70, 52, 84, 46, 62].into_iter().enumerate() {
            let y = area.y + area.height() as i32 / 3 + i as i32 * 78;
            if y + 40 < area.bottom() {
                c.p.rounded(rect_of(area.x, y, area.width() as i32 * wide / 100, 38), 19, color)?;
            }
        }
        Ok(())
    }

    /// The lyrics took the queue's place: focus can't stay on a row that is gone.
    fn no_queue(&mut self) {
        self.playing.queue_visible = false;
        if self.playing.in_queue() {
            self.playing.focus = PlayingFocus::default();
        }
    }

    fn draw_queue(&mut self, c: &mut Stage, state: &State, mut area: Rect) -> Result<()> {
        // the timer's label is level with the title
        if self.sleep_timer.is_some() {
            area = rect_of(area.x, area.y + 56, area.width() as i32, area.height() as i32 - 56);
        }
        let next_ones = self.app_data.lock().unwrap().queue.1.ready().cloned().unwrap_or_default();
        let wide = c.p.text(t("Up next"), area.x, area.y, area.width() as i32, 36, Weight::Bold, TEXT)?;
        if !state.queue.is_empty() {
            c.p.text(&format!("{} {}", state.queue.len(), t("in the queue")), area.x + wide + 24, area.y + 7, 300, 28, Weight::Normal, DIM_TEXT)?;
        }
        if state.queue.is_empty() {
            c.p.text(t("This is the last one. Add more from a song's three dots"), area.x, area.y + 62, area.width() as i32, 28, Weight::Normal, DIM_TEXT)?;
            return Ok(());
        }
        let focus = if let PlayingFocus::Queue(i, more) = self.playing.focus { Some((i.min(state.queue.len() - 1), more)) } else { None };
        if let Some((i, more)) = focus {
            self.playing.focus = PlayingFocus::Queue(i, more);
        }
        let top = area.y + 64;
        // only whole rows
        let base = top + ((area.bottom() - top) / TRACK_LINE).max(1) * TRACK_LINE;
        let hit = scroll_to(self.playing.scroll.0, focus.map_or(0, |(i, _)| i), TRACK_LINE, base - top, state.queue.len());
        if self.playing.scroll.go(hit, c.dt) {
            self.set_pace(Pace::Lively);
        }
        let before = c.p.clip_within(rect_of(area.x, top, area.width() as i32, base - top));
        for (i, line) in state.queue.iter().enumerate() {
            let y = top + i as i32 * TRACK_LINE - self.playing.scroll.0 as i32;
            if !(top - TRACK_LINE..base).contains(&y) {
                continue;
            }
            let loading = Card { title: "…".into(), ..Default::default() };
            let track = next_ones.iter().find(|p| p.uri == line.uri).unwrap_or(&loading);
            let focused = self.in_content() && focus.is_some_and(|(f, _)| f == i);
            let more = focused && focus.is_some_and(|(_, more)| more);
            let area = rect_of(area.x, y, area.width() as i32, TRACK_LINE - 8);
            self.track_row(c, track, i + 1, area, (Hit::RowAt(i), Hit::More(i)), focused, more, false)?;
            if line.suggested {
                // Smart Shuffle picked it
                let badge = rect_of(area.x + 84 + 48, area.y + 46, 38, 38);
                c.p.rounded(badge, 19, self.theme.container)?;
                c.p.star(grow(badge, -6), self.theme.primary)?;
            }
        }
        c.p.clip_to(before);
        Ok(())
    }
}

/// The same cover at the largest size Spotify keeps: the list's one is small, and swapping one for the other would blink.
fn large_cover(url: &str) -> String {
    url.replace("/ab67616d00001e02", "/ab67616d0000b273").replace("/ab67616d00004851", "/ab67616d0000b273")
}
