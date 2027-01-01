//! Латиница под строкой текста: ромадзи, пиньинь, корейский и прочие письменности.
//! Перенесено из Sonora (sonora-core, crates/lyrics; GPL-3.0-or-later, Copyright (C) 2026 Sonora Contributors):
//! japanese.rs без изменений в логике, здесь — определение письменности и сборка строки.
use std::collections::HashMap;

use deunicode::deunicode_char;
use pinyin::ToPinyin as _;
use unicode_normalization::char::is_combining_mark;

use crate::Line;

mod japanese;

/// Самая длинная строка, которую переводим: японская читается заново после каждой смены письма, и цена
/// растёт с квадратом длины.
const LONGEST_LINE: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Script {
    Japanese,
    Chinese,
    Korean,
    Cyrillic,
    Greek,
    Arabic,
    Other,
}

/// Латиница для каждой строки текста, по индексам `lines`; "" — строке она не нужна (уже латиница, пауза).
/// Пусто — не нужна ни одной. `cyrillic: false` — кириллицу не трогать (интерфейс на русском).
/// Письменность берётся по всей песне: строка из одних иероглифов в японской песне читается по-японски.
pub fn romanize(lines: &[Line], cyrillic: bool) -> Vec<String> {
    let texts: Vec<String> = lines.iter().map(Line::text).collect();
    let Some(script) = detect(&texts).filter(|script| cyrillic || *script != Script::Cyrillic) else {
        return Vec::new();
    };
    let mut readings = japanese::Readings::default();
    let mut known: HashMap<&str, String> = HashMap::new();
    let out: Vec<String> = texts
        .iter()
        .map(|text| known.entry(text).or_insert_with(|| line(text, script, &mut readings)).clone())
        .collect();
    if out.iter().all(String::is_empty) { Vec::new() } else { out }
}

/// Японский, как только встретилась кана; иначе — письменность большинства нелатинских букв.
fn detect(texts: &[String]) -> Option<Script> {
    let mut counts: HashMap<Script, usize> = HashMap::new();
    for letter in texts.iter().flat_map(|text| text.chars()) {
        if japanese::kana(letter) {
            return Some(Script::Japanese);
        }
        if non_latin_letter(letter) {
            *counts.entry(system_of(letter)).or_default() += 1;
        }
    }
    // при равенстве порядок фиксирован, иначе он зависел бы от HashMap
    counts.into_iter().max_by_key(|(script, count)| (*count, std::cmp::Reverse(*script as u8))).map(|(script, _)| script)
}

fn line(text: &str, script: Script, readings: &mut japanese::Readings) -> String {
    if text.len() > LONGEST_LINE || !text.chars().any(non_latin_letter) {
        return String::new();
    }
    let romanized = tidy(&match script {
        Script::Japanese => japanese::romanize(text, readings),
        Script::Chinese => chinese(text),
        _ => universal(text),
    });
    if romanized == tidy(text) { String::new() } else { romanized }
}

fn system_of(letter: char) -> Script {
    match letter as u32 {
        0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af => {
            Script::Chinese
        }
        0x1100..=0x11ff | 0x3130..=0x318f | 0xa960..=0xa97f | 0xac00..=0xd7af | 0xd7b0..=0xd7ff => {
            Script::Korean
        }
        0x0400..=0x052f | 0x1c80..=0x1c8f | 0x2de0..=0x2dff | 0xa640..=0xa69f => {
            Script::Cyrillic
        }
        0x0370..=0x03ff | 0x1f00..=0x1fff => Script::Greek,
        0x0600..=0x06ff | 0x0750..=0x077f | 0x08a0..=0x08ff | 0xfb50..=0xfdff | 0xfe70..=0xfeff => {
            Script::Arabic
        }
        _ => Script::Other,
    }
}

fn universal(text: &str) -> String {
    let mut romanized = String::new();
    for letter in text.chars() {
        match non_latin_letter(letter) || non_latin_mark(letter) {
            true => romanized.push_str(deunicode_char(letter).unwrap_or("")),
            false => romanized.push(letter),
        }
    }
    romanized
}

/// Marks that open a group, so the word after them follows without a space. Straight quotes are
/// included since they open as often as they close.
const HUGS_NEXT: &str = "([{<\"'“‘";

/// Marks that open a group and so take a space before them after a word.
const OPENS: &str = "([{<“‘";

/// Writes Han characters as lowercase pinyin with tone marks, one spaced syllable each, and
/// full-width punctuation as its ASCII form so it hugs the syllable before it.
fn chinese(text: &str) -> String {
    let mut romanized = String::new();
    let mut after_break = false;
    for letter in text.chars() {
        if let Some(syllable) = letter.to_pinyin() {
            if romanized
                .chars()
                .next_back()
                .is_some_and(|last| !last.is_whitespace() && !HUGS_NEXT.contains(last))
            {
                romanized.push(' ');
            }
            romanized.push_str(syllable.with_tone());
            after_break = true;
            continue;
        }
        let punctuation = is_full_width_punctuation(letter) && !letter.is_whitespace();
        let mut buffer = [0; 4];
        let written = match (
            punctuation,
            non_latin_letter(letter) || non_latin_mark(letter),
        ) {
            (true, _) => deunicode_char(letter).unwrap_or("").trim(),
            (false, true) => deunicode_char(letter).unwrap_or(""),
            (false, false) => letter.encode_utf8(&mut buffer),
        };
        if after_break
            && written
                .chars()
                .next()
                .is_some_and(|first| first.is_alphanumeric() || OPENS.contains(first))
        {
            romanized.push(' ');
        }
        after_break = (punctuation || letter == '”' || (after_break && letter == '’'))
            && written
                .chars()
                .next_back()
                .is_some_and(|last| !HUGS_NEXT.contains(last));
        romanized.push_str(written);
    }
    romanized
}

fn is_full_width_punctuation(letter: char) -> bool {
    matches!(
        letter as u32,
        0x3000..=0x303f | 0xff01..=0xff0f | 0xff1a..=0xff20 | 0xff3b..=0xff40 | 0xff5b..=0xff65
    )
}

fn non_latin_letter(letter: char) -> bool {
    letter.is_alphabetic() && !latin(letter)
}

/// Whether `letter` is a combining mark of a non-Latin script, such as an Indic virama or nukta,
/// Arabic harakat, Hebrew niqqud or a Thai tone mark. Romanization sends these to `deunicode`
/// so no detached mark is left in the Latin text, while symbols like `฿` stay as written.
fn non_latin_mark(letter: char) -> bool {
    is_combining_mark(letter)
        && matches!(
            letter as u32,
            // Hebrew marks (cantillation, niqqud)
            0x0591..=0x05c7
            // Arabic, Syriac, Thaana, N'Ko, Samaritan, Mandaic and extensions
            | 0x0600..=0x08ff
            // Indic (Devanagari through Sinhala), Thai, Lao, Tibetan, Myanmar
            | 0x0900..=0x109f
            // Khmer, Mongolian, Tai Tham, Balinese, Sundanese, Batak, Lepcha, Vedic
            | 0x1780..=0x18af
            | 0x1a20..=0x1aaf
            | 0x1b00..=0x1c4f
            | 0x1cd0..=0x1cff
            // Devanagari Extended, Javanese, Myanmar Extended, Cham, Tai Viet, Meetei Mayek
            | 0xa8e0..=0xa8ff
            | 0xa980..=0xaaff
            | 0xabc0..=0xabff
        )
}

fn latin(letter: char) -> bool {
    matches!(
        letter as u32,
        0x0041..=0x024f | 0x1d00..=0x1eff | 0x2c60..=0x2c7f | 0xa720..=0xa7ff | 0xab30..=0xab6f
    )
}

fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

    fn song(texts: &[&str]) -> Vec<Line> {
        texts
            .iter()
            .map(|text| Line::words(0.0, 1.0, vec![Word { x: (*text).into(), s: 0.0, e: 1.0, p: None }], false))
            .collect()
    }

    #[test]
    fn each_script_reads_in_latin() {
        assert_eq!(romanize(&song(&["こんにちは"]), true), ["konnichiwa"]);
        assert_eq!(romanize(&song(&["你好"]), true), ["nǐ hǎo"]);
        assert_eq!(romanize(&song(&["사랑"]), true), ["sarang"]);
    }

    #[test]
    fn kanji_alone_reads_as_japanese_in_a_japanese_song() {
        let lines = romanize(&song(&["君", "すき"]), true);
        assert_eq!(lines, ["kimi", "suki"]);
    }

    #[test]
    fn latin_lines_and_gaps_keep_their_place() {
        let mut lines = song(&["Hello", "사랑"]);
        lines.insert(1, Line::Gap { gap: true, t: 0.0, e: 5.0 });
        assert_eq!(romanize(&lines, true), ["", "", "sarang"]);
        assert!(romanize(&song(&["Só português, é claro"]), true).is_empty());
    }

    #[test]
    fn cyrillic_can_be_left_alone() {
        assert_eq!(romanize(&song(&["Привет"]), true), ["Privet"]);
        assert!(romanize(&song(&["Привет"]), false).is_empty());
    }
}
