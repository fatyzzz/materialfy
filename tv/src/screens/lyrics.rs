//! Lyrics that move with the song. In the animated style, the desktop's "spicy": the sung line grows, each word rises and glows
//! while it lasts, the neighbors get smaller and blurred, and the scroll pulls one line after the other.
use anyhow::Result;
use sdl2::rect::Rect;

use super::pieces::{Stage, rect_of};
use super::theme::{TEXT, mix};
use super::{Interface, Pace};
use crate::settings::Item;
use crate::app_data::{Lyrics, Verse};
use crate::drawing::{Weight, Painter, with_alpha};
use std::time::Instant;

/// The sung line relative to the chosen size, and the others relative to it.
const GROWS: f32 = 1.12;
const NEIGHBOR: f32 = 0.79;
/// Into how many pieces to cut a word that doesn't fit on the line.
const CHUNKS: usize = 12;
/// Strength of the line after the sung one.
const NEXT: f32 = 0.58;
/// The scroll leaves a bit early, so the line arrives together with the voice.
const LEAD_MS: u32 = 240;
/// Each line below starts moving this much after the one above.
const CASCADE_S: f32 = 0.028;
/// The line that ended still finishes its last word's wave.
const GOODBYE_S: f32 = 0.3;

struct WordAt {
    text: String,
    /// in seconds; equal when the source only has line timing
    home: f32,
    end: f32,
    x: i32,
    width: i32,
}

/// One screen line; a long verse becomes more than one.
#[derive(Default)]
struct RowAt {
    text: String,
    words: Vec<WordAt>,
}

/// Where each verse is now; they all run to the same place, each in its own time.
#[derive(Clone, Copy, Default)]
struct Motion {
    scroll: f32,
    size: f32,
    strength: f32,
    /// a pause without vocals only takes space while it lasts
    opens: f32,
}

/// The lyrics already wrapped for the current size and width.
#[derive(Default)]
pub struct LyricsView {
    cache_key: (String, u16, i32),
    verses: Vec<Vec<RowAt>>,
    steps_y: Vec<Motion>,
    arrived: Option<Instant>,
    hit: (usize, Option<Instant>),
    sung_part: (Option<usize>, Option<Instant>),
}

/// Verse being sung now; None before the first or in lyrics without timing.
pub fn current_verse(lyrics: &Lyrics, ms: u32) -> Option<usize> {
    lyrics.verses.partition_point(|v| v.start_ms <= ms).checked_sub(1).filter(|_| lyrics.synced)
}

fn softness(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Rises fast when the word starts, holds while it lasts and comes down after. From 0 to 1.
fn wave(word: &WordAt, now: f32) -> f32 {
    let lasts = word.end - word.home;
    let home = word.home - 0.015;
    let rise = (lasts * 0.62).clamp(0.13, 0.22);
    let lowered = word.end.max(home + rise);
    if now < lowered { softness((now - home) / rise) } else { 1.0 - softness((now - lowered) / 0.21) }
}

/// On a long note each letter has its own wave, one after the other.
fn letter_wave(word: &WordAt, i: usize, count: usize, now: f32) -> f32 {
    let lasts = word.end - word.home;
    let home = word.home + i as f32 / (count - 1).max(1) as f32 * lasts * 0.4;
    let end = (home + lasts.max(1.0)).min(word.end + 0.3);
    let x = (now - home) / (end - home).max(0.01);
    if (0.0..=1.0).contains(&x) { (std::f32::consts::PI * x).sin() } else { 0.0 }
}

/// Only scripts where separated letters are still correct.
fn can_spell(word: &WordAt) -> bool {
    let text = word.text.trim_end();
    word.end - word.home >= 0.95
        && (3..=14).contains(&text.chars().count())
        && text.chars().all(|c| c.is_ascii_alphabetic() || matches!(c, '\'' | '’' | '-' | 'À'..='ɏ' | 'Ѐ'..='ӿ'))
}

/// Japanese and Chinese have no spaces: the line arrives as a single word, which wouldn't fit. Cuts it and splits the time.
fn slice_words(home: u32, end: u32, word: &str, chunks: usize) -> Vec<(u32, u32, String)> {
    let letters: Vec<char> = word.chars().collect();
    let at = |i: usize| home + (end.saturating_sub(home) as usize * i / letters.len().max(1)) as u32;
    let step = letters.len().div_ceil(chunks).max(1);
    letters.chunks(step).enumerate().map(|(i, c)| (at(i * step), at(i * step + c.len()), c.iter().collect())).collect()
}

fn wrap(p: &mut Painter, verse: &Verse, px: u16, max: i32) -> Vec<RowAt> {
    let loose_ones: Vec<(u32, u32, String)>;
    let words = if verse.words.is_empty() {
        loose_ones = verse.text.split_whitespace().map(|p| (0, 0, format!("{p} "))).collect();
        &loose_ones
    } else {
        &verse.words
    };
    let words = words.iter().flat_map(|(home, end, word)| {
        let chunks = if p.measure_text(word.trim_end(), px, Weight::Bold) > max { CHUNKS } else { 1 };
        slice_words(*home, *end, word, chunks)
    });
    let words: Vec<_> = words.collect();
    let mut lines = vec![RowAt::default()];
    for (home, end, word) in &words {
        let current = lines.last_mut().unwrap();
        let (mut x, mut along) = (p.measure_text(&current.text, px, Weight::Bold), format!("{}{word}", current.text));
        if p.measure_text(along.trim_end(), px, Weight::Bold) > max && !current.text.is_empty() {
            (x, along) = (0, word.clone());
            lines.push(RowAt::default());
        }
        let width = p.measure_text(word.trim_end(), px, Weight::Bold);
        let current = lines.last_mut().unwrap();
        current.text = along;
        current.words.push(WordAt { text: word.trim_end().into(), home: *home as f32 / 1000.0, end: *end as f32 / 1000.0, x, width });
    }
    lines
}

/// Measures of a lyrics size.
#[derive(Clone, Copy)]
struct Body {
    px: u16,
    tall: i32,
    gap: i32,
    animated: bool,
}

impl Interface {
    /// Draws the lyrics inside `area`, with the sung verse near the top third.
    pub(super) fn draw_lyrics(&mut self, c: &mut Stage, screen: &mut LyricsView, lyrics: &Lyrics, id: &str, ms: u32, duration_ms: u32, area: Rect, focus: Option<usize>) -> Result<()> {
        let animated = self.settings.lyrics_animated();
        let base = self.settings.lyrics_size();
        let px = if animated && lyrics.synced { (f32::from(base) * GROWS) as u16 } else { base };
        let body = Body { px, tall: i32::from(px) * 5 / 4, gap: i32::from(base) * if animated { 11 } else { 10 } / 20, animated: animated && lyrics.synced };
        let cache_key = (id.to_owned(), px, area.width() as i32);
        let new = screen.cache_key != cache_key;
        if new {
            let verses: Vec<_> = lyrics.verses.iter().map(|v| wrap(c.p, v, px, area.width() as i32)).collect();
            let steps_y = vec![Motion { size: 1.0, opens: 1.0, ..Default::default() }; verses.len()];
            *screen = LyricsView { verses, steps_y, cache_key, arrived: Some(Instant::now()), ..Default::default() };
        }
        let current = current_verse(lyrics, ms);
        if screen.sung_part.0 != current {
            screen.sung_part = (current, Some(Instant::now()));
        }
        self.move_lyrics(c, screen, lyrics, ms, duration_ms, area, focus, body, new);
        let before = c.p.clip_within(rect_of(area.x - 28, area.y, area.width() as i32 + 56, area.height() as i32));
        let mut total_of = 0.0;
        for i in 0..screen.verses.len() {
            let tall = height(&screen.verses[i], &screen.steps_y[i], body);
            let y = area.y as f32 + area.height() as f32 / 3.0 + total_of - screen.steps_y[i].scroll;
            total_of += tall;
            if y + tall > area.y as f32 && y < area.bottom() as f32 {
                self.draw_verse(c, screen, lyrics, i, ms, y, area, focus, body)?;
            }
        }
        c.p.clip_to(before);
        Ok(())
    }

    /// Takes each verse to the place, size and strength it should have now.
    fn move_lyrics(&mut self, c: &Stage, screen: &mut LyricsView, lyrics: &Lyrics, ms: u32, duration_ms: u32, area: Rect, focus: Option<usize>, body: Body, new: bool) {
        let current = screen.sung_part.0;
        let target_ms = focus.or_else(|| if body.animated { current_verse(lyrics, ms + LEAD_MS) } else { current });
        let marker = target_ms.unwrap_or(0).min(screen.verses.len());
        if screen.hit.0 != marker {
            screen.hit = (marker, Some(Instant::now()));
        }
        let until = |steps_y: &[Motion], n: usize| screen.verses[..n].iter().zip(steps_y).map(|(l, a)| height(l, a, body)).sum::<f32>();
        let hit = if lyrics.synced {
            until(&screen.steps_y, marker)
        } else {
            // lyrics without timing come down along with the song
            (until(&screen.steps_y, screen.verses.len()) - area.height() as f32 * 2.0 / 3.0).max(0.0) * ms as f32 / duration_ms.max(1) as f32
        };
        let since = screen.hit.1.map_or(9.0, |at| at.elapsed().as_secs_f32());
        let moving = std::cell::Cell::new(false);
        for (i, walk) in screen.steps_y.iter_mut().enumerate() {
            let far = i.abs_diff(marker) > 14;
            let hurry = |strength: f32| if new || far { 1.0 } else { 1.0 - (-c.dt * strength).exp() };
            let go = |value: &mut f32, hit: f32, strength: f32, slack: f32| {
                *value += (hit - *value) * hurry(strength);
                if (hit - *value).abs() < slack { *value = hit } else if !far { moving.set(true) }
            };
            let in_turn = current == Some(i);
            let wait = if body.animated { (i + 1).saturating_sub(marker).min(7) as f32 * CASCADE_S } else { 0.0 };
            if since >= wait || new {
                go(&mut walk.scroll, hit, if body.animated { 9.5 } else { 7.0 }, 0.5);
            } else {
                moving.set(true);
            }
            // the next one already grows while the scroll brings it
            let highlight = in_turn || focus == Some(i) || body.animated && focus.is_none() && target_ms == Some(i);
            go(&mut walk.size, if body.animated && !highlight { NEIGHBOR } else { 1.0 }, 10.0, 0.002);
            go(&mut walk.strength, verse_strength(i, current, highlight, lyrics.synced), 11.0, 0.004);
            let is_blank = lyrics.verses[i].text.is_empty() && body.animated;
            go(&mut walk.opens, if is_blank && !in_turn && focus.is_none() { 0.0 } else { 1.0 }, 9.0, 0.004);
        }
        if moving.get() {
            self.set_pace(Pace::Lively);
        }
    }

    fn draw_verse(&mut self, c: &mut Stage, screen: &LyricsView, lyrics: &Lyrics, i: usize, ms: u32, y: f32, area: Rect, focus: Option<usize>, body: Body) -> Result<()> {
        let (lines, walk, verse) = (&screen.verses[i], screen.steps_y[i], &lyrics.verses[i]);
        let marker = screen.hit.0;
        // new lyrics rise from the bottom, one line after the other
        let since = screen.arrived.map_or(9.0, |at| at.elapsed().as_secs_f32()) - 0.035 * i.saturating_sub(marker.saturating_sub(2)).min(14) as f32;
        let entered = if body.animated { 1.0 - (1.0 - (since / 0.48).clamp(0.0, 1.0)).powi(3) } else { 1.0 };
        if entered < 1.0 {
            self.set_pace(Pace::Lively);
        }
        let y = y + (1.0 - entered) * f32::from(body.px) * 1.1;
        // fades near the edges; a two-line verse fades as one, otherwise half a sentence is left
        let vanish = (area.height() as f32 / 8.0).min(70.0);
        let block = (lines.len() as i32 * body.tall) as f32;
        let edge = ((y - area.y as f32).min(area.bottom() as f32 - y - block) / vanish).clamp(0.0, 1.0);
        let singing = screen.sung_part.0 == Some(i);
        let edge = if singing { edge.max(0.6) } else if edge < 0.25 { 0.0 } else { edge } * entered;
        if verse.text.is_empty() {
            let now = singing.then_some((ms, verse));
            return self.pause(c, area.x, y + body.tall as f32 / 2.0, body, now, edge * walk.opens.powi(4));
        }
        if focus == Some(i) {
            c.p.rounded(rect_of(area.x - 26, y as i32 - 8, area.width() as i32 + 52, block as i32 + 20), 24, with_alpha(self.theme.primary, 0.2 * edge))?;
        }
        let just_ended = screen.sung_part.1.is_some_and(|at| at.elapsed().as_secs_f32() < GOODBYE_S) && screen.sung_part.0 == Some(i + 1);
        // on the incoming one too: switching the way of drawing only when it's sung would make a jump
        let arriving = body.animated && focus.is_none() && i == marker;
        let by_word = lyrics.synced && !verse.words.is_empty() && self.settings.by_word() && (singing || arriving || body.animated && just_ended);
        // only an idle neighbor is blurred: when choosing a verse, all of them have to be readable
        let blur_px = if body.animated && self.settings.is_on(Item::LyricsBlur) && !singing && focus.is_none() && !by_word && i != marker { (body.px / 26) as u8 } else { 0 };
        for (j, line) in lines.iter().enumerate() {
            // shrinks around the verse's middle, aligned to the left
            let top = y + block / 2.0 + ((j as i32 * body.tall) as f32 - block / 2.0) * walk.size;
            if by_word {
                for word in &line.words {
                    self.draw_word(c, word, area.x as f32, top, walk, ms as f32 / 1000.0, edge, body)?;
                }
            } else {
                let full_height = if body.animated || !singing { TEXT } else { mix(TEXT, self.theme.primary, walk.strength) };
                c.p.loose_text(line.text.trim_end(), area.x as f32, top, walk.size, body.px, with_alpha(full_height, walk.strength * edge), blur_px)?;
            }
        }
        Ok(())
    }

    fn draw_word(&mut self, c: &mut Stage, word: &WordAt, x0: f32, y: f32, walk: Motion, now: f32, edge: f32, body: Body) -> Result<()> {
        let done = ((now - word.home) / (word.end - word.home).max(0.001)).clamp(0.0, 1.0);
        let (px, x) = (f32::from(body.px), x0 + word.x as f32 * walk.size);
        if !body.animated {
            let color = with_alpha(self.theme.primary, edge);
            c.p.loose_text(&word.text, x, y, 1.0, body.px, with_alpha(TEXT, 0.55 * edge), 0)?;
            return c.p.swept_text(&word.text, (x, y), 1.0, body.px, color, 0, (done, 0.04), 0.0);
        }
        self.set_pace(Pace::Lively);
        let wave = wave(word, now);
        let jump = self.settings.lyrics_strength();
        let resting = if now >= word.end { 1.0 } else { 1.0 - 0.04 * jump };
        let jitter = if word.end - word.home >= 0.95 && wave > 0.85 { 0.014 * jump * ((now - word.home) * 14.0).sin() } else { 0.0 };
        let width = word.width as f32;
        // a long word grows less: what spills to the sides can't eat the space to its neighbor
        let grows = 0.06_f32.min(0.15 * px / width.max(1.0)) * jump;
        let size = walk.size * (resting + (1.0 + grows - resting) * wave + jitter);
        // grows around its own middle and rises along
        let x = x - width * (size - walk.size) / 2.0;
        let y = y - body.tall as f32 * (size - walk.size) / 2.0 + px * jump * if now < word.end { 0.014 - 0.102 * wave } else { -0.088 * wave };
        let color = with_alpha(TEXT, edge);
        let feather = (px * 0.72 / width.max(1.0)).clamp(0.2, 0.62);
        // part of the strength the line had as a neighbor, otherwise it would suddenly dim on arrival
        let dim = NEXT - (NEXT - 0.44) * ((walk.strength - NEXT) / (1.0 - NEXT)).clamp(0.0, 1.0);
        if !can_spell(word) {
            if wave > 0.02 {
                c.p.swept_text(&word.text, (x, y), size, body.px, with_alpha(self.theme.primary, (0.6 * wave * jump).min(0.9) * edge), (body.px / 8) as u8, (done, feather), 0.0)?;
            }
            return c.p.swept_text(&word.text, (x, y), size, body.px, color, 0, (done, feather), dim);
        }
        let lasts = word.end - word.home;
        let boost = (if lasts > 2.0 { (lasts / 2.0).sqrt() } else { (lasts / 2.0).powi(3) } * 0.6).min(1.2);
        let letters: Vec<char> = word.text.chars().collect();
        let (mut before, mut moved) = (String::new(), 0);
        let lit_edge = -feather + done * (1.0 + 2.0 * feather);
        for (i, lyrics) in letters.iter().enumerate() {
            before.push(*lyrics);
            let until = c.p.measure_text(&before, body.px, Weight::Bold);
            let (from, broad) = (moved as f32, (until - moved).max(1) as f32);
            moved = until;
            let pulse = letter_wave(word, i, letters.len(), now);
            let opens = (i as f32 - (letters.len() - 1) as f32 / 2.0) / (letters.len() as f32 / 2.0);
            let xl = x + from * size + 0.07 * boost.min(1.0) * px * opens * pulse;
            let yl = y - 0.05 * boost * jump * px * pulse;
            let largest = size * (1.0 + 0.07 * boost * jump * pulse);
            // the same edge as the whole word, seen from here
            let lit_side = softness((lit_edge + feather - (from + broad / 2.0) / width.max(1.0)) / (2.0 * feather));
            let text = lyrics.to_string();
            if pulse > 0.02 {
                c.p.loose_text(&text, xl, yl, largest, body.px, with_alpha(self.theme.primary, 0.7 * pulse * lit_side * edge), (body.px / 8) as u8)?;
            }
            c.p.loose_text(&text, xl, yl, largest, body.px, with_alpha(TEXT, (dim + (1.0 - dim) * lit_side) * edge), 0)?;
        }
        Ok(())
    }

    /// Three shapes that fill up and breathe while nobody sings.
    fn pause(&mut self, c: &mut Stage, x: i32, y: f32, body: Body, now: Option<(u32, &Verse)>, edge: f32) -> Result<()> {
        if edge <= 0.01 {
            return Ok(());
        }
        let seconds = now.map_or(0.0, |(ms, _)| ms as f32 / 1000.0);
        let done = now.map_or(0.0, |(ms, v)| 3.0 * (ms - v.start_ms) as f32 / v.end_ms.saturating_sub(v.start_ms).max(1) as f32);
        let breath = if body.animated { 1.0 + 0.09 * (seconds * std::f32::consts::TAU / 1.9).sin() } else { 1.0 };
        let step = i32::from(body.px) * 3 / 4;
        let side = (f32::from(body.px) * if body.animated { 0.52 } else { 0.34 } * breath) as i32;
        for i in 0..3 {
            let full = (done - i as f32).clamp(0.0, 1.0);
            let color = mix(with_alpha(TEXT, 0.34 * edge), with_alpha(if body.animated { TEXT } else { self.theme.primary }, edge), full);
            let area = rect_of(x + i * step + (step - side) / 2, y as i32 - side / 2, side, side);
            if body.animated {
                c.p.cookie(area, f64::from(seconds) * if i == 1 { -40.0 } else { 50.0 }, color)?;
            } else {
                c.p.rounded(area, side / 2, color)?;
            }
        }
        Ok(())
    }
}

fn height(lines: &[RowAt], walk: &Motion, body: Body) -> f32 {
    (lines.len() as i32 * body.tall + body.gap) as f32 * walk.opens
}

/// Close to what is sung reads well; far away fades, but not to the point of looking like dirt.
fn verse_strength(i: usize, current: Option<usize>, highlight: bool, synced: bool) -> f32 {
    match current {
        _ if highlight => 1.0,
        _ if !synced => 0.9,
        Some(a) if i < a => (0.46 - 0.05 * (a - i - 1) as f32).max(0.3),
        Some(a) => (NEXT - 0.045 * (i - a - 1) as f32).max(0.36),
        None => 0.62,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyrics_follow_the_song_by_verse_and_word() {
        let verse = |start_ms| Verse { start_ms, text: "a".into(), ..Default::default() };
        let mut lyrics = Lyrics { verses: vec![verse(1000), verse(2000)], synced: true, ..Default::default() };
        assert_eq!([500, 1000, 2500].map(|ms| current_verse(&lyrics, ms)), [None, Some(0), Some(1)]);
        lyrics.synced = false;
        assert_eq!(current_verse(&lyrics, 2500), None);
    }

    #[test]
    fn a_line_without_spaces_is_sliced_and_its_time_split() {
        assert_eq!(slice_words(1000, 2000, "夜に駆ける", 2), [(1000, 1600, "夜に駆".to_owned()), (1600, 2000, "ける".into())]);
        assert_eq!(slice_words(0, 500, "hi ", 1), [(0, 500, "hi ".to_owned())]);
    }

    #[test]
    fn a_word_rises_holds_and_falls() {
        let word = |text: &str, home, end| WordAt { text: text.into(), home, end, x: 0, width: 100 };
        let short = word("hi", 1.0, 1.5);
        assert_eq!((wave(&short, 0.9), wave(&short, 1.4), wave(&short, 1.8)), (0.0, 1.0, 0.0));
        assert!((0.1..0.9).contains(&wave(&short, 1.1)));
        // a long note separates its letters; a short word, with digits or in another script, doesn't
        assert!(can_spell(&word("coração", 0.0, 1.2)));
        assert!(![("coração", 0.5), ("99999", 2.0), ("夜に駆ける", 2.0)].iter().any(|(t, end)| can_spell(&word(t, 0.0, *end))));
        let long = word("love", 0.0, 2.0);
        assert!(letter_wave(&long, 0, 4, 0.3) > letter_wave(&long, 3, 4, 0.3), "the first one leads");
    }
}
