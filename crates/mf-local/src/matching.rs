//! What Spotify says of a local file in a playlist.
//!
//! A playlist row for a local file holds no path, only
//! `spotify:local:<artist>:<album>:<title>:<seconds>`: form-encoded tags
//! and the length rounded down to whole seconds, written by whichever
//! client added the file.

/// What a `spotify:local:` URI says of its file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalRef {
    pub artist: String,
    pub album: String,
    pub title: String,
    /// whole seconds as written in the URI; 0 when it is missing
    pub duration_ms: i64,
}

impl LocalRef {
    /// `None` when `uri` is not a local-file URI.
    pub fn parse(uri: &str) -> Option<Self> {
        let rest = uri.strip_prefix("spotify:local:")?;
        // the fields are form-encoded, so a literal ':' inside one is %3A
        let mut fields = rest.split(':');
        let artist = decode(fields.next()?);
        let album = decode(fields.next()?);
        let title = decode(fields.next()?);
        let duration_ms = fields.next().and_then(|secs| secs.parse::<i64>().ok()).unwrap_or(0) * 1000;
        Some(Self { artist, album, title, duration_ms })
    }
}

/// Form decoding: '+' is a space, %XX a byte; malformed escapes stay as written.
fn decode(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(high), Some(low)) => {
                        out.push(high << 4 | low);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    (byte as char).to_digit(16).map(|digit| digit as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uri_is_form_decoded() {
        let parsed = LocalRef::parse("spotify:local:Band+%2B1:FIRST+ALBUM:DON%27T+STOP:255").unwrap();
        assert_eq!(parsed.artist, "Band +1");
        assert_eq!(parsed.album, "FIRST ALBUM");
        assert_eq!(parsed.title, "DON'T STOP");
        assert_eq!(parsed.duration_ms, 255_000);
        let utf8 = LocalRef::parse("spotify:local:%D0%9A%D0%B8%D0%BD%D0%BE::%D0%93%D1%80%D1%83%D0%BF%D0%BF%D0%B0:10").unwrap();
        assert_eq!((utf8.artist.as_str(), utf8.album.as_str(), utf8.title.as_str()), ("Кино", "", "Группа"));
        assert_eq!(LocalRef::parse("spotify:local:a:b:100%:x").unwrap().title, "100%");
        assert_eq!(LocalRef::parse("spotify:track:1"), None);
    }
}
