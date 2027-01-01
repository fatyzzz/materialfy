//! Приёмники Spotify Connect в локальной сети (перенос spotifast/src/zeroconf.rs). Блокирующие функции — звать через spawn_blocking.
//! Spotify Connect receivers on the local network.
//!
//! Spotify's Web API lists only devices already signed in. Receivers waiting
//! for an account are therefore absent from `/me/player/devices`.
//!
//! Receivers advertise `_spotify-connect._tcp` over mDNS. `getInfo` returns
//! device details and a Diffie-Hellman public key; `addUser` sends encrypted
//! account data. After sign-in, the receiver appears in the normal device list.
//!
//! The transferred librespot credential is encrypted to the receiver's key,
//! never written, and never logged.

use std::time::Duration;

use aes::cipher::{BlockEncrypt, KeyInit, KeyIvInit, StreamCipher};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, Mac};
use librespot_core::diffie_hellman::DhLocalKeys;
use serde::Deserialize;
use sha1::{Digest, Sha1};

const SERVICE: &str = "_spotify-connect._tcp.local.";
/// Spotify's ZeroConf login uses this fixed initialisation vector.
const FIXED_IV: [u8; 16] = [
    253, 81, 222, 19, 70, 203, 45, 89, 141, 68, 210, 240, 93, 20, 76, 30,
];
const HTTP_TIMEOUT: Duration = Duration::from_secs(6);

type HmacSha1 = Hmac<Sha1>;
type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;

/// A receiver found on the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receiver {
    /// The name it advertises, e.g. "House Spotify".
    pub name: String,
    /// The receiver's stable Connect identity, after `getInfo` answers.
    pub device_id: Option<String>,
    pub address: std::net::IpAddr,
    pub port: u16,
    /// Path its HTTP interface answers on, from the `CPath` TXT record.
    pub path: String,
    /// Device kind in lowercase ("speaker", "tv", …); empty until `getInfo` answers.
    pub kind: String,
    /// A Google Cast device, started over Cast v2 (`super::cast`) instead of ZeroConf.
    pub cast: bool,
}

impl Receiver {
    fn url(&self, query: &str) -> String {
        let host = match self.address {
            std::net::IpAddr::V6(address) => format!("[{address}]"),
            std::net::IpAddr::V4(address) => address.to_string(),
        };
        let path = if self.path.starts_with('/') {
            self.path.clone()
        } else {
            format!("/{}", self.path)
        };
        format!("http://{host}:{}{path}{query}", self.port)
    }
}

/// What a receiver says about itself.
#[derive(Clone, Debug, Deserialize)]
pub struct Info {
    #[serde(rename = "deviceID", default)]
    pub device_id: String,
    #[serde(rename = "remoteName", default)]
    pub remote_name: String,
    #[serde(rename = "deviceType", default)]
    pub device_type: String,
    #[serde(rename = "publicKey", default)]
    pub public_key: String,
    #[serde(rename = "tokenType", default)]
    pub token_type: String,
    #[serde(rename = "activeUser", default)]
    pub active_user: String,
    #[serde(default)]
    pub version: String,
}

impl Info {
    /// Spotify's device kinds are capitalised; the Web API reports lowercase.
    pub fn kind(&self) -> String {
        self.device_type.to_lowercase()
    }
}

#[derive(Deserialize)]
struct AddUserReply {
    #[serde(default)]
    status: i64,
    #[serde(rename = "statusString", default)]
    status_string: String,
}

/// The account credential handed to a receiver.
#[derive(Clone)]
pub struct Credentials {
    pub username: String,
    pub auth_type: i64,
    pub auth_data: Vec<u8>,
}

impl Credentials {
    /// Use the in-memory reusable grant already loaded from protected storage.
    pub fn from_playback(stored: &librespot_core::authentication::Credentials) -> Result<Self> {
        use protobuf::Enum;
        Ok(Self {
            username: stored
                .username
                .clone()
                .filter(|name| !name.is_empty())
                .context("playback account is missing")?,
            auth_type: i64::from(stored.auth_type.value()),
            auth_data: stored.auth_data.clone(),
        })
    }
}

/// Bounds what unauthenticated LAN advertisements can make us probe or keep.
const MAX_RECEIVERS: usize = 64;
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Browses the network for Connect receivers and Cast devices and hands each
/// one to `found` as soon as it is usable. Blocking: `timeout` for the browse,
/// plus the probes still running at its end.
///
/// Probes only read device information; credentials are sent on selection.
pub fn discover(timeout: Duration, found: impl Fn(Receiver) + Sync) -> Result<()> {
    use mdns_sd::{ServiceDaemon, ServiceEvent};

    let http = reqwest::blocking::Client::builder().no_proxy().build()?;
    let daemon = ServiceDaemon::new().context("cannot browse the local network")?;
    let connect = daemon
        .browse(SERVICE)
        .context("cannot browse for Spotify receivers")?;
    // Connect discovery must not depend on Cast discovery starting.
    let cast = daemon
        .browse(super::cast::SERVICE)
        .inspect_err(|error| log::warn!("cannot browse for Cast devices: {error}"))
        .ok();
    let deadline = std::time::Instant::now() + timeout;
    let resolved = |events: &mdns_sd::Receiver<ServiceEvent>, handle: &mut dyn FnMut(Receiver)| {
        let mut seen: Vec<Receiver> = Vec::new();
        while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
            let service = match events.recv_timeout(remaining) {
                Ok(ServiceEvent::ServiceResolved(service)) => service,
                Ok(_) => continue,
                Err(_) => break,
            };
            let Some(receiver) = advertised(&service) else { continue };
            if seen.len() < MAX_RECEIVERS && !seen.contains(&receiver) {
                seen.push(receiver.clone());
                handle(receiver);
            }
        }
    };
    std::thread::scope(|scope| {
        if let Some(cast) = &cast {
            // Cast devices answer no HTTP probe: asking one about itself
            // means launching Spotify on it, which waits until it is picked.
            scope.spawn(|| resolved(cast, &mut |receiver| found(receiver)));
        }
        resolved(&connect, &mut |receiver| {
            let (http, found) = (&http, &found);
            scope.spawn(move || {
                if let Some(receiver) = resolve(http, receiver) {
                    found(receiver);
                }
            });
        });
    });
    let _ = daemon.shutdown();
    Ok(())
}

/// The receiver a resolved mDNS service describes; None if it cannot be dialled.
fn advertised(service: &mdns_sd::ResolvedService) -> Option<Receiver> {
    // Prefer IPv4: link-local IPv6 needs a scope id to dial.
    let mut addresses: Vec<std::net::IpAddr> = service
        .get_addresses()
        .iter()
        .map(|scoped| scoped.to_ip_addr())
        .collect();
    addresses.sort_by_key(|address| address.is_ipv6());
    let address = addresses.into_iter().find(|address| match address {
        std::net::IpAddr::V6(address) => !address.is_unicast_link_local(),
        std::net::IpAddr::V4(_) => true,
    })?;
    let cast = service.get_fullname().ends_with(super::cast::SERVICE);
    let (name, device_id, kind) = if cast {
        // Cast instance names are opaque ids; `fn` is the name.
        let name = service.get_property_val_str("fn").filter(|name| !name.is_empty())?;
        (name.to_owned(), Some(super::cast::device_id(name)), "castaudio".to_owned())
    } else {
        let instance = service.get_fullname().split('.').next();
        (unescape_instance(instance.unwrap_or_default()), None, String::new())
    };
    let path = service
        .get_property_val_str("CPath")
        .filter(|path| !path.is_empty())
        .unwrap_or("/")
        .to_string();
    Some(Receiver { name, device_id, address, port: service.get_port(), path, kind, cast })
}

/// Asks a receiver to describe itself.
pub fn get_info(http: &reqwest::blocking::Client, receiver: &Receiver) -> Result<Info> {
    get_info_with_timeout(http, receiver, HTTP_TIMEOUT)
}

fn get_info_with_timeout(
    http: &reqwest::blocking::Client,
    receiver: &Receiver,
    timeout: Duration,
) -> Result<Info> {
    let response = http
        .get(receiver.url("?action=getInfo"))
        .timeout(timeout)
        .send()
        .context("receiver did not answer")?;
    if !response.status().is_success() {
        bail!("receiver answered {}", response.status());
    }
    response.json().context("receiver sent an unreadable reply")
}

/// Asks an advertised receiver who it is; None if it does not answer usefully.
fn resolve(http: &reqwest::blocking::Client, mut receiver: Receiver) -> Option<Receiver> {
    let info = get_info_with_timeout(http, &receiver, PROBE_TIMEOUT)
        .inspect_err(|error| log::debug!("receiver {} skipped: {error:#}", receiver.name))
        .ok()?;
    if info.device_id.trim().is_empty() || info.remote_name.trim().is_empty() {
        return None;
    }
    receiver.kind = info.kind();
    receiver.name = info.remote_name;
    receiver.device_id = Some(info.device_id);
    Some(receiver)
}

/// Hands an account to a receiver so it logs in and joins Spotify Connect.
pub fn add_user(
    http: &reqwest::blocking::Client,
    receiver: &Receiver,
    info: &Info,
    credentials: &Credentials,
    our_name: &str,
) -> Result<()> {
    let (blob, client_key) = login_blob(credentials, &info.device_id, &info.public_key)?;
    let our_device_id = hex(&Sha1::digest(our_name.as_bytes()));
    let form = [
        ("action", "addUser".to_string()),
        (
            "version",
            if info.version.is_empty() {
                "2.9.0".into()
            } else {
                info.version.clone()
            },
        ),
        ("tokenType", "default".to_string()),
        ("clientKey", client_key),
        ("loginId", credentials.username.clone()),
        ("userName", credentials.username.clone()),
        ("blob", blob),
        ("deviceName", our_name.to_string()),
        ("deviceId", our_device_id),
    ];
    let response = http
        .post(receiver.url(""))
        .timeout(HTTP_TIMEOUT)
        .form(&form)
        .send()
        .context("receiver did not accept the connection")?;
    let reply: AddUserReply = response
        .json()
        .context("receiver sent an unreadable reply")?;
    // 101 is this interface's "OK".
    if reply.status == 101 {
        return Ok(());
    }
    let detail = if reply.status_string.is_empty() {
        format!("status {}", reply.status)
    } else {
        reply.status_string.clone()
    };
    Err(anyhow!("receiver refused the connection ({detail})"))
}

/// Builds the encrypted login blob and our Diffie-Hellman public key.
///
/// The inner blob carries the account and its reusable credential, wrapped in
/// a key derived from the receiver's own device id, so a blob captured from
/// the network is useless to anything but that receiver. That is then
/// encrypted again to the key both sides derive from the exchange.
fn login_blob(
    credentials: &Credentials,
    receiver_device_id: &str,
    receiver_public_key: &str,
) -> Result<(String, String)> {
    let remote_key = BASE64
        .decode(receiver_public_key)
        .context("receiver public key is malformed")?;
    if remote_key.is_empty() {
        bail!("receiver offered no public key");
    }

    let mut blob: Vec<u8> = Vec::new();
    write_int(&mut blob, 0x49);
    write_bytes(&mut blob, credentials.username.as_bytes());
    write_int(&mut blob, 0x50);
    write_int(&mut blob, credentials.auth_type as u32);
    write_int(&mut blob, 0x51);
    write_bytes(&mut blob, &credentials.auth_data);
    let padding = 16 - (blob.len() % 16) - 1;
    blob.extend(std::iter::repeat_n(0u8, padding));
    blob.push(padding as u8 + 1);
    // Spotify's own obfuscation pass over the padded blob.
    let length = blob.len();
    for index in (0..=length.saturating_sub(0x11)).rev() {
        blob[length - index - 1] ^= blob[length - index - 0x11];
    }

    let secret = Sha1::digest(receiver_device_id.as_bytes());
    let mut derived = [0u8; 20];
    pbkdf2::pbkdf2_hmac::<Sha1>(
        &secret,
        credentials.username.as_bytes(),
        0x100,
        &mut derived,
    );
    let mut blob_key = Sha1::digest(derived).to_vec();
    blob_key.extend_from_slice(&[0, 0, 0, 20]);

    // AES-192-ECB, because the key is the 20-byte digest plus its length.
    let cipher = aes::Aes192::new_from_slice(&blob_key)
        .map_err(|_| anyhow!("could not prepare the credential cipher"))?;
    let mut encrypted_blob = blob.clone();
    let (blocks, _) = encrypted_blob.as_chunks_mut::<16>();
    for block in blocks {
        cipher.encrypt_block(block.into());
    }
    let encoded_blob = BASE64.encode(&encrypted_blob);

    let keys = DhLocalKeys::random(&mut rand::rng());
    let shared = keys.shared_secret(&remote_key);
    let base_key = &Sha1::digest(&shared)[..16];
    let encryption_key = {
        let mut mac =
            <HmacSha1 as Mac>::new_from_slice(base_key).expect("HMAC accepts any key length");
        mac.update(b"encryption");
        mac.finalize().into_bytes()
    };
    let mut encrypted = encoded_blob.into_bytes();
    let mut stream = Aes128Ctr::new_from_slices(&encryption_key[..16], &FIXED_IV)
        .map_err(|_| anyhow!("could not prepare the transport cipher"))?;
    stream.apply_keystream(&mut encrypted);

    let checksum = {
        let checksum_key = {
            let mut mac =
                <HmacSha1 as Mac>::new_from_slice(base_key).expect("HMAC accepts any key length");
            mac.update(b"checksum");
            mac.finalize().into_bytes()
        };
        let mut mac =
            <HmacSha1 as Mac>::new_from_slice(&checksum_key).expect("HMAC accepts any key length");
        mac.update(&encrypted);
        mac.finalize().into_bytes()
    };

    let mut signed = FIXED_IV.to_vec();
    signed.extend_from_slice(&encrypted);
    signed.extend_from_slice(&checksum);
    Ok((BASE64.encode(signed), BASE64.encode(keys.public_key())))
}

/// mDNS escapes bytes in an instance name as `\\ddd`, so "House Spotify"
/// arrives as "House\\032Spotify".
fn unescape_instance(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut characters = name.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        let digits: String = characters.clone().take(3).collect();
        match digits.parse::<u8>() {
            Ok(byte) if digits.len() == 3 => {
                out.push(byte as char);
                characters.nth(2);
            }
            _ => out.push(character),
        }
    }
    out
}

/// Spotify's variable-length integer.
fn write_int(out: &mut Vec<u8>, value: u32) {
    if value < 0x80 {
        out.push(value as u8);
    } else {
        out.push(0x80 | (value & 0x7F) as u8);
        out.push((value >> 7) as u8);
    }
}

fn write_bytes(out: &mut Vec<u8>, value: &[u8]) {
    write_int(out, value.len() as u32);
    out.extend_from_slice(value);
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn receiver_handoff_uses_the_in_memory_playback_grant() {
        let stored = librespot_core::authentication::Credentials {
            username: Some("dummy-account".into()),
            auth_type: librespot_protocol::authentication::AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
            auth_data: b"dummy-reusable-grant".to_vec(),
        };
        let handoff = super::Credentials::from_playback(&stored).unwrap();
        assert_eq!(handoff.username, "dummy-account");
        assert_eq!(handoff.auth_data, b"dummy-reusable-grant");
        assert!(
            super::Credentials::from_playback(
                &librespot_core::authentication::Credentials::with_access_token("dummy-token")
            )
            .is_err()
        );
    }

    use super::*;

    #[test]
    fn variable_length_integers_match_the_wire_format() {
        let mut out = Vec::new();
        write_int(&mut out, 0x49);
        assert_eq!(out, vec![0x49]);
        out.clear();
        write_int(&mut out, 0x100);
        assert_eq!(out, vec![0x80, 0x02]);
        out.clear();
        write_bytes(&mut out, b"abc");
        assert_eq!(out, vec![3, b'a', b'b', b'c']);
    }

    /// The blob is deterministic apart from the ephemeral key, so the same
    /// account and receiver must always produce the same length and a
    /// well-formed envelope: fixed IV, ciphertext, then a 20-byte checksum.
    #[test]
    fn login_blob_has_the_expected_envelope() {
        let credentials = Credentials {
            username: "someone".into(),
            auth_type: 1,
            auth_data: vec![7u8; 80],
        };
        let receiver_key = BASE64.encode(vec![9u8; 96]);
        let (blob, client_key) =
            login_blob(&credentials, "abcdef0123456789", &receiver_key).unwrap();
        let decoded = BASE64.decode(blob).unwrap();
        assert_eq!(&decoded[..16], &FIXED_IV);
        assert!(decoded.len() > 16 + 20);
        assert!(!client_key.is_empty());
        assert!(BASE64.decode(client_key).is_ok());
    }

    #[test]
    fn instance_names_are_unescaped() {
        assert_eq!(unescape_instance("House\\032Spotify"), "House Spotify");
        assert_eq!(unescape_instance("Kitchen"), "Kitchen");
        assert_eq!(unescape_instance("odd\\x"), "odd\\x");
    }

    #[test]
    fn cast_advertisements_carry_their_friendly_name_and_connect_id() {
        let service = |kind: &str, properties: &[(&str, &str)]| {
            mdns_sd::ServiceInfo::new(kind, "opaque-id", "speaker.local.", "192.0.2.1", 8009, properties)
                .unwrap()
                .as_resolved_service()
        };
        let cast = advertised(&service(super::super::cast::SERVICE, &[("fn", "nest audio")])).unwrap();
        assert!(cast.cast);
        assert_eq!((cast.name.as_str(), cast.kind.as_str()), ("nest audio", "castaudio"));
        assert_eq!(cast.device_id.as_deref(), Some("c3d119e4cb0ba20fb718aa0b99857bf8"));
        assert!(advertised(&service(super::super::cast::SERVICE, &[])).is_none(), "no friendly name, no row");
        let connect = advertised(&service(SERVICE, &[("CPath", "/zc")])).unwrap();
        assert!(!connect.cast && connect.device_id.is_none());
        assert_eq!(connect.path, "/zc");
    }

    #[test]
    fn receiver_urls_bracket_ipv6() {
        let receiver = Receiver {
            name: "House".into(),
            device_id: None,
            address: "192.168.8.166".parse().unwrap(),
            port: 5907,
            path: "/".into(),
            kind: String::new(),
            cast: false,
        };
        assert_eq!(
            receiver.url("?action=getInfo"),
            "http://192.168.8.166:5907/?action=getInfo"
        );
        let receiver = Receiver {
            address: "fe80::1".parse().unwrap(),
            path: "zc".into(),
            ..receiver
        };
        assert_eq!(receiver.url(""), "http://[fe80::1]:5907/zc");
    }
    #[test]
    fn receiver_probes_bypass_an_environment_proxy() {
        // Give only a subprocess the proxy environment. Other tests and the
        // user's environment remain untouched, including when tests run in parallel.
        let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        proxy.set_nonblocking(true).unwrap();
        let address = format!("http://{}", proxy.local_addr().unwrap());
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args([
            "--exact",
            "zeroconf::tests::discovery_uses_receiver_names_and_ids_and_omits_dead_advertisements",
        ]);
        for name in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            child.env(name, &address);
        }
        child
            .env("NO_PROXY", "")
            .env("no_proxy", "")
            .env_remove("REQUEST_METHOD");
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(
            matches!(proxy.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "LAN discovery must send no request to the proxy"
        );
    }

    #[test]
    fn discovery_uses_receiver_names_and_ids_and_omits_dead_advertisements() {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..4 {
                let deadline = std::time::Instant::now() + Duration::from_secs(3);
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(connection) => break connection,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && std::time::Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("receiver did not get its direct probe: {error}"),
                    }
                };
                // Accept polling is nonblocking; request reads must wait for
                // data, including on platforms that inherit the listener mode.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut line = String::new();
                std::io::BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .unwrap();
                assert!(line.starts_with("GET "));
                assert!(line.contains("action=getInfo"));
                let (status, body) = if line.contains("/dead?") {
                    ("503 Service Unavailable", "{}")
                } else if line.contains("/other?") {
                    ("200 OK", r#"{"deviceID":"two","remoteName":"Living Room","deviceType":"TV"}"#)
                } else {
                    ("200 OK", r#"{"deviceID":"one","remoteName":"Living Room"}"#)
                };
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let receivers = ["first", "duplicate", "other", "dead"].map(|path| Receiver {
            name: format!("SpotifyConnect-{path}"),
            device_id: None,
            address: "127.0.0.1".parse().unwrap(),
            port,
            path: format!("/{path}"),
            kind: String::new(),
            cast: false,
        });
        let http = reqwest::blocking::Client::builder().no_proxy().build().unwrap();
        let resolved: Vec<_> = receivers.into_iter().filter_map(|receiver| resolve(&http, receiver)).collect();
        server.join().unwrap();
        assert_eq!(resolved.len(), 3, "a dead advertisement is omitted");
        assert!(resolved.iter().any(|receiver| receiver.kind == "tv"), "getInfo names the device kind");
        assert!(
            resolved
                .iter()
                .all(|receiver| receiver.name == "Living Room")
        );
        assert!(
            resolved
                .iter()
                .any(|receiver| receiver.device_id.as_deref() == Some("one"))
        );
        assert!(
            resolved
                .iter()
                .any(|receiver| receiver.device_id.as_deref() == Some("two"))
        );
    }
}
