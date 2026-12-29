//! Статус в Discord («Слушает …») через локальный сокет приложения Discord, по настройке discordStatus.
//! Свой поток: сокет блокирующий. Наружу уходит только то, что видно в статусе: песня, исполнитель, альбом и обложка.
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use discord_rich_presence::activity::{Activity, ActivityType, Assets, StatusDisplayType, Timestamps};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use mf_platform::{SettingKey, SettingsStore};
use sf_player::{FilePlayer, PlayerHandle, PlayerSnapshot};
use std::sync::Arc;
use tokio::runtime::Handle;

/// Application ID из discord.com/developers: под его именем Discord показывает статус.
const APPLICATION_ID: &str = "";
/// Перелистывание треков подряд не шлёт статус на каждый.
const SETTLE: Duration = Duration::from_secs(1);
/// Discord закрыт — следующая попытка.
const RETRY: Duration = Duration::from_secs(20);
/// Начало трека сдвинулось меньше — это не перемотка.
const DRIFT_S: i64 = 2;
/// Пределы Discord для строк, в единицах UTF-16.
const TEXT_MIN: usize = 2;
const TEXT_MAX: usize = 128;

#[derive(Clone, Debug, Default, PartialEq)]
struct Status {
    title: String,
    artists: String,
    album: String,
    cover: String,
    started: i64,
    ends: Option<i64>,
}

impl Status {
    /// None — показывать нечего: пауза, нет трека, настройка выключена.
    fn of(snapshot: &PlayerSnapshot, now: i64) -> Option<Self> {
        let track = snapshot.track.as_ref().filter(|_| snapshot.playing)?;
        let started = now - snapshot.position_ms.max(0) / 1000;
        let cover = if track.cover_large.is_empty() { &track.cover } else { &track.cover_large };
        Some(Self {
            title: fit(&track.title),
            artists: fit(&track.artists),
            album: fit(&track.album),
            // обложку локального файла Discord скачать не сможет
            cover: if cover.starts_with("https://") { cover.clone() } else { String::new() },
            started,
            ends: (snapshot.duration_ms > 0).then(|| started + snapshot.duration_ms / 1000),
        })
    }

    /// То же самое, что уже показано: та же песня, и начало не прыгнуло.
    fn same(&self, other: &Self) -> bool {
        (self.started - other.started).abs() <= DRIFT_S
            && Self { started: 0, ends: None, ..self.clone() } == Self { started: 0, ends: None, ..other.clone() }
    }

    fn activity(&self) -> Activity<'_> {
        let mut times = Timestamps::new().start(self.started);
        if let Some(ends) = self.ends {
            times = times.end(ends);
        }
        let mut activity = Activity::new()
            .activity_type(ActivityType::Listening)
            .status_display_type(StatusDisplayType::State)
            .timestamps(times);
        if !self.title.is_empty() {
            activity = activity.details(self.title.as_str());
        }
        if !self.artists.is_empty() {
            activity = activity.state(self.artists.as_str());
        }
        if !self.cover.is_empty() {
            let mut assets = Assets::new().large_image(self.cover.as_str());
            if !self.album.is_empty() {
                assets = assets.large_text(self.album.as_str());
            }
            activity = activity.assets(assets);
        }
        activity
    }
}

/// Строка в пределах Discord: длинная — с многоточием, из одного знака — с пробелом (иначе статус отклонят целиком).
fn fit(text: &str) -> String {
    let text = text.trim();
    let length = text.encode_utf16().count();
    if length > TEXT_MAX {
        let mut left = TEXT_MAX - 1;
        let kept: String = text
            .chars()
            .take_while(|c| {
                let fits = c.len_utf16() <= left;
                left = left.saturating_sub(c.len_utf16());
                fits
            })
            .collect();
        return format!("{}…", kept.trim_end());
    }
    if length > 0 && length < TEXT_MIN {
        return format!("{text}\u{2800}");
    }
    text.to_owned()
}

fn unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}

/// Следить за плеером и настройкой. Без APPLICATION_ID ничего не запускается.
pub fn start(rt: &Handle, settings: Arc<SettingsStore>, player: PlayerHandle, files: FilePlayer) {
    if APPLICATION_ID.is_empty() {
        tracing::info!("discord status: no application id in this build");
        return;
    }
    let (tx, rx) = channel();
    if let Err(error) = std::thread::Builder::new().name("discord-status".into()).spawn(move || show(rx)) {
        tracing::warn!("discord status unavailable: {error}");
        return;
    }
    rt.spawn(follow(settings, player, files, tx));
}

async fn follow(settings: Arc<SettingsStore>, player: PlayerHandle, files: FilePlayer, tx: Sender<Option<Status>>) {
    let mut snapshots = player.subscribe().snapshot;
    let mut local = files.subscribe();
    let mut changes = settings.subscribe();
    let mut sent: Option<Status> = None;
    loop {
        let spotify = snapshots.borrow_and_update().clone();
        let heard = local.borrow_and_update().as_player(&spotify).unwrap_or(spotify);
        let status = if settings.get_bool(SettingKey::DiscordStatus) { Status::of(&heard, unix()) } else { None };
        let known = match (&sent, &status) {
            (Some(old), Some(new)) => new.same(old),
            (None, None) => true,
            _ => false,
        };
        if !known {
            if tx.send(status.clone()).is_err() {
                return;
            }
            sent = status;
        }
        tokio::select! {
            changed = snapshots.changed() => if changed.is_err() { return },
            changed = local.changed() => if changed.is_err() { return },
            changed = changes.recv() => if matches!(changed, Err(tokio::sync::broadcast::error::RecvError::Closed)) { return },
        }
    }
}

/// Поток сокета: последний статус после паузы SETTLE; Discord закрыт — повтор раз в RETRY.
fn show(rx: Receiver<Option<Status>>) {
    let mut client = DiscordIpcClient::new(APPLICATION_ID);
    let mut connected = false;
    let mut wanted: Option<Status> = None;
    let mut wait: Option<Duration> = None;
    loop {
        let next = match wait {
            Some(wait) => rx.recv_timeout(wait),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(status) => {
                // снять статус — сразу, показать новый — когда песня устоялась
                wait = Some(if status.is_none() { Duration::ZERO } else { SETTLE });
                wanted = status;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        // нет соединения и показывать нечего — Discord не трогаем
        if !connected && wanted.is_none() {
            wait = None;
            continue;
        }
        let mut offered = connected && offer(&mut client, wanted.as_ref());
        if !offered {
            // первый раз или Discord перезапустили
            offered = client.connect().is_ok() && offer(&mut client, wanted.as_ref());
        }
        connected = offered;
        wait = (!offered && wanted.is_some()).then_some(RETRY);
    }
    if connected {
        let _ = client.clear_activity();
        let _ = client.close();
    }
}

/// false — сокет не ответил. Отказ Discord — ответ: тот же статус второй раз не предлагаем.
fn offer(client: &mut DiscordIpcClient, status: Option<&Status>) -> bool {
    let sent = match status {
        Some(status) => client.set_activity(status.activity()),
        None => client.clear_activity(),
    };
    let Ok((_, answer)) = sent.and_then(|()| client.recv()) else {
        return false;
    };
    if answer.get("evt").and_then(|event| event.as_str()) == Some("ERROR") {
        tracing::warn!("discord refused the status: {}", answer.pointer("/data/message").unwrap_or(&answer));
    }
    true
}

#[cfg(test)]
mod tests {
    use md3_model::TrackItem;

    use super::*;

    fn heard(position_ms: i64) -> PlayerSnapshot {
        PlayerSnapshot {
            track: Some(TrackItem {
                title: "Song".into(),
                artists: "A, B".into(),
                cover: "https://i/300".into(),
                ..TrackItem::default()
            }),
            playing: true,
            position_ms,
            duration_ms: 200_000,
            ..PlayerSnapshot::default()
        }
    }

    #[test]
    fn a_pause_takes_the_status_down() {
        let mut snapshot = heard(0);
        assert!(Status::of(&snapshot, 100).is_some());
        snapshot.playing = false;
        assert_eq!(Status::of(&snapshot, 100), None);
        assert_eq!(Status::of(&PlayerSnapshot::default(), 100), None);
    }

    #[test]
    fn playing_on_changes_nothing_but_a_seek_does() {
        let first = Status::of(&heard(10_000), 1_000).unwrap();
        assert_eq!((first.started, first.ends), (990, Some(1_190)));
        assert!(Status::of(&heard(40_000), 1_030).unwrap().same(&first));
        assert!(!Status::of(&heard(90_000), 1_030).unwrap().same(&first));
    }

    #[test]
    fn a_local_cover_stays_on_this_computer() {
        let mut snapshot = heard(0);
        snapshot.track.as_mut().unwrap().cover = "file:///home/me/cover.jpg".into();
        assert_eq!(Status::of(&snapshot, 0).unwrap().cover, "");
    }

    #[test]
    fn text_fits_what_discord_takes() {
        assert_eq!(fit("  ok "), "ok");
        assert_eq!(fit("").len(), 0);
        assert_eq!(fit("X").encode_utf16().count(), 2);
        let long = fit(&"🎵".repeat(100));
        assert!(long.encode_utf16().count() <= TEXT_MAX && long.ends_with('…'));
    }
}
