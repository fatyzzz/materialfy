//! Left menu: closed it's a column of icons with the account's picture at the foot, open it shows the names.
use anyhow::Result;
use sdl2::pixels::Color;

use super::pieces::{Stage, rect_of};
use super::theme::{DIM_TEXT, TEXT, mix};
use super::{Hit, Interface, MARGIN_X, Pace, SHORT_SCREEN, RAIL, Key, Screen};
use crate::drawing::{Weight, with_alpha, icon};
use crate::language::t;
use crate::spotify::State;

pub const MENU: [(Screen, &str, &str); 6] = [
    (Screen::Home, icon::HOME, "Home"),
    (Screen::SearchFor, icon::SEARCH, "Search"),
    (Screen::Library, icon::LIBRARY, "Library"),
    (Screen::NowPlaying, icon::PLAYING, "Now playing"),
    (Screen::Friends, icon::FOLLOW, "Friends"),
    (Screen::Settings, icon::SETTINGS, "Settings"),
];

/// What the account picture takes at the bottom, with some room.
const FOOT: i32 = 164;

/// The picture at the foot of the menu, after its items.
pub const ACCOUNT: usize = MENU.len();

fn menu_screen(item: usize) -> Screen {
    MENU.get(item).map_or(Screen::Account, |(screen, ..)| *screen)
}

impl Interface {
    /// Menu item the open screen belongs to.
    pub(super) fn here(&self) -> usize {
        let root = self.path.first().map_or(Screen::Home, |(screen, _)| *screen);
        let screen = if matches!(self.screen, Screen::List | Screen::Wrapped) { root } else { self.screen };
        (0..=ACCOUNT).find(|i| menu_screen(*i) == screen).unwrap_or(0)
    }

    pub(super) fn open_menu(&mut self) {
        self.menu = Some(self.here());
    }

    pub(super) fn menu_key(&mut self, key: Key) {
        let item = self.menu.unwrap_or(0);
        match key {
            Key::Up => self.menu = Some(item.saturating_sub(1)),
            Key::Down => self.menu = Some((item + 1).min(ACCOUNT)),
            // inside a folder, Library in the menu goes back to its beginning
            Key::Ok if menu_screen(item) == Screen::Library && self.screen == Screen::Library && self.library.leave_folder() => {
                while self.library.leave_folder() {}
                self.menu = None;
            }
            // the screen already open just gets the focus back
            Key::Ok if menu_screen(item) == self.screen => self.menu = None,
            Key::Ok => self.go_to(menu_screen(item)),
            // Right only goes back to the content; Ok is what changes the screen
            Key::Right => self.menu = None,
            _ => {}
        }
    }

    pub(super) fn draw_menu(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let is_open = self.menu.is_some();
        if self.menu_open.fraction(if is_open { 1.0 } else { 0.0 }, c.dt, 16.0) {
            self.set_pace(Pace::Lively);
        }
        let amount = self.menu_open.0;
        // on the Now Playing screen the menu only shows while in use
        if matches!(self.screen, Screen::NowPlaying | Screen::Wrapped) && amount == 0.0 {
            return Ok(());
        }
        let theme = self.theme;
        if amount > 0.0 {
            c.p.cover_all(with_alpha(Color::RGB(0, 0, 0), 0.5 * amount))?;
        }
        let width = RAIL + (250.0 * amount) as i32;
        let vanishing = if self.screen == Screen::NowPlaying { amount } else { 1.0 };
        c.p.flat(rect_of(0, 0, width, c.p.height), with_alpha(mix(theme.background, theme.surface, amount), vanishing))?;
        let here = self.here();
        // short screen: closer together, and clear of the picture at the bottom
        let step = if c.p.height < SHORT_SCREEN { 90 } else { 104 };
        let tall = MENU.len() as i32 * step;
        let top = ((c.p.height - tall) / 2).min(c.p.height - FOOT - tall);
        for (i, (_, symbol, name)) in MENU.into_iter().enumerate() {
            let area = rect_of(MARGIN_X - 22, top + i as i32 * step, width - MARGIN_X - 8, 84);
            let lit = self.glow(c.dt, Hit::Menu(i), self.menu == Some(i));
            let ground = if i == here { with_alpha(theme.container, 1.0) } else { with_alpha(theme.container, 0.0) };
            c.p.rounded(area, 42, with_alpha(mix(ground, theme.primary, lit), vanishing))?;
            let color = mix(if i == here { theme.primary } else { DIM_TEXT }, theme.on_primary, lit);
            c.p.text_centered(symbol, rect_of(area.x, area.y, 84, 84), 42, Weight::Icon, with_alpha(color, vanishing))?;
            if amount > 0.3 {
                let color = mix(TEXT, theme.on_primary, lit);
                c.p.text(t(name), area.x + 96, area.y + 21, 230, 30, Weight::Bold, with_alpha(color, (amount - 0.3) / 0.7))?;
            }
            self.hits.push((area, Hit::Menu(i)));
        }
        self.account_in_menu(c, state, width, amount, vanishing)
    }
}
