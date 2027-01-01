//! Spotify chat on the Friends screen: the list of chats and the open one.
use anyhow::Result;
use sdl2::rect::Rect;

use super::friends::how_long_ago;
use super::pieces::{Stage, rect_of, scroll_to};
use super::theme::{DIM_TEXT, TEXT, mix};
use super::{Hit, Interface, Pace, Key};
use crate::chat::{Content, Chat, ChatMessage};
use crate::app_data::{Load, Request};
use crate::drawing::{Weight, icon};
use crate::language::t;
use crate::images::Shape;
use crate::spotify::State;

const LINE: i32 = 112;
const FOOT: i32 = 92;
/// Nobody wants to type on a TV; free text is for the phone.
const REPLIES: [&str; 4] = ["Great song", "Listen together?", "hahaha", "Thanks!"];

fn summary(message: &ChatMessage) -> String {
    let words = match &message.card {
        Some(card) => [card.title.as_str(), &card.subtitle].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "),
        None => message.text.clone(),
    };
    if message.my { format!("{}: {words}", t("You")) } else { words }
}

impl Interface {
    fn chats(&self) -> Load<Vec<Chat>> {
        self.app_data.lock().unwrap().chats.clone()
    }

    fn chat_open(&self) -> Load<Chat> {
        let app_data = self.app_data.lock().unwrap();
        if self.friends.open_amount.as_ref() == Some(&app_data.chat_open.0) { app_data.chat_open.1.clone() } else { Load::Pending }
    }

    pub(super) fn chats_key(&mut self, key: Key) {
        let load_state = self.chats();
        let count = load_state.ready().map_or(0, |c| c.len());
        match key {
            Key::Left => self.open_menu(),
            Key::Right => self.friends.on_jam = true,
            Key::Up if self.friends.focus == 0 => self.friends.point_tab(),
            Key::Up => self.friends.focus -= 1,
            Key::Down if self.friends.focus + 1 < count => self.friends.focus += 1,
            Key::Down => self.down_to_mini(),
            Key::Ok if matches!(load_state, Load::Failed) => self.ask(Request::Chats),
            Key::Ok => {
                let Some(chat_open) = load_state.ready().and_then(|c| c.get(self.friends.focus)) else { return };
                self.friends.open_chat(&chat_open.id);
                self.ask(Request::Chat(chat_open.id.clone()));
            }
            _ => {}
        }
    }

    pub(super) fn chat_key(&mut self, key: Key) {
        let load_state = self.chat_open();
        let messages = load_state.ready().map(|c| c.messages.clone()).unwrap_or_default();
        let Some(reply) = self.friends.reply else {
            match key {
                Key::Left => self.friends.close_chat(),
                Key::Up => self.friends.focus = self.friends.focus.min(messages.len()).saturating_sub(1),
                Key::Down if self.friends.focus + 1 < messages.len() => self.friends.focus += 1,
                Key::Down => self.friends.reply = Some(0),
                Key::Ok | Key::Menu => {
                    let Some(card) = messages.get(self.friends.focus).and_then(|m| m.card.clone()) else { return };
                    if key == Key::Ok { self.open_card(card) } else { self.options_for(card) }
                }
                _ => {}
            }
            return;
        };
        match key {
            Key::Left if reply == 0 => self.friends.close_chat(),
            Key::Left => self.friends.pick_reply(reply - 1),
            Key::Right if reply < REPLIES.len() => self.friends.pick_reply(reply + 1),
            Key::Up if !messages.is_empty() => (self.friends.reply, self.friends.focus) = (None, messages.len() - 1),
            Key::Down => self.down_to_mini(),
            Key::Ok if load_state.ready().is_none() => self.ask(Request::Chat(self.friends.open_amount.clone().unwrap_or_default())),
            Key::Ok if !self.friends.confirmed() => {}
            Key::Ok => {
                let content = match reply.checked_sub(1) {
                    Some(i) => Content::Texto(t(REPLIES[i]).into()),
                    None => {
                        let uri = self.state.lock().unwrap().uri.clone();
                        if uri.is_empty() {
                            return self.notify("Play something first");
                        }
                        Content::SongInfo(uri)
                    }
                };
                self.ask(Request::Say(self.friends.open_amount.clone().unwrap_or_default(), content));
            }
            _ => {}
        }
    }

    pub(super) fn draw_chats(&mut self, c: &mut Stage, area: Rect) -> Result<()> {
        let load_state = self.chats();
        let Some(chats) = load_state.ready().filter(|a| !a.is_empty()) else {
            if matches!(load_state, Load::Nothing | Load::Pending) {
                return self.row_skeletons(c, area.x, area.y, area.bottom());
            }
            return self.nobody(c, matches!(load_state, Load::Failed), "No chats yet. Start one in the phone app", area);
        };
        self.friends.focus = self.friends.focus.min(chats.len() - 1);
        let (room, theme) = (area.width() as i32, self.theme);
        let scrolled = scroll_to(self.friends.scroll.0, self.friends.focus, LINE, area.height() as i32, chats.len());
        if self.friends.scroll.go(scrolled, c.dt) {
            self.set_pace(Pace::Lively);
        }
        let before = c.p.clip_within(area);
        for (i, chat_open) in chats.iter().enumerate() {
            let y = area.y + i as i32 * LINE - self.friends.scroll.0 as i32;
            if !(area.y - LINE..area.bottom()).contains(&y) {
                continue;
            }
            let line = rect_of(area.x, y, room, LINE - 10);
            let focused = self.in_content() && self.friends.on_rows() && i == self.friends.focus;
            let lit = self.glow(c.dt, Hit::RowAt(i), focused);
            c.p.rounded(line, 28, mix(theme.surface, theme.primary, lit))?;
            let (color, faint) = (mix(TEXT, theme.on_primary, lit), mix(DIM_TEXT, theme.on_primary, lit));
            self.cover(c, &chat_open.photo, rect_of(area.x + 14, y + 13, 76, 76), 76, Shape::Disc, icon::PERSON, 1.0)?;
            let last_one = chat_open.messages.last();
            let at = last_one.map(|m| how_long_ago(m.at)).unwrap_or_default();
            let wide = c.p.measure_text(&at, 28, Weight::Normal);
            c.p.text(&at, line.right() - wide - 24, y + 14, wide + 4, 28, Weight::Normal, faint)?;
            c.p.text(&chat_open.name, area.x + 110, y + 11, room - 110 - wide - 50, 32, Weight::Bold, color)?;
            self.marquee(c, &last_one.map(summary).unwrap_or_default(), area.x + 110, y + 54, room - 134, 28, Weight::Normal, faint, focused)?;
            self.hits.push((line, Hit::RowAt(i)));
        }
        c.p.clip_to(before);
        Ok(())
    }

    pub(super) fn draw_chat(&mut self, c: &mut Stage, state: &State, area: Rect) -> Result<()> {
        let id = self.friends.open_amount.clone().unwrap_or_default();
        let (name, photo) = self.chats().ready().and_then(|l| l.iter().find(|x| x.id == id)).map(|x| (x.name.clone(), x.photo.clone())).unwrap_or_default();
        self.cover(c, &photo, rect_of(area.x, area.y, 68, 68), 68, Shape::Disc, icon::PERSON, 1.0)?;
        c.p.text(&name, area.x + 88, area.y + 12, area.width() as i32 - 88, 38, Weight::Bold, TEXT)?;
        let load_state = self.chat_open();
        let middle = rect_of(area.x, area.y + FOOT, area.width() as i32, area.height() as i32 - 2 * FOOT);
        match load_state.ready() {
            Some(chat_open) if !chat_open.messages.is_empty() => self.messages(c, &chat_open.messages, middle)?,
            Some(_) => drop(c.p.text(t("No messages that can be shown here"), middle.x, middle.y + 20, middle.width() as i32, 30, Weight::Normal, DIM_TEXT)?),
            None if matches!(load_state, Load::Failed) => drop(c.p.text(t("Didn't load. OK tries again"), middle.x, middle.y + 20, middle.width() as i32, 30, Weight::Normal, DIM_TEXT)?),
            None => self.row_skeletons(c, middle.x, middle.y, middle.bottom())?,
        }
        self.replies(c, state, rect_of(area.x, area.bottom() - FOOT + 14, area.width() as i32, FOOT - 14))
    }

    fn messages(&mut self, c: &mut Stage, messages: &[ChatMessage], area: Rect) -> Result<()> {
        self.friends.focus = self.friends.focus.min(messages.len() - 1);
        let (theme, room) = (self.theme, area.width() as i32 * 3 / 4);
        let blocos: Vec<(Vec<String>, i32, i32)> = messages
            .iter()
            .map(|m| match &m.card {
                Some(_) => (Vec::new(), room, 104),
                None => {
                    let lines = c.p.wrap(&m.text, 30, Weight::Normal, room - 56);
                    let wide = lines.iter().map(|l| c.p.measure_text(l, 30, Weight::Normal)).max().unwrap_or(0) + 60;
                    let tall = lines.len() as i32 * 40 + 28;
                    (lines, wide, tall)
                }
            })
            .collect();
        // with the focus on the replies, shows the end of the chat
        let until = if self.friends.reply.is_some() { blocos.len() } else { self.friends.focus + 1 };
        let end: i32 = blocos[..until].iter().map(|b| b.2 + 12).sum();
        let hit = (end - area.height() as i32).max(0) as f32;
        if self.friends.scroll.go(hit, c.dt) {
            self.set_pace(Pace::Lively);
        }
        let before = c.p.clip_within(area);
        let mut y = area.y - self.friends.scroll.0 as i32;
        for (i, (message, (lines, wide, tall))) in messages.iter().zip(&blocos).enumerate() {
            let x = if message.my { area.right() - wide } else { area.x };
            let bubble = rect_of(x, y, *wide, *tall);
            y += tall + 12;
            if bubble.bottom() < area.y || bubble.y > area.bottom() {
                continue;
            }
            let focused = self.in_content() && !self.friends.on_jam && self.friends.reply.is_none() && i == self.friends.focus;
            let lit = self.glow(c.dt, Hit::RowAt(i), focused);
            let background = if message.my { theme.container } else { theme.surface };
            c.p.rounded(bubble, 28, mix(background, theme.primary, lit))?;
            let (color, faint) = (mix(TEXT, theme.on_primary, lit), mix(DIM_TEXT, theme.on_primary, lit));
            if let Some(card) = &message.card {
                self.cover(c, &card.cover, rect_of(x + 14, bubble.y + 14, 76, 76), 76, Shape::Card, icon::PLAY, 1.0)?;
                c.p.text(&card.title, x + 110, bubble.y + 14, wide - 134, 30, Weight::Bold, color)?;
                c.p.text(&card.subtitle, x + 110, bubble.y + 54, wide - 134, 26, Weight::Normal, faint)?;
            }
            for (n, line) in lines.iter().enumerate() {
                c.p.text(line, x + 28, bubble.y + 12 + n as i32 * 40, wide - 40, 30, Weight::Normal, color)?;
            }
            self.hits.push((bubble, Hit::RowAt(i)));
        }
        c.p.clip_to(before);
        Ok(())
    }

    fn replies(&mut self, c: &mut Stage, state: &State, area: Rect) -> Result<()> {
        // they don't all fit: the one before the selected opens the row
        let mut x = area.x;
        let before = c.p.clip_within(area);
        let playing = if state.uri.is_empty() { "Send a song" } else { "Send this song" };
        for (i, name) in std::iter::once(playing).chain(REPLIES).enumerate().skip(self.friends.reply.unwrap_or(0).saturating_sub(1)) {
            let picked_one = self.friends.reply == Some(i);
            let name = if picked_one && self.friends.will_send() { "OK again to send" } else { name };
            let focused = self.in_content() && !self.friends.on_jam && picked_one;
            x = self.pill(c, t(name), x, area.y, Hit::Button(i + 1), focused, false)?;
        }
        c.p.clip_to(before);
        Ok(())
    }
}
