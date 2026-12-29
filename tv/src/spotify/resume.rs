//! LG closes the app to free memory and opens it again right away. This makes it come back playing where it was.
use super::*;

/// Longer than this and it was the person who closed it. Coming back from a video, allow the time to watch one.
fn valid_for_ms() -> i64 {
    #[cfg(webos)]
    if crate::video_clip::sealed::returned().seen.is_some() {
        return 3_600_000;
    }
    120_000
}

/// Only on webOS, the one that reopens by itself. Its /tmp is memory: writing often doesn't wear the TV, and turning it off erases it.
pub(super) fn file() -> Option<PathBuf> {
    cfg!(webos).then(|| std::env::temp_dir().join("materialfy-tv-resume.json"))
}

fn now() -> i64 {
    std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64
}

/// Opened only to swap keys with the video app: it is about to open again, and the song's position stays for the real return.
pub(super) fn just_passing() -> bool {
    #[cfg(webos)]
    return crate::video_clip::sealed::returned().just_passing();
    #[cfg(not(webos))]
    false
}

pub(super) fn store_result(file: &Path, state: &State, counted: Option<(i64, u32)>) {
    let repeat_mode = match state.repeat_mode {
        RepeatMode::Off => 0,
        RepeatMode::All => 1,
        RepeatMode::One => 2,
    };
    let everything = json!({
        "when": now(), "user": state.user, "uri": state.uri, "position": state.position_now(), "duration": state.duration_ms,
        "context": state.context, "loose": state.loose, "suggestions": state.with_suggestions, "aleatorio": state.shuffle,
        "repetir": repeat_mode, "counted": counted,
    });
    if let Err(e) = write_file(file, everything.to_string().as_bytes()) {
        log::warn!("song position not saved: {e}");
    }
}

/// What was playing when the TV closed the app, and the part already heard. Good for one use.
pub(super) fn load_from(file: &Path, user: &str) -> Option<(State, Option<(i64, u32)>)> {
    let read_value = std::fs::read(file).ok()?;
    let _ = std::fs::remove_file(file);
    let v: Value = serde_json::from_slice(&read_value).ok()?;
    let text = |field: &str| v[field].as_str().unwrap_or_default().to_owned();
    let number = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok());
    let age = now() - v["when"].as_i64()?;
    if !(0..valid_for_ms()).contains(&age) || text("user") != user || text("uri").is_empty() {
        return None;
    }
    let state = State {
        uri: text("uri"),
        context: text("context"),
        position_now: number(&v["position"])?,
        duration_ms: number(&v["duration"])?,
        loose: v["loose"] == true,
        with_suggestions: v["suggestions"] == true,
        shuffle: v["aleatorio"] == true,
        repeat_mode: match v["repetir"].as_u64() {
            Some(1) => RepeatMode::All,
            Some(2) => RepeatMode::One,
            _ => RepeatMode::Off,
        },
        ..Default::default()
    };
    Some((state, v["counted"][0].as_i64().zip(number(&v["counted"][1]))))
}
