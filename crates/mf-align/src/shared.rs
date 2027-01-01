//! The result of one alignment as a record to share: when each word starts and ends, and nothing else.
//! The lyrics and the audio stay out of it; a hash tells whether the reader has the same text.
use mf_lyrics::Line;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::{AFTER, BEFORE, TRUSTED_SHIFT};

/// Goes up when timings made by an older version should no longer be used.
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SharedTiming {
    pub version: u32,
    pub track_id: String,
    /// which model listened, to be able to replace the work of a weaker one
    pub model: String,
    /// sha1 of the lines' text
    pub text: String,
    /// (line number, [(start, end) of each word, ms])
    pub lines: Vec<(usize, Vec<(u32, u32)>)>,
}

fn text_hash(lines: &[Line]) -> String {
    let mut hash = Sha1::new();
    for line in lines.iter().filter(|line| matches!(line, Line::Words { .. })) {
        hash.update(line.text().trim().as_bytes());
        hash.update(b"\n");
    }
    hex::encode(hash.finalize())
}

fn ms(seconds: f64) -> u32 {
    (seconds * 1000.0).round() as u32
}

impl SharedTiming {
    /// The lines that have real word timing.
    pub fn new(track_id: &str, model: &str, lines: &[Line]) -> Self {
        let timed = lines.iter().filter(|line| matches!(line, Line::Words { .. })).enumerate();
        Self {
            version: VERSION,
            track_id: track_id.to_owned(),
            model: model.to_owned(),
            text: text_hash(lines),
            lines: timed
                .filter_map(|(index, line)| match line {
                    Line::Words { w, i: false, .. } => {
                        Some((index, w.iter().map(|word| (ms(word.s), ms(word.e))).collect()))
                    }
                    _ => None,
                })
                .collect(),
        }
    }

    /// Puts the timing on the same lyrics and returns how many lines took it. The record comes from a stranger,
    /// so a line is used only if it passes the limits the aligner itself obeys; the rest keep their estimate.
    pub fn apply(&self, track_id: &str, lines: &mut [Line]) -> usize {
        if self.version != VERSION || self.track_id != track_id || self.text != text_hash(lines) {
            return 0;
        }
        let starts: Vec<f64> = lines.iter().filter(|l| matches!(l, Line::Words { .. })).map(Line::start).collect();
        let mut changed = 0;
        for (index, line) in lines.iter_mut().filter(|line| matches!(line, Line::Words { .. })).enumerate() {
            let Line::Words { t, e, w, i } = line else { continue };
            let Some((_, times)) = self.lines.iter().find(|(number, _)| *number == index).filter(|_| *i) else {
                continue;
            };
            let latest = starts.get(index + 1).map_or(f64::INFINITY, |next| next + AFTER);
            let in_order = times.iter().all(|(s, e)| s <= e) && times.windows(2).all(|pair| pair[0].1 <= pair[1].0);
            let in_line = times.iter().zip(w.iter()).all(|(&(s, e), word)| {
                let (s, e) = (f64::from(s) / 1000.0, f64::from(e) / 1000.0);
                s >= *t - BEFORE && e <= latest && (s - word.s).abs() <= TRUSTED_SHIFT
            });
            if times.len() != w.len() || !in_order || !in_line {
                continue;
            }
            for (word, &(s, e)) in w.iter_mut().zip(times) {
                (word.s, word.e, word.p) = (f64::from(s) / 1000.0, f64::from(e) / 1000.0, None);
            }
            *e = w.last().map_or(*e, |word| word.e);
            *i = false;
            changed += 1;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use mf_lyrics::lrc::{add_gaps, build_from_timed_lines};

    use super::*;

    fn estimated() -> Vec<Line> {
        let pairs = [(1.0, "one two".to_owned()), (9.0, "three four".to_owned())];
        add_gaps(build_from_timed_lines(&pairs, 20.0), 20.0)
    }

    fn sung() -> Vec<Line> {
        let mut lines = estimated();
        let Some(Line::Words { w, i, .. }) = lines.iter_mut().rfind(|l| matches!(l, Line::Words { .. })) else { panic!() };
        (w[0].s, w[0].e, w[1].s, w[1].e, *i) = (9.1, 9.4, 9.9, 10.3, false);
        lines
    }

    #[test]
    fn a_shared_line_reaches_another_listener() {
        let record = SharedTiming::new("id", "test", &sung());
        assert_eq!(record.lines, [(1, vec![(9100, 9400), (9900, 10300)])]);
        assert!(!serde_json::to_string(&record).unwrap().contains("three"));
        let mut lines = estimated();
        assert_eq!(record.apply("id", &mut lines), 1);
        let Some(Line::Words { w, i, .. }) = lines.iter().rfind(|l| matches!(l, Line::Words { .. })) else { panic!() };
        assert_eq!((w[0].s, w[1].e, *i), (9.1, 10.3, false));
    }

    #[test]
    fn a_wrong_or_forged_record_changes_nothing() {
        let good = SharedTiming::new("id", "test", &sung());
        let with = |times: Vec<(u32, u32)>| SharedTiming { lines: vec![(1, times)], ..good.clone() };
        for (record, id) in [
            (good.clone(), "other"),
            (SharedTiming { text: String::new(), ..good.clone() }, "id"),
            (SharedTiming { version: VERSION + 1, ..good.clone() }, "id"),
            (with(vec![(9100, 9400)]), "id"),
            (with(vec![(9900, 10300), (9100, 9400)]), "id"),
            (with(vec![(9100, 9400), (15000, 15300)]), "id"),
            (with(vec![(2000, 2100), (9900, 10300)]), "id"),
        ] {
            let mut lines = estimated();
            assert_eq!(record.apply(id, &mut lines), 0, "{record:?}");
            assert_eq!(lines, estimated());
        }
    }
}
