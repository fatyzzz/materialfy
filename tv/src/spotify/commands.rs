//! What each command from the screen becomes: a call to the local player or a request through the account.
use super::*;

/// Plays here what was left on screen when the other device went away, already at the point the command asked for.
pub(super) fn take_over(spirc: &Spirc, command: &PlayerCommand, now: &State) -> Result<(), librespot_core::Error> {
    let (context, track, position) = takeover_point(command, now);
    let modes = Options { shuffle: now.shuffle, repeat: now.repeat_mode == RepeatMode::All, repeat_track: now.repeat_mode == RepeatMode::One };
    let options = LoadRequestOptions {
        start_playing: true,
        seek_to: position,
        context_options: Some(LoadContextOptions::Options(modes)),
        playing_track: Some(PlayingTrack::Uri(track)),
    };
    spirc.activate()?;
    spirc.load(LoadRequest::from_context_uri(context, options))
}

/// (context, track, position).
pub(super) fn takeover_point(command: &PlayerCommand, now: &State) -> (String, String, u32) {
    let following = now.queue.first().filter(|_| matches!(command, PlayerCommand::NextTrack));
    let (track, loose) = following.map_or((&now.uri, now.loose), |f| (&f.uri, f.loose));
    let position = match command {
        PlayerCommand::Seek(ms) => target_ms(now, *ms),
        PlayerCommand::NextTrack if following.is_some() => 0,
        PlayerCommand::Previous => 0,
        _ => now.position_now(),
    };
    let context = match now.context.as_str() {
        // came from the queue or from similar music: it isn't in the list, and librespot would play the list's first one
        list if loose || list.is_empty() => track.clone(),
        list if now.with_suggestions => enhanced(list),
        list => list.to_owned(),
    };
    (context, track.clone(), position)
}

impl House {
    /// The screen changes right away; the other device's update confirms it next.
    pub(super) fn send_to_other(&self, session: &Session, command: &PlayerCommand, now: &State, other: String) {
        let body = remote_body(command, now);
        match command {
            PlayerCommand::AddToQueue(_) => self.app_data.lock().unwrap().notice = Some("Added to queue"),
            PlayerCommand::PlayPause => self.state.lock().unwrap().set_position(now.position_now(), !now.playing),
            PlayerCommand::Seek(ms) => self.state.lock().unwrap().set_position(target_ms(now, *ms), now.playing),
            _ => {}
        }
        tokio::spawn(send_command(session.clone(), self.id.clone(), other, body, self.app_data.clone()));
    }
}

fn as_json(track: &ProvidedTrack) -> Value {
    json!({ "uri": track.uri, "uid": track.uid, "provider": track.provider, "metadata": track.metadata })
}

/// librespot can only append or clear. The rest goes the way it goes from the phone: a Connect command to this device.
pub(super) fn queue_command(playing: &PlayerState, queue: &[Queued], change: QueueChange) -> Option<Value> {
    let (QueueChange::PlayNow(i) | QueueChange::Remove(i) | QueueChange::MoveUp(i) | QueueChange::MoveDown(i)) = change;
    let line = queue.get(i)?;
    // the queue moved while the person was choosing: better not to touch it than to remove the wrong song
    let track = playing.next_tracks.get(line.place).filter(|f| f.uri == line.uri && f.uid == line.uid)?;
    let mut next_ones: Vec<Value> = playing.next_tracks.iter().map(as_json).collect();
    match change {
        QueueChange::PlayNow(_) => {
            return Some(json!({ "command": { "endpoint": "skip_next", "track": as_json(track), "logging_params": {} } }));
        }
        QueueChange::Remove(_) => drop(next_ones.remove(line.place)),
        QueueChange::MoveUp(_) => next_ones.swap(line.place, queue.get(i.checked_sub(1)?)?.place),
        QueueChange::MoveDown(_) => next_ones.swap(line.place, queue.get(i + 1)?.place),
    }
    let previous_tracks: Vec<Value> = playing.prev_tracks.iter().map(as_json).collect();
    Some(json!({ "command": {
        "endpoint": "set_queue", "next_tracks": next_ones, "prev_tracks": previous_tracks,
        "queue_revision": playing.queue_revision, "logging_params": {},
    } }))
}

/// Command through the account, to this TV or to another device.
pub(super) async fn send_command(session: Session, from: String, to: String, body: Option<Value>, app_data: Arc<Mutex<AppData>>) {
    match body {
        None => app_data.lock().unwrap().notice = Some("The queue changed. Try again"),
        Some(body) => send(&session, &format!("/connect-state/v1/player/command/from/{from}/to/{to}"), &body, &app_data).await,
    }
}

pub(super) async fn send(session: &Session, path: &str, body: &Value, app_data: &Mutex<AppData>) {
    let mut headers = http::HeaderMap::new();
    headers.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("application/json"));
    let body = body.to_string();
    if let Err(e) = session.spclient().request(&http::Method::POST, path, Some(headers), Some(body.as_bytes())).await {
        log::warn!("command: {e}");
        app_data.lock().unwrap().notice = Some(app_data::REFUSED);
    }
}

pub(super) async fn load_context(
    spirc: &Spirc,
    source: &Source,
    stops: &Mutex<Stops>,
    context: String,
    track: Option<String>,
    modes: Options,
) -> Result<(), librespot_core::Error> {
    let episode = track.as_ref().unwrap_or(&context);
    let mut home = 0;
    if episode.starts_with("spotify:episode:") {
        let on_account = tokio::time::timeout(Duration::from_secs(3), app_data::stop_on_account(&source.http, &source.session, episode)).await;
        home = stops.lock().unwrap().begin(episode, on_account.ok().and_then(Result::ok));
    }
    let options = LoadRequestOptions {
        start_playing: true,
        seek_to: home,
        context_options: Some(LoadContextOptions::Options(modes)),
        playing_track: track.map(PlayingTrack::Uri),
    };
    spirc.activate()?;
    spirc.load(LoadRequest::from_context_uri(context, options))
}

pub(super) fn run_command(spirc: &Spirc, command: &PlayerCommand, now: &State) -> Result<(), librespot_core::Error> {
    match command {
        // nothing playing here: pulls to the TV whatever plays on another device
        PlayerCommand::PlayPause if now.id.is_empty() => spirc.transfer(None),
        PlayerCommand::PlayPause => spirc.play_pause(),
        PlayerCommand::NextTrack => spirc.next(),
        PlayerCommand::Previous => spirc.prev(),
        PlayerCommand::Shuffle => match shuffle_step(now) {
            ShuffleStep::TurnOn => spirc.shuffle(true),
            ShuffleStep::TurnOff => spirc.shuffle(false),
            ShuffleStep::Enhance => spirc.load(reload(now, true)),
            ShuffleStep::Back => spirc.load(reload(now, false)),
        },
        PlayerCommand::RepeatKey => match now.repeat_mode {
            RepeatMode::Off => spirc.repeat(true),
            RepeatMode::All => spirc.repeat_track(true),
            RepeatMode::One => spirc.repeat_track(false).and_then(|()| spirc.repeat(false)),
        },
        PlayerCommand::Seek(ms) => {
            spirc.set_position_ms(target_ms(now, *ms))
        }
        PlayerCommand::AddToQueue(uri) => spirc.add_to_queue(SpotifyUri::from_uri(uri)?),
        PlayerCommand::Play { .. } | PlayerCommand::Fetch(_) | PlayerCommand::ShowDevices | PlayerCommand::MoveTo(_) | PlayerCommand::QueueChange(_) | PlayerCommand::Avoid(..) | PlayerCommand::Restart(_) | PlayerCommand::WatchedVideo(..) | PlayerCommand::SignOut => Ok(()),
    }
}
