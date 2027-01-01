//! The account's other devices: who they are, what plays on them, and the commands sent to them through the TV's session.
use librespot_core::dealer::protocol::Message;
use librespot_protocol::connect::{Cluster, ClusterUpdate};
use librespot_protocol::devices::DeviceType;
use protobuf::Message as _;
use tokio::sync::mpsc::UnboundedSender;

use super::*;
use crate::drawing::icon;

const UPDATES: &str = "hm://connect-state/v1/cluster";

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub icon: &'static str,
    pub active: bool,
    /// it's this TV
    pub here: bool,
}

fn icon_for(kind: DeviceType) -> &'static str {
    match kind {
        DeviceType::COMPUTER | DeviceType::CHROMEBOOK => icon::LAPTOP,
        DeviceType::SMARTPHONE | DeviceType::TABLET => icon::PHONE,
        DeviceType::TV | DeviceType::STB | DeviceType::CAST_VIDEO | DeviceType::GAME_CONSOLE => icon::TV,
        _ => icon::SPEAKER,
    }
}

/// This TV first, then the others by name.
fn list_devices(cluster: &Cluster, me: &str) -> Vec<Device> {
    let shown = cluster.device.iter().filter(|(id, info)| *id == me || !info.capabilities.hidden && !info.name.is_empty());
    let mut list: Vec<_> = shown
        .map(|(id, info)| Device {
            id: id.clone(),
            name: info.name.clone(),
            icon: icon_for(info.device_type.enum_value_or_default()),
            active: *id == cluster.active_device_id,
            here: id == me,
        })
        .collect();
    list.sort_by(|a, b| b.here.cmp(&a.here).then_with(|| a.name.cmp(&b.name)));
    list
}

fn cover_of(address: &str) -> String {
    match address.strip_prefix("spotify:image:") {
        Some(id) => format!("https://i.scdn.co/image/{id}"),
        None if address.starts_with("https://") => address.to_owned(),
        None => String::new(),
    }
}

impl State {
    /// "Artist, on that device", where only one line fits.
    pub fn artist_and_where(&self) -> String {
        match &self.remote {
            Some(name) => format!("{}, {} {name}", self.artist, crate::language::t("on")),
            None => self.artist.clone(),
        }
    }

    pub(super) fn drop_remote(&mut self) {
        if self.remote.take().is_some() {
            self.set_position(self.position_now(), false);
        }
    }

    /// Shows what plays on another device. Returns the song whose name and cover are still missing.
    pub(super) fn apply_cluster(&mut self, cluster: &Cluster, me: &str) -> Option<String> {
        self.devices = list_devices(cluster, me);
        let playing = &cluster.player_state;
        let other = self.devices.iter().find(|a| a.active && !a.here).filter(|_| is_playable(&playing.track.uri));
        let Some(other) = other.map(|a| a.name.clone()) else {
            // it stopped there and didn't come here: the song stays on screen, paused
            self.drop_remote();
            return None;
        };
        self.remote = Some(other);
        self.publish(playing);
        let track = &playing.track;
        let swapped = self.uri != track.uri;
        if swapped {
            let datum = |name: &str| track.metadata.get(name).cloned().unwrap_or_default();
            self.changes = self.changes.wrapping_add(1);
            self.uri.clone_from(&track.uri);
            self.id = track.uri.rsplit(':').next().unwrap_or_default().to_owned();
            (self.title, self.artist, self.album) = (datum("title"), datum("artist_name"), datum("album_title"));
            self.cover = cover_of(&datum("image_url"));
        }
        self.duration_ms = u32::try_from(playing.duration).unwrap_or(0);
        let moving = playing.is_playing && !playing.is_paused;
        // both times come from the server: the TV's clock may be wrong
        let elapsed = if moving && playing.timestamp > 0 { (cluster.server_timestamp_ms - playing.timestamp).max(0) } else { 0 };
        self.set_position(u32::try_from(playing.position_as_of_timestamp.max(0) + elapsed).unwrap_or(0).min(self.duration_ms), moving);
        (swapped || self.title.is_empty()).then(|| self.uri.clone())
    }
}

/// The same button, only the song is on another device. None: not a playback command.
pub(super) fn remote_body(command: &PlayerCommand, now: &State) -> Option<Value> {
    let (name, tail) = match command {
        PlayerCommand::PlayPause => (if now.playing { "pause" } else { "resume" }, json!({})),
        PlayerCommand::NextTrack => ("skip_next", json!({})),
        PlayerCommand::Previous => ("skip_prev", json!({})),
        PlayerCommand::Seek(ms) => ("seek_to", json!({ "value": target_ms(now, *ms), "position": target_ms(now, *ms) })),
        // the suggestions live in the list of whoever plays: from here it's only on and off
        PlayerCommand::Shuffle => ("set_shuffling_context", json!({ "value": !now.shuffle })),
        PlayerCommand::RepeatKey => match now.repeat_mode {
            RepeatMode::Off => ("set_options", json!({ "repeating_context": true })),
            RepeatMode::All => ("set_options", json!({ "repeating_track": true })),
            RepeatMode::One => ("set_options", json!({ "repeating_context": false, "repeating_track": false })),
        },
        PlayerCommand::AddToQueue(uri) => ("add_to_queue", json!({ "track": { "uri": uri, "metadata": { "is_queued": "true" }, "provider": "queue" } })),
        _ => return None,
    };
    let mut command = json!({ "endpoint": name, "logging_params": {} });
    command.as_object_mut()?.extend(tail.as_object()?.clone());
    Some(json!({ "command": command }))
}

/// Where the song ends up after moving by `ms`.
pub(super) fn target_ms(now: &State, ms: i32) -> u32 {
    now.position_now().saturating_add_signed(ms).min(now.duration_ms.saturating_sub(1000))
}

/// Tells the session about every device change. Has to run before Spirc opens the update channel.
pub(super) fn listen(session: &Session, tx: UnboundedSender<Cluster>) {
    let mut notices = match session.dealer().listen_for(UPDATES, Message::from_raw::<ClusterUpdate>) {
        Ok(notices) => notices,
        Err(e) => return log::warn!("no updates from the other devices: {e}"),
    };
    tokio::spawn(async move {
        while let Some(notice_text) = notices.next().await {
            if let Some(cluster) = notice_text.ok().and_then(|mut a| a.cluster.take())
                && tx.send(cluster).is_err()
            {
                return;
            }
        }
    });
}

pub(super) async fn ask_cluster(session: Session, tx: UnboundedSender<Cluster>) {
    let mut headers = http::HeaderMap::new();
    headers.insert(http::header::ACCEPT, http::HeaderValue::from_static("application/x-protobuf"));
    let reply = session.spclient().request(&http::Method::GET, "/connect-state/v1/cluster", Some(headers), None).await;
    match reply.map(|bytes| Cluster::parse_from_bytes(&bytes)) {
        Ok(Ok(cluster)) => drop(tx.send(cluster)),
        Ok(Err(e)) => log::warn!("devices: {e}"),
        Err(e) => log::warn!("devices: {e}"),
    }
}

/// Name, artist and cover of what plays on another device, if it's still the same song.
pub(super) async fn complete(source: Source, state: Arc<Mutex<State>>, uri: String) {
    let found_one = app_data::names(&source.http, &source.session, std::slice::from_ref(&uri)).await;
    let Some(song) = found_one.inspect_err(|e| log::warn!("name of what is playing: {e:#}")).ok().and_then(|mut m| m.pop()) else { return };
    let mut state = state.lock().unwrap();
    if state.uri == uri && state.remote.is_some() {
        (state.title, state.artist, state.cover) = (song.title, song.subtitle, song.cover);
    }
}

pub(super) async fn ask_cluster_later(session: Session, tx: UnboundedSender<Cluster>) {
    tokio::time::sleep(TAKEOVER).await;
    ask_cluster(session, tx).await;
}

/// A song on its way to the TV. librespot restarts it from zero when the other device never touched the position.
pub(super) struct Incoming {
    uri: String,
    position: u32,
    since: Instant,
}

impl Incoming {
    pub(super) fn new(now: &State) -> Option<Self> {
        (now.remote.is_some() && now.playing).then(|| Self { uri: now.uri.clone(), position: now.position_now(), since: Instant::now() })
    }

    /// Where to jump, if it started from zero.
    pub(super) fn correct(&self, uri: &str, started_at: u32) -> Option<u32> {
        let right_position = self.position + self.since.elapsed().as_millis() as u32;
        (self.uri == uri && started_at < 1000 && right_position > 4000 && self.since.elapsed() < Duration::from_secs(20)).then_some(right_position)
    }
}

/// Moves the song from one device to another, playing or paused as it was.
pub(super) async fn move_to(session: Session, from: String, to: String, app_data: Arc<Mutex<AppData>>) {
    let body = json!({ "transfer_options": { "restore_paused": "restore" } });
    send(&session, &format!("/connect-state/v1/connect/transfer/from/{from}/to/{to}"), &body, &app_data).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_protocol::connect::DeviceInfo;

    fn cluster(active: &str) -> Cluster {
        let mut cluster = Cluster { active_device_id: active.into(), server_timestamp_ms: 10_000, ..Default::default() };
        for (id, kind) in [("tv", DeviceType::TV), ("pc", DeviceType::COMPUTER)] {
            cluster.device.insert(id.into(), DeviceInfo { name: id.to_uppercase(), device_type: kind.into(), ..Default::default() });
        }
        let playing = cluster.player_state.mut_or_insert_default();
        (playing.is_playing, playing.duration, playing.timestamp, playing.position_as_of_timestamp) = (true, 60_000, 8_000, 5_000);
        let track = playing.track.mut_or_insert_default();
        track.uri = "spotify:track:a".into();
        track.metadata.insert("title".into(), "Evidências".into());
        cluster
    }

    #[test]
    fn playing_on_the_pc_shows_on_the_tv_at_the_right_point() {
        let mut state = State::default();
        assert_eq!(state.apply_cluster(&cluster("pc"), "tv").as_deref(), Some("spotify:track:a"));
        assert_eq!((state.remote.as_deref(), state.title.as_str(), state.playing), (Some("PC"), "Evidências", true));
        assert!((7_000..7_200).contains(&state.position_now()), "5 s plus the 2 s that went by on the server");
        assert_eq!(state.devices.iter().map(|a| (a.id.as_str(), a.active)).collect::<Vec<_>>(), [("tv", false), ("pc", true)]);
        assert_eq!(state.apply_cluster(&cluster("pc"), "tv"), None, "same song: not fetched again");
        state.apply_cluster(&cluster(""), "tv");
        assert_eq!((state.remote.clone(), state.playing, state.title.as_str()), (None, false, "Evidências"));
    }

    #[test]
    fn bringing_a_song_does_not_restart_it() {
        let mut state = State::default();
        state.apply_cluster(&cluster("pc"), "tv");
        let incoming = Incoming::new(&state).unwrap();
        assert!(incoming.correct("spotify:track:a", 0).is_some_and(|ms| (7_000..7_300).contains(&ms)));
        assert_eq!((incoming.correct("spotify:track:a", 7_100), incoming.correct("spotify:track:b", 0)), (None, None));
    }

    #[test]
    fn playing_here_the_cluster_leaves_the_song_alone() {
        let mut state = State { uri: "spotify:track:z".into(), title: "Local".into(), duration_ms: 9_000, ..Default::default() };
        state.set_position(3_000, true);
        assert_eq!(state.apply_cluster(&cluster("tv"), "tv"), None);
        assert_eq!((state.title.as_str(), state.playing, state.remote.is_none()), ("Local", true, true));
    }

    #[test]
    fn buttons_become_commands_for_the_other_device() {
        let mut now = State { duration_ms: 60_000, repeat_mode: RepeatMode::All, ..Default::default() };
        now.set_position(30_000, false);
        let body = |c| remote_body(&c, &now).map(|v| v["command"].clone()).unwrap_or_default();
        assert_eq!((&body(PlayerCommand::PlayPause)["endpoint"], &body(PlayerCommand::Seek(-10_000))["value"]), (&json!("resume"), &json!(20_000)));
        assert_eq!(body(PlayerCommand::RepeatKey)["repeating_track"], true);
        assert!(remote_body(&PlayerCommand::SignOut, &now).is_none());
    }
}
