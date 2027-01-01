//! Like, save and follow through the account's collection (collection/v2), the same one the Spotify app uses.
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, ensure};
use http::{HeaderMap, HeaderValue, Method, header};
use librespot_core::Session;
use librespot_protocol::extended_metadata::{BatchedEntityRequest, EntityRequest, ExtensionQuery};
use librespot_protocol::extension_kind::ExtensionKind;
use librespot_protocol::metadata::{Episode, Track};
use protobuf::{EnumOrUnknown, Message};
use sha1::{Digest, Sha1};

/// Length in ms of each song and episode, which the names query doesn't bring.
pub async fn durations(session: &Session, uris: &[String]) -> Result<HashMap<String, u32>> {
    let from = |uri: &String| {
        let kind = if uri.starts_with("spotify:episode:") { ExtensionKind::EPISODE_V4 } else { ExtensionKind::TRACK_V4 };
        let query = vec![ExtensionQuery { extension_kind: EnumOrUnknown::new(kind), ..Default::default() }];
        EntityRequest { entity_uri: uri.clone(), query, ..Default::default() }
    };
    let uris: Vec<&String> = uris.iter().filter(|u| u.starts_with("spotify:track:") || u.starts_with("spotify:episode:")).collect();
    if uris.is_empty() {
        return Ok(HashMap::new());
    }
    let request = BatchedEntityRequest { entity_request: uris.into_iter().map(from).collect(), ..Default::default() };
    let reply = session.spclient().get_extended_metadata(request).await?;
    let mut found_all = HashMap::new();
    for item in reply.extended_metadata.into_iter().flat_map(|e| e.extension_data) {
        let Some(body) = item.extension_data.as_ref() else { continue };
        let ms = if item.entity_uri.starts_with("spotify:episode:") {
            Episode::parse_from_bytes(&body.value).map(|e| e.duration())
        } else {
            Track::parse_from_bytes(&body.value).map(|t| t.duration())
        };
        if let Ok(ms) = ms {
            found_all.insert(item.entity_uri, u32::try_from(ms).unwrap_or(0));
        }
    }
    Ok(found_all)
}

const KIND_FIELD: &str = "application/vnd.collection-v2.spotify.proto";

fn varint(output: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        output.push(value as u8 | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}

fn text_field(output: &mut Vec<u8>, field: u64, value: &[u8]) {
    varint(output, field << 3 | 2);
    varint(output, value.len() as u64);
    output.extend_from_slice(value);
}

/// WriteRequest / ContainsRequest: user = 1, set = 2, item = 3 { uri = 1, added_at = 2, removed = 3 }, update id = 4.
fn request(user: &str, uri: &str, change: Option<(bool, u64)>) -> Vec<u8> {
    let mut item = Vec::new();
    text_field(&mut item, 1, uri.as_bytes());
    match change {
        Some((true, now)) => {
            varint(&mut item, 2 << 3);
            varint(&mut item, now);
        }
        Some((false, _)) => item.extend([3 << 3, 1]),
        None => {}
    }
    let set_name = match uri.split(':').nth(1) {
        Some("episode") => "listenlater",
        Some("artist") => "artist",
        Some("show") => "show",
        _ => "collection",
    };
    let mut body = Vec::new();
    text_field(&mut body, 1, user.as_bytes());
    text_field(&mut body, 2, set_name.as_bytes());
    text_field(&mut body, 3, &item);
    if let Some((_, now)) = change {
        let id = Sha1::digest(format!("{uri}{now}"));
        let id: String = id.iter().take(16).map(|b| format!("{b:02x}")).collect();
        text_field(&mut body, 4, id.as_bytes());
    }
    body
}

async fn tx(session: &Session, path: &str, body: &[u8]) -> Result<Vec<u8>> {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(KIND_FIELD));
    headers.insert(header::ACCEPT, HeaderValue::from_static(KIND_FIELD));
    Ok(session.spclient().request(&Method::POST, path, Some(headers), Some(body)).await?.to_vec())
}

pub async fn liked_one(session: &Session, uri: &str) -> Result<bool> {
    let reply = tx(session, "/collection/v2/contains", &request(&session.username(), uri, None)).await?;
    read_contains(&reply)
}

/// repeated bool found = 1, packed or not: with a single item, the value is the last byte.
fn read_contains(reply: &[u8]) -> Result<bool> {
    ensure!(matches!(reply, [0x08, _] | [0x0a, 1, _]), "collection answer in a new format");
    Ok(reply.last() == Some(&1))
}

pub async fn like(session: &Session, uri: &str, like: bool) -> Result<bool> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    tx(session, "/collection/v2/write", &request(&session.username(), uri, Some((like, now)))).await?;
    Ok(like)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_use_spotifys_format() {
        assert_eq!(request("me", "a", None), b"\x0a\x02me\x12\x0acollection\x1a\x03\x0a\x01a");
        let like = request("me", "a", Some((true, 300)));
        assert_eq!(&like[..24], b"\x0a\x02me\x12\x0acollection\x1a\x06\x0a\x01a\x10\xac\x02");
        assert_eq!(&like[24..26], b"\x22\x20");
        assert_eq!(&request("me", "a", Some((false, 300)))[16..23], b"\x1a\x05\x0a\x01a\x18\x01");
    }

    #[test]
    fn each_kind_goes_to_its_set() {
        let has = |uri: &str, set_name: &str| {
            request("me", uri, None).windows(set_name.len()).any(|part| part == set_name.as_bytes())
        };
        assert!(has("spotify:album:a", "collection") && has("spotify:artist:a", "\x06artist") && has("spotify:show:a", "\x04show"));
    }

    #[test]
    fn one_song_answer() {
        assert!(read_contains(&[0x0a, 1, 1]).unwrap() && read_contains(&[0x08, 1]).unwrap());
        assert!(!read_contains(&[0x0a, 1, 0]).unwrap());
        assert!(read_contains(&[]).is_err());
    }
}
