use anyhow::Result;
use sdl2::pixels::Color;

use super::pieces::{Stage, rect_of};
use super::theme::{DIM_TEXT, TEXT};
use super::{Interface, MARGIN_X};
use crate::drawing::{Weight, icon};
use crate::language::{t, translated};
use crate::spotify::State;

impl Interface {
    pub(super) fn draw_sign_in(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let theme = self.theme;
        let x = MARGIN_X + 44;
        let middle = c.p.height / 2;
        // saved account: it's only starting, no need to ask to sign in
        if state.qr.is_none() && !state.notice_text.is_empty() {
            let width = c.p.width;
            c.p.text_centered(icon::PLAYING, rect_of(0, middle - 240, width, 140), 110, Weight::Icon, theme.primary)?;
            c.p.text_centered("Materialfy TV", rect_of(0, middle - 70, width, 100), 76, Weight::Bold, TEXT)?;
            return c.p.text_centered(translated(&state.notice_text), rect_of(0, middle + 50, width, 60), 36, Weight::Normal, DIM_TEXT);
        }
        let xq = c.p.width - MARGIN_X - 44 - 540;
        let room = xq - x - 60;
        c.p.text("Materialfy TV", x, middle - 410, room, 96, Weight::Bold, theme.primary)?;
        let phrase = if state.notice_text.is_empty() { t("Sign in once and the TV plays on its own") } else { translated(&state.notice_text) };
        c.p.text(phrase, x, middle - 282, room, 42, Weight::Normal, TEXT)?;
        let area = rect_of(xq, middle - 340, 540, 540);
        c.p.rounded(area, 48, Color::RGB(255, 255, 255))?;
        match &state.qr {
            Some(qr) => {
                let dot = 460 / qr.side as i32;
                let corner = (540 - dot * qr.side as i32) / 2;
                for (i, _) in qr.dots.iter().enumerate().filter(|(_, dim)| **dim) {
                    let (px, py) = ((i % qr.side) as i32, (i / qr.side) as i32);
                    c.p.flat(rect_of(area.x + corner + px * dot, area.y + corner + py * dot, dot, dot), Color::RGB(16, 14, 22))?;
                }
                c.p.text_centered(&qr.code, rect_of(xq, middle + 224, 540, 80), 64, Weight::Bold, TEXT)?;
                c.p.text_centered("spotify.com/pair", rect_of(xq, middle + 306, 540, 40), 30, Weight::Normal, DIM_TEXT)?;
            }
            None => c.p.text_centered(t("Getting a code…"), area, 34, Weight::Normal, Color::RGB(70, 64, 80))?,
        }
        let steps = ["Point your phone's camera at the code", "Sign in and confirm", "Done, just pick the music"];
        for (i, step) in steps.iter().enumerate() {
            let y = middle - 150 + i as i32 * 108;
            c.p.rounded(rect_of(x, y, 76, 76), 38, theme.container)?;
            c.p.text_centered(&(i + 1).to_string(), rect_of(x, y, 76, 76), 38, Weight::Bold, theme.primary)?;
            c.p.text(t(step), x + 110, y + 14, room - 110, 38, Weight::Normal, TEXT)?;
        }
        let other = format!("{} “{}”", t("No camera? In Spotify on your phone, open the device list and pick"), self.settings.name().replace(' ', "\u{a0}"));
        for (i, line) in c.p.wrap(&other, 28, Weight::Normal, room).iter().enumerate() {
            c.p.text(line, x, middle + 230 + i as i32 * 38, room, 28, Weight::Normal, DIM_TEXT)?;
        }
        c.p.text(t("Requires Spotify Premium"), x, middle + 322, room, 28, Weight::Normal, DIM_TEXT)?;
        Ok(())
    }
}
