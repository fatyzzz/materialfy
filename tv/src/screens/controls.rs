//! Left column of the Now Playing screen, on its axis: progress, transport, extras and the focused button's name.
use anyhow::Result;
use sdl2::rect::Rect;

use super::pieces::{Stage, rect_of, grow, time_text};
use super::theme::{DIM_TEXT, TEXT, mix};
use super::playing::{VIDEO_CLIP, LIKE, PlayingFocus, PLAY_PAUSE};
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Pace, SleepTimer, SHORT_SCREEN};
use crate::drawing::{Weight, with_alpha, icon};
use crate::language::t;
use crate::spotify::{State, RepeatMode};
use std::time::Instant;

const TIME_WIDTH: i32 = 92;
const LABEL: i32 = 38;

/// Where everything goes. From the bottom up: what is left belongs to the cover.
pub struct Layout {
    /// as wide as the button row or the cover, whichever is larger: everything ends at the same edge
    pub column: i32,
    pub cover: i32,
    /// start of the column when lyrics or queue are beside it
    pub x: i32,
    /// height of the name, the artist and, if it fits, the album
    pub name: i32,
    pub with_album: bool,
    progress: i32,
    transport: i32,
    /// name of the focused button, between the two rows: close to either one
    label: i32,
    extras: i32,
    /// side of the regular button, of play and of the extras
    button: i32,
    play_card: i32,
    extra: i32,
    gap: i32,
}

impl Layout {
    /// How far cover and name go down to sit in the middle of the height when the controls leave.
    pub fn space_below(&self, height: i32) -> i32 {
        ((height - self.cover - 22 - self.name) / 2 - MARGIN_Y).max(0)
    }

    pub fn new(width: i32, height: i32) -> Self {
        let short_screen = height < SHORT_SCREEN;
        let (button, play_card, extra, gap) = if short_screen { (60, 80, 56, 10) } else { (86, 112, 70, 16) };
        let name = if short_screen { 104 } else { 142 };
        let extras = height - MARGIN_Y - extra;
        let label = extras - LABEL - 6;
        let transport = label - if short_screen { 2 } else { 6 } - play_card;
        let progress = transport - 32;
        let cover = progress - 30 - name - 22 - MARGIN_Y;
        let column = (4 * (button + gap) + play_card).max(cover);
        Self { column, cover, x: (width * 7 / 100).max(MARGIN_X), name, with_album: !short_screen, progress, transport, label, extras, button, play_card, extra, gap }
    }
}

impl Interface {
    /// `x`: start of the column. `drop`: how far the controls have left for the resting view.
    pub(super) fn draw_controls(&mut self, c: &mut Stage, state: &State, layout: &Layout, x: i32, lowered: i32, visible: f32) -> Result<()> {
        self.draw_sleep(c, state.offline, visible)?;
        if visible < 0.02 {
            return Ok(());
        }
        self.draw_progress(c, state, x, layout.progress + lowered, layout.column, visible)?;
        let liked_one = self.app_data.lock().unwrap().saved_items.get(&state.uri).copied().unwrap_or(false);
        let repeat_mode = if state.repeat_mode == RepeatMode::One { icon::REPEAT_ONE } else { icon::REPEAT };
        let opening = self.playing.opening.is_some();
        let buttons = [
            (icon::SHUFFLE, state.shuffle, ["Shuffle", "Shuffle on", "Smart Shuffle"][usize::from(state.shuffle) + usize::from(state.smart)]),
            (icon::PREVIOUS, false, "Previous"),
            (if state.playing { icon::PAUSE } else { icon::PLAY }, false, if opening { "Opening…" } else if state.playing { "Pause" } else { "Play" }),
            (icon::NEXT, false, "Next"),
            (repeat_mode, state.repeat_mode != RepeatMode::Off, ["Repeat", "Repeating all", "Repeating this one"][state.repeat_mode as usize]),
            (icon::LIKED, liked_one, if liked_one { "Liked" } else { "Like" }),
            (icon::LYRICS, !self.playing.cover_only && !self.playing.queue_visible, if self.playing.shows_lyrics() { "Cover only" } else { "Lyrics" }),
            (icon::QUEUE, !self.playing.cover_only && self.playing.queue_visible, "Queue"),
            (icon::DEVICE, state.remote.is_some(), "Devices"),
            (icon::MORE, false, "More options"),
            (icon::VIDEO_CLIP, false, "Watch the video"),
        ];
        let how_many = if self.has_video(&state.uri) { buttons.len() } else { VIDEO_CLIP };
        let middle = x + layout.column / 2;
        let transport = 4 * (layout.button + layout.gap) + layout.play_card;
        let extras = (how_many - LIKE) as i32 * (layout.extra + layout.gap) - layout.gap;
        let mut xb = middle - transport / 2;
        for (i, (symbol, is_on, name)) in buttons.into_iter().take(how_many).enumerate() {
            if i == LIKE {
                xb = middle - extras / 2;
            }
            let (side, y) = match i {
                PLAY_PAUSE => (layout.play_card, layout.transport),
                0..LIKE => (layout.button, layout.transport + (layout.play_card - layout.button) / 2),
                _ => (layout.extra, layout.extras),
            };
            let area = rect_of(xb, y + lowered, side, side);
            xb += side + layout.gap;
            let focused = self.in_content() && self.playing.focus == PlayingFocus::Button(i);
            self.round_button(c, i, symbol, is_on, area, focused, visible)?;
            if i == 0 && state.smart {
                let color = if focused { self.theme.on_primary } else { self.theme.primary };
                c.p.star(rect_of(area.x + side * 60 / 100, area.y + side * 10 / 100, side * 30 / 100, side * 30 / 100), with_alpha(color, visible))?;
            }
            if focused {
                self.label(c, t(name), area.center().x, (x, layout.column), layout.label + lowered, visible)?;
            }
        }
        let hint = match self.playing.focus {
            PlayingFocus::Progress => t("◀ back 10 s, ▶ forward 10 s"),
            PlayingFocus::Verse(_) => t("OK plays from this line"),
            _ => "",
        };
        if self.in_content() && !hint.is_empty() {
            self.label(c, hint, middle, (x, layout.column), layout.label + lowered, visible)?;
        }
        Ok(())
    }

    /// The focused button's name: nobody has to know what a lone icon means.
    fn label(&mut self, c: &mut Stage, name: &str, middle: i32, (x, column): (i32, i32), y: i32, visible: f32) -> Result<()> {
        // a long name on an end button stays inside the column
        let half = (c.p.measure_text(name, 28, Weight::Bold) / 2).min(column / 2);
        let middle = middle.clamp(x + half, x + column - half);
        c.p.text_centered(name, rect_of(middle - 300, y, 600, LABEL), 28, Weight::Bold, with_alpha(TEXT, visible))
    }

    fn round_button(&mut self, c: &mut Stage, i: usize, symbol: &str, is_on: bool, area: Rect, focused: bool, visible: f32) -> Result<()> {
        let theme = self.theme;
        let lit = self.glow(c.dt, Hit::Button(i), focused);
        let halo = with_alpha(theme.primary, 0.35 * lit * visible);
        let side = area.width() as i32;
        let color = if i == PLAY_PAUSE {
            // the desktop app's cookie: spins while playing and stops wherever it is
            let degrees = f64::from(self.playing.spin);
            c.p.cookie(grow(area, (9.0 * lit) as i32), degrees, halo)?;
            c.p.cookie(area, degrees, with_alpha(mix(theme.container, theme.primary, 0.22 + 0.78 * lit), visible))?;
            TEXT
        } else {
            let (ground, color) = if is_on { (with_alpha(theme.primary, 0.26), theme.primary) } else { (with_alpha(TEXT, 0.08), TEXT) };
            c.p.rounded(grow(area, (7.0 * lit) as i32), side / 2 + 7, halo)?;
            c.p.rounded(area, side / 2, with_alpha(mix(ground, theme.primary, lit), visible))?;
            color
        };
        let px = if i == PLAY_PAUSE { side * 48 / 100 } else { side * 52 / 100 } as u16;
        c.p.text_centered(symbol, area, px, Weight::Icon, with_alpha(mix(color, theme.on_primary, lit), visible))?;
        self.hits.push((area, Hit::Button(i)));
        Ok(())
    }

    fn draw_progress(&mut self, c: &mut Stage, state: &State, x: i32, y: i32, width: i32, visible: f32) -> Result<()> {
        let theme = self.theme;
        let animate = self.settings.animate();
        if state.playing {
            self.set_pace(Pace::Calm);
            if animate {
                self.phase = (self.phase + c.dt * 0.6).fract();
                self.playing.spin = (self.playing.spin + c.dt * 14.0) % 360.0;
            }
        }
        if self.playing.opening.is_some() && animate {
            // spinning fast: it heard the OK and is fetching
            self.set_pace(Pace::Lively);
            self.playing.spin = (self.playing.spin + c.dt * 200.0) % 360.0;
        }
        if self.playing.wave.fraction(if state.playing && animate { 1.0 } else { 0.0 }, c.dt, 8.0) {
            self.set_pace(Pace::Lively);
        }
        let lit = self.glow(c.dt, Hit::Progress, self.in_content() && self.playing.focus == PlayingFocus::Progress);
        let (xp, wide) = (x + TIME_WIDTH, width - 2 * TIME_WIDTH);
        let fraction = self.position_now as f32 / state.duration_ms.max(1) as f32;
        let rail = with_alpha(TEXT, 0.24 * visible);
        c.p.progress(xp, y, wide, fraction, self.phase, self.playing.wave.0, with_alpha(theme.primary, visible), rail, lit)?;
        self.hits.push((rect_of(xp, y - 34, wide, 68), Hit::Progress));
        let color = with_alpha(mix(DIM_TEXT, TEXT, lit), visible);
        let done = self.position_now as u32;
        c.p.text_centered(&time_text(done), rect_of(x - 8, y - 20, TIME_WIDTH, 40), 28, Weight::Normal, color)?;
        let remaining = format!("-{}", time_text(state.duration_ms.saturating_sub(done)));
        c.p.text_centered(&remaining, rect_of(xp + wide + 8, y - 20, TIME_WIDTH, 40), 28, Weight::Normal, color)
    }

    /// Label at the top right: at the bottom it would fight the buttons with the enlarged interface.
    fn draw_sleep(&mut self, c: &mut Stage, offline: bool, visible: f32) -> Result<()> {
        let text = match self.sleep_timer {
            None => return Ok(()),
            Some(SleepTimer::EndOfSong) => t("Stops after this one").to_owned(),
            Some(SleepTimer::Until(when)) => format!("{} min", when.saturating_duration_since(Instant::now()).as_secs().div_ceil(60)),
        };
        let width = c.p.measure_text(&text, 28, Weight::Bold) + 96;
        // the no-internet icon lives in the same corner
        let right_side = c.p.width - MARGIN_X - if offline { 80 } else { 0 };
        let area = rect_of(right_side - width, 40, width, 60);
        let color = with_alpha(self.theme.primary, visible);
        c.p.rounded(area, 30, with_alpha(self.theme.container, visible))?;
        c.p.text_centered(icon::SLEEP, rect_of(area.x + 14, area.y, 52, 60), 34, Weight::Icon, color)?;
        c.p.text(&text, area.x + 70, area.y + 12, width, 28, Weight::Bold, color)?;
        Ok(())
    }
}

/// The extra button below each transport one: five and five, with the video button left over at the end.
pub fn step_down(button: usize) -> usize {
    LIKE + button
}
