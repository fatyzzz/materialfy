//! Settings: the list on the left and, on the right, what the focused item does (with lyrics really moving).
use std::sync::LazyLock;
use std::time::Instant;

use anyhow::Result;

use super::sheet::Sheet;
use super::lyrics::LyricsView;
use super::pieces::{EDGE, Stage, rect_of};
use super::theme::{DIM_TEXT, Smooth, TEXT, mix};
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Pace, SHORT_SCREEN, Key, Screen, X0};
use crate::settings::{OPTIONS, Item};
use crate::app_data::{AppData, Lyrics, Request, Verse};
use crate::drawing::{Weight, icon};
use crate::language::{self, t};
use crate::spotify::{PlayerCommand, State};

const LINE: i32 = 84;
const GROUP: i32 = 74;
/// After the options: account, cache and about.
const ACCOUNT: usize = OPTIONS.len();
const CACHE: usize = ACCOUNT + 1;
const ABOUT: usize = ACCOUNT + 2;
const TOTAL: usize = ABOUT + 1;

#[derive(Default)]
pub struct SettingsPanel {
    pub focus: usize,
    scroll: Smooth,
    lyrics: LyricsView,
    since: Option<Instant>,
}

/// Made-up lyrics to show size and style without needing a song.
static SAMPLE: LazyLock<Lyrics> = LazyLock::new(|| {
    let verses = ["The lights went out", "the music stayed", "every word", "in its own time"];
    let verses = verses.iter().enumerate().map(|(i, text)| {
        let start_ms = i as u32 * 2600;
        let count = text.split(' ').count() as u32;
        let words = text.split(' ').enumerate().map(|(j, p)| {
            let beginning = start_ms + j as u32 * 2200 / count;
            (beginning, beginning + 2200 / count, format!("{p} "))
        });
        Verse { start_ms, end_ms: start_ms + 2300, text: (*text).into(), words: words.collect() }
    });
    Lyrics { verses: verses.collect(), synced: true, by_word: true, source: String::new() }
});

fn group(i: usize) -> &'static str {
    OPTIONS.get(i).map_or(if i == ABOUT { "About" } else { "Account and data" }, |f| f.group)
}

/// Top of each row, counting the group titles in between.
fn row_tops() -> [i32; TOTAL] {
    let mut y = 0;
    std::array::from_fn(|i| {
        if i == 0 || group(i) != group(i - 1) {
            y += GROUP;
        }
        y += LINE;
        y - LINE
    })
}

impl Interface {
    pub(super) fn settings_key(&mut self, key: Key) {
        let focus = self.panel.focus;
        match key {
            Key::Up => self.panel.focus = focus.saturating_sub(1),
            Key::Down if focus + 1 < TOTAL => self.panel.focus += 1,
            Key::Down => self.down_to_mini(),
            Key::Left => self.open_menu(),
            Key::Ok | Key::Right => match focus {
                ACCOUNT => self.go_to(Screen::Account),
                CACHE => self.clear_cache(),
                ABOUT => {}
                _ => {
                    let item = OPTIONS[focus].item;
                    self.sheets.push(Sheet::of_setting(item, self.settings.choice(item)));
                }
            },
            _ => {}
        }
    }

    pub(super) fn fit_rows(&mut self, item: Item, option: usize) {
        let before = self.settings.clone();
        self.settings.choose(item, option);
        if self.settings == before {
            return;
        }
        self.settings.save(self.folder.as_deref());
        self.clock.fit_rows(&self.settings);
        if self.settings.needs_restart(&before) {
            self.notify("Done. The music picks up where it was");
            self.send(PlayerCommand::Restart(Box::new(self.settings.clone())));
        }
        if item == Item::Language {
            language::use_language(self.settings.language());
            // row titles come already translated from Spotify
            self.ask(Request::Home);
            self.ask(Request::Library);
        }
        if item == Item::LyricsSources {
            self.playing = Default::default();
        }
    }

    pub(super) fn clear_cache(&mut self) {
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_dir_all(folder.join("lyrics"));
        }
        self.forget_searches();
        {
            let mut app_data = self.app_data.lock().unwrap();
            // the song playing keeps its queue and lyrics
            let (queue, lyrics, current) = (app_data.queue.clone(), app_data.lyrics.clone(), app_data.current.clone());
            *app_data = AppData { queue, lyrics, current, ..Default::default() };
        }
        self.ask(Request::Home);
        self.ask(Request::Library);
        self.notify("Cache cleared");
    }

    fn setting_row(&self, i: usize, state: &State) -> (&'static str, &'static str, String, &'static str) {
        match i {
            ACCOUNT => (icon::PERSON, "Account", state.account.clone(), "Your library, how much you listened here and the sign out button"),
            CACHE => (icon::CLEAR, "Clear cache", String::new(), "Deletes saved lyrics and searches and downloads everything again. Your account stays"),
            ABOUT => (icon::ABOUT, "Version", env!("CARGO_PKG_VERSION").into(), "Free software, GPL-3.0. Built with librespot and SDL2. Not made by Spotify"),
            _ => {
                let option_spec = &OPTIONS[i];
                (option_spec.icon, option_spec.title, t(option_spec.options[self.settings.choice(option_spec.item)].1).into(), option_spec.detail)
            }
        }
    }

    pub(super) fn draw_settings(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let theme = self.theme;
        let base = self.base(c, state);
        let panel_wide = (c.p.width * 28 / 100).min(620);
        let width = c.p.width - X0 - MARGIN_X - panel_wide - 40;
        let row_tops = row_tops();
        let focus = self.panel.focus;
        let room = base - MARGIN_Y;
        // scrolls in pixels, because group titles don't have the height of the rows
        let hit = {
            let total = row_tops[TOTAL - 1] + LINE;
            let (smallest, largest) = (row_tops[focus] + 2 * LINE - room, row_tops[focus] - GROUP - LINE / 2);
            (self.panel.scroll.0 as i32).max(smallest).min(largest.max(0)).clamp(0, (total - room).max(0)) as f32
        };
        if self.panel.scroll.go(hit, c.dt) {
            self.set_pace(Pace::Lively);
        }
        let has_focus = self.in_content();
        let before = c.p.clip_within(rect_of(X0 - 10, MARGIN_Y - 20, width + 20, room + 20));
        for (i, top) in row_tops.into_iter().enumerate() {
            let y = MARGIN_Y + top - self.panel.scroll.0 as i32;
            if !(-LINE..base + GROUP).contains(&y) {
                continue;
            }
            if i == 0 || group(i) != group(i - 1) {
                c.p.text(t(group(i)), X0 + 24, y - 52, width, 30, Weight::Bold, theme.primary)?;
            }
            let (symbol, title, value, _) = self.setting_row(i, state);
            let area = rect_of(X0, y, width, LINE - 8);
            let lit = self.glow(c.dt, Hit::RowAt(i), has_focus && i == focus);
            c.p.rounded(area, 24 + (14.0 * lit) as i32, mix(theme.surface, theme.primary, lit))?;
            let color = mix(TEXT, theme.on_primary, lit);
            c.p.text_centered(symbol, rect_of(area.x + 16, y, 64, LINE - 8), 38, Weight::Icon, mix(theme.primary, theme.on_primary, lit))?;
            let room_value = c.p.measure_text(&value, 28, Weight::Normal).min(width / 2 - 60);
            c.p.text(t(title), area.x + 96, y + 17, width - 96 - room_value - 60, 31, Weight::Bold, color)?;
            c.p.text(&value, area.right() - 32 - room_value, y + 19, room_value, 28, Weight::Normal, mix(DIM_TEXT, theme.on_primary, lit))?;
            self.hits.push((area, Hit::RowAt(i)));
        }
        c.p.clip_to(before);
        if self.panel.scroll.0 > 1.0 {
            c.p.fade(rect_of(X0 - 10, MARGIN_Y - 20, width + 20, 50), theme.background, true)?;
        }
        if row_tops[TOTAL - 1] + LINE - self.panel.scroll.0 as i32 > room + 10 {
            c.p.fade(rect_of(X0 - 10, base - EDGE, width + 20, EDGE), theme.background, false)?;
        }
        self.explain_setting(c, state, X0 + width + 40, panel_wide, base)
    }

    fn explain_setting(&mut self, c: &mut Stage, state: &State, x: i32, width: i32, base: i32) -> Result<()> {
        let theme = self.theme;
        let (symbol, title, _, detail) = self.setting_row(self.panel.focus, state);
        let y0 = MARGIN_Y + GROUP;
        c.p.rounded(rect_of(x, y0, width, base - y0), 40, theme.surface)?;
        let (xt, room) = (x + 44, width - 88);
        let mut y = y0 + 36;
        // on a short screen the icon's place goes to the sample lyrics
        if c.p.height >= SHORT_SCREEN {
            let disc = rect_of(xt, y0 + 44, 96, 96);
            c.p.rounded(disc, 48, theme.container)?;
            c.p.text_centered(symbol, disc, 50, Weight::Icon, theme.primary)?;
            y = y0 + 168;
        }
        for line in c.p.wrap(t(title), 38, Weight::Bold, room) {
            c.p.text(&line, xt, y, room, 38, Weight::Bold, TEXT)?;
            y += 48;
        }
        y += 6;
        for line in c.p.wrap(t(detail), 29, Weight::Normal, room) {
            c.p.text(&line, xt, y, room, 29, Weight::Normal, DIM_TEXT)?;
            y += 40;
        }
        let of_lyrics = OPTIONS.get(self.panel.focus).is_some_and(|f| f.group == "Lyrics");
        if !of_lyrics || base - y < 200 {
            self.panel.since = None;
            return Ok(());
        }
        self.set_pace(Pace::Calm);
        let since = *self.panel.since.get_or_insert_with(Instant::now);
        let duration = 4 * 2600;
        let ms = since.elapsed().as_millis() as i64 % i64::from(duration) - i64::from(self.settings.lyrics_offset_ms());
        let mut screen = std::mem::take(&mut self.panel.lyrics);
        self.draw_lyrics(c, &mut screen, &SAMPLE, "sample", ms.max(0) as u32, duration, rect_of(xt, y + 20, room, base - y - 40), None)?;
        self.panel.lyrics = screen;
        Ok(())
    }
}
