//! Wrapped in full screen, like on the phone: one page at a time, each with its color, its background and its song.
use std::time::{Duration, Instant};

use anyhow::Result;
use sdl2::pixels::Color;
use sdl2::rect::Rect;

use super::neon::Neon;
use super::pieces::{Stage, rect_of, ease};
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Pace, Key, Screen};
use crate::app_data::{Load, Request};
use crate::drawing::{Weight, with_alpha, icon};
use crate::language::t;
use crate::images::Shape;
use crate::wrapped::{Panel, Page, Kind, Preview, grouped};
use crate::spotify::{PlayerCommand, State};
use crate::preview;

const LINE: i32 = 112;
const WHITE: Color = Color::RGB(255, 255, 255);
/// the passing lines move on by themselves
const MOVES_ON_AFTER: Duration = Duration::from_millis(5500);
const COUNT_UP_S: f32 = 2.6;

pub struct WrappedPanel {
    page: usize,
    /// list row or panel in view
    pub item: usize,
    since: Instant,
    neon: Neon,
    /// the song that was playing comes back on leaving
    plays_again: bool,
    listening_to: String,
}

impl Default for WrappedPanel {
    fn default() -> Self {
        Self { page: 0, item: 0, since: Instant::now(), neon: Neon::default(), plays_again: false, listening_to: String::new() }
    }
}

fn color(page: &Page) -> Color {
    let c = if page.color == 0 { 0xA1A2F7 } else { page.color };
    Color::RGB((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn just_passing(p: &Page) -> bool {
    p.kind == Kind::Words && p.large.is_empty()
}

fn preview_for(p: &Page, item: usize) -> &Preview {
    p.panels.get(item).map(|f| &f.preview).filter(|t| !t.url.is_empty()).unwrap_or(&p.preview)
}

impl Interface {
    fn wrapped(&self) -> Load<Vec<Page>> {
        self.app_data.lock().unwrap().wrapped.clone()
    }

    pub(super) fn open_wrapped(&mut self) {
        let playing = { let e = self.state.lock().unwrap(); e.playing && e.remote.is_none() };
        self.wrapped = WrappedPanel { plays_again: playing, ..Default::default() };
        if playing {
            self.send(PlayerCommand::PlayPause);
        }
        if matches!(self.wrapped(), Load::Nothing | Load::Failed) {
            self.ask(Request::Wrapped);
        }
        self.go_to(Screen::Wrapped);
        self.path.push((Screen::Account, Default::default()));
    }

    /// Called on every screen change that leaves this one.
    pub(super) fn leave_wrapped(&mut self) {
        preview::stop();
        if std::mem::take(&mut self.wrapped.plays_again) && !self.state.lock().unwrap().playing {
            self.send(PlayerCommand::PlayPause);
        }
    }

    fn turn_page(&mut self, pages: &[Page], ahead: bool) {
        let r = &mut self.wrapped;
        let panels = pages[r.page].panels.len();
        if ahead && r.item + 1 < panels {
            r.item += 1;
        } else if !ahead && panels > 0 && r.item > 0 {
            r.item -= 1;
        } else if ahead && r.page + 1 < pages.len() {
            (r.page, r.item) = (r.page + 1, 0);
        } else if !ahead && r.page > 0 {
            r.page -= 1;
            r.item = pages[r.page].panels.len().saturating_sub(1);
        } else {
            return self.undo_path();
        }
        self.wrapped.since = Instant::now();
    }

    pub(super) fn wrapped_key(&mut self, key: Key) {
        let load_state = self.wrapped();
        let Some(pages) = load_state.ready().filter(|p| !p.is_empty()) else {
            match key {
                Key::Ok if matches!(load_state, Load::Failed) => self.ask(Request::Wrapped),
                Key::Left => self.undo_path(),
                _ => {}
            }
            return;
        };
        let items = &pages[self.wrapped.page.min(pages.len() - 1)].items;
        match key {
            Key::Left | Key::Right => self.turn_page(pages, key == Key::Right),
            Key::Up if !items.is_empty() => self.wrapped.item = self.wrapped.item.saturating_sub(1),
            Key::Down if self.wrapped.item + 1 < items.len() => self.wrapped.item += 1,
            Key::Ok | Key::Menu => match items.get(self.wrapped.item).filter(|i| !i.uri.is_empty()).cloned() {
                Some(card) if key == Key::Ok => {
                    // picked something else to hear: the previous one doesn't come back
                    self.wrapped.plays_again = false;
                    self.open_card(card);
                }
                Some(card) => self.options_for(card),
                None if key == Key::Ok => self.turn_page(pages, true),
                None => {}
            },
            _ => {}
        }
    }

    fn hear_preview(&mut self, url: &str) {
        if self.wrapped.listening_to != url {
            url.clone_into(&mut self.wrapped.listening_to);
            preview::want(url);
            if !url.is_empty() {
                self.ask(Request::Preview(url.to_owned()));
            }
        }
        preview::keep_going();
    }

    pub(super) fn draw_wrapped(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let load_state = self.wrapped();
        let Some(pages) = load_state.ready().filter(|p| !p.is_empty()) else {
            let base = self.base(c, state);
            if matches!(load_state, Load::Nothing | Load::Pending) {
                return self.row_skeletons(c, MARGIN_X, MARGIN_Y, base);
            }
            return self.notice(c, &load_state, icon::EQUALIZER, "Your Wrapped isn't out yet. It comes in December", MARGIN_X, base);
        };
        self.wrapped.page = self.wrapped.page.min(pages.len() - 1);
        if just_passing(&pages[self.wrapped.page]) && self.wrapped.since.elapsed() > MOVES_ON_AFTER && self.wrapped.page + 1 < pages.len() {
            self.turn_page(pages, true);
        }
        let (animate, page) = (self.settings.animate(), &pages[self.wrapped.page]);
        let color = color(page);
        let listen = preview_for(page, self.wrapped.item).clone();
        self.hear_preview(&listen.url);
        self.wrapped.neon.fill(c, &page.id, page.color, animate)?;
        // the lines' clock runs even with reduced animations
        self.set_pace(if animate { Pace::Lively } else { Pace::Calm });

        let wide = c.p.width - 2 * MARGIN_X;
        let step = wide / pages.len() as i32;
        for i in 0..pages.len() as i32 {
            c.p.rounded(rect_of(MARGIN_X + i * step, MARGIN_Y, step - 6, 6), 3, with_alpha(WHITE, if i as usize <= self.wrapped.page { 0.95 } else { 0.25 }))?;
        }
        if !listen.song.is_empty() {
            let used_one = c.p.text(icon::SONG, MARGIN_X, MARGIN_Y + 28, 40, 30, Weight::Icon, WHITE)?;
            c.p.text(&listen.song, MARGIN_X + used_one + 12, MARGIN_Y + 26, wide / 2, 28, Weight::Normal, WHITE)?;
        }
        let entered = if animate { ease(self.wrapped.since, 0.5) } else { 1.0 };
        match page.kind {
            Kind::List => self.wrapped_list(c, page, color, entered),
            Kind::Panels => self.wrapped_panel(c, page, color, entered),
            _ => self.wrapped_words(c, page, color, entered),
        }
    }

    /// Centered lines starting at `y`; returns where they end.
    fn centered_text(c: &mut Stage, text: &str, y: i32, px: u16, weight: Weight, color: Color, max: i32) -> Result<i32> {
        let mut y = y;
        for paragraph in text.split('\n').filter(|p| !p.is_empty()) {
            for line in c.p.wrap(paragraph, px, weight, max) {
                let taken = c.p.measure_text(&line, px, weight);
                c.p.text(&line, (c.p.width - taken) / 2, y, taken + 8, px, weight, color)?;
                y += i32::from(px) * 5 / 4;
            }
        }
        Ok(y)
    }

    fn centered_height(c: &mut Stage, text: &str, px: u16, weight: Weight, max: i32) -> i32 {
        text.split('\n').filter(|p| !p.is_empty()).map(|p| c.p.wrap(p, px, weight, max).len() as i32 * i32::from(px) * 5 / 4).sum()
    }

    fn wrapped_words(&mut self, c: &mut Stage, page: &Page, color: Color, entered: f32) -> Result<()> {
        const MAX: i32 = 1300;
        const PHOTO: i32 = 420;
        let color = with_alpha(color, entered);
        let number = page.kind == Kind::Number;
        let rising = if number && self.settings.animate() { ease(self.wrapped.since, COUNT_UP_S) } else { 1.0 };
        let large = if rising < 1.0 { grouped((page.count_to as f32 * rising) as i64) } else { page.large.clone() };
        let title_only = page.large.is_empty() && page.cover.is_empty();
        let (title_px, large_px) = (if title_only { 76 } else { 44 }, if number { 230 } else { 76 });
        let photo = if page.cover.is_empty() { 0 } else { PHOTO + 28 };
        let facts = if page.facts.is_empty() { 0 } else { 2 * 120 };
        let tall = Self::centered_height(c, &page.title, title_px, Weight::Bold, MAX)
            + photo
            + Self::centered_height(c, &large, large_px, Weight::Bold, MAX)
            + Self::centered_height(c, &page.text, 34, Weight::Normal, MAX)
            + facts
            + 40;
        let mut y = ((c.p.height - tall) / 2).max(MARGIN_Y + 70) + ((1.0 - entered) * 30.0) as i32;
        y = Self::centered_text(c, &page.title, y, title_px, Weight::Bold, color, MAX)? + 16;
        if photo > 0 {
            let area = rect_of((c.p.width - PHOTO) / 2, y, PHOTO, PHOTO);
            let shape: fn(u32) -> Shape = if page.id.starts_with("time-machine") { Shape::Disc } else { Shape::Card };
            self.cover(c, &page.cover, area, PHOTO, shape, icon::SONG, entered)?;
            y += photo;
        }
        y = Self::centered_text(c, &large, y, large_px, Weight::Bold, color, MAX)? + 12;
        // the comment waits for the number to arrive
        let after = with_alpha(color, entered * ((rising - 0.9) * 10.0).clamp(0.0, 1.0));
        y = Self::centered_text(c, &page.text, y, 34, Weight::Normal, after, MAX)? + 12;
        for (i, (name, value)) in page.facts.iter().enumerate() {
            let area = rect_of(c.p.width / 2 - 480 + (i as i32 % 2) * 480, y + (i as i32 / 2) * 120, 480, 50);
            c.p.text_centered(name, area, 30, Weight::Normal, color)?;
            c.p.text_centered(value, rect_of(area.x, area.y + 46, 480, 54), 42, Weight::Bold, color)?;
        }
        Ok(())
    }

    fn wrapped_list(&mut self, c: &mut Stage, page: &Page, color: Color, entered: f32) -> Result<()> {
        const WIDE: i32 = 1160;
        let x = (c.p.width - WIDE) / 2;
        let fitting = page.items.len();
        let large_px = 68;
        let top = Self::centered_height(c, &page.title, 48, Weight::Bold, WIDE)
            + Self::centered_height(c, &page.large, large_px, Weight::Bold, WIDE)
            + Self::centered_height(c, &page.text, 30, Weight::Normal, WIDE)
            + 30;
        let mut y = ((c.p.height - top - fitting as i32 * LINE) / 2).max(MARGIN_Y + 70);
        let strong = with_alpha(color, entered);
        y = Self::centered_text(c, &page.title, y, 48, Weight::Bold, strong, WIDE)?;
        y = Self::centered_text(c, &page.large, y, large_px, Weight::Bold, strong, WIDE)?;
        y = Self::centered_text(c, &page.text, y, 30, Weight::Normal, strong, WIDE)? + 30;
        for (i, item) in page.items.iter().enumerate() {
            // one row after the other
            let appeared = (entered * 2.4 - i as f32 * 0.28).clamp(0.0, 1.0);
            let line = rect_of(x, y + i as i32 * LINE + ((1.0 - appeared) * 24.0) as i32, WIDE, LINE - 12);
            let focused = self.in_content() && i == self.wrapped.item && !item.uri.is_empty();
            let lit = self.glow(c.dt, Hit::RowAt(i), focused);
            c.p.rounded(line, 28, with_alpha(WHITE, 0.16 * lit))?;
            let (lively, faint) = (with_alpha(color, appeared), with_alpha(color, 0.8 * appeared));
            c.p.text_centered(&(i + 1).to_string(), rect_of(x + 8, line.y, 60, LINE - 12), 38, Weight::Bold, lively)?;
            let xt = if item.cover.is_empty() {
                x + 90
            } else {
                self.cover(c, &item.cover, rect_of(x + 80, line.y + 8, 84, 84), 84, if page.id.starts_with("artist") { Shape::Disc } else { Shape::Card }, icon::PLAY, appeared)?;
                x + 190
            };
            let yt = line.y + if item.subtitle.is_empty() { 27 } else { 10 };
            self.marquee(c, &item.title, xt, yt, x + WIDE - xt - 24, 36, Weight::Bold, lively, focused)?;
            self.marquee(c, &item.subtitle, xt, line.y + 56, x + WIDE - xt - 24, 26, Weight::Normal, faint, focused)?;
            self.hits.push((line, Hit::RowAt(i)));
        }
        Ok(())
    }

    fn wrapped_panel(&mut self, c: &mut Stage, page: &Page, color: Color, entered: f32) -> Result<()> {
        let Some(panel) = page.panels.get(self.wrapped.item) else { return Ok(()) };
        let summary = page.id.starts_with("summary");
        let tall = 640;
        let card = rect_of((c.p.width - 1320) / 2, (c.p.height - tall) / 2 + 40 + ((1.0 - entered) * 40.0) as i32, 1320, tall);
        let title = if summary { &panel.title } else { &page.title };
        Self::centered_text(c, title, card.y - 84, 48, Weight::Bold, with_alpha(color, entered), 1320)?;
        c.p.rounded(card, 48, with_alpha(if summary { Color::RGB(31, 31, 31) } else { Color::RGB(75, 58, 174) }, entered))?;
        let photo = rect_of(card.x + 50, card.y + 70, 500, 500);
        let shape: fn(u32) -> Shape = if panel.facts.is_empty() || summary { Shape::Card } else { Shape::Disc };
        self.cover(c, &panel.cover, photo, 500, shape, icon::SONG, entered)?;
        let area = rect_of(photo.right() + 50, card.y + 60, 660, tall - 120);
        if summary { Self::groups(c, panel, area, with_alpha(color, entered)) } else { Self::panel_facts(c, panel, page, area, with_alpha(WHITE, entered)) }
    }

    fn panel_facts(c: &mut Stage, panel: &Panel, page: &Page, area: Rect, color: Color) -> Result<()> {
        let (x, room, mut y) = (area.x, area.width() as i32, area.y);
        c.p.text(&panel.label, x, y, room, 28, Weight::Normal, color)?;
        y += 44;
        for line in c.p.wrap(&panel.title, 60, Weight::Bold, room).iter().take(2) {
            c.p.text(line, x, y, room, 60, Weight::Bold, color)?;
            y += 72;
        }
        c.p.text(&panel.subtitle, x, y, room, 36, Weight::Bold, color)?;
        y += if panel.subtitle.is_empty() { 10 } else { 60 };
        // the general comment closes the last panel, the one for first place
        let last_one = page.panels.last().is_some_and(|f| f == panel);
        let word_lines = if last_one && !panel.facts.is_empty() { &page.text } else { &panel.text };
        for line in c.p.wrap(word_lines, 28, Weight::Normal, room).iter().filter(|l| !l.is_empty()) {
            c.p.text(line, x, y, room, 28, Weight::Normal, color)?;
            y += 38;
        }
        y += 12;
        for (i, (name, value)) in panel.facts.iter().enumerate() {
            let (cx, cy) = (x + (i as i32 % 2) * room / 2, y + (i as i32 / 2) * 82);
            if cy + 76 > area.bottom() + 40 {
                break;
            }
            c.p.text(name, cx, cy, room / 2 - 16, 24, Weight::Normal, with_alpha(color, 0.85 * f32::from(color.a) / 255.0))?;
            c.p.text(value, cx, cy + 30, room / 2 - 16, 36, Weight::Bold, color)?;
        }
        Ok(())
    }

    /// Summary card: up to four groups, two per row.
    fn groups(c: &mut Stage, panel: &Panel, area: Rect, color: Color) -> Result<()> {
        let middle = area.width() as i32 / 2;
        for (i, (name, value)) in panel.facts.iter().enumerate() {
            let lines: Vec<&str> = value.split('\n').collect();
            let (x, y) = (area.x + (i as i32 % 2) * middle, area.y + (i as i32 / 2) * 310);
            c.p.text(name, x, y, middle - 20, 24, Weight::Normal, color)?;
            let numbered = lines.len() > 2;
            for (k, line) in lines.iter().take(5).enumerate() {
                let words = if numbered { format!("{} {line}", k + 1) } else { (*line).to_owned() };
                let px = if numbered { 28 } else { 38 };
                c.p.text(&words, x, y + 40 + k as i32 * (i32::from(px) + 14), middle - 20, px, Weight::Bold, color)?;
            }
        }
        if !panel.facts.is_empty() {
            c.p.text(t("To share it, open it on the PC or phone"), area.x, area.bottom() + 6, area.width() as i32, 24, Weight::Normal, with_alpha(color, 0.7 * f32::from(color.a) / 255.0))?;
        }
        Ok(())
    }
}
