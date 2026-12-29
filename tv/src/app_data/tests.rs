use super::home::*;
use super::*;

fn cover(url: &str) -> Value {
    json!({ "sources": [{ "url": "https://p", "width": 64 }, { "url": url, "width": 300 }, { "url": "https://g", "width": 640 }] })
}

fn song() -> Value {
    json!({ "__typename": "Track", "uri": "spotify:track:t", "name": "Evidências", "duration": { "totalMilliseconds": 279000 },
        "artists": { "items": [{ "profile": { "name": "Chitãozinho" } }, { "profile": { "name": "Xororó" } }] },
        "albumOfTrack": { "coverArt": cover("https://m") } })
}

#[test]
fn home_becomes_sections_and_skips_the_unknown() {
    let playlist = json!({ "__typename": "Playlist", "uri": "spotify:playlist:p", "name": "Mix", "description": "With <a href=x>Djavan</a> &amp; more",
        "images": { "items": [cover("https://c")] } });
    let body = json!({ "data": { "home": { "sectionContainer": { "sections": { "items": [
        { "data": { "title": { "transformedLabel": "Made for you" } }, "sectionItems": { "items": [
            { "content": { "data": playlist } }, { "content": { "data": { "__typename": "NotFound" } } }] } },
        { "data": {}, "sectionItems": { "items": [] } }
    ] } } } } });
    let sections = read_home(&body);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].cards.len(), 1);
    assert_eq!((sections[0].cards[0].subtitle.as_str(), sections[0].cards[0].cover.as_str()), ("With Djavan & more", "https://c"));
}

#[test]
fn library_opens_the_users_liked_songs() {
    let body = json!({ "data": { "me": { "libraryV3": { "items": [
        { "item": { "_uri": "spotify:collection:tracks", "data": { "__typename": "PseudoPlaylist", "name": "Liked Songs", "count": 321 } } },
        { "item": { "_uri": "spotify:user:x:folder:1", "data": { "__typename": "Folder", "name": "Folder" } } },
        { "item": { "_uri": "spotify:artist:a", "data": { "__typename": "Artist", "uri": "spotify:artist:a", "profile": { "name": "Muse" } } } }
    ] } } } });
    let cards = read_library(&body, "me");
    assert_eq!(cards.iter().map(|c| c.uri.as_str()).collect::<Vec<_>>(), ["spotify:user:me:collection", "spotify:user:x:folder:1", "spotify:artist:a"]);
    assert_eq!((cards[0].kind(), cards[0].count, cards[1].kind()), ("collection", 321, "folder"));
}

#[test]
fn search_and_names_read_the_same_song() {
    let found_it = read_search(&json!({ "data": { "searchV2": { "tracksV2": { "items": [{ "item": { "data": song() } }] }, "artists": { "items": [] } } } }));
    let names = read_names(&json!({ "data": { "lookup": [{ "data": song() }, { "__typename": "UnknownTypeWrapper" }] } }));
    assert_eq!((found_it.len(), found_it[0].title.as_str()), (1, "Songs"));
    assert_eq!(found_it[0].cards, names);
    assert_eq!((names[0].subtitle.as_str(), names[0].duration_ms, names[0].cover.as_str()), ("Chitãozinho, Xororó", 279_000, "https://m"));
    assert!(names[0].is_track());
}

#[test]
fn artist_page_splits_albums_singles_and_similar() {
    let album = |id: &str| json!({ "uri": format!("spotify:album:{id}"), "name": id, "date": { "year": 1990 }, "coverArt": cover("https://m") });
    let group = |id: &str| json!({ "releases": { "items": [album(id)] } });
    let body = json!({ "data": { "artistUnion": {
        "visuals": { "avatarImage": cover("https://photo") },
        "stats": { "monthlyListeners": 1_234_567 },
        "relatedContent": { "relatedArtists": { "items": [{ "uri": "spotify:artist:z", "profile": { "name": "Zé" } }, { "uri": "spotify:artist:y" }] } },
        "discography": {
            "popularReleasesAlbums": { "items": [album("a"), album("s")] },
            "albums": { "items": [group("a"), group("b")] },
            "singles": { "items": [group("s")] } } } } });
    let artist = read_artist(&body);
    let names = |list: &[Card]| list.iter().map(|a| a.title.clone()).collect::<Vec<_>>();
    assert_eq!((names(&artist.albums), names(&artist.singles)), (vec!["a".to_owned(), "b".into()], vec!["s".to_owned()]));
    assert_eq!((names(&artist.similar), artist.listeners), (vec!["Zé".to_owned()], 1_234_567));
    assert_eq!((artist.albums[0].subtitle.as_str(), artist.photo.as_str()), ("1990", "https://photo"));
}

#[test]
fn lyrics_keep_word_times_even_estimated_ones() {
    let word = |x: &str, s: f64, e: f64| mf_lyrics::Word { x: x.into(), s, e, p: None };
    let line = |estimated| Line::words(1.5, 3.0, vec![word("Hi ", 1.5, 2.0), word("folks", 2.0, 3.0)], estimated);
    let verses = verses_from(&[line(false), line(true), Line::Gap { gap: true, t: 3.0, e: 9.0 }]);
    assert_eq!((verses[0].start_ms, verses[0].text.as_str()), (1500, "Hi folks"));
    assert_eq!(verses[0].words, [(1500, 2000, "Hi ".to_owned()), (2000, 3000, "folks".to_owned())]);
    assert_eq!(verses[1].words, verses[0].words, "estimated times animate too");
    assert!(verses[2].text.is_empty());
    let stop = idle_lyrics(&json!({ "lyrics": { "syncType": "UNSYNCED", "lines": [{ "startTimeMs": "0", "words": "Oi" }] } }));
    assert!(!stop.synced && stop.verses[0].text == "Oi");
}

#[test]
fn recents_come_newest_first_without_liked() {
    let body = json!({ "playContexts": [
        { "uri": "spotify:album:old", "lastPlayedTime": "5" }, { "uri": "spotify:user:me:collection", "lastPlayedTime": 9 },
        { "uri": "spotify:playlist:new", "lastPlayedTime": 8 }] });
    assert_eq!(read_recents(&body), ["spotify:playlist:new", "spotify:album:old"]);
}

#[test]
fn podcasts_know_where_they_stopped() {
    let episode = |uri: &str, ms: u32, state: &str| json!({ "entity": { "_uri": uri, "data": { "__typename": "Episode", "playedState": { "playPositionMilliseconds": ms, "state": state } } } });
    let body = json!({ "data": { "podcastUnionV2": { "episodesV2": { "items": [episode("a", 61000, "IN_PROGRESS"), episode("b", 0, "COMPLETED"), {}] } } } });
    let stops = read_stops(&body);
    assert_eq!((stops.len(), stops["a"], stops["b"]), (2, (61000, false), (0, true)));
}

#[test]
fn canvas_only_counts_when_it_is_a_video() {
    let body = |kind: &str| json!({ "data": { "trackUnion": { "canvas": { "type": kind, "url": "https://c/x.mp4" } } } });
    assert_eq!(read_canvas(&body("VIDEO_LOOPING")).as_deref(), Some("https://c/x.mp4"));
    assert_eq!((read_canvas(&body("IMAGE")), read_canvas(&json!({ "data": { "trackUnion": { "canvas": null } } }))), (None, None));
}

#[test]
fn home_has_radio_quick_access_and_no_repeats() {
    let card = |uri: &str| Card { uri: uri.into(), title: uri.into(), ..Default::default() };
    let shortcuts = Section { style: RowStyle::Shortcut, title: "x".into(), cards: ["spotify:playlist:1", "spotify:playlist:1", "spotify:track:9"].map(card).to_vec() };
    let done = Section { title: "Made for you".into(), cards: vec![card("spotify:playlist:7")], ..Default::default() };
    let recents = Section { title: "r".into(), cards: ["spotify:playlist:1", "spotify:artist:2", "spotify:album:3"].map(card).to_vec(), ..Default::default() };
    let home = build_home(vec![shortcuts, done], Some(recents), None, (vec![card("spotify:artist:5")], Vec::new()), "me");
    let styles: Vec<RowStyle> = home.iter().map(|s| s.style).collect();
    assert_eq!(styles, [RowStyle::Radio, RowStyle::Radio, RowStyle::Shortcut, RowStyle::Cards, RowStyle::Cards, RowStyle::Cards]);
    let uris = |i: usize| home[i].cards.iter().map(|c| c.uri.as_str()).collect::<Vec<_>>();
    assert_eq!(uris(1), ["spotify:playlist:1", "spotify:album:3"], "artists already have their row");
    assert_eq!(uris(2), ["spotify:user:me:collection", "spotify:playlist:1", "spotify:artist:2", "spotify:album:3"]);
}

#[test]
fn the_dj_shows_and_does_not_open_as_a_list() {
    let playlist = |uri: &str| card(&json!({ "__typename": "Playlist", "uri": uri, "name": "DJ" }));
    assert!(playlist(DJ).is_some_and(|c| c.is_dj()));
    assert!(playlist("spotify:playlist:other").is_some_and(|c| !c.is_dj()));
}

#[test]
fn canvas_keeps_the_current_one_and_the_next() {
    let mut app_data = AppData::default();
    assert!(app_data.reserve_canvas("a"));
    assert!(!app_data.reserve_canvas("a"), "already on its way");
    assert!(app_data.reserve_canvas("b"));
    assert!(app_data.reserve_canvas("c"));
    assert_eq!(app_data.canvas.iter().map(|(uri, _)| uri.as_str()).collect::<Vec<_>>(), ["b", "c"]);
    app_data.canvas[0].1 = Load::Failed;
    assert!(app_data.reserve_canvas("b"), "a failed one is asked for again");
}
