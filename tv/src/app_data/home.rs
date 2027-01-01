//! The home page: radio, quick access, recently played and what Spotify put together for the account.
use super::*;

const HASH_HOME: &str = "5fb7da7a03ee2776c0670856609cb85a189a3cecc36cc160b91cde79063b9cf1";
const HASH_RELEASES: &str = "d889c8c936ab192af8ced595427f5ba2acdf63478fdc0a181c8d477f8322630e";
const HASH_TOP: &str = "49ee15704de4a7fdeac65a02db20604aa11e46f02e809c55d9a89f6db9754356";

pub(super) fn read_home(body: &Value) -> Vec<Section> {
    items(body, "/data/home/sectionContainer/sections/items")
        .map(|section| Section {
            // Spotify's first one has no title: it's its shortcuts
            style: if text(section, "/data/title/transformedLabel").is_empty() { RowStyle::Shortcut } else { RowStyle::Cards },
            title: Some(text(section, "/data/title/transformedLabel")).filter(|t| !t.is_empty()).unwrap_or_else(|| language::t("Quick access").into()),
            cards: items(section, "/sectionItems/items").filter_map(|i| card(i.pointer("/content/data")?)).collect(),
        })
        .filter(|section| !section.cards.is_empty())
        .collect()
}

/// Home of the phone app: less pretty, but it doesn't depend on a hash.
pub(super) fn read_phone_home(body: &Value) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    for no in items(body, "/body") {
        if text(no, "/component/id").ends_with("sectionHeader") {
            sections.push(Section { title: text(no, "/text/title"), ..Default::default() });
            continue;
        }
        let uri = text(no, "/target/uri");
        let title = text(no, "/text/title");
        if !uri.starts_with("spotify:") || title.is_empty() {
            continue;
        }
        if sections.is_empty() {
            sections.push(Section::default());
        }
        let subtitle = without_html(&text(no, "/text/subtitle"));
        let cover = Some(text(no, "/images/main/uri")).filter(|u| u.starts_with("https://")).unwrap_or_default();
        sections.last_mut().unwrap().cards.push(Card { uri, title, subtitle, cover, ..Default::default() });
    }
    sections.retain(|s| !s.cards.is_empty());
    sections
}

fn zone_offset() -> String {
    let shortcut = std::fs::read_link("/etc/localtime").unwrap_or_default();
    let name = shortcut.to_string_lossy();
    name.split_once("zoneinfo/").map_or("UTC", |(_, zone_offset)| zone_offset).to_owned()
}

/// Spotify's rows with recently played and new releases in the middle. The extras neither delay nor break home.
pub(super) async fn home(http: &reqwest::Client, session: &Session) -> Result<Vec<Section>> {
    let extra = |title: &'static str, result: Result<Result<Vec<Card>>, tokio::time::error::Elapsed>| match result {
        Ok(Ok(cards)) => Some(Section { title: language::t(title).into(), cards, ..Default::default() }).filter(|s| !s.cards.is_empty()),
        Ok(Err(e)) => {
            log::warn!("{title}: {e:#}");
            None
        }
        Err(_) => None,
    };
    let (sections, recents, releases, tops) = tokio::join!(
        spotify_home(http, session),
        tokio::time::timeout(EXTRAS_WAIT, recents(http, session)),
        tokio::time::timeout(EXTRAS_WAIT, releases(http, session)),
        tokio::time::timeout(EXTRAS_WAIT, top_tracks(http, session, "SHORT_TERM")),
    );
    let tops = tops.unwrap_or_else(|_| Ok(Default::default())).inspect_err(|e| log::warn!("top tracks: {e:#}")).unwrap_or_default();
    Ok(build_home(sections?, extra("Recently played", recents), extra("New from artists you follow", releases), tops, &session.username()))
}

/// The desktop order: radio, quick access, recently played, what Spotify put together, new releases and top tracks.
pub(super) fn build_home(sections: Vec<Section>, recents: Option<Section>, releases: Option<Section>, (artist_list, songs): (Vec<Card>, Vec<Card>), user: &str) -> Vec<Section> {
    let (shortcuts, spotify_code): (Vec<Section>, Vec<Section>) = sections.into_iter().partition(|s| s.style == RowStyle::Shortcut);
    let section = |title: &'static str, style, cards: Vec<Card>| Some(Section { title: language::t(title).into(), style, cards }).filter(|s| !s.cards.is_empty());
    let heard_list = recents.iter().flat_map(|s| &s.cards);
    let collections = heard_list.clone().filter(|c| matches!(c.kind(), "album" | "playlist")).take(PER_RADIO).cloned().collect();
    let first_ones = |list: &[Card]| list.iter().take(PER_RADIO).cloned().collect::<Vec<_>>();
    let mut home: Vec<Section> = [
        section("Your top songs", RowStyle::Radio, first_ones(&songs)),
        section("Your artists", RowStyle::Radio, first_ones(&artist_list)),
        section("Albums and playlists", RowStyle::Radio, collections),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut quick = vec![liked(user)];
    let candidates = shortcuts.into_iter().flat_map(|s| s.cards).chain(heard_list.cloned());
    for card in candidates {
        if quick.len() < 2 * SHORTCUTS_PER_ROW && quick.iter().all(|r| r.uri != card.uri) && !card.is_track() {
            quick.push(card);
        }
    }
    home.extend(quick.chunks(SHORTCUTS_PER_ROW).filter_map(|line| section("Quick access", RowStyle::Shortcut, line.to_vec())));
    home.extend(recents);
    home.extend(spotify_code);
    home.extend(releases);
    home.extend(section("Your top songs", RowStyle::Cards, songs));
    home.extend(section("Your artists", RowStyle::Cards, artist_list));
    home
}

/// Artists and songs played the most in the period.
pub(super) fn read_top(body: &Value) -> (Vec<Card>, Vec<Card>) {
    let list = |name: &str| items(body, &format!("/data/me/profile/{name}/items")).filter_map(|i| card(i.get("data")?)).collect();
    (list("topArtists"), list("topTracks"))
}

pub(super) async fn top_tracks(http: &reqwest::Client, session: &Session, period: &str) -> Result<(Vec<Card>, Vec<Card>)> {
    let which_ones = json!({ "offset": 0, "limit": 20, "sortBy": "AFFINITY", "timeRange": period });
    let variables = json!({ "includeTopArtists": true, "topArtistsInput": which_ones, "includeTopTracks": true, "topTracksInput": which_ones });
    Ok(read_top(&graphql(http, session, "userTopContent", HASH_TOP, variables).await?))
}

/// "Liked Songs" is not a playlist: its uri only exists per user.
pub(super) fn liked(user: &str) -> Card {
    Card {
        uri: format!("spotify:user:{user}:collection"),
        title: language::t("Liked songs").into(),
        subtitle: language::t("Everything you liked").into(),
        ..Default::default()
    }
}

pub(super) fn read_recents(body: &Value) -> Vec<String> {
    let at = |c: &Value| c["lastPlayedTime"].as_i64().or_else(|| c["lastPlayedTime"].as_str()?.parse().ok()).unwrap_or(0);
    let mut contexts: Vec<(i64, String)> = items(body, "/playContexts").map(|c| (at(c), text(c, "/uri"))).collect();
    contexts.retain(|(_, uri)| ["playlist", "album", "artist", "show"].contains(&uri.split(':').nth(1).unwrap_or("")) && !uri.ends_with(":collection"));
    contexts.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    contexts.into_iter().map(|(_, uri)| uri).collect()
}

async fn recents(http: &reqwest::Client, session: &Session) -> Result<Vec<Card>> {
    let path = format!("/recently-played/v3/user/{}/recently-played?format=json&offset=0&limit=20&filter=default", session.username());
    let bytes = session.spclient().request_as_json(&http::Method::GET, &path, None, None).await?;
    names(http, session, &read_recents(&serde_json::from_slice(&bytes)?)).await
}

pub(super) fn read_new_releases(body: &Value) -> Vec<Card> {
    items(body, "/data/whatsNewFeedItems/items").filter_map(|i| card(i.pointer("/content/data")?)).collect()
}

async fn releases(http: &reqwest::Client, session: &Session) -> Result<Vec<Card>> {
    let variables = json!({ "offset": 0, "limit": 30, "onlyUnPlayedItems": false, "includedContentTypes": [], "includeEpisodeContentRatingsV2": false });
    Ok(read_new_releases(&graphql(http, session, "queryWhatsNewFeed", HASH_RELEASES, variables).await?))
}

async fn spotify_home(http: &reqwest::Client, session: &Session) -> Result<Vec<Section>> {
    let variables = json!({
        "timeZone": zone_offset(), "sp_t": "", "facet": "", "sectionItemsLimit": 16,
        "homeEndUserIntegration": "INTEGRATION_WEB_PLAYER",
        "includeHomeChapterVideoCards": false, "includeEpisodeContentRatingsV2": false,
    });
    match graphql(http, session, "home", HASH_HOME, variables).await.map(|body| read_home(&body)) {
        Ok(sections) if !sections.is_empty() => return Ok(sections),
        Ok(_) => log::warn!("home came empty, trying the phone's"),
        Err(e) => log::warn!("home: {e:#}, trying the phone's"),
    }
    let path = format!("/homeview/v1/home?platform=android&locale={}", language::spotify_code());
    let bytes = session.spclient().request_as_json(&http::Method::GET, &path, None, None).await?;
    let sections = read_phone_home(&serde_json::from_slice(&bytes)?);
    ensure!(!sections.is_empty(), "empty home");
    Ok(sections)
}
