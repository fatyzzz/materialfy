// LocalMusic: страница «Локальные файлы»: папки из настроек (localMusicFolder, JSON-массив), обход mf-local
// в spawn_blocking (кэш тегов и пережатые вшитые обложки в cache_subdir("local"), повторный обход не перечитывает
// неизменённые файлы), список треков и запуск их в плеере файлов (sf_player::FilePlayer), отдельно от очереди Spotify.
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use cxx::UniquePtr;
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QString, QStringList};
use md3_model::TrackItem;
use mf_local::LocalTrack;
use mf_platform::SettingKey;
use sf_player::FileSnapshot;

use super::{forward_watch, local_path, model_ptr, with_model};
use crate::context::ctx;
use crate::models::{DictListModel, ModelKind, to_rows};

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        type QStringList = cxx_qt_lib::QStringList;
    }

    unsafe extern "RustQt" {
        #[qobject]
        /// выбранные папки; пустой список, пока ни одной нет
        #[qproperty(QStringList, folders, READ = folder_list, NOTIFY = folders_changed)]
        #[qproperty(*mut QObject, tracks, READ = tracks_ptr, CONSTANT)]
        #[qproperty(bool, scanning, READ, NOTIFY = state_changed)]
        /// ни одной из папок больше нет (удалили, отключили диск)
        #[qproperty(bool, missing, READ, NOTIFY = state_changed)]
        /// последняя ошибка плеера файлов; пустая, если её нет
        #[qproperty(QString, error_text, cxx_name = "errorText", READ, NOTIFY = error_changed)]
        type LocalMusic = super::LocalMusicRust;

        fn tracks_ptr(self: &LocalMusic) -> *mut QObject;
        fn folder_list(self: &LocalMusic) -> QStringList;

        #[qsignal]
        #[cxx_name = "foldersChanged"]
        fn folders_changed(self: Pin<&mut LocalMusic>);
        #[qsignal]
        #[cxx_name = "stateChanged"]
        fn state_changed(self: Pin<&mut LocalMusic>);
        #[qsignal]
        #[cxx_name = "errorChanged"]
        fn error_changed(self: Pin<&mut LocalMusic>);

        /// Папка из FolderDialog (file:// URL или путь) добавляется к списку; все папки сразу обходятся заново.
        #[qinvokable]
        #[cxx_name = "addFolder"]
        fn add_folder(self: Pin<&mut LocalMusic>, url: &QString);
        /// Убрать папку (путь как в folders); остальные обходятся заново.
        #[qinvokable]
        #[cxx_name = "removeFolder"]
        fn remove_folder(self: Pin<&mut LocalMusic>, path: &QString);
        #[qinvokable]
        fn rescan(self: Pin<&mut LocalMusic>);
        /// Играть весь список с row (своя очередь плеера файлов).
        #[qinvokable]
        fn play(self: &LocalMusic, row: i32);
    }

    impl cxx_qt::Threading for LocalMusic {}
    impl cxx_qt::Initialize for LocalMusic {}
}

pub struct LocalMusicRust {
    folders: Vec<String>,
    tracks: UniquePtr<DictListModel>,
    scanning: bool,
    missing: bool,
    error_text: QString,
    found: Arc<Vec<LocalTrack>>,
    /// номер обхода: результат старого (список папок сменили посреди обхода) отбрасывается
    generation: u64,
}

impl Default for LocalMusicRust {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            tracks: DictListModel::create(ModelKind::Track),
            scanning: false,
            missing: false,
            error_text: QString::default(),
            found: Arc::default(),
            generation: 0,
        }
    }
}

/// Строка списка в ключах TrackItem: те же роли, что у списков Spotify.
fn track_item(track: &LocalTrack) -> TrackItem {
    TrackItem {
        title: track.title.clone(),
        artists: track.artist.clone(),
        album: track.album.clone(),
        duration_ms: i64::from(track.duration_ms),
        available: true,
        uri: sf_player::local_files::file_uri(&track.path),
        cover: if track.cover.is_empty() { String::new() } else { sf_player::local_files::file_uri(&track.cover) },
        ..TrackItem::default()
    }
}

impl qobject::LocalMusic {
    fn tracks_ptr(&self) -> *mut cxx_qt::QObject {
        model_ptr(&self.tracks)
    }

    fn folder_list(&self) -> QStringList {
        self.folders.iter().map(|folder| QString::from(folder.as_str())).collect()
    }

    fn add_folder(self: Pin<&mut Self>, url: &QString) {
        let path = local_path(url);
        if path.is_empty() || self.folders.contains(&path) {
            return;
        }
        let mut folders = self.folders.clone();
        folders.push(path);
        self.set_folders(folders);
    }

    fn remove_folder(self: Pin<&mut Self>, path: &QString) {
        let path = path.to_string();
        let folders: Vec<String> = self.folders.iter().filter(|folder| **folder != path).cloned().collect();
        if folders.len() != self.folders.len() {
            self.set_folders(folders);
        }
    }

    fn set_folders(mut self: Pin<&mut Self>, folders: Vec<String>) {
        ctx().services.settings.set_string_list(SettingKey::LocalMusicFolders, &folders);
        self.as_mut().rust_mut().folders = folders;
        self.as_mut().folders_changed();
        self.rescan();
    }

    fn rescan(mut self: Pin<&mut Self>) {
        let folders = self.folders.clone();
        let mut this = self.as_mut().rust_mut();
        this.generation += 1;
        let generation = this.generation;
        if folders.is_empty() {
            // убрали последнюю папку: список пуст без обхода
            self.scanned(generation, Some(Vec::new()));
            return;
        }
        this.scanning = true;
        self.as_mut().state_changed();
        let thread = self.qt_thread();
        ctx().rt.spawn(async move {
            // обход и чтение тегов блокируют: тысячи файлов на медленном диске идут секунды
            let found = tokio::task::spawn_blocking(move || {
                let roots: Vec<PathBuf> = folders.into_iter().map(PathBuf::from).filter(|root| root.is_dir()).collect();
                // shortcut: пропавшая папка из нескольких молча выпадает (её файлы уходят и из кэша);
                // missing — только когда нет ни одной. Показывать пропавшие у строки папки, если будут жалобы.
                (!roots.is_empty()).then(|| {
                    let cache = mf_platform::dirs::cache_subdir("local").join("scan.json");
                    mf_local::scan(&roots, Some(&cache))
                })
            })
            .await
            .ok()
            .flatten();
            let _ = thread.queue(move |me| me.scanned(generation, found));
        });
    }

    fn scanned(mut self: Pin<&mut Self>, generation: u64, found: Option<Vec<LocalTrack>>) {
        if generation != self.generation {
            return;
        }
        let mut this = self.as_mut().rust_mut();
        this.scanning = false;
        this.missing = found.is_none();
        let found = found.unwrap_or_default();
        let rows: Vec<TrackItem> = found.iter().map(track_item).collect();
        this.found = Arc::new(found);
        with_model(&mut this.tracks, |m| m.reset_rows(to_rows(&rows)));
        self.as_mut().state_changed();
    }

    fn play(&self, row: i32) {
        let Ok(row) = usize::try_from(row) else { return };
        if row < self.found.len() {
            ctx().services.files.play_queue(self.found.to_vec(), row);
        }
    }

    fn files_changed(mut self: Pin<&mut Self>, snapshot: FileSnapshot) {
        let error = QString::from(snapshot.error.as_str());
        if self.error_text != error {
            self.as_mut().rust_mut().error_text = error;
            self.as_mut().error_changed();
        }
    }
}

impl cxx_qt::Initialize for qobject::LocalMusic {
    fn initialize(mut self: Pin<&mut Self>) {
        let folders = ctx().services.settings.get_path_list(SettingKey::LocalMusicFolders);
        self.as_mut().rust_mut().folders = folders;
        let files = ctx().services.files.subscribe();
        forward_watch(self.qt_thread(), files, Self::files_changed);
        self.rescan();
    }
}
