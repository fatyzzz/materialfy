//! Playlist, album, podcast, Liked Songs and the artist page.
use anyhow::Result;

use super::pieces::{EDGE, Stage, Grid, TRACK_LINE, rect_of, scroll_to, symbol_for};
use super::theme::{DIM_TEXT, Smooth, TEXT, mix};
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Pace, SHORT_SCREEN, Key, X0};
use crate::app_data::{ArtistPage, Load, Card, Request};
use crate::drawing::{Weight, icon};
use crate::language::t;
use crate::images::Shape;
use crate::spotify::{State, enhanced};

pub const TABS: [&str; 4] = ["Popular", "Albums", "Singles", "Similar"];
const SMART_SHUFFLE: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ListFocus {
    Button(usize),
    Tab(usize),
    /// the row, and whether it's on its three dots
    RowAt(usize, bool),
}

pub struct List {
    pub owner: Card,
    pub focus: ListFocus,
    tab: usize,
    tracks: Load<Vec<Card>>,
    artist: Load<ArtistPage>,
    /// row that ▶ goes back to
    last_one: usize,
    scroll: Smooth,
    pub grid: Grid,
}

impl Default for List {
    fn default() -> Self {
        Self::new(Card::default())
    }
}

impl List {
    pub fn new(owner: Card) -> Self {
        Self {
            owner,
            focus: ListFocus::Button(0),
            tab: 0,
            tracks: Load::Nothing,
            artist: Load::Nothing,
            last_one: 0,
            scroll: Smooth::default(),
            grid: Grid::default(),
        }
    }

    fn is_artist(&self) -> bool {
        self.owner.kind() == "artist"
    }

    /// What is on the right: songs, or the cards of the artist's tab.
    pub fn items(&self) -> Load<Vec<Card>> {
        if self.tab == 0 {
            return self.tracks.clone();
        }
        match &self.artist {
            Load::Nothing => Load::Nothing,
            Load::Pending => Load::Pending,
            Load::Failed => Load::Failed,
            Load::Loaded(a) => Load::Loaded([&a.albums, &a.singles, &a.similar][self.tab - 1].clone().into()),
        }
    }

    pub fn switch_tab(&mut self, tab: usize) {
        (self.tab, self.focus, self.last_one) = (tab, ListFocus::Tab(tab), 0);
        self.scroll = Smooth::default();
        self.grid = self.grid.reset();
    }
}

impl Interface {
    /// Brings to the open list what arrived for it. A list that already had its songs doesn't go back to loading.
    pub(super) fn refresh_list(&mut self) {
        let app_data = self.app_data.lock().unwrap();
        if app_data.tracks.0 == self.list.owner.uri {
            self.list.tracks = app_data.tracks.1.clone();
        }
        if app_data.artist.0 == self.list.owner.uri {
            self.list.artist = app_data.artist.1.clone();
            // whoever comes from the song only knows the artist's name
            if let Some(artist) = app_data.artist.1.ready().filter(|_| self.list.owner.cover.is_empty()) {
                self.list.owner.cover.clone_from(&artist.photo);
            }
        }
        // the last one was removed: focus can't stay on a row that no longer exists
        let total = self.list.items().ready().map_or(0, |items| items.len());
        if total > 0 && self.list.tab == 0 && self.list.last_one >= total {
            self.list.last_one = total - 1;
            if matches!(self.list.focus, ListFocus::RowAt(..)) {
                self.list.focus = ListFocus::RowAt(total - 1, false);
            }
        }
    }

    /// Liked Songs can't be saved, and my own playlist is already mine.
    fn can_save(&self) -> bool {
        let owner = &self.list.owner;
        owner.kind() != "collection" && (owner.owner_name.is_empty() || owner.owner_name != self.state.lock().unwrap().user)
    }

    /// Only playlists have suggestions in them, same as on the desktop.
    fn can_enhance(&self) -> bool {
        self.list.owner.kind() == "playlist"
    }

    /// Play, shuffle, and Smart Shuffle and save when they apply.
    fn list_buttons(&self) -> usize {
        2 + usize::from(self.can_enhance()) + usize::from(self.can_save())
    }

    fn press_list_button(&mut self, i: usize) {
        let owner = self.list.owner.clone();
        match i {
            0 | 1 => self.play_card(owner.uri.clone(), None, i == 1, owner),
            SMART_SHUFFLE if self.can_enhance() => self.play_card(enhanced(&owner.uri), None, true, owner),
            _ => {
                let saved = self.app_data.lock().unwrap().saved_items.get(&owner.uri).copied().unwrap_or(false);
                self.ask(Request::SetSaved(owner.uri, !saved));
            }
        }
    }

    pub(super) fn list_key(&mut self, key: Key) {
        self.refresh_list();
        let load_state = self.list.items();
        let items = load_state.ready().cloned().unwrap_or_default();
        let (total, in_grid) = (items.len(), self.list.tab > 0);
        let buttons = self.list_buttons();
        let failed = matches!(load_state, Load::Failed);
        match self.list.focus {
            ListFocus::Button(i) => match key {
                Key::Up => self.list.focus = ListFocus::Button(i.saturating_sub(1)),
                Key::Down if i + 1 < buttons => self.list.focus = ListFocus::Button(i + 1),
                Key::Down => self.down_to_mini(),
                Key::Right if total > 0 || failed => self.list.focus = ListFocus::RowAt(self.list.last_one.min(total.saturating_sub(1)), false),
                Key::Right if self.list.is_artist() => self.list.focus = ListFocus::Tab(self.list.tab),
                Key::Left => self.open_menu(),
                Key::Ok => self.press_list_button(i),
                Key::Menu => self.options_for(self.list.owner.clone()),
                _ => {}
            },
            ListFocus::Tab(i) => match key {
                Key::Left if i == 0 => self.list.focus = ListFocus::Button(0),
                // changes right away, like the library filters
                Key::Left => self.list.switch_tab(i - 1),
                Key::Right if i + 1 < TABS.len() => self.list.switch_tab(i + 1),
                Key::Down | Key::Ok if total > 0 || failed => self.list.focus = ListFocus::RowAt(0, false),
                Key::Down => self.down_to_mini(),
                _ => {}
            },
            ListFocus::RowAt(..) if failed => match key {
                Key::Ok => self.ask_list(),
                Key::Left => self.list.focus = ListFocus::Button(0),
                Key::Up if self.list.is_artist() => self.list.focus = ListFocus::Tab(self.list.tab),
                Key::Down => self.down_to_mini(),
                _ => {}
            },
            ListFocus::RowAt(..) if in_grid => {
                match key {
                    Key::Ok | Key::Menu => {
                        let Some(card) = items.get(self.list.grid.focus).cloned() else { return };
                        return if key == Key::Ok { self.open_card(card) } else { self.options_for(card) };
                    }
                    _ if self.list.grid.move_focus(key, total) => {}
                    Key::Left => return self.list.focus = ListFocus::Button(0),
                    Key::Up => return self.list.focus = ListFocus::Tab(self.list.tab),
                    Key::Down => self.down_to_mini(),
                    _ => {}
                }
                self.list.last_one = self.list.grid.focus;
                self.list.focus = ListFocus::RowAt(self.list.grid.focus, false);
            }
            ListFocus::RowAt(i, more) => {
                match key {
                    Key::Up if i > 0 => self.list.focus = ListFocus::RowAt(i - 1, false),
                    Key::Up if self.list.is_artist() => self.list.focus = ListFocus::Tab(self.list.tab),
                    Key::Down if i + 1 < total => self.list.focus = ListFocus::RowAt(i + 1, false),
                    Key::Down => self.down_to_mini(),
                    Key::Right => self.list.focus = ListFocus::RowAt(i, true),
                    Key::Left if more => self.list.focus = ListFocus::RowAt(i, false),
                    Key::Left => self.list.focus = ListFocus::Button(0),
                    Key::Ok | Key::Menu => {
                        let Some(track) = items.get(i).cloned() else { return };
                        if more || key == Key::Menu {
                            self.options_for(track);
                        } else {
                            // a song picked by hand neither turns shuffle on nor off
                            let uri = self.list.owner.uri.clone();
                            let (shuffle, with_suggestions) = {
                                let state = self.state.lock().unwrap();
                                (state.shuffle, state.smart && state.context == uri)
                            };
                            self.list.last_one = i;
                            self.play_card(if with_suggestions { enhanced(&uri) } else { uri }, Some(track.uri.clone()), shuffle, track);
                        }
                    }
                    _ => {}
                }
                if let ListFocus::RowAt(i, _) = self.list.focus {
                    self.list.last_one = i;
                }
            }
        }
    }

    pub(super) fn draw_list(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        self.refresh_list();
        let base = self.base(c, state);
        let owner = self.list.owner.clone();
        let buttons = self.list_buttons() as i32;
        // cover as big as what is left: name on two lines and buttons come first
        let column = (c.p.width * 22 / 100).clamp(300, 420);
        let step = if c.p.height >= SHORT_SCREEN { 92 } else if buttons > 3 { 66 } else { 78 };
        let side = (base - MARGIN_Y - 190 - buttons * step).clamp(110, column);
        let shape = match owner.kind() {
            "artist" => Shape::Disc,
            "collection" => Shape::Cookie,
            _ => Shape::Card,
        };
        self.cover(c, &owner.cover, rect_of(X0, MARGIN_Y, side, side), side, shape, symbol_for(owner.kind()), 1.0)?;
        let mut y = MARGIN_Y + side + 22;
        let title = c.p.wrap(&owner.title, 42, Weight::Bold, column + 20);
        for (i, line) in title.iter().take(2).enumerate() {
            let trimmed = i == 1 && title.len() > 2;
            let line = if trimmed { format!("{line}…") } else { line.clone() };
            c.p.text(&line, X0, y, column + 20, 42, Weight::Bold, TEXT)?;
            y += 52;
        }
        let listeners = self.list.artist.ready().map_or(0, |a| a.listeners);
        let detail = if listeners > 0 { format!("{} {}", thousands(listeners), t("monthly listeners")) } else { owner.subtitle.clone() };
        c.p.text(&detail, X0, y + 6, column + 20, 28, Weight::Normal, DIM_TEXT)?;
        let saved = self.app_data.lock().unwrap().saved_items.get(&owner.uri).copied().unwrap_or(false);
        let third = match (owner.kind(), saved) {
            ("artist", true) => (icon::CHECK, "Following"),
            ("artist", false) => (icon::FOLLOW, "Follow"),
            (_, true) => (icon::CHECK, "Saved"),
            (_, false) => (icon::ADD, "Save"),
        };
        let has_focus = self.in_content();
        let smart = self.can_enhance().then_some((icon::SHUFFLE, "Smart Shuffle"));
        let save = self.can_save().then_some(third);
        for (i, (symbol, name)) in [Some((icon::PLAY, "Play")), Some((icon::SHUFFLE, "Shuffle")), smart, save].into_iter().flatten().enumerate() {
            let area = rect_of(X0, base - (buttons - i as i32) * step + 12, column, step - 12);
            self.button(c, symbol, t(name), area, Hit::Button(i), has_focus && self.list.focus == ListFocus::Button(i))?;
            if name == "Smart Shuffle" {
                let lit = self.glow(0.0, Hit::Button(i), has_focus && self.list.focus == ListFocus::Button(i));
                let color = mix(self.theme.primary, self.theme.on_primary, lit);
                c.p.star(rect_of(area.x + 72, area.y + area.height() as i32 / 2 - 24, 20, 20), color)?;
            }
        }
        let x = X0 + column + 48;
        let mut top = MARGIN_Y;
        let load_state = self.list.items();
        if self.list.is_artist() {
            top += 68 + 36;
        }
        match &load_state {
            Load::Loaded(items) if !items.is_empty() && self.list.tab > 0 => {
                let mut grid = self.list.grid.clone();
                let focused = has_focus && matches!(self.list.focus, ListFocus::RowAt(..));
                self.grid(c, items, &mut grid, x, top, base, focused)?;
                self.list.grid = grid;
            }
            Load::Loaded(items) if !items.is_empty() => self.draw_tracks(c, items, state, x, top, base)?,
            Load::Nothing | Load::Pending if self.list.tab > 0 => self.card_skeletons(c, x, top, base, 372)?,
            Load::Nothing | Load::Pending => self.row_skeletons(c, x, top, base)?,
            _ => self.notice(c, &load_state, symbol_for(owner.kind()), "Nothing here yet", x, base)?,
        }
        if self.list.is_artist() {
            let mut xa = x;
            for (i, name) in TABS.iter().enumerate() {
                xa = self.pill(c, t(name), xa, MARGIN_Y, Hit::Tab(i), has_focus && self.list.focus == ListFocus::Tab(i), self.list.tab == i)?;
            }
        }
        Ok(())
    }

    fn draw_tracks(&mut self, c: &mut Stage, tracks: &[Card], state: &State, x: i32, top: i32, base: i32) -> Result<()> {
        let focus = if let ListFocus::RowAt(i, more) = self.list.focus { Some((i, more)) } else { None };
        let hit = scroll_to(self.list.scroll.0, focus.map_or(self.list.last_one, |(i, _)| i), TRACK_LINE, base - top, tracks.len());
        if self.list.scroll.go(hit, c.dt) {
            self.set_pace(Pace::Lively);
        }
        let width = c.p.width - x - MARGIN_X;
        let has_focus = self.in_content();
        let before = c.p.clip_within(rect_of(x, top, width, base - top));
        for (i, track) in tracks.iter().enumerate() {
            let y = top + i as i32 * TRACK_LINE - self.list.scroll.0 as i32;
            if !(top - TRACK_LINE..base).contains(&y) {
                continue;
            }
            let area = rect_of(x, y, width, TRACK_LINE - 8);
            let focused = has_focus && focus.is_some_and(|(f, _)| f == i);
            let more = focused && focus.is_some_and(|(_, more)| more);
            self.track_row(c, track, i + 1, area, (Hit::RowAt(i), Hit::More(i)), focused, more, !state.uri.is_empty() && track.uri == state.uri)?;
        }
        c.p.clip_to(before);
        if (tracks.len() as i32 * TRACK_LINE) as f32 - self.list.scroll.0 > (base - top + 4) as f32 {
            self.bottom_edge(c, x, base, EDGE)?;
        }
        Ok(())
    }
}

/// 1234567 → 1.234.567
fn thousands(n: u64) -> String {
    let text = n.to_string();
    let mut output = String::new();
    for (i, digit) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            output.push(if crate::language::spotify_code() == "en" { ',' } else { '.' });
        }
        output.push(digit);
    }
    output
}
