//! "Don't recommend". Spotify doesn't open this to other apps, so the list belongs to this TV: a marked song is skipped when
//! comes up by itself, and plays when someone picks it.
use std::collections::HashSet;

use super::*;

/// A list with nothing but avoided songs: after this many it plays instead of skipping forever.
const MAX_SKIPS: u32 = 15;

#[derive(Default)]
pub(super) struct Avoided {
    file: Option<PathBuf>,
    uris: HashSet<String>,
    picked_one: String,
    skip_count: u32,
}

impl Avoided {
    pub(super) fn load_from(folder: Option<&Path>) -> Self {
        let file = folder.map(|p| p.join("avoided.json"));
        let uris = file.as_ref().and_then(|a| serde_json::from_slice(&std::fs::read(a).ok()?).ok()).unwrap_or_default();
        Self { file, uris, ..Default::default() }
    }

    pub(super) fn all_uris(&self) -> HashSet<String> {
        self.uris.clone()
    }

    pub(super) fn choose(&mut self, uri: &str) {
        (self.picked_one, self.skip_count) = (uri.to_owned(), 0);
    }

    pub(super) fn set_position(&mut self, uri: &str, yes: bool) {
        if yes { self.uris.insert(uri.to_owned()) } else { self.uris.remove(uri) };
        if self.picked_one == uri {
            self.picked_one.clear();
        }
        let Some(file) = &self.file else { return };
        if let Err(e) = write_file(file, json!(self.uris).to_string().as_bytes()) {
            log::warn!("don't recommend not saved: {e}");
        }
    }

    /// Should the one that just started be skipped?
    pub(super) fn seek(&mut self, uri: &str) -> bool {
        let skips = self.uris.contains(uri) && self.picked_one != uri && self.skip_count < MAX_SKIPS;
        self.skip_count = if skips { self.skip_count + 1 } else { 0 };
        skips
    }
}

#[cfg(test)]
mod avoided_tests {
    use super::*;

    #[test]
    fn skips_by_itself_plays_when_picked_and_never_loops() {
        let mut e = Avoided::default();
        e.set_position("a", true);
        assert!(e.seek("a") && !e.seek("b"));
        e.choose("a");
        assert!(!e.seek("a"));
        e.choose("");
        assert_eq!((0..40).take_while(|_| e.seek("a")).count(), MAX_SKIPS as usize);
        e.set_position("a", false);
        assert!(!e.seek("a"));
    }
}
