use std::path::Path;
use std::time::Instant;

use anyhow::Result;

use super::pieces::{Stage, ROW, Rows, rect_of};
use super::theme::{DIM_TEXT, TEXT, mix};
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Pace, Key, X0};
use crate::app_data::{Load, Request};
use crate::drawing::{Weight, icon};
use crate::language::t;
use crate::spotify::State;

pub const KEYS: &str = "abcdefghijklmnopqrstuvwxyz0123456789";
const KEYS_PER_ROW: usize = 6;
/// Below the letters, each as wide as two.
const BELOW: [&str; 3] = [icon::SPACE_KEY, icon::BACKSPACE, icon::CLEAR];
const BACKSPACE: usize = KEYS.len() + 1;
const CLEAR: usize = KEYS.len() + 2;
const MAX_RECENTS: usize = 8;
const FILE_NAME: &str = "searches.json";
/// Waits for the person to stop typing.
const PAUSE_S: f32 = 0.6;

#[derive(Default)]
pub struct SearchFor {
    pub term: String,
    pub key: usize,
    pub in_results: bool,
    pub results: Rows,
    changed_at: Option<Instant>,
    /// what was searched here, newest to oldest
    pub recents: Vec<String>,
    pub recent: usize,
}

impl SearchFor {
    pub fn new(folder: Option<&Path>) -> Self {
        let read_items = folder.and_then(|p| std::fs::read(p.join(FILE_NAME)).ok()).and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok());
        let mut recents = read_items.unwrap_or_default();
        recents.truncate(MAX_RECENTS);
        Self { recents, ..Default::default() }
    }

    pub fn on_erase(&self) -> bool {
        !self.in_results && self.key == BACKSPACE
    }
}

impl Interface {
    fn type_key(&mut self, position: usize) {
        match KEYS.chars().nth(position) {
            Some(lyrics) => self.search.term.push(lyrics),
            None if position == KEYS.len() => self.search.term.push(' '),
            None if position == CLEAR => self.search.term.clear(),
            None => drop(self.search.term.pop()),
        }
        self.search.changed_at = Some(Instant::now());
    }

    /// Only a search that led somewhere is kept.
    fn save_search(&mut self) {
        let term = self.search.term.trim().to_owned();
        self.search.recents.retain(|r| *r != term);
        self.search.recents.insert(0, term);
        self.search.recents.truncate(MAX_RECENTS);
        if let Some(folder) = &self.folder
            && let Err(e) = crate::settings::write_file(&folder.join(FILE_NAME), &serde_json::to_vec(&self.search.recents).unwrap_or_default())
        {
            log::warn!("searches not saved: {e}");
        }
    }

    pub(super) fn forget_searches(&mut self) {
        self.search = SearchFor::default();
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_file(folder.join(FILE_NAME));
        }
    }

    fn recents_key(&mut self, key: Key) {
        let search = &mut self.search;
        match key {
            Key::Up => search.recent = search.recent.saturating_sub(1),
            Key::Down if search.recent + 1 < search.recents.len() => search.recent += 1,
            Key::Down => self.down_to_mini(),
            Key::Left => search.in_results = false,
            Key::Ok => {
                if let Some(term) = search.recents.get(search.recent) {
                    search.term.clone_from(term);
                    (search.results, search.changed_at) = (Rows::default(), None);
                    self.ask(Request::SearchFor(self.search.term.clone()));
                }
            }
            _ => {}
        }
    }

    pub(super) fn search_key(&mut self, key: Key) {
        let load_state = self.app_data.lock().unwrap().search.1.clone();
        let sections = load_state.ready().filter(|s| !s.is_empty() && !self.search.term.trim().is_empty());
        let failed = matches!(load_state, Load::Failed);
        match key {
            Key::Lyrics(lyrics) => {
                self.search.term.push(lyrics);
                (self.search.changed_at, self.search.in_results) = (Some(Instant::now()), false);
                return;
            }
            Key::Erase => return self.type_key(BACKSPACE),
            _ => {}
        }
        let no_term = self.search.term.trim().is_empty();
        if self.search.in_results && no_term {
            return self.recents_key(key);
        }
        if self.search.in_results {
            let Some(sections) = sections else {
                match key {
                    Key::Ok if failed => self.ask(Request::SearchFor(self.search.term.trim().to_owned())),
                    _ => self.search.in_results = false,
                }
                return;
            };
            match key {
                Key::Ok | Key::Menu => {
                    let Some(card) = self.search.results.card(sections).cloned() else { return };
                    self.save_search();
                    if key == Key::Ok { self.open_card(card) } else { self.options_for(card) }
                }
                _ if self.search.results.move_focus(key, sections) => {}
                Key::Left => self.search.in_results = false,
                Key::Down => self.down_to_mini(),
                _ => {}
            }
            return;
        }
        let search = &mut self.search;
        let (line, column) = (search.key / KEYS_PER_ROW, search.key % KEYS_PER_ROW);
        let below = search.key >= KEYS.len();
        match key {
            Key::Ok => self.type_key(self.search.key),
            Key::Left if column == 0 => self.open_menu(),
            Key::Left => search.key -= 1,
            Key::Right if search.key == CLEAR || (!below && column + 1 == KEYS_PER_ROW) => {
                search.in_results = if no_term { !search.recents.is_empty() } else { sections.is_some() || failed };
            }
            Key::Right => search.key += 1,
            Key::Up if below => search.key = KEYS.len() - KEYS_PER_ROW + column * 2,
            Key::Up if line > 0 => search.key -= KEYS_PER_ROW,
            Key::Down if !below && search.key + KEYS_PER_ROW < KEYS.len() => search.key += KEYS_PER_ROW,
            Key::Down if !below => search.key = KEYS.len() + column / 2,
            Key::Down => self.down_to_mini(),
            _ => {}
        }
    }

    pub(super) fn draw_search(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let theme = self.theme;
        let (search_done, load_state) = self.app_data.lock().unwrap().search.clone();
        let term = self.search.term.trim().to_owned();
        if let Some(at) = self.search.changed_at {
            self.set_pace(Pace::Calm);
            if at.elapsed().as_secs_f32() > PAUSE_S {
                self.search.changed_at = None;
                if !term.is_empty() && (term != search_done || matches!(load_state, Load::Failed)) {
                    self.search.results = Rows::default();
                    self.ask(Request::SearchFor(term.clone()));
                }
            }
        }
        let base = self.base(c, state);
        // 7 rows of keys and the field; on a short screen the keys shrink instead of going away
        let step = ((base - MARGIN_Y - 84 - 28) / 7).clamp(58, 88);
        let key = step - 10;
        let field = rect_of(X0, MARGIN_Y, 6 * 88 - 10, 84);
        c.p.rounded(field, 42, theme.surface)?;
        c.p.text_centered(icon::SEARCH, rect_of(field.x + 14, field.y, 60, 84), 38, Weight::Icon, theme.primary)?;
        let room = 420;
        if self.search.term.is_empty() {
            c.p.text(t("Song, artist, playlist"), field.x + 84, field.y + 22, room, 32, Weight::Normal, DIM_TEXT)?;
        } else {
            // a long text shows its end, which is where typing happens
            let spare = (c.p.measure_text(&self.search.term, 34, Weight::Bold) - room).max(0);
            let before = c.p.clip_within(rect_of(field.x + 84, field.y, room, 84));
            c.p.text(&self.search.term, field.x + 84 - spare, field.y + 20, 9000, 34, Weight::Bold, TEXT)?;
            c.p.clip_to(before);
        }
        for i in 0..KEYS.len() + BELOW.len() {
            let (line, column) = ((i / KEYS_PER_ROW) as i32, (i % KEYS_PER_ROW) as i32);
            let below = i >= KEYS.len();
            let width = if below { 2 * 88 - 10 } else { 78 };
            let area = rect_of(X0 + column * if below { 2 * 88 } else { 88 }, MARGIN_Y + 84 + 28 + line * step, width, key);
            let focused = self.in_content() && !self.search.in_results && self.search.key == i;
            let lit = self.glow(c.dt, Hit::SearchKey(i), focused);
            c.p.rounded(area, 20 + (19.0 * lit) as i32, mix(theme.surface, theme.primary, lit))?;
            let color = mix(TEXT, theme.on_primary, lit);
            match KEYS.get(i..=i) {
                Some(lyrics) => c.p.text_centered(&lyrics.to_uppercase(), area, 36, Weight::Bold, color)?,
                None => c.p.text_centered(BELOW[i - KEYS.len()], area, 40, Weight::Icon, color)?,
            }
            self.hits.push((area, Hit::SearchKey(i)));
        }
        let x = X0 + 6 * 88 + 56;
        match &load_state {
            _ if term.is_empty() && !self.search.recents.is_empty() => self.draw_recents(c, x, base),
            _ if term.is_empty() => self.notice(c, &Load::Loaded(().into()), icon::SEARCH, "Type with the arrows or a keyboard", x, base),
            Load::Loaded(sections) if !sections.is_empty() => {
                let focused = self.in_content() && self.search.in_results;
                self.rows(c, sections, x, base, focused)
            }
            Load::Nothing | Load::Pending => self.card_skeletons(c, x, MARGIN_Y + 66, base, ROW),
            _ => self.notice(c, &load_state, icon::SEARCH, "Nothing found. Try another name", x, base),
        }
    }

    fn draw_recents(&mut self, c: &mut Stage, x: i32, base: i32) -> Result<()> {
        let theme = self.theme;
        let width = c.p.width - x - MARGIN_X;
        c.p.text(t("Recent searches"), x, MARGIN_Y + 18, width, 38, Weight::Bold, TEXT)?;
        let has_focus = self.in_content() && self.search.in_results;
        let top = MARGIN_Y + 84 + 28;
        let fitting = ((base - top) / 88).max(1) as usize;
        // on a short screen only the newest stay
        self.search.recents.truncate(fitting.max(4));
        self.search.recent = self.search.recent.min(self.search.recents.len() - 1);
        for (i, term) in self.search.recents.clone().iter().enumerate() {
            let area = rect_of(x, top + i as i32 * 88, width, 78);
            let focused = has_focus && self.search.recent == i;
            let lit = self.glow(c.dt, Hit::RowAt(i), focused);
            c.p.rounded(area, 24, mix(theme.surface, theme.primary, lit))?;
            let color = mix(TEXT, theme.on_primary, lit);
            c.p.text_centered(icon::SEARCH, rect_of(area.x + 14, area.y, 64, 78), 36, Weight::Icon, mix(theme.primary, theme.on_primary, lit))?;
            self.marquee(c, term, area.x + 92, area.y + 18, width - 120, 32, Weight::Bold, color, focused)?;
            self.hits.push((area, Hit::RowAt(i)));
        }
        Ok(())
    }
}
