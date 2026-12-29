//! Covers: downloads, cuts to the right shape off the screen thread and keeps only the most recent ones.
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use image::imageops::{self, FilterType};
use image::{Rgba, RgbaImage};
use sdl2::pixels::Color;
use sdl2::render::{Texture, TextureCreator};
use sdl2::video::WindowContext;
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

const MAX_KEPT: usize = 90;
/// Counting them isn't enough: 90 large covers would pass 140 MB, all the weakest TV has free.
const MAX_BYTES: usize = if cfg!(webos) { 24 << 20 } else { 96 << 20 };
/// A cover used more recently than this is still on screen.
const ON_SCREEN: Duration = Duration::from_millis(500);
/// A cover that failed to download is asked again after this (the Wi-Fi came back).
const RETRY: Duration = Duration::from_secs(30);
/// The source is 640; more than that only wastes memory on a 4K TV.
const MAX_SIDE: u32 = 640;
const MAX_DOWNLOADS: usize = 4;
const MAX_SIZE: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Card(u32),
    Disc(u32),
    /// Materialfy's wavy cover
    Cookie(u32),
    /// four discs around the center
    Clover(u32),
    /// no cutting: the spinning frame does it
    Whole(u32),
    /// blur to sit behind the whole screen
    Backdrop,
}

impl Shape {
    fn at_limit(self) -> Self {
        match self {
            Self::Card(l) => Self::Card(l.min(MAX_SIDE)),
            Self::Disc(l) => Self::Disc(l.min(MAX_SIDE)),
            Self::Cookie(l) => Self::Cookie(l.min(MAX_SIDE)),
            Self::Clover(l) => Self::Clover(l.min(MAX_SIDE)),
            Self::Whole(l) => Self::Whole(l.min(MAX_SIDE)),
            Self::Backdrop => self,
        }
    }
}

pub struct CoverKey {
    pub texture: Texture,
    pub color: Color,
    pub arrived: Instant,
    bytes: usize,
    used: Instant,
}

enum Slot {
    Downloading,
    Failed(Instant),
    Ready(CoverKey),
}

struct Ready {
    cache_key: (String, Shape),
    pixels: Option<(RgbaImage, Color)>,
}

pub struct Images {
    rt: Handle,
    http: reqwest::Client,
    slots: Arc<Semaphore>,
    tx: Sender<Ready>,
    rx: Receiver<Ready>,
    kept: HashMap<(String, Shape), Slot>,
}

impl Images {
    pub fn new(rt: Handle, http: reqwest::Client) -> Self {
        let (tx, rx) = channel();
        Self { rt, http, slots: Arc::new(Semaphore::new(MAX_DOWNLOADS)), tx, rx, kept: HashMap::new() }
    }

    /// Turns what arrived into textures; true if the screen has to be redrawn.
    pub fn rx(&mut self, creator: &TextureCreator<WindowContext>) -> Result<bool> {
        let mut arrived = false;
        // few per frame: uploading a texture stalls the screen
        while let Ok(ready_one) = self.rx.try_recv() {
            let now = Instant::now();
            let Some((pixels, color)) = ready_one.pixels else {
                self.kept.insert(ready_one.cache_key, Slot::Failed(now));
                continue;
            };
            let texture = crate::drawing::texture(creator, pixels.width(), pixels.height(), &pixels)?;
            self.kept.insert(ready_one.cache_key, Slot::Ready(CoverKey { texture, color, arrived: now, bytes: pixels.len(), used: now }));
            arrived = true;
            break;
        }
        let mut bytes = self.bytes();
        while self.kept.len() > MAX_KEPT || bytes > MAX_BYTES {
            let at = |v: &Slot| match v {
                Slot::Downloading => None,
                Slot::Failed(q) => Some(*q),
                Slot::Ready(c) => Some(c.used),
            };
            let old = self.kept.iter().filter_map(|(k, v)| Some((at(v)?, k))).min_by_key(|(used, _)| *used);
            let Some((used, cache_key)) = old.map(|(q, k)| (q, k.clone())) else { break };
            if used.elapsed() < ON_SCREEN {
                break;
            }
            if let Some(Slot::Ready(cover)) = self.kept.remove(&cache_key) {
                bytes -= cover.bytes;
            }
        }
        Ok(arrived)
    }

    #[cfg(debug_assertions)]
    pub fn arriving(&self) -> bool {
        self.kept.values().any(|v| matches!(v, Slot::Downloading))
    }

    fn bytes(&self) -> usize {
        self.kept.values().map(|v| if let Slot::Ready(c) = v { c.bytes } else { 0 }).sum()
    }

    pub fn drop_off_screen(&mut self) {
        self.kept.retain(|_, v| !matches!(v, Slot::Ready(c) if c.used.elapsed() > ON_SCREEN));
    }

    pub fn forget(&mut self) {
        self.kept.clear();
    }

    pub fn ask(&mut self, url: &str, shape: Shape) -> Option<&mut CoverKey> {
        if url.is_empty() {
            return None;
        }
        let cache_key = (url.to_owned(), shape.at_limit());
        let ask = match self.kept.get(&cache_key) {
            None => true,
            Some(Slot::Failed(at)) => at.elapsed() > RETRY,
            Some(_) => false,
        };
        if ask {
            self.kept.insert(cache_key.clone(), Slot::Downloading);
            let (http, slots, tx) = (self.http.clone(), self.slots.clone(), self.tx.clone());
            self.rt.spawn(async move {
                let _slot = slots.acquire_owned().await;
                let pixels = match download(&http, &cache_key.0, cache_key.1).await {
                    Ok(pixels) => Some(pixels),
                    Err(e) => {
                        log::warn!("cover: {e:#}");
                        None
                    }
                };
                let _ = tx.send(Ready { cache_key, pixels });
            });
        }
        let Slot::Ready(cover) = self.kept.get_mut(&(url.to_owned(), shape.at_limit()))? else { return None };
        cover.used = Instant::now();
        Some(cover)
    }
}

async fn download(http: &reqwest::Client, url: &str, shape: Shape) -> Result<(RgbaImage, Color)> {
    let bytes = match url.strip_prefix("file://") {
        Some(path) if cfg!(debug_assertions) => std::fs::read(path)?,
        _ => {
            let reply = http.get(url).send().await?.error_for_status()?;
            ensure!(reply.content_length().unwrap_or(0) <= MAX_SIZE as u64, "image too big");
            reply.bytes().await?.to_vec()
        }
    };
    ensure!(bytes.len() <= MAX_SIZE, "image too big");
    tokio::task::spawn_blocking(move || {
        let picture = image::load_from_memory(&bytes)?.to_rgba8();
        let color = dominant_color(&picture);
        Ok((clip_to(&picture, shape), color))
    })
    .await?
}

fn clip_to(picture: &RgbaImage, shape: Shape) -> RgbaImage {
    let side = picture.width().min(picture.height());
    let squareness = imageops::crop_imm(picture, (picture.width() - side) / 2, (picture.height() - side) / 2, side, side).to_image();
    let size = match shape {
        Shape::Card(t) | Shape::Disc(t) | Shape::Cookie(t) | Shape::Clover(t) | Shape::Whole(t) => t,
        Shape::Backdrop => {
            let smallest = imageops::resize(&squareness, 64, 64, FilterType::Triangle);
            return imageops::blur(&imageops::crop_imm(&smallest, 0, 14, 64, 36).to_image(), 4.0);
        }
    };
    let mut ready_one = imageops::resize(&squareness, size, size, FilterType::Triangle);
    for (x, y, pixel) in ready_one.enumerate_pixels_mut() {
        pixel[3] = (inside(shape, x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
    }
    ready_one
}

/// How much of the pixel is inside the shape, from 0 to 1.
fn inside(shape: Shape, x: f32, y: f32) -> f32 {
    match shape {
        Shape::Backdrop | Shape::Whole(_) => 1.0,
        Shape::Clover(t) => {
            let (middle, radius) = (t as f32 / 2.0, t as f32 * 0.25);
            let (dx, dy) = ((x - middle).abs(), (y - middle).abs());
            let petal = |a: f32, b: f32| radius - (a - radius).hypot(b) + 0.5;
            petal(dx, dy).max(petal(dy, dx)).max(radius * 1.1 - dx.max(dy))
        }
        Shape::Card(t) => {
            let (middle, radius) = (t as f32 / 2.0, (t as f32 / 12.0).max(8.0));
            let (dx, dy) = ((x - middle).abs() - middle + radius, (y - middle).abs() - middle + radius);
            radius - dx.max(0.0).hypot(dy.max(0.0)) + 0.5
        }
        Shape::Disc(t) => t as f32 / 2.0 - (x - t as f32 / 2.0).hypot(y - t as f32 / 2.0) + 0.5,
        Shape::Cookie(t) => wavy(t as f32 / 2.0, x, y),
    }
}

/// The 12-wave cookie, in a square of side 2 × `radius`.
pub fn wavy(radius: f32, x: f32, y: f32) -> f32 {
    let (dx, dy) = (x - radius, y - radius);
    radius * (0.955 + 0.045 * (dy.atan2(dx) * 12.0).cos()) - dx.hypot(dy) + 0.5
}

/// The color that sets the cover's mood: an average pulled towards the more colorful pixels.
fn dominant_color(picture: &RgbaImage) -> Color {
    let small = imageops::resize(picture, 16, 16, FilterType::Triangle);
    let (mut total_of, mut total) = ([0.0f32; 3], 0.0f32);
    for Rgba([r, g, b, _]) in small.pixels() {
        let (largest, smallest) = (*r.max(g).max(b), *r.min(g).min(b));
        let weight = (f32::from(largest - smallest) / 255.0).powi(2) + 0.002;
        for (s, c) in total_of.iter_mut().zip([r, g, b]) {
            *s += f32::from(*c) * weight;
        }
        total += weight;
    }
    let [r, g, b] = total_of.map(|s| (s / total) as u8);
    Color::RGB(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_color_comes_from_what_is_colorful() {
        let mut picture = RgbaImage::from_pixel(64, 64, Rgba([30, 30, 30, 255]));
        for y in 0..16 {
            for x in 0..64 {
                picture.put_pixel(x, y, Rgba([200, 20, 20, 255]));
            }
        }
        let color = dominant_color(&picture);
        assert!(color.r > 150 && color.g < 60, "{color:?}");
    }

    #[test]
    fn shapes_cut_the_corners_and_keep_the_middle() {
        let picture = RgbaImage::from_pixel(90, 60, Rgba([9, 9, 9, 255]));
        for shape in [Shape::Card(100), Shape::Disc(100), Shape::Cookie(100)] {
            let ready_one = clip_to(&picture, shape);
            assert_eq!((ready_one.dimensions(), ready_one.get_pixel(0, 0)[3], ready_one.get_pixel(50, 50)[3]), ((100, 100), 0, 255), "{shape:?}");
        }
        assert_eq!(clip_to(&picture, Shape::Backdrop).dimensions(), (64, 36));
    }
}
