//! Colors taken from the cover and the values that move softly.
use sdl2::pixels::Color;

pub const TEXT: Color = Color::RGB(236, 229, 243);
pub const DIM_TEXT: Color = Color::RGB(186, 178, 198);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub background: Color,
    pub surface: Color,
    pub container: Color,
    pub primary: Color,
    pub on_primary: Color,
}

fn from_hsl(hue: f32, saturation: f32, light: f32) -> Color {
    let c = (1.0 - (2.0 * light - 1.0).abs()) * saturation;
    let link = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        let a = c / 2.0;
        ((light - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0) as u8
    };
    Color::RGB(link(0.0), link(8.0), link(4.0))
}

pub fn mix(a: Color, b: Color, amount: f32) -> Color {
    let link = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount.clamp(0.0, 1.0)).round() as u8;
    Color::RGBA(link(a.r, b.r), link(a.g, b.g), link(a.b, b.b), link(a.a, b.a))
}

impl Theme {
    /// Shades of a single color, like Material You: light for the accent, almost black for the background.
    pub fn from(color: Color, black_background: bool) -> Self {
        let [r, g, b] = [color.r, color.g, color.b].map(|c| f32::from(c) / 255.0);
        let (largest, smallest) = (r.max(g).max(b), r.min(g).min(b));
        let difference = largest - smallest;
        let hue = if difference < 0.01 {
            262.0
        } else if largest == r {
            60.0 * ((g - b) / difference).rem_euclid(6.0)
        } else if largest == g {
            60.0 * ((b - r) / difference + 2.0)
        } else {
            60.0 * ((r - g) / difference + 4.0)
        };
        // black and white cover: gray with a touch of color instead of making one up
        let strength = (difference * 2.2).clamp(0.12, 1.0);
        Self {
            background: if black_background { Color::RGB(0, 0, 0) } else { from_hsl(hue, 0.30 * strength, 0.10) },
            surface: from_hsl(hue, 0.26 * strength, if black_background { 0.10 } else { 0.16 }),
            container: from_hsl(hue, 0.36 * strength, 0.27),
            primary: from_hsl(hue, 0.85 * strength, 0.81),
            on_primary: from_hsl(hue, 0.60 * strength, 0.14),
        }
    }

    pub fn towards(self, hit: Self, step: f32) -> Self {
        Self {
            background: mix(self.background, hit.background, step),
            surface: mix(self.surface, hit.surface, step),
            container: mix(self.container, hit.container, step),
            primary: mix(self.primary, hit.primary, step),
            on_primary: mix(self.on_primary, hit.on_primary, step),
        }
    }
}

/// Value that moves softly to its target, the same at 30 or 60 frames per second.
#[derive(Clone, Copy, Debug, Default)]
pub struct Smooth(pub f32);

impl Smooth {
    /// In design units. true: still moving.
    pub fn go(&mut self, hit: f32, dt: f32) -> bool {
        self.walk(hit, dt, 13.0, 0.5)
    }

    /// Between 0 and 1.
    pub fn fraction(&mut self, hit: f32, dt: f32, hurry: f32) -> bool {
        self.walk(hit, dt, hurry, 0.004)
    }

    fn walk(&mut self, hit: f32, dt: f32, hurry: f32, slack: f32) -> bool {
        let missing = hit - self.0;
        if missing.abs() < slack {
            self.0 = hit;
            return false;
        }
        self.0 += missing * (1.0 - (-dt * hurry).exp());
        true
    }
}
