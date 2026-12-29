//! One song coming in while the other goes out. The end of the playing one is read ahead and kept here; when the next
//! arrives, the two go out summed.
use std::collections::VecDeque;
use std::f32::consts::FRAC_PI_2;

/// How much the kept ending may exceed the setting before giving up: the next song didn't come.
const SLACK_MS: u32 = 3_000;
/// Less than this can't be noticed.
const MINIMUM_MS: u32 = 500;
const SAMPLES_PER_MS: u32 = 88;

/// Where in the song the packet is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Moment {
    /// changes with every song that starts
    pub track: u64,
    pub position_now: u32,
    pub duration_ms: u32,
    /// the next one is already loaded and follows without a gap
    pub next_follows: bool,
    /// it is the DJ talking, which never mixes with anything
    pub talking: bool,
}

#[derive(Default)]
pub struct Crossfade {
    ending: VecDeque<i16>,
    collecting: bool,
    /// size of the mix going out
    total: usize,
    track: u64,
}

impl Crossfade {
    pub fn cut_short(&mut self) {
        self.ending.clear();
        self.collecting = false;
    }

    pub fn kept_ms(&self) -> u32 {
        if self.collecting { self.ending.len() as u32 / SAMPLES_PER_MS } else { 0 }
    }

    /// Takes a piece of what is kept: the speaker can't go silent while the next song doesn't arrive.
    pub fn take_ahead(&mut self, ms: u32) -> Vec<i16> {
        let amount = if self.collecting { ((ms * SAMPLES_PER_MS) as usize).min(self.ending.len()) & !1 } else { 0 };
        self.ending.drain(..amount).collect()
    }

    /// Takes what the player sent and returns what goes to the speaker.
    pub fn pass_through(&mut self, mut pcm: Vec<i16>, dot: Moment, length_ms: u32) -> Vec<i16> {
        let swapped = std::mem::replace(&mut self.track, dot.track) != dot.track;
        let near_end = dot.duration_ms > length_ms * 3 && dot.duration_ms.saturating_sub(dot.position_now) <= length_ms;
        if swapped {
            if self.collecting && self.ending.len() >= (MINIMUM_MS * SAMPLES_PER_MS) as usize && !dot.talking {
                (self.collecting, self.total) = (false, self.ending.len());
                log::info!("crossfade of {} ms", self.total as u32 / SAMPLES_PER_MS);
            } else {
                self.cut_short();
            }
        } else if self.collecting && !near_end {
            // someone jumped back in the middle of the wait
            self.cut_short();
        }
        let begin = length_ms >= MINIMUM_MS && near_end && dot.next_follows && !dot.talking && self.ending.is_empty();
        if self.collecting || begin {
            self.collecting = true;
            self.ending.extend(pcm);
            if self.kept_ms() <= length_ms + SLACK_MS {
                return Vec::new();
            }
            self.collecting = false;
            return self.ending.drain(..).collect();
        }
        for pair in pcm.as_chunks_mut::<2>().0 {
            if self.ending.len() < 2 {
                break;
            }
            // constant loudness to the ear: sine and cosine, not two straight lines
            let moved = 1.0 - self.ending.len() as f32 / self.total as f32;
            let (enters, leaving) = (moved * FRAC_PI_2).sin_cos();
            for sample in pair {
                let old = self.ending.pop_front().unwrap_or_default();
                *sample = (f32::from(*sample) * enters + f32::from(old) * leaving).clamp(-32768.0, 32767.0) as i16;
            }
        }
        pcm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: usize = 88_000;

    fn dot(track: u64, position_now: u32) -> Moment {
        Moment { track, position_now, duration_ms: 60_000, next_follows: true, talking: false }
    }

    fn with_kept_ending() -> Crossfade {
        let mut t = Crossfade::default();
        assert_eq!(t.pass_through(vec![8_000; 200], dot(1, 10_000), 2_000).len(), 200, "mid-song it goes straight through");
        assert!(t.pass_through(vec![8_000; SECOND], dot(1, 58_500), 2_000).is_empty());
        t
    }

    #[test]
    fn the_old_song_leaves_and_the_new_one_enters_smoothly() {
        let mut t = with_kept_ending();
        let came_out = t.pass_through(vec![8_000; SECOND + 100], dot(2, 0), 2_000);
        assert_eq!(came_out.len(), SECOND + 100);
        assert!((came_out[0] - 8_000).abs() < 50 && came_out[SECOND] == 8_000);
        assert!(came_out.windows(3).all(|w| (w[2] - w[0]).abs() < 50));
        assert_eq!(t.pass_through(vec![5; 10], dot(2, 1_000), 2_000), vec![5; 10], "acabou: passa direto");
    }

    #[test]
    fn nothing_is_held_without_a_next_song_or_with_the_dj() {
        for breaker in [Moment { next_follows: false, ..dot(1, 59_000) }, Moment { talking: true, ..dot(1, 59_000) }] {
            assert_eq!(Crossfade::default().pass_through(vec![1; 10], breaker, 2_000).len(), 10);
        }
        assert_eq!(Crossfade::default().pass_through(vec![1; 10], dot(1, 59_000), 0).len(), 10, "desligada");
        let short = Moment { duration_ms: 5_000, ..dot(1, 4_000) };
        assert_eq!(Crossfade::default().pass_through(vec![1; 10], short, 2_000).len(), 10);
    }

    #[test]
    fn everything_comes_back_when_the_next_song_does_not_arrive() {
        let mut t = with_kept_ending();
        let mut came_out = 0;
        for _ in 0..6 {
            came_out += t.pass_through(vec![1; SECOND], dot(1, 59_500), 2_000).len();
        }
        assert_eq!(came_out + t.ending.len(), 7 * SECOND, "nenhuma amostra se perde");
        assert!(came_out > 0);
    }

    #[test]
    fn jumping_back_or_cutting_drops_the_ending() {
        let mut t = with_kept_ending();
        assert_eq!(t.pass_through(vec![3; 10], dot(1, 5_000), 2_000), vec![3; 10]);
        let mut t = with_kept_ending();
        t.cut_short();
        assert_eq!(t.pass_through(vec![3; 10], dot(2, 0), 2_000), vec![3; 10]);
    }

    #[test]
    fn the_kept_part_can_play_while_waiting() {
        let mut t = with_kept_ending();
        assert_eq!(t.take_ahead(100).len(), 8_800);
        assert_eq!(t.kept_ms(), 900);
    }
}
