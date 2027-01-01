use std::collections::HashSet;

use super::search::KEYS;
use super::sheet::Action;
use super::menu::MENU;
use super::*;
use crate::app_data::{ArtistPage, Load, Section};
use crate::app_data::JamChange;
use crate::social::Friend;
use crate::spotify::QueueChange;

fn card(uri: &str) -> Card {
    Card { uri: uri.into(), title: uri.into(), ..Default::default() }
}

fn interface() -> (Interface, tokio::sync::mpsc::UnboundedReceiver<PlayerCommand>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let section = |n: usize| Section { style: Default::default(), title: "s".into(), cards: (0..n).map(|i| card(&format!("spotify:playlist:{i}"))).collect() };
    let app_data = AppData {
        home: Load::Loaded(Arc::new(vec![section(3), section(1)])),
        search: ("a".into(), Load::Loaded(Arc::new(vec![section(2)]))),
        ..Default::default()
    };
    let state = State { connected: true, user: "me".into(), ..Default::default() };
    let i = Interface::new(tx, Arc::new(Mutex::new(state)), Arc::new(Mutex::new(app_data)), Clock::default(), None, Settings::default());
    (i, rx)
}

/// Answers the open list's tracks, as Spotify would.
fn answer_tracks(i: &mut Interface) {
    let tracks = (0..3).map(|n| card(&format!("spotify:track:{n}"))).collect();
    i.app_data.lock().unwrap().tracks = (i.list.owner.uri.clone(), Load::Loaded(Arc::new(tracks)));
}

fn press(i: &mut Interface, keys: &[Key]) -> bool {
    keys.iter().fold(false, |_, t| i.key(*t))
}

fn commands(r: &mut tokio::sync::mpsc::UnboundedReceiver<PlayerCommand>) -> Vec<PlayerCommand> {
    std::iter::from_fn(|| r.try_recv().ok()).filter(|c| !matches!(c, PlayerCommand::Fetch(_))).collect()
}

#[test]
fn focus_stays_in_the_rows_and_left_opens_the_menu() {
    let (mut i, _r) = interface();
    press(&mut i, &[Key::Right, Key::Right, Key::Right, Key::Right]);
    assert_eq!(i.home.columns[0], 2);
    press(&mut i, &[Key::Down, Key::Down]);
    assert_eq!((i.home.line, i.in_mini), (1, false), "without a song there's no mini player to go down to");
    press(&mut i, &[Key::Left]);
    assert_eq!(i.menu, Some(0));
    press(&mut i, &[Key::Down, Key::Ok]);
    assert_eq!((i.screen, i.menu), (Screen::SearchFor, None));
}

#[test]
fn a_playlist_song_plays_in_context_and_back_retraces() {
    let (mut i, mut r) = interface();
    press(&mut i, &[Key::Ok]);
    answer_tracks(&mut i);
    press(&mut i, &[Key::Right, Key::Down, Key::Ok]);
    let done_list = commands(&mut r);
    let [PlayerCommand::Play { context, track, shuffle: false }] = &done_list[..] else { panic!("{done_list:?}") };
    assert_eq!((context.as_str(), track.as_deref()), ("spotify:playlist:0", Some("spotify:track:1")));
    assert_eq!(i.screen, Screen::NowPlaying);
    press(&mut i, &[Key::Back]);
    assert_eq!((i.screen, i.list.focus), (Screen::List, ListFocus::RowAt(1, false)), "back on the same row");
    press(&mut i, &[Key::Back]);
    assert_eq!((i.screen, i.menu), (Screen::Home, None));
}

#[test]
fn back_never_closes_without_asking() {
    let (mut i, _r) = interface();
    assert!(!press(&mut i, &[Key::Back, Key::Back]));
    assert_eq!(i.sheets.len(), 1);
    // the focused answer is to stay
    assert!(!press(&mut i, &[Key::Ok]));
    assert!(!press(&mut i, &[Key::Back, Key::Back]));
    assert!(press(&mut i, &[Key::Down, Key::Ok]));
}

#[test]
fn the_search_keyboard_types_erases_and_reaches_results() {
    let (mut i, _r) = interface();
    i.go_to(Screen::SearchFor);
    press(&mut i, &[Key::Ok, Key::Right, Key::Ok]);
    assert_eq!(i.search.term, "ab");
    press(&mut i, &[Key::Down; 7]);
    assert_eq!(i.search.key, KEYS.len());
    press(&mut i, &[Key::Ok, Key::Right, Key::Ok, Key::Ok]);
    assert_eq!(i.search.term, "a");
    press(&mut i, &[Key::Right, Key::Right]);
    assert!(i.search.in_results);
    press(&mut i, &[Key::Left]);
    assert!(!i.search.in_results);
}

#[test]
fn artist_has_tabs_and_back_goes_through_each_list() {
    let (mut i, mut r) = interface();
    i.open_card(card("spotify:artist:a"));
    answer_tracks(&mut i);
    let artist = ArtistPage { albums: vec![card("spotify:album:b")], ..Default::default() };
    i.app_data.lock().unwrap().artist = ("spotify:artist:a".into(), Load::Loaded(Arc::new(artist)));
    press(&mut i, &[Key::Right, Key::Up, Key::Right, Key::Down, Key::Ok]);
    assert_eq!(i.list.owner.uri, "spotify:album:b");
    press(&mut i, &[Key::Back]);
    assert_eq!((i.screen, i.list.owner.uri.as_str()), (Screen::List, "spotify:artist:a"));
    assert!(i.list.items().ready().is_some_and(|a| a[0].uri == "spotify:album:b"), "on the same tab, without loading again");
    press(&mut i, &[Key::Back]);
    assert_eq!(i.screen, Screen::Home);
    assert!(commands(&mut r).is_empty(), "opening an album plays nothing");
}

#[test]
fn a_long_path_goes_back_to_the_menu() {
    let (mut i, _r) = interface();
    for n in 0..40 {
        i.open_card(card(&format!("spotify:artist:{n}")));
    }
    assert!(i.path.len() <= MAX_PATH);
    press(&mut i, &[Key::Back; MAX_PATH]);
    assert_eq!(i.screen, Screen::Home);
}

#[test]
fn the_library_filter_shows_only_its_kind() {
    let cards = ["spotify:playlist:p", "spotify:album:a", "spotify:user:me:collection"].map(card);
    let shows = |filter| Library { filter, ..Default::default() }.shown(&cards).len();
    assert_eq!([0, 1, 2, 3].map(shows), [3, 2, 1, 0]);
}

fn playing(i: &mut Interface) {
    let mut state = i.state.lock().unwrap();
    (state.uri, state.id, state.title) = ("spotify:track:z".into(), "z".into(), "Z".into());
}

#[test]
fn like_and_radio_use_the_playing_song() {
    let (mut i, mut r) = interface();
    playing(&mut i);
    i.app_data.lock().unwrap().saved_items.insert("spotify:track:z".into(), false);
    i.go_to(Screen::NowPlaying);
    press(&mut i, &[Key::Down, Key::Left, Key::Left, Key::Ok]);
    assert!(matches!(r.try_recv(), Ok(PlayerCommand::Fetch(Request::SetSaved(uri, true))) if uri == "spotify:track:z"));
    i.playing_options();
    let radio = i.sheets[0].options.iter().position(|o| matches!(o.action, Action::Radio(_))).unwrap();
    i.focus_sheet(radio);
    press(&mut i, &[Key::Ok]);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::Play { context, .. }] if context == "spotify:station:track:z"));
    assert!(i.sheets.is_empty());
}

#[test]
fn adding_to_a_playlist_only_offers_mine() {
    let (mut i, mut r) = interface();
    let from = |uri: &str, owner_name: &str| Card { owner_name: owner_name.into(), ..card(uri) };
    i.app_data.lock().unwrap().library = Load::Loaded(Arc::new(vec![from("spotify:playlist:mine", "me"), from("spotify:playlist:hers", "her")]));
    i.options_for(card("spotify:track:z"));
    let spot = i.sheets[0].options.iter().position(|o| matches!(o.action, Action::ChoosePlaylist(_))).unwrap();
    i.focus_sheet(spot);
    press(&mut i, &[Key::Ok]);
    assert_eq!((i.sheets.len(), i.sheets[1].options.len()), (2, 2), "a nova e a minha");
    press(&mut i, &[Key::Back]);
    assert_eq!(i.sheets.len(), 1, "back brings the previous sheet");
    press(&mut i, &[Key::Ok, Key::Ok]);
    let request = std::iter::from_fn(|| r.try_recv().ok()).last();
    assert!(matches!(request, Some(PlayerCommand::Fetch(Request::AddToList(list, song))) if (list.as_str(), song.as_str()) == ("spotify:playlist:mine", "spotify:track:z")));
}

#[test]
fn the_queue_is_edited_from_its_row() {
    let (mut i, mut r) = interface();
    playing(&mut i);
    let line = |uri: &str| crate::spotify::Queued { uri: uri.into(), ..Default::default() };
    i.state.lock().unwrap().queue = vec![line("spotify:track:a"), line("spotify:track:b")];
    i.go_to(Screen::NowPlaying);
    i.playing.focus = PlayingFocus::Button(playing::QUEUE);
    press(&mut i, &[Key::Ok, Key::Down, Key::Ok]);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::QueueChange(QueueChange::PlayNow(1))]));
    press(&mut i, &[Key::Right, Key::Ok]);
    let actions: Vec<_> = i.sheets[0].options.iter().map(|o| o.action.clone()).collect();
    assert!(actions.contains(&Action::QueueChange(QueueChange::MoveUp(1))) && !actions.contains(&Action::QueueChange(QueueChange::MoveDown(1))), "the last one doesn't go down");
    press(&mut i, &[Key::Back, Key::Back]);
    assert_eq!((i.screen, i.playing.focus), (Screen::NowPlaying, PlayingFocus::Button(playing::QUEUE)));
}

#[test]
fn signing_out_asks_first() {
    let (mut i, mut r) = interface();
    i.go_to(Screen::Settings);
    i.panel.focus = crate::settings::OPTIONS.len();
    press(&mut i, &[Key::Ok]);
    assert_eq!((i.screen, i.here()), (Screen::Account, ACCOUNT));
    press(&mut i, &[Key::Ok, Key::Ok]);
    assert!(commands(&mut r).is_empty(), "the focused answer is to stay");
    press(&mut i, &[Key::Ok, Key::Down, Key::Ok]);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::SignOut]));
}

#[test]
fn only_sound_settings_restart_the_player() {
    let (mut i, mut r) = interface();
    i.go_to(Screen::Settings);
    // quality: from high to normal
    press(&mut i, &[Key::Ok, Key::Up, Key::Ok]);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::Restart(a)] if a.choice(crate::settings::Item::Quality) == 1));
    i.fit_rows(crate::settings::Item::InterfaceSize, 2);
    assert!(commands(&mut r).is_empty());
    assert!(i.settings.scale() > 1.1);
}

#[test]
fn the_sleep_timer_pauses_only_once() {
    let (mut i, mut r) = interface();
    let mut state = State { playing: true, duration_ms: 60_000, ..Default::default() };
    i.sleep_timer = Some(SleepTimer::Until(Instant::now() + Duration::from_secs(60)));
    i.watch_sleep(&state);
    assert!(commands(&mut r).is_empty());
    i.sleep_timer = Some(SleepTimer::Until(Instant::now()));
    i.watch_sleep(&state);
    i.watch_sleep(&state);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::PlayPause]));
    // already paused: turning it off can't press play
    (i.sleep_timer, state.playing) = (Some(SleepTimer::Until(Instant::now())), false);
    i.watch_sleep(&state);
    assert!(commands(&mut r).is_empty() && i.sleep_timer.is_none());
}

#[test]
fn position_moves_softly_and_jumps_on_seek() {
    let (mut i, _r) = interface();
    let mut state = State { duration_ms: 200_000, ..Default::default() };
    state.set_position(50_000, true);
    i.settle_position(&state, 0.016);
    assert!((i.position_now - 50_000.0).abs() < 50.0);
    // small jerk from the player: it catches up without jumping
    state.set_position(50_400, true);
    let before = i.position_now;
    i.settle_position(&state, 0.016);
    assert!(i.position_now - before < 80.0);
    state.set_position(90_000, true);
    i.settle_position(&state, 0.016);
    assert!((i.position_now - 90_000.0).abs() < 50.0);
}

#[test]
fn scrolling_keeps_the_focus_visible() {
    use super::pieces::scroll_to;
    // 10 rows of 100 in a window of 400
    assert_eq!(scroll_to(0.0, 1, 100, 400, 10), 0.0);
    assert_eq!(scroll_to(0.0, 5, 100, 400, 10), 300.0);
    assert_eq!(scroll_to(0.0, 9, 100, 400, 10), 600.0);
    assert_eq!(scroll_to(600.0, 9, 100, 400, 2), 0.0, "everything fits");
}

#[test]
fn the_theme_follows_the_cover_and_text_stays_readable() {
    for color in [Color::RGB(200, 20, 20), Color::RGB(20, 200, 40), Color::RGB(30, 40, 220), Color::RGB(90, 90, 90), Color::RGB(255, 255, 255)] {
        for black in [false, true] {
            let theme = Theme::from(color, black);
            let light = |c: Color| 0.2126 * f32::from(c.r) + 0.7152 * f32::from(c.g) + 0.0722 * f32::from(c.b);
            assert!(light(theme.primary) - light(theme.on_primary) > 110.0, "{color:?} {theme:?}");
            assert!(light(DIM_TEXT) - light(theme.container) > 90.0, "{color:?} {theme:?}");
            assert!(light(theme.background) < 30.0, "{color:?} {theme:?}");
        }
    }
}

/// Every `t("…")` in the code, the settings' texts and the notices have a translation.
#[test]
fn nothing_is_left_untranslated() {
    let sources = [
        include_str!("mod.rs"),
        include_str!("settings.rs"),
        include_str!("library.rs"),
        include_str!("search.rs"),
        include_str!("sign_in.rs"),
        include_str!("sheet.rs"),
        include_str!("home.rs"),
        include_str!("list.rs"),
        include_str!("pieces.rs"),
        include_str!("playing.rs"),
        include_str!("controls.rs"),
        include_str!("../settings.rs"),
        include_str!("../app_data.rs"),
        include_str!("../playlist.rs"),
        include_str!("../spotify.rs"),
        include_str!("../lib.rs"),
    ];
    // a loose word can't be guessed from the code: these lists say which ones there are
    let from_options = crate::settings::OPTIONS.iter().flat_map(|f| [f.group, f.title, f.detail].into_iter().chain(f.options.iter().map(|(_, name)| *name)));
    let outside = |text: &&str| !text.ends_with(" s") && !["English", "Русский", "Materialfy TV"].contains(text);
    let from_screens = MENU.iter().map(|(.., name)| *name).chain(library::FILTERS.iter().flat_map(|(name, _, is_blank)| [*name, *is_blank])).chain(list::TABS);
    let mut missing_ones: HashSet<&str> = from_options.filter(outside).chain(from_screens).filter(|text| !language::has_translation(text)).collect();
    for source in sources {
        let code = source.split("#[cfg(test)]").next().unwrap();
        // log lines, formats and API names aren't read by anyone on screen
        for line in code.lines().filter(|l| !["log::", "//", "bail!", "context(", "expect(", "ensure!", "anyhow!", "Mozilla", "let verses = [", "Album\" =>"].iter().any(|outside| l.contains(outside))) {
            let chunks: Vec<&str> = line.split('"').collect();
            for (before, text) in chunks.iter().zip(&chunks[1..]).step_by(2) {
                let text = *text;
                let for_people = [" t(", "(t(", "::t("].iter().any(|call_text| before.ends_with(call_text)) || before.contains("choice(icon::") && !text.is_empty() || (text.contains(' ') && text.starts_with(|c: char| c.is_uppercase()));
                if for_people && text != "Materialfy TV" && !text.contains(['{', '<', '\\']) && !language::has_translation(text) {
                    missing_ones.insert(text);
                }
            }
        }
    }
    assert!(missing_ones.is_empty(), "{missing_ones:#?}");
}

#[test]
fn holding_ok_opens_options_and_a_tap_opens_the_item() {
    let (mut i, _r) = interface();
    i.press_ok(false);
    assert_eq!(i.screen, Screen::Home, "waits for the release");
    i.release_ok();
    assert_eq!(i.screen, Screen::List);
    let (mut i, _r) = interface();
    i.press_ok(false);
    i.ok_since = Instant::now().checked_sub(HOLD);
    i.watch_ok();
    i.press_ok(true);
    i.release_ok();
    assert_eq!((i.screen, i.sheets.len()), (Screen::Home, 1), "releasing afterwards picks nothing");
    // where there are no options, OK counts right away
    i.press_ok(false);
    assert!(i.sheets.is_empty());
}

#[test]
fn a_held_arrow_speeds_up_and_stops_at_the_end() {
    let (mut i, _r) = interface();
    press(&mut i, &[Key::Ok]);
    let tracks = (0..100).map(|n| card(&format!("spotify:track:{n}"))).collect();
    i.app_data.lock().unwrap().tracks = (i.list.owner.uri.clone(), Load::Loaded(Arc::new(tracks)));
    press(&mut i, &[Key::Right]);
    for times in 1..=40 {
        i.hold_arrow(Key::Down, times);
    }
    assert_eq!(i.list.focus, ListFocus::RowAt(99, false));
}

#[test]
fn recent_search_returns_with_ok_and_leaves_with_the_account() {
    let (mut i, mut r) = interface();
    i.go_to(Screen::SearchFor);
    i.search.recents = vec!["mpb".into(), "samba".into()];
    press(&mut i, &[Key::Right; 6]);
    press(&mut i, &[Key::Down, Key::Ok]);
    assert_eq!(i.search.term, "samba");
    assert!(matches!(std::iter::from_fn(|| r.try_recv().ok()).last(), Some(PlayerCommand::Fetch(Request::SearchFor(term))) if term == "samba"));
    i.forget_searches();
    assert!(i.search.recents.is_empty());
}

#[test]
fn only_removes_songs_from_my_playlists() {
    let (mut i, _r) = interface();
    let song = Card { uid: "u1".into(), ..card("spotify:track:z") };
    for (owner_name, offers) in [("me", true), ("her", false)] {
        i.open_card(Card { owner_name: owner_name.into(), ..card("spotify:playlist:p") });
        i.options_for(song.clone());
        let has = i.sheets[0].options.iter().any(|o| o.action == Action::AskRemove { list: "spotify:playlist:p".into(), uid: "u1".into() });
        assert_eq!(has, offers, "{owner_name}");
        i.sheets.clear();
    }
}

#[test]
fn the_chosen_song_shows_before_the_sound() {
    let (mut i, _r) = interface();
    let song = Card { title: "New".into(), ..card("spotify:track:n") };
    i.open_card(song);
    let mut state = i.state.lock().unwrap().clone();
    assert_eq!(i.on_screen(&state).title, "New", "and not \"Nothing playing\"");
    state.title = "Old".into();
    assert_eq!(i.on_screen(&state).title, "New");
    // it started: what the player says counts
    (state.changes, state.title) = (1, "New (live)".into());
    assert_eq!(i.on_screen(&state).title, "New (live)");
    assert!(i.playing.opening.is_none());
}

#[test]
fn removing_the_last_song_keeps_the_focus() {
    let (mut i, _r) = interface();
    press(&mut i, &[Key::Ok]);
    answer_tracks(&mut i);
    press(&mut i, &[Key::Right, Key::Down, Key::Down]);
    let two = (0..2).map(|n| card(&format!("spotify:track:{n}"))).collect();
    i.app_data.lock().unwrap().tracks.1 = Load::Loaded(Arc::new(two));
    i.refresh_list();
    assert_eq!(i.list.focus, ListFocus::RowAt(1, false));
}

#[test]
fn a_chosen_verse_becomes_a_seek() {
    use crate::app_data::{Lyrics, Verse};
    let (mut i, mut r) = interface();
    playing(&mut i);
    i.go_to(Screen::NowPlaying);
    let verse = |start_ms, text: &str| Verse { start_ms, text: text.into(), ..Default::default() };
    i.playing.by_letter(Lyrics { verses: vec![verse(0, "a"), verse(4000, ""), verse(8000, "b")], synced: true, ..Default::default() });
    i.position_now = 1000.0;
    press(&mut i, &[Key::Right, Key::Right, Key::Right, Key::Down]);
    assert_eq!(i.playing.focus, PlayingFocus::Verse(2), "skips the empty verse");
    press(&mut i, &[Key::Ok]);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::Seek(7000)]));
    press(&mut i, &[Key::Back]);
    assert_eq!((i.screen, i.playing.focus), (Screen::NowPlaying, PlayingFocus::Button(4)), "goes back to where it entered");
}

#[test]
fn changing_songs_with_a_verse_chosen_is_safe() {
    use crate::app_data::{Lyrics, Verse};
    let (mut i, _r) = interface();
    playing(&mut i);
    i.go_to(Screen::NowPlaying);
    let lyrics = |n: u32| Lyrics { verses: (0..n).map(|v| Verse { start_ms: v * 1000, text: "a".into(), ..Default::default() }).collect(), synced: true, ..Default::default() };
    i.playing.by_letter(lyrics(9));
    i.position_now = 8500.0;
    press(&mut i, &[Key::Right, Key::Right, Key::Right]);
    assert_eq!(i.playing.focus, PlayingFocus::Verse(8));
    i.playing.by_letter(lyrics(2));
    press(&mut i, &[Key::Ok]);
    assert_eq!(i.playing.focus, PlayingFocus::default());
}

#[test]
fn the_menu_photo_opens_the_account_and_numbers_open_the_library() {
    let (mut i, _r) = interface();
    press(&mut i, &[Key::Back]);
    press(&mut i, &[Key::Down; 8]);
    assert_eq!(i.menu, Some(ACCOUNT));
    press(&mut i, &[Key::Ok]);
    assert_eq!((i.screen, i.menu), (Screen::Account, None));
    press(&mut i, &[Key::Down, Key::Right, Key::Right, Key::Ok]);
    assert_eq!((i.screen, i.library.filter), (Screen::Library, 2), "Albums");
    press(&mut i, &[Key::Back]);
    assert_eq!((i.screen, i.menu), (Screen::Account, None));
    i.watch_account("me");
    assert_eq!(i.screen, Screen::Account, "the first account changes nothing");
    i.watch_account("other");
    assert_eq!(i.screen, Screen::Home);
}

#[test]
fn smart_shuffle_starts_from_the_playlist_page() {
    let (mut i, mut r) = interface();
    i.open_card(card("spotify:playlist:p"));
    press(&mut i, &[Key::Down, Key::Down]);
    commands(&mut r);
    press(&mut i, &[Key::Ok]);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::Play { context, track: None, shuffle: true }] if context.starts_with("spotify:playlist:p?")));
    i.open_card(card("spotify:album:a"));
    press(&mut i, &[Key::Down, Key::Down]);
    commands(&mut r);
    press(&mut i, &[Key::Ok]);
    assert!(matches!(r.try_recv(), Ok(PlayerCommand::Fetch(Request::SetSaved(..)))), "albums have no Smart Shuffle");
}

#[test]
fn top_played_asks_each_period_once() {
    let (mut i, mut r) = interface();
    i.go_to(Screen::Account);
    press(&mut i, &[Key::Down, Key::Down]);
    commands(&mut r);
    press(&mut i, &[Key::Right]);
    assert!(matches!(r.try_recv(), Ok(PlayerCommand::Fetch(Request::TopPlayed(p))) if p == "SHORT_TERM"));
    i.app_data.lock().unwrap().top_played = ("SHORT_TERM".into(), Load::Loaded(Arc::default()));
    press(&mut i, &[Key::Ok, Key::Left, Key::Right]);
    assert!(r.try_recv().is_err());
}

#[test]
fn choosing_a_device_moves_the_song() {
    let (mut i, mut r) = interface();
    let device = |id: &str, here| crate::spotify::Device { id: id.into(), name: id.into(), icon: "", active: here, here };
    i.state.lock().unwrap().devices = vec![device("tv", true), device("pc", false)];
    i.show_devices();
    press(&mut i, &[Key::Down, Key::Ok]);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::ShowDevices, PlayerCommand::MoveTo(id)] if id == "pc"));
}

#[test]
fn a_folder_opens_returns_to_the_same_place_and_has_no_filter() {
    let (mut i, _r) = interface();
    let folder = "spotify:user:eu:folder:1";
    i.app_data.lock().unwrap().library = Load::Loaded(Arc::new(vec![card("spotify:playlist:a"), card(folder)]));
    i.go_to(Screen::Library);
    i.library.grid.focus = 1;
    press(&mut i, &[Key::Ok]);
    assert!(matches!(i.shelf(), Load::Pending));
    i.app_data.lock().unwrap().folder = (folder.into(), Load::Loaded(Arc::new(vec![card("spotify:playlist:b")])));
    press(&mut i, &[Key::Up, Key::Ok]);
    assert_eq!((i.screen, i.list.owner.uri.as_str()), (Screen::List, "spotify:playlist:b"));
    press(&mut i, &[Key::Back, Key::Back]);
    assert_eq!((i.screen, i.library.folders.len(), i.library.grid.focus), (Screen::Library, 0, 1));
}

#[test]
fn the_dj_plays_directly() {
    let (mut i, mut r) = interface();
    i.open_card(card(crate::app_data::DJ));
    assert_eq!(i.screen, Screen::NowPlaying);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::Play { track: None, .. }]));
}

#[test]
fn a_new_playlist_starts_with_the_song() {
    let (mut i, mut r) = interface();
    i.options_for(Card { subtitle: "Banda".into(), ..card("spotify:track:x") });
    while i.sheets[0].options[i.sheets[0].focus].action != Action::ChoosePlaylist("spotify:track:x".into()) {
        i.key(Key::Down);
    }
    while r.try_recv().is_ok() {}
    press(&mut i, &[Key::Ok, Key::Ok, Key::Down, Key::Ok]);
    let Ok(PlayerCommand::Fetch(Request::CreatePlaylist(name, song))) = r.try_recv() else { panic!("not created") };
    assert_eq!((name.as_str(), song.as_str(), i.sheets.len()), ("spotify:track:x", "spotify:track:x", 0));
}

#[test]
fn friends_play_what_they_hear_and_leaving_a_jam_asks_first() {
    let (mut i, mut r) = interface();
    i.app_data.lock().unwrap().friends = Load::Loaded(Arc::new(vec![Friend { listening_to: card("spotify:track:m"), ..Default::default() }]));
    i.go_to(Screen::Friends);
    press(&mut i, &[Key::Right, Key::Ok]);
    assert!(matches!(r.try_recv(), Ok(PlayerCommand::Fetch(Request::Jam(JamChange::Start)))));
    i.app_data.lock().unwrap().jam = Load::Loaded(Arc::new(Some(Default::default())));
    press(&mut i, &[Key::Ok]);
    assert!(r.try_recv().is_err(), "only asks");
    press(&mut i, &[Key::Down, Key::Ok]);
    assert!(matches!(r.try_recv(), Ok(PlayerCommand::Fetch(Request::Jam(JamChange::Leave)))));
    press(&mut i, &[Key::Left, Key::Ok]);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::Play { context, .. }] if context == "spotify:track:m"));
}

#[test]
fn a_chat_only_sends_on_the_second_ok() {
    use crate::chat::{Content, Chat, ChatMessage};
    let (mut i, mut r) = interface();
    let chat_open = Chat { id: "c".into(), messages: vec![ChatMessage { card: Some(card("spotify:track:m")), ..Default::default() }], ..Default::default() };
    {
        let mut app_data = i.app_data.lock().unwrap();
        app_data.chats = Load::Loaded(Arc::new(vec![chat_open.clone()]));
        app_data.chat_open = ("c".into(), Load::Loaded(Arc::new(chat_open)));
    }
    i.go_to(Screen::Friends);
    press(&mut i, &[Key::Up, Key::Right, Key::Down, Key::Ok]);
    assert!(matches!(r.try_recv(), Ok(PlayerCommand::Fetch(Request::Chat(id))) if id == "c"));
    press(&mut i, &[Key::Right, Key::Ok]);
    assert!(r.try_recv().is_err(), "the first OK only picks");
    press(&mut i, &[Key::Right, Key::Left, Key::Ok]);
    assert!(r.try_recv().is_err(), "changing the reply undoes the pick");
    press(&mut i, &[Key::Ok]);
    assert!(matches!(r.try_recv(), Ok(PlayerCommand::Fetch(Request::Say(id, Content::Texto(_)))) if id == "c"));
    press(&mut i, &[Key::Up, Key::Ok]);
    assert!(matches!(&commands(&mut r)[..], [PlayerCommand::Play { context, .. }] if context == "spotify:track:m"));
}
