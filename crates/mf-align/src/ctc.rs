//! CTC forced alignment: the text is known, only the moment of each letter is not.
use std::collections::HashMap;

use unicode_normalization::UnicodeNormalization;

/// Letters a model can hear: its vocab.json.
pub struct Vocab {
    ids: HashMap<char, usize>,
    blank: usize,
    separator: Option<usize>,
    upper: bool,
}

impl Vocab {
    /// None: not a character vocabulary with a `<pad>` blank.
    pub fn from_json(json: &str) -> Option<Self> {
        let all: HashMap<String, usize> = serde_json::from_str(json).ok()?;
        let blank = *all.get("<pad>").or_else(|| all.get("[PAD]"))?;
        let mut ids: HashMap<char, usize> = all
            .iter()
            .filter_map(|(token, id)| {
                let mut chars = token.chars();
                chars.next().filter(|_| chars.next().is_none()).map(|c| (c, *id))
            })
            .collect();
        let separator = ids.remove(&'|');
        ids.remove(&'-');
        Some(Self { blank, separator, upper: ids.contains_key(&'A'), ids })
    }

    /// Ids of the letters of a word; an unknown accent falls back to its base letter, the rest is dropped.
    pub fn letters(&self, word: &str) -> Vec<usize> {
        let word = word.replace('’', "'");
        let word = if self.upper { word.to_uppercase() } else { word.to_lowercase() };
        word.nfc()
            .filter_map(|c| self.ids.get(&c).or_else(|| self.ids.get(&std::iter::once(c).nfd().next()?)).copied())
            .collect()
    }
}

/// Log-probability of every letter in every frame.
pub struct Emissions {
    data: Vec<f32>,
    letters: usize,
}

impl Emissions {
    /// `data` is frames × letters.
    pub fn new(data: Vec<f32>, letters: usize) -> Self {
        Self { data, letters }
    }

    /// The same from the raw output of a model.
    pub fn from_logits(mut data: Vec<f32>, letters: usize) -> Self {
        for frame in data.chunks_mut(letters.max(1)) {
            let max = frame.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let sum = frame.iter().map(|x| (x - max).exp()).sum::<f32>().ln() + max;
            frame.iter_mut().for_each(|x| *x -= sum);
        }
        Self::new(data, letters)
    }

    fn frames(&self) -> usize {
        self.data.len().checked_div(self.letters).unwrap_or(0)
    }
}

/// First and last frame of each word. None: the text does not fit into the frames.
/// A word without known letters (a number) takes the frame after the previous word.
pub fn align(emissions: &Emissions, words: &[Vec<usize>], vocab: &Vocab) -> Option<Vec<(usize, usize)>> {
    // blank, letter, blank, letter, …, blank; every letter remembers its word
    let mut states: Vec<(usize, Option<usize>)> = vec![(vocab.blank, None)];
    for (index, word) in words.iter().enumerate() {
        if let Some(separator) = vocab.separator.filter(|_| states.len() > 1 && !word.is_empty()) {
            states.extend([(separator, None), (vocab.blank, None)]);
        }
        for &letter in word {
            states.extend([(letter, Some(index)), (vocab.blank, None)]);
        }
    }
    let (frames, count) = (emissions.frames(), states.len());
    if count < 3 || frames < count / 2 || states.iter().any(|(letter, _)| *letter >= emissions.letters) {
        return None;
    }
    let mut best = vec![f32::NEG_INFINITY; count];
    // how many states back the best path came from
    let mut steps = vec![0u8; frames * count];
    for frame in 0..frames {
        let heard = &emissions.data[frame * emissions.letters..][..emissions.letters];
        // downwards: best[s - 1] and best[s - 2] are still the previous frame's
        for s in (0..count).rev() {
            let (mut score, mut step) = if frame == 0 {
                (if s < 2 { 0.0 } else { f32::NEG_INFINITY }, 0)
            } else {
                (best[s], 0)
            };
            if frame > 0 {
                if s >= 1 && best[s - 1] > score {
                    (score, step) = (best[s - 1], 1);
                }
                // the blank between two letters may be skipped unless they are the same letter
                if s >= 2 && s % 2 == 1 && states[s].0 != states[s - 2].0 && best[s - 2] > score {
                    (score, step) = (best[s - 2], 2);
                }
            }
            best[s] = score + heard[states[s].0];
            steps[frame * count + s] = step;
        }
    }
    let mut s = if best[count - 1] > best[count - 2] { count - 1 } else { count - 2 };
    if best[s] == f32::NEG_INFINITY {
        return None;
    }
    let mut spans: Vec<Option<(usize, usize)>> = vec![None; words.len()];
    for frame in (0..frames).rev() {
        if let Some(word) = states[s].1 {
            spans[word] = Some((frame, spans[word].map_or(frame, |span| span.1)));
        }
        s -= usize::from(steps[frame * count + s]);
    }
    let mut after = 0;
    Some(
        spans
            .into_iter()
            .map(|span| {
                let span = span.unwrap_or((after, after));
                after = (span.1 + 1).min(frames - 1);
                span
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab() -> Vocab {
        Vocab::from_json(r#"{"<pad>":0,"|":1,"A":2,"B":3,"E":4}"#).unwrap()
    }

    /// One letter id per frame, heard clearly.
    fn heard(frames: &[usize]) -> Emissions {
        let mut data = vec![0.0; frames.len() * 5];
        frames.iter().enumerate().for_each(|(frame, letter)| data[frame * 5 + letter] = 10.0);
        Emissions::from_logits(data, 5)
    }

    #[test]
    fn letters_follow_the_alphabet_of_the_model() {
        assert_eq!(vocab().letters("Bé, "), [3, 4]);
        assert!(vocab().letters("2024").is_empty());
        assert!(Vocab::from_json(r#"{"a":1}"#).is_none());
    }

    #[test]
    fn accents_and_cyrillic_are_letters_too() {
        let portuguese = Vocab::from_json(r#"{"<pad>":0,"|":1,"c":2,"a":3,"o":4,"\u00e7":5,"\u00e3":6}"#).unwrap();
        assert_eq!(portuguese.letters("Ação!"), [3, 5, 6, 4]);
        // ё falls back to е where a model does not have it
        let russian = Vocab::from_json(r#"{"<pad>":0,"|":1,"е":2,"щ":3}"#).unwrap();
        assert_eq!(russian.letters("Ещё"), [2, 3, 2]);
    }

    #[test]
    fn words_get_the_frames_where_they_are_heard() {
        let words = [vec![2, 3], vec![4]];
        assert_eq!(align(&heard(&[0, 0, 2, 0, 3, 3, 1, 0, 0, 4, 0]), &words, &vocab()), Some(vec![(2, 5), (9, 9)]));
    }

    #[test]
    fn a_doubled_letter_needs_the_blank_between() {
        assert_eq!(align(&heard(&[2, 2, 0, 2]), &[vec![2, 2]], &vocab()), Some(vec![(0, 3)]));
    }

    #[test]
    fn a_word_without_letters_sits_after_the_previous_one() {
        let words = [vec![2], vec![], vec![3]];
        assert_eq!(align(&heard(&[2, 0, 1, 0, 3]), &words, &vocab()), Some(vec![(0, 0), (1, 1), (4, 4)]));
    }

    #[test]
    fn text_longer_than_the_audio_is_refused() {
        assert_eq!(align(&heard(&[2, 3]), &[vec![2, 3, 4, 2, 3]], &vocab()), None);
        assert_eq!(align(&heard(&[]), &[vec![2]], &vocab()), None);
    }
}
