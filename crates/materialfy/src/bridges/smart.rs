// SmartPlaylists: умные плейлисты (sf_services::smart). Правила — словари в ключах SmartPlaylist, треки открытого —
// обычная модель, играет она списком URI, без контекста Spotify.
use std::pin::Pin;

use cxx::UniquePtr;
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use md3_model::{PlayContext, contexts};
use sf_services::smart::{self, SmartPlaylist};
use sf_services::LibraryEvent;

use super::{Delivery, forward_events, model_ptr, with_model};
use crate::context::ctx;
use crate::models::{DictListModel, ModelKind, to_rows};
use crate::qt::{QVariantList, QVariantMap, json_to_qvariantlist, qvariantmap_to_json};

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qlist.h");
        type QList_QVariant = cxx_qt_lib::QList<cxx_qt_lib::QVariant>;
        include!("cxx-qt-lib/qmap.h");
        type QMap_QString_QVariant = cxx_qt_lib::QMap<cxx_qt_lib::QMapPair_QString_QVariant>;
    }

    unsafe extern "RustQt" {
        #[qobject]
        /// сохранённые правила, в порядке создания
        #[qproperty(QList_QVariant, playlists, READ, NOTIFY = changed)]
        /// id открытого; "" — ни одного
        #[qproperty(QString, current, READ, NOTIFY = changed)]
        #[qproperty(*mut QObject, tracks, READ = tracks_ptr, CONSTANT)]
        type SmartPlaylists = super::SmartPlaylistsRust;

        fn tracks_ptr(self: &SmartPlaylists) -> *mut QObject;

        #[qsignal]
        fn changed(self: Pin<&mut SmartPlaylists>);

        /// Показать плейлист и собрать его заново (случайный порядок тоже новый).
        #[qinvokable]
        fn open(self: Pin<&mut SmartPlaylists>, id: &QString);
        /// Создать (без id) или заменить; открывает его. false — не удалось записать на диск.
        #[qinvokable]
        fn save(self: Pin<&mut SmartPlaylists>, rules: &QMap_QString_QVariant) -> bool;
        #[qinvokable]
        fn remove(self: Pin<&mut SmartPlaylists>, id: &QString) -> bool;
    }

    impl cxx_qt::Threading for SmartPlaylists {}
    impl cxx_qt::Initialize for SmartPlaylists {}
}

pub struct SmartPlaylistsRust {
    lists: Vec<SmartPlaylist>,
    playlists: QVariantList,
    current: QString,
    tracks: UniquePtr<DictListModel>,
    seed: u64,
}

impl Default for SmartPlaylistsRust {
    fn default() -> Self {
        Self {
            lists: Vec::new(),
            playlists: QVariantList::default(),
            current: QString::default(),
            tracks: DictListModel::create(ModelKind::Track),
            seed: 0,
        }
    }
}

impl qobject::SmartPlaylists {
    fn tracks_ptr(&self) -> *mut cxx_qt::QObject {
        model_ptr(&self.tracks)
    }

    fn open(mut self: Pin<&mut Self>, id: &QString) {
        let mut this = self.as_mut().rust_mut();
        this.current = id.clone();
        this.seed = this.seed.wrapping_add(now().unsigned_abs());
        self.as_mut().rebuild();
        self.changed();
    }

    fn save(mut self: Pin<&mut Self>, rules: &QVariantMap) -> bool {
        // числа QML приходят как double: 30.0 не разобрать в целое
        let rules = qvariantmap_to_json(rules).into_iter().map(|(key, value)| {
            let value = value.as_f64().map_or(value, |number| serde_json::Value::from(number as i64));
            (key, value)
        });
        let mut list: SmartPlaylist = match serde_json::from_value(serde_json::Value::Object(rules.collect())) {
            Ok(list) => list,
            Err(error) => {
                tracing::warn!("smart playlist not understood: {error}");
                return false;
            }
        };
        let mut lists = self.lists.clone();
        match lists.iter_mut().find(|held| !list.id.is_empty() && held.id == list.id) {
            Some(held) => *held = list.clone(),
            None => {
                let next = lists.iter().filter_map(|held| held.id.parse::<u64>().ok()).max().unwrap_or(0) + 1;
                list.id = next.to_string();
                lists.push(list.clone());
            }
        }
        if !self.as_mut().store(lists) {
            return false;
        }
        self.open(&QString::from(list.id.as_str()));
        true
    }

    fn remove(mut self: Pin<&mut Self>, id: &QString) -> bool {
        let id = id.to_string();
        let lists: Vec<_> = self.lists.iter().filter(|held| held.id != id).cloned().collect();
        let first = lists.first().map(|held| QString::from(held.id.as_str())).unwrap_or_default();
        if !self.as_mut().store(lists) {
            return false;
        }
        self.open(&first);
        true
    }

    /// На диск, и только после успеха — в память.
    fn store(mut self: Pin<&mut Self>, lists: Vec<SmartPlaylist>) -> bool {
        let path = mf_platform::dirs::smart_playlists_file();
        // файл, который не прочитался, не затирать
        if let Err(error) = smart::load(&path).and_then(|_| smart::save(&path, &lists)) {
            tracing::warn!("smart playlists not saved: {error}");
            return false;
        }
        self.as_mut().keep(lists);
        true
    }

    fn keep(mut self: Pin<&mut Self>, lists: Vec<SmartPlaylist>) {
        let mut this = self.as_mut().rust_mut();
        this.playlists = match serde_json::to_value(&lists) {
            Ok(serde_json::Value::Array(items)) => json_to_qvariantlist(&items),
            _ => QVariantList::default(),
        };
        this.lists = lists;
    }

    fn rebuild(mut self: Pin<&mut Self>) {
        let this = self.as_mut().rust_mut().get_mut();
        let id = this.current.to_string();
        let (rows, title) = match this.lists.iter().find(|held| held.id == id) {
            Some(list) => {
                let services = &ctx().services;
                let plays = services.history.recent(usize::MAX);
                (to_rows(&list.tracks(&services.library.liked(), &plays, now(), this.seed)), list.name.clone())
            }
            None => (Vec::new(), String::new()),
        };
        with_model(&mut this.tracks, |mut m| {
            m.as_mut().set_context(PlayContext::new(contexts::TRACKS).titled(title));
            m.sync_rows(rows, "uri");
        });
    }

    fn on_library(self: Pin<&mut Self>, delivery: Delivery<LibraryEvent>) {
        if matches!(delivery, Delivery::Lagged | Delivery::Event(LibraryEvent::Liked(_))) {
            self.rebuild();
        }
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}

impl cxx_qt::Initialize for qobject::SmartPlaylists {
    fn initialize(mut self: Pin<&mut Self>) {
        match smart::load(&mf_platform::dirs::smart_playlists_file()) {
            Ok(lists) => {
                let first = lists.first().map(|held| QString::from(held.id.as_str())).unwrap_or_default();
                self.as_mut().keep(lists);
                self.as_mut().open(&first);
            }
            Err(error) => tracing::warn!("smart playlists not read: {error}"),
        }
        forward_events(self.qt_thread(), ctx().services.library.subscribe(), Self::on_library);
    }
}
