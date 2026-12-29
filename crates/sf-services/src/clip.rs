//! Music videos inside the app. They are protected, so a page plays them with the Widevine that comes with the system
//! (QtWebEngine on the desktop, WebView on Android). This serves that page on 127.0.0.1 and passes the manifest and
//! the licence on with the account's session; the key exchange itself stays between Widevine and Spotify.
//!
//! Checked live (2026-12, Premium): the licence is granted to the desktop login and the video plays.
use std::sync::Mutex;
use std::time::Duration;

use sf_player::Session;
use sf_player::engine::play_report::{self, Play};
use sf_player::engine::session_reads;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::AbortHandle;

const PAGE: &str = include_str!("clip.html");
const TIMEOUT: Duration = Duration::from_secs(12);
/// Longer than any video; a page left open does not keep the port forever.
const OPEN_FOR: Duration = Duration::from_secs(3 * 3600);
const REQUEST_MAX: usize = 64 * 1024;

/// One video at a time: a new one closes the port of the last.
static SERVING: Mutex<Option<AbortHandle>> = Mutex::new(None);

struct Clip {
    session: Session,
    http: reqwest::Client,
    uri: String,
    /// page address without the port; nobody else on this machine can guess it
    secret: String,
    info: Vec<u8>,
}

/// A video that is no track of its own (the artist's message in Wrapped): "manifest:" and the manifest's id.
const BARE: &str = "manifest:";

/// Address of the page that plays `uri` (the video's own track).
pub async fn serve(session: Session, http: reqwest::Client, uri: &str, title: &str) -> anyhow::Result<String> {
    let id = match uri.strip_prefix(BARE) {
        Some(id) => id.to_owned(),
        None => session_reads::video_manifest(&session, uri).await.ok_or_else(|| anyhow::anyhow!("no video manifest"))?,
    };
    anyhow::ensure!(id.bytes().all(|b| b.is_ascii_hexdigit()), "a manifest id is hex");
    let manifest = ask(&session, &http, reqwest::Method::GET, &format!("/manifests/v9/json/sources/{id}/options/supports_drm"), Vec::new()).await?;
    let info = serde_json::json!({
        "uri": uri, "title": title, "story": uri.starts_with(BARE), "manifest": serde_json::from_slice::<serde_json::Value>(&manifest)?,
        "close": mf_i18n::t("Close"), "play": mf_i18n::t("Play"), "failed": mf_i18n::t("Couldn't play the video"),
    });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let secret: String = rand::random::<[u8; 16]>().iter().map(|b| format!("{b:02x}")).collect();
    let url = format!("http://127.0.0.1:{}/{secret}/", listener.local_addr()?.port());
    let clip = std::sync::Arc::new(Clip { session, http, uri: uri.to_owned(), secret, info: serde_json::to_vec(&info)? });
    let task = tokio::spawn(tokio::time::timeout(OPEN_FOR, async move {
        while let Ok((stream, _)) = listener.accept().await {
            let clip = clip.clone();
            tokio::spawn(async move {
                if let Err(error) = tokio::time::timeout(2 * TIMEOUT, clip.answer(stream)).await.unwrap_or(Ok(())) {
                    tracing::debug!("clip page: {error}");
                }
            });
        }
    }));
    if let Some(last) = crate::lock(&SERVING).replace(task.abort_handle()) {
        last.abort();
    }
    Ok(url)
}

/// spclient with the session's token. The address of an error stays out of the text.
async fn ask(session: &Session, http: &reqwest::Client, method: reqwest::Method, path: &str, body: Vec<u8>) -> anyhow::Result<Vec<u8>> {
    let token = session.login5().auth_token().await?;
    let base = session.spclient().base_url().await?;
    let mut request = http.request(method, format!("{base}{path}")).bearer_auth(&token.access_token).timeout(TIMEOUT);
    if let Ok(client_token) = session.spclient().client_token().await {
        request = request.header("client-token", client_token);
    }
    if !body.is_empty() {
        request = request.header(reqwest::header::CONTENT_TYPE, "application/octet-stream").body(body);
    }
    let response = request.send().await.map_err(reqwest::Error::without_url)?;
    anyhow::ensure!(response.status().is_success(), "{}: HTTP {}", path.split('/').nth(1).unwrap_or_default(), response.status());
    Ok(response.bytes().await.map_err(reqwest::Error::without_url)?.to_vec())
}

/// (method, path, body) of a whole request; None while some of it is missing.
fn parse(raw: &[u8]) -> Option<(&str, &str, &[u8])> {
    let head = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let text = std::str::from_utf8(&raw[..head]).ok()?;
    let mut first = text.lines().next()?.split(' ');
    let length = text.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("content-length"));
    let length: usize = length.and_then(|(_, n)| n.trim().parse().ok()).unwrap_or(0);
    Some((first.next()?, first.next()?, raw[head + 4..].get(..length)?))
}

impl Clip {
    async fn answer(&self, mut stream: TcpStream) -> anyhow::Result<()> {
        let mut raw = Vec::new();
        let (kind, reply) = loop {
            anyhow::ensure!(stream.read_buf(&mut raw).await? > 0 && raw.len() <= REQUEST_MAX, "not a request");
            let Some((method, path, body)) = parse(&raw) else { continue };
            let Some(path) = path.strip_prefix('/').and_then(|p| p.strip_prefix(self.secret.as_str())) else { break ("", None) };
            break match (method, path) {
                ("GET", "/") => ("text/html", Some(PAGE.as_bytes().to_vec())),
                ("GET", "/info") => ("application/json", Some(self.info.clone())),
                ("GET", "/certificate") => ("application/octet-stream", self.pass("/widevine-license/v1/application-certificate", reqwest::Method::GET, &[]).await),
                ("POST", "/license") => ("application/octet-stream", self.pass("/widevine-license/v1/video/license", reqwest::Method::POST, body).await),
                ("POST", "/end") => {
                    self.report(std::str::from_utf8(body)?.trim().parse().unwrap_or(0));
                    ("text/plain", Some(Vec::new()))
                }
                _ => ("", None),
            };
        };
        let status = if reply.is_some() { "200 OK" } else { "404 Not Found" };
        let body = reply.unwrap_or_default();
        stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await?;
        stream.write_all(&body).await?;
        Ok(stream.shutdown().await?)
    }

    async fn pass(&self, path: &str, method: reqwest::Method, body: &[u8]) -> Option<Vec<u8>> {
        ask(&self.session, &self.http, method, path, body.to_vec()).await.inspect_err(|error| tracing::warn!("clip: {error}")).ok()
    }

    /// What was watched counts as listened, like the songs do.
    fn report(&self, ms_played: u32) {
        // an artist's message is not a song
        if ms_played < 1000 || self.uri.starts_with(BARE) || !play_report::enabled() {
            return;
        }
        let ended_ms = jiff::Timestamp::now().as_millisecond();
        let play = Play {
            uri: self.uri.clone(),
            context_uri: String::new(),
            ms_played,
            started_ms: ended_ms - i64::from(ms_played),
            ended_ms,
            reason_start: play_report::reason_start(false),
            reason_end: play_report::reason_end(false),
            duration_ms: 0,
            bitrate_kbps: 0,
            speed: 1.0,
            shuffle: false,
            repeat_track: false,
            repeat_context: false,
            player_session_id: self.session.session_id(),
        };
        let (session, http) = (self.session.clone(), self.http.clone());
        tokio::spawn(async move {
            match play_report::report(&session, &http, &play).await {
                Ok(()) => tracing::info!("video reported: {ms_played} ms"),
                Err(error) => tracing::warn!("video not reported: {error:#}"),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_whole_only_with_its_body() {
        assert_eq!(parse(b"GET /a/info HTTP/1.1\r\nHost: x\r\n\r\n"), Some(("GET", "/a/info", &b""[..])));
        assert_eq!(parse(b"POST /a/license HTTP/1.1\r\ncontent-length: 3\r\n\r\nab"), None);
        assert_eq!(parse(b"POST /a/license HTTP/1.1\r\ncontent-length: 3\r\n\r\nabc"), Some(("POST", "/a/license", &b"abc"[..])));
        assert_eq!(parse(b"GET /a/info HT"), None);
    }
}
