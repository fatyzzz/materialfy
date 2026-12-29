use anyhow::Result;

use super::pieces::{Stage, Grid};
use super::theme::TEXT;
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Key, X0};
use crate::app_data::{Load, Card, Request};
use crate::drawing::{Weight, icon};
use crate::language::t;
use crate::spotify::State;

/// Name, what passes and what to say when nothing is left.
pub const FILTERS: [(&str, &[&str], &str); 5] = [
    ("All", &[], "Nothing here yet. Save an album or follow an artist and it shows up"),
    ("Playlists", &["playlist", "collection", "folder"], "No playlists. The ones you create or save show up here"),
    ("Albums", &["album"], "No albums. Open one and choose Save"),
    ("Artists", &["artist"], "No artists. Open one and choose Follow"),
    ("Podcasts", &["show"], "No podcasts. Open one and choose Save"),
];

#[derive(Default)]
pub struct Library {
    pub grid: Grid,
    pub filter: usize,
    pub in_filters: bool,
    /// open folders, one inside the other, with the grid each was opened from
    pub folders: Vec<(Card, Grid)>,
}

impl Library {
    pub fn shown(&self, cards: &[Card]) -> Vec<Card> {
        let kinds = FILTERS[self.filter].1;
        cards.iter().filter(|c| kinds.is_empty() || kinds.contains(&c.kind())).cloned().collect()
    }

    pub fn enter(&mut self, folder: Card) {
        let reset = self.grid.reset();
        self.folders.push((folder, std::mem::replace(&mut self.grid, reset)));
        self.in_filters = false;
    }

    /// false: wasn't in any folder.
    pub fn leave_folder(&mut self) -> bool {
        let Some((_, grid)) = self.folders.pop() else { return false };
        self.grid = grid;
        true
    }

    pub fn set_filter(&mut self, filter: usize) {
        *self = Self { filter, in_filters: true, grid: self.grid.reset(), folders: Vec::new() };
    }
}

impl Interface {
    /// The whole library, or what is in the open folder.
    pub(super) fn shelf(&self) -> Load<Vec<Card>> {
        let app_data = self.app_data.lock().unwrap();
        match self.library.folders.last() {
            Some((folder, _)) if app_data.folder.0 == folder.uri => app_data.folder.1.clone(),
            Some(_) => Load::Pending,
            None => app_data.library.clone(),
        }
    }

    fn on_shelf(&self, cards: &[Card]) -> Vec<Card> {
        if self.library.folders.is_empty() { self.library.shown(cards) } else { cards.to_vec() }
    }

    pub(super) fn request_shelf(&self) {
        self.ask(self.library.folders.last().map_or(Request::Library, |(folder, _)| Request::Folder(folder.uri.clone())));
    }

    pub(super) fn library_key(&mut self, key: Key) {
        let load_state = self.shelf();
        let cards = load_state.ready().map(|c| self.on_shelf(c)).unwrap_or_default();
        if self.library.in_filters {
            let filter = self.library.filter;
            match key {
                Key::Left if filter == 0 => self.open_menu(),
                // changes right away: the result shows without pressing OK
                Key::Left => self.library.set_filter(filter - 1),
                Key::Right if filter + 1 < FILTERS.len() => self.library.set_filter(filter + 1),
                Key::Down | Key::Ok if !cards.is_empty() || matches!(load_state, Load::Failed) => self.library.in_filters = false,
                Key::Down => self.down_to_mini(),
                _ => {}
            }
            return;
        }
        match key {
            Key::Ok if matches!(load_state, Load::Failed) => self.request_shelf(),
            Key::Ok | Key::Menu => {
                let Some(card) = cards.get(self.library.grid.focus).cloned() else { return };
                if key == Key::Ok { self.open_card(card) } else { self.options_for(card) }
            }
            _ if self.library.grid.move_focus(key, cards.len()) => {}
            Key::Left => self.open_menu(),
            // there is no filter above inside a folder
            Key::Up => self.library.in_filters = self.library.folders.is_empty(),
            Key::Down => self.down_to_mini(),
            _ => {}
        }
    }

    pub(super) fn draw_library(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        const Y0: i32 = MARGIN_Y + 68 + 36;
        let load_state = self.shelf();
        let cards = load_state.ready().map(|c| self.on_shelf(c)).unwrap_or_default();
        let base = self.base(c, state);
        match &load_state {
            _ if !cards.is_empty() => {
                let focused = self.in_content() && !self.library.in_filters;
                let mut grid = self.library.grid.clone();
                self.grid(c, &cards, &mut grid, X0, Y0, base, focused)?;
                self.library.grid = grid;
            }
            Load::Nothing | Load::Pending => self.card_skeletons(c, X0, Y0, base, 372)?,
            _ if !self.library.folders.is_empty() => self.notice(c, &load_state, icon::LIBRARY, "This folder is empty", X0, base)?,
            _ => self.notice(c, &load_state, icon::LIBRARY, FILTERS[self.library.filter].2, X0, base)?,
        }
        if let Some((folder, _)) = self.library.folders.last() {
            c.p.text(&folder.title, X0, MARGIN_Y + 4, c.p.width - X0 - MARGIN_X, 46, Weight::Bold, TEXT)?;
            return Ok(());
        }
        let mut x = X0;
        for (i, (name, ..)) in FILTERS.iter().enumerate() {
            let is_on = self.library.filter == i;
            let focused = self.in_content() && self.library.in_filters && is_on;
            x = self.pill(c, t(name), x, MARGIN_Y, Hit::Tab(i), focused, is_on)?;
        }
        Ok(())
    }
}
