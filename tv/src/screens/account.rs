//! Who is signed in: the picture at the foot of the menu and the account screen, with the library in numbers and the time listened on this TV.
use anyhow::Result;
use sdl2::rect::Rect;

use super::sheet::Sheet;
use super::pieces::{Stage, rect_of, grow, ease, scroll_to, symbol_for};
use super::theme::{DIM_TEXT, Smooth, TEXT, mix};
use super::{Hit, ACCOUNT, Interface, MARGIN_X, MARGIN_Y, Pace, SHORT_SCREEN, Key, Screen, X0};
use crate::app_data::{Load, Card, TopPlayed, Request};
use crate::drawing::{Weight, with_alpha, icon};
use crate::language::{self, t};
use crate::images::Shape;
use crate::spotify::State;

const BUTTONS: usize = 2;
/// Name, card type and library filter that shows only it; Liked Songs open directly.
const NUMBERS: [(&str, &str, usize); 5] = [("Likes", "collection", 0), ("Playlists", "playlist", 1), ("Albums", "album", 2), ("Artists", "artist", 3), ("Podcasts", "show", 4)];
const BARS: usize = 14;
/// The bottom panel: this TV's time, or what the account played the most in each period.
const TABS: [(&str, &str); 5] = [("Listening time", ""), ("Top 4 weeks", "SHORT_TERM"), ("Top 6 months", "MID_TERM"), ("Top 1 year", "LONG_TERM"), ("Wrapped", "")];
/// Has no panel: OK opens it in full screen.
const WRAPPED: usize = 4;
const FIRST_TAB: usize = BUTTONS + NUMBERS.len();
const FIRST_ITEM: usize = FIRST_TAB + TABS.len();
/// Per column: songs on the left, artists on the right.
const ITEMS: usize = 10;

#[derive(Default)]
pub struct AccountPanel {
    /// buttons first, then the numbers, the tabs and the top lists
    pub focus: usize,
    tab: usize,
    /// how many each column has in the last drawing
    fitting: [usize; 2],
    scroll: Smooth,
    /// how far the header went up to give the list room
    raised: Smooth,
    /// got to the list with the arrows: with the pointer, a moving screen would take the item from under it
    in_list: bool,
}

impl AccountPanel {
    /// Column and row of the focused top item.
    fn item(&self) -> Option<(usize, usize)> {
        let i = self.focus.checked_sub(FIRST_ITEM)?;
        Some((i / ITEMS, i % ITEMS))
    }

    pub fn on_item(&self) -> bool {
        self.item().is_some()
    }
}

/// Day since 1970 as a readable date (Howard Hinnant's algorithm).
fn data(day: i64, language: &str) -> String {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let (d, month) = (of_year - (153 * m + 2) / 5 + 1, if m < 10 { m + 3 } else { m - 9 });
    let year = year + era * 400 + i64::from(month <= 2);
    if language == "en" { format!("{year}-{month:02}-{d:02}") } else { format!("{d:02}/{month:02}/{year}") }
}

fn duration(seconds: u32) -> String {
    let minutes = seconds / 60;
    if minutes < 60 { format!("{minutes} min") } else { format!("{} h {} min", minutes / 60, minutes % 60) }
}

fn how_many(library: &[Card], kind: &str) -> usize {
    let mut of_this = library.iter().filter(|c| c.kind() == kind);
    if kind == "collection" { of_this.next().map_or(0, |c| c.count as usize) } else { of_this.count() }
}

impl Interface {
    pub(super) fn account_key(&mut self, key: Key) {
        self.move_in_account(key);
        self.account.in_list = self.account.focus >= FIRST_TAB;
    }

    fn move_in_account(&mut self, key: Key) {
        let focus = self.account.focus;
        let in_buttons = focus < BUTTONS;
        if let Some((column, line)) = self.account.item() {
            return self.top_played_key(key, column, line);
        }
        if focus >= FIRST_TAB {
            return self.account_tab_key(key, focus - FIRST_TAB);
        }
        match key {
            Key::Left if focus == 0 || focus == BUTTONS => self.open_menu(),
            Key::Left => self.account.focus -= 1,
            Key::Right if focus + 1 != BUTTONS && focus + 1 < BUTTONS + NUMBERS.len() => self.account.focus += 1,
            Key::Down if in_buttons => self.account.focus = BUTTONS,
            Key::Down => self.account.focus = FIRST_TAB + self.account.tab,
            Key::Up if !in_buttons => self.account.focus = 0,
            Key::Ok => match focus {
                0 => self.sheets.push(Sheet::sign_out()),
                1 => self.go_to(Screen::Settings),
                _ => self.open_number(focus - BUTTONS),
            },
            _ => {}
        }
    }

    fn account_tab_key(&mut self, key: Key, tab: usize) {
        match key {
            Key::Left if tab == 0 => self.open_menu(),
            Key::Left => self.show_account_tab(tab - 1),
            Key::Right if tab + 1 < TABS.len() => self.show_account_tab(tab + 1),
            Key::Up => self.account.focus = BUTTONS,
            Key::Ok if tab == WRAPPED => self.open_wrapped(),
            Key::Down | Key::Ok => match self.account.fitting {
                [0, 0] if key == Key::Ok => self.show_account_tab(tab),
                [0, 0] => self.down_to_mini(),
                [0, _] => self.account.focus = FIRST_ITEM + ITEMS,
                _ => self.account.focus = FIRST_ITEM,
            },
            _ => {}
        }
    }

    fn top_played_key(&mut self, key: Key, column: usize, line: usize) {
        let fitting = self.account.fitting;
        let em = |column: usize, line: usize| FIRST_ITEM + column * ITEMS + line;
        match key {
            Key::Up if line > 0 => self.account.focus -= 1,
            Key::Up => self.account.focus = FIRST_TAB + self.account.tab,
            Key::Down if line + 1 < fitting[column] => self.account.focus += 1,
            Key::Down => self.down_to_mini(),
            Key::Right if column == 0 && fitting[1] > 0 => self.account.focus = em(1, line.min(fitting[1] - 1)),
            Key::Left if column == 1 && fitting[0] > 0 => self.account.focus = em(0, line.min(fitting[0] - 1)),
            Key::Left => self.open_menu(),
            Key::Ok | Key::Menu => {
                let found_it = self.top_played().ready().and_then(|m| [&m.0, &m.1][1 - column].get(line).cloned());
                match found_it {
                    Some(card) if key == Key::Ok => self.open_card(card),
                    Some(card) => self.options_for(card),
                    None => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn show_account_tab(&mut self, tab: usize) {
        (self.account.tab, self.account.focus, self.account.fitting, self.account.scroll) = (tab, FIRST_TAB + tab, [0; 2], Smooth::default());
        let period = TABS[tab].1;
        let missing = matches!(self.top_played(), Load::Nothing | Load::Failed);
        if !period.is_empty() && missing {
            self.ask(Request::TopPlayed(period.into()));
        }
    }

    #[cfg(debug_assertions)]
    pub fn focus_top_played(&mut self, line: usize) {
        (self.account.focus, self.account.in_list) = (FIRST_ITEM + line, true);
    }

    /// (artists, songs) of the chosen period.
    fn top_played(&self) -> Load<TopPlayed> {
        let app_data = self.app_data.lock().unwrap();
        if app_data.top_played.0 == TABS[self.account.tab].1 { app_data.top_played.1.clone() } else { Load::Nothing }
    }

    fn open_number(&mut self, which: usize) {
        let liked = self.app_data.lock().unwrap().library.ready().and_then(|b| b.iter().find(|c| c.kind() == "collection").cloned());
        match (NUMBERS[which].2, liked) {
            (0, Some(liked)) => self.open_card(liked),
            (0, None) => {}
            (filter, _) => {
                self.library.set_filter(filter);
                self.go_to(Screen::Library);
                self.path.push((Screen::Account, Default::default()));
            }
        }
    }

    /// Round picture; without one, the first letter of the name.
    fn portrait(&mut self, c: &mut Stage, state: &State, area: Rect, shape: fn(u32) -> Shape, alpha: f32) -> Result<()> {
        let initial = state.account.chars().next().map(|l| l.to_uppercase().to_string()).unwrap_or_default();
        if !state.photo.is_empty() || initial.is_empty() {
            return self.cover(c, &state.photo, area, area.width() as i32, shape, icon::PERSON, alpha);
        }
        let ground = with_alpha(self.theme.container, alpha);
        match shape(1) {
            Shape::Cookie(_) => c.p.cookie(area, 0.0, ground)?,
            _ => c.p.rounded(area, area.width() as i32 / 2, ground)?,
        }
        c.p.text_centered(&initial, area, (area.width() / 2) as u16, Weight::Bold, with_alpha(self.theme.primary, alpha))
    }

    /// Visible with the menu closed: tells whose account it is without opening anything.
    pub(super) fn account_in_menu(&mut self, c: &mut Stage, state: &State, width: i32, amount: f32, vanishing: f32) -> Result<()> {
        let theme = self.theme;
        let area = rect_of(MARGIN_X - 22, c.p.height - MARGIN_Y - 88, width - MARGIN_X - 8, 84);
        let lit = self.glow(c.dt, Hit::Menu(ACCOUNT), self.menu == Some(ACCOUNT));
        c.p.rounded(area, 42, with_alpha(theme.primary, lit * vanishing))?;
        let photo = rect_of(area.x + 8, area.y + 8, 68, 68);
        if self.screen == Screen::Account {
            c.p.rounded(grow(photo, 5), 39, with_alpha(mix(theme.primary, theme.on_primary, lit), vanishing))?;
        }
        self.portrait(c, state, photo, Shape::Disc, vanishing)?;
        if amount > 0.3 {
            let alpha = (amount - 0.3) / 0.7;
            let name = if state.account.is_empty() { t("Account") } else { &state.account };
            c.p.text(name, area.x + 96, area.y + 6, 220, 30, Weight::Bold, with_alpha(mix(TEXT, theme.on_primary, lit), alpha))?;
            c.p.text(t("View account"), area.x + 96, area.y + 43, 220, 25, Weight::Normal, with_alpha(mix(DIM_TEXT, theme.on_primary, lit), alpha))?;
        }
        self.hits.push((area, Hit::Menu(ACCOUNT)));
        Ok(())
    }

    pub(super) fn draw_account(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let short_screen = c.p.height < SHORT_SCREEN;
        let (base, wide) = (self.base(c, state), c.p.width - X0 - MARGIN_X);
        let side = if short_screen { 176 } else { 250 };
        let gap = if short_screen { 22 } else { 40 };
        let focus = self.account.focus;
        let needed = self.account.in_list && (focus >= FIRST_ITEM || short_screen && focus >= FIRST_TAB);
        if self.account.raised.fraction(if needed { 1.0 } else { 0.0 }, c.dt, 12.0) {
            self.set_pace(Pace::Lively);
        }
        let raised = self.account.raised.0;
        let top = MARGIN_Y - ((side + gap + 124 + gap) as f32 * raised) as i32;
        if raised < 0.95 {
            self.account_header(c, state, rect_of(X0, top, wide, side), short_screen)?;
            self.account_numbers(c, top + side + gap, wide, self.in_content(), focus)?;
        }
        let y = top + side + gap + 124 + gap;
        self.account_panel(c, state, rect_of(X0, y, wide, base - y))
    }

    fn account_header(&mut self, c: &mut Stage, state: &State, area: Rect, short_screen: bool) -> Result<()> {
        let theme = self.theme;
        let (top, side, wide) = (area.y, area.height() as i32, area.width() as i32);
        self.portrait(c, state, rect_of(X0, top, side, side), Shape::Cookie, 1.0)?;
        let (x, room) = (X0 + side + 44, wide - side - 44);
        let body: u16 = if short_screen { 48 } else { 68 };
        let name = if state.account.is_empty() { &state.user } else { &state.account };
        c.p.text(t("Spotify account"), x, top, room, 28, Weight::Bold, theme.primary)?;
        c.p.text(name, x, top + 32, room, body, Weight::Bold, TEXT)?;
        let mut about = if state.premium { "Spotify Premium".to_owned() } else { "Spotify".to_owned() };
        if state.followers > 0 {
            about = format!("{about}, {} {}", state.followers, t(if state.followers == 1 { "follower" } else { "followers" }));
        }
        let mut y = top + 32 + i32::from(body) * 5 / 4;
        if !short_screen {
            c.p.text(&about, x, y, room, 30, Weight::Normal, DIM_TEXT)?;
            y += 58;
        }
        let has_focus = self.in_content();
        let focus = self.account.focus;
        let mut xb = x;
        for (i, (symbol, name)) in [(icon::SIGN_OUT, "Sign out"), (icon::SETTINGS, "Settings")].into_iter().enumerate() {
            let width = c.p.measure_text(t(name), 32, Weight::Bold) + 150;
            self.button(c, symbol, t(name), rect_of(xb, y, width, 76), Hit::Button(i), has_focus && focus == i)?;
            xb += width + 16;
        }
        Ok(())
    }

    fn account_panel(&mut self, c: &mut Stage, state: &State, area: Rect) -> Result<()> {
        let (y, wide) = (area.y, area.width() as i32);
        let (has_focus, focus) = (self.in_content(), self.account.focus);
        let mut xa = X0;
        for (i, (name, _)) in TABS.into_iter().enumerate() {
            xa = self.pill(c, t(name), xa, y, Hit::Tab(i), has_focus && focus == FIRST_TAB + i, self.account.tab == i)?;
        }
        let where_from = t(if self.account.tab == 0 { "Only what played on this TV" } else { "From your account, on every device" });
        let width = c.p.measure_text(where_from, 26, Weight::Normal);
        if xa + width + 20 < X0 + wide {
            c.p.text(where_from, X0 + wide - width, y + 18, width + 4, 26, Weight::Normal, DIM_TEXT)?;
        }
        let area = rect_of(X0, y + 84, wide, area.height() as i32 - 84);
        match self.account.tab {
            0 => self.listening_time(c, state, area),
            WRAPPED => {
                c.p.rounded(area, 32, self.theme.surface)?;
                c.p.text_centered(t("OK opens your minutes, top songs and the time machine"), area, 30, Weight::Normal, DIM_TEXT)
            }
            _ => self.draw_top_played(c, area),
        }
    }

    fn draw_top_played(&mut self, c: &mut Stage, area: Rect) -> Result<()> {
        let load_state = self.top_played();
        let is_blank = |m: &TopPlayed| m.0.is_empty() && m.1.is_empty();
        let notice = match &load_state {
            Load::Loaded(more) if !is_blank(more) => "",
            Load::Loaded(_) => "Spotify doesn't have enough for this period yet",
            Load::Failed => "It didn't load. Check the TV's internet",
            _ => "Loading…",
        };
        let Some(more) = load_state.ready().filter(|_| notice.is_empty()) else {
            self.account.fitting = [0; 2];
            c.p.rounded(area, 32, self.theme.surface)?;
            return c.p.text_centered(t(notice), area, 30, Weight::Normal, DIM_TEXT);
        };
        const TALL: i32 = 88;
        let (room, wide) = (area.height() as i32, (area.width() as i32 - 24) / 2);
        self.account.fitting = [more.1.len().min(ITEMS), more.0.len().min(ITEMS)];
        let total = self.account.fitting[0].max(self.account.fitting[1]);
        let hit = self.account.item().map_or(0.0, |(_, line)| scroll_to(self.account.scroll.0, line, TALL, room, total));
        if self.account.scroll.go(hit, c.dt) {
            self.set_pace(Pace::Lively);
        }
        let before = c.p.clip_within(area);
        for (column, cards) in [&more.1, &more.0].into_iter().enumerate() {
            for (line, card) in cards.iter().take(ITEMS).enumerate() {
                let y = area.y + line as i32 * TALL - self.account.scroll.0 as i32;
                if (area.y - TALL..area.bottom()).contains(&y) {
                    let area = rect_of(area.x + column as i32 * (wide + 24), y, wide, TALL - 8);
                    self.top_row(c, card, area, FIRST_ITEM + column * ITEMS + line, line + 1)?;
                }
            }
        }
        c.p.clip_to(before);
        // there's more below
        if total as i32 * TALL - self.account.scroll.0 as i32 > room + 10 {
            c.p.fade(rect_of(area.x, area.bottom() - 60, area.width() as i32, 60), self.theme.background, false)?;
        }
        Ok(())
    }

    fn top_row(&mut self, c: &mut Stage, card: &Card, area: Rect, i: usize, place: usize) -> Result<()> {
        let theme = self.theme;
        let focused = self.in_content() && self.account.focus == i;
        let lit = self.glow(c.dt, Hit::Button(i), focused);
        let tall = area.height() as i32;
        c.p.rounded(area, 24, mix(theme.surface, theme.primary, lit))?;
        let [faint, color] = [DIM_TEXT, TEXT].map(|from| mix(from, theme.on_primary, lit));
        c.p.text_centered(&place.to_string(), rect_of(area.x + 8, area.y, 56, tall), 30, Weight::Bold, faint)?;
        let side = tall - 16;
        let artist = card.kind() == "artist";
        let shape = if artist { Shape::Disc } else { Shape::Card };
        self.cover(c, &card.cover, rect_of(area.x + 70, area.y + 8, side, side), side, shape, symbol_for(card.kind()), 1.0)?;
        let (x, room) = (area.x + 70 + side + 20, area.width() as i32 - side - 114);
        let middle = area.y + tall / 2;
        if artist {
            self.marquee(c, &card.title, x, middle - 21, room, 31, Weight::Bold, color, focused)?;
        } else {
            self.marquee(c, &card.title, x, middle - 36, room, 29, Weight::Bold, color, focused)?;
            c.p.text(&card.subtitle, x, middle + 2, room, 25, Weight::Normal, faint)?;
        }
        self.hits.push((area, Hit::Button(i)));
        Ok(())
    }

    fn account_numbers(&mut self, c: &mut Stage, y: i32, wide: i32, has_focus: bool, focus: usize) -> Result<()> {
        let theme = self.theme;
        let library = self.app_data.lock().unwrap().library.ready().cloned();
        let step = (wide + 16) / NUMBERS.len() as i32;
        for (i, (name, kind, _)) in NUMBERS.into_iter().enumerate() {
            let area = rect_of(X0 + i as i32 * step, y, step - 16, 124);
            let lit = self.glow(c.dt, Hit::Button(BUTTONS + i), has_focus && focus == BUTTONS + i);
            c.p.rounded(area, 28, mix(theme.surface, theme.primary, lit))?;
            let symbol = if kind == "collection" { icon::LIKED } else { symbol_for(kind) };
            c.p.text_centered(symbol, rect_of(area.x + 14, y, 72, 124), 40, Weight::Icon, mix(theme.primary, theme.on_primary, lit))?;
            let value = library.as_ref().map_or("…".into(), |b| how_many(b, kind).to_string());
            let room = area.width() as i32 - 106;
            c.p.text(&value, area.x + 94, y + 16, room, 42, Weight::Bold, mix(TEXT, theme.on_primary, lit))?;
            c.p.text(t(name), area.x + 94, y + 70, room, 27, Weight::Normal, mix(DIM_TEXT, theme.on_primary, lit))?;
            self.hits.push((area, Hit::Button(BUTTONS + i)));
        }
        Ok(())
    }

    /// Totals on the left and one bar per day on the right.
    fn listening_time(&mut self, c: &mut Stage, state: &State, area: Rect) -> Result<()> {
        let theme = self.theme;
        self.account.fitting = [0; 2];
        let (y, tall) = (area.y, area.height() as i32);
        c.p.rounded(rect_of(area.x, y, area.width() as i32, tall), 32, theme.surface)?;
        let total_of = |days: usize| state.listening.iter().rev().take(days).sum::<u32>();
        let (total, since) = state.listening_total;
        if total < 60 {
            return c.p.text_centered(t("The time you listen here shows up in this panel"), rect_of(area.x, y, area.width() as i32, tall), 30, Weight::Normal, DIM_TEXT);
        }
        let line = (tall - 24) / 4;
        let since = format!("{} {}", t("Since"), data(since, language::spotify_code()));
        for (i, (name, seconds)) in [(t("Today"), total_of(1)), (t("7 days"), total_of(7)), (t("30 days"), total_of(30)), (&since, total)].into_iter().enumerate() {
            let yl = y + 12 + i as i32 * line + (line - 34) / 2;
            c.p.text(name, area.x + 36, yl, 270, 28, Weight::Normal, DIM_TEXT)?;
            c.p.text(&duration(seconds), area.x + 310, yl - 2, 230, 32, Weight::Bold, if i == 3 { theme.primary } else { TEXT })?;
        }
        let entered = if self.settings.animate() { ease(self.opened_at, 0.7) } else { 1.0 };
        if entered < 1.0 {
            self.set_pace(Pace::Lively);
        }
        let days = &state.listening[state.listening.len().saturating_sub(BARS)..];
        let largest = days.iter().copied().max().unwrap_or(0).max(1);
        let (x0, room) = (area.x + 570, area.width() as i32 - 570 - 36);
        let (step, full) = (room / days.len().max(1) as i32, tall - 56);
        for (i, seconds) in days.iter().enumerate() {
            let height = if *seconds == 0 { 6 } else { ((full as f32 * *seconds as f32 / largest as f32 * entered) as i32).max(12) };
            let width = (step - 12).clamp(8, 44);
            let color = if i + 1 == days.len() { theme.primary } else { mix(theme.container, theme.primary, if *seconds == 0 { 0.0 } else { 0.35 }) };
            let bar = rect_of(x0 + i as i32 * step + (step - width) / 2, y + 28 + full - height, width, height);
            c.p.rounded(bar, (width / 2).min(height / 2).min(12), color)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_come_from_the_library() {
        let card = |uri: &str, count| Card { uri: uri.into(), count, ..Default::default() };
        let library = [card("spotify:user:me:collection", 321), card("spotify:album:a", 0), card("spotify:album:b", 0)];
        assert_eq!(["collection", "album", "artist"].map(|kind| how_many(&library, kind)), [321, 2, 0]);
        assert_eq!((duration(59), duration(3600), duration(5400)), ("0 min".into(), "1 h 0 min".into(), "1 h 30 min".into()));
        assert_eq!([0, 11_016, 20_815].map(|day| data(day, "pt-BR")), ["01/01/1970", "29/02/2000", "28/12/2026"]);
        assert_eq!(data(20_815, "en"), "2026-12-28");
    }
}
