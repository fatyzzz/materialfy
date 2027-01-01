//! What the screens show: home, library, search, tracks and lyrics, read with the account's session.
//! The requests and formats are the same as Materialfy's (sf-services/src/data).
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use librespot_core::error::ErrorKind;
use librespot_core::{Session, SpotifyId};
use mf_lyrics::{Line, LyricsFetcher, LyricsQuery};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use crate::chat::{self, Content, Chat};
use crate::settings::write_file;
use crate::collection;
use crate::graphql::graphql;
use crate::language;
use crate::playlist;
use crate::wrapped::Page;
use crate::social::{self, Friend, Jam};

mod home;
use home::{liked, home, top_tracks};

/// pathfinder answers 403 to anything that doesn't look like a browser or Spotify.
const USER_AGENT_TEXT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
pub const DJ: &str = "spotify:playlist:37i9dQZF1EYkqdzj48dyYq";
const HASH_LIBRARY: &str = "83c39c86ce0bd2f045ba068154ef1bf7a75483951fa1c7f1bf28a77b9540f38c";
const HASH_SEARCH: &str = "eef7cc54888d91bdd6802623477873caa3948ae173a0c34fd86827b267e94c03";
const HASH_ARTIST: &str = "9f8134ef565e78621f1e1793555bd6633c5ac144ae0f89604ed3ae3f80b3c8e6";
const HASH_EPISODES: &str = "3539d746cf882f3909660de40b4ef472b3f5893a0761d617c282541de5d412c5";
const HASH_EPISODE: &str = "5f77db47e5a2ce6680330bb61317aa09e17ddd1d189513cb218e7cd3e43288be";
const HASH_LIBRARY_CHANGE: &str = "896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148";
const HASH_NAMES: &str = "cf5d2e94ffd82788470788ae1f6090cc3e9e774fb8fd383580634c6e6f50f7be";
const PER_RADIO: usize = 6;
const SHORTCUTS_PER_ROW: usize = 4;
const HASH_CANVAS: &str = "575138ab27cd5c1b3e54da54d0a7cc8d85485402de26340c2145f0f6bb5e7a9f";
/// The largest ones seen are 3.5 MB.
const MAX_CANVAS: u64 = 12 * 1024 * 1024;
const CANVASES_IN_MEMORY: usize = 2;
/// About 40 MB on disk.
const SAVED_CANVASES: usize = 20;
const COVER_WIDTH: u64 = 300;
const MAX_TRACKS: usize = 500;
const NAMES_PER_REQUEST: usize = 50;
/// 200 at a time; more than this weighs on the TV's memory.
const LIBRARY_PAGES: usize = 5;
/// Home doesn't wait longer than this for the extra rows.
const EXTRAS_WAIT: Duration = Duration::from_secs(5);
const SAVED_LYRICS: usize = 300;
pub const REFUSED: &str = "Spotify refused. Try again";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub cover: String,
    pub duration_ms: u32,
    /// songs only
    pub album_uri: String,
    pub artist_uri: String,
    /// playlists only: the account that owns it
    pub owner_name: String,
    /// Liked Songs only: how many songs
    pub count: u32,
    /// playlist tracks only: which row it is, so the right one gets removed
    pub uid: String,
    /// episodes only: where it stopped, and whether it was fully played
    pub stopped_ms: u32,
    pub heard: bool,
}

impl Card {
    pub fn kind(&self) -> &str {
        if self.uri.ends_with(":collection") {
            "collection"
        } else if self.uri.contains(":folder:") {
            "folder"
        } else {
            self.uri.split(':').nth(1).unwrap_or("")
        }
    }

    /// Plays right away, without opening a list.
    pub fn is_track(&self) -> bool {
        matches!(self.kind(), "track" | "episode")
    }

    /// The DJ has no track list to show: opening it plays it.
    pub fn is_dj(&self) -> bool {
        self.uri == DJ
    }
}

/// How the row is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum RowStyle {
    #[default]
    Cards,
    /// bubbles of the Radio scene: OK plays that item's radio
    Radio,
    /// short blocks of quick access, four per row
    Shortcut,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub style: RowStyle,
    pub title: String,
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Verse {
    pub start_ms: u32,
    pub end_ms: u32,
    /// empty: instrumental only
    pub text: String,
    /// (start, end, text with its trailing space)
    pub words: Vec<(u32, u32, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    pub verses: Vec<Verse>,
    pub synced: bool,
    /// false: the source only knows the line, and word times are estimated from their length
    pub by_word: bool,
    pub source: String,
}

/// Artist page beyond the top tracks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtistPage {
    pub photo: String,
    pub listeners: u64,
    pub albums: Vec<Card>,
    pub singles: Vec<Card>,
    pub similar: Vec<Card>,
}

/// What identifies the song when looking for lyrics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SongInfo {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u32,
}

#[derive(Clone, Debug, Default)]
pub enum Load<T> {
    #[default]
    Nothing,
    Pending,
    Loaded(Arc<T>),
    Failed,
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&Arc<T>> {
        if let Self::Loaded(value) = self { Some(value) } else { None }
    }

    fn from(result: Result<T>, what: &str) -> Self {
        match result {
            Ok(value) => {
                log::info!("{what}: arrived");
                Self::Loaded(Arc::new(value))
            }
            Err(e) => {
                log::warn!("{what}: {e:#}");
                Self::Failed
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Home,
    Library,
    /// period of the top items: SHORT_TERM, MID_TERM or LONG_TERM
    TopPlayed(String),
    SearchFor(String),
    /// uri of the playlist, album, artist or podcast
    Tracks(String),
    /// true: may search outside Spotify
    Lyrics(SongInfo, bool),
    /// uris of the next ones in the queue
    Queue(Vec<String>),
    /// artist uri
    ArtistPage(String),
    /// uri of a song, album, artist, podcast or playlist: is it liked or in the library?
    IsSaved(String),
    SetSaved(String, bool),
    /// uri of what is playing: its album and artist
    NowDetails(String),
    /// song uri: its short video, if it has one
    Canvas(String),
    /// uri of the song: its video, if it has one
    VideoClip(String),
    /// the video's uri and the song's name
    WatchVideo(String, String),
    /// uri of the playlist folder
    Folder(String),
    /// name, and the song that starts in it
    CreatePlaylist(String, String),
    Friends,
    Chats,
    /// id of the chat
    Chat(String),
    Say(String, Content),
    Wrapped,
    /// Wrapped's background music
    Preview(String),
    Jam(JamChange),
    /// playlist, song
    AddToList(String, String),
    /// playlist, row uid
    RemoveFromList(String, String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JamChange {
    Check,
    Start,
    Leave,
}

/// Artists and songs, in order.
pub type TopPlayed = (Vec<Card>, Vec<Card>);

#[derive(Clone, Debug, Default)]
pub struct AppData {
    pub home: Load<Vec<Section>>,
    pub library: Load<Vec<Card>>,
    /// period, (artists, songs) of the account on any device
    pub top_played: (String, Load<TopPlayed>),
    pub search: (String, Load<Vec<Section>>),
    pub tracks: (String, Load<Vec<Card>>),
    pub lyrics: (String, Load<Lyrics>),
    pub queue: (Vec<String>, Load<Vec<Card>>),
    pub artist: (String, Load<ArtistPage>),
    /// uri → is it liked or in the library; what wasn't asked is not here
    pub saved_items: HashMap<String, bool>,
    pub current: (String, Load<Card>),
    /// uri → the .mp4, empty when the song has none: the current one and the next
    pub canvas: Vec<(String, Load<Vec<u8>>)>,
    /// uri of the song and of its video, empty without one
    pub video_clip: (String, String),
    /// uri of the open folder and what is in it
    pub folder: (String, Load<Vec<Card>>),
    pub friends: Load<Vec<Friend>>,
    pub chats: Load<Vec<Chat>>,
    /// id of the open one, and all of it
    pub chat_open: (String, Load<Chat>),
    pub wrapped: Load<Vec<Page>>,
    pub jam: Load<Option<Jam>>,
    /// songs marked Don't recommend on this TV
    pub avoided: HashSet<String>,
    /// one-line notice that goes away on its own; the screen takes it from here
    pub notice: Option<&'static str>,
}

impl AppData {
    pub fn canvas_of(&self, uri: &str) -> Load<Vec<u8>> {
        self.canvas.iter().find(|(u, _)| u == uri).map_or(Load::Nothing, |(_, load_state)| load_state.clone())
    }

    /// false: already here or on its way.
    fn reserve_canvas(&mut self, uri: &str) -> bool {
        if matches!(self.canvas_of(uri), Load::Pending | Load::Loaded(_)) {
            return false;
        }
        self.canvas.retain(|(u, _)| u != uri);
        let left_over = (self.canvas.len() + 1).saturating_sub(CANVASES_IN_MEMORY);
        self.canvas.drain(..left_over);
        self.canvas.push((uri.to_owned(), Load::Pending));
        true
    }
}

/// What every request uses.
#[derive(Clone)]
pub struct Source {
    pub app_data: Arc<Mutex<AppData>>,
    pub http: reqwest::Client,
    pub session: Session,
    /// where saved lyrics live
    pub folder: Option<PathBuf>,
}

/// Marks as loading, fetches and stores. The answer to a request already replaced by another is dropped.
pub async fn answer(source: Source, request: Request) {
    let Source { app_data, http, session, folder } = source;
    macro_rules! store_result {
        ($field:ident, $search:expr) => {{
            app_data.lock().unwrap().$field = Load::Pending;
            let load_state = Load::from($search.await, stringify!($field));
            app_data.lock().unwrap().$field = load_state;
        }};
        ($field:ident, $cache_key:expr, $search:expr) => {{
            app_data.lock().unwrap().$field = ($cache_key.clone(), Load::Pending);
            let load_state = Load::from($search.await, stringify!($field));
            let mut app_data = app_data.lock().unwrap();
            if app_data.$field.0 == $cache_key {
                app_data.$field.1 = load_state;
            }
        }};
    }
    match request {
        Request::Home => store_result!(home, home(&http, &session)),
        Request::Library => {
            // reloads behind the scenes: the old library stays on screen until the new one arrives
            let empty = app_data.lock().unwrap().library.ready().is_none();
            if empty {
                store_result!(library, library(&http, &session));
            } else if let Ok(new) = library(&http, &session).await {
                app_data.lock().unwrap().library = Load::Loaded(Arc::new(new));
            }
        }
        Request::TopPlayed(period) => store_result!(top_played, period, top_tracks(&http, &session, &period)),
        Request::SearchFor(text) => store_result!(search, text, search(&http, &session, &text)),
        Request::Tracks(uri) => store_result!(tracks, uri, tracks(&http, &session, &uri)),
        Request::Lyrics(song, outside) => {
            let id = song.id.clone();
            store_result!(lyrics, id, lyrics(&session, &song, outside, folder));
        }
        Request::Queue(uris) => {
            // not marked as loading: the old queue stays on screen until the new one arrives, otherwise it blinks on every song
            let load_state = Load::from(names(&http, &session, &uris).await, "queue");
            app_data.lock().unwrap().queue = (uris, load_state);
        }
        Request::ArtistPage(uri) => store_result!(artist, uri, artist(&http, &session, &uri)),
        Request::IsSaved(uri) => match saved(&app_data, &session, &uri).await {
            Ok(yes) => drop(app_data.lock().unwrap().saved_items.insert(uri, yes)),
            Err(e) => log::warn!("saved state: {e:#}"),
        },
        Request::SetSaved(uri, yes) => {
            // changes on screen right away and goes back if Spotify refuses
            app_data.lock().unwrap().saved_items.insert(uri.clone(), yes);
            let notice = match (uri.split(':').nth(1), yes) {
                (Some("track"), true) => "Added to liked songs",
                (Some("track"), false) => "Removed from liked songs",
                (Some("artist"), true) => "Following",
                (Some("artist"), false) => "Unfollowed",
                (_, true) => "Saved to library",
                (_, false) => "Removed from library",
            };
            if let Err(e) = save(&http, &session, &uri, yes).await {
                log::warn!("saving: {e:#}");
                let mut app_data = app_data.lock().unwrap();
                app_data.saved_items.insert(uri, !yes);
                app_data.notice = Some(REFUSED);
                return;
            }
            app_data.lock().unwrap().notice = Some(notice);
            if !uri.starts_with("spotify:track:")
                && let Ok(new) = library(&http, &session).await
            {
                app_data.lock().unwrap().library = Load::Loaded(Arc::new(new));
            }
        }
        Request::NowDetails(uri) => {
            let search = async { names(&http, &session, std::slice::from_ref(&uri)).await?.pop().context("no data for the song") };
            store_result!(current, uri, search);
        }
        Request::Canvas(uri) => {
            if !app_data.lock().unwrap().reserve_canvas(&uri) {
                return;
            }
            let load_state = Load::from(canvas(&http, &session, &uri, folder).await, "canvas");
            if let Some(slot) = app_data.lock().unwrap().canvas.iter_mut().find(|(u, _)| *u == uri) {
                slot.1 = load_state;
            }
        }
        Request::VideoClip(uri) => {
            let video_clip = crate::video_clip::look_up(&session, &uri).await;
            app_data.lock().unwrap().video_clip = (uri, video_clip);
        }
        Request::WatchVideo(uri, title) => crate::video_clip::open(&session, &app_data, uri, title).await,
        Request::Folder(uri) => store_result!(folder, uri, playlist_folder(&http, &session, &uri)),
        Request::CreatePlaylist(name, song) => {
            let worked = async {
                let list = playlist::create(&session, &name).await?;
                save(&http, &session, &list, true).await?;
                playlist::add(&http, &session, &list, &song).await
            };
            let worked = worked.await;
            if let Err(e) = &worked {
                log::warn!("criar playlist: {e:#}");
            }
            app_data.lock().unwrap().notice = Some(if worked.is_ok() { "Playlist created" } else { REFUSED });
            if let Ok(new) = library(&http, &session).await {
                app_data.lock().unwrap().library = Load::Loaded(Arc::new(new));
            }
        }
        // without marking it as loading: the old list stays on screen until the new one arrives
        Request::Friends => {
            let load_state = Load::from(social::friends(&http, &session).await, "friends");
            let mut app_data = app_data.lock().unwrap();
            if load_state.ready().is_some() || app_data.friends.ready().is_none() {
                app_data.friends = load_state;
            }
        }
        Request::Chats => {
            let load_state = Load::from(chat::chats(&http, &session).await, "conversas");
            let mut app_data = app_data.lock().unwrap();
            if load_state.ready().is_some() || app_data.chats.ready().is_none() {
                app_data.chats = load_state;
            }
        }
        Request::Wrapped => {
            app_data.lock().unwrap().wrapped = Load::Pending;
            let load_state = Load::from(crate::wrapped::wrapped_pages(&session).await, "retrospectiva");
            app_data.lock().unwrap().wrapped = load_state;
        }
        Request::Preview(url) => {
            if let Err(e) = crate::preview::play(&http, url).await {
                log::warn!("trecho da Retrospectiva: {e:#}");
            }
        }
        Request::Chat(id) => open_chat(&http, &session, &app_data, id).await,
        Request::Say(id, content) => {
            let said = chat::say(&session, &id, &content).await;
            app_data.lock().unwrap().notice = Some(if said.is_ok() { "Message sent" } else { REFUSED });
            if let Err(e) = said {
                log::warn!("message not sent: {e:#}");
                return;
            }
            open_chat(&http, &session, &app_data, id).await;
        }
        Request::Jam(change) => {
            let current = app_data.lock().unwrap().jam.ready().and_then(|j| (**j).clone());
            let new = match (change, current) {
                (JamChange::Start, _) => social::start_jam(&session).await,
                (JamChange::Leave, Some(jam)) => social::leave_jam(&session, &jam).await,
                _ => social::current_jam(&session).await,
            };
            let mut app_data = app_data.lock().unwrap();
            match new {
                Ok(jam) => app_data.jam = Load::Loaded(Arc::new(jam)),
                Err(e) => {
                    log::warn!("jam: {e:#}");
                    if change != JamChange::Check {
                        app_data.notice = Some(REFUSED);
                    }
                }
            }
        }
        Request::AddToList(list, song) => {
            let worked = playlist::add(&http, &session, &list, &song).await;
            if let Err(e) = &worked {
                log::warn!("adding to the playlist: {e:#}");
            }
            app_data.lock().unwrap().notice = Some(if worked.is_ok() { "Added to playlist" } else { REFUSED });
        }
        Request::RemoveFromList(list, uid) => {
            if let Err(e) = playlist::remove(&http, &session, &list, &uid).await {
                log::warn!("removing from the playlist: {e:#}");
                app_data.lock().unwrap().notice = Some(REFUSED);
                return;
            }
            let mut app_data = app_data.lock().unwrap();
            app_data.notice = Some("Removed from the playlist");
            if app_data.tracks.0 == list
                && let Load::Loaded(tracks) = &mut app_data.tracks.1
            {
                *tracks = Arc::new(tracks.iter().filter(|f| f.uid != uid).cloned().collect());
            }
        }
    }
}

/// A screen's request made without a session: the screen shows it failed and offers to retry.
pub fn without_session(app_data: &Mutex<AppData>, request: Request) {
    let mut app_data = app_data.lock().unwrap();
    match request {
        Request::Home if app_data.home.ready().is_none() => app_data.home = Load::Failed,
        Request::Library if app_data.library.ready().is_none() => app_data.library = Load::Failed,
        Request::SearchFor(text) => app_data.search = (text, Load::Failed),
        Request::Tracks(uri) => app_data.tracks = (uri, Load::Failed),
        Request::ArtistPage(uri) => app_data.artist = (uri, Load::Failed),
        Request::Folder(uri) => app_data.folder = (uri, Load::Failed),
        Request::Friends if app_data.friends.ready().is_none() => app_data.friends = Load::Failed,
        Request::Wrapped => app_data.wrapped = Load::Failed,
        Request::Chats if app_data.chats.ready().is_none() => app_data.chats = Load::Failed,
        Request::Chat(id) => app_data.chat_open = (id, Load::Failed),
        Request::Say(..) => app_data.notice = Some(REFUSED),
        _ => {}
    }
}

async fn open_chat(http: &reqwest::Client, session: &Session, app_data: &Mutex<AppData>, id: String) {
    let load_state = Load::from(chat::chat_open(http, session, &id).await, "conversa");
    let mut app_data = app_data.lock().unwrap();
    let same = app_data.chat_open.0 == id;
    if !same || load_state.ready().is_some() || app_data.chat_open.1.ready().is_none() {
        app_data.chat_open = (id, load_state);
    }
}

pub fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().user_agent(USER_AGENT_TEXT).timeout(Duration::from_secs(15)).build()?)
}

fn text(value: &Value, path: &str) -> String {
    value.pointer(path).and_then(Value::as_str).unwrap_or_default().trim().to_owned()
}

/// The image closest to the card's size; the ones without a size will do.
fn picture(sources: Option<&Value>) -> String {
    let list = sources.and_then(|f| f.get("sources")).and_then(Value::as_array).into_iter().flatten();
    list
        .filter(|s| text(s, "/url").starts_with("https://"))
        .min_by_key(|s| s.get("width").and_then(Value::as_u64).map_or(0, |l| l.abs_diff(COVER_WIDTH)))
        .map(|s| text(s, "/url"))
        .unwrap_or_default()
}

fn artist_list(app_data: &Value) -> String {
    let list = app_data.pointer("/artists/items").and_then(Value::as_array).into_iter().flatten();
    list.map(|a| text(a, "/profile/name")).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(", ")
}

/// Strips the HTML tags and entities Spotify puts in playlist descriptions.
fn without_html(description: &str) -> String {
    let mut clean = String::with_capacity(description.len());
    let mut in_tag = false;
    for c in description.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => clean.push(c),
            _ => {}
        }
    }
    clean.replace("&amp;", "&").replace("&#x27;", "'").replace("&quot;", "\"").replace("&#39;", "'").trim().to_owned()
}

/// Where the account stopped in an episode, and whether it was fully played.
fn stop(episode: &Value) -> Option<(u32, bool)> {
    let state = episode.get("playedState")?;
    let position = state.get("playPositionMilliseconds").and_then(Value::as_u64).unwrap_or(0);
    Some((u32::try_from(position).unwrap_or(0), text(state, "/state") == "COMPLETED"))
}

fn card(app_data: &Value) -> Option<Card> {
    let uri = text(app_data, "/uri");
    let (title, subtitle, cover) = match app_data.get("__typename").and_then(Value::as_str)? {
        "Playlist" => {
            let description = without_html(&text(app_data, "/description"));
            let owner_name = text(app_data, "/ownerV2/data/name");
            let subtitle = if description.is_empty() { owner_name } else { description };
            (text(app_data, "/name"), subtitle, picture(app_data.pointer("/images/items/0")))
        }
        "Album" => (text(app_data, "/name"), artist_list(app_data), picture(app_data.get("coverArt"))),
        "Artist" => (text(app_data, "/profile/name"), language::t("Artist").into(), picture(app_data.pointer("/visuals/avatarImage"))),
        "Podcast" => (text(app_data, "/name"), text(app_data, "/publisher/name"), picture(app_data.get("coverArt"))),
        "Episode" => (text(app_data, "/name"), text(app_data, "/podcastV2/data/name"), picture(app_data.get("coverArt"))),
        "Track" => (text(app_data, "/name"), artist_list(app_data), picture(app_data.pointer("/albumOfTrack/coverArt"))),
        _ => return None,
    };
    let artist_uri = text(app_data, "/artists/items/0/uri");
    let album_uri = text(app_data, "/albumOfTrack/uri");
    let owner_name = app_data.pointer("/ownerV2/data/username").or_else(|| app_data.pointer("/ownerV2/data/uri")).and_then(Value::as_str);
    let owner_name = owner_name.and_then(|d| d.rsplit(':').next()).unwrap_or_default().to_owned();
    let (stopped_ms, heard) = stop(app_data).unwrap_or_default();
    let duration = app_data.pointer("/duration/totalMilliseconds").or_else(|| app_data.pointer("/trackDuration/totalMilliseconds"));
    let duration_ms = duration.and_then(Value::as_u64).unwrap_or(0) as u32;
    (uri.starts_with("spotify:") && !title.is_empty())
        .then_some(Card { uri, title, subtitle, cover, duration_ms, album_uri, artist_uri, owner_name, stopped_ms, heard, ..Default::default() })
}

fn items<'a>(body: &'a Value, path: &str) -> impl Iterator<Item = &'a Value> {
    body.pointer(path).and_then(Value::as_array).into_iter().flatten()
}

fn read_library(body: &Value, user: &str) -> Vec<Card> {
    items(body, "/data/me/libraryV3/items")
        .filter_map(|line| {
            let app_data = line.pointer("/item/data")?;
            match app_data.get("__typename").and_then(Value::as_str) {
                Some("PseudoPlaylist") => {}
                Some("Folder") => {
                    let uri = [text(app_data, "/uri"), text(line, "/item/_uri")].into_iter().find(|u| u.contains(":folder:"))?;
                    let subtitle = language::t("Folder").into();
                    return Some(Card { uri, title: text(app_data, "/name"), subtitle, ..Default::default() });
                }
                _ => return card(app_data),
            }
            let count = app_data.get("count").and_then(Value::as_u64).unwrap_or(0) as u32;
            text(line, "/item/_uri").contains("collection").then(|| Card { count, ..liked(user) })
        })
        .collect()
}

async fn library(http: &reqwest::Client, session: &Session) -> Result<Vec<Card>> {
    let mut cards = Vec::new();
    for page in 0..LIBRARY_PAGES {
        let variables = json!({
            "filters": [], "order": "Recents", "textFilter": null, "features": ["LIKED_SONGS"], "limit": 200, "offset": page * 200,
            "flatten": true, "expandedFolders": [], "folderUri": null, "includeFoldersWhenFlattening": true,
        });
        let body = match graphql(http, session, "libraryV3", HASH_LIBRARY, variables).await {
            Ok(body) => body,
            Err(e) if page > 0 => {
                log::warn!("partial library: {e:#}");
                break;
            }
            Err(e) => return Err(e),
        };
        cards.extend(read_library(&body, &session.username()));
        if items(&body, "/data/me/libraryV3/items").count() < 200 {
            break;
        }
    }
    Ok(cards)
}

/// Only what is directly in the folder; the ones inside it show as folders.
async fn playlist_folder(http: &reqwest::Client, session: &Session, uri: &str) -> Result<Vec<Card>> {
    let variables = json!({
        "filters": [], "order": "Recents", "textFilter": null, "features": [], "limit": 200, "offset": 0,
        "flatten": false, "expandedFolders": [], "folderUri": uri, "includeFoldersWhenFlattening": true,
    });
    Ok(read_library(&graphql(http, session, "libraryV3", HASH_LIBRARY, variables).await?, &session.username()))
}

fn read_search(body: &Value) -> Vec<Section> {
    let sections = [("Songs", "tracksV2"), ("Artists", "artists"), ("Playlists", "playlists"), ("Albums", "albumsV2"), ("Podcasts", "podcasts")];
    sections
        .into_iter()
        .map(|(title, name)| Section {
            style: RowStyle::Cards,
            title: language::t(title).into(),
            cards: items(body, &format!("/data/searchV2/{name}/items"))
                .filter_map(|i| card(i.pointer("/item/data").or_else(|| i.get("data"))?))
                .collect(),
        })
        .filter(|section| !section.cards.is_empty())
        .collect()
}

async fn search(http: &reqwest::Client, session: &Session, term: &str) -> Result<Vec<Section>> {
    let variables = json!({
        "searchTerm": term, "offset": 0, "limit": 20, "numberOfTopResults": 5, "includeAudiobooks": false,
        "includeArtistHasConcertsField": false, "includePreReleases": false, "includeLocalConcertsField": false,
    });
    Ok(read_search(&graphql(http, session, "searchDesktop", HASH_SEARCH, variables).await?))
}

fn read_names(body: &Value) -> Vec<Card> {
    items(body, "/data/lookup").filter_map(|i| card(i.get("data")?)).collect()
}

pub async fn names(http: &reqwest::Client, session: &Session, uris: &[String]) -> Result<Vec<Card>> {
    use futures::{StreamExt, TryStreamExt};
    let batches = uris.chunks(NAMES_PER_REQUEST).map(<[String]>::to_vec);
    let requests = futures::stream::iter(batches).map(|batch| async move {
        let query_text = graphql(http, session, "fetchEntitiesForRecentlyPlayed", HASH_NAMES, json!({ "uris": batch }));
        let (body, durations) = tokio::join!(query_text, crate::collection::durations(session, &batch));
        // without the length the list still opens
        let durations = durations.inspect_err(|e| log::warn!("lengths: {e:#}")).unwrap_or_default();
        let mut cards = read_names(&body?);
        for card in cards.iter_mut().filter(|c| c.duration_ms == 0) {
            card.duration_ms = durations.get(&card.uri).copied().unwrap_or(0);
        }
        anyhow::Ok(cards)
    });
    let batches: Vec<Vec<Card>> = requests.buffered(3).try_collect().await?;
    Ok(batches.into_iter().flatten().collect())
}

async fn tracks(http: &reqwest::Client, session: &Session, uri: &str) -> Result<Vec<Card>> {
    let context = session.spclient().get_context(uri).await?;
    let mut found_all: Vec<(String, String)> = Vec::new();
    let is_artist = uri.starts_with("spotify:artist:");
    for page in context.pages {
        let mut page = if page.tracks.is_empty() && !page.page_url().is_empty() {
            session.spclient().get_context_page(page.page_url()).await?
        } else {
            page
        };
        loop {
            let playables = page.tracks.iter().filter(|t| t.uri().starts_with("spotify:track:") || t.uri().starts_with("spotify:episode:"));
            found_all.extend(playables.map(|t| (t.uri().to_owned(), t.uid().to_owned())));
            if found_all.len() >= MAX_TRACKS || page.next_page_url().is_empty() {
                break;
            }
            page = session.spclient().get_context_page(page.next_page_url()).await?;
        }
        // for the artist only the first page is the top tracks
        if found_all.len() >= MAX_TRACKS || is_artist {
            break;
        }
    }
    found_all.truncate(MAX_TRACKS);
    let uris: Vec<String> = found_all.iter().map(|(uri, _)| uri.clone()).collect();
    if !uri.starts_with("spotify:show:") {
        let mut tracks = names(http, session, &uris).await?;
        playlist::number_rows(&mut tracks, found_all);
        return Ok(tracks);
    }
    let (episodes, stops) = tokio::join!(names(http, session, &uris), stops(http, session, uri));
    let mut episodes = episodes?;
    // without the resume points the list still opens
    let stops = stops.unwrap_or_default();
    for episode in &mut episodes {
        if let Some((ms, heard)) = stops.get(&episode.uri) {
            (episode.stopped_ms, episode.heard) = (*ms, *heard);
        }
    }
    Ok(episodes)
}

fn read_stops(body: &Value) -> HashMap<String, (u32, bool)> {
    items(body, "/data/podcastUnionV2/episodesV2/items")
        .filter_map(|i| {
            let episode = i.pointer("/entity/data")?;
            let uri = [text(episode, "/uri"), text(i, "/entity/_uri")].into_iter().find(|u| !u.is_empty())?;
            Some((uri, stop(episode)?))
        })
        .collect()
}

async fn stops(http: &reqwest::Client, session: &Session, podcast: &str) -> Result<HashMap<String, (u32, bool)>> {
    let variables = json!({ "uri": podcast, "offset": 0, "limit": 50, "includeEpisodeContentRatingsV2": false });
    Ok(read_stops(&graphql(http, session, "queryPodcastEpisodes", HASH_EPISODES, variables).await?))
}

/// Where the account stopped in this episode, on any device.
pub async fn stop_on_account(http: &reqwest::Client, session: &Session, episode: &str) -> Result<u32> {
    let variables = json!({ "uri": episode, "includeEpisodeContentRatingsV2": false });
    let body = graphql(http, session, "getEpisodeOrChapter", HASH_EPISODE, variables).await?;
    let (ms, heard) = body.pointer("/data/episodeUnionV2").and_then(stop).context("episode without a resume point")?;
    Ok(if heard { 0 } else { ms })
}

async fn saved(app_data: &Mutex<AppData>, session: &Session, uri: &str) -> Result<bool> {
    // a playlist is not in the collection; the library itself knows about it
    if uri.starts_with("spotify:playlist:") {
        let library = app_data.lock().unwrap().library.clone();
        return Ok(library.ready().is_some_and(|b| b.iter().any(|c| c.uri == uri)));
    }
    collection::liked_one(session, uri).await
}

async fn save(http: &reqwest::Client, session: &Session, uri: &str, yes: bool) -> Result<()> {
    if !uri.starts_with("spotify:playlist:") {
        return collection::like(session, uri, yes).await.map(drop);
    }
    let operation = if yes { "addToLibrary" } else { "removeFromLibrary" };
    graphql(http, session, operation, HASH_LIBRARY_CHANGE, json!({ "libraryItemUris": [uri] })).await.map(drop)
}

fn read_releases(body: &Value, groups: &[&str]) -> Vec<Card> {
    let mut founds: Vec<Card> = Vec::new();
    for group in groups {
        let path = format!("/data/artistUnion/discography/{group}/items");
        // highlights come loose; the rest is grouped by release
        for item in items(body, &path) {
            let album = item.pointer("/releases/items/0").unwrap_or(item);
            let (uri, title) = (text(album, "/uri"), text(album, "/name"));
            if !uri.starts_with("spotify:album:") || title.is_empty() || founds.iter().any(|a| a.uri == uri) {
                continue;
            }
            let year = album.pointer("/date/year").and_then(Value::as_u64).map(|a| a.to_string());
            let subtitle = year.unwrap_or_else(|| language::t("Album").into());
            founds.push(Card { uri, title, subtitle, cover: picture(album.get("coverArt")), ..Default::default() });
        }
    }
    founds
}

fn read_artist(body: &Value) -> ArtistPage {
    let singles = read_releases(body, &["singles"]);
    // highlights mix everything; singles stay in their own tab
    let mut albums = read_releases(body, &["popularReleasesAlbums", "albums", "compilations"]);
    albums.retain(|a| singles.iter().all(|s| s.uri != a.uri));
    let similar = items(body, "/data/artistUnion/relatedContent/relatedArtists/items").filter_map(|a| {
        let (uri, title) = (text(a, "/uri"), text(a, "/profile/name"));
        (uri.starts_with("spotify:artist:") && !title.is_empty()).then(|| Card {
            uri,
            title,
            subtitle: language::t("Artist").into(),
            cover: picture(a.pointer("/visuals/avatarImage")),
            ..Default::default()
        })
    });
    let listeners = body.pointer("/data/artistUnion/stats/monthlyListeners").and_then(Value::as_u64).unwrap_or(0);
    let photo = picture(body.pointer("/data/artistUnion/visuals/avatarImage"));
    ArtistPage { photo, listeners, albums, singles, similar: similar.collect() }
}

async fn artist(http: &reqwest::Client, session: &Session, uri: &str) -> Result<ArtistPage> {
    let variables = json!({ "uri": uri, "locale": "", "includePrerelease": false });
    Ok(read_artist(&graphql(http, session, "queryArtistOverview", HASH_ARTIST, variables).await?))
}

/// Sometimes it is an image instead of a video; then the cover stays.
fn read_canvas(body: &Value) -> Option<String> {
    let canvas = body.pointer("/data/trackUnion/canvas")?;
    Some(text(canvas, "/url")).filter(|url| text(canvas, "/type").starts_with("VIDEO") && url.starts_with("https://"))
}

async fn canvas(http: &reqwest::Client, session: &Session, uri: &str, folder: Option<PathBuf>) -> Result<Vec<u8>> {
    let started = std::time::Instant::now();
    let body = graphql(http, session, "canvas", HASH_CANVAS, json!({ "trackUri": uri })).await?;
    let Some(url) = read_canvas(&body) else { return Ok(Vec::new()) };
    let folder = folder.map(|p| p.join("canvas"));
    // by address, not by uri: the same song has one uri in the queue and sometimes another when it plays
    let file = folder.as_ref().map(|p| p.join(format!("{:x}.mp4", Sha1::digest(&url))));
    if let Some(file) = &file
        && let Ok(mp4) = std::fs::read(file)
    {
        log::info!("canvas: from disk in {:?}", started.elapsed());
        return Ok(mp4);
    }
    let reply = http.get(url).timeout(Duration::from_secs(60)).send().await?.error_for_status()?;
    ensure!(reply.content_length().unwrap_or(0) <= MAX_CANVAS, "canvas too big");
    let mp4 = reply.bytes().await?.to_vec();
    log::info!("canvas: {} KB from the internet in {:?}", mp4.len() / 1024, started.elapsed());
    if let (Some(folder), Some(file)) = (folder, file) {
        // with no space on the TV the video plays all the same, it just isn't kept
        if let Err(e) = std::fs::create_dir_all(&folder).and_then(|()| write_file(&file, &mp4)) {
            log::warn!("canvas not kept: {e}");
        }
        prune(&folder, SAVED_CANVASES);
    }
    Ok(mp4)
}

fn at_ms(seconds: f64) -> u32 {
    (seconds.max(0.0) * 1000.0) as u32
}

fn verses_from(lines: &[Line]) -> Vec<Verse> {
    lines
        .iter()
        .map(|line| {
            let words = match line {
                Line::Words { w, .. } => w.iter().map(|p| (at_ms(p.s), at_ms(p.e), p.x.clone())).collect(),
                _ => Vec::new(),
            };
            Verse { start_ms: at_ms(line.start()), end_ms: at_ms(line.end()), text: line.text().trim().to_owned(), words }
        })
        .collect()
}

/// Spotify lyrics without any timing: good for reading.
fn idle_lyrics(body: &Value) -> Lyrics {
    let verses = items(body, "/lyrics/lines").map(|l| Verse { text: text(l, "/words"), ..Default::default() }).collect();
    Lyrics { verses, source: "Spotify".into(), ..Default::default() }
}

/// Spotify first; with `outside`, also looks for a source with word timing (the same path as the desktop app).
async fn lyrics(session: &Session, song: &SongInfo, outside: bool, folder: Option<PathBuf>) -> Result<Lyrics> {
    let reply = session.spclient().get_lyrics(&SpotifyId::from_base62(&song.id)?).await;
    // 404 is a song without lyrics; anything else is the internet or Spotify being down
    let failed = reply.as_ref().err().filter(|e| e.kind != ErrorKind::NotFound).map(ToString::to_string);
    let spotify_code: Option<Value> = reply.ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    if outside && let Some(folder) = folder {
        let question = LyricsQuery {
            track_id: song.id.clone(),
            title: song.title.clone(),
            artist: song.artist.clone(),
            album: song.album.clone(),
            duration: f64::from(song.duration_ms) / 1000.0,
        };
        let copy = spotify_code.clone();
        let extra: mf_lyrics::ExtraLrc = Arc::new(move || {
            let copy = copy.clone();
            Box::pin(async move { Ok(copy) })
        });
        let found_one = LyricsFetcher::new(folder.join("lyrics")).fetch_cached(&question, Some(extra)).await;
        if found_one.ok {
            return Ok(Lyrics { verses: verses_from(&found_one.lines), synced: true, by_word: found_one.kind == "word", source: found_one.source });
        }
    } else if let Some(body) = &spotify_code {
        let duration = f64::from(song.duration_ms) / 1000.0;
        let words = mf_lyrics::lines_from_spotify(body);
        let by_word = words.is_some();
        let lines = words.or_else(|| {
            let lrc = mf_lyrics::lrc_from_spotify(body)?;
            Some(mf_lyrics::lrc::build_from_timed_lines(&mf_lyrics::lrc::lines_from_lrc(&lrc), duration))
        });
        if let Some(lines) = lines.filter(|l| !l.is_empty()) {
            let lines = mf_lyrics::lrc::add_gaps(lines, duration);
            return Ok(Lyrics { verses: verses_from(&lines), synced: true, by_word, source: "Spotify".into() });
        }
    }
    if let Some(err) = failed {
        bail!(err);
    }
    // a song without lyrics is not an error: it is ready and empty
    Ok(spotify_code.map(|body| idle_lyrics(&body)).unwrap_or_default())
}

pub fn prune_lyrics(folder: &std::path::Path) {
    prune(&folder.join("lyrics"), SAVED_LYRICS);
}

/// Removes the oldest files; the TV has little space.
fn prune(folder: &std::path::Path, keep: usize) {
    let Ok(list) = std::fs::read_dir(folder) else { return };
    let mut files: Vec<_> = list.flatten().filter_map(|a| Some((a.metadata().ok()?.modified().ok()?, a.path()))).collect();
    files.sort();
    let left_over = files.len().saturating_sub(keep);
    for (_, file) in &files[..left_over] {
        let _ = std::fs::remove_file(file);
    }
}

#[cfg(test)]
mod tests;
