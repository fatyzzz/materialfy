//! The song's video. Only Spotify plays it: its app on LG and Android, the browser on Linux.
use std::sync::Mutex;

use librespot_core::{Session, SpotifyUri};
use librespot_protocol::extension_kind::ExtensionKind;

use crate::app_data::AppData;
use crate::proto::text;

/// uri of the video, empty when the song has none.
pub async fn look_up(session: &Session, uri: &str) -> String {
    let Ok(track) = SpotifyUri::from_uri(uri) else { return String::new() };
    // no answer is the same as no video: the button just doesn't show
    let linked = async |kind| load_from(&session.spclient().get_metadata(kind, &track).await.unwrap_or_default());
    let video_clip = linked(ExtensionKind::VIDEO_ASSOCIATIONS).await;
    // coming back from the official app brings the video's own track, which points to the audio one
    if video_clip.is_empty() && !linked(ExtensionKind::AUDIO_ASSOCIATIONS).await.is_empty() { uri.to_owned() } else { video_clip }
}

fn load_from(body: &[u8]) -> String {
    Some(text(body, &[1, 1])).filter(|uri| uri.starts_with("spotify:track:")).unwrap_or_default()
}

/// In LG's official Spotify app. The TV closes this one by itself.
#[cfg(webos)]
pub async fn open(_: &Session, app_data: &Mutex<AppData>, uri: String, _: String) {
    if !launch(serde_json::json!({ "id": "spotify-beehive", "params": { "contentTarget": uri } })).await {
        app_data.lock().unwrap().notice = Some("Couldn't open the video");
    }
}

/// false only when the TV refused.
#[cfg(webos)]
async fn launch(request: serde_json::Value) -> bool {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let launch_and_wait = move || {
        // -n 1 quits before the TV answers: this stays open until it does
        let mut call = Command::new("luna-send-pub").args(["-i", "luna://com.webos.applicationManager/launch", &request.to_string()]).stdout(Stdio::piped()).spawn().ok()?;
        let mut reply = String::new();
        let _ = BufReader::new(call.stdout.take()?).read_line(&mut reply);
        let _ = call.kill();
        let _ = call.wait();
        // when it opens, the TV usually closes this app before answering: empty is not a refusal
        let refused = reply.contains("\"returnValue\":false");
        if refused {
            log::warn!("video: {}", reply.trim());
        }
        Some(!refused)
    };
    tokio::task::spawn_blocking(launch_and_wait).await.ok().flatten().unwrap_or(false)
}

/// On Android the address opens the Spotify app; on Linux, the browser.
#[cfg(not(webos))]
pub async fn open(_: &Session, app_data: &Mutex<AppData>, uri: String, _: String) {
    let id = uri.rsplit(':').next().unwrap_or_default();
    if let Err(e) = sdl2::url::open_url(&format!("https://open.spotify.com/track/{id}")) {
        log::warn!("video: {e}");
        app_data.lock().unwrap().notice = Some("Couldn't open the video");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::set_up;

    #[test]
    fn reads_the_video_of_a_song() {
        let linked = |uri: &str| set_up(|s| s.write_bytes(1, &set_up(|s| s.write_string(1, uri))));
        assert_eq!(load_from(&linked("spotify:track:video")), "spotify:track:video");
        assert_eq!(load_from(&linked("spotify:episode:e")), "");
        assert_eq!(load_from(&[]), "");
    }
}
