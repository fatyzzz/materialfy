//! Reading and writing protobuf by field number, for spclient services librespot has no .proto for.
use protobuf::rt::WireType;
use protobuf::{CodedInputStream, CodedOutputStream};

/// Every string, bytes or message in `field`.
pub fn all(body: &[u8], field: u32) -> Vec<Vec<u8>> {
    let mut input = CodedInputStream::from_bytes(body);
    let mut found = Vec::new();
    while let Ok(Some(tag)) = input.read_raw_tag_or_eof() {
        if tag == (field << 3 | 2) {
            let Ok(bytes) = input.read_bytes() else { break };
            found.push(bytes);
        } else if WireType::new(tag & 7).is_none_or(|kind| input.skip_field(kind).is_err()) {
            break;
        }
    }
    found
}

pub fn first(body: &[u8], field: u32) -> Option<Vec<u8>> {
    all(body, field).into_iter().next()
}

/// Walks nested messages; empty when one of them is missing.
pub fn at(body: &[u8], path: &[u32]) -> Vec<u8> {
    path.iter().fold(body.to_vec(), |body, field| first(&body, *field).unwrap_or_default())
}

pub fn text(body: &[u8], path: &[u32]) -> String {
    String::from_utf8(at(body, path)).unwrap_or_default()
}

/// 0 when the field is absent, as proto3 has it.
pub fn number(body: &[u8], field: u32) -> i64 {
    let mut input = CodedInputStream::from_bytes(body);
    while let Ok(Some(tag)) = input.read_raw_tag_or_eof() {
        if tag == field << 3 {
            return input.read_int64().unwrap_or(0);
        }
        if WireType::new(tag & 7).is_none_or(|kind| input.skip_field(kind).is_err()) {
            break;
        }
    }
    0
}

/// google.protobuf.Timestamp, ms since the epoch.
pub fn timestamp(body: &[u8]) -> i64 {
    number(body, 1) * 1000 + number(body, 2) / 1_000_000
}

pub fn encode(write: impl FnOnce(&mut CodedOutputStream) -> protobuf::Result<()>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut stream = CodedOutputStream::vec(&mut out);
    // writing to a Vec doesn't fail
    let _ = write(&mut stream).and_then(|()| stream.flush());
    drop(stream);
    out
}

/// `body` wrapped in nested messages, outermost field first.
pub fn wrap(path: &[u32], body: Vec<u8>) -> Vec<u8> {
    path.iter().rev().fold(body, |inner, field| encode(|out| out.write_bytes(*field, &inner)))
}
