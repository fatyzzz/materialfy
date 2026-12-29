//! 2D drawing on top of SDL: text, rounded shapes and the progress wave.
//! Everything becomes a texture once and is only copied after that, because the TV's GPU is weak and its CPU even more so.
use std::collections::HashMap;

use ab_glyph::{Font, FontRef, FontVec, Glyph, OutlinedGlyph, PxScale, ScaleFont, point};
use anyhow::{Result, anyhow};
use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::rect::Rect;
use sdl2::render::{BlendMode, Texture, TextureCreator, WindowCanvas};
use sdl2::video::WindowContext;

/// Design units: the screen is always at least this big; a wider or taller TV gets more room.
pub const WIDTH: f32 = 1920.0;
pub const HEIGHT: f32 = 1080.0;
const MAX_TEXTS: usize = 450;

/// Scripts Google Sans doesn't have, in the places where each TV keeps its fonts.
const FALLBACK_FONTS: &[&str] = &[
    "/usr/share/fonts/LG_Display-Regular.ttf",
    "/usr/share/fonts/DroidSansFallback.ttf",
    "/usr/share/fonts/LG_Display_JP.ttf",
    "/usr/share/fonts/DroidKufi-Regular.ttf",
    "/usr/share/fonts/DroidSansThai-Regular.ttf",
    "/usr/share/fonts/LG_Display_Devanagari.ttf",
    "/usr/share/fonts/DroidEmoji.ttf",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto/NotoNaskhArabic-Regular.ttf",
    "/system/fonts/NotoSansCJK-Regular.ttc",
    "/system/fonts/DroidSansFallback.ttf",
    "/system/fonts/NotoNaskhArabic-Regular.ttf",
    "/system/fonts/NotoSansHebrew-Regular.ttf",
    "/system/fonts/NotoSansThai-Regular.ttf",
    "/system/fonts/NotoSansDevanagari-Regular.otf",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Normal,
    Bold,
    Icon,
}

pub mod icon {
    pub const HOME: &str = "\u{e88a}";
    pub const SEARCH: &str = "\u{e8b6}";
    pub const LIBRARY: &str = "\u{e030}";
    pub const PLAYING: &str = "\u{e1b8}";
    pub const PLAY: &str = "\u{e037}";
    pub const PAUSE: &str = "\u{e034}";
    pub const NEXT: &str = "\u{e044}";
    pub const PREVIOUS: &str = "\u{e045}";
    pub const SHUFFLE: &str = "\u{e043}";
    pub const REPEAT: &str = "\u{e040}";
    pub const REPEAT_ONE: &str = "\u{e041}";
    pub const LYRICS: &str = "\u{ec0b}";
    pub const LIKED: &str = "\u{e87d}";
    pub const BACKSPACE: &str = "\u{e14a}";
    pub const SPACE_KEY: &str = "\u{e256}";
    pub const SONG: &str = "\u{e3a1}";
    pub const RADIO: &str = "\u{e03e}";
    pub const ALBUM: &str = "\u{e019}";
    pub const SIGN_OUT: &str = "\u{e9ba}";
    pub const PERSON: &str = "\u{e7fd}";
    pub const QUEUE: &str = "\u{e03d}";
    pub const SETTINGS: &str = "\u{e8b8}";
    pub const MORE: &str = "\u{e5d4}";
    pub const ADD: &str = "\u{e145}";
    pub const CHECK: &str = "\u{e5ca}";
    pub const SLEEP: &str = "\u{e1f9}";
    pub const HASH_ADD: &str = "\u{e03b}";
    pub const FOLLOW: &str = "\u{e7fe}";
    pub const MOVE_UP: &str = "\u{e5d8}";
    pub const MOVE_DOWN: &str = "\u{e5db}";
    pub const REMOVE: &str = "\u{e872}";
    pub const OFFLINE: &str = "\u{e648}";
    pub const PODCAST: &str = "\u{f048}";
    pub const TEXT_SIZE: &str = "\u{e262}";
    pub const PALETTE: &str = "\u{e3b7}";
    pub const TV: &str = "\u{e333}";
    pub const DEVICE: &str = "\u{e333}";
    pub const LAPTOP: &str = "\u{e30a}";
    pub const PHONE: &str = "\u{e32c}";
    pub const SPEAKER: &str = "\u{e32d}";
    pub const LANGUAGE: &str = "\u{e8e2}";
    pub const QUALITY: &str = "\u{e024}";
    pub const EQUALIZER: &str = "\u{e01d}";
    pub const SPEED: &str = "\u{e9e4}";
    pub const CLEAR: &str = "\u{f0ff}";
    pub const ABOUT: &str = "\u{e88e}";
    pub const RETRY: &str = "\u{e5d5}";
    pub const TIMING: &str = "\u{e627}";
    pub const ZOOM: &str = "\u{e8ff}";
    pub const CLOUD: &str = "\u{e2bd}";
    pub const VIDEO: &str = "\u{e1b8}";
    pub const CLOSE: &str = "\u{e14c}";
    pub const VIDEO_CLIP: &str = "\u{e404}";
}

/// Text, size, weight, maximum width and blur.
type TextKey = (String, u16, Weight, u32, u8);

struct ReadyText {
    texture: Texture,
    /// margin around the letters: 2 on each side, plus what the blur spreads
    spare: i32,
    /// in TV pixels
    width: u32,
    height: u32,
    used_one: u64,
}

pub struct Painter {
    pub screen: WindowCanvas,
    /// screen size in design units
    pub width: i32,
    pub height: i32,
    /// TV pixels per design unit
    scale: f32,
    enlarge: f32,
    /// pushes everything drawn (screen change)
    pub offset: (i32, i32),
    creator: TextureCreator<WindowContext>,
    normal: FontRef<'static>,
    bold: FontRef<'static>,
    icon_font: FontRef<'static>,
    /// opened only when a title that needs them shows up
    fallbacks: Option<Vec<FontVec>>,
    texts: HashMap<TextKey, ReadyText>,
    discs: HashMap<i32, Texture>,
    wave: Option<Texture>,
    /// the wavy button, in white
    cookie: Option<Texture>,
    star: Option<Texture>,
    /// the cover's shape at its size, and where the spinning cover is put together
    spin: Option<(Texture, Texture)>,
    fade: Option<Texture>,
    clip: Option<Rect>,
    frame: u64,
}

pub fn with_alpha(color: Color, alpha: f32) -> Color {
    Color::RGBA(color.r, color.g, color.b, (f32::from(color.a) * alpha.clamp(0.0, 1.0)) as u8)
}

fn err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("{e}")
}

/// RGBA pixels → texture with transparency.
pub fn texture(creator: &TextureCreator<WindowContext>, width: u32, height: u32, rgba: &[u8]) -> Result<Texture> {
    let mut texture = creator.create_texture_static(PixelFormatEnum::ABGR8888, width, height).map_err(err)?;
    texture.update(None, rgba, width as usize * 4).map_err(err)?;
    texture.set_blend_mode(BlendMode::Blend);
    Ok(texture)
}

/// White with the transparency given by `coverage`; the color comes in when copying.
fn mask(creator: &TextureCreator<WindowContext>, width: u32, height: u32, coverage: impl Fn(f32, f32) -> f32) -> Result<Texture> {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let alpha = (coverage(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            rgba.extend([255, 255, 255, alpha]);
        }
    }
    texture(creator, width, height, &rgba)
}

/// Average of each point with its row neighbors. Comes out transposed (row becomes column), so calling it twice blurs both axes.
fn blur_image(alphas: &[u8], width: usize, radius: usize) -> Vec<u8> {
    let height = alphas.len() / width;
    let mut output = vec![0; alphas.len()];
    for (y, line) in alphas.chunks_exact(width).enumerate() {
        let mut total_of: u32 = line[..radius.min(width)].iter().map(|a| u32::from(*a)).sum();
        for x in 0..width {
            total_of += line.get(x + radius).map_or(0, |a| u32::from(*a));
            output[x * height + y] = (total_of / (2 * radius as u32 + 1)) as u8;
            total_of -= if x >= radius { u32::from(line[x - radius]) } else { 0 };
        }
    }
    output
}

impl Painter {
    pub fn new_value(mut screen: WindowCanvas) -> Result<Self> {
        screen.set_blend_mode(BlendMode::Blend);
        Ok(Self {
            width: WIDTH as i32,
            height: HEIGHT as i32,
            scale: 1.0,
            enlarge: 1.0,
            offset: (0, 0),
            creator: screen.texture_creator(),
            screen,
            normal: FontRef::try_from_slice(include_bytes!("../assets/GoogleSans-Regular.ttf"))?,
            bold: FontRef::try_from_slice(include_bytes!("../assets/GoogleSans-Bold.ttf"))?,
            icon_font: FontRef::try_from_slice(include_bytes!("../assets/Icons.ttf"))?,
            fallbacks: None,
            texts: HashMap::new(),
            discs: HashMap::new(),
            wave: None,
            cookie: None,
            star: None,
            spin: None,
            fade: None,
            clip: None,
            frame: 0,
        })
    }

    pub fn creator(&self) -> &TextureCreator<WindowContext> {
        &self.creator
    }

    /// Checks the screen size every frame. Drawing at the TV's own pixels keeps text sharp in 720p and in 4K;
    /// stretching a 1080p image didn't.
    fn measure_screen(&mut self) {
        let Ok((width, height)) = self.screen.output_size() else { return };
        let (width, height) = (width.max(1) as f32, height.max(1) as f32);
        let scale = (width / WIDTH).min(height / HEIGHT) * self.enlarge;
        (self.width, self.height) = ((width / scale) as i32, (height / scale) as i32);
        if (scale - self.scale).abs() > 0.001 {
            self.scale = scale;
            self.forget();
        }
    }

    /// A fully transparent window: the video shows, as the TV draws it underneath.
    pub fn vanish(&mut self) {
        self.screen.set_draw_color(sdl2::pixels::Color::RGBA(0, 0, 0, 0));
        self.screen.clear();
        self.screen.present();
    }

    /// Throws away what was on the GPU; everything is rebuilt when it shows up again.
    pub fn forget(&mut self) {
        self.texts.clear();
        self.discs.clear();
        (self.wave, self.fade, self.cookie) = (None, None, None);
        (self.star, self.spin) = (None, None);
    }

    /// Interface size: 1.0 is normal.
    pub fn enlarge(&mut self, amount: f32) {
        self.enlarge = amount;
    }

    /// Design units → TV pixels.
    pub fn px(&self, measure: i32) -> i32 {
        (measure as f32 * self.scale).round() as i32
    }

    /// Pointer position in the window → design units.
    pub fn pointed(&self, x: i32, y: i32) -> (i32, i32) {
        let (window, _) = self.screen.window().size();
        let (output, _) = self.screen.output_size().unwrap_or((window, 1));
        let factor = output as f32 / window.max(1) as f32 / self.scale;
        ((x as f32 * factor) as i32, (y as f32 * factor) as i32)
    }

    /// Rounds the edges, not the size: neighbors stay touching.
    fn on_screen(&self, rect_of: Rect) -> Rect {
        let (x, y) = (rect_of.x + self.offset.0, rect_of.y + self.offset.1);
        let (x0, y0) = (self.px(x), self.px(y));
        let (x1, y1) = (self.px(x + rect_of.width() as i32), self.px(y + rect_of.height() as i32));
        Rect::new(x0, y0, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32)
    }

    pub fn begin(&mut self, background: Color) {
        self.measure_screen();
        self.offset = (0, 0);
        self.clip_to(None);
        self.frame += 1;
        if self.texts.len() > MAX_TEXTS {
            let limit = self.frame.saturating_sub(120);
            self.texts.retain(|_, t| t.used_one > limit);
        }
        self.screen.set_draw_color(background);
        self.screen.clear();
    }

    fn source(&self, weight: Weight) -> &FontRef<'static> {
        match weight {
            Weight::Normal => &self.normal,
            Weight::Bold => &self.bold,
            Weight::Icon => &self.icon_font,
        }
    }

    fn open_fallbacks(&mut self, text: &str, weight: Weight) {
        let source = self.source(weight);
        if self.fallbacks.is_none() && text.chars().any(|c| !c.is_whitespace() && source.glyph_id(c).0 == 0) {
            let opened = FALLBACK_FONTS.iter().filter_map(|path| FontVec::try_from_vec_and_index(std::fs::read(path).ok()?, 0).ok());
            self.fallbacks = Some(opened.collect());
        }
    }

    /// Positions the letters; also returns the total width.
    fn compose(&self, text: &str, px: f32, weight: Weight) -> (Vec<OutlinedGlyph>, f32) {
        let main_font = self.source(weight);
        let scale = |height: f32, em: Option<f32>| PxScale::from(px * height / em.unwrap_or(1000.0));
        let main_scale = scale(main_font.height_unscaled(), main_font.units_per_em());
        let rise = main_font.as_scaled(main_scale).ascent();
        let mut letters = Vec::new();
        let mut pen = 0.0;
        let mut previous = None;
        for c in text.chars() {
            let id = main_font.glyph_id(c);
            let fallback = (id.0 == 0).then(|| self.fallbacks.iter().flatten().find(|f| f.glyph_id(c).0 != 0)).flatten();
            if let Some(source) = fallback {
                let size = scale(source.height_unscaled(), source.units_per_em());
                let glyph: Glyph = source.glyph_id(c).with_scale_and_position(size, point(pen, rise));
                pen += source.as_scaled(size).h_advance(glyph.id);
                letters.extend(source.outline_glyph(glyph));
                previous = None;
                continue;
            }
            let source = main_font.as_scaled(main_scale);
            if let Some(before) = previous {
                pen += source.kern(before, id);
            }
            letters.extend(main_font.outline_glyph(id.with_scale_and_position(main_scale, point(pen, rise))));
            pen += source.h_advance(id);
            previous = Some(id);
        }
        (letters, pen)
    }

    pub fn measure_text(&mut self, text: &str, px: u16, weight: Weight) -> i32 {
        self.open_fallbacks(text, weight);
        self.advance(text, f32::from(px), weight).ceil() as i32
    }

    /// Just the width, without building the letters: it's called far more often than the rasterizer.
    fn advance(&self, text: &str, px: f32, weight: Weight) -> f32 {
        let main_font = self.source(weight);
        let scale = |height: f32, em: Option<f32>| PxScale::from(px * height / em.unwrap_or(1000.0));
        let source = main_font.as_scaled(scale(main_font.height_unscaled(), main_font.units_per_em()));
        let (mut pen, mut previous) = (0.0, None);
        for c in text.chars() {
            let id = main_font.glyph_id(c);
            if id.0 == 0
                && let Some(fallback) = self.fallbacks.iter().flatten().find(|f| f.glyph_id(c).0 != 0)
            {
                let size = scale(fallback.height_unscaled(), fallback.units_per_em());
                pen += fallback.as_scaled(size).h_advance(fallback.glyph_id(c));
                previous = None;
                continue;
            }
            pen += previous.map_or(0.0, |before| source.kern(before, id)) + source.h_advance(id);
            previous = Some(id);
        }
        pen
    }

    /// Cuts whatever goes past `max` with an ellipsis.
    fn shorten(&mut self, text: &str, px: u16, weight: Weight, max: i32) -> String {
        if self.measure_text(text, px, weight) <= max {
            return text.to_owned();
        }
        let letters: Vec<char> = text.chars().collect();
        let (mut room, mut does_not_fit) = (0, letters.len());
        while does_not_fit - room > 1 {
            let middle = (room + does_not_fit) / 2;
            let probe: String = letters[..middle].iter().collect::<String>() + "…";
            if self.measure_text(&probe, px, weight) <= max { room = middle } else { does_not_fit = middle }
        }
        letters[..room].iter().collect::<String>().trim_end().to_owned() + "…"
    }

    /// Splits into lines that fit in `max`.
    // only at the regular space: the non-breaking one (\u{a0}) keeps the TV's name whole
    pub fn wrap(&mut self, text: &str, px: u16, weight: Weight, max: i32) -> Vec<String> {
        let mut lines = vec![String::new()];
        for word in text.split(' ').filter(|p| !p.is_empty()) {
            let current = lines.last().unwrap();
            let probe = if current.is_empty() { word.to_owned() } else { format!("{current} {word}") };
            if current.is_empty() || self.measure_text(&probe, px, weight) <= max {
                *lines.last_mut().unwrap() = probe;
            } else {
                lines.push(word.to_owned());
            }
        }
        lines
    }

    /// Writes on a single line and returns the width used. `y` is the top of the line.
    pub fn text(&mut self, text: &str, x: i32, y: i32, max: i32, px: u16, weight: Weight, color: Color) -> Result<i32> {
        if text.is_empty() || max <= 0 || color.a == 0 {
            return Ok(0);
        }
        let cache_key = self.prepare(text, px, weight, max as u32, 0)?;
        let (x, y) = (self.px(x + self.offset.0) - 2, self.px(y + self.offset.1));
        let ready = self.texts.get_mut(&cache_key).unwrap();
        ready.texture.set_color_mod(color.r, color.g, color.b);
        ready.texture.set_alpha_mod(color.a);
        self.screen.copy(&ready.texture, None, Rect::new(x, y, ready.width, ready.height)).map_err(err)?;
        Ok(((ready.width as i32 - 4) as f32 / self.scale).ceil() as i32)
    }

    fn prepare(&mut self, text: &str, px: u16, weight: Weight, max: u32, blur_px: u8) -> Result<TextKey> {
        let cache_key = (text.to_owned(), px, weight, max, blur_px);
        if !self.texts.contains_key(&cache_key) {
            let ready = self.rasterize(text, px, weight, max as i32, blur_px)?;
            self.texts.insert(cache_key.clone(), ready);
        }
        self.texts.get_mut(&cache_key).unwrap().used_one = self.frame;
        Ok(cache_key)
    }

    /// Text at any size from a single texture, to grow and shrink animated. `blur` in design units.
    pub fn loose_text(&mut self, text: &str, x: f32, y: f32, size: f32, px: u16, color: Color, blur_px: u8) -> Result<()> {
        self.swept_text(text, (x, y), size, px, color, blur_px, (1.0, 0.0), 1.0)
    }

    /// Same, but lit only up to `done` (0 to 1), with a soft edge of `feather`; from there on it keeps `dim` of the strength.
    pub fn swept_text(&mut self, text: &str, (x, y): (f32, f32), size: f32, px: u16, color: Color, blur_px: u8, (done, feather): (f32, f32), dim: f32) -> Result<()> {
        const SLICES: i32 = 10;
        if text.trim().is_empty() || color.a == 0 {
            return Ok(());
        }
        let cache_key = self.prepare(text, px, Weight::Bold, u32::from(u16::MAX), blur_px)?;
        let (scale, offset) = (self.scale, self.offset);
        let ready = self.texts.get_mut(&cache_key).unwrap();
        let spare = ready.spare as f32;
        let (x0, y0) = ((x + offset.0 as f32) * scale - spare * size, (y + offset.1 as f32) * scale - (spare - 2.0) * size);
        let tall = (ready.height as f32 * size).round().max(1.0) as u32;
        ready.texture.set_color_mod(color.r, color.g, color.b);
        let (width, inside) = (ready.width as i32, ready.width as f32 - 2.0 * spare);
        let edge = |amount: f32| ((spare + inside * amount) as i32).clamp(0, width);
        let middle = -feather + done * (1.0 + 2.0 * feather);
        let (from, until) = if done >= 1.0 { (width, width) } else { (edge(middle - feather), edge(middle + feather)) };
        let mut cuts = vec![(0, from, 1.0)];
        for slice in 0..SLICES {
            let cut = |f: i32| from + (until - from) * f / SLICES;
            let t = (slice as f32 + 0.5) / SLICES as f32;
            cuts.push((cut(slice), cut(slice + 1), 1.0 - t * t * (3.0 - 2.0 * t)));
        }
        cuts.push((until, width, 0.0));
        for (home, end, lit) in cuts.into_iter().filter(|(i, f, _)| f > i) {
            ready.texture.set_alpha_mod((f32::from(color.a) * (dim + (1.0 - dim) * lit)) as u8);
            let (left_side, right_side) = ((x0 + home as f32 * size).round() as i32, (x0 + end as f32 * size).round() as i32);
            if right_side > left_side {
                let target_ms = Rect::new(left_side, y0.round() as i32, (right_side - left_side) as u32, tall);
                self.screen.copy(&ready.texture, Rect::new(home, 0, (end - home) as u32, ready.height), target_ms).map_err(err)?;
            }
        }
        Ok(())
    }

    fn rasterize(&mut self, text: &str, px: u16, weight: Weight, max: i32, blur_px: u8) -> Result<ReadyText> {
        let text = self.shorten(text, px, weight, max);
        let on_tv = f32::from(px) * self.scale;
        let (letters, length) = self.compose(&text, on_tv, weight);
        // 2 px of slack on each side: a slanted letter goes past the box
        let radius = (f32::from(blur_px) * self.scale).ceil() as usize;
        let spare = 2 + 2 * radius as i32;
        let (width, height) = (length.ceil() as u32 + 2 * spare as u32, (on_tv * 1.5).ceil() as u32 + 2 * (spare as u32 - 2));
        let mut alphas = vec![0u8; (width * height) as usize];
        for lyrics in &letters {
            let rect_of = lyrics.px_bounds();
            lyrics.draw(|dx, dy, coverage| {
                let (x, y) = (rect_of.min.x as i32 + dx as i32 + spare, rect_of.min.y as i32 + dy as i32 + spare - 2);
                if (0..width as i32).contains(&x) && (0..height as i32).contains(&y) {
                    let alpha = &mut alphas[(y as u32 * width + x as u32) as usize];
                    *alpha = (*alpha).max((coverage.min(1.0) * 255.0) as u8);
                }
            });
        }
        if radius > 0 {
            // two averaging passes already look like a real blur
            for _ in 0..2 {
                alphas = blur_image(&blur_image(&alphas, width as usize, radius), height as usize, radius);
            }
        }
        let rgba: Vec<u8> = alphas.iter().flat_map(|a| [255, 255, 255, *a]).collect();
        Ok(ReadyText { texture: texture(&self.creator, width, height, &rgba)?, spare, width, height, used_one: self.frame })
    }

    /// Text in the middle of a box.
    pub fn text_centered(&mut self, text: &str, rect_of: Rect, px: u16, weight: Weight, color: Color) -> Result<()> {
        let width = self.measure_text(text, px, weight).min(rect_of.width() as i32);
        // the icon's drawing sits 10% below the middle of the line; letters have the baseline at ~80%
        let top = if weight == Weight::Icon { i32::from(px) * 3 / 5 } else { i32::from(px) * 5 / 8 };
        self.text(text, rect_of.center().x - width / 2, rect_of.center().y - top, rect_of.width() as i32, px, weight, color)?;
        Ok(())
    }

    /// Straight rectangle without a soft edge: background, veil and QR squares.
    pub fn flat(&mut self, rect_of: Rect, color: Color) -> Result<()> {
        self.screen.set_draw_color(color);
        let rect_of = self.on_screen(rect_of);
        self.screen.fill_rect(rect_of).map_err(err)
    }

    /// Covers the whole screen, ignoring the screen change offset.
    pub fn cover_all(&mut self, color: Color) -> Result<()> {
        self.screen.set_draw_color(color);
        self.screen.fill_rect(None).map_err(err)
    }

    /// Already in TV pixels.
    fn fill_up(&mut self, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        if width > 0 && height > 0 {
            self.screen.fill_rect(Rect::new(x, y, width as u32, height as u32)).map_err(err)?;
        }
        Ok(())
    }

    /// Rectangle with rounded corners; with `radius` at half the side it becomes a pill or a disc.
    pub fn rounded(&mut self, rect_of: Rect, radius: i32, color: Color) -> Result<()> {
        if color.a == 0 {
            return Ok(());
        }
        let rect_of = self.on_screen(rect_of);
        let (x, y, width, height) = (rect_of.x, rect_of.y, rect_of.width() as i32, rect_of.height() as i32);
        let radius = self.px(radius).min(width / 2).min(height / 2);
        self.screen.set_draw_color(color);
        if radius <= 0 {
            return self.fill_up(x, y, width, height);
        }
        self.fill_up(x + radius, y, width - 2 * radius, height)?;
        self.fill_up(x, y + radius, radius, height - 2 * radius)?;
        self.fill_up(x + width - radius, y + radius, radius, height - 2 * radius)?;
        if !self.discs.contains_key(&radius) {
            let r = radius as f32;
            let disc = mask(&self.creator, 2 * radius as u32, 2 * radius as u32, |x, y| r - (x - r).hypot(y - r) + 0.5)?;
            self.discs.insert(radius, disc);
        }
        let disc = self.discs.get_mut(&radius).unwrap();
        disc.set_color_mod(color.r, color.g, color.b);
        disc.set_alpha_mod(color.a);
        let side = radius as u32;
        for (cx, cy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let target_ms = Rect::new(x + cx * (width - radius), y + cy * (height - radius), side, side);
            self.screen.copy(disc, Rect::new(cx * radius, cy * radius, side, side), target_ms).map_err(err)?;
        }
        Ok(())
    }

    /// Materialfy's wavy shape, rotated in degrees.
    pub fn cookie(&mut self, rect_of: Rect, degrees: f64, color: Color) -> Result<()> {
        let rect_of = self.on_screen(rect_of);
        if self.cookie.is_none() {
            // a single size: the halo grows animated and would make a texture per frame
            let side = self.px(140).max(8) as u32;
            self.cookie = Some(mask(&self.creator, side, side, |x, y| crate::images::wavy(side as f32 / 2.0, x, y))?);
        }
        let shape = self.cookie.as_mut().unwrap();
        shape.set_color_mod(color.r, color.g, color.b);
        shape.set_alpha_mod(color.a);
        self.screen.copy_ex(shape, None, rect_of, degrees, None, false, false).map_err(err)
    }

    /// Little four-pointed star: marks what Spotify suggested.
    pub fn star(&mut self, rect_of: Rect, color: Color) -> Result<()> {
        if self.star.is_none() {
            let side = self.px(48).max(8) as u32;
            let radius = side as f32 / 2.0;
            let inside = |x: f32, y: f32| (1.0 - ((x - radius).abs() / radius).sqrt() - ((y - radius).abs() / radius).sqrt()) * radius * 0.5 + 0.5;
            self.star = Some(mask(&self.creator, side, side, inside)?);
        }
        let rect_of = self.on_screen(rect_of);
        let star = self.star.as_mut().unwrap();
        star.set_color_mod(color.r, color.g, color.b);
        star.set_alpha_mod(color.a);
        self.screen.copy(star, None, rect_of).map_err(err)
    }

    /// Only the wavy frame spins; the picture stays upright. `side`: size it is built at. false: the GPU can't do it.
    pub fn spinning_cover(&mut self, photo: &mut Texture, rect_of: Rect, side: i32, degrees: f64) -> Result<bool> {
        if !self.screen.render_target_supported() {
            return Ok(false);
        }
        let side = self.px(side).max(8) as u32;
        if self.spin.as_ref().is_none_or(|(frame_angle, _)| frame_angle.query().width != side) {
            let frame_angle = mask(&self.creator, side, side, |x, y| crate::images::wavy(side as f32 / 2.0, x, y))?;
            let mut assembled = self.creator.create_texture_target(PixelFormatEnum::ABGR8888, side, side).map_err(err)?;
            assembled.set_blend_mode(BlendMode::Blend);
            self.spin = Some((frame_angle, assembled));
        }
        let target_ms = self.on_screen(rect_of);
        let (frame_angle, assembled) = self.spin.as_mut().unwrap();
        let mut worked = Ok(());
        self.screen
            .with_texture_canvas(assembled, |screen| {
                screen.set_draw_color(Color::RGBA(0, 0, 0, 0));
                screen.clear();
                worked = screen.copy_ex(frame_angle, None, None, degrees, None, false, false);
                // multiplying changes the color and leaves the transparency the frame set
                photo.set_blend_mode(BlendMode::Mod);
                photo.set_alpha_mod(255);
                worked = worked.clone().and_then(|()| screen.copy(photo, None, None));
            })
            .map_err(err)?;
        worked.map_err(err)?;
        self.screen.copy(assembled, None, target_ms).map_err(err)?;
        Ok(true)
    }

    pub fn fullscreen(&self) -> Rect {
        Rect::new(0, 0, self.width as u32, self.height as u32)
    }

    pub fn copy_rotated(&mut self, picture: &mut Texture, rect_of: Rect, alpha: f32, degrees: f64, mirrored: bool) -> Result<()> {
        picture.set_alpha_mod((alpha.clamp(0.0, 1.0) * 255.0) as u8);
        let rect_of = self.on_screen(rect_of);
        self.screen.copy_ex(picture, None, rect_of, degrees, None, mirrored, false).map_err(err)
    }

    pub fn copy_scaled(&mut self, picture: &mut Texture, rect_of: Rect, alpha: f32) -> Result<()> {
        picture.set_alpha_mod((alpha.clamp(0.0, 1.0) * 255.0) as u8);
        let rect_of = self.on_screen(rect_of);
        self.screen.copy(picture, None, rect_of).map_err(err)
    }

    /// Only draws inside the box. Returns the previous clip, to put it back.
    pub fn clip_to(&mut self, rect_of: Option<Rect>) -> Option<Rect> {
        let before = std::mem::replace(&mut self.clip, rect_of);
        let rect_of = rect_of.map(|c| self.on_screen(c));
        self.screen.set_clip_rect(rect_of);
        before
    }

    /// Clip inside the current clip.
    pub fn clip_within(&mut self, rect_of: Rect) -> Option<Rect> {
        // nothing in common leaves a dot off screen: None would allow everything
        let tail = self.clip.map_or(Some(rect_of), |current| current.intersection(rect_of)).unwrap_or(Rect::new(-9, -9, 1, 1));
        self.clip_to(Some(tail))
    }

    /// From the color to transparent: the list fades at the edge instead of being cut. `from_top`: the color is on top.
    pub fn fade(&mut self, rect_of: Rect, color: Color, from_top: bool) -> Result<()> {
        if self.fade.is_none() {
            self.fade = Some(mask(&self.creator, 1, 64, |_, y| y / 64.0)?);
        }
        let rect_of = self.on_screen(rect_of);
        let fade = self.fade.as_mut().unwrap();
        fade.set_color_mod(color.r, color.g, color.b);
        fade.set_alpha_mod(color.a);
        self.screen.copy_ex(fade, None, rect_of, 0.0, None, false, from_top).map_err(err)
    }

    /// Materialfy's progress: a wave on what was played, a track on the rest and the handle in between. `height` goes from 0 (flat, paused) to 1.
    pub fn progress(&mut self, x: i32, y: i32, width: i32, fraction: f32, phase: f32, height: f32, color: Color, rail: Color, focus: f32) -> Result<()> {
        const STEP: i32 = 64;
        const TALL: i32 = 36;
        let done = (width as f32 * fraction.clamp(0.0, 1.0)) as i32;
        let slack = 14;
        if width - done > slack {
            self.rounded(Rect::new(x + done + slack, y - 5, (width - done - slack) as u32, 10), 5, rail)?;
        }
        // at the very start only a crumb of wave would fit
        if height > 0.02 && done > 3 * slack {
            if self.wave.is_none() {
                let (step, tall) = (self.px(STEP).max(8) as f32, self.px(TALL).max(6) as f32);
                let (lap, scale) = (std::f32::consts::TAU / step, self.scale);
                self.wave = Some(mask(&self.creator, step as u32, tall as u32, |px, py| {
                    let center = tall / 2.0 + 8.0 * scale * (px * lap).sin();
                    // distance to the curve, corrected by the slope
                    let slope = 8.0 * scale * lap * (px * lap).cos();
                    5.0 * scale - (py - center).abs() / slope.hypot(1.0) + 0.5
                })?);
            }
            // flattened down to the track's thickness, it becomes the straight bar without a jump
            let tall = 10 + ((TALL - 10) as f32 * height.min(1.0)) as i32;
            let before = self.clip_within(Rect::new(x, y - TALL / 2, (done - slack) as u32, TALL as u32));
            let top = self.px(y - tall / 2 + self.offset.1);
            let tall = self.px(tall).max(2) as u32;
            let (home, end) = (self.px(x + self.offset.0), self.px(x + done + self.offset.0));
            let wave = self.wave.as_mut().unwrap();
            let step = wave.query().width as i32;
            wave.set_color_mod(color.r, color.g, color.b);
            wave.set_alpha_mod(color.a);
            let mut px = home - (phase * step as f32) as i32 % step;
            while px < end {
                self.screen.copy(wave, None, Rect::new(px, top, step as u32, tall)).map_err(err)?;
                px += step;
            }
            self.clip_to(before);
        } else if done > slack {
            self.rounded(Rect::new(x, y - 5, (done - slack) as u32, 10), 5, color)?;
        }
        let handle = (8 + (6.0 * focus) as i32, 40 + (20.0 * focus) as i32);
        self.rounded(Rect::new(x + done - handle.0 / 2, y - handle.1 / 2, handle.0 as u32, handle.1 as u32), handle.0 / 2, color)
    }
}
