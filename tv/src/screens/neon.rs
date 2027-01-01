//! Wrapped's background: blurred neon, computed by formula in a tiny image that SDL stretches and smooths.
//! Even so a frame costs tens of ms on the 2018 LG: another thread computes a few, and the screen only fades between them.
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::{Result, anyhow};
use sdl2::pixels::Color;
use sdl2::render::Texture;

use super::pieces::Stage;
use crate::drawing::texture;

const WIDE: usize = 96;
const TALL: usize = 54;
/// from one computed frame to the next
const STEP_S: f32 = 0.16;
const DARK_RGB: [f32; 3] = [30.0, 30.0, 30.0];

type Frame = Vec<u8>;

#[derive(Clone, Copy, PartialEq)]
struct Request {
    drawing: &'static str,
    color: u32,
    when: f32,
}

#[derive(Default)]
pub struct Neon {
    painter: Option<(Sender<Request>, Receiver<Frame>)>,
    waiting: bool,
    before: Option<Texture>,
    now: Option<Texture>,
    /// from 0 (only the previous one) to 1 (only the current one)
    blend: f32,
    when: f32,
    done: Option<(&'static str, u32)>,
}

fn noise_at(x: f32, y: f32) -> f32 {
    ((x * 127.1 + y * 311.7).sin() * 43_758.547).rem_euclid(1.0)
}

fn cloud(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let softness = |f: f32| f * f * (3.0 - 2.0 * f);
    let (fx, fy) = (softness(x - ix), softness(y - iy));
    let lerp = |a: f32, b: f32, f: f32| a + (b - a) * f;
    lerp(lerp(noise_at(ix, iy), noise_at(ix + 1.0, iy), fx), lerp(noise_at(ix, iy + 1.0), noise_at(ix + 1.0, iy + 1.0), fx), fy)
}

fn wave(x: f32) -> f32 {
    0.5 + 0.5 * (std::f32::consts::TAU * x).cos()
}

/// 0 before `low`, 1 after `high`; works the other way around too.
fn ramp(from: f32, until: f32, x: f32) -> f32 {
    let f = ((x - from) / (until - from)).clamp(0.0, 1.0);
    f * f * (3.0 - 2.0 * f)
}

const ASPECT: f32 = 16.0 / 9.0;

/// How bright the point is; the screen's middle is (0, 0) and the height goes from -1 to 1.
fn glow_at(drawing: &str, x: f32, y: f32, t: f32) -> f32 {
    match drawing {
        "waves" => {
            let (qx, qy) = (x + 0.35 * cloud(x * 1.3 + t * 0.2, y * 1.3), y + 0.35 * cloud(x * 1.3 + 7.0, y * 1.3 - t * 0.17));
            ramp(0.45, 1.25, (qy - qx * 0.28).abs()) * (0.35 + 0.65 * cloud(qx * 1.7 + t * 0.15, qy * 1.7))
        }
        "rings" => {
            let (qx, qy) = (x * 0.75, (y.abs() - 1.02) * 1.9);
            let d = qx.hypot(qy);
            wave(d * 1.9 - qy.atan2(qx) * 0.16 - t * 0.1) * ramp(1.35, 0.3, d)
        }
        "petals" => {
            let turned = x / ASPECT + y < 0.0;
            let (qx, qy) = if turned { (-x, -y) } else { (x, y) };
            let through_app = qx * 0.9 - qy * 0.55 + if turned { 0.3 } else { 0.0 };
            wave(through_app * 1.7 + 0.12 * (qy * 3.0 + t * 0.5).sin() + t * 0.03) * ramp(0.75, 1.75, qx / ASPECT + qy + 0.25 * cloud(qx * 2.0, qy * 2.0 + t * 0.1))
        }
        "mist" => {
            let d = (x + ASPECT).hypot(y + 1.0).min((x - ASPECT).hypot(y - 1.0));
            0.55 * ramp(1.5, 0.0, d + 0.3 * cloud(x + t * 0.12, y))
        }
        "planet" => {
            let d = x.hypot(y - 2.15) - 1.55;
            let ground = ramp(0.48, 0.62, cloud(x * 2.6 + t * 0.06, y * 2.6 + 3.0));
            // the edge fades out: a hard one turns into stairs when the image is stretched
            let outside = ramp(-0.1, 0.03, d);
            0.6 * (-d.max(0.0) * 4.5).exp() * outside + ground * (0.25 + 0.75 * cloud(x * 5.0 + 9.0, y * 5.0)) * (1.0 - outside)
        }
        "flight" => {
            let (a, r) = (y.atan2(x) * 7.0, x.hypot(y));
            let sorte = noise_at(a.floor(), 3.0);
            let edge_at = (sorte + t * (0.1 + 0.12 * sorte)).rem_euclid(1.0) * 2.4;
            let streak = ramp(0.42, 0.0, (a.rem_euclid(1.0) - 0.5).abs() * r) * ramp(edge_at + 0.05, edge_at - 0.05, r) * ramp(edge_at - 0.6, edge_at, r);
            if sorte > 0.4 { streak * ramp(0.1, 0.7, r) } else { 0.0 }.max(0.28 * ramp(0.8, 1.7, r))
        }
        _ => {
            let d = (x * 0.62).hypot(1.32 - y.abs());
            wave(d * 3.1 + t * 0.12) * ramp(1.15, 0.12, d)
        }
    }
}

pub fn pattern_for(id: &str) -> &'static str {
    const QUAL: [(&str, &str); 12] = [
        ("minutes", "waves"), ("top-genre", "rings"), ("top-playlists", "rings"), ("top-song", "petals"), ("intro-track", "petals"), ("summary", "petals"),
        ("artist", "mist"), ("top-artist", "mist"), ("relationship", "mist"), ("wrapped-places", "mist"), ("wrapped-twin", "planet"), ("time-machine", "flight"),
    ];
    QUAL.iter().find(|(beginning, _)| id.starts_with(beginning)).map_or("arcs", |(_, drawing)| drawing)
}

/// From dark to light, following the page's color.
fn tones(color: u32) -> [[f32; 3]; 3] {
    let rgb = |c: u32| [(c >> 16 & 255) as f32, (c >> 8 & 255) as f32, (c & 255) as f32];
    let [r, g, b] = rgb(color);
    if r > g && r > b {
        [0x8A2A22, 0xFF6A55, 0x5FC8F0].map(rgb)
    } else if g > b {
        [0x2C6B12, 0xFF6B4A, 0x8FE3EE].map(rgb)
    } else {
        [0x3A2AA0, 0x7D78F2, 0xA9C64A].map(rgb)
    }
}

fn paint(p: Request) -> Frame {
    let tones = tones(p.color);
    let mut dots = vec![255; WIDE * TALL * 4];
    for (i, dot) in dots.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = ((i % WIDE) as f32 + 0.5) / WIDE as f32 * 2.0 - 1.0;
        let y = ((i / WIDE) as f32 + 0.5) / TALL as f32 * 2.0 - 1.0;
        // behind the text, in the middle, it stays dark
        let is_open = ramp(0.55, 1.05, (x * ASPECT / 1.1).abs().max(y.abs()));
        let f = glow_at(p.drawing, x * ASPECT, y, p.when).clamp(0.0, 1.0) * (0.12 + 0.88 * is_open);
        let mut rgb = DARK_RGB;
        for (tone, (from, until)) in tones.iter().zip([(0.05, 0.35), (0.35, 0.62), (0.62, 0.92)]) {
            let f = ramp(from, until, f);
            rgb = std::array::from_fn(|k| rgb[k] + (tone[k] - rgb[k]) * f);
        }
        dot[..3].copy_from_slice(&rgb.map(|v| v as u8));
    }
    dots
}

impl Neon {
    /// Covers the whole screen. `animate` false: a single still frame.
    pub fn fill(&mut self, c: &mut Stage, id: &str, color: u32, animate: bool) -> Result<()> {
        let (ask, ready_frames) = self.painter.get_or_insert_with(|| {
            let ((ask, requests), (deliver, ready_frames)) = (channel(), channel());
            // ends by itself when the screen drops the channel
            std::thread::spawn(move || while requests.recv().is_ok_and(|p| deliver.send(paint(p)).is_ok()) {});
            (ask, ready_frames)
        });
        self.blend = (self.blend + c.dt / STEP_S).min(1.0);
        if self.blend >= 1.0 && let Ok(dots) = ready_frames.try_recv() {
            self.waiting = false;
            std::mem::swap(&mut self.before, &mut self.now);
            match &mut self.now {
                Some(picture) => picture.update(None, &dots, WIDE * 4).map_err(|e| anyhow!("{e}"))?,
                empty => *empty = Some(texture(c.p.creator(), WIDE as u32, TALL as u32, &dots)?),
            }
            self.blend = 0.0;
        }
        let want_now = (pattern_for(id), color);
        if !self.waiting && (animate || self.done != Some(want_now)) {
            self.when += STEP_S;
            (self.done, self.waiting) = (Some(want_now), true);
            let _ = ask.send(Request { drawing: want_now.0, color, when: self.when });
        }
        let screen = c.p.fullscreen();
        c.p.flat(screen, Color::RGB(30, 30, 30))?;
        if let Some(before) = &mut self.before {
            c.p.copy_scaled(before, screen, 1.0)?;
        }
        if let Some(now) = &mut self.now {
            c.p.copy_scaled(now, screen, self.blend)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_is_dark_in_the_middle_and_lit_at_the_edge() {
        for drawing in ["arcs", "waves", "rings", "petals", "mist", "planet", "flight"] {
            let dots = paint(Request { drawing, color: 0xF7948B, when: 3.0 });
            let strength = |i: usize| dots[i * 4..i * 4 + 3].iter().map(|v| u32::from(*v)).sum::<u32>();
            assert!(strength(TALL / 2 * WIDE + WIDE / 2) < 130, "{drawing}: the middle belongs to the text");
            assert!((0..WIDE * TALL).map(strength).max().unwrap() > 160, "{drawing} is dark");
        }
    }
}
