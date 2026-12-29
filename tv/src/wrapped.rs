//! Spotify Wrapped, with the numbers the phone app shows. Nothing here is calculated by the TV.
use anyhow::{Result, bail};
use librespot_core::Session;

use crate::app_data::Card;
use crate::proto::{bytes_field, fields, inside, send, set_up, number, text};

/// How the page is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Words,
    /// `large` counts up from zero to `count_to`
    Number,
    /// one large image
    Cover,
    List,
    /// `panels` one by one: albums, artists, summary
    Panels,
    /// name and value pairs
    Facts,
}

pub type Fact = (String, String);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    pub label: String,
    pub title: String,
    pub subtitle: String,
    pub text: String,
    pub cover: String,
    pub facts: Vec<Fact>,
    pub preview: Preview,
}

/// The 30 seconds that play behind the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub url: String,
    pub song: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    /// Spotify's own name: "minutes-listened-2"
    pub id: String,
    pub kind: Kind,
    /// text color, 0xRRGGBB
    pub color: u32,
    pub title: String,
    pub large: String,
    pub count_to: i64,
    pub text: String,
    pub cover: String,
    /// without a uri it is only for looking
    pub items: Vec<Card>,
    pub panels: Vec<Panel>,
    pub facts: Vec<Fact>,
    pub preview: Preview,
}

/// Plain text (6 or 5) or with numbered gaps (7): "You played $1 albums".
fn phrase(body: &[u8]) -> String {
    let ready_one = [6, 5].iter().map(|n| text(body, &[*n, 1, 1])).find(|t| !t.is_empty());
    ready_one.unwrap_or_else(|| {
        let template = inside(body, &[7]);
        let values = fields(&template, 2);
        // from the largest down, or $1 would eat the start of $10
        values.iter().enumerate().rev().fold(text(&template, &[1, 1]), |phrase, (i, value)| phrase.replace(&format!("${}", i + 1), &text(value, &[1])))
    })
}

fn em(body: &[u8], field: u32) -> String {
    phrase(&inside(body, &[field]))
}

fn item(title: String, subtitle: String, cover: String, uri: String) -> Card {
    Card { uri, title, subtitle, cover, ..Default::default() }
}

pub fn grouped(n: i64) -> String {
    let n = n.to_string();
    let mut output = String::new();
    for (i, c) in n.chars().enumerate() {
        if i > 0 && (n.len() - i).is_multiple_of(3) {
            output.push('.');
        }
        output.push(c);
    }
    output
}

/// The first color that isn't gray: the backgrounds are all gray and come first.
fn text_color(card: &[u8]) -> Option<u32> {
    let colors = card.windows(7).filter(|c| c[0] == b'#' && c[1..].iter().all(u8::is_ascii_hexdigit));
    let color = colors.map(|c| &c[1..]).find(|c| c[..2] != c[2..4] || c[2..4] != c[4..])?;
    u32::from_str_radix(std::str::from_utf8(color).ok()?, 16).ok()
}

fn preview(body: &[u8]) -> Preview {
    let url = Some(text(body, &[1])).filter(|u| u.starts_with("https://")).unwrap_or_default();
    let parts = [text(body, &[7, 1]), text(body, &[7, 2])];
    Preview { url, song: parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" · ") }
}

fn facts(from: &[u8], numbers: &[u32]) -> Vec<Fact> {
    let load_from = |n: &u32| {
        let body = inside(from, &[*n]);
        // artist cards write plain text; the rest, styled text
        let grab = |n| Some(em(&body, n)).filter(|t| !t.is_empty()).unwrap_or_else(|| text(&body, &[n]));
        (grab(1), grab(2))
    };
    numbers.iter().map(load_from).filter(|d| !d.0.is_empty() && !d.1.is_empty()).collect()
}

fn artist_panel(f: &[u8]) -> Panel {
    Panel {
        label: text(f, &[12, 2]),
        title: text(f, &[1]),
        cover: text(f, &[3, 1]),
        facts: [facts(f, &[4]), facts(&inside(f, &[21]), &[1, 2, 3, 4, 5, 6])].concat(),
        preview: preview(&inside(f, &[15])),
        ..Default::default()
    }
}

fn summary_panel(f: &[u8]) -> Panel {
    let group = |n: u32| {
        let group = inside(f, &[n]);
        let mut lines: Vec<String> = fields(&group, 2).iter().map(|l| phrase(l)).collect();
        lines.push(em(&group, 3));
        lines.retain(|l| !l.is_empty());
        (em(&group, 1), lines.join("\n"))
    };
    let facts = [15, 16, 17, 18].into_iter().map(group).filter(|g| !g.0.is_empty() && !g.1.is_empty()).collect();
    Panel { title: em(f, 13), cover: text(f, &[14, 1, 1]), facts, ..Default::default() }
}

fn read_page(story: &[u8]) -> Vec<Page> {
    let card = inside(story, &[6]);
    let playing = inside(story, &[7]);
    let song = text(&playing, &[7, 3]);
    let base = Page { id: text(&card, &[1]), color: text_color(&card).unwrap_or(0), preview: preview(&playing), ..Default::default() };
    let (classic, this_year) = (inside(&card, &[1000]), inside(&card, &[2026]));
    let list = |from: &[u8], field, load_from: &dyn Fn(&[u8]) -> Card| fields(from, field).iter().map(|c| load_from(c)).filter(|c| !c.title.is_empty()).collect::<Vec<_>>();
    let panels = |from: &[u8], field, load_from: &dyn Fn(&[u8]) -> Panel| fields(from, field).iter().map(|c| load_from(c)).filter(|c| !c.title.is_empty()).collect::<Vec<_>>();
    let (legacy, find_card) = (|n: u32| bytes_field(&classic, n), |n: u32| bytes_field(&this_year, n));
    let page = if let Some(p) = legacy(1).or_else(|| legacy(2)) {
        Page { title: em(&p, 1), text: em(&p, 2), ..base }
    } else if let Some(p) = legacy(5) {
        Page { kind: Kind::Cover, title: em(&p, 1), cover: text(&p, &[2, 1]), ..base }
    } else if let Some(p) = legacy(11) {
        Page { kind: Kind::Panels, title: text(&card, &[3]), panels: panels(&p, 2, &summary_panel), ..base }
    } else if let Some(p) = find_card(42) {
        Page { title: em(&p, 2), ..base }
    } else if let Some(p) = find_card(29) {
        // everyone's live counter is another service: the fallback line stays
        Page { title: em(&p, 6), ..base }
    } else if let Some(p) = find_card(18) {
        let end = inside(&p, &[2]);
        Page { kind: Kind::Cover, title: em(&end, 2), large: em(&end, 3), text: em(&end, 1), cover: text(&p, &[3, 1]), ..base }
    } else if let Some(p) = find_card(21) {
        let count_to = number(&p, 1);
        Page { kind: Kind::Number, title: em(&p, 2), large: grouped(count_to), count_to, text: em(&p, 4), ..base }
    } else if let Some(p) = find_card(30) {
        let age = text(&p, &[8]);
        let years = age.rsplit(' ').next().filter(|n| n.parse::<u8>().is_ok()).unwrap_or_default().to_owned();
        Page { kind: Kind::Number, title: em(&p, 2), count_to: years.parse().unwrap_or(0), large: years, text: em(&p, 4), preview: preview(&inside(&p, &[7])), ..base }
    } else if let Some(p) = find_card(6) {
        Page { kind: Kind::List, title: em(&p, 1), items: list(&p, 3, &|g| item(em(g, 2), String::new(), String::new(), String::new())), ..base }
    } else if let Some(p) = find_card(28) {
        Page { title: em(&p, 1), large: em(&p, 2), text: em(&p, 3), ..base }
    } else if let Some(p) = find_card(14) {
        let m = inside(&p, &[3]);
        Page { kind: Kind::Cover, title: em(&m, 1), large: em(&m, 2), text: format!("{}\n{}", em(&m, 3), em(&m, 4)), cover: text(&m, &[5, 1]), ..base }
    } else if let Some(p) = find_card(22) {
        Page { kind: Kind::List, title: em(&p, 1), items: list(&p, 2, &|m| item(em(m, 3), em(m, 4), text(m, &[2, 1]), text(m, &[5, 7, 3]))), ..base }
    } else if let Some(p) = find_card(4) {
        let items = list(&p, 3, &|l| item(em(l, 3), [em(l, 6), em(l, 10)].join(" ").trim().into(), text(l, &[5, 1]), String::new()));
        Page { kind: Kind::List, title: em(&p, 1), items, ..base }
    } else if let Some(p) = find_card(2) {
        let album = |a: &[u8]| Panel { label: em(a, 1), title: em(a, 2), subtitle: em(a, 3), text: em(a, 5), cover: text(a, &[4, 1]), preview: preview(&inside(a, &[6])), ..Default::default() };
        let mut all_uris = panels(&p, 1, &album);
        // the first one only says how many there were
        let opening = if all_uris.first().is_some_and(|f| f.subtitle.is_empty()) { all_uris.remove(0) } else { Panel::default() };
        Page { kind: Kind::Panels, title: opening.title, text: opening.text, panels: all_uris, ..base }
    } else if let Some(p) = find_card(3) {
        Page { kind: Kind::List, title: em(&p, 1), items: list(&p, 2, &|a| item(em(a, 2), em(a, 3), text(a, &[6, 1]), String::new())), ..base }
    } else if let Some(p) = find_card(15).or_else(|| find_card(32)).or_else(|| find_card(36)) {
        // artists and the "twin" talk in 1 and 2; places, in 2 and 3
        let first_one = em(&p, 1);
        let (title, text) = if first_one.is_empty() { (em(&p, 2), em(&p, 3)) } else { (first_one, em(&p, 2)) };
        Page { title, text, ..base }
    } else if let Some(p) = find_card(16) {
        let mut all_uris = panels(&p, 3, &artist_panel);
        // from fifth to first
        all_uris.reverse();
        Page { kind: Kind::Panels, title: em(&p, 7), text: em(&p, 8), panels: all_uris, ..base }
    } else if let Some(p) = find_card(17) {
        let artist = |a: &[u8]| item(text(a, &[1]), format!("{} {}", text(a, &[4, 1]), text(a, &[4, 2])).trim().into(), text(a, &[3, 1]), text(a, &[26]));
        Page { kind: Kind::List, title: em(&p, 1), items: list(&p, 2, &artist), ..base }
    } else if let Some(p) = find_card(33) {
        let track = |f: &[u8]| item(em(f, 1), em(f, 2), text(f, &[4, 1]), text(f, &[3]));
        let m = inside(&p, &[6]);
        let preview = Preview { url: text(&m, &[5]), song: format!("{} · {}", em(&m, 1), em(&m, 2)) };
        Page { kind: Kind::List, title: em(&p, 1), large: em(&p, 2), text: em(&p, 3), items: [list(&p, 6, &track), list(&p, 7, &track)].concat(), preview, ..base }
    } else if let Some(p) = find_card(37) {
        let place = inside(&p, &[2]);
        Page { kind: Kind::Facts, title: em(&place, 1), large: em(&place, 2), facts: facts(&p, &[3, 4, 5, 7]), ..base }
    } else if let Some(p) = find_card(38) {
        Page { title: em(&p, 3), text: em(&p, 4), ..base }
    } else if let Some(p) = find_card(39) {
        let items = vec![item(em(&p, 4), em(&p, 5), text(&p, &[3, 1]), song)];
        Page { kind: Kind::Cover, title: em(&p, 1), large: em(&p, 4), text: format!("{}\n{}", em(&p, 5), em(&p, 6)), cover: text(&p, &[3, 1]), items, ..base }
    } else if let Some(p) = find_card(40) {
        let year = |a: &Vec<u8>| {
            let cover = fields(&inside(a, &[13]), 3).iter().map(|i| text(i, &[2, 7])).find(|u| u.starts_with("https://")).unwrap_or_default();
            Page { kind: Kind::Cover, title: em(a, 2), large: em(a, 3), text: em(a, 4), cover, preview: preview(&inside(a, &[5])), ..base.clone() }
        };
        return fields(&p, 6).iter().map(year).collect();
    } else if let Some(p) = find_card(31) {
        Page { title: em(&p, 2), text: em(&p, 4), ..base }
    } else {
        // the artist's video is protected and stays for the phone and the PC
        return Vec::new();
    };
    vec![page]
}

/// Pages of the same story use the first one's color: some cards start with a photo's color.
fn match_colors(pages: &mut [Page]) {
    let family = |id: &str| id.rsplit_once('-').map(|(name, _)| name.to_owned());
    for i in 1..pages.len() {
        if pages[i].color == 0 || family(&pages[i].id) == family(&pages[i - 1].id) {
            pages[i].color = pages[i - 1].color;
        }
    }
}

/// Empty: not the season yet, or the account played too little.
pub async fn wrapped_pages(session: &Session) -> Result<Vec<Page>> {
    let body = send(session, "/watch-feed-view/v1/feed", &set_up(|s| s.write_string(1, "wrapped"))).await?;
    let stories = fields(&body, 2);
    let mut pages: Vec<Page> = stories.iter().flat_map(|h| read_page(&inside(h, &[2]))).filter(|p| !p.title.is_empty()).collect();
    match_colors(&mut pages);
    if pages.is_empty() && !stories.is_empty() {
        bail!("Wrapped came in another format");
    }
    Ok(pages)
}

#[cfg(debug_assertions)]
pub fn example(photo: impl Fn(usize) -> String) -> Vec<Page> {
    let song = |i: usize, name: &str, from: &str| item(name.into(), from.into(), photo(i), format!("spotify:track:{i}"));
    let datum = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    vec![
        Page { id: "minutes-listened-2".into(), color: 0xCDED74, kind: Kind::Number, title: "minutes listened".into(), large: "87.601".into(), count_to: 87_601, text: "You're in the top 1% of listeners, outplaying 994 million people.".into(), ..Default::default() },
        Page { id: "top-songs-1".into(), color: 0xF7948B, kind: Kind::List, title: "Your top songs".into(), items: vec![song(0, "Evidências", "Chitãozinho & Xororó"), song(1, "Construção", "Chico Buarque"), song(2, "Idol", "YOASOBI"), song(3, "Mas que nada", "Jorge Ben Jor"), song(4, "Aquarela", "Toquinho")], ..Default::default() },
        Page { id: "top-song-journey-4".into(), color: 0xF7948B, kind: Kind::Cover, title: "N.º 1".into(), large: "Evidências".into(), text: "Chitãozinho & Xororó\nVocê ouviu isso pela primeira vez em janeiro e depois ouviu mais 167 vezes. Uau!".into(), cover: photo(0), ..Default::default() },
        Page {
            id: "artist-cards-2".into(), color: 0xA1A2F7, kind: Kind::Panels, title: "Who you listened to most".into(),
            panels: vec![Panel { label: "YOUR #5 ARTIST".into(), title: "Toquinho".into(), cover: photo(4), facts: vec![datum("TOP FAN %", "0,1%"), datum("GLOBAL FAN #", "3.268"), datum("1º STREAM", "Jan 1"), datum("FAIXAS TOCADAS", "27"), datum("DIAS DE STREAM", "268"), datum("INTENSIDADE", "881")], ..Default::default() }],
            ..Default::default()
        },
        Page { id: "wrapped-twin-2".into(), color: 0xCDED74, kind: Kind::Facts, title: "Your twin is near".into(), large: "Porto, Portugal".into(), facts: vec![datum("Age", "26"), datum("Sign", "Virgo"), datum("Usually listens", "Early evening"), datum("Joined Spotify", "February 2024")], ..Default::default() },
        Page { id: "time-machine-2".into(), color: 0xA1A2F7, kind: Kind::Cover, title: "Your first year".into(), large: "2025".into(), text: "The year you listened to Toquinho the most.".into(), cover: photo(4), ..Default::default() },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(path: &[u32], body: &[u8]) -> Vec<u8> {
        path.iter().rev().fold(body.to_vec(), |inside, field| set_up(|s| s.write_bytes(*field, &inside)))
    }

    fn ready_one(words: &str) -> Vec<u8> {
        wrap(&[6, 1], &set_up(|s| s.write_string(1, words)))
    }

    #[test]
    fn minutes_are_grouped_and_the_template_filled() {
        let template = set_up(|s| {
            s.write_bytes(1, &set_up(|s| s.write_string(1, "Top $1, ahead of $2")))?;
            s.write_bytes(2, &set_up(|s| s.write_string(1, "1%")))?;
            s.write_bytes(2, &set_up(|s| s.write_string(1, "994 million")))
        });
        let minutes = set_up(|s| {
            s.write_int64(1, 87_601)?;
            s.write_bytes(2, &ready_one("minutes listened"))?;
            s.write_bytes(4, &wrap(&[7], &template))
        });
        let pages = read_page(&wrap(&[6, 2026, 21], &minutes));
        let p = &pages[0];
        assert_eq!((p.kind, p.title.as_str(), p.large.as_str(), p.count_to, p.text.as_str()), (Kind::Number, "minutes listened", "87.601", 87_601, "Top 1%, ahead of 994 million"));
        assert_eq!((grouped(999), grouped(1_234_567)), ("999".into(), "1.234.567".into()));
    }

    #[test]
    fn time_machine_becomes_one_page_per_year() {
        let year = |n: &str| set_up(|s| {
            s.write_bytes(2, &ready_one("Your year"))?;
            s.write_bytes(3, &ready_one(n))
        });
        let time_machine = set_up(|s| {
            s.write_bytes(6, &year("2024"))?;
            s.write_bytes(6, &year("2025"))
        });
        let pages = read_page(&wrap(&[6, 2026, 40], &time_machine));
        assert_eq!(pages.iter().map(|p| p.large.as_str()).collect::<Vec<_>>(), ["2024", "2025"]);
    }

    #[test]
    fn color_skips_grays_and_holds_for_the_whole_story() {
        assert_eq!(text_color(b"..#1F1F1F..#F7948B..#CDED74"), Some(0xF7948B));
        let page = |id: &str, color| Page { id: id.into(), color, ..Default::default() };
        let mut pages = [page("top-song-1", 1), page("top-song-2", 2), page("outro-1", 3)];
        match_colors(&mut pages);
        assert_eq!(pages.map(|p| p.color), [1, 1, 3]);
    }
}
