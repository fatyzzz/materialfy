use super::*;

#[test]
fn position_only_moves_while_playing_and_stops_at_the_end() {
    let mut state = State { duration_ms: 1000, ..Default::default() };
    state.set_position(400, false);
    assert_eq!(state.position_now(), 400);
    state.set_position(400, true);
    state.measured_at -= Duration::from_secs(5);
    assert_eq!(state.position_now(), 1000);
}

#[test]
fn each_tv_has_its_own_lasting_identity() {
    let base = std::env::temp_dir().join(format!("materialfy-tv-{}", std::process::id()));
    let [a, b] = ["a", "b"].map(|n| base.join(n));
    for folder in [&a, &b] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let first_one = identity(Some(&a));
    assert_eq!((first_one.len(), identity(Some(&a))), (40, first_one.clone()));
    assert_ne!(identity(Some(&b)), first_one);
    std::fs::write(a.join("device"), "broken").unwrap();
    assert_eq!(identity(Some(&a)).len(), 40);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn modes_and_queue_follow_what_spotify_published() {
    let mut published = PlayerState::new();
    let options = published.options.mut_or_insert_default();
    options.shuffling_context = true;
    options.repeating_context = true;
    for uri in ["spotify:track:a", "spotify:delimiter", "spotify:episode:b"] {
        published.next_tracks.push(ProvidedTrack { uri: uri.into(), ..Default::default() });
    }
    let mut state = State::default();
    state.publish(&published);
    assert!(state.shuffle);
    assert_eq!(state.repeat_mode, RepeatMode::All);
    assert_eq!(state.queue.iter().map(|f| (f.uri.as_str(), f.place)).collect::<Vec<_>>(), [("spotify:track:a", 0), ("spotify:episode:b", 2)]);
}

#[test]
fn changing_the_queue_skips_delimiters_and_hits_the_right_song() {
    let mut published = PlayerState::new();
    for uri in ["spotify:track:a", "spotify:delimiter", "spotify:track:b", "spotify:track:c"] {
        published.next_tracks.push(ProvidedTrack { uri: uri.into(), uid: uri.into(), ..Default::default() });
    }
    let mut state = State::default();
    state.publish(&published);
    let order = |change| {
        let body = queue_command(&published, &state.queue, change)?;
        let tracks = body["command"]["next_tracks"].as_array()?;
        Some(tracks.iter().map(|f| f["uri"].as_str().unwrap().rsplit(':').next().unwrap().to_owned()).collect::<Vec<_>>().join(" "))
    };
    assert_eq!(order(QueueChange::Remove(1)).as_deref(), Some("a delimiter c"));
    assert_eq!(order(QueueChange::MoveUp(1)).as_deref(), Some("b delimiter a c"));
    assert_eq!(order(QueueChange::MoveDown(1)).as_deref(), Some("a delimiter c b"));
    assert_eq!((order(QueueChange::MoveUp(0)), order(QueueChange::MoveDown(2)), order(QueueChange::Remove(9))), (None, None, None));
    let seek = queue_command(&published, &state.queue, QueueChange::PlayNow(2)).unwrap();
    assert_eq!((&seek["command"]["endpoint"], &seek["command"]["track"]["uri"]), (&json!("skip_next"), &json!("spotify:track:c")));
    published.next_tracks.remove(0);
    assert!(queue_command(&published, &state.queue, QueueChange::Remove(1)).is_none(), "the queue moved");
}

#[test]
fn podcasts_resume_from_the_last_device() {
    let folder = std::env::temp_dir().join(format!("materialfy-tv-stops-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut stops = Stops::load_from(Some(&folder));
    assert_eq!(stops.begin("e", Some(5_000)), 5_000);
    stops.note("e", 60_000, 3_600_000);
    let mut stops = Stops::load_from(Some(&folder));
    assert_eq!(stops.begin("e", Some(5_000)), 60_000, "the account didn't change: the TV's counts");
    assert_eq!(stops.begin("e", None), 60_000, "without internet too");
    assert_eq!(stops.begin("e", Some(90_000)), 90_000, "listened on the phone later");
    stops.note("e", 3_590_000, 3_600_000);
    assert_eq!(stops.begin("e", Some(90_000)), 0, "listened to the end");
    std::fs::write(folder.join("stops.json"), "{\"e\":[1],\"f\":[7,0,1]}").unwrap();
    let mut stops = Stops::load_from(Some(&folder));
    assert_eq!((stops.begin("e", None), stops.begin("f", None)), (0, 7));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn shuffle_has_three_steps_only_on_playlists() {
    let step = |context: &str, shuffle, smart, suggested| shuffle_step(&State { context: context.into(), shuffle, smart, suggested, ..Default::default() });
    let list = "spotify:playlist:p";
    assert_eq!(step(list, false, false, false), ShuffleStep::TurnOn);
    assert_eq!(step(list, true, false, false), ShuffleStep::Enhance);
    assert_eq!(step(list, true, true, false), ShuffleStep::Back);
    assert_eq!(step(list, true, true, true), ShuffleStep::TurnOff, "the suggestion playing isn't cut");
    assert_eq!(step("spotify:album:a", true, false, false), ShuffleStep::TurnOff);
}

#[test]
fn suggestions_show_in_the_published_state() {
    let mut published = PlayerState { context_uri: format!("spotify:playlist:p{WITH_SUGGESTIONS}"), ..Default::default() };
    published.options.mut_or_insert_default().shuffling_context = true;
    let mut suggested = ProvidedTrack { uri: "spotify:track:b".into(), ..Default::default() };
    suggested.metadata.insert("provider".into(), "enhanced_recommendation".into());
    published.next_tracks = vec![ProvidedTrack { uri: "spotify:track:a".into(), ..Default::default() }, suggested];
    let mut state = State::default();
    state.publish(&published);
    assert_eq!((state.context.as_str(), state.smart), ("spotify:playlist:p", true));
    assert_eq!(state.queue.iter().map(|f| f.suggested).collect::<Vec<_>>(), [false, true]);
}

#[test]
fn suggestions_only_leave_at_the_start_of_the_next_track() {
    let mut now = State { context: "spotify:playlist:p".into(), with_suggestions: true, suggested: true, duration_ms: 200_000, ..Default::default() };
    assert!(!suggestion_left_over(&now), "the suggestion still plays");
    now.suggested = false;
    assert!(suggestion_left_over(&now));
    assert!(!time_to_clean(&now), "still loading: try on the next publication");
    now.set_position(120_000, true);
    assert!(!time_to_clean(&now), "position of the previous song");
    now.set_position(300, true);
    assert!(time_to_clean(&now));
    now.shuffle = true;
    assert!(!suggestion_left_over(&now), "turned on again");
}

#[test]
fn taking_over_keeps_the_same_song() {
    let list = "spotify:playlist:p";
    let queue = vec![Queued { uri: "spotify:track:b".into(), ..Default::default() }];
    let mut now = State { uri: "spotify:track:a".into(), context: list.into(), duration_ms: 60_000, queue, ..Default::default() };
    now.set_position(30_000, false);
    let where_from = |command, now: &State| takeover_point(&command, now);
    assert_eq!(where_from(PlayerCommand::PlayPause, &now), (list.into(), "spotify:track:a".into(), 30_000));
    assert_eq!(where_from(PlayerCommand::Seek(10_000), &now).2, 40_000);
    assert_eq!(where_from(PlayerCommand::NextTrack, &now), (list.into(), "spotify:track:b".into(), 0));
    now.loose = true;
    assert_eq!(where_from(PlayerCommand::PlayPause, &now).0, "spotify:track:a", "from the queue: it isn't in the list");
    assert_eq!(where_from(PlayerCommand::NextTrack, &now).0, list);
}

#[test]
fn resumes_where_the_tv_closed_only_once() {
    let file = std::env::temp_dir().join(format!("mftv-resume-{}.json", std::process::id()));
    let mut before = State { user: "me".into(), uri: "spotify:track:a".into(), context: "spotify:playlist:p".into(), duration_ms: 200_000, shuffle: true, repeat_mode: RepeatMode::One, ..Default::default() };
    before.set_position(61_000, false);
    resume::store_result(&file, &before, Some((1_790_000_000_000, 60_500)));
    let (lap, counted) = resume::load_from(&file, "me").unwrap();
    assert_eq!(takeover_point(&PlayerCommand::PlayPause, &lap), ("spotify:playlist:p".into(), "spotify:track:a".into(), 61_000));
    assert_eq!((lap.shuffle, lap.repeat_mode, counted), (true, RepeatMode::One, Some((1_790_000_000_000, 60_500))));
    assert!(resume::load_from(&file, "me").is_none(), "the second launch was the person");
    resume::store_result(&file, &before, None);
    assert!(resume::load_from(&file, "another account").is_none());
}
