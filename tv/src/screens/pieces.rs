//! Pieces every screen uses: cover, card, row, grid, track row, button and notice.
use std::time::{Duration, Instant};

use anyhow::Result;
use sdl2::pixels::Color;
use sdl2::rect::Rect;

use super::theme::{DIM_TEXT, Smooth, TEXT, mix};
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Pace, SHORT_SCREEN, Key};
use crate::app_data::{Load, Card, RowStyle, Section};
use crate::drawing::{Weight, Painter, with_alpha, icon};
use crate::language::{t, translated};
use crate::images::{Shape, Images};

pub const COVER: i32 = 244;
pub const COLUMN: i32 = 272;
pub const ROW: i32 = 440;
pub const TRACK_LINE: i32 = 96;
const GRID_LINE: i32 = 372;
pub const EDGE: i32 = 90;

/// What is used to draw a frame.
pub struct Stage<'a> {
    pub p: &'a mut Painter,
    pub img: &'a mut Images,
    /// seconds since the last frame; huge with reduced motion, then everything arrives at once
    pub dt: f32,
}

pub fn rect_of(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect::new(x, y, width.max(1) as u32, height.max(1) as u32)
}

pub fn grow(c: Rect, amount: i32) -> Rect {
    rect_of(c.x - amount, c.y - amount, c.width() as i32 + 2 * amount, c.height() as i32 + 2 * amount)
}

pub fn time_text(ms: u32) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn symbol_for(kind: &str) -> &'static str {
    match kind {
        "artist" => icon::PERSON,
        "collection" => icon::LIKED,
        "show" | "episode" => icon::PODCAST,
        "album" => icon::ALBUM,
        "folder" => icon::LIBRARY,
        _ => icon::SONG,
    }
}

/// Staying on the same radio, the shape stops spinning and the TV stops redrawing.
const SPIN_UNTIL: Duration = Duration::from_secs(40);
/// Radio scene: the panel on the left and the bubbles beside it.
const RADIO: i32 = 184;
const RADIO_SHORT: i32 = 162;
const HERO: i32 = 430;
const BUBBLE_STEP: i32 = 168;
const SHORTCUT_HEIGHT: i32 = 104;
const SHORTCUT_GAP: i32 = 16;
const TITLE: i32 = 66;

fn row_height(style: RowStyle, radio: i32) -> i32 {
    match style {
        RowStyle::Cards => ROW,
        RowStyle::Radio => radio,
        RowStyle::Shortcut => SHORTCUT_HEIGHT,
    }
}

/// Where each row starts. Radio and Quick access have a single title for several rows.
fn row_tops(sections: &[Section], radio: i32) -> Vec<i32> {
    let (mut y, mut before) = (0, None);
    let top = |section: &Section| {
        if before != Some(section.style) {
            y += if before.is_some() { 26 } else { 0 } + if section.style == RowStyle::Cards { 0 } else { TITLE };
        }
        before = Some(section.style);
        let top = y;
        y += row_height(section.style, radio);
        top
    };
    sections.iter().map(top).collect()
}

/// Focus on a stack of card rows.
#[derive(Default)]
pub struct Rows {
    pub line: usize,
    pub columns: Vec<usize>,
    scroll_y: Smooth,
    scrolls_x: Vec<Smooth>,
    /// what is in the radio panel, and since when
    hero: Option<(Card, Instant)>,
    spin: f32,
}

impl Rows {
    pub fn fit_rows(&mut self, sections: &[Section]) {
        self.columns.resize(sections.len(), 0);
        self.scrolls_x.resize(sections.len(), Smooth::default());
        self.line = self.line.min(sections.len().saturating_sub(1));
        for (column, section) in self.columns.iter_mut().zip(sections) {
            *column = (*column).min(section.cards.len().saturating_sub(1));
        }
    }

    /// false: it went past the edge and the caller decides where focus goes.
    pub fn move_focus(&mut self, key: Key, sections: &[Section]) -> bool {
        self.fit_rows(sections);
        let Some(section) = sections.get(self.line) else { return false };
        let column = &mut self.columns[self.line];
        match key {
            Key::Left if *column > 0 => *column -= 1,
            Key::Right if *column + 1 < section.cards.len() => *column += 1,
            Key::Down if self.line + 1 < sections.len() => self.next_line(self.line + 1, sections),
            Key::Up if self.line > 0 => self.next_line(self.line - 1, sections),
            Key::Left | Key::Up | Key::Down => return false,
            _ => {}
        }
        true
    }

    /// Rows of the same block are a grid: focus goes straight down.
    fn next_line(&mut self, line: usize, sections: &[Section]) {
        let (before, after) = (&sections[self.line], &sections[line]);
        if after.style != RowStyle::Cards && before.style == after.style {
            self.columns[line] = self.columns[self.line].min(after.cards.len().saturating_sub(1));
        }
        self.line = line;
    }

    /// A radio, not that item's page.
    pub fn in_radio(&self, sections: &[Section]) -> bool {
        sections.get(self.line).is_some_and(|s| s.style == RowStyle::Radio)
    }

    pub fn card<'a>(&self, sections: &'a [Section]) -> Option<&'a Card> {
        sections.get(self.line)?.cards.get(self.columns.get(self.line).copied().unwrap_or(0))
    }
}

/// Focus on a grid of cards that scrolls down.
#[derive(Clone, Default)]
pub struct Grid {
    pub focus: usize,
    /// how many fit in the last drawing
    pub columns: usize,
    scroll: Smooth,
}

impl Grid {
    /// Another list in the same place: focus and scroll from the start.
    pub fn reset(&self) -> Self {
        Self { columns: self.columns, ..Default::default() }
    }

    /// false: it went past the edge.
    pub fn move_focus(&mut self, key: Key, total: usize) -> bool {
        let columns = self.columns.max(1);
        let focus = self.focus;
        match key {
            Key::Left if !focus.is_multiple_of(columns) => self.focus -= 1,
            Key::Right if focus % columns + 1 < columns && focus + 1 < total => self.focus += 1,
            Key::Up if focus >= columns => self.focus -= columns,
            Key::Down if focus / columns < total.saturating_sub(1) / columns => self.focus = (focus + columns).min(total - 1),
            Key::Right => {}
            _ => return false,
        }
        true
    }
}

/// Where the list scrolls to keep the focus visible with one spare row on both sides.
pub fn scroll_to(current: f32, focus: usize, tall: i32, room: i32, total: usize) -> f32 {
    let (top, base) = (focus as i32 * tall, (focus as i32 + 1) * tall);
    let slack = if room >= 3 * tall { tall } else { 0 };
    let end = (total as i32 * tall - room).max(0);
    let (smallest, largest) = (base + slack - room, top - slack);
    current.clamp(smallest.min(largest) as f32, largest.max(smallest) as f32).clamp(0.0, end as f32)
}

impl Interface {
    /// 0 to 1: how lit this item is. Turns on and off softly.
    pub(super) fn glow(&mut self, dt: f32, hit: Hit, focused: bool) -> f32 {
        let value = self.glows.entry((self.screen, hit)).or_default();
        let moving = value.0.fraction(if focused { 1.0 } else { 0.0 }, dt, 18.0);
        value.1 = true;
        let amount = value.0.0;
        if moving {
            self.set_pace(Pace::Lively);
        }
        amount
    }

    /// Cover with its place reserved while it downloads, so nothing jumps on screen. `side` is the size it is prepared at: in an area
    /// that grows animated it has to be fixed, otherwise every frame downloads it again.
    pub(super) fn cover(&mut self, c: &mut Stage, url: &str, area: Rect, side: i32, shape: fn(u32) -> Shape, symbol: &str, alpha: f32) -> Result<()> {
        let shape = shape(c.p.px(side).max(1) as u32);
        let animate = self.settings.animate();
        let cover = c.img.ask(url, shape);
        let appearing = cover.as_ref().map_or(0.0, |c| if animate { c.arrived.elapsed().as_secs_f32() * 5.0 } else { 1.0 });
        if appearing < 1.0 {
            let ground = with_alpha(self.theme.container, alpha);
            match shape {
                Shape::Cookie(_) => c.p.cookie(area, 0.0, ground)?,
                Shape::Card(_) => c.p.rounded(area, (area.width() as i32 / 12).max(8), ground)?,
                _ => c.p.rounded(area, area.width() as i32 / 2, ground)?,
            }
            c.p.text_centered(symbol, area, (area.width() / 3) as u16, Weight::Icon, with_alpha(self.theme.primary, alpha))?;
        }
        if let Some(cover) = cover {
            c.p.copy_scaled(&mut cover.texture, area, appearing.min(1.0) * alpha)?;
            if appearing < 1.0 {
                self.set_pace(Pace::Lively);
            }
        }
        Ok(())
    }

    /// Text that didn't fit runs slowly while focused; without this there's no way to know the full name.
    pub(super) fn marquee(&mut self, c: &mut Stage, text: &str, x: i32, y: i32, max: i32, px: u16, weight: Weight, color: Color, focused: bool) -> Result<()> {
        const WAIT: f32 = 1.2;
        const PER_SECOND: f32 = 70.0;
        let spare = if focused && self.settings.animate() { c.p.measure_text(text, px, weight) - max } else { 0 };
        let idle = self.focus_since.elapsed().as_secs_f32();
        if spare <= 0 {
            c.p.text(text, x, y, max, px, weight, color)?;
            return Ok(());
        }
        let lap = 2.0 * WAIT + spare as f32 / PER_SECOND;
        // two laps are enough, and the TV stops redrawing
        if idle > 2.0 * lap {
            c.p.text(text, x, y, max, px, weight, color)?;
            return Ok(());
        }
        self.set_pace(Pace::Calm);
        let moved = ((idle % lap - WAIT) * PER_SECOND).clamp(0.0, spare as f32);
        if moved <= 0.0 {
            c.p.text(text, x, y, max, px, weight, color)?;
            return Ok(());
        }
        let before = c.p.clip_within(rect_of(x, y, max, i32::from(px) * 3 / 2));
        c.p.text(text, x - moved as i32, y, i32::from(u16::MAX), px, weight, color)?;
        c.p.clip_to(before);
        Ok(())
    }

    pub(super) fn card(&mut self, c: &mut Stage, card: &Card, x: i32, y: i32, hit: Hit, focused: bool) -> Result<()> {
        let lit = self.glow(c.dt, hit, focused);
        let area = rect_of(x, y, COVER, COVER);
        let large = grow(area, (6.0 * lit) as i32);
        let rounded = card.kind() == "artist";
        if lit > 0.0 {
            let radius = if rounded { COVER } else { 34 };
            c.p.rounded(grow(large, 11), radius, with_alpha(self.theme.primary, lit))?;
            c.p.rounded(grow(large, 5), radius - 6, with_alpha(self.theme.background, lit))?;
        }
        self.cover(c, &card.cover, large, COVER + 12, if rounded { Shape::Disc } else { Shape::Card }, symbol_for(card.kind()), 1.0)?;
        let color = mix(TEXT, self.theme.primary, lit);
        self.marquee(c, &card.title, x, y + COVER + 16, COVER, 28, Weight::Bold, color, focused)?;
        c.p.text(&card.subtitle, x, y + COVER + 54, COVER, 28, Weight::Normal, DIM_TEXT)?;
        self.stop_bar(c, card, x, y + COVER - 14, COVER)?;
        self.hits.push((area, hit));
        Ok(())
    }

    /// How much of the episode was already played.
    fn stop_bar(&mut self, c: &mut Stage, card: &Card, x: i32, y: i32, width: i32) -> Result<()> {
        if card.stopped_ms == 0 || card.duration_ms == 0 {
            return Ok(());
        }
        let done = width as f32 * (card.stopped_ms as f32 / card.duration_ms as f32).min(1.0);
        c.p.rounded(rect_of(x, y, width, 6), 3, with_alpha(TEXT, 0.25))?;
        c.p.rounded(rect_of(x, y, done as i32, 6), 3, self.theme.primary)
    }

    pub(super) fn rows(&mut self, c: &mut Stage, sections: &[Section], x0: i32, base: i32, has_focus: bool) -> Result<()> {
        let search = self.screen == super::Screen::SearchFor;
        let mut rows = std::mem::take(if search { &mut self.search.results } else { &mut self.home });
        rows.fit_rows(sections);
        let radio = if c.p.height < SHORT_SCREEN { RADIO_SHORT } else { RADIO };
        let row_tops = row_tops(sections, radio);
        let wide = c.p.width - x0 - MARGIN_X;
        let hit = match sections.get(rows.line).map(|s| s.style) {
            None | Some(RowStyle::Radio) => 0,
            // just enough for the row to show up: the scene above stays visible
            Some(RowStyle::Shortcut) => (row_tops[rows.line] + SHORTCUT_HEIGHT + 24 - (base - MARGIN_Y)).max(0),
            Some(RowStyle::Cards) => row_tops[rows.line],
        };
        let mut moving = rows.scroll_y.go(hit as f32, c.dt);
        for ((column, scroll), section) in rows.columns.iter().zip(&mut rows.scrolls_x).zip(sections) {
            let (step, room) = match section.style {
                RowStyle::Cards => (COLUMN, wide),
                RowStyle::Radio => (BUBBLE_STEP, wide - HERO - 44),
                RowStyle::Shortcut => (0, 1),
            };
            let fitting = (room / step.max(1)).max(2) as usize;
            moving |= scroll.go((column + 1).saturating_sub(fitting) as f32 * step as f32, c.dt);
        }
        if moving {
            self.set_pace(Pace::Lively);
        }
        let before = c.p.clip_within(rect_of(x0 - 20, 16, c.p.width - x0 + 20, base - 16));
        let top = MARGIN_Y - rows.scroll_y.0 as i32;
        self.radio_panel(c, sections, &mut rows, (x0, top, radio), has_focus)?;
        for (l, section) in sections.iter().enumerate() {
            let y = top + row_tops[l];
            let tall = row_height(section.style, radio);
            let first_one = l == 0 || sections[l - 1].style != section.style;
            if y + tall < 0 || y - TITLE > base {
                continue;
            }
            let focus = (has_focus && l == rows.line).then_some(rows.columns[l]);
            let moved = rows.scrolls_x[l].0 as i32;
            match section.style {
                RowStyle::Cards => {
                    c.p.text(&section.title, x0, y, wide, 38, Weight::Bold, TEXT)?;
                    for (i, card) in section.cards.iter().enumerate() {
                        let x = x0 + i as i32 * COLUMN - moved;
                        if (x0 - COLUMN..=c.p.width).contains(&x) {
                            self.card(c, card, x, y + TITLE, Hit::Card(l, i), focus == Some(i))?;
                        }
                    }
                }
                RowStyle::Radio => self.radio_row(c, section, l, rect_of(x0 + HERO + 44, y, wide - HERO, radio), moved, focus)?,
                RowStyle::Shortcut => {
                    if first_one {
                        c.p.text(&section.title, x0, y - TITLE + 4, wide, 38, Weight::Bold, TEXT)?;
                    }
                    let width = (wide - 3 * SHORTCUT_GAP) / 4;
                    for (i, card) in section.cards.iter().enumerate() {
                        let area = rect_of(x0 + i as i32 * (width + SHORTCUT_GAP), y, width, SHORTCUT_HEIGHT - SHORTCUT_GAP);
                        self.shortcut(c, card, area, Hit::Card(l, i), focus == Some(i))?;
                    }
                }
            }
        }
        c.p.clip_to(before);
        self.bottom_edge(c, x0 - 20, base, 24)?;
        *(if search { &mut self.search.results } else { &mut self.home }) = rows;
        Ok(())
    }

    fn radio_row(&mut self, c: &mut Stage, section: &Section, l: usize, area: Rect, moved: i32, focus: Option<usize>) -> Result<()> {
        let (x0, y, radio) = (area.x, area.y, area.height() as i32);
        let bubble = radio - 84;
        c.p.cookie(rect_of(x0, y + 7, 22, 22), 0.0, self.theme.primary)?;
        c.p.text(&section.title, x0 + 34, y, c.p.width - x0, 28, Weight::Bold, self.theme.primary)?;
        // the row fades before touching the panel
        let before = c.p.clip_within(rect_of(x0 - 16, y, c.p.width, radio));
        for (i, card) in section.cards.iter().enumerate() {
            let x = x0 + i as i32 * BUBBLE_STEP - moved;
            if x < x0 - BUBBLE_STEP || x > c.p.width {
                continue;
            }
            let focused = focus == Some(i);
            let hit = Hit::Card(l, i);
            let lit = self.glow(c.dt, hit, focused);
            let area = rect_of(x + (BUBBLE_STEP - 24 - bubble) / 2, y + 42, bubble, bubble);
            if lit > 0.0 {
                c.p.cookie(grow(area, (16.0 * lit) as i32), 0.0, with_alpha(self.theme.primary, lit))?;
                c.p.rounded(grow(area, 3), bubble, with_alpha(self.theme.background, lit))?;
            }
            self.cover(c, &card.cover, area, bubble, Shape::Disc, symbol_for(card.kind()), 1.0)?;
            let room = BUBBLE_STEP - 24;
            let wide = c.p.measure_text(&card.title, 28, Weight::Normal).min(room);
            let color = mix(DIM_TEXT, self.theme.primary, lit);
            self.marquee(c, &card.title, x + (room - wide) / 2, y + 46 + bubble, wide, 28, Weight::Normal, color, focused && wide == room)?;
            self.hits.push((rect_of(x, y + 36, room, radio - 40), hit));
        }
        c.p.clip_to(before);
        Ok(())
    }

    /// The chosen radio, large: the shape spins, the clover cover in the middle and the play button.
    fn radio_panel(&mut self, c: &mut Stage, sections: &[Section], rows: &mut Rows, (x, top, radio): (i32, i32, i32), has_focus: bool) -> Result<()> {
        let lines = sections.iter().take_while(|s| s.style == RowStyle::Radio).count() as i32;
        let tall = lines * radio - 12;
        if lines == 0 || top + TITLE + tall < 0 {
            return Ok(());
        }
        let in_radio = rows.in_radio(sections);
        let chosen = if in_radio { rows.card(sections).cloned() } else { rows.hero.take().map(|(card, _)| card).or_else(|| sections[0].cards.first().cloned()) };
        let Some(chosen) = chosen else { return Ok(()) };
        if rows.hero.as_ref().is_none_or(|(before, _)| before.uri != chosen.uri) {
            let since = if in_radio { Instant::now() } else { self.opened_at };
            rows.hero = Some((chosen.clone(), since));
        }
        let changed = rows.hero.as_ref().map_or(1.0, |(_, since)| if self.settings.animate() { ease(*since, 0.35) } else { 1.0 });
        if changed < 1.0 {
            self.set_pace(Pace::Lively);
        }
        if has_focus && in_radio && self.settings.animate() && self.focus_since.elapsed() < SPIN_UNTIL {
            self.set_pace(Pace::Calm);
            rows.spin = (rows.spin + c.dt * 12.0) % 360.0;
        }
        c.p.text(t("Radio"), x, top, HERO, 38, Weight::Bold, TEXT)?;
        let frame = rect_of(x, top + TITLE, HERO, tall);
        c.p.rounded(frame, 40, self.theme.surface)?;
        let place = sections.iter().take(lines as usize).enumerate().find_map(|(l, s)| Some((l, s.cards.iter().position(|c| c.uri == chosen.uri)?)));
        if let Some((l, i)) = place {
            self.hits.push((frame, Hit::Card(l, i)));
        }
        // with fewer radio rows the panel is shorter, and the shape shrinks along
        let side = (tall - 200).clamp(90, 290);
        let middle = frame.y + (tall - side - 150) / 2 + side / 2;
        let shape = rect_of(x + (HERO - side) / 2, middle - side / 2, side, side);
        let jump = ((1.0 - changed) * side as f32 * 0.09) as i32;
        c.p.cookie(grow(shape, -jump), f64::from(rows.spin), mix(self.theme.container, self.theme.primary, 0.55))?;
        let clover = grow(shape, -side * 14 / 100 - jump);
        self.cover(c, &chosen.cover, clover, side * 72 / 100, Shape::Clover, symbol_for(chosen.kind()), changed)?;
        let button = grow(shape, -side * 34 / 100);
        c.p.cookie(button, -f64::from(rows.spin) * 2.0, self.theme.primary)?;
        c.p.text_centered(icon::PLAY, button, (button.width() * 6 / 10) as u16, Weight::Icon, self.theme.on_primary)?;
        let y = shape.bottom() + 22;
        let of_what = match chosen.kind() {
            "artist" => "Artist radio",
            "album" => "Album radio",
            "playlist" => "Playlist radio",
            _ => "Song radio",
        };
        c.p.text_centered(t(of_what), rect_of(x + 20, y, HERO - 40, 36), 28, Weight::Normal, with_alpha(self.theme.primary, changed))?;
        let wide = c.p.measure_text(&chosen.title, 38, Weight::Bold).min(HERO - 48);
        self.marquee(c, &chosen.title, x + (HERO - wide) / 2, y + 38, wide, 38, Weight::Bold, with_alpha(TEXT, changed), has_focus && in_radio && wide == HERO - 48)?;
        c.p.text_centered(t("A fresh mix every time"), rect_of(x + 20, y + 90, HERO - 40, 36), 28, Weight::Normal, DIM_TEXT)
    }

    fn shortcut(&mut self, c: &mut Stage, card: &Card, area: Rect, hit: Hit, focused: bool) -> Result<()> {
        let lit = self.glow(c.dt, hit, focused);
        let tall = area.height() as i32;
        c.p.rounded(grow(area, (4.0 * lit) as i32), 26, mix(self.theme.surface, self.theme.primary, lit))?;
        let cover = rect_of(area.x + 10, area.y + 10, tall - 20, tall - 20);
        if card.kind() == "collection" {
            c.p.rounded(cover, 16, self.theme.container)?;
            c.p.text_centered(icon::LIKED, cover, 38, Weight::Icon, self.theme.primary)?;
        } else {
            let shape = if card.kind() == "artist" { Shape::Disc } else { Shape::Card };
            self.cover(c, &card.cover, cover, tall - 20, shape, symbol_for(card.kind()), 1.0)?;
        }
        let x = cover.right() + 20;
        let color = mix(TEXT, self.theme.on_primary, lit);
        self.marquee(c, &card.title, x, area.y + tall / 2 - 20, area.right() - x - 18, 30, Weight::Bold, color, focused)?;
        self.hits.push((area, hit));
        Ok(())
    }

    /// Fades what goes on below, otherwise the cut row looks like a defect.
    pub(super) fn bottom_edge(&self, c: &mut Stage, x: i32, base: i32, tall: i32) -> Result<()> {
        c.p.fade(rect_of(x, base - tall, c.p.width - x, tall), self.theme.background, false)
    }

    /// Grid of cards between `y0` and `base`, with as many columns as fit.
    pub(super) fn grid(&mut self, c: &mut Stage, cards: &[Card], grid: &mut Grid, x0: i32, y0: i32, base: i32, has_focus: bool) -> Result<()> {
        grid.columns = ((c.p.width - x0 - MARGIN_X + COLUMN - COVER) / COLUMN).max(1) as usize;
        grid.focus = grid.focus.min(cards.len().saturating_sub(1));
        let lines = cards.len().div_ceil(grid.columns);
        let line = grid.focus / grid.columns;
        let hit = scroll_to(line as f32 * GRID_LINE as f32, line, GRID_LINE, base - y0, lines);
        if grid.scroll.go(hit, c.dt) {
            self.set_pace(Pace::Lively);
        }
        let before = c.p.clip_within(rect_of(x0 - 20, y0 - 20, c.p.width - x0 + 20, base - y0 + 20));
        for (i, card) in cards.iter().enumerate() {
            let (line, column) = ((i / grid.columns) as i32, (i % grid.columns) as i32);
            let y = y0 + line * GRID_LINE - grid.scroll.0 as i32;
            if (y0 - GRID_LINE..base).contains(&y) {
                self.card(c, card, x0 + column * COLUMN, y, Hit::Grid(i), has_focus && i == grid.focus)?;
            }
        }
        c.p.clip_to(before);
        let has_more = lines as i32 * GRID_LINE - grid.scroll.0 as i32 > base - y0 + 40;
        if has_more { self.bottom_edge(c, x0 - 20, base, EDGE) } else { Ok(()) }
    }

    /// Song, episode or queue row. `more`: focus is on the three dots.
    pub(super) fn track_row(&mut self, c: &mut Stage, track: &Card, number: usize, area: Rect, hits: (Hit, Hit), focused: bool, more: bool, playing: bool) -> Result<()> {
        let theme = self.theme;
        let lit = self.glow(c.dt, hits.0, focused);
        let on_more = self.glow(c.dt, hits.1, focused && more);
        let (x, y, width, tall) = (area.x, area.y, area.width() as i32, area.height() as i32);
        c.p.rounded(area, 24, with_alpha(theme.primary, lit))?;
        let color = mix(if playing { theme.primary } else { TEXT }, theme.on_primary, lit);
        let faint = mix(DIM_TEXT, theme.on_primary, lit);
        if playing {
            c.p.text_centered(icon::PLAYING, rect_of(x, y, 84, tall), 34, Weight::Icon, color)?;
        } else {
            c.p.text_centered(&number.to_string(), rect_of(x, y, 84, tall), 28, Weight::Normal, faint)?;
        }
        let cover = tall - 20;
        self.cover(c, &track.cover, rect_of(x + 84, y + 10, cover, cover), cover, Shape::Card, symbol_for(track.kind()), 1.0)?;
        let end = if track.heard {
            t("Played").to_owned()
        } else if track.stopped_ms > 0 {
            let remaining = track.duration_ms.saturating_sub(track.stopped_ms) / 60_000;
            format!("{} {} min", t("Left:"), remaining.max(1))
        } else if track.duration_ms > 0 {
            time_text(track.duration_ms)
        } else {
            String::new()
        };
        let room_end = c.p.measure_text(&end, 28, Weight::Normal);
        let (xt, room) = (x + 84 + cover + 22, width - 84 - cover - 22 - 96 - room_end - 28);
        self.marquee(c, &track.title, xt, y + 9, room, 30, Weight::Bold, color, focused)?;
        c.p.text(&track.subtitle, xt, y + 46, room, 28, Weight::Normal, faint)?;
        c.p.text(&end, x + width - 96 - room_end, y + tall / 2 - 19, 200, 28, Weight::Normal, faint)?;
        if !focused {
            self.stop_bar(c, track, xt, y + tall - 8, room)?;
        }
        self.hits.push((area, hits.0));
        if focused {
            let button = rect_of(x + width - 78, y + (tall - 64) / 2, 64, 64);
            c.p.rounded(button, 32, with_alpha(theme.on_primary, on_more))?;
            c.p.text_centered(icon::MORE, button, 38, Weight::Icon, mix(theme.on_primary, theme.primary, on_more))?;
            self.hits.push((button, hits.1));
        }
        Ok(())
    }

    /// Named pill: filter, tab. Returns where the next one starts.
    pub(super) fn pill(&mut self, c: &mut Stage, name: &str, x: i32, y: i32, hit: Hit, focused: bool, is_on: bool) -> Result<i32> {
        let width = c.p.measure_text(name, 28, Weight::Bold) + 54;
        let area = rect_of(x, y, width, 68);
        let lit = self.glow(c.dt, hit, focused);
        let (ground, color) = if is_on { (self.theme.container, self.theme.primary) } else { (self.theme.surface, DIM_TEXT) };
        c.p.rounded(area, if is_on { 34 } else { 20 }, mix(ground, self.theme.primary, lit))?;
        c.p.text_centered(name, area, 28, Weight::Bold, mix(color, self.theme.on_primary, lit))?;
        self.hits.push((area, hit));
        Ok(x + width + 14)
    }

    /// Button with icon and name.
    pub(super) fn button(&mut self, c: &mut Stage, symbol: &str, name: &str, area: Rect, hit: Hit, focused: bool) -> Result<()> {
        let lit = self.glow(c.dt, hit, focused);
        let color = mix(TEXT, self.theme.on_primary, lit);
        let tall = area.height() as i32;
        c.p.rounded(area, 24 + (18.0 * lit) as i32, mix(self.theme.container, self.theme.primary, lit))?;
        c.p.text_centered(symbol, rect_of(area.x + 32, area.y, 60, tall), 40, Weight::Icon, color)?;
        c.p.text(name, area.x + 108, area.y + tall / 2 - 21, area.width() as i32 - 128, 32, Weight::Bold, color)?;
        self.hits.push((area, hit));
        Ok(())
    }

    /// Place of the cards while they load, breathing.
    fn breath(&mut self) -> Color {
        if self.settings.animate() {
            self.set_pace(Pace::Calm);
        }
        let wave = (self.opened_at.elapsed().as_secs_f32() * 3.0).sin() * 0.5 + 0.5;
        with_alpha(self.theme.container, if self.settings.animate() { 0.45 + 0.35 * wave } else { 0.6 })
    }

    pub(super) fn card_skeletons(&mut self, c: &mut Stage, x0: i32, y0: i32, base: i32, step: i32) -> Result<()> {
        let color = self.breath();
        let before = c.p.clip_within(rect_of(x0, 0, c.p.width - x0, base));
        for y in (y0..base).step_by(step as usize) {
            for x in (x0..c.p.width).step_by(COLUMN as usize) {
                c.p.rounded(rect_of(x, y, COVER, COVER), 20, color)?;
                c.p.rounded(rect_of(x, y + COVER + 26, COVER * 3 / 4, 20), 10, color)?;
            }
        }
        c.p.clip_to(before);
        Ok(())
    }

    pub(super) fn row_skeletons(&mut self, c: &mut Stage, x: i32, y0: i32, base: i32) -> Result<()> {
        let color = self.breath();
        for y in (y0..base - TRACK_LINE).step_by(TRACK_LINE as usize) {
            c.p.rounded(rect_of(x + 84, y + 10, 68, 68), 12, color)?;
            c.p.rounded(rect_of(x + 176, y + 18, 420, 20), 10, color)?;
            c.p.rounded(rect_of(x + 176, y + 54, 260, 16), 8, color)?;
        }
        Ok(())
    }

    /// Middle of the screen when there's nothing to show. Failed: with the retry button, already focused.
    pub(super) fn notice<T>(&mut self, c: &mut Stage, load_state: &Load<T>, symbol: &str, is_blank: &str, x: i32, base: i32) -> Result<()> {
        let failed = matches!(load_state, Load::Failed);
        let (room, middle) = (c.p.width - x - MARGIN_X, base / 2 + 30);
        let circle = rect_of(x + room / 2 - 60, middle - 190, 120, 120);
        let symbol = if failed { icon::OFFLINE } else { symbol };
        c.p.rounded(circle, 60, self.theme.surface)?;
        c.p.text_centered(symbol, circle, 60, Weight::Icon, self.theme.primary)?;
        let text = if failed { t("It didn't load. Check the TV's internet") } else { translated(is_blank) };
        for (i, line) in c.p.wrap(text, 36, Weight::Normal, room).iter().enumerate() {
            c.p.text_centered(line, rect_of(x, middle - 40 + i as i32 * 48, room, 48), 36, Weight::Normal, TEXT)?;
        }
        if failed {
            let name = t("Try again");
            let width = c.p.measure_text(name, 32, Weight::Bold) + 150;
            let button = rect_of(x + (room - width) / 2, middle + 50, width, 80);
            let focused = self.in_content();
            self.button(c, icon::RETRY, name, button, Hit::Retry, focused)?;
        }
        Ok(())
    }
}

/// Time of a transition already curved: fast at first, soft at the end.
pub fn ease(since: Instant, seconds: f32) -> f32 {
    let t = (since.elapsed().as_secs_f32() / seconds).min(1.0);
    1.0 - (1.0 - t).powi(3)
}

impl crate::drawing::Painter {
    /// The code in the middle of the panel, with the light margin the camera needs.
    pub fn qr(&mut self, qr: &crate::sign_in::Qr, area: Rect) -> Result<()> {
        let side = area.width() as i32;
        let dot = side * 85 / 100 / qr.side as i32;
        let corner = (side - dot * qr.side as i32) / 2;
        for (i, _) in qr.dots.iter().enumerate().filter(|(_, dim)| **dim) {
            let (px, py) = ((i % qr.side) as i32, (i / qr.side) as i32);
            self.flat(rect_of(area.x + corner + px * dot, area.y + corner + py * dot, dot, dot), Color::RGB(16, 14, 22))?;
        }
        Ok(())
    }
}
