//! The video has a protection only the TV's web engine opens, so a web app of ours shows it, with no icon (webos/clip).
//! The TV kills this one as soon as the other opens: it can't depend on us, and gets what it needs from the account at launch.
//! Launch parameters may end up in a log, so they go encrypted with the web app's key. The first time it creates the key
//! and returns the public one, and the video opens right after.
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use librespot_core::{Session, SpotifyUri};
use librespot_protocol::extension_kind::ExtensionKind;
use rsa::pkcs8::DecodePublicKey;
use rsa::rand_core::OsRng;
use rsa::traits::PublicKeyParts;
use rsa::{Oaep, RsaPublicKey};
use serde_json::{Value, json};
use sha1::Sha1;

use crate::language::t;
use crate::proto::bytes_field;
use crate::spotify::writable_folder;

const OUR_APP: &str = "org.materialfy.tv";

/// What the web app launched us back with.
#[derive(Debug, Default, PartialEq)]
pub struct Returned {
    /// the video's uri and how much was watched, in ms
    pub seen: Option<(String, u32)>,
    /// invite, public key, the video's uri and the song's name
    key: Option<(String, String, String, String)>,
}

impl Returned {
    pub fn just_passing(&self) -> bool {
        self.key.is_some()
    }
}

pub fn returned() -> &'static Returned {
    static RETURNED: LazyLock<Returned> = LazyLock::new(|| std::env::args().nth(1).map(|a| parse_returned(&a)).unwrap_or_default());
    &RETURNED
}

fn parse_returned(launch_params: &str) -> Returned {
    let v: Value = serde_json::from_str(launch_params).unwrap_or_default();
    let text = |field: &str| v[field].as_str().filter(|t| !t.is_empty()).map(str::to_owned);
    let video_clip = || text("video").filter(|u| u.starts_with("spotify:track:") && SpotifyUri::from_uri(u).is_ok());
    let seen = video_clip().zip(v["watched"].as_u64().and_then(|ms| u32::try_from(ms).ok()));
    let key = (|| Some((text("invite")?, text("key")?, video_clip()?, text("title").unwrap_or_default())))();
    Returned { seen, key }
}

fn in_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}

fn parse_key(hex: &str) -> Option<RsaPublicKey> {
    RsaPublicKey::from_public_key_der(&from_hex(hex.trim())?).ok()
}

/// RSA encrypts little at a time: it goes in pieces, one after the other.
fn encrypt_text(key: &RsaPublicKey, plain: &[u8]) -> Result<String> {
    let room = key.size() - 2 * 20 - 2;
    let chunks: Result<Vec<_>, _> = plain.chunks(room).map(|p| key.encrypt(&mut OsRng, Oaep::new::<Sha1>(), p)).collect();
    Ok(in_hex(&chunks?.concat()))
}

fn saved_files() -> Option<(PathBuf, PathBuf)> {
    let folder = writable_folder()?;
    Some((folder.join("video.key"), folder.join("video.invite")))
}

/// Stores the key that came back, if we asked for it, and says which video was waiting for it.
pub fn receive_key() -> Option<(String, String)> {
    let (invite, key, uri, title) = returned().key.as_ref()?;
    let (file, invite_file) = saved_files()?;
    accept_key(&file, &invite_file, invite, key).then(|| (uri.clone(), title.clone()))
}

fn accept_key(file: &Path, invite_file: &Path, invite: &str, key: &str) -> bool {
    // without the invite, any app on the TV could send its own key and read the account
    let expected = std::fs::read_to_string(invite_file).unwrap_or_default();
    let _ = std::fs::remove_file(invite_file);
    !invite.is_empty() && expected == invite && parse_key(key).is_some() && std::fs::write(file, key).is_ok()
}

/// Parameters that open the video in the web app; without its key, the ones that ask for it.
pub async fn launch_params(session: &Session, uri: &str, title: &str) -> Result<Value> {
    let (file, invite_file) = saved_files().context("no folder to keep the key in")?;
    // always goes along: if the web app lost its key, it creates another
    let invite = in_hex(&rand::random::<[u8; 16]>());
    std::fs::write(&invite_file, &invite)?;
    let mut params = json!({ "back": OUR_APP, "video": uri, "title": title, "invite": invite });
    if let Some(key) = std::fs::read_to_string(&file).ok().as_deref().and_then(parse_key) {
        let track = SpotifyUri::from_uri(uri).ok().context("the video's uri")?;
        let original = session.spclient().get_metadata(ExtensionKind::ORIGINAL_VIDEO, &track).await?;
        let id = bytes_field(&original, 1).filter(|id| id.len() == 16).context("no video for this track")?;
        let account = json!({
            "base": session.spclient().base_url().await?, "token": session.login5().auth_token().await?.access_token,
            "client": session.spclient().client_token().await?, "manifest": in_hex(&id),
            "close": t("Close"), "play": t("Play"), "failed": t("Couldn't open the video"),
        });
        params["box"] = encrypt_text(&key, account.to_string().as_bytes())?.into();
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::RsaPrivateKey;
    use rsa::pkcs8::EncodePublicKey;

    fn pair() -> (RsaPrivateKey, String) {
        let private_key = RsaPrivateKey::new(&mut OsRng, 1024).unwrap();
        let public_key = in_hex(private_key.to_public_key().to_public_key_der().unwrap().as_bytes());
        (private_key, public_key)
    }

    #[test]
    fn only_the_key_holder_reads_the_account() {
        let (private_key, public_key) = pair();
        let account = "a very long token ".repeat(40);
        let sealed = encrypt_text(&parse_key(&public_key).unwrap(), account.as_bytes()).unwrap();
        assert!(!sealed.contains("token"));
        let opened: Vec<u8> = from_hex(&sealed).unwrap().chunks(private_key.size()).flat_map(|p| private_key.decrypt(Oaep::new::<Sha1>(), p).unwrap()).collect();
        assert_eq!(String::from_utf8(opened).unwrap(), account);
    }

    #[test]
    fn a_key_without_our_invite_is_refused() {
        let folder = std::env::temp_dir().join(format!("materialfy-sealed-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (file, invite) = (folder.join("key"), folder.join("invite"));
        let (_, public_key) = pair();
        assert!(!accept_key(&file, &invite, "", &public_key), "nobody invited it");
        std::fs::write(&invite, "abc").unwrap();
        assert!(!accept_key(&file, &invite, "other", &public_key));
        assert!(!accept_key(&file, &invite, "abc", &public_key), "the invite is good for one use");
        std::fs::write(&invite, "abc").unwrap();
        assert!(accept_key(&file, &invite, "abc", &public_key));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn returned_brings_what_was_watched() {
        let v = parse_returned(r#"{"watched":61000,"video":"spotify:track:7v5UK0feywwgfvPQOhoONp"}"#);
        assert_eq!(v.seen, Some(("spotify:track:7v5UK0feywwgfvPQOhoONp".into(), 61_000)));
        assert_eq!(parse_returned("{}"), Returned::default());
        assert_eq!(parse_returned(r#"{"watched":1,"video":"x"}"#), Returned::default());
        assert_eq!(parse_returned("junk é"), Returned::default());
    }
}
