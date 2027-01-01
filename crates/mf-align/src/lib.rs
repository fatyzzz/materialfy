//! Word timing for lyrics that only have line timing.
//!
//! Spotify often knows when a line starts but not its words, so mf-lyrics spreads the words over the line by their
//! length. Here an acoustic model listens to each line instead: it gives the probability of every letter in every
//! 20 ms frame, and [`ctc`] finds the most likely moment for each letter of the text that is already known. The
//! line's own time bounds the search, so a mistake cannot leave its line.
//!
//! [`shared`] is the record that lets one listener's result serve everyone else.
pub mod ctc;
pub mod languages;
#[cfg(feature = "model")]
pub mod model;
pub mod shared;

use mf_lyrics::Line;

pub use ctc::{Emissions, Vocab};

/// What the model listens to: mono, 16 kHz.
pub const SAMPLE_RATE: usize = 16_000;
/// wav2vec2 gives one frame per 320 samples.
const FRAME: f64 = 320.0 / SAMPLE_RATE as f64;
/// Line times are not exact, so listen a little before and after, s.
const BEFORE: f64 = 0.6;
const AFTER: f64 = 0.4;
/// A line followed by an instrumental break is not listened to further than this, s.
const LONGEST: f64 = 12.0;
/// How far a word may end up from the estimate by length, s. Further than that the model has most likely
/// caught another phrase, and the estimate is the smaller mistake.
const TRUSTED_SHIFT: f64 = 2.0;
/// The model marks where a letter is recognised, not how long it is held, s.
const TAIL: f64 = 0.2;

/// Times the words of every interpolated line and returns how many lines were changed.
/// `samples` is the whole track from its start; `emissions` runs the model on a piece of it.
/// Lines the model could not place keep their estimate.
pub fn align_lines<E>(
    lines: &mut [Line],
    samples: &[f32],
    vocab: &Vocab,
    mut emissions: impl FnMut(&[f32]) -> Result<Emissions, E>,
) -> Result<usize, E> {
    let mut changed = 0;
    for index in 0..lines.len() {
        let next = lines[index + 1..].iter().find(|line| matches!(line, Line::Words { .. })).map(Line::start);
        let Line::Words { t, e, w, i } = &mut lines[index] else { continue };
        if !*i || w.is_empty() {
            continue;
        }
        let track_end = samples.len() as f64 / SAMPLE_RATE as f64;
        let from = (*t - BEFORE).max(0.0);
        let limit = next.unwrap_or(track_end);
        let to = (limit + AFTER).min(*t + (3.0 * (*e - *t)).max(LONGEST)).min(track_end);
        let Some(piece) = samples.get((from * SAMPLE_RATE as f64) as usize..(to * SAMPLE_RATE as f64) as usize) else {
            continue;
        };
        let words: Vec<Vec<usize>> = w.iter().map(|word| vocab.letters(&word.x)).collect();
        // a line of digits or of another alphabet has nothing to listen for
        if words.iter().all(Vec::is_empty) || piece.len() < SAMPLE_RATE / 4 {
            continue;
        }
        let Some(spans) = ctc::align(&emissions(&normalized(piece))?, &words, vocab) else { continue };
        let times: Vec<(f64, f64)> =
            spans.iter().map(|&(a, b)| (from + a as f64 * FRAME, from + (b + 1) as f64 * FRAME)).collect();
        if times.iter().zip(w.iter()).any(|(time, word)| (time.0 - word.s).abs() > TRUSTED_SHIFT) {
            continue;
        }
        let line_end = limit.max(*t);
        for (k, word) in w.iter_mut().enumerate() {
            // the fill runs to the next word, but not through a pause inside the line
            let reach = times.get(k + 1).map_or(line_end, |next| next.0);
            word.s = mf_lyrics::lrc::round3(times[k].0.max(*t));
            word.e = mf_lyrics::lrc::round3((times[k].1 + TAIL).min(reach)).max(word.s);
            word.p = None;
        }
        *e = w.last().map_or(*e, |word| word.e);
        *i = false;
        changed += 1;
    }
    Ok(changed)
}

/// Zero mean, unit variance: how these models were trained.
fn normalized(samples: &[f32]) -> Vec<f32> {
    let count = samples.len() as f32;
    let mean = samples.iter().sum::<f32>() / count;
    let deviation = (samples.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / count).sqrt() + 1e-7;
    samples.iter().map(|x| (x - mean) / deviation).collect()
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use mf_lyrics::lrc::build_from_timed_lines;

    use super::*;

    const VOCAB: &str = r#"{"<pad>":0,"|":1,"a":2,"b":3,"c":4}"#;

    /// A model that hears each letter at the given time of the track.
    fn hears(at: &'static [(f64, usize)], from: f64) -> impl FnMut(&[f32]) -> Result<Emissions, Infallible> {
        move |piece| {
            let frames = piece.len() / 320;
            let mut data = vec![-9.0f32; frames * 5];
            for frame in 0..frames {
                let time = from + frame as f64 * FRAME;
                let letter = at.iter().find(|(t, _)| (time - t).abs() < FRAME * 0.6).map_or(0, |(_, l)| *l);
                data[frame * 5 + letter] = -0.01;
            }
            Ok(Emissions::new(data, 5))
        }
    }

    fn line() -> Vec<Line> {
        build_from_timed_lines(&[(1.0, "a b c".to_owned())], 10.0)
    }

    #[test]
    fn words_move_to_where_they_are_sung() {
        let mut lines = line();
        let vocab = Vocab::from_json(VOCAB).unwrap();
        let heard = hears(&[(1.2, 2), (1.6, 1), (2.0, 3), (2.4, 1), (2.6, 4)], 0.4);
        assert_eq!(align_lines(&mut lines, &vec![0.1; 160_000], &vocab, heard).unwrap(), 1);
        let Line::Words { w, i, .. } = &lines[0] else { panic!() };
        assert!(!i);
        for (word, sung) in w.iter().zip([1.2, 2.0, 2.6]) {
            assert!((word.s - sung).abs() < 0.03, "{} at {}", word.x, word.s);
        }
        assert!(w.windows(2).all(|pair| pair[0].e <= pair[1].s));
    }

    #[test]
    fn a_line_heard_too_far_away_keeps_its_estimate() {
        let mut lines = line();
        let vocab = Vocab::from_json(VOCAB).unwrap();
        let heard = hears(&[(6.0, 2), (6.2, 1), (6.4, 3), (6.6, 1), (6.8, 4)], 0.4);
        assert_eq!(align_lines(&mut lines, &vec![0.1; 160_000], &vocab, heard).unwrap(), 0);
        assert_eq!(lines, line());
    }

    #[test]
    fn a_line_past_the_recording_or_without_known_letters_is_left_alone() {
        let vocab = Vocab::from_json(VOCAB).unwrap();
        let mut late = build_from_timed_lines(&[(50.0, "a b".to_owned()), (1.0, "123".to_owned())], 60.0);
        let before = late.clone();
        assert_eq!(align_lines(&mut late, &vec![0.1; 160_000], &vocab, hears(&[], 0.0)).unwrap(), 0);
        assert_eq!(late, before);
    }
}
