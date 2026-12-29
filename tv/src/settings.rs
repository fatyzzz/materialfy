//! Settings: every item is a list of choices, because picking is easier than typing on a remote.
use std::path::{Path, PathBuf};

use librespot_playback::config::Bitrate;
use serde_json::{Value, json};

use crate::drawing::icon;

const FILE_NAME: &str = "settings.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Quality,
    Normalize,
    KeepPlaying,
    Crossfade,
    DjVoice,
    CountOnSpotify,
    LyricsSize,
    LyricsStyle,
    LyricsStrength,
    LyricsBlur,
    LyricsOffset,
    LyricsSources,
    Theme,
    Backdrop,
    InterfaceSize,
    Animations,
    Canvas,
    Language,
    DeviceName,
}

pub struct OptionSpec {
    pub item: Item,
    cache_key: &'static str,
    pub group: &'static str,
    pub icon: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    /// (what goes to the file, what is shown)
    pub options: &'static [(&'static str, &'static str)],
    fallback_value: usize,
}

const YES_NO: &[(&str, &str)] = &[("yes", "On"), ("no", "Off")];

pub const OPTIONS: [OptionSpec; 19] = [
    OptionSpec {
        item: Item::Quality,
        cache_key: "quality",
        group: "Sound",
        icon: icon::QUALITY,
        title: "Audio quality",
        detail: "Weak internet? Go down a level and the music stops stuttering",
        options: &[("96", "Low, 96 kbps"), ("160", "Normal, 160 kbps"), ("320", "High, 320 kbps")],
        fallback_value: 2,
    },
    OptionSpec {
        item: Item::Normalize,
        cache_key: "normalize",
        group: "Sound",
        icon: icon::EQUALIZER,
        title: "Normalize volume",
        detail: "Keeps every song at the same loudness",
        options: YES_NO,
        fallback_value: 1,
    },
    OptionSpec {
        item: Item::KeepPlaying,
        cache_key: "keep_playing",
        group: "Sound",
        icon: icon::RADIO,
        title: "Keep playing similar songs",
        detail: "When the list ends, carries on in the same style",
        options: YES_NO,
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::Crossfade,
        cache_key: "crossfade",
        group: "Sound",
        icon: icon::SHUFFLE,
        title: "Crossfade",
        detail: "The next song fades in while this one ends",
        options: &[("0", "Off"), ("3", "3 seconds"), ("6", "6 seconds"), ("9", "9 seconds"), ("12", "12 seconds")],
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::DjVoice,
        cache_key: "dj_voice",
        group: "Sound",
        icon: icon::PODCAST,
        title: "DJ voice",
        detail: "When off, Spotify's DJ only picks the songs",
        options: YES_NO,
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::CountOnSpotify,
        cache_key: "count_plays",
        group: "Sound",
        icon: icon::EQUALIZER,
        title: "Report plays to Spotify",
        detail: "Tells Spotify what played here. It doesn't add that to your weekly minutes yet",
        options: YES_NO,
        fallback_value: 1,
    },
    OptionSpec {
        item: Item::LyricsSize,
        cache_key: "lyrics_size",
        group: "Lyrics",
        icon: icon::TEXT_SIZE,
        title: "Lyrics size",
        detail: "For the lyrics on the Now playing screen",
        options: &[("small", "Small"), ("normal", "Normal"), ("large", "Large")],
        fallback_value: 1,
    },
    OptionSpec {
        item: Item::LyricsStyle,
        cache_key: "lyrics_style",
        group: "Lyrics",
        icon: icon::LYRICS,
        title: "How lyrics move",
        detail: "Animated: each word rises and glows as it is sung, like on desktop",
        options: &[("animated", "Animated"), ("words", "Word by word"), ("lines", "Line by line")],
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::LyricsStrength,
        cache_key: "lyrics_strength",
        group: "Lyrics",
        icon: icon::SPEED,
        title: "Animation strength",
        detail: "How much each word jumps and glows in animated lyrics",
        options: &[("soft", "Soft"), ("normal", "Normal"), ("strong", "Strong")],
        fallback_value: 1,
    },
    OptionSpec {
        item: Item::LyricsBlur,
        cache_key: "lyrics_blur",
        group: "Lyrics",
        icon: icon::ZOOM,
        title: "Blur the other lines",
        detail: "Turn off to read ahead more easily",
        options: YES_NO,
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::LyricsOffset,
        cache_key: "lyrics_offset",
        group: "Lyrics",
        icon: icon::TIMING,
        title: "Lyrics timing",
        detail: "Lyrics too early: increase. Too late: decrease",
        options: &[
            ("-500", "−0,5 s"),
            ("-400", "−0,4 s"),
            ("-300", "−0,3 s"),
            ("-200", "−0,2 s"),
            ("-100", "−0,1 s"),
            ("0", "No change"),
            ("100", "+0,1 s"),
            ("200", "+0,2 s"),
            ("300", "+0,3 s"),
            ("400", "+0,4 s"),
            ("500", "+0,5 s"),
        ],
        fallback_value: 5,
    },
    OptionSpec {
        item: Item::LyricsSources,
        cache_key: "lyrics_sources",
        group: "Lyrics",
        icon: icon::CLOUD,
        title: "Look for lyrics on other sites",
        detail: "Sends title and artist to NetEase, Musixmatch and LRCLIB",
        options: YES_NO,
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::Theme,
        cache_key: "theme",
        group: "Appearance",
        icon: icon::PALETTE,
        title: "Color",
        detail: "The cover color changes with the music",
        options: &[("cover", "From the cover"), ("violet", "Violet"), ("blue", "Blue"), ("green", "Green"), ("orange", "Orange"), ("pink", "Pink"), ("gray", "Gray")],
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::Backdrop,
        cache_key: "background",
        group: "Appearance",
        icon: icon::TV,
        title: "Background",
        detail: "Pure black saves power and protects OLED TVs",
        options: &[("dark", "Dark"), ("black", "Pure black")],
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::InterfaceSize,
        cache_key: "size",
        group: "Appearance",
        icon: icon::ZOOM,
        title: "Interface size",
        detail: "Couch far from the TV? Go bigger",
        options: &[("90", "Smaller"), ("100", "Normal"), ("115", "Larger"), ("130", "Much larger")],
        fallback_value: 1,
    },
    OptionSpec {
        item: Item::Animations,
        cache_key: "animations",
        group: "Appearance",
        icon: icon::SPEED,
        title: "Animations",
        detail: "Reduced makes the TV lighter",
        options: &[("full", "Full"), ("reduced", "Reduced")],
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::Canvas,
        cache_key: "canvas",
        group: "Appearance",
        icon: icon::VIDEO,
        title: "Song video",
        detail: "Spotify's Canvas behind the Now Playing screen, when the song has one",
        options: YES_NO,
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::Language,
        cache_key: "language",
        group: "Device",
        icon: icon::LANGUAGE,
        title: "Language",
        detail: "For the app and Spotify's suggestions",
        options: &[("auto", "Same as the TV"), ("pt", "Português"), ("en", "English"), ("ru", "Русский")],
        fallback_value: 0,
    },
    OptionSpec {
        item: Item::DeviceName,
        cache_key: "name",
        group: "Device",
        icon: icon::DEVICE,
        title: "Name on Spotify",
        detail: "How this TV shows up in your phone's device list",
        options: &[
            ("Materialfy TV", "Materialfy TV"),
            ("Living room TV", "Living room TV"),
            ("Bedroom TV", "Bedroom TV"),
            ("Kitchen TV", "Kitchen TV"),
            ("Office TV", "Office TV"),
        ],
        fallback_value: 0,
    },
];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    choices: [usize; OPTIONS.len()],
}

impl Default for Settings {
    fn default() -> Self {
        Self { choices: std::array::from_fn(|i| OPTIONS[i].fallback_value) }
    }
}

impl Settings {
    /// Each field is read on its own: a broken value falls back to the default without taking the others with it.
    pub fn from_json(text: &str) -> Self {
        let read_value: Value = serde_json::from_str(text).unwrap_or_default();
        let choices = std::array::from_fn(|i| {
            let option_spec = &OPTIONS[i];
            let saved = read_value.get(option_spec.cache_key).and_then(Value::as_str);
            saved.and_then(|s| option_spec.options.iter().position(|(value, _)| *value == s)).unwrap_or(option_spec.fallback_value)
        });
        Self { choices }
    }

    pub fn load_from(folder: Option<&Path>) -> Self {
        let text = folder.and_then(|p| std::fs::read(p.join(FILE_NAME)).ok()).unwrap_or_default();
        Self::from_json(&String::from_utf8_lossy(&text))
    }

    pub fn save(&self, folder: Option<&Path>) {
        let Some(folder) = folder else { return };
        let everything: serde_json::Map<String, Value> =
            OPTIONS.iter().zip(self.choices).map(|(f, i)| (f.cache_key.to_owned(), json!(f.options[i].0))).collect();
        if let Err(e) = write_file(&folder.join(FILE_NAME), Value::Object(everything).to_string().as_bytes()) {
            log::warn!("settings not saved: {e}");
        }
    }

    pub fn choice(&self, item: Item) -> usize {
        self.choices[item as usize]
    }

    pub fn choose(&mut self, item: Item, option: usize) {
        self.choices[item as usize] = option.min(OPTIONS[item as usize].options.len() - 1);
    }

    fn value(&self, item: Item) -> &'static str {
        OPTIONS[item as usize].options[self.choice(item)].0
    }

    pub fn is_on(&self, item: Item) -> bool {
        self.value(item) == "yes"
    }

    pub fn quality(&self) -> Bitrate {
        [Bitrate::Bitrate96, Bitrate::Bitrate160, Bitrate::Bitrate320][self.choice(Item::Quality)]
    }

    pub fn crossfade_ms(&self) -> u32 {
        self.value(Item::Crossfade).parse().unwrap_or(0) * 1000
    }

    pub fn name(&self) -> &'static str {
        self.value(Item::DeviceName)
    }

    pub fn language(&self) -> &'static str {
        self.value(Item::Language)
    }

    pub fn lyrics_offset_ms(&self) -> i32 {
        self.value(Item::LyricsOffset).parse().unwrap_or(0)
    }

    pub fn lyrics_size(&self) -> u16 {
        [42, 52, 66][self.choice(Item::LyricsSize)]
    }

    pub fn lyrics_animated(&self) -> bool {
        self.choice(Item::LyricsStyle) == 0 && self.animate()
    }

    pub fn by_word(&self) -> bool {
        self.choice(Item::LyricsStyle) != 2
    }

    /// How much the words move; 1 is what desktop Materialfy does.
    pub fn lyrics_strength(&self) -> f32 {
        [0.5, 1.0, 1.5][self.choice(Item::LyricsStrength)]
    }

    pub fn animate(&self) -> bool {
        self.choice(Item::Animations) == 0
    }

    pub fn black_background(&self) -> bool {
        self.choice(Item::Backdrop) == 1
    }

    pub fn scale(&self) -> f32 {
        self.value(Item::InterfaceSize).parse::<f32>().unwrap_or(100.0) / 100.0
    }

    /// None: follows the cover.
    pub fn fixed_color(&self) -> Option<(u8, u8, u8)> {
        [None, Some((140, 110, 230)), Some((60, 130, 240)), Some((50, 170, 90)), Some((235, 125, 35)), Some((230, 80, 150)), Some((128, 128, 128))]
            [self.choice(Item::Theme)]
    }

    /// The librespot player is created with these: when they change it has to be restarted.
    pub fn needs_restart(&self, before: &Self) -> bool {
        [Item::Quality, Item::Normalize, Item::KeepPlaying, Item::DeviceName].iter().any(|i| self.choice(*i) != before.choice(*i))
    }
}

/// Writes next to it and swaps: a TV unplugged halfway doesn't leave half a file.
pub fn write_file(target_ms: &Path, content: &[u8]) -> std::io::Result<()> {
    let new_value: PathBuf = target_ms.with_extension("new");
    std::fs::write(&new_value, content)?;
    std::fs::rename(&new_value, target_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_match_the_item_order() {
        for (i, option_spec) in OPTIONS.iter().enumerate() {
            assert_eq!(option_spec.item as usize, i, "{}", option_spec.cache_key);
            assert!(option_spec.fallback_value < option_spec.options.len());
        }
    }

    #[test]
    fn a_broken_file_becomes_defaults_field_by_field() {
        for junk in ["", "{", "[1,2]", "null", "{\"quality\": 7}", "\u{fffd}\u{fffd}"] {
            assert_eq!(Settings::from_json(junk), Settings::default(), "{junk}");
        }
        let middle = Settings::from_json(r#"{"quality":"999","lyrics_size":"large","name":["x"],"future":1}"#);
        assert_eq!((middle.quality(), middle.lyrics_size(), middle.name()), (Bitrate::Bitrate320, 66, "Materialfy TV"));
    }

    #[test]
    fn saves_and_reads_back() {
        let folder = std::env::temp_dir().join(format!("materialfy-tv-settings-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut settings = Settings::default();
        settings.choose(Item::LyricsOffset, 0);
        settings.choose(Item::DeviceName, 99);
        settings.save(Some(&folder));
        let read_value = Settings::load_from(Some(&folder));
        assert_eq!((read_value.lyrics_offset_ms(), read_value.name()), (-500, "Office TV"));
        assert!(read_value.needs_restart(&Settings::default()));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
