//! What the video app reopened us with, when the TV closed this one during the video.
use std::sync::LazyLock;

use librespot_core::SpotifyUri;
use serde_json::Value;

/// the video's uri and how much was watched, in ms.
pub fn seen() -> Option<&'static (String, u32)> {
    static WATCHED: LazyLock<Option<(String, u32)>> = LazyLock::new(|| std::env::args().nth(1).and_then(|a| load_from(&a)));
    WATCHED.as_ref()
}

fn load_from(launch_params: &str) -> Option<(String, u32)> {
    let v: Value = serde_json::from_str(launch_params).ok()?;
    let video_clip = v["video"].as_str().filter(|u| u.starts_with("spotify:track:") && SpotifyUri::from_uri(u).is_ok())?;
    Some((video_clip.to_owned(), v["watched"].as_u64()?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brings_what_was_watched() {
        let launch = r#"{"watched":61000,"video":"spotify:track:7v5UK0feywwgfvPQOhoONp"}"#;
        assert_eq!(load_from(launch), Some(("spotify:track:7v5UK0feywwgfvPQOhoONp".into(), 61_000)));
        for bad in ["{}", r#"{"watched":1,"video":"x"}"#, "junk é"] {
            assert_eq!(load_from(bad), None);
        }
    }
}
