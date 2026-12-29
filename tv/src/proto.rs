//! Protobuf by hand, for the Spotify services with no .proto in librespot.
use std::sync::LazyLock;

use anyhow::{Result, bail};
use librespot_core::Session;
use protobuf::rt::WireType;
use protobuf::{CodedInputStream, CodedOutputStream};

const KIND_FIELD: &str = "application/x-protobuf";

/// Every text, bytes or message in that field.
pub fn fields(body: &[u8], field: u32) -> Vec<Vec<u8>> {
    let mut sign_in = CodedInputStream::from_bytes(body);
    let mut founds = Vec::new();
    while let Ok(Some(marker)) = sign_in.read_raw_tag_or_eof() {
        if marker == (field << 3 | 2) {
            let Ok(bytes) = sign_in.read_bytes() else { break };
            founds.push(bytes);
        } else if WireType::new(marker & 7).is_none_or(|kind| sign_in.skip_field(kind).is_err()) {
            break;
        }
    }
    founds
}

pub fn bytes_field(body: &[u8], field: u32) -> Option<Vec<u8>> {
    fields(body, field).into_iter().next()
}

/// Walks nested messages; empty if one is missing on the way.
pub fn inside(body: &[u8], path: &[u32]) -> Vec<u8> {
    path.iter().fold(body.to_vec(), |body, field| bytes_field(&body, *field).unwrap_or_default())
}

pub fn text(body: &[u8], path: &[u32]) -> String {
    String::from_utf8(inside(body, path)).unwrap_or_default()
}

/// A missing field reads as 0.
pub fn number(body: &[u8], field: u32) -> i64 {
    let mut sign_in = CodedInputStream::from_bytes(body);
    while let Ok(Some(marker)) = sign_in.read_raw_tag_or_eof() {
        if marker == field << 3 {
            return sign_in.read_int64().unwrap_or(0);
        }
        if WireType::new(marker & 7).is_none_or(|kind| sign_in.skip_field(kind).is_err()) {
            break;
        }
    }
    0
}

/// google.protobuf.Timestamp in ms since 1970.
pub fn at(body: &[u8]) -> i64 {
    number(body, 1) * 1000 + number(body, 2) / 1_000_000
}

pub fn set_up(write: impl FnOnce(&mut CodedOutputStream) -> protobuf::Result<()>) -> Vec<u8> {
    let mut body = Vec::new();
    let mut output = CodedOutputStream::vec(&mut body);
    // writing to a Vec doesn't fail
    let _ = write(&mut output).and_then(|()| output.flush());
    drop(output);
    body
}

// librespot's request adds parameters to the address, and some of these services answer 503 to them
static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| crate::app_data::http_client().unwrap_or_default());

pub async fn send(session: &Session, path: &str, body: &[u8]) -> Result<Vec<u8>> {
    let token = session.login5().auth_token().await?;
    let request = HTTP.post(format!("{}{path}", session.spclient().base_url().await?)).bearer_auth(&token.access_token);
    let request = request.header("client-token", session.spclient().client_token().await?).header("content-type", KIND_FIELD).header("accept", KIND_FIELD).header("accept-language", crate::language::spotify_code()).body(body.to_vec());
    let reply = request.send().await.map_err(reqwest::Error::without_url)?;
    let status = reply.status();
    if !status.is_success() {
        let reason = reply.headers().get("grpc-message").and_then(|m| m.to_str().ok()).unwrap_or_default();
        bail!("{status} {reason}");
    }
    Ok(reply.bytes().await.map_err(reqwest::Error::without_url)?.to_vec())
}
