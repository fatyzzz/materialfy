//! Умные плейлисты: правила поверх «Любимых треков» и локальной истории. Живут только в этом приложении
//! (app_data_dir()/smart_playlists.json), в Spotify ничего не пишется; список пересчитывается при открытии.
use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::Path;

use md3_model::TrackItem;
use serde::{Deserialize, Serialize};

use crate::data::fsio::write_atomic;
use crate::history::PlayRecord;

const DAY_S: i64 = 86_400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sort {
    #[default]
    Newest,
    MostPlayed,
    LeastPlayed,
    Random,
}

/// Пустое поле и 0 — «без этого условия»; условия складываются через «и».
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SmartPlaylist {
    pub id: String,
    pub name: String,
    /// подстрока в исполнителях, без учёта регистра
    pub artist: String,
    /// подстрока в названии или альбоме
    pub text: String,
    /// лайк поставлен не раньше стольких дней назад
    pub added_days: i64,
    /// не играл здесь столько дней (ни разу — тоже подходит)
    // shortcut: локальная история хранит 500 записей, что раньше — считается не игравшим; хватит, пока история не вырастет
    pub unplayed_days: i64,
    pub sort: Sort,
    pub limit: usize,
}

#[derive(Default)]
struct Heard {
    plays: usize,
    last: i64,
}

fn unix(iso: &str) -> Option<i64> {
    iso.parse::<jiff::Timestamp>().ok().map(|at| at.as_second())
}

fn contains(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.trim().to_lowercase())
}

impl SmartPlaylist {
    /// Треки по правилам; `now` — unix-секунды, `seed` — порядок для Sort::Random.
    pub fn tracks(&self, liked: &[TrackItem], plays: &[PlayRecord], now: i64, seed: u64) -> Vec<TrackItem> {
        let mut heard: HashMap<String, Heard> = HashMap::new();
        for play in plays {
            let entry = heard.entry(play.track.play_uri()).or_default();
            entry.plays += 1;
            entry.last = entry.last.max(unix(&play.played_at).unwrap_or(0));
        }
        let of = |track: &TrackItem| heard.get(&track.play_uri());
        let count = |track: &TrackItem| of(track).map_or(0, |heard| heard.plays);
        let mut found: Vec<TrackItem> = liked
            .iter()
            .filter(|track| track.available)
            .filter(|track| contains(&track.artists, &self.artist))
            .filter(|track| contains(&track.title, &self.text) || contains(&track.album, &self.text))
            .filter(|track| {
                self.added_days <= 0 || unix(&track.added_at).is_some_and(|at| at >= now - self.added_days * DAY_S)
            })
            .filter(|track| {
                self.unplayed_days <= 0 || of(track).is_none_or(|heard| heard.last < now - self.unplayed_days * DAY_S)
            })
            .cloned()
            .collect();
        // сортировки устойчивые: при равенстве остаётся порядок «Любимых», новые первыми
        match self.sort {
            Sort::Newest => {}
            Sort::MostPlayed => found.sort_by_key(|track| Reverse(count(track))),
            Sort::LeastPlayed => found.sort_by_key(count),
            Sort::Random => found.sort_by_key(|track| {
                use std::hash::{Hash, Hasher};
                let mut hasher = std::hash::DefaultHasher::new();
                (seed, track.play_uri()).hash(&mut hasher);
                hasher.finish()
            }),
        }
        if self.limit > 0 {
            found.truncate(self.limit);
        }
        found
    }
}

/// Сохранённые правила. Нет файла — пусто; испорченный файл — ошибка, чтобы сохранение его не затёрло.
pub fn load(path: &Path) -> std::io::Result<Vec<SmartPlaylist>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

pub fn save(path: &Path, lists: &[SmartPlaylist]) -> std::io::Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(lists)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn iso(days_ago: i64) -> String {
        jiff::Timestamp::from_second(NOW - days_ago * DAY_S).unwrap().to_string()
    }

    fn track(id: &str, artists: &str, added_days_ago: i64) -> TrackItem {
        TrackItem {
            track_id: id.into(),
            title: format!("Song {id}"),
            artists: artists.into(),
            added_at: iso(added_days_ago),
            available: true,
            ..TrackItem::default()
        }
    }

    fn play(id: &str, days_ago: i64) -> PlayRecord {
        PlayRecord { track: track(id, "", 0), played_at: iso(days_ago), ..PlayRecord::default() }
    }

    fn ids(list: &SmartPlaylist, liked: &[TrackItem], plays: &[PlayRecord]) -> String {
        list.tracks(liked, plays, NOW, 1).into_iter().map(|track| track.track_id).collect()
    }

    #[test]
    fn conditions_add_up() {
        let liked = [track("a", "Björk", 1), track("b", "Björk, Arca", 90), track("c", "Arca", 1)];
        let all = SmartPlaylist::default();
        assert_eq!(ids(&all, &liked, &[]), "abc");
        assert_eq!(ids(&SmartPlaylist { artist: "BJÖRK ".into(), ..all.clone() }, &liked, &[]), "ab");
        assert_eq!(ids(&SmartPlaylist { artist: "björk".into(), added_days: 30, ..all.clone() }, &liked, &[]), "a");
        assert_eq!(ids(&SmartPlaylist { text: "song c".into(), ..all }, &liked, &[]), "c");
    }

    #[test]
    fn forgotten_songs_are_the_ones_not_played_lately() {
        let liked = [track("a", "", 1), track("b", "", 1), track("c", "", 1)];
        let plays = [play("a", 2), play("b", 60)];
        let forgotten = SmartPlaylist { unplayed_days: 30, ..SmartPlaylist::default() };
        assert_eq!(ids(&forgotten, &liked, &plays), "bc");
    }

    #[test]
    fn plays_order_the_list_before_the_limit() {
        let liked = [track("a", "", 1), track("b", "", 1), track("c", "", 1)];
        let plays = [play("c", 1), play("c", 2), play("b", 1)];
        let list = |sort| SmartPlaylist { sort, limit: 2, ..SmartPlaylist::default() };
        assert_eq!(ids(&list(Sort::MostPlayed), &liked, &plays), "cb");
        assert_eq!(ids(&list(Sort::LeastPlayed), &liked, &plays), "ab");
        assert_eq!(ids(&list(Sort::Random), &liked, &plays), ids(&list(Sort::Random), &liked, &plays));
    }

    #[test]
    fn a_broken_file_is_an_error_and_a_missing_one_is_empty() {
        let dir = std::env::temp_dir().join(format!("mf-smart-{}", std::process::id()));
        let path = dir.join("smart_playlists.json");
        assert_eq!(load(&path).unwrap(), []);
        let lists = [SmartPlaylist { id: "1".into(), name: "Old".into(), unplayed_days: 90, ..SmartPlaylist::default() }];
        save(&path, &lists).unwrap();
        assert_eq!(load(&path).unwrap(), lists);
        std::fs::write(&path, "{").unwrap();
        assert!(load(&path).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
