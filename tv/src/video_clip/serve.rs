//! Serves the video to the window that plays on top of the app (webos/clip): manifest and licence go through here, with the account's session.
//! The video's key stays between the TV and Spotify, and the account's token never leaves this process.
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use librespot_core::{Session, SpotifyUri};
use librespot_protocol::extension_kind::ExtensionKind;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::AbortHandle;

use super::{OPEN, HAS_PICTURE, WATCHED};
use crate::language::t;
use crate::proto::bytes_field;

/// Longer than any video; a forgotten window doesn't hold the port forever.
const OPEN_LIMIT: Duration = Duration::from_secs(2 * 3600);
const REQUEST_LIMIT: Duration = Duration::from_secs(25);
const REQUEST_MAX: usize = 64 * 1024;

/// One video at a time: a new one closes the previous one's port.
static SERVING: Mutex<Option<AbortHandle>> = Mutex::new(None);

struct VideoClip {
    session: Session,
    http: reqwest::Client,
    uri: String,
    /// the start of the address: another app on the TV can't guess it
    secret: String,
    info: Vec<u8>,
}

/// The address the video's window will use.
pub async fn open(session: &Session, uri: &str, title: &str) -> Result<String> {
    let http = crate::app_data::http_client()?;
    let track = SpotifyUri::from_uri(uri).ok().context("the video's uri")?;
    let original = session.spclient().get_metadata(ExtensionKind::ORIGINAL_VIDEO, &track).await?;
    let id = bytes_field(&original, 1).filter(|id| id.len() == 16).context("no video for this track")?;
    let manifest = ask(session, &http, &format!("/manifests/v9/json/sources/{}/options/supports_drm", in_hex(&id)), None).await?;
    let info = json!({
        "title": title, "manifest": serde_json::from_slice::<Value>(&manifest)?,
        "close": t("Close"), "play": t("Play"), "failed": t("Couldn't open the video"),
    });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let secret = in_hex(&rand::random::<[u8; 16]>());
    let address = format!("http://127.0.0.1:{}/{secret}/", listener.local_addr()?.port());
    let video_clip = std::sync::Arc::new(VideoClip { session: session.clone(), http, uri: uri.to_owned(), secret, info: serde_json::to_vec(&info)? });
    let task = tokio::spawn(tokio::time::timeout(OPEN_LIMIT, async move {
        while let Ok((stream, _)) = listener.accept().await {
            let video_clip = video_clip.clone();
            tokio::spawn(async move {
                if let Err(e) = tokio::time::timeout(REQUEST_LIMIT, video_clip.answer(stream)).await.unwrap_or(Ok(())) {
                    log::warn!("video: {e:#}");
                }
            });
        }
    }));
    if let Some(before) = SERVING.lock().unwrap().replace(task.abort_handle()) {
        before.abort();
    }
    Ok(address)
}

fn in_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// With a body it's a POST. The address stays out of the error.
async fn ask(session: &Session, http: &reqwest::Client, path: &str, body: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let url = format!("{}{path}", session.spclient().base_url().await?);
    let request = match body {
        Some(body) => http.post(url).header("Content-Type", "application/octet-stream").body(body),
        None => http.get(url),
    };
    let request = request.bearer_auth(session.login5().auth_token().await?.access_token).header("client-token", session.spclient().client_token().await?);
    let reply = request.send().await.map_err(reqwest::Error::without_url)?;
    ensure!(reply.status().is_success(), "{}: HTTP {}", path.split('/').nth(1).unwrap_or_default(), reply.status());
    Ok(reply.bytes().await.map_err(reqwest::Error::without_url)?.to_vec())
}

/// (method, path, body) of a whole request; None while a piece is missing.
fn load_from(raw: &[u8]) -> Option<(&str, &str, &[u8])> {
    let header = raw.windows(4).position(|j| j == b"\r\n\r\n")?;
    let text = std::str::from_utf8(&raw[..header]).ok()?;
    let mut request_line = text.lines().next()?.split(' ');
    let size = text.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("content-length"));
    let size: usize = size.and_then(|(_, n)| n.trim().parse().ok()).unwrap_or(0);
    Some((request_line.next()?, request_line.next()?, raw[header + 4..].get(..size)?))
}

impl VideoClip {
    async fn answer(&self, mut stream: TcpStream) -> Result<()> {
        let mut raw = Vec::new();
        let reply = loop {
            ensure!(stream.read_buf(&mut raw).await? > 0 && raw.len() <= REQUEST_MAX, "odd request");
            let Some((method, path, body)) = load_from(&raw) else { continue };
            let Some(path) = path.strip_prefix('/').and_then(|c| c.strip_prefix(self.secret.as_str())) else { break None };
            break match (method, path) {
                ("GET", "/info") => {
                    HAS_PICTURE.store(false, Relaxed);
                    OPEN.store(true, Relaxed);
                    Some(self.info.clone())
                }
                ("GET", "/certificate") => self.forward("/widevine-license/v1/application-certificate", None).await,
                ("POST", "/license") => self.forward("/widevine-license/v1/video/license", Some(body.to_vec())).await,
                ("POST", "/playing") => {
                    HAS_PICTURE.store(true, Relaxed);
                    Some(Vec::new())
                }
                ("POST", "/end") => {
                    *WATCHED.lock().unwrap() = Some((self.uri.clone(), std::str::from_utf8(body)?.trim().parse().unwrap_or(0)));
                    OPEN.store(false, Relaxed);
                    Some(Vec::new())
                }
                _ => None,
            };
        };
        let status = if reply.is_some() { "200 OK" } else { "404 Not Found" };
        let body = reply.unwrap_or_default();
        // the window's page is a file on the TV: without this its browser hides the reply
        let header = format!("HTTP/1.1 {status}\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len());
        stream.write_all(header.as_bytes()).await?;
        stream.write_all(&body).await?;
        Ok(stream.shutdown().await?)
    }

    async fn forward(&self, path: &str, body: Option<Vec<u8>>) -> Option<Vec<u8>> {
        ask(&self.session, &self.http, path, body).await.inspect_err(|e| log::warn!("video: {e:#}")).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_only_counts_whole() {
        assert_eq!(load_from(b"GET /a/info HTTP/1.1\r\nHost: x\r\n\r\n"), Some(("GET", "/a/info", &b""[..])));
        assert_eq!(load_from(b"POST /a/license HTTP/1.1\r\ncontent-length: 3\r\n\r\nab"), None);
        assert_eq!(load_from(b"POST /a/license HTTP/1.1\r\ncontent-length: 3\r\n\r\nabc"), Some(("POST", "/a/license", &b"abc"[..])));
        assert_eq!(load_from(b"GET /a/info HT"), None);
    }
}
