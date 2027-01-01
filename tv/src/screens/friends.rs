//! What friends are listening to and, beside it, the Jam: listening together by scanning a QR on the screen.
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use sdl2::pixels::Color;
use sdl2::rect::Rect;

use super::sheet::Sheet;
use super::pieces::{Stage, rect_of, scroll_to};
use super::theme::{DIM_TEXT, Smooth, TEXT, mix};
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Pace, SHORT_SCREEN, Key, X0};
use crate::app_data::{Load, JamChange, Request};
use crate::drawing::{Weight, with_alpha, icon};
use crate::language::t;
use crate::images::Shape;
use crate::social::{Friend, Jam};
use crate::spotify::State;

const RETRY: Duration = Duration::from_secs(30);
const LINE: i32 = 112;
const JAM_WIDTH: i32 = 500;
/// A song that started less than this ago is probably still playing.
const STILL_PLAYING_MIN: i64 = 10;

#[derive(Default)]
pub struct FriendsPanel {
    pub focus: usize,
    pub on_jam: bool,
    /// the second tab, in place of who is listening
    pub chats: bool,
    on_tab: bool,
    /// id of the open chat
    pub open_amount: Option<String>,
    /// None: the focus is on the messages
    pub reply: Option<usize>,
    /// the first OK picks, the second sends: there is a real person on the other side
    confirm: bool,
    pub(super) scroll: Smooth,
    requested_at: Option<Instant>,
}

impl FriendsPanel {
    pub fn switch_tab(&mut self, chats: bool) {
        if self.chats != chats || self.open_amount.is_some() {
            *self = Self { chats, on_tab: true, ..Default::default() };
        }
    }

    pub fn close_chat(&mut self) {
        *self = Self { chats: true, ..Default::default() };
    }

    pub(super) fn point_tab(&mut self) {
        self.on_tab = true;
    }

    pub(super) fn open_chat(&mut self, id: &str) {
        *self = Self { chats: true, open_amount: Some(id.into()), reply: Some(0), requested_at: Some(Instant::now()), ..Default::default() };
    }

    pub(super) fn pick_reply(&mut self, which: usize) {
        (self.reply, self.confirm) = (Some(which), false);
    }

    pub(super) fn will_send(&self) -> bool {
        self.confirm
    }

    /// true only on the second OK.
    pub(super) fn confirmed(&mut self) -> bool {
        self.confirm = !self.confirm;
        !self.confirm
    }

    pub(super) fn on_rows(&self) -> bool {
        !self.on_jam && !self.on_tab
    }

    pub fn point_at(&mut self, hit: Hit) {
        match hit {
            Hit::RowAt(i) => (self.focus, self.on_jam, self.on_tab, self.reply) = (i, false, false, None),
            Hit::Button(0) => (self.on_jam, self.on_tab) = (true, false),
            Hit::Button(i) => {
                self.confirm &= self.reply == Some(i - 1);
                self.reply = Some(i - 1);
            }
            _ => {}
        }
    }
}

pub(super) fn how_long_ago(at_ms: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    match (now - at_ms).max(0) / 60_000 {
        min if min < STILL_PLAYING_MIN => t("now").into(),
        min if min < 60 => format!("{min} min"),
        min if min < 24 * 60 => format!("{} h", min / 60),
        min => format!("{} d", min / 1440),
    }
}

impl Interface {
    fn friends(&self) -> Load<Vec<Friend>> {
        self.app_data.lock().unwrap().friends.clone()
    }

    fn jam(&self) -> Option<Jam> {
        self.app_data.lock().unwrap().jam.ready().and_then(|j| (**j).clone())
    }

    pub(super) fn friends_key(&mut self, key: Key) {
        if self.friends.open_amount.is_some() {
            return self.chat_key(key);
        }
        if self.friends.on_tab {
            match key {
                Key::Right if self.friends.chats => (self.friends.on_tab, self.friends.on_jam) = (false, true),
                Key::Right => self.friends.switch_tab(true),
                Key::Left if self.friends.chats => self.friends.switch_tab(false),
                Key::Left => self.open_menu(),
                Key::Down | Key::Ok => self.friends.on_tab = false,
                _ => {}
            }
            return;
        }
        if self.friends.chats && !self.friends.on_jam {
            return self.chats_key(key);
        }
        let load_state = self.friends();
        let friends = load_state.ready().cloned().unwrap_or_default();
        if self.friends.on_jam {
            match key {
                Key::Left if !self.friends.chats && friends.is_empty() && !matches!(load_state, Load::Failed) => (self.friends.on_jam, self.friends.on_tab) = (false, true),
                Key::Left => self.friends.on_jam = false,
                Key::Up => (self.friends.on_jam, self.friends.on_tab) = (false, true),
                Key::Down => self.down_to_mini(),
                Key::Ok => match self.jam() {
                    Some(jam) => self.sheets.push(Sheet::leave_jam(jam.my)),
                    None => {
                        self.notify("Starting the Jam…");
                        self.ask(Request::Jam(JamChange::Start));
                    }
                },
                _ => {}
            }
            return;
        }
        match key {
            Key::Left => self.open_menu(),
            Key::Right => self.friends.on_jam = true,
            Key::Up if self.friends.focus == 0 => self.friends.on_tab = true,
            Key::Up => self.friends.focus -= 1,
            Key::Down if self.friends.focus + 1 < friends.len() => self.friends.focus += 1,
            Key::Down => self.down_to_mini(),
            Key::Ok if matches!(load_state, Load::Failed) => self.ask(Request::Friends),
            Key::Ok | Key::Menu => {
                let Some(friend) = friends.get(self.friends.focus) else { return };
                let card = friend.listening_to.clone();
                if key == Key::Ok { self.open_card(card) } else { self.options_for(card) }
            }
            _ => {}
        }
    }

    pub(super) fn draw_friends(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        if self.friends.requested_at.is_none_or(|em| em.elapsed() > RETRY) {
            self.friends.requested_at = Some(Instant::now());
            match &self.friends.open_amount {
                Some(id) => self.ask(Request::Chat(id.clone())),
                None => self.ask(if self.friends.chats { Request::Chats } else { Request::Friends }),
            }
            self.ask(Request::Jam(JamChange::Check));
        }
        let base = self.base(c, state);
        let jam_x = c.p.width - MARGIN_X - JAM_WIDTH;
        self.draw_jam(c, rect_of(jam_x, MARGIN_Y, JAM_WIDTH, base - MARGIN_Y))?;
        if self.friends.open_amount.is_some() {
            return self.draw_chat(c, state, rect_of(X0, MARGIN_Y, jam_x - X0 - 48, base - MARGIN_Y));
        }
        let mut x = X0;
        for (i, name) in ["Listening", "Chats"].into_iter().enumerate() {
            let is_on = self.friends.chats == (i == 1);
            let focused = self.in_content() && self.friends.on_tab && is_on;
            x = self.pill(c, t(name), x, MARGIN_Y, Hit::Tab(i), focused, is_on)?;
        }
        if self.friends.chats {
            return self.draw_chats(c, rect_of(X0, MARGIN_Y + 92, jam_x - X0 - 48, base - MARGIN_Y - 92));
        }
        let load_state = self.friends();
        let area = rect_of(X0, MARGIN_Y + 92, jam_x - X0 - 48, base - MARGIN_Y - 92);
        match load_state.ready().filter(|a| !a.is_empty()) {
            Some(friends) => self.friends_list(c, friends, area)?,
            None if matches!(load_state, Load::Nothing | Load::Pending) => self.row_skeletons(c, X0, area.y, base)?,
            None => {
                if !matches!(load_state, Load::Failed) && !self.friends.on_tab {
                    // with nobody in the list the Jam is the only place for the focus
                    self.friends.on_jam = true;
                }
                self.nobody(c, matches!(load_state, Load::Failed), "Nobody here. Follow people on Spotify and ask them to turn on listening activity", area)?;
            }
        }
        Ok(())
    }

    pub(super) fn nobody(&mut self, c: &mut Stage, failed: bool, is_blank: &'static str, area: Rect) -> Result<()> {
        let text = if failed { "It didn't load. Check the TV's internet" } else { is_blank };
        let (middle, room) = (area.center().y, area.width() as i32);
        c.p.text_centered(icon::PERSON, rect_of(area.x, middle - 150, room, 100), 84, Weight::Icon, self.theme.primary)?;
        for (i, line) in c.p.wrap(t(text), 34, Weight::Normal, room - 40).iter().enumerate() {
            c.p.text_centered(line, rect_of(area.x, middle - 30 + i as i32 * 46, room, 46), 34, Weight::Normal, TEXT)?;
        }
        if failed {
            let focused = self.in_content() && !self.friends.on_jam && !self.friends.on_tab;
            self.button(c, icon::RETRY, t("Try again"), rect_of(area.center().x - 190, middle + 90, 380, 80), Hit::Retry, focused)?;
        }
        Ok(())
    }

    fn friends_list(&mut self, c: &mut Stage, friends: &[Friend], area: Rect) -> Result<()> {
        self.friends.focus = self.friends.focus.min(friends.len() - 1);
        let (x, room, theme) = (area.x, area.width() as i32, self.theme);
        let hit = scroll_to(self.friends.scroll.0, self.friends.focus, LINE, area.height() as i32, friends.len());
        if self.friends.scroll.go(hit, c.dt) {
            self.set_pace(Pace::Lively);
        }
        let before = c.p.clip_within(area);
        for (i, friend) in friends.iter().enumerate() {
            let y = area.y + i as i32 * LINE - self.friends.scroll.0 as i32;
            if !(area.y - LINE..area.bottom()).contains(&y) {
                continue;
            }
            let line = rect_of(x, y, room, LINE - 10);
            let focused = self.in_content() && !self.friends.on_jam && !self.friends.on_tab && i == self.friends.focus;
            let lit = self.glow(c.dt, Hit::RowAt(i), focused);
            c.p.rounded(line, 28, mix(theme.surface, theme.primary, lit))?;
            let (color, faint) = (mix(TEXT, theme.on_primary, lit), mix(DIM_TEXT, theme.on_primary, lit));
            self.cover(c, &friend.photo, rect_of(x + 14, y + 13, 76, 76), 76, Shape::Disc, icon::PERSON, 1.0)?;
            let at = how_long_ago(friend.at);
            let wide = c.p.measure_text(&at, 28, Weight::Normal);
            c.p.text(&at, line.right() - wide - 24, y + 14, wide + 4, 28, Weight::Normal, faint)?;
            c.p.text(&friend.name, x + 110, y + 11, room - 110 - wide - 50, 32, Weight::Bold, color)?;
            let song = [friend.listening_to.title.as_str(), &friend.listening_to.subtitle].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
            self.marquee(c, &song, x + 110, y + 54, room - 134, 28, Weight::Normal, faint, focused)?;
            self.hits.push((line, Hit::RowAt(i)));
        }
        c.p.clip_to(before);
        Ok(())
    }

    fn draw_jam(&mut self, c: &mut Stage, area: Rect) -> Result<()> {
        let (theme, jam) = (self.theme, self.jam());
        // without a Jam the card is the size of the invitation
        let area = if jam.is_none() { rect_of(area.x, area.y, JAM_WIDTH, 350) } else { area };
        let (x, room, short_screen) = (area.x + 36, JAM_WIDTH - 72, c.p.height < SHORT_SCREEN);
        c.p.rounded(area, 44, theme.surface)?;
        c.p.text(t("Jam"), x, area.y + 26, room, 42, Weight::Bold, TEXT)?;
        let button = rect_of(x, area.bottom() - 104, room, 76);
        let focused = self.in_content() && self.friends.on_jam;
        let phrase = if jam.is_some() { "Scan with a phone to join" } else { "Everyone adds songs to the same queue. The TV shows a code and whoever scans it joins" };
        let mut y = area.y + 88;
        for line in c.p.wrap(t(phrase), 28, Weight::Normal, room) {
            c.p.text(&line, x, y, room, 28, Weight::Normal, DIM_TEXT)?;
            y += 38;
        }
        let Some(jam) = jam else {
            return self.button(c, icon::ADD, t("Start a Jam"), button, Hit::Button(0), focused);
        };
        if let Some(qr) = &jam.invite {
            let side = if short_screen { 220 } else { 320 };
            let frame = rect_of(area.x + (JAM_WIDTH - side) / 2, y + 14, side, side);
            c.p.rounded(frame, 28, Color::RGB(255, 255, 255))?;
            c.p.qr(qr, frame)?;
            y = frame.bottom() + 24;
        }
        for member in &jam.members {
            if y + 62 > button.y {
                break;
            }
            self.cover(c, &member.photo, rect_of(x, y, 52, 52), 52, Shape::Disc, icon::PERSON, 1.0)?;
            c.p.text(&member.name, x + 70, y + 8, room - 70, 30, Weight::Bold, if member.owner_name { theme.primary } else { with_alpha(TEXT, 0.9) })?;
            y += 62;
        }
        self.button(c, icon::SIGN_OUT, t(if jam.my { "End the Jam" } else { "Leave the Jam" }), button, Hit::Button(0), focused)
    }
}
