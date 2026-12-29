//! Spotify Wrapped with the numbers the phone app shows (spclient `watch-feed-view/v1/feed`, protobuf). Field numbers are
//! from the Android client 9.2.10 (spotify.wrapped.v1.WrappedLayout, the 2026 stories). Nothing here is counted locally.
use serde::Serialize;

use super::wire;

pub const PATH: &str = "/watch-feed-view/v1/feed";
/// How many people have opened their Wrapped; the request is empty.
pub const COUNTER_PATH: &str = "/campaigns-service/spotify.wrapped.v1.WrappedLiveCounterService/GetCounter";

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WrappedFact {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WrappedItem {
    /// "Your No. 5 album"; "" — its place in the list says it
    pub label: String,
    pub title: String,
    pub subtitle: String,
    pub text: String,
    pub cover: String,
    /// "" — nothing to open
    pub uri: String,
    pub facts: Vec<WrappedFact>,
    /// its own background song; empty — the story's
    pub song: WrappedSong,
}

/// The 30-second piece that plays behind a story.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WrappedSong {
    pub url: String,
    pub title: String,
    pub artist: String,
    pub uri: String,
}

/// One story. `kind` says how it is shown:
/// message | count (`count` runs up to its value, `steps` are what is said on the way) | live (`count` goes on to
/// `count_to` in `seconds`) | list | hero (one picture) | carousel (`items` one by one) |
/// cards (`items` come out of a pack one by one, `hints` are its captions) | facts | video (`video` is a manifest id) | summary (`items` are cards to share).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WrappedPage {
    /// Spotify's name of the story: "minutes-listened-2"
    pub id: String,
    pub kind: String,
    /// #RRGGBB of the story's text
    pub accent: String,
    pub title: String,
    pub big: String,
    pub text: String,
    pub count: i64,
    pub count_to: i64,
    pub seconds: i64,
    /// remarks while the number grows, each with its colour
    pub steps: Vec<WrappedFact>,
    /// tear, flip, next card, name of the pack, its numbers
    pub hints: Vec<String>,
    pub cover: String,
    pub video: String,
    pub items: Vec<WrappedItem>,
    pub facts: Vec<WrappedFact>,
    pub song: WrappedSong,
}

pub fn request() -> Vec<u8> {
    wire::encode(|out| out.write_string(1, "wrapped"))
}

/// Plain text (6 or 5) or a template (7) with numbered gaps: "You played $1 albums".
fn paragraph(body: &[u8]) -> String {
    let plain = [6, 5].iter().map(|field| wire::text(body, &[*field, 1, 1])).find(|text| !text.is_empty());
    plain.unwrap_or_else(|| {
        let template = wire::at(body, &[7]);
        let values = wire::all(&template, 2);
        // from the last one, or $1 would eat the start of $10
        values.iter().enumerate().rev().fold(wire::text(&template, &[1, 1]), |text, (i, value)| text.replace(&format!("${}", i + 1), &wire::text(value, &[1])))
    })
}

fn phrase(body: &[u8], field: u32) -> String {
    paragraph(&wire::at(body, &[field]))
}

fn entry(title: String, subtitle: String, cover: String, uri: String) -> WrappedItem {
    WrappedItem { title, subtitle, cover, uri, ..Default::default() }
}

fn song(body: &[u8]) -> WrappedSong {
    let url = Some(wire::text(body, &[1])).filter(|url| url.starts_with("https://")).unwrap_or_default();
    WrappedSong { url, title: wire::text(body, &[7, 1]), artist: wire::text(body, &[7, 2]), uri: wire::text(body, &[7, 3]) }
}

/// The first colour of the texts; backgrounds are shades of grey.
fn accent(card: &[u8]) -> String {
    card.windows(7)
        .filter(|w| w[0] == b'#' && w[1..].iter().all(u8::is_ascii_hexdigit))
        .find(|w| w[1..3] != w[3..5] || w[3..5] != w[5..7])
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .unwrap_or_default()
}

fn grouped(number: i64, locale: &str) -> String {
    let separator = match locale.get(..2) {
        Some("pt") => '.',
        Some("ru") => '\u{a0}',
        _ => ',',
    };
    let digits = number.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(digit);
    }
    out
}

fn list(from: &[u8], field: u32, read: impl Fn(&[u8]) -> WrappedItem) -> Vec<WrappedItem> {
    wire::all(from, field).iter().map(|c| read(c)).filter(|c| !c.title.is_empty()).collect()
}

fn facts(from: &[u8], fields: &[u32], name: u32, value: u32) -> Vec<WrappedFact> {
    let read = |field: &u32| {
        let body = wire::at(from, &[*field]);
        // artist cards write plain strings, the other stories styled ones
        let get = |n| Some(phrase(&body, n)).filter(|t| !t.is_empty()).unwrap_or_else(|| wire::text(&body, &[n]));
        WrappedFact { name: get(name), value: get(value) }
    };
    fields.iter().map(read).filter(|fact| !fact.name.is_empty() && !fact.value.is_empty()).collect()
}

fn artist_card(card: &[u8]) -> WrappedItem {
    let mut all = facts(card, &[4], 1, 2);
    all.extend(facts(&wire::at(card, &[21]), &[1, 2, 3, 4, 5, 6], 1, 2));
    WrappedItem {
        label: wire::text(card, &[12, 2]),
        subtitle: phrase(card, 14),
        title: wire::text(card, &[1]),
        cover: wire::text(card, &[3, 1]),
        uri: wire::text(card, &[26]),
        song: song(&wire::at(card, &[15])),
        facts: all,
        ..Default::default()
    }
}

/// A card to share: up to four headed groups of lines.
fn summary_card(card: &[u8]) -> WrappedItem {
    let group = |field: u32| {
        let group = wire::at(card, &[field]);
        let lines: Vec<String> = wire::all(&group, 2).iter().map(|line| paragraph(line)).filter(|line| !line.is_empty()).collect();
        let note = phrase(&group, 3);
        WrappedFact { name: phrase(&group, 1), value: [lines, vec![note].into_iter().filter(|n| !n.is_empty()).collect()].concat().join("\n") }
    };
    WrappedItem {
        title: phrase(card, 13),
        cover: wire::text(card, &[14, 1, 1]),
        facts: [15, 16, 17, 18].into_iter().map(group).filter(|g| !g.name.is_empty() && !g.value.is_empty()).collect(),
        ..Default::default()
    }
}

fn page(story: &[u8]) -> Vec<WrappedPage> {
    let card = wire::at(story, &[6]);
    let id = wire::text(&card, &[1]);
    let background = song(&wire::at(story, &[7]));
    let base = WrappedPage { id, accent: accent(&card), song: background.clone(), kind: "message".into(), ..Default::default() };
    let (classic, this_year) = (wire::at(&card, &[1000]), wire::at(&card, &[2026]));
    let old = |n: u32| wire::first(&classic, n);
    let find = |n: u32| wire::first(&this_year, n);
    let page = if let Some(p) = old(1).or_else(|| old(2)) {
        WrappedPage { title: phrase(&p, 1), text: phrase(&p, 2), ..base }
    } else if let Some(p) = old(5) {
        WrappedPage { kind: "hero".into(), title: phrase(&p, 1), cover: wire::text(&p, &[2, 1]), ..base }
    } else if let Some(p) = old(7) {
        WrappedPage { kind: "video".into(), title: wire::text(&card, &[3]), video: wire::text(&p, &[1, 1, 2]), ..base }
    } else if let Some(p) = old(11) {
        WrappedPage { kind: "summary".into(), title: wire::text(&card, &[3]), items: list(&p, 2, summary_card), ..base }
    } else if let Some(p) = find(42) {
        WrappedPage { title: phrase(&p, 2), ..base }
    } else if let Some(p) = find(29) {
        // the number comes from another service (see `with_counter`); without it, the story's other text
        WrappedPage { title: phrase(&p, 6), text: phrase(&p, 3), kind: "live".into(), ..base }
    } else if let Some(p) = find(18) {
        let last = wire::at(&p, &[2]);
        WrappedPage { kind: "hero".into(), title: phrase(&last, 2), big: phrase(&last, 3), text: phrase(&last, 1), cover: wire::text(&p, &[3, 1]), ..base }
    } else if let Some(p) = find(21) {
        let count = wire::number(&p, 1);
        let step = |s: &Vec<u8>| WrappedFact { name: phrase(s, 2), value: accent(s) };
        let steps = wire::all(&p, 3).iter().map(step).filter(|s| !s.name.is_empty()).collect();
        WrappedPage { kind: "count".into(), title: phrase(&p, 2), big: grouped(count, super::home_feed::locale()), count, steps, text: phrase(&p, 4), ..base }
    } else if let Some(p) = find(30) {
        let age = wire::text(&p, &[8]);
        let years = age.rsplit(' ').next().filter(|n| n.parse::<u8>().is_ok()).unwrap_or_default().to_owned();
        WrappedPage { kind: "count".into(), title: phrase(&p, 2), count: years.parse().unwrap_or(0), big: years, text: phrase(&p, 4), song: song(&wire::at(&p, &[7])), ..base }
    } else if let Some(p) = find(6) {
        let genre = |g: &[u8]| WrappedItem { song: song(&wire::at(g, &[3])), ..entry(phrase(g, 2), String::new(), String::new(), String::new()) };
        WrappedPage { kind: "list".into(), title: phrase(&p, 1), items: list(&p, 3, genre), ..base }
    } else if let Some(p) = find(28) {
        WrappedPage { title: phrase(&p, 1), big: phrase(&p, 2), text: phrase(&p, 3), ..base }
    } else if let Some(p) = find(14) {
        let entry = wire::at(&p, &[3]);
        // the first place is announced in words, not as "No. 1"
        let title = Some(phrase(&p, 5)).filter(|t| !t.is_empty()).unwrap_or_else(|| phrase(&entry, 1));
        // a song shown with its video has its cover only among the pictures of the animation, by its place
        let place: usize = phrase(&entry, 1).chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(1);
        let name = if place > 1 { format!("contender{}/playlistCover", place - 1) } else { "topSong/playlistCover".into() };
        let picture = || wire::all(&wire::at(&p, &[2]), 3).iter().find(|i| wire::text(i, &[1]) == name).map(|i| wire::text(i, &[2, 7])).unwrap_or_default();
        let cover = Some(wire::text(&entry, &[5, 1])).filter(|url| !url.is_empty()).unwrap_or_else(picture);
        WrappedPage { kind: "hero".into(), title, big: phrase(&entry, 2), text: format!("{}\n{}", phrase(&entry, 3), phrase(&entry, 4)), cover, ..base }
    } else if let Some(p) = find(22) {
        let track = |m: &[u8]| WrappedItem { song: song(&wire::at(m, &[5])), ..entry(phrase(m, 3), phrase(m, 4), wire::text(m, &[2, 1]), wire::text(m, &[5, 7, 3])) };
        WrappedPage { kind: "list".into(), title: phrase(&p, 1), items: list(&p, 2, track), ..base }
    } else if let Some(p) = find(4) {
        let items = list(&p, 3, |l| entry(phrase(l, 3), [phrase(l, 6), phrase(l, 10)].join(" ").trim().into(), wire::text(l, &[5, 1]), String::new()));
        WrappedPage { kind: "list".into(), title: phrase(&p, 1), items, ..base }
    } else if let Some(p) = find(2) {
        let album = |a: &[u8]| WrappedItem {
            label: phrase(a, 1), title: phrase(a, 2), subtitle: phrase(a, 3), text: phrase(a, 5), cover: wire::text(a, &[4, 1]), song: song(&wire::at(a, &[6])), ..Default::default()
        };
        let mut items = list(&p, 1, album);
        // the first card only says how many there were
        let opening = (!items.is_empty() && items[0].subtitle.is_empty()).then(|| items.remove(0)).unwrap_or_default();
        WrappedPage { kind: "carousel".into(), title: opening.title, text: opening.text, items, ..base }
    } else if let Some(p) = find(3) {
        let album = |a: &[u8]| WrappedItem { song: song(&wire::at(a, &[7])), ..entry(phrase(a, 2), phrase(a, 3), wire::text(a, &[6, 1]), String::new()) };
        WrappedPage { kind: "list".into(), title: phrase(&p, 1), items: list(&p, 2, album), ..base }
    } else if let Some(p) = find(15).or_else(|| find(32)).or_else(|| find(36)) {
        // artists and the twin have the texts in 1 and 2, places in 2 and 3
        let first = phrase(&p, 1);
        let (title, text) = if first.is_empty() { (phrase(&p, 2), phrase(&p, 3)) } else { (first, phrase(&p, 2)) };
        WrappedPage { title, text, ..base }
    } else if let Some(p) = find(16) {
        let mut items = list(&p, 3, artist_card);
        // from the fifth to the first
        items.reverse();
        let hints = vec![[phrase(&p, 1), phrase(&p, 2)].join("\n"), phrase(&p, 9), phrase(&p, 10), wire::text(&p, &[4, 3]), wire::text(&p, &[4, 4])];
        WrappedPage { kind: "cards".into(), title: phrase(&p, 7), big: wire::text(&card, &[3]), text: phrase(&p, 8), items, hints, ..base }
    } else if let Some(p) = find(17) {
        let artist = |a: &[u8]| entry(wire::text(a, &[1]), format!("{} {}", wire::text(a, &[4, 1]), wire::text(a, &[4, 2])).trim().into(), wire::text(a, &[3, 1]), wire::text(a, &[26]));
        WrappedPage { kind: "list".into(), title: phrase(&p, 1), items: list(&p, 2, artist), ..base }
    } else if let Some(p) = find(33) {
        let track = |f: &[u8]| entry(phrase(f, 1), phrase(f, 2), wire::text(f, &[4, 1]), wire::text(f, &[3]));
        let song = WrappedSong { url: wire::text(&p, &[6, 5]), title: phrase(&wire::at(&p, &[6]), 1), artist: phrase(&wire::at(&p, &[6]), 2), uri: wire::text(&p, &[6, 3]) };
        WrappedPage { kind: "list".into(), title: phrase(&p, 1), big: phrase(&p, 2), text: phrase(&p, 3), items: [list(&p, 6, track), list(&p, 7, track)].concat(), song, ..base }
    } else if let Some(p) = find(37) {
        let place = wire::at(&p, &[2]);
        WrappedPage { kind: "facts".into(), title: phrase(&place, 1), big: phrase(&place, 2), facts: facts(&p, &[3, 4, 5, 7], 1, 2), ..base }
    } else if let Some(p) = find(38) {
        // the two artists that link you, by the inputs' names
        let image = |name: &str| wire::all(&wire::at(&p, &[6]), 3).iter().find(|i| wire::text(i, &[1]) == name).map(|i| wire::text(i, &[2, 7])).unwrap_or_default();
        let items = ["identityImage", "contentImage2", "contentImage1"].map(|name| WrappedItem { cover: image(name), ..Default::default() });
        WrappedPage { title: phrase(&p, 3), text: phrase(&p, 4), items: items.into_iter().filter(|i| i.cover.starts_with("https://")).collect(), ..base }
    } else if let Some(p) = find(39) {
        WrappedPage { kind: "hero".into(), title: phrase(&p, 1), big: phrase(&p, 4), text: format!("{}\n{}", phrase(&p, 5), phrase(&p, 6)), cover: wire::text(&p, &[3, 1]), ..base }
    } else if let Some(p) = find(40) {
        let year = |a: &Vec<u8>| {
            let cover = wire::all(&wire::at(a, &[13]), 3).iter().map(|i| wire::text(i, &[2, 7])).find(|url| url.starts_with("https://")).unwrap_or_default();
            WrappedPage { kind: "hero".into(), title: phrase(a, 2), big: phrase(a, 3), text: phrase(a, 4), cover, song: song(&wire::at(a, &[5])), ..base.clone() }
        };
        return wire::all(&p, 6).iter().map(year).collect();
    } else if let Some(p) = find(31) {
        WrappedPage { title: phrase(&p, 2), text: phrase(&p, 4), ..base }
    } else {
        return Vec::new();
    };
    vec![page]
}

/// Puts everyone's counter on its page. Without an answer that page stays a plain message.
pub fn with_counter(pages: &mut [WrappedPage], counter: Option<&[u8]>) {
    for page in pages.iter_mut().filter(|page| page.kind == "live") {
        let read = |field| counter.map_or(0, |body| wire::number(body, field));
        (page.count, page.count_to, page.seconds) = (read(1), read(2).max(read(1)), read(3).max(1));
        if page.count > 0 {
            page.title = String::new();
        } else {
            (page.kind, page.text) = ("message".into(), String::new());
        }
    }
}

/// None — stories came, but none of them in a form known here.
pub fn parse(body: &[u8]) -> Option<Vec<WrappedPage>> {
    let stories = wire::all(body, 2);
    let mut pages: Vec<WrappedPage> = stories.iter().flat_map(|story| page(&wire::at(story, &[2]))).filter(|page| !page.title.is_empty() || !page.items.is_empty()).collect();
    // a story in several cards keeps one colour; some cards start with a picture's
    for i in 1..pages.len() {
        let family = |id: &str| id.rsplit_once('-').map(|(name, _)| name.to_owned());
        if pages[i].accent.is_empty() || family(&pages[i].id) == family(&pages[i - 1].id) {
            pages[i].accent = pages[i - 1].accent.clone();
        }
    }
    (!pages.is_empty() || stories.is_empty()).then_some(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Vec<u8> {
        wire::wrap(&[6, 1], wire::encode(|out| out.write_string(1, text)))
    }

    fn feed(field: u32, story: Vec<u8>) -> Vec<u8> {
        wire::wrap(&[2, 2, 6, 2026, field], story)
    }

    #[test]
    fn minutes_fill_their_template() {
        let template = wire::encode(|out| {
            out.write_bytes(1, &wire::encode(|out| out.write_string(1, "top $1, ahead of $2")))?;
            out.write_bytes(2, &wire::encode(|out| out.write_string(1, "1%")))?;
            out.write_bytes(2, &wire::encode(|out| out.write_string(1, "994 million")))
        });
        let story = wire::encode(|out| {
            out.write_int64(1, 87_601)?;
            out.write_bytes(2, &plain("minutes listened"))?;
            out.write_bytes(4, &wire::wrap(&[7], template.clone()))
        });
        let pages = parse(&feed(21, story)).unwrap();
        let page = &pages[0];
        assert_eq!((page.kind.as_str(), page.title.as_str(), page.count, page.text.as_str()), ("count", "minutes listened", 87_601, "top 1%, ahead of 994 million"));
    }

    #[test]
    fn the_colour_is_the_first_that_is_not_grey_and_a_family_shares_it() {
        assert_eq!(accent(b"..#1F1F1F..#F7948B..#CDED74"), "#F7948B");
        assert_eq!(accent(b"#121212"), "");
    }

    #[test]
    fn artist_cards_go_from_the_last_place_to_the_first() {
        let card = |name: &str| wire::encode(|out| {
            out.write_string(1, name)?;
            out.write_bytes(4, &wire::encode(|out| {
                out.write_string(1, "TOP FAN")?;
                out.write_string(2, "0.1%")
            }))
        });
        let story = wire::encode(|out| {
            out.write_bytes(3, &card("first"))?;
            out.write_bytes(3, &card("second"))
        });
        let page = parse(&feed(16, story)).unwrap().remove(0);
        assert_eq!(page.items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["second", "first"]);
        assert_eq!(page.items[0].facts, [WrappedFact { name: "TOP FAN".into(), value: "0.1%".into() }]);
    }

    #[test]
    fn the_counter_is_a_number_or_a_plain_message() {
        let story = wire::encode(|out| {
            out.write_bytes(3, &plain("people saw theirs"))?;
            out.write_bytes(6, &plain("Your Wrapped is here."))
        });
        let mut pages = parse(&feed(29, story)).unwrap();
        let mut without = pages.clone();
        let answer = wire::encode(|out| {
            out.write_int64(1, 348_382_843)?;
            out.write_int64(2, 348_382_992)?;
            out.write_int64(3, 30)
        });
        with_counter(&mut pages, Some(&answer));
        assert_eq!((pages[0].kind.as_str(), pages[0].count, pages[0].count_to, pages[0].seconds), ("live", 348_382_843, 348_382_992, 30));
        with_counter(&mut without, None);
        assert_eq!((without[0].kind.as_str(), without[0].title.as_str(), without[0].text.as_str()), ("message", "Your Wrapped is here.", ""));
    }

    /// WRAPPED_FEED=file: what a real answer turns into.
    #[test]
    fn a_saved_feed_reads_whole() {
        let Ok(path) = std::env::var("WRAPPED_FEED") else { return };
        for page in parse(&std::fs::read(path).unwrap()).unwrap() {
            println!("{}", serde_json::to_string(&page).unwrap());
        }
    }

    #[test]
    fn thousands_are_grouped_as_the_language_does() {
        assert_eq!((grouped(87_601, "pt-BR"), grouped(1_234_567, "en"), grouped(999, "ru")), ("87.601".into(), "1,234,567".into(), "999".into()));
    }

    #[test]
    fn the_time_machine_is_a_page_per_year_and_an_unknown_form_is_an_error() {
        let year = |year: &str| {
            wire::encode(|out| {
                out.write_bytes(2, &plain("Your year"))?;
                out.write_bytes(3, &plain(year))
            })
        };
        let story = wire::encode(|out| {
            out.write_bytes(6, &year("2024"))?;
            out.write_bytes(6, &year("2025"))
        });
        assert_eq!(parse(&feed(40, story)).unwrap().iter().map(|page| page.big.as_str()).collect::<Vec<_>>(), ["2024", "2025"]);
        assert_eq!(parse(&feed(999, plain("new"))), None);
        assert_eq!(parse(&[]), Some(vec![]), "not the season yet");
    }
}
