//! Spotify Soloist local playback engine.
//!
//! Runs Spotify's official headless Connect client (`soloist`) as a managed child process
//! and communicates with it over its local loopback WebSocket API (`--ws 127.0.0.1:0`).
//! Rich loads (context + track offset, track lists, start position) are routed through
//! Spotify Connect (via the session or Web API) targeting Soloist's Connect device id,
//! while transport, volume, seek, shuffle, repeat, queue additions, and real-time state
//! go directly over the local WebSocket.
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use md3_model::{PlayContext, TrackItem};
use serde::Deserialize;
use serde_json::{Value, json};
use sf_api::PlayRequest;
use sf_api::models::ArtistRef;
use sf_api::util::{uri_id, uri_kind};
use sha1::{Digest, Sha1};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::player::{EngineEvent, LoadSpec, LocalState, LocalTrack, Notify, Playback, RepeatMode};
use crate::state::backend::LocalEngine;
use crate::state::core::{FetchedQueue, volume_to_percent};
use crate::state::map;

/// Exit code returned by Spotify Soloist when the 90-day binary lifetime has expired.
pub const EXIT_CODE_EXPIRED: i32 = 10;

const PROBE_VERSION_TIMEOUT: Duration = Duration::from_secs(3);
const WS_READY_TIMEOUT: Duration = Duration::from_secs(20);
const WS_POLL_INTERVAL: Duration = Duration::from_millis(100);
const INTEGRATOR_NAME: &str = "Materialfy";
const QUEUE_LIMIT: u32 = 30;
const PROXY_ENV_VARS: [&str; 6] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];
const LOOPBACK_NO_PROXY: [&str; 3] = ["127.0.0.1", "localhost", "::1"];

/// Configuration for launching Spotify Soloist.
#[derive(Clone, Debug)]
pub struct SoloistConfig {
    /// Resolved executable path.
    pub binary: PathBuf,
    /// Persistent Soloist data directory (`--data-dir`).
    pub data_dir: PathBuf,
    /// Soloist audio cache directory (`--cache-dir`).
    pub cache_dir: PathBuf,
    /// Cache size limit in MB (`0` = no limit; Soloist requires 0 or >= 100).
    pub cache_size_mb: u64,
    /// Spotify Connect device name (`--device-name`).
    pub device_name: String,
    /// Optional audio output device (`--audio-device`).
    pub audio_device: Option<String>,
    /// Loudness normalization (`normal` when true, `off` when false).
    pub normalisation: bool,
    /// Initial volume 0..=65535 (mapped to 0..=100).
    pub initial_volume: u16,
    /// Personal Soloist API key, provisioned via `setup-api-key` over stdin if present.
    pub api_key: Option<String>,
    /// App proxy configuration forwarded to Soloist via standard proxy environment variables.
    pub proxy: sf_auth::ProxyConfig,
}

/// Typed startup failure for `SoloistEngine::start`, keeping expiry detection independent of UI language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoloistStartError {
    /// The 90-day Soloist binary expired (exit code 10).
    Expired,
    /// Any other startup failure, with a localized user-facing message.
    Failed(String),
}

impl SoloistStartError {
    pub fn into_state(self) -> SoloistState {
        match self {
            Self::Expired => SoloistState::Expired,
            Self::Failed(msg) => SoloistState::Failed(msg),
        }
    }
}

impl std::fmt::Display for SoloistStartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Expired => f.write_str(&mf_i18n::t(
                "This Spotify Soloist build has expired. Download the latest build to continue",
            )),
            Self::Failed(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for SoloistStartError {}

/// High-level lifecycle status of Spotify Soloist, observed by AuthService and the UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SoloistState {
    #[default]
    Stopped,
    NotInstalled,
    Downloading,
    NeedsApiKey,
    Starting,
    AwaitingPairing { device_name: String },
    Ready { device_id: String, version: String },
    Expired,
    Failed(String),
}

impl SoloistState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::NotInstalled => "notInstalled",
            Self::Downloading => "downloading",
            Self::NeedsApiKey => "needsApiKey",
            Self::Starting => "starting",
            Self::AwaitingPairing { .. } => "pairing",
            Self::Ready { .. } => "ready",
            Self::Expired => "expired",
            Self::Failed(_) => "error",
        }
    }

    pub fn error_text(&self) -> Option<&str> {
        match self {
            Self::Failed(text) => Some(text.as_str()),
            _ => None,
        }
    }
}

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Hook allowing `SoloistEngine` to dispatch rich Spotify Connect plays and resolve
/// Soloist's exact Connect device id through Materialfy's session/Web API backend.
pub trait ConnectBridge: Send + Sync {
    /// Look up Soloist's active Spotify Connect device id in the cluster / device list.
    fn resolve_device_id(&self, raw_id: String, device_name: String) -> BoxFuture<Option<String>>;
    /// Send a Spotify Connect `play` command (context + offset / track list / position) to `device_id`.
    fn play_on_device(&self, device_id: String, request: PlayRequest, shuffle: bool) -> BoxFuture<Result<(), String>>;
    /// Transfer active Connect playback to `device_id`.
    fn transfer_to_device(&self, device_id: String, play: bool) -> BoxFuture<Result<(), String>>;
    /// Notify the actor/ConnectBackend that Soloist's Connect device id was confirmed/updated.
    fn on_device_id(&self, device_id: String);
    /// Notify the actor/ConnectBackend that Soloist's queue changed.
    fn on_queue_changed(&self);
}

// ---- Platform & binary management --------------------------------------------------------------

/// Whether official prebuilt Spotify Soloist binaries exist for this OS/architecture.
pub fn supported_on_platform() -> bool {
    download_url().is_some()
}

/// Official Spotify Soloist release download URL for the current platform.
pub fn download_url() -> Option<&'static str> {
    download_url_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub fn download_url_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("https://soloist-builds.spotifycdn.com/soloist_release_x86_64.tar.gz"),
        ("linux", "aarch64") => Some("https://soloist-builds.spotifycdn.com/soloist_release_arm64.tar.gz"),
        ("linux", "arm") => Some("https://soloist-builds.spotifycdn.com/soloist_release_arm32.tar.gz"),
        ("macos", "aarch64") => Some("https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz"),
        ("windows", "x86_64") => Some("https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip"),
        _ => None,
    }
}

pub fn binary_filename() -> &'static str {
    if cfg!(windows) { "soloist.exe" } else { "soloist" }
}

pub fn managed_binary_path(bin_dir: &Path) -> PathBuf {
    bin_dir.join(binary_filename())
}

/// Find the Soloist executable: explicit setting, then managed binary, then PATH.
pub fn resolve_binary(custom_path: &str, bin_dir: &Path) -> Option<PathBuf> {
    let custom = custom_path.trim();
    if !custom.is_empty() {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }
    let managed = managed_binary_path(bin_dir);
    if managed.is_file() {
        return Some(managed);
    }
    find_in_path(binary_filename())
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Query `soloist --version` asynchronously with a short timeout so a hanging binary cannot stall callers.
pub async fn probe_version_async(binary: &Path) -> Option<String> {
    probe_version_with_timeout(binary, PROBE_VERSION_TIMEOUT).await
}

async fn probe_version_with_timeout(binary: &Path, timeout: Duration) -> Option<String> {
    let mut cmd = tokio::process::Command::new(binary);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_console_tokio(&mut cmd);
    let child = cmd.spawn().ok()?;
    let out = tokio::time::timeout(timeout, child.wait_with_output()).await.ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_version_line(&text)
}

/// Query `soloist --version` with a bounded timeout and return the version token (e.g. "2.1.1.16").
pub fn probe_version(binary: &Path) -> Option<String> {
    use std::io::Read;
    let mut cmd = std::process::Command::new(binary);
    cmd.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    hide_console(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + PROBE_VERSION_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let stdout = child.stdout.take()?;
    let mut buf = Vec::new();
    stdout.take(4096).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    parse_version_line(&text)
}

pub fn parse_version_line(output: &str) -> Option<String> {
    let line = output.lines().find(|l| !l.trim().is_empty())?.trim();
    // "soloist 2.1.1.16 build 1798221707 (20261225) ..."
    let mut parts = line.split_whitespace();
    let first = parts.next()?;
    if first.eq_ignore_ascii_case("soloist")
        && let Some(ver) = parts.next()
    {
        return Some(ver.to_owned());
    }
    Some(line.to_owned())
}

/// Download and unpack the official Spotify Soloist binary into `bin_dir`.
pub async fn download_binary(http: &sf_api::Http, bin_dir: &Path) -> Result<PathBuf, String> {
    let url = download_url().ok_or_else(|| mf_i18n::t("Spotify Soloist is not available for this platform"))?;
    let client = http.client().map_err(|e| mf_i18n::tf("Network error: {0}", &[&e]))?;
    let response = client
        .get(url)
        .timeout(Duration::from_secs(180))
        .send()
        .await
        .map_err(|e| mf_i18n::tf("Couldn't download Spotify Soloist: {0}", &[&e.without_url()]))?;
    if !response.status().is_success() {
        return Err(mf_i18n::tf("Couldn't download Spotify Soloist (HTTP {0})", &[&response.status().as_u16()]));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|e| mf_i18n::tf("Couldn't download Spotify Soloist: {0}", &[&e.without_url()]))?;

    let bin_dir = bin_dir.to_path_buf();
    let is_zip = url.ends_with(".zip");
    tokio::task::spawn_blocking(move || unpack_soloist(&bytes, &bin_dir, is_zip))
        .await
        .map_err(|e| e.to_string())?
}

fn unpack_soloist(archive_bytes: &[u8], bin_dir: &Path, is_zip: bool) -> Result<PathBuf, String> {
    std::fs::create_dir_all(bin_dir).map_err(|e| e.to_string())?;
    let work = bin_dir.join(format!(".unpack-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;

    let archive = work.join(if is_zip { "soloist.zip" } else { "soloist.tar.gz" });
    std::fs::write(&archive, archive_bytes).map_err(|e| e.to_string())?;

    let extract_dir = work.join("out");
    std::fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;

    let unpacked = extract_archive(&archive, &extract_dir, is_zip);
    if let Err(err) = unpacked {
        let _ = std::fs::remove_dir_all(&work);
        return Err(err);
    }

    let exe_name = binary_filename();
    let Some(found) = find_file_recursive(&extract_dir, exe_name) else {
        let _ = std::fs::remove_dir_all(&work);
        return Err(mf_i18n::t("The downloaded archive didn't contain the Soloist executable"));
    };

    let target = managed_binary_path(bin_dir);
    let staged = bin_dir.join(format!(".{exe_name}.new"));
    std::fs::copy(&found, &staged).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755));
    }
    // Replace existing binary (on Windows rename fails if target exists)
    #[cfg(windows)]
    let _ = std::fs::remove_file(&target);
    std::fs::rename(&staged, &target).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&work);
    Ok(target)
}

fn extract_archive(archive: &Path, into: &Path, is_zip: bool) -> Result<(), String> {
    if !is_zip {
        let mut cmd = std::process::Command::new("tar");
        cmd.arg("-xzf").arg(archive).arg("-C").arg(into);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        hide_console(&mut cmd);
        let out = cmd.output().map_err(|e| mf_i18n::tf("Couldn't unpack Spotify Soloist: {0}", &[&e]))?;
        if out.status.success() {
            return Ok(());
        }
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(mf_i18n::tf("Couldn't unpack Spotify Soloist: {0}", &[&detail]));
    }
    // Windows zip archive: tar.exe (Windows 10 1803+) else PowerShell Expand-Archive
    let mut tar = std::process::Command::new(windows_system_tool("tar.exe", "tar"));
    tar.arg("-xf").arg(archive).arg("-C").arg(into);
    tar.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    hide_console(&mut tar);
    if tar.output().is_ok_and(|o| o.status.success()) {
        return Ok(());
    }
    let mut ps = std::process::Command::new(windows_system_tool(
        "WindowsPowerShell\\v1.0\\powershell.exe",
        "powershell.exe",
    ));
    ps.args(["-NoProfile", "-NonInteractive", "-Command", "Expand-Archive -LiteralPath $args[0] -DestinationPath $args[1] -Force"])
        .arg(archive)
        .arg(into)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    hide_console(&mut ps);
    let out = ps.output().map_err(|e| mf_i18n::tf("Couldn't unpack Spotify Soloist: {0}", &[&e]))?;
    if out.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(mf_i18n::tf("Couldn't unpack Spotify Soloist: {0}", &[&detail]))
    }
}

fn find_file_recursive(dir: &Path, filename: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && path.file_name().and_then(|n| n.to_str()) == Some(filename) {
            return Some(path);
        }
        if path.is_dir()
            && let Some(found) = find_file_recursive(&path, filename)
        {
            return Some(found);
        }
    }
    None
}

fn windows_system_tool(relative: &str, fallback: &str) -> PathBuf {
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let candidate = PathBuf::from(root).join("System32").join(relative);
        if candidate.is_file() {
            return candidate;
        }
    }
    let _ = relative;
    PathBuf::from(fallback)
}

#[cfg(windows)]
fn hide_console(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut std::process::Command) {}

#[cfg(windows)]
fn hide_console_tokio(cmd: &mut tokio::process::Command) {
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}

#[cfg(not(windows))]
fn hide_console_tokio(_cmd: &mut tokio::process::Command) {}

/// Path where Soloist persists its provisioned API key (`<data_dir>/credentials/api_key`).
pub fn stored_api_key_path(data_dir: &Path) -> PathBuf {
    data_dir.join("credentials").join("api_key")
}

/// Whether Soloist already has a provisioned API key stored in `data_dir`.
pub fn has_stored_api_key(data_dir: &Path) -> bool {
    stored_api_key_path(data_dir).is_file()
}

/// Remove Soloist's persisted API key file from `data_dir` when the user clears their key.
pub fn remove_stored_api_key(data_dir: &Path) {
    let _ = std::fs::remove_file(stored_api_key_path(data_dir));
}

/// Save the personal Soloist API key into Soloist's data directory via `setup-api-key` stdin.
/// Never passes the API key on the command line.
pub async fn setup_api_key(binary: &Path, data_dir: &Path, api_key: &str) -> Result<(), SoloistStartError> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err(SoloistStartError::Failed(mf_i18n::t("Enter your Spotify Soloist API key")));
    }
    std::fs::create_dir_all(data_dir).map_err(|e| SoloistStartError::Failed(e.to_string()))?;
    let mut cmd = tokio::process::Command::new(binary);
    cmd.arg("setup-api-key")
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_console_tokio(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| SoloistStartError::Failed(mf_i18n::tf("Couldn't run Spotify Soloist: {0}", &[&e])))?;
    if let Some(mut stdin) = child.stdin.take() {
        let mut buf = Vec::with_capacity(key.len() + 1);
        buf.extend_from_slice(key.as_bytes());
        buf.push(b'\n');
        stdin.write_all(&buf).await.map_err(|e| SoloistStartError::Failed(e.to_string()))?;
        let _ = stdin.shutdown().await;
    }
    let output = child.wait_with_output().await.map_err(|e| SoloistStartError::Failed(e.to_string()))?;
    if output.status.success() {
        return Ok(());
    }
    if output.status.code() == Some(EXIT_CODE_EXPIRED) {
        return Err(SoloistStartError::Expired);
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if detail.is_empty() {
        Err(SoloistStartError::Failed(mf_i18n::t("Spotify Soloist rejected the API key")))
    } else {
        Err(SoloistStartError::Failed(mf_i18n::tf(
            "Spotify Soloist rejected the API key: {0}",
            &[&detail],
        )))
    }
}

/// Read Soloist's persistent `.device_id` UUID from `data_dir` if present.
pub fn read_device_id(data_dir: &Path) -> Option<String> {
    std::fs::read_to_string(data_dir.join(".device_id"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Candidate Spotify Connect device IDs corresponding to a Soloist `.device_id` value.
pub fn candidate_connect_ids(raw_id: &str) -> Vec<String> {
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out = vec![trimmed.to_owned()];
    let no_dash: String = trimmed.chars().filter(|&c| c != '-').collect();
    if no_dash != trimmed && !no_dash.is_empty() {
        out.push(no_dash);
    }
    let sha1_hex = hex::encode(Sha1::digest(trimmed.as_bytes()));
    if !out.contains(&sha1_hex) {
        out.push(sha1_hex);
    }
    out
}

// ---- WebSocket Protocol Types (official Spotify Soloist WS API) --------------------------------

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct AudioQuality {
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub source_bit_depth: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Position {
    #[serde(default)]
    pub position_ms: i64,
    #[serde(default)]
    pub timestamp_ms: i64,
    #[serde(default)]
    pub speed: f64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PlaybackOptions {
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat: String,
    #[serde(default)]
    pub playback_speed: f64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Entity {
    #[serde(default)]
    pub uri: String,
    #[serde(default)]
    pub entity_type: String,
    #[serde(default)]
    pub decorations: Decorations,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Decorations {
    #[serde(default)]
    pub identity: Option<Identity>,
    #[serde(default)]
    pub visual_identity: Option<VisualIdentity>,
    #[serde(default)]
    pub parent: Option<RelatedEntity>,
    #[serde(default)]
    pub creators: Vec<RelatedEntity>,
    #[serde(default)]
    pub playback: Option<PlaybackDecoration>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Identity {
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct VisualIdentity {
    #[serde(default)]
    pub cover: Vec<CoverImage>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct CoverImage {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub size: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct RelatedEntity {
    #[serde(default)]
    pub entity: Option<Box<Entity>>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PlaybackDecoration {
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub content_ratings: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct QueueEntry {
    #[serde(default)]
    pub uid: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub item: Entity,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsEvent {
    AuthState {
        #[serde(default)]
        logged_in: bool,
        #[serde(default)]
        is_active: bool,
        #[serde(default)]
        device_name: String,
    },
    PlaybackState {
        #[serde(default)]
        status: String,
        #[serde(default)]
        audio_quality: Option<AudioQuality>,
        #[serde(default)]
        item: Option<Entity>,
        #[serde(default)]
        context: Option<Entity>,
        #[serde(default)]
        position: Option<Position>,
        #[serde(default)]
        volume: Option<u8>,
        #[serde(default)]
        is_active: bool,
        #[serde(default)]
        options: Option<PlaybackOptions>,
    },
    TrackChanged {
        #[serde(default)]
        item: Option<Entity>,
    },
    PlaybackChanged {
        #[serde(default)]
        status: String,
    },
    PositionSync {
        position: Position,
    },
    VolumeChanged {
        volume: u8,
    },
    DeviceChanged {
        #[serde(default)]
        is_active: bool,
        #[serde(default)]
        device_name: String,
    },
    ContextChanged {
        #[serde(default)]
        context: Option<Entity>,
    },
    OptionsChanged {
        options: PlaybackOptions,
    },
    QueueChanged {
        #[serde(default)]
        previous: Vec<QueueEntry>,
        #[serde(default)]
        upcoming: Vec<QueueEntry>,
    },
    CommandResult {
        #[serde(default)]
        command: String,
    },
    Error {
        #[serde(default)]
        message: String,
    },
    #[serde(other)]
    Unknown,
}

// ---- Pure WS -> LocalState/Queue conversion ----------------------------------------------------

/// Format Soloist's `audio_quality` for `Player.codec`.
pub fn audio_quality_label(quality: &AudioQuality) -> Option<String> {
    match (quality.tier.as_str(), quality.source_bit_depth) {
        ("lossless", Some(bits)) if bits > 0 => Some(format!("FLAC {bits}-bit")),
        ("lossless", _) => Some("FLAC".into()),
        ("very_high", _) => Some("OGG 320".into()),
        ("high", _) => Some("OGG 160".into()),
        ("normal", _) => Some("OGG 96".into()),
        ("low", _) => Some("OGG 24".into()),
        _ => None,
    }
}

fn pick_cover<'a>(covers: &'a [CoverImage], preferred: &[&str]) -> Option<&'a str> {
    for want in preferred {
        if let Some(found) = covers.iter().find(|c| c.size == *want && !c.url.is_empty()) {
            return Some(found.url.as_str());
        }
    }
    covers.iter().find(|c| !c.url.is_empty()).map(|c| c.url.as_str())
}

pub fn entity_to_local_track(entity: &Entity) -> Option<LocalTrack> {
    if entity.uri.is_empty() {
        return None;
    }
    let title = entity
        .decorations
        .identity
        .as_ref()
        .map(|i| i.name.clone())
        .unwrap_or_default();
    let artists: Vec<ArtistRef> = entity
        .decorations
        .creators
        .iter()
        .filter_map(|c| c.entity.as_deref())
        .filter_map(|artist| {
            let name = artist.decorations.identity.as_ref()?.name.trim();
            if name.is_empty() {
                return None;
            }
            Some(ArtistRef {
                id: uri_id(&artist.uri).map(str::to_owned),
                name: name.to_owned(),
                uri: (!artist.uri.is_empty()).then(|| artist.uri.clone()),
            })
        })
        .collect();
    let album = entity
        .decorations
        .parent
        .as_ref()
        .and_then(|p| p.entity.as_deref())
        .and_then(|a| a.decorations.identity.as_ref())
        .map(|i| i.name.clone())
        .unwrap_or_default();
    let covers = entity
        .decorations
        .visual_identity
        .as_ref()
        .map(|v| v.cover.as_slice())
        .unwrap_or(&[]);
    let art_url = pick_cover(covers, &["xlarge", "large", "default", "small"]).map(str::to_owned);
    let art_small_url = pick_cover(covers, &["default", "small", "large", "xlarge"]).map(str::to_owned);
    let duration_ms = entity
        .decorations
        .playback
        .as_ref()
        .map(|p| p.duration_ms.clamp(0, i64::from(u32::MAX)) as u32)
        .unwrap_or(0);
    let is_episode = entity.entity_type == "episode" || uri_kind(&entity.uri) == Some("episode");
    Some(LocalTrack {
        uri: entity.uri.clone(),
        title,
        artists,
        album,
        art_url,
        art_small_url,
        duration_ms,
        is_episode,
    })
}

pub fn entity_to_track_item(entity: &Entity) -> Option<TrackItem> {
    let local = entity_to_local_track(entity)?;
    let mut item = map::local_track(&local, None);
    if let Some(parent) = entity.decorations.parent.as_ref().and_then(|p| p.entity.as_deref()) {
        item.album_id = uri_id(&parent.uri).unwrap_or_default().to_owned();
    }
    if let Some(playback) = &entity.decorations.playback {
        item.explicit = playback.content_ratings.iter().any(|r| r == "explicit");
    }
    Some(item)
}

pub fn entity_to_context(entity: &Entity) -> Option<PlayContext> {
    if entity.uri.is_empty() || !entity.uri.starts_with("spotify:") {
        return None;
    }
    let canonical = sf_api::link::canonical_context_uri(&entity.uri);
    let mut ctx = map::context_from_uri(&canonical);
    if let Some(name) = entity.decorations.identity.as_ref().map(|i| i.name.trim()).filter(|n| !n.is_empty()) {
        ctx.title = name.to_owned();
    }
    if let Some(covers) = entity.decorations.visual_identity.as_ref().map(|v| v.cover.as_slice())
        && let Some(url) = pick_cover(covers, &["large", "default", "xlarge", "small"])
    {
        ctx.cover = url.to_owned();
    }
    Some(ctx)
}

/// WebSocket JSON frames required to switch Soloist's repeat mode (official spec order).
pub fn ws_commands_for_repeat(mode: RepeatMode) -> Vec<Value> {
    match mode {
        RepeatMode::Off => vec![
            json!({ "type": "command", "command": "set_repeat_track", "enabled": false }),
            json!({ "type": "command", "command": "set_repeat_context", "enabled": false }),
        ],
        RepeatMode::Context => vec![
            json!({ "type": "command", "command": "set_repeat_track", "enabled": false }),
            json!({ "type": "command", "command": "set_repeat_context", "enabled": true }),
        ],
        RepeatMode::Track => vec![
            json!({ "type": "command", "command": "set_repeat_context", "enabled": false }),
            json!({ "type": "command", "command": "set_repeat_track", "enabled": true }),
        ],
    }
}

fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn adjusted_position_ms(pos: &Position, now_unix_ms: i64, duration_ms: u32) -> u32 {
    let mut ms = pos.position_ms.max(0);
    if pos.speed > 0.0 && pos.timestamp_ms > 0 {
        let elapsed = (now_unix_ms - pos.timestamp_ms).max(0) as f64;
        ms += (elapsed * pos.speed) as i64;
    }
    let clamped = ms.clamp(0, i64::from(u32::MAX)) as u32;
    if duration_ms > 0 { clamped.min(duration_ms) } else { clamped }
}

fn percent_to_u16(percent: u8) -> u16 {
    ((u32::from(percent.min(100)) * 65535 + 50) / 100) as u16
}

/// Pure state reducer that folds Soloist WebSocket events into `LocalState` + `FetchedQueue`.
#[derive(Clone, Debug)]
pub struct SoloistReducer {
    pub logged_in: bool,
    pub is_active: bool,
    pub device_name: String,
    pub state: LocalState,
    pub context: Option<PlayContext>,
    pub queue: Option<FetchedQueue>,
    /// Last reported raw playback status when active.
    last_status: Playback,
    last_track: Option<LocalTrack>,
}

/// What changed after applying a WebSocket event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReducerDelta {
    pub state_changed: bool,
    pub auth_changed: bool,
    pub queue_changed: bool,
}

impl SoloistReducer {
    pub fn new(device_name: String, initial_volume: u16) -> Self {
        let state = LocalState {
            volume: initial_volume,
            codec: Some("Soloist".into()),
            ..LocalState::default()
        };
        Self {
            logged_in: false,
            is_active: false,
            device_name,
            state,
            context: None,
            queue: None,
            last_status: Playback::Stopped,
            last_track: None,
        }
    }

    pub fn apply(&mut self, event: WsEvent, now_unix_ms: i64) -> ReducerDelta {
        let mut delta = ReducerDelta::default();
        match event {
            WsEvent::AuthState { logged_in, is_active, device_name } => {
                if !device_name.is_empty() {
                    self.device_name = device_name;
                }
                if self.logged_in != logged_in || self.is_active != is_active {
                    delta.auth_changed = true;
                }
                self.logged_in = logged_in;
                self.is_active = is_active;
                self.state.connected = logged_in;
                if !logged_in || !is_active {
                    delta.queue_changed |= self.deactivate_local();
                }
                delta.state_changed = true;
            }
            WsEvent::PlaybackState {
                status,
                audio_quality,
                item,
                context,
                position,
                volume,
                is_active,
                options,
            } => {
                self.is_active = is_active;
                if let Some(quality) = &audio_quality
                    && let Some(label) = audio_quality_label(quality)
                {
                    self.state.codec = Some(label);
                }
                if let Some(vol) = volume {
                    self.state.volume = percent_to_u16(vol);
                }
                if let Some(opts) = options {
                    self.apply_options(&opts);
                }
                if let Some(ctx_entity) = context {
                    self.apply_context(entity_to_context(&ctx_entity));
                } else {
                    self.apply_context(None);
                }
                let next_track = item.as_ref().and_then(entity_to_local_track);
                let next_status = parse_status(&status);
                self.last_status = next_status;
                if next_track.is_some() {
                    self.update_track(next_track);
                } else if next_status == Playback::Stopped {
                    self.last_track = None;
                }
                if is_active {
                    self.state.track = self.last_track.clone();
                    self.state.playback = next_status;
                    self.state.loading = next_status == Playback::Loading;
                    if let Some(pos) = position {
                        self.apply_position(&pos, now_unix_ms);
                    } else if next_status != Playback::Playing {
                        self.state.position_at = None;
                    } else if self.state.position_at.is_none() {
                        self.state.position_at = Some(Instant::now());
                    }
                } else {
                    delta.queue_changed |= self.deactivate_local();
                }
                delta.state_changed = true;
            }
            WsEvent::TrackChanged { item } => {
                let next_track = item.as_ref().and_then(entity_to_local_track);
                self.update_track(next_track);
                if self.is_active {
                    self.state.track = self.last_track.clone();
                    self.state.position_ms = 0;
                    self.state.position_at = (self.state.playback == Playback::Playing).then(Instant::now);
                }
                delta.state_changed = true;
            }
            WsEvent::PlaybackChanged { status } => {
                let next = parse_status(&status);
                self.last_status = next;
                if self.is_active {
                    if self.state.playback == Playback::Playing && next != Playback::Playing {
                        self.state.position_ms = self.state.position_now();
                        self.state.position_at = None;
                    } else if next == Playback::Playing && self.state.position_at.is_none() {
                        self.state.position_at = Some(Instant::now());
                    }
                    self.state.playback = next;
                    self.state.loading = next == Playback::Loading;
                    if next == Playback::Stopped {
                        self.state.track = None;
                    } else if self.state.track.is_none() {
                        self.state.track = self.last_track.clone();
                    }
                }
                delta.state_changed = true;
            }
            WsEvent::PositionSync { position } => {
                if self.is_active {
                    let prev_pos = self.state.position_now();
                    self.apply_position(&position, now_unix_ms);
                    if prev_pos.abs_diff(self.state.position_ms) > 1_500 {
                        self.state.seek_sequence = self.state.seek_sequence.wrapping_add(1);
                    }
                    delta.state_changed = true;
                }
            }
            WsEvent::VolumeChanged { volume } => {
                self.state.volume = percent_to_u16(volume);
                delta.state_changed = true;
            }
            WsEvent::DeviceChanged { is_active, device_name } => {
                if !device_name.is_empty() {
                    self.device_name = device_name;
                }
                if self.is_active != is_active {
                    delta.auth_changed = true;
                }
                self.is_active = is_active;
                if !is_active {
                    delta.queue_changed |= self.deactivate_local();
                } else {
                    self.state.track = self.last_track.clone();
                    self.state.playback = self.last_status;
                    self.state.loading = self.last_status == Playback::Loading;
                    if self.last_status == Playback::Playing {
                        self.state.position_at = Some(Instant::now());
                    }
                }
                delta.state_changed = true;
            }
            WsEvent::ContextChanged { context } => {
                let next_ctx = context.as_ref().and_then(entity_to_context);
                self.apply_context(next_ctx.clone());
                if self.is_active
                    && let Some(queue) = self.queue.as_mut()
                {
                    queue.context = next_ctx;
                    delta.queue_changed = true;
                }
                delta.state_changed = true;
            }
            WsEvent::OptionsChanged { options } => {
                self.apply_options(&options);
                delta.state_changed = true;
            }
            WsEvent::QueueChanged { upcoming, .. } => {
                if !self.is_active {
                    // Ignore queue updates when another Connect device is active so
                    // ConnectBackend::queue() never serves a stale Soloist queue.
                    return delta;
                }
                let current = self.last_track.as_ref().map(|t| map::local_track(t, None));
                let next: Vec<TrackItem> = upcoming.iter().filter_map(|e| entity_to_track_item(&e.item)).collect();
                self.queue = Some(FetchedQueue {
                    current,
                    next,
                    context: self.context.clone(),
                    recommended: Vec::new(),
                });
                delta.queue_changed = true;
            }
            WsEvent::CommandResult { .. } | WsEvent::Error { .. } | WsEvent::Unknown => {}
        }
        delta
    }

    fn update_track(&mut self, next: Option<LocalTrack>) {
        let changed = self.last_track.as_ref().map(|t| t.uri.as_str()) != next.as_ref().map(|t| t.uri.as_str());
        self.last_track = next;
        if changed && self.last_track.is_some() {
            self.state.track_sequence = self.state.track_sequence.wrapping_add(1);
        }
    }

    fn apply_options(&mut self, opts: &PlaybackOptions) {
        self.state.shuffle = opts.shuffle;
        self.state.repeat = RepeatMode::from_api(&opts.repeat);
    }

    fn apply_context(&mut self, ctx: Option<PlayContext>) {
        self.state.context_uri = ctx.as_ref().and_then(|c| c.context_uri.clone());
        self.context = ctx;
    }

    fn apply_position(&mut self, pos: &Position, now_unix_ms: i64) {
        let dur = self.state.track.as_ref().map_or(0, |t| t.duration_ms);
        self.state.position_ms = adjusted_position_ms(pos, now_unix_ms, dur);
        self.state.position_at = if self.state.playback == Playback::Playing && pos.speed > 0.0 {
            Some(Instant::now())
        } else {
            None
        };
    }

    fn deactivate_local(&mut self) -> bool {
        self.state.playback = Playback::Stopped;
        self.state.loading = false;
        self.state.track = None;
        self.state.position_at = None;
        self.queue.take().is_some()
    }
}

fn parse_status(status: &str) -> Playback {
    match status {
        "playing" => Playback::Playing,
        "paused" => Playback::Paused,
        "buffering" => Playback::Loading,
        _ => Playback::Stopped,
    }
}

// ---- Managed Soloist Engine --------------------------------------------------------------------

enum SoloistAction {
    Command(crate::engine::PlayerCommand),
}

/// Running Spotify Soloist child process + WebSocket client.
pub struct SoloistEngine {
    actions: mpsc::UnboundedSender<SoloistAction>,
    device_id: Arc<Mutex<String>>,
    device_name: String,
    version: String,
    status: watch::Receiver<SoloistState>,
    queue: watch::Receiver<Option<FetchedQueue>>,
    shutting_down: Arc<AtomicBool>,
    stop: watch::Sender<bool>,
    stopped: watch::Receiver<bool>,
}

impl SoloistEngine {
    /// Start Spotify Soloist, connect to its local WebSocket API, and stream events to `notify`.
    pub async fn start(
        config: SoloistConfig,
        notify: Notify,
        connect: Arc<dyn ConnectBridge>,
    ) -> Result<Arc<Self>, SoloistStartError> {
        if let sf_auth::ProxyConfig::Invalid(ref err) = config.proxy {
            return Err(SoloistStartError::Failed(err.clone()));
        }
        if !config.binary.is_file() {
            return Err(SoloistStartError::Failed(mf_i18n::t("Spotify Soloist isn't installed yet")));
        }
        std::fs::create_dir_all(&config.data_dir).map_err(|e| SoloistStartError::Failed(e.to_string()))?;
        std::fs::create_dir_all(&config.cache_dir).map_err(|e| SoloistStartError::Failed(e.to_string()))?;

        // Provision API key over stdin before launching (never passed on CLI).
        // If no key was passed (e.g. keyring wasn't available yet), reuse Soloist's persisted key file.
        if let Some(key) = config.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
            setup_api_key(&config.binary, &config.data_dir, key).await?;
        } else if !has_stored_api_key(&config.data_dir) {
            return Err(SoloistStartError::Failed(mf_i18n::t("Enter your Spotify Soloist API key")));
        }

        // Clean stale WS discovery files before spawning.
        let _ = std::fs::remove_file(config.data_dir.join("ws.addr"));
        let _ = std::fs::remove_file(config.data_dir.join("ws.port"));

        let version = probe_version_async(&config.binary).await.unwrap_or_default();

        let log_file = config.data_dir.join("soloist.log");
        let stdout_file = std::fs::File::create(&log_file).ok();
        let stderr_file = stdout_file.as_ref().and_then(|f| f.try_clone().ok());

        let mut cmd = tokio::process::Command::new(&config.binary);
        cmd.arg("--device-name")
            .arg(&config.device_name)
            .arg("--integrator-name")
            .arg(INTEGRATOR_NAME)
            .arg("--data-dir")
            .arg(&config.data_dir)
            .arg("--cache-dir")
            .arg(&config.cache_dir)
            .arg("--initial-volume")
            .arg(volume_to_percent(config.initial_volume).to_string())
            .arg("--volume-normalization")
            .arg(if config.normalisation { "normal" } else { "off" })
            .arg("--ws")
            .arg("127.0.0.1:0");

        if config.cache_size_mb == 0 {
            cmd.arg("--cache-size").arg("0");
        } else {
            cmd.arg("--cache-size").arg(config.cache_size_mb.max(100).to_string());
        }
        if let Some(device) = config.audio_device.as_deref().filter(|d| !d.trim().is_empty()) {
            cmd.arg("--audio-device").arg(device);
        }

        apply_proxy_env(&mut cmd, &config.proxy);

        cmd.stdin(Stdio::null()).kill_on_drop(true);
        if let Some(out) = stdout_file {
            cmd.stdout(Stdio::from(out));
        } else {
            cmd.stdout(Stdio::null());
        }
        if let Some(err) = stderr_file {
            cmd.stderr(Stdio::from(err));
        } else {
            cmd.stderr(Stdio::null());
        }
        hide_console_tokio(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|e| SoloistStartError::Failed(mf_i18n::tf("Couldn't start Spotify Soloist: {0}", &[&e])))?;

        // Wait for ws.addr and ws.port to be created, watching for early exit.
        let ws_url = match wait_for_ws_endpoint(&mut child, &config.data_dir, &log_file).await {
            Ok(url) => url,
            Err(err) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(err);
            }
        };

        let raw_id = read_device_id(&config.data_dir)
            .unwrap_or_else(|| hex::encode(Sha1::digest(config.device_name.as_bytes())));
        let device_id = Arc::new(Mutex::new(raw_id.clone()));

        let (ws_stream, _) = tokio_tungstenite::connect_async(&ws_url).await.map_err(|e| {
            let _ = child.start_kill();
            SoloistStartError::Failed(mf_i18n::tf("Couldn't connect to Spotify Soloist: {0}", &[&e]))
        })?;

        let (actions_tx, actions_rx) = mpsc::unbounded_channel();
        let (status_tx, status_rx) = watch::channel(SoloistState::Starting);
        let (queue_tx, queue_rx) = watch::channel(None);
        let (stop_tx, stop_rx) = watch::channel(false);
        let (stopped_tx, stopped_rx) = watch::channel(false);
        let shutting_down = Arc::new(AtomicBool::new(false));

        let engine = Arc::new(Self {
            actions: actions_tx,
            device_id: device_id.clone(),
            device_name: config.device_name.clone(),
            version: version.clone(),
            status: status_rx,
            queue: queue_rx,
            shutting_down: shutting_down.clone(),
            stop: stop_tx,
            stopped: stopped_rx,
        });

        let task_ctx = RuntimeTask {
            child,
            actions_rx,
            stop_rx,
            stopped_tx,
            shutting_down,
            notify,
            connect,
            status_tx,
            queue_tx,
            device_id,
            raw_device_id: raw_id,
            device_name: config.device_name,
            version,
            initial_volume: config.initial_volume,
            data_dir: config.data_dir,
            log_file,
        };
        tokio::spawn(task_ctx.run(ws_stream));
        Ok(engine)
    }

    pub fn device_id(&self) -> String {
        self.device_id.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn status(&self) -> watch::Receiver<SoloistState> {
        self.status.clone()
    }

    pub fn queue(&self) -> watch::Receiver<Option<FetchedQueue>> {
        self.queue.clone()
    }

    pub fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let _ = self.stop.send(true);
    }

    /// Request shutdown and wait until the Soloist child process has exited and released `<data_dir>/.lock`.
    pub async fn wait_stopped(&self) {
        let mut rx = self.stopped.clone();
        if *rx.borrow_and_update() {
            return;
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), rx.wait_for(|done| *done)).await;
    }
}

impl Drop for SoloistEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl LocalEngine for SoloistEngine {
    fn command(&self, command: crate::engine::PlayerCommand) -> Result<(), String> {
        self.actions
            .send(SoloistAction::Command(command))
            .map_err(|_| mf_i18n::t("Spotify Soloist is not running"))
    }

    fn level(&self) -> f64 {
        0.0
    }

    fn supports_queue_edit(&self) -> bool {
        false
    }

    fn is_soloist(&self) -> bool {
        true
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ProxyEnvPlan {
    Inherit,
    Clear,
    Set { url: String, no_proxy: String },
}

fn merge_no_proxy(existing: Option<&str>) -> String {
    let mut entries: Vec<&str> = existing
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    for host in LOOPBACK_NO_PROXY {
        if !entries.iter().any(|e| e.eq_ignore_ascii_case(host)) {
            entries.push(host);
        }
    }
    entries.join(",")
}

fn proxy_env_plan(
    proxy: &sf_auth::ProxyConfig,
    has_env_proxy: bool,
    existing_no_proxy: Option<&str>,
) -> ProxyEnvPlan {
    match proxy {
        sf_auth::ProxyConfig::Off => ProxyEnvPlan::Clear,
        sf_auth::ProxyConfig::System => {
            if has_env_proxy {
                ProxyEnvPlan::Inherit
            } else if let Some(url) = proxy.proxy_url() {
                ProxyEnvPlan::Set { url: url.into(), no_proxy: merge_no_proxy(existing_no_proxy) }
            } else {
                ProxyEnvPlan::Inherit
            }
        }
        sf_auth::ProxyConfig::Http(_) | sf_auth::ProxyConfig::Socks(_) => match proxy.proxy_url() {
            Some(url) => ProxyEnvPlan::Set { url: url.into(), no_proxy: merge_no_proxy(existing_no_proxy) },
            None => ProxyEnvPlan::Clear,
        },
        sf_auth::ProxyConfig::Invalid(_) => ProxyEnvPlan::Clear,
    }
}

fn apply_proxy_env(cmd: &mut tokio::process::Command, proxy: &sf_auth::ProxyConfig) {
    let has_env_proxy = PROXY_ENV_VARS
        .iter()
        .any(|var| std::env::var_os(var).is_some_and(|val| !val.is_empty()));
    let existing_no_proxy = std::env::var("NO_PROXY")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| std::env::var("no_proxy").ok().filter(|v| !v.trim().is_empty()));
    match proxy_env_plan(proxy, has_env_proxy, existing_no_proxy.as_deref()) {
        ProxyEnvPlan::Inherit => {}
        ProxyEnvPlan::Clear => {
            for var in PROXY_ENV_VARS {
                cmd.env_remove(var);
            }
        }
        ProxyEnvPlan::Set { url, no_proxy } => {
            for var in PROXY_ENV_VARS {
                cmd.env(var, &url);
            }
            cmd.env("NO_PROXY", &no_proxy);
            cmd.env("no_proxy", &no_proxy);
        }
    }
}

async fn wait_for_ws_endpoint(
    child: &mut tokio::process::Child,
    data_dir: &Path,
    log_file: &Path,
) -> Result<String, SoloistStartError> {
    let deadline = Instant::now() + WS_READY_TIMEOUT;
    let addr_file = data_dir.join("ws.addr");
    let port_file = data_dir.join("ws.port");
    loop {
        if let Ok(Some(exit)) = child.try_wait() {
            if exit.code() == Some(EXIT_CODE_EXPIRED) {
                return Err(SoloistStartError::Expired);
            }
            return Err(SoloistStartError::Failed(format_exit_error(exit.code(), log_file)));
        }
        if let Ok(port_str) = std::fs::read_to_string(&port_file) {
            let port = port_str.trim();
            if port.parse::<u16>().is_ok_and(|p| p > 0) {
                let addr = std::fs::read_to_string(&addr_file)
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "127.0.0.1".to_owned());
                return Ok(format!("ws://{addr}:{port}"));
            }
        }
        if Instant::now() >= deadline {
            return Err(SoloistStartError::Failed(mf_i18n::t("Spotify Soloist didn't start in time")));
        }
        tokio::time::sleep(WS_POLL_INTERVAL).await;
    }
}

fn read_log_tail(path: &Path, max_bytes: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn format_exit_error(code: Option<i32>, log_file: &Path) -> String {
    if code == Some(EXIT_CODE_EXPIRED) {
        return mf_i18n::t("This Spotify Soloist build has expired. Download the latest build to continue");
    }
    let hint = read_log_tail(log_file, 64 * 1024)
        .and_then(|text| {
            text.lines()
                .rev()
                .map(str::trim)
                .find(|l| !l.is_empty() && (l.to_lowercase().contains("error") || l.to_lowercase().contains("api key") || l.to_lowercase().contains("failed")))
                .map(str::to_owned)
        })
        .unwrap_or_default();
    if !hint.is_empty() {
        return mf_i18n::tf("Spotify Soloist stopped: {0}", &[&hint]);
    }
    match code {
        Some(c) => mf_i18n::tf("Spotify Soloist exited with code {0}", &[&c]),
        None => mf_i18n::t("Spotify Soloist stopped unexpectedly"),
    }
}

struct StoppedGuard(watch::Sender<bool>);

impl Drop for StoppedGuard {
    fn drop(&mut self) {
        let _ = self.0.send(true);
    }
}

type WsStream = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct RuntimeTask {
    child: tokio::process::Child,
    actions_rx: mpsc::UnboundedReceiver<SoloistAction>,
    stop_rx: watch::Receiver<bool>,
    stopped_tx: watch::Sender<bool>,
    shutting_down: Arc<AtomicBool>,
    notify: Notify,
    connect: Arc<dyn ConnectBridge>,
    status_tx: watch::Sender<SoloistState>,
    queue_tx: watch::Sender<Option<FetchedQueue>>,
    device_id: Arc<Mutex<String>>,
    raw_device_id: String,
    device_name: String,
    version: String,
    initial_volume: u16,
    data_dir: PathBuf,
    log_file: PathBuf,
}

impl RuntimeTask {
    async fn run(mut self, ws_stream: WsStream) {
        let _stopped = StoppedGuard(self.stopped_tx.clone());
        let (mut ws_sink, mut ws_read) = ws_stream.split();
        let (ws_out_tx, mut ws_out_rx) = mpsc::unbounded_channel::<Value>();
        let load_gen = Arc::new(AtomicU64::new(0));
        let mut reducer = SoloistReducer::new(self.device_name.clone(), self.initial_volume);
        let mut cluster_resolved = false;
        let mut last_sent_volume: Option<u8> = None;

        // Ask for auth_state immediately.
        let _ = ws_out_tx.send(json!({ "type": "command", "command": "get_auth_state" }));

        loop {
            tokio::select! {
                _ = self.stop_rx.changed() => {
                    if *self.stop_rx.borrow() {
                        break;
                    }
                }
                outgoing = ws_out_rx.recv() => {
                    let Some(frame) = outgoing else {
                        break;
                    };
                    if let Err(err) = send_json(&mut ws_sink, &frame).await {
                        if !self.shutting_down.load(Ordering::SeqCst) {
                            tracing::warn!("Soloist WebSocket write failed: {err}");
                            let _ = self.status_tx.send(SoloistState::Failed(mf_i18n::t("Lost connection to Spotify Soloist")));
                            (self.notify)(EngineEvent::SessionEnded);
                        }
                        break;
                    }
                }
                exit = self.child.wait() => {
                    if !self.shutting_down.load(Ordering::SeqCst) {
                        let code = exit.ok().and_then(|s| s.code());
                        let state = if code == Some(EXIT_CODE_EXPIRED) {
                            SoloistState::Expired
                        } else {
                            SoloistState::Failed(format_exit_error(code, &self.log_file))
                        };
                        let _ = self.status_tx.send(state);
                        (self.notify)(EngineEvent::SessionEnded);
                    }
                    return;
                }
                msg = ws_read.next() => {
                    let frame = match msg {
                        Some(Ok(frame)) if !matches!(frame, WsMessage::Close(_)) => frame,
                        _ => {
                            if !self.shutting_down.load(Ordering::SeqCst) {
                                tracing::warn!("Soloist WebSocket disconnected");
                                let _ = self.status_tx.send(SoloistState::Failed(mf_i18n::t("Lost connection to Spotify Soloist")));
                                (self.notify)(EngineEvent::SessionEnded);
                            }
                            break;
                        }
                    };
                    let WsMessage::Text(text) = frame else {
                        continue;
                    };
                    let event: WsEvent = match serde_json::from_str(&text) {
                        Ok(ev) => ev,
                        Err(err) => {
                            tracing::debug!("ignoring unparsed Soloist WS frame: {err}");
                            continue;
                        }
                    };
                    if let WsEvent::Error { ref message } = event {
                        tracing::debug!("Soloist WS error: {message}");
                    }
                    let was_logged_in = reducer.logged_in;
                    let delta = reducer.apply(event, unix_now_ms());

                    if delta.auth_changed || (!was_logged_in && reducer.logged_in) {
                        if let Some(fresh_raw) = read_device_id(&self.data_dir) {
                            self.raw_device_id = fresh_raw;
                        }
                        if reducer.logged_in {
                            let id = self.device_id.lock().unwrap_or_else(|p| p.into_inner()).clone();
                            let _ = self.status_tx.send(SoloistState::Ready {
                                device_id: id,
                                version: self.version.clone(),
                            });
                            let _ = ws_out_tx.send(json!({ "type": "command", "command": "get_state" }));
                            let _ = ws_out_tx.send(json!({ "type": "command", "command": "get_queue", "limit": QUEUE_LIMIT }));
                            if !cluster_resolved {
                                cluster_resolved = true;
                                self.spawn_device_id_resolution();
                            }
                        } else {
                            let _ = self.status_tx.send(SoloistState::AwaitingPairing {
                                device_name: reducer.device_name.clone(),
                            });
                        }
                    } else if matches!(*self.status_tx.borrow(), SoloistState::Starting) && !reducer.logged_in {
                        let _ = self.status_tx.send(SoloistState::AwaitingPairing {
                            device_name: reducer.device_name.clone(),
                        });
                    }

                    if delta.queue_changed {
                        let _ = self.queue_tx.send(reducer.queue.clone());
                        self.connect.on_queue_changed();
                    }
                    if delta.state_changed {
                        (self.notify)(EngineEvent::State(reducer.state.clone()));
                    }
                }
                action = self.actions_rx.recv() => {
                    let Some(SoloistAction::Command(command)) = action else {
                        break;
                    };
                    self.dispatch_command(&ws_out_tx, &load_gen, &reducer, &mut last_sent_volume, command);
                }
            }
        }

        // Graceful shutdown: close WebSocket, terminate Soloist cleanly so no zombie process remains.
        let _ = ws_sink.close().await;
        terminate_child(&mut self.child).await;
    }

    fn spawn_device_id_resolution(&self) {
        let connect = self.connect.clone();
        let device_id = self.device_id.clone();
        let status_tx = self.status_tx.clone();
        let raw = self.raw_device_id.clone();
        let name = self.device_name.clone();
        let version = self.version.clone();
        tokio::spawn(async move {
            // Soloist may take a couple of seconds to appear in the Spotify Connect cluster after login.
            for delay in [Duration::from_secs(1), Duration::from_secs(3), Duration::from_secs(6)] {
                tokio::time::sleep(delay).await;
                if let Some(resolved) = connect.resolve_device_id(raw.clone(), name.clone()).await {
                    let changed = {
                        let mut guard = device_id.lock().unwrap_or_else(|p| p.into_inner());
                        if *guard != resolved {
                            *guard = resolved.clone();
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        connect.on_device_id(resolved.clone());
                        if matches!(*status_tx.borrow(), SoloistState::Ready { .. }) {
                            let _ = status_tx.send(SoloistState::Ready {
                                device_id: resolved,
                                version: version.clone(),
                            });
                        }
                    }
                    return;
                }
            }
        });
    }

    fn dispatch_command(
        &self,
        ws_out_tx: &mpsc::UnboundedSender<Value>,
        load_gen: &Arc<AtomicU64>,
        reducer: &SoloistReducer,
        last_sent_volume: &mut Option<u8>,
        command: crate::engine::PlayerCommand,
    ) {
        use crate::engine::PlayerCommand;
        match command {
            PlayerCommand::Toggle => {
                let cmd = if reducer.state.playback == Playback::Playing { "pause" } else { "play" };
                let _ = ws_out_tx.send(json!({ "type": "command", "command": cmd }));
            }
            PlayerCommand::Next => {
                let _ = ws_out_tx.send(json!({ "type": "command", "command": "skip_next" }));
            }
            PlayerCommand::Previous => {
                let _ = ws_out_tx.send(json!({ "type": "command", "command": "skip_prev" }));
            }
            PlayerCommand::Seek(position_ms) => {
                let _ = ws_out_tx.send(json!({ "type": "command", "command": "seek", "position_ms": position_ms }));
            }
            PlayerCommand::Volume(volume) => {
                let percent = volume_to_percent(volume);
                *last_sent_volume = Some(percent);
                let _ = ws_out_tx.send(json!({ "type": "command", "command": "set_volume", "volume": percent }));
            }
            PlayerCommand::VolumePreview(volume) => {
                let percent = volume_to_percent(volume);
                if *last_sent_volume != Some(percent) {
                    *last_sent_volume = Some(percent);
                    let _ = ws_out_tx.send(json!({ "type": "command", "command": "set_volume", "volume": percent }));
                }
            }
            PlayerCommand::Shuffle(enabled) => {
                let _ = ws_out_tx.send(json!({ "type": "command", "command": "set_shuffle", "enabled": enabled }));
            }
            PlayerCommand::Repeat(mode) => {
                for frame in ws_commands_for_repeat(mode) {
                    let _ = ws_out_tx.send(frame);
                }
            }
            PlayerCommand::AddToQueue(uri) => {
                let _ = ws_out_tx.send(json!({ "type": "command", "command": "add_to_queue", "uri": uri }));
            }
            PlayerCommand::Transfer => {
                let _ = ws_out_tx.send(json!({ "type": "command", "command": "activate" }));
                let connect = self.connect.clone();
                let id = self.device_id.lock().unwrap_or_else(|p| p.into_inner()).clone();
                let raw = self.raw_device_id.clone();
                let name = self.device_name.clone();
                tokio::spawn(async move {
                    let target = connect.resolve_device_id(raw, name).await.unwrap_or(id);
                    let _ = connect.transfer_to_device(target, true).await;
                });
            }
            PlayerCommand::Load(spec) => {
                if let Some(repeat) = spec.repeat {
                    for frame in ws_commands_for_repeat(repeat) {
                        let _ = ws_out_tx.send(frame);
                    }
                }
                self.dispatch_load(ws_out_tx, load_gen, spec);
            }
            PlayerCommand::ClearQueue | PlayerCommand::Preload(_) => {}
        }
    }

    fn dispatch_load(
        &self,
        ws_out_tx: &mpsc::UnboundedSender<Value>,
        load_gen: &Arc<AtomicU64>,
        spec: LoadSpec,
    ) {
        let my_gen = load_gen.fetch_add(1, Ordering::SeqCst) + 1;

        let fallback_uri = spec
            .offset_uri
            .clone()
            .or_else(|| spec.offset_index.and_then(|i| spec.uris.get(i as usize).cloned()))
            .or_else(|| spec.context_uri.clone())
            .or_else(|| spec.uris.first().cloned());

        let simple_uri_start = spec.context_uri.is_some()
            && spec.offset_uri.is_none()
            && spec.offset_index.is_none()
            && spec.uris.is_empty()
            && spec.position_ms == 0
            && spec.shuffle.is_none()
            && !spec.autoplay
            && spec.play;

        // Ensure Soloist is active first.
        let _ = ws_out_tx.send(json!({ "type": "command", "command": "activate" }));

        if simple_uri_start
            && let Some(uri) = spec.context_uri.as_deref()
        {
            // Strip Smart Shuffle query lens if present: Soloist expects clean Spotify URIs.
            let clean = uri.split('?').next().unwrap_or(uri);
            let _ = ws_out_tx.send(json!({ "type": "command", "command": "play", "uri": clean }));
            return;
        }

        // Rich load (playlist/album with offset, track list, start position, shuffle):
        // route asynchronously through Spotify Connect so slow network calls never block
        // WS event processing, transport controls, or shutdown.
        let request = load_spec_to_play_request(&spec);
        let shuffle = spec.shuffle.unwrap_or(false);
        let connect = self.connect.clone();
        let device_id = self.device_id.clone();
        let current_id = device_id.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let raw = self.raw_device_id.clone();
        let name = self.device_name.clone();
        let ws_out = ws_out_tx.clone();
        let gen_ref = load_gen.clone();

        tokio::spawn(async move {
            let target = match connect.resolve_device_id(raw, name).await {
                Some(resolved) => {
                    let changed = {
                        let mut guard = device_id.lock().unwrap_or_else(|p| p.into_inner());
                        if *guard != resolved {
                            *guard = resolved.clone();
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        connect.on_device_id(resolved.clone());
                    }
                    resolved
                }
                None => current_id,
            };
            if gen_ref.load(Ordering::SeqCst) != my_gen {
                return;
            }
            match connect.play_on_device(target, request, shuffle).await {
                Ok(()) => {
                    if !spec.play && gen_ref.load(Ordering::SeqCst) == my_gen {
                        let _ = ws_out.send(json!({ "type": "command", "command": "pause" }));
                    }
                }
                Err(err) => {
                    if gen_ref.load(Ordering::SeqCst) != my_gen {
                        return;
                    }
                    tracing::debug!("Connect load to Soloist failed ({err}); falling back to WS play");
                    if let Some(uri) = fallback_uri {
                        let clean = uri.split('?').next().unwrap_or(&uri);
                        let _ = ws_out.send(json!({ "type": "command", "command": "play", "uri": clean }));
                        if spec.position_ms > 0 {
                            let _ = ws_out.send(
                                json!({ "type": "command", "command": "seek", "position_ms": spec.position_ms }),
                            );
                        }
                        if !spec.play {
                            let _ = ws_out.send(json!({ "type": "command", "command": "pause" }));
                        }
                    }
                }
            }
        });
    }
}

pub fn load_spec_to_play_request(spec: &LoadSpec) -> PlayRequest {
    let context_uri = spec
        .context_uri
        .as_deref()
        .map(|u| u.split('?').next().unwrap_or(u).to_owned())
        .filter(|u| !u.is_empty());
    PlayRequest {
        context_uri,
        uris: spec.uris.clone(),
        offset_uri: spec.offset_uri.clone(),
        offset_position: spec.offset_index,
        position_ms: spec.position_ms,
    }
}

async fn send_json(
    sink: &mut futures::stream::SplitSink<WsStream, WsMessage>,
    value: &Value,
) -> Result<(), String> {
    sink.send(WsMessage::Text(value.to_string().into()))
        .await
        .map_err(|e| e.to_string())
}

async fn terminate_child(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // Send SIGTERM first so Soloist removes ws.addr/ws.port and flushes state cleanly.
        let _ = tokio::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        if tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_ok() {
            return;
        }
    }
    let _ = child.kill().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_download_urls_cover_supported_desktop_targets() {
        assert_eq!(
            download_url_for("linux", "x86_64"),
            Some("https://soloist-builds.spotifycdn.com/soloist_release_x86_64.tar.gz")
        );
        assert_eq!(
            download_url_for("linux", "aarch64"),
            Some("https://soloist-builds.spotifycdn.com/soloist_release_arm64.tar.gz")
        );
        assert_eq!(
            download_url_for("macos", "aarch64"),
            Some("https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz")
        );
        assert_eq!(
            download_url_for("windows", "x86_64"),
            Some("https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip")
        );
        assert_eq!(download_url_for("android", "aarch64"), None);
    }

    #[test]
    fn version_line_extracts_semantic_version() {
        assert_eq!(
            parse_version_line("soloist 2.1.1.16 build 1798221707 (20261225) (gf827bc67b2) (linux/x86_64)\n"),
            Some("2.1.1.16".into())
        );
        assert_eq!(parse_version_line(""), None);
    }

    #[test]
    fn audio_quality_maps_lossless_and_vorbis_tiers() {
        assert_eq!(
            audio_quality_label(&AudioQuality { tier: "lossless".into(), source_bit_depth: Some(24) }).as_deref(),
            Some("FLAC 24-bit")
        );
        assert_eq!(
            audio_quality_label(&AudioQuality { tier: "lossless".into(), source_bit_depth: Some(16) }).as_deref(),
            Some("FLAC 16-bit")
        );
        assert_eq!(
            audio_quality_label(&AudioQuality { tier: "lossless".into(), source_bit_depth: None }).as_deref(),
            Some("FLAC")
        );
        assert_eq!(
            audio_quality_label(&AudioQuality { tier: "very_high".into(), source_bit_depth: None }).as_deref(),
            Some("OGG 320")
        );
        assert_eq!(
            audio_quality_label(&AudioQuality { tier: "high".into(), source_bit_depth: None }).as_deref(),
            Some("OGG 160")
        );
        assert_eq!(
            audio_quality_label(&AudioQuality { tier: "unknown".into(), source_bit_depth: None }),
            None
        );
    }

    #[test]
    fn repeat_commands_follow_official_ws_protocol_order() {
        assert_eq!(
            ws_commands_for_repeat(RepeatMode::Off),
            vec![
                json!({ "type": "command", "command": "set_repeat_track", "enabled": false }),
                json!({ "type": "command", "command": "set_repeat_context", "enabled": false }),
            ]
        );
        assert_eq!(
            ws_commands_for_repeat(RepeatMode::Context),
            vec![
                json!({ "type": "command", "command": "set_repeat_track", "enabled": false }),
                json!({ "type": "command", "command": "set_repeat_context", "enabled": true }),
            ]
        );
        assert_eq!(
            ws_commands_for_repeat(RepeatMode::Track),
            vec![
                json!({ "type": "command", "command": "set_repeat_context", "enabled": false }),
                json!({ "type": "command", "command": "set_repeat_track", "enabled": true }),
            ]
        );
    }

    #[test]
    fn reducer_parses_official_playback_state_and_queue_events() {
        let mut r = SoloistReducer::new("Materialfy".into(), 32768);

        let auth: WsEvent = serde_json::from_str(
            r#"{"type":"auth_state","logged_in":true,"is_active":true,"device_name":"Materialfy · PC"}"#,
        )
        .unwrap();
        let d = r.apply(auth, 1_747_654_322_000);
        assert!(d.auth_changed && r.logged_in && r.is_active && r.state.connected);

        let snap: WsEvent = serde_json::from_str(
            r#"{
              "type": "playback_state",
              "status": "playing",
              "audio_quality": { "tier": "lossless", "source_bit_depth": 24 },
              "item": {
                "uri": "spotify:track:2JRo0gjbX4GrCqBYdRohoo",
                "entity_type": "track",
                "decorations": {
                  "identity": { "name": "My Song" },
                  "visual_identity": {
                    "cover": [
                      { "url": "https://i.scdn.co/small", "size": "small" },
                      { "url": "https://i.scdn.co/large", "size": "large" }
                    ]
                  },
                  "parent": {
                    "entity": {
                      "uri": "spotify:album:4aawyAB9vmqN3uQ7FjRGTy",
                      "entity_type": "album",
                      "decorations": { "identity": { "name": "Album Name" } }
                    }
                  },
                  "creators": [
                    {
                      "entity": {
                        "uri": "spotify:artist:123",
                        "entity_type": "artist",
                        "decorations": { "identity": { "name": "Artist Name" } }
                      }
                    }
                  ],
                  "playback": { "duration_ms": 210000, "content_ratings": ["explicit"] }
                }
              },
              "context": {
                "uri": "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M",
                "entity_type": "playlist",
                "decorations": { "identity": { "name": "Today's Top Hits" } }
              },
              "position": { "position_ms": 45000, "timestamp_ms": 1747654321000, "speed": 1.0 },
              "volume": 65,
              "is_active": true,
              "options": { "shuffle": true, "repeat": "context", "playback_speed": 1.0 }
            }"#,
        )
        .unwrap();
        r.apply(snap, 1_747_654_322_000);
        assert_eq!(r.state.playback, Playback::Playing);
        assert_eq!(r.state.codec.as_deref(), Some("FLAC 24-bit"));
        // 45_000 + 1_000 ms elapsed since timestamp_ms
        assert_eq!(r.state.position_ms, 46_000);
        assert_eq!(r.state.repeat, RepeatMode::Context);
        assert!(r.state.shuffle);
        assert_eq!(r.state.context_uri.as_deref(), Some("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M"));
        let track = r.state.track.as_ref().unwrap();
        assert_eq!(track.title, "My Song");
        assert_eq!(track.album, "Album Name");
        assert_eq!(track.artist_names(), "Artist Name");
        assert_eq!(track.art_url.as_deref(), Some("https://i.scdn.co/large"));
        assert_eq!(track.duration_ms, 210_000);

        let queue_ev: WsEvent = serde_json::from_str(
            r#"{
              "type": "queue_changed",
              "previous": [],
              "upcoming": [
                {
                  "uid": "u1",
                  "source": "queue",
                  "item": {
                    "uri": "spotify:track:next1",
                    "entity_type": "track",
                    "decorations": { "identity": { "name": "Next Song" } }
                  }
                }
              ]
            }"#,
        )
        .unwrap();
        let dq = r.apply(queue_ev, 1_747_654_322_000);
        assert!(dq.queue_changed);
        let q = r.queue.as_ref().unwrap();
        assert_eq!(q.next.len(), 1);
        assert_eq!(q.next[0].title, "Next Song");
        assert_eq!(q.context.as_ref().map(|c| c.title.as_str()), Some("Today's Top Hits"));

        // Deactivation hides local playback and clears local queue so remote devices take over cleanly.
        let deact: WsEvent = serde_json::from_str(
            r#"{"type":"device_changed","is_active":false,"device_name":"Materialfy · PC"}"#,
        )
        .unwrap();
        let dd = r.apply(deact, 1_747_654_323_000);
        assert!(dd.queue_changed);
        assert!(r.queue.is_none());
        assert!(!r.state.is_active());
        assert_eq!(r.state.playback, Playback::Stopped);
        assert!(r.state.track.is_none());
    }

    #[test]
    fn candidate_connect_ids_include_raw_nodash_and_sha1() {
        let ids = candidate_connect_ids("de927043-7dee-4368-9e20-7baaea28d887");
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], "de927043-7dee-4368-9e20-7baaea28d887");
        assert_eq!(ids[1], "de9270437dee43689e207baaea28d887");
        assert_eq!(ids[2].len(), 40);
    }

    #[tokio::test]
    async fn loopback_ws_protocol_streams_events_and_commands() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let (mut tx, mut rx) = ws.split();

            // Client immediately queries auth_state, state, queue; verify we receive them and reply.
            let mut received = Vec::new();
            while let Some(Ok(WsMessage::Text(text))) = rx.next().await {
                let v: Value = serde_json::from_str(&text).unwrap();
                let cmd = v["command"].as_str().unwrap_or("").to_owned();
                received.push(cmd.clone());
                if cmd == "get_auth_state" {
                    tx.send(WsMessage::Text(
                        r#"{"type":"auth_state","logged_in":true,"is_active":true,"device_name":"Test PC"}"#.into(),
                    ))
                    .await
                    .unwrap();
                } else if cmd == "set_volume" {
                    assert_eq!(v["volume"].as_u64(), Some(75));
                    tx.send(WsMessage::Text(
                        r#"{"type":"volume_changed","volume":75}"#.into(),
                    ))
                    .await
                    .unwrap();
                    break;
                }
            }
            received
        });

        let (stream, _) = tokio_tungstenite::connect_async(format!("ws://{addr}")).await.unwrap();
        let (mut sink, mut source) = stream.split();
        send_json(&mut sink, &json!({ "type": "command", "command": "get_auth_state" })).await.unwrap();
        send_json(&mut sink, &json!({ "type": "command", "command": "set_volume", "volume": 75 })).await.unwrap();

        let mut reducer = SoloistReducer::new("Test PC".into(), 32768);
        for _ in 0..2 {
            let WsMessage::Text(raw) = source.next().await.unwrap().unwrap() else {
                panic!("expected text frame");
            };
            let ev: WsEvent = serde_json::from_str(&raw).unwrap();
            reducer.apply(ev, 1_750_000_000_000);
        }

        assert!(reducer.logged_in && reducer.is_active);
        assert_eq!(reducer.state.volume, percent_to_u16(75));
        let received = server.await.unwrap();
        assert_eq!(received, vec!["get_auth_state", "set_volume"]);
    }

    #[test]
    fn reducer_clears_context_ignores_inactive_queue_and_syncs_clock() {
        let mut r = SoloistReducer::new("Materialfy".into(), 32768);
        r.apply(
            WsEvent::AuthState { logged_in: true, is_active: false, device_name: "Materialfy".into() },
            1_000,
        );
        // Queue update while inactive must be ignored so remote queues aren't shadowed.
        let dq = r.apply(
            WsEvent::QueueChanged {
                previous: Vec::new(),
                upcoming: vec![QueueEntry {
                    uid: "u1".into(),
                    source: "queue".into(),
                    item: Entity {
                        uri: "spotify:track:stale".into(),
                        entity_type: "track".into(),
                        decorations: Decorations { identity: Some(Identity { name: "Stale".into() }), ..Default::default() },
                    },
                }],
            },
            1_000,
        );
        assert!(!dq.queue_changed);
        assert!(r.queue.is_none());

        // Active playback without position starts the wall clock.
        r.apply(
            WsEvent::PlaybackState {
                status: "playing".into(),
                audio_quality: None,
                item: Some(Entity {
                    uri: "spotify:track:t1".into(),
                    entity_type: "track".into(),
                    decorations: Decorations { identity: Some(Identity { name: "T1".into() }), ..Default::default() },
                }),
                context: Some(Entity {
                    uri: "spotify:playlist:p1".into(),
                    entity_type: "playlist".into(),
                    decorations: Decorations { identity: Some(Identity { name: "P1".into() }), ..Default::default() },
                }),
                position: None,
                volume: Some(50),
                is_active: true,
                options: None,
            },
            2_000,
        );
        assert!(r.state.position_at.is_some());
        assert_eq!(r.state.context_uri.as_deref(), Some("spotify:playlist:p1"));

        // Queue updates while active populate queue with context, and ContextChanged keeps it synced.
        let dq = r.apply(WsEvent::QueueChanged { previous: Vec::new(), upcoming: Vec::new() }, 2_100);
        assert!(dq.queue_changed);
        assert_eq!(r.queue.as_ref().and_then(|q| q.context.as_ref()).map(|c| c.title.as_str()), Some("P1"));
        let dc = r.apply(
            WsEvent::ContextChanged {
                context: Some(Entity {
                    uri: "spotify:album:a1".into(),
                    entity_type: "album".into(),
                    decorations: Decorations { identity: Some(Identity { name: "A1".into() }), ..Default::default() },
                }),
            },
            2_200,
        );
        assert!(dc.queue_changed);
        assert_eq!(r.queue.as_ref().and_then(|q| q.context.as_ref()).map(|c| c.title.as_str()), Some("A1"));

        // PlaybackState with context: None clears stale context.
        r.apply(
            WsEvent::PlaybackState {
                status: "paused".into(),
                audio_quality: None,
                item: None,
                context: None,
                position: None,
                volume: None,
                is_active: true,
                options: None,
            },
            2_300,
        );
        assert!(r.context.is_none());
        assert!(r.state.context_uri.is_none());
    }

    #[test]
    fn format_exit_error_reads_tail_and_handles_expiry() {
        assert!(format_exit_error(Some(EXIT_CODE_EXPIRED), Path::new("/nonexistent")).to_lowercase().contains("expired"));
        let dir = std::env::temp_dir().join(format!("mf-soloist-log-tail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("soloist.log");
        let mut content = "2026-01-01 Error: old error before filler\n".to_owned();
        content.push_str(&"2026-01-01 info: ok\n".repeat(4_000));
        content.push_str("2026-01-01 Error: latest failure\n");
        std::fs::write(&log, content).unwrap();
        let msg = format_exit_error(Some(1), &log);
        assert!(msg.contains("latest failure"), "got: {msg}");
        assert!(!msg.contains("old error"), "should only inspect log tail: {msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct SlowFailConnect {
        calls: Arc<Mutex<Vec<String>>>,
        started: Arc<tokio::sync::Notify>,
    }

    impl ConnectBridge for SlowFailConnect {
        fn resolve_device_id(&self, _raw: String, _name: String) -> BoxFuture<Option<String>> {
            let calls = self.calls.clone();
            let started = self.started.clone();
            Box::pin(async move {
                calls.lock().unwrap().push("resolve".into());
                started.notify_one();
                tokio::time::sleep(Duration::from_millis(120)).await;
                Some("dev-1".into())
            })
        }

        fn play_on_device(&self, _device_id: String, req: PlayRequest, _shuffle: bool) -> BoxFuture<Result<(), String>> {
            let calls = self.calls.clone();
            let uri = req.offset_uri.unwrap_or_default();
            Box::pin(async move {
                calls.lock().unwrap().push(format!("play:{uri}"));
                if uri.contains("slow-fail") {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    return Err("boom".into());
                }
                Ok(())
            })
        }

        fn transfer_to_device(&self, _device_id: String, _play: bool) -> BoxFuture<Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn on_device_id(&self, _device_id: String) {}
        fn on_queue_changed(&self) {}
    }

    #[tokio::test]
    async fn runtime_task_load_is_nonblocking_and_cancels_stale_fallback() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let (_tx, mut rx) = ws.split();
            let mut cmds = Vec::new();
            while let Some(Ok(frame)) = rx.next().await {
                if let WsMessage::Text(text) = frame {
                    let v: Value = serde_json::from_str(&text).unwrap();
                    let cmd = v["command"].as_str().unwrap_or("").to_owned();
                    let uri = v["uri"].as_str().unwrap_or("").to_owned();
                    cmds.push(if uri.is_empty() { cmd } else { format!("{cmd}:{uri}") });
                } else if matches!(frame, WsMessage::Close(_)) {
                    break;
                }
            }
            cmds
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{addr}")).await.unwrap();
        let child = tokio::process::Command::new("sleep").arg("30").spawn().unwrap();
        let (actions_tx, actions_rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = watch::channel(false);
        let (stopped_tx, mut stopped_rx) = watch::channel(false);
        let (status_tx, _status_rx) = watch::channel(SoloistState::Starting);
        let (queue_tx, _queue_rx) = watch::channel(None);
        let shutting_down = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(tokio::sync::Notify::new());
        let connect: Arc<dyn ConnectBridge> = Arc::new(SlowFailConnect {
            calls: calls.clone(),
            started: started.clone(),
        });

        let task = RuntimeTask {
            child,
            actions_rx,
            stop_rx,
            stopped_tx,
            shutting_down: shutting_down.clone(),
            notify: Arc::new(|_| {}),
            connect,
            status_tx,
            queue_tx,
            device_id: Arc::new(Mutex::new("raw".into())),
            raw_device_id: "raw".into(),
            device_name: "Test".into(),
            version: "1".into(),
            initial_volume: 32768,
            data_dir: std::env::temp_dir(),
            log_file: std::env::temp_dir().join("unused.log"),
        };
        tokio::spawn(task.run(ws_stream));

        // 1. Trigger slow-failing load A.
        actions_tx
            .send(SoloistAction::Command(crate::engine::PlayerCommand::Load(LoadSpec {
                context_uri: Some("spotify:playlist:p".into()),
                offset_uri: Some("spotify:track:slow-fail".into()),
                play: true,
                ..LoadSpec::default()
            })))
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), started.notified()).await.unwrap();

        // 2. While load A is blocked in Connect, send Volume + load B immediately.
        actions_tx.send(SoloistAction::Command(crate::engine::PlayerCommand::Volume(65535))).unwrap();
        actions_tx
            .send(SoloistAction::Command(crate::engine::PlayerCommand::Load(LoadSpec {
                context_uri: Some("spotify:playlist:p".into()),
                offset_uri: Some("spotify:track:winner".into()),
                play: true,
                ..LoadSpec::default()
            })))
            .unwrap();

        // Wait long enough for A's slow failure to finish if it weren't cancelled.
        tokio::time::sleep(Duration::from_millis(550)).await;

        // 3. Shut down cleanly and confirm stopped_rx signals completion.
        shutting_down.store(true, Ordering::SeqCst);
        let _ = stop_tx.send(true);
        tokio::time::timeout(Duration::from_secs(5), stopped_rx.wait_for(|d| *d)).await.unwrap().unwrap();

        let cmds = server.await.unwrap();
        assert!(cmds.iter().any(|c| c == "set_volume"), "volume must not be blocked by load: {cmds:?}");
        assert!(
            !cmds.iter().any(|c| c == "play:spotify:track:slow-fail"),
            "stale failed load must not emit fallback WS play: {cmds:?}"
        );
    }

    #[tokio::test]
    async fn runtime_task_exits_on_ws_close_frame_and_signals_stopped() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let (mut tx, mut rx) = ws.split();
            let _ = rx.next().await;
            let _ = tx.send(WsMessage::Close(None)).await;
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{addr}")).await.unwrap();
        let child = tokio::process::Command::new("sleep").arg("30").spawn().unwrap();
        let (_actions_tx, actions_rx) = mpsc::unbounded_channel();
        let (_stop_tx, stop_rx) = watch::channel(false);
        let (stopped_tx, mut stopped_rx) = watch::channel(false);
        let (status_tx, status_rx) = watch::channel(SoloistState::Starting);
        let (queue_tx, _queue_rx) = watch::channel(None);
        let ended = Arc::new(AtomicBool::new(false));
        let ended_flag = ended.clone();
        let connect: Arc<dyn ConnectBridge> = Arc::new(SlowFailConnect {
            calls: Arc::new(Mutex::new(Vec::new())),
            started: Arc::new(tokio::sync::Notify::new()),
        });

        let task = RuntimeTask {
            child,
            actions_rx,
            stop_rx,
            stopped_tx,
            shutting_down: Arc::new(AtomicBool::new(false)),
            notify: Arc::new(move |ev| {
                if matches!(ev, EngineEvent::SessionEnded) {
                    ended_flag.store(true, Ordering::SeqCst);
                }
            }),
            connect,
            status_tx,
            queue_tx,
            device_id: Arc::new(Mutex::new("raw".into())),
            raw_device_id: "raw".into(),
            device_name: "Test".into(),
            version: "1".into(),
            initial_volume: 32768,
            data_dir: std::env::temp_dir(),
            log_file: std::env::temp_dir().join("unused.log"),
        };
        tokio::spawn(task.run(ws_stream));
        tokio::time::timeout(Duration::from_secs(5), stopped_rx.wait_for(|d| *d)).await.unwrap().unwrap();
        assert!(ended.load(Ordering::SeqCst));
        assert_eq!(status_rx.borrow().as_str(), "error");
    }

    #[test]
    fn proxy_env_plan_handles_off_system_http_and_socks() {
        assert_eq!(proxy_env_plan(&sf_auth::ProxyConfig::Off, true, None), ProxyEnvPlan::Clear);
        assert_eq!(proxy_env_plan(&sf_auth::ProxyConfig::System, true, None), ProxyEnvPlan::Inherit);

        let http = sf_auth::ProxyConfig::from_parts(sf_auth::ProxyMode::Http, "127.0.0.1", "8080", "alice", "s3cr3t").unwrap();
        assert_eq!(
            proxy_env_plan(&http, false, Some("corp.local, localhost")),
            ProxyEnvPlan::Set {
                url: "http://alice:s3cr3t@127.0.0.1:8080/".into(),
                no_proxy: "corp.local,localhost,127.0.0.1,::1".into(),
            }
        );

        let socks = sf_auth::ProxyConfig::from_parts(sf_auth::ProxyMode::Socks, "127.0.0.1", "1080", "", "").unwrap();
        assert_eq!(
            proxy_env_plan(&socks, false, None),
            ProxyEnvPlan::Set {
                url: "socks5h://127.0.0.1:1080".into(),
                no_proxy: "127.0.0.1,localhost,::1".into(),
            }
        );
    }

    #[test]
    fn soloist_start_error_maps_expired_without_string_matching() {
        assert_eq!(SoloistStartError::Expired.into_state(), SoloistState::Expired);
        assert_eq!(
            SoloistStartError::Failed("custom".into()).into_state(),
            SoloistState::Failed("custom".into())
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_version_times_out_on_hanging_binary() {
        let sleep_bin = Path::new("/bin/sleep");
        let bin = if sleep_bin.is_file() { sleep_bin } else { Path::new("/usr/bin/sleep") };
        if !bin.is_file() {
            return;
        }
        // Create a tiny executable script that sleeps forever on `--version`.
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mf-soloist-hang-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-soloist");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let started = Instant::now();
        let res = probe_version_with_timeout(&script, Duration::from_millis(150)).await;
        assert_eq!(res, None);
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn start_returns_typed_expired_error_on_exit_code_10() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mf-soloist-expired-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data/credentials")).unwrap();
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        std::fs::write(dir.join("data/credentials/api_key"), "dummy").unwrap();
        let script = dir.join("fake-soloist");
        std::fs::write(&script, "#!/bin/sh\nexit 10\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cfg = SoloistConfig {
            binary: script,
            data_dir: dir.join("data"),
            cache_dir: dir.join("cache"),
            cache_size_mb: 100,
            device_name: "Test".into(),
            audio_device: None,
            normalisation: false,
            initial_volume: 32768,
            api_key: None,
            proxy: sf_auth::ProxyConfig::Off,
        };
        let connect: Arc<dyn ConnectBridge> = Arc::new(SlowFailConnect {
            calls: Arc::new(Mutex::new(Vec::new())),
            started: Arc::new(tokio::sync::Notify::new()),
        });
        let err = match SoloistEngine::start(cfg, Arc::new(|_| {}), connect).await {
            Ok(_) => panic!("expected expired error"),
            Err(err) => err,
        };
        assert_eq!(err, SoloistStartError::Expired);
        assert_eq!(err.into_state(), SoloistState::Expired);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
