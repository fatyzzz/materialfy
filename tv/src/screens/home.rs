use anyhow::Result;

use super::pieces::{Stage, ROW};
use super::{Interface, MARGIN_Y, Key, X0};
use crate::app_data::{Load, Card, Request};
use crate::language::t;
use crate::drawing::icon;
use crate::spotify::State;

impl Interface {
    pub(super) fn home_key(&mut self, key: Key) {
        let load_state = self.app_data.lock().unwrap().home.clone();
        let Some(sections) = load_state.ready() else {
            match key {
                Key::Ok if matches!(load_state, Load::Failed) => self.ask(Request::Home),
                Key::Left => self.open_menu(),
                Key::Down => self.down_to_mini(),
                _ => {}
            }
            return;
        };
        match key {
            Key::Ok | Key::Menu => {
                let Some(card) = self.home.card(sections).cloned() else { return };
                if key == Key::Ok && self.home.in_radio(sections) {
                    self.play_radio(card)
                } else if key == Key::Ok { self.open_card(card) } else { self.options_for(card) }
            }
            _ if self.home.move_focus(key, sections) => {}
            Key::Left => self.open_menu(),
            Key::Down => self.down_to_mini(),
            _ => {}
        }
    }

    fn play_radio(&mut self, from: Card) {
        let parts: Vec<&str> = from.uri.rsplitn(3, ':').collect();
        let [id, kind, _] = parts[..] else { return };
        let radio = format!("spotify:station:{kind}:{id}");
        self.play_card(radio, None, false, Card { subtitle: t("Radio").into(), duration_ms: 0, ..from });
    }

    pub(super) fn draw_home(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let load_state = self.app_data.lock().unwrap().home.clone();
        let base = self.base(c, state);
        match &load_state {
            Load::Loaded(sections) if !sections.is_empty() => {
                let focused = self.in_content();
                self.rows(c, sections, X0, base, focused)
            }
            Load::Nothing | Load::Pending => self.card_skeletons(c, X0, MARGIN_Y + 66, base, ROW),
            _ => self.notice(c, &load_state, icon::SONG, "Spotify has no suggestions yet. Search to get started", X0, base),
        }
    }
}
