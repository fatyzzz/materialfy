//! Screens and remote focus. One rule: ◀ at the edge opens the menu, Back undoes the last thing.
mod settings;
mod friends;
mod library;
mod search;
mod account;
mod controls;
mod chat_open;
mod sign_in;
mod sheet;
mod home;
mod lyrics;
mod list;
mod menu;
mod neon;
mod pieces;
mod wrapped;
#[cfg(test)]
mod tests;
mod theme;
mod playing;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use sdl2::pixels::Color;
use sdl2::rect::{Point, Rect};
use tokio::sync::mpsc::UnboundedSender;

use crate::settings::Settings;
use crate::app_data::{Load, Card, AppData, Request};
use crate::drawing::{Weight, Painter, with_alpha, icon};
use crate::language::{self, t, translated};
use crate::images::{Shape, Images};
use crate::output::Clock;
use crate::spotify::{PlayerCommand, State};
use library::Library;
use search::SearchFor;
use sheet::Sheet;
use list::{ListFocus, List};
use menu::ACCOUNT;
use pieces::{Stage, Rows, rect_of, ease, time_text};
use theme::{DIM_TEXT, Smooth, TEXT, Theme, mix};
use playing::{PlayingFocus, NowPlaying};

/// Nothing to read or choose goes past this: 5% of the screen, because old TVs crop the edge.
const MARGIN_X: i32 = 96;
const MARGIN_Y: i32 = 54;
/// Column of the closed menu.
const RAIL: i32 = 184;
const X0: i32 = 220;
const MINI_HEIGHT: i32 = 104;
const NOTICE_TIME: Duration = Duration::from_millis(2600);
const CHANGE_S: f32 = 0.28;
const MAX_PATH: usize = 12;
/// Below this (720p with the enlarged interface) the screens tighten up.
const SHORT_SCREEN: i32 = 950;
/// Holding OK opens the options: many TV remotes have no Menu button.
const HOLD: Duration = Duration::from_millis(500);
/// How long the no-internet notice is spelled out before becoming just the icon.
const OFFLINE_SPELLED: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    /// Android's Menu, LG's yellow button
    Menu,
    PlayPause,
    Play,
    PauseOnly,
    NextTrack,
    Previous,
    Lyrics(char),
    Erase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen {
    Home,
    SearchFor,
    Library,
    List,
    NowPlaying,
    Friends,
    Settings,
    Account,
    Wrapped,
}


/// Everything that takes focus or the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Hit {
    Menu(usize),
    /// row and column of the rows (home and results)
    Card(usize, usize),
    SearchKey(usize),
    Grid(usize),
    /// library filter or artist tab
    Tab(usize),
    Button(usize),
    RowAt(usize),
    /// the row's three dots
    More(usize),
    Progress,
    Mini,
    Retry,
    Sheet(usize),
    /// outside the sheet: clicking closes it
    Outside,
}

/// How often the screen has to be redrawn, from calmest to liveliest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pace {
    Idle,
    /// song moving
    Calm,
    /// something changing place
    Lively,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SleepTimer {
    Until(Instant),
    /// uri of the song still playing
    EndOfSong,
}

pub struct Interface {
    tx: UnboundedSender<PlayerCommand>,
    /// paused only while the video plays
    yielded: bool,
    state: Arc<Mutex<State>>,
    app_data: Arc<Mutex<AppData>>,
    clock: Clock,
    folder: Option<PathBuf>,
    settings: Settings,
    screen: Screen,
    /// where the person went on the way to List or Playing, with each list as it was left
    path: Vec<(Screen, List)>,
    menu: Option<usize>,
    menu_open: Smooth,
    sheets: Vec<Sheet>,
    sheet_open: Smooth,
    in_mini: bool,
    home: Rows,
    search: SearchFor,
    library: Library,
    list: List,
    playing: NowPlaying,
    panel: settings::SettingsPanel,
    account: account::AccountPanel,
    wrapped: wrapped::WrappedPanel,
    friends: friends::FriendsPanel,
    user: String,
    sleep_timer: Option<SleepTimer>,
    close: bool,
    notice: Option<(&'static str, Instant)>,
    hits: Vec<(Rect, Hit)>,
    /// how lit each item is, and whether it appeared in this frame
    glows: HashMap<(Screen, Hit), (Smooth, bool)>,
    pace: Pace,
    /// when the current screen opened and which side it came from
    opened_at: Instant,
    side: i32,
    focus_since: Instant,
    /// OK pressed on an item with options: releasing opens it, holding shows the options
    ok_since: Option<Instant>,
    hint_given: bool,
    offline_since: Option<Instant>,
    theme: Theme,
    /// position being heard, without the jerks of the player's clock
    position_now: f64,
    phase: f32,
}

impl Interface {
    pub fn new(
        tx: UnboundedSender<PlayerCommand>,
        state: Arc<Mutex<State>>,
        app_data: Arc<Mutex<AppData>>,
        clock: Clock,
        folder: Option<PathBuf>,
        settings: Settings,
    ) -> Self {
        language::use_language(settings.language());
        let now = Instant::now();
        Self {
            tx,
            yielded: false,
            state,
            app_data,
            clock,
            screen: Screen::Home,
            path: Vec::new(),
            menu: None,
            menu_open: Smooth::default(),
            sheets: Vec::new(),
            sheet_open: Smooth::default(),
            in_mini: false,
            home: Rows::default(),
            search: SearchFor::new(folder.as_deref()),
            library: Library::default(),
            list: List::default(),
            playing: NowPlaying::default(),
            panel: settings::SettingsPanel::default(),
            account: Default::default(),
            wrapped: Default::default(),
            friends: Default::default(),
            user: String::new(),
            sleep_timer: None,
            close: false,
            notice: None,
            hits: Vec::new(),
            glows: HashMap::new(),
            pace: Pace::Lively,
            opened_at: now,
            side: 0,
            focus_since: now,
            ok_since: None,
            hint_given: false,
            offline_since: None,
            theme: Theme::from(Color::RGB(140, 110, 230), settings.black_background()),
            position_now: 0.0,
            phase: 0.0,
            folder,
            settings,
        }
    }

    /// From the start, with the same connections.
    #[cfg(debug_assertions)]
    pub fn reset(&self) -> Self {
        Self::new(self.tx.clone(), self.state.clone(), self.app_data.clone(), self.clock.clone(), None, self.settings.clone())
    }

    #[cfg(debug_assertions)]
    pub fn already_searched(&mut self, terms: &[&str]) {
        self.search.recents = terms.iter().map(|t| (*t).to_owned()).collect();
    }

    /// A few seconds later: the notice is gone and no-internet became an icon.
    #[cfg(debug_assertions)]
    pub fn after(&mut self) {
        (self.notice, self.offline_since) = (None, Instant::now().checked_sub(OFFLINE_SPELLED));
    }

    /// As if nobody touched it for a while.
    #[cfg(debug_assertions)]
    pub fn rest(&mut self) {
        self.playing.get_tired();
        self.focus_since = self.playing.touched_at;
    }

    #[cfg(debug_assertions)]
    pub fn pick_in_library(&mut self, i: usize) {
        self.library.grid.focus = i;
        self.key(Key::Ok);
    }

    #[cfg(debug_assertions)]
    pub fn canvas_visible(&self) -> bool {
        self.playing.canvas_visible()
    }

    #[cfg(debug_assertions)]
    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    pub fn forget_textures(&mut self) {
        self.forget_canvas();
    }

    /// Short on memory: no video until the song changes.
    pub fn drop_canvas(&mut self) {
        self.playing.drop_canvas();
    }

    /// The video is about to play on top: the TV has a single audio output.
    pub fn yield_priority(&mut self) {
        self.yielded = self.state.lock().unwrap().playing;
        if self.yielded {
            self.send(PlayerCommand::PlayPause);
        }
    }

    /// The video is over: the music comes back, if we were the ones playing.
    pub fn resume(&mut self) {
        if let Some((video_clip, ms)) = crate::video_clip::WATCHED.lock().unwrap().take() {
            self.send(PlayerCommand::WatchedVideo(video_clip, ms));
        }
        if std::mem::take(&mut self.yielded) && !self.state.lock().unwrap().playing {
            self.send(PlayerCommand::PlayPause);
        }
        self.notice = None;
    }

    fn send(&self, command: PlayerCommand) {
        let _ = self.tx.send(command);
    }

    fn ask(&self, request: Request) {
        self.send(PlayerCommand::Fetch(request));
    }

    fn set_pace(&mut self, pace: Pace) {
        self.pace = self.pace.max(pace);
    }

    fn notify(&mut self, notice: &'static str) {
        self.notice = Some((notice, Instant::now()));
    }

    /// Focus is on the screen, not on the menu, the sheet or the mini player.
    fn in_content(&self) -> bool {
        self.menu.is_none() && self.sheets.is_empty() && !self.in_mini
    }

    fn change_screen(&mut self, screen: Screen, side: i32) {
        if self.screen == Screen::Wrapped && screen != Screen::Wrapped {
            self.leave_wrapped();
        }
        self.screen = screen;
        (self.opened_at, self.side) = (Instant::now(), side);
        self.glows.clear();
        self.in_mini = false;
    }

    fn go_to(&mut self, screen: Screen) {
        self.menu = None;
        if screen == Screen::NowPlaying && self.screen == screen {
            return;
        }
        if matches!(screen, Screen::List | Screen::NowPlaying) {
            self.path.push((self.screen, std::mem::take(&mut self.list)));
            // the first is always a menu screen, so the cut is after it
            if self.path.len() > MAX_PATH {
                self.path.remove(1);
            }
        } else {
            self.path.clear();
        }
        self.change_screen(screen, 1);
        if screen == Screen::Account {
            self.account = Default::default();
        }
        if screen == Screen::NowPlaying {
            self.playing.focus = PlayingFocus::default();
            // nothing here, check whether another device is playing
            if self.playing.opening.is_none() && self.state.lock().unwrap().title.is_empty() {
                self.send(PlayerCommand::ShowDevices);
            }
        }
    }

    fn open_card(&mut self, card: Card) {
        if card.is_track() || card.is_dj() {
            return self.play_card(card.uri.clone(), None, false, card);
        }
        if card.kind() == "folder" {
            if self.screen != Screen::Library {
                self.go_to(Screen::Library);
            }
            self.library.enter(card);
            return self.request_shelf();
        }
        self.go_to(Screen::List);
        self.list = List::new(card);
        self.ask_list();
    }

    /// Asks to play and already shows what was chosen: it takes a few seconds until there is sound.
    fn play_card(&mut self, context: String, track: Option<String>, shuffle: bool, chosen: Card) {
        self.send(PlayerCommand::Play { context, track, shuffle });
        self.playing.opening = Some((chosen, self.state.lock().unwrap().changes, Instant::now()));
        self.go_to(Screen::NowPlaying);
    }

    fn ask_list(&self) {
        let uri = self.list.owner.uri.clone();
        if self.list.owner.kind() == "artist" {
            self.ask(Request::ArtistPage(uri.clone()));
        }
        if self.list.owner.kind() != "collection" {
            self.ask(Request::IsSaved(uri.clone()));
        }
        self.ask(Request::Tracks(uri));
    }

    /// The focused item opens the options sheet.
    fn has_options(&self) -> bool {
        if self.in_mini {
            return self.menu.is_none() && self.sheets.is_empty();
        }
        let full_height = |load_state: &Load<Vec<Card>>| load_state.ready().is_some_and(|items| !items.is_empty());
        self.in_content()
            && match self.screen {
                Screen::Home => self.app_data.lock().unwrap().home.ready().is_some_and(|s| !s.is_empty()),
                Screen::SearchFor => self.search.in_results && !self.search.term.trim().is_empty() && self.app_data.lock().unwrap().search.1.ready().is_some(),
                Screen::Library => !self.library.in_filters && full_height(&self.shelf()),
                Screen::List => matches!(self.list.focus, ListFocus::RowAt(_, false)) && full_height(&self.list.items()),
                Screen::NowPlaying => matches!(self.playing.focus, PlayingFocus::Queue(_, false)),
                Screen::Settings => false,
                Screen::Friends if self.friends.chats => false,
                Screen::Friends => !self.friends.on_jam && self.app_data.lock().unwrap().friends.ready().is_some_and(|a| !a.is_empty()),
                Screen::Account => self.account.on_item(),
                Screen::Wrapped => false,
            }
    }

    /// OK went down (or repeated, held). Where there are options it only counts on release. true: close the app.
    pub fn press_ok(&mut self, repeated: bool) -> bool {
        if repeated {
            let fading = self.screen == Screen::SearchFor && self.in_content() && self.search.on_erase();
            return fading && self.key(Key::Ok);
        }
        if self.has_options() {
            self.ok_since = Some(Instant::now());
            return false;
        }
        self.key(Key::Ok)
    }

    pub fn release_ok(&mut self) -> bool {
        self.ok_since.take().is_some() && self.key(Key::Ok)
    }

    /// Held arrow: a long list moves faster and faster.
    pub fn hold_arrow(&mut self, key: Key, times: u32) -> bool {
        let step = match times {
            0..10 => 1,
            10..30 => 3,
            // on the grid each step is already a whole row
            _ if self.screen == Screen::Library => 3,
            _ => 8,
        };
        for _ in 0..step {
            if self.key(key) {
                return true;
            }
            if !self.moves_fast() || !matches!(key, Key::Up | Key::Down) {
                break;
            }
        }
        false
    }

    /// Focus is somewhere that can have hundreds of items.
    fn moves_fast(&self) -> bool {
        !self.sheets.is_empty()
            || self.in_content()
                && match self.screen {
                    Screen::List => matches!(self.list.focus, ListFocus::RowAt(..)),
                    Screen::Library => !self.library.in_filters,
                    Screen::NowPlaying => self.playing.in_queue(),
                    _ => false,
                }
    }

    /// Opens the options for whoever holds OK and, once per app start, tells that holding works.
    fn watch_ok(&mut self) {
        if let Some(since) = self.ok_since {
            self.set_pace(Pace::Lively);
            if since.elapsed() >= HOLD {
                self.hint_given = true;
                self.key(Key::Menu);
            }
        }
        if !self.hint_given && self.focus_since.elapsed().as_secs_f32() > 1.5 && self.has_options() {
            self.hint_given = true;
            self.notify("Hold OK to see the options");
        }
    }

    /// true: close the app.
    pub fn key(&mut self, key: Key) -> bool {
        self.ok_since = None;
        let hidden = self.playing.hidden();
        self.focus_since = Instant::now();
        self.playing.touched_at = Instant::now();
        let (playing, connected) = {
            let state = self.state.lock().unwrap();
            (state.playing, state.connected)
        };
        match key {
            Key::PlayPause => self.send(PlayerCommand::PlayPause),
            Key::Play if !playing => self.send(PlayerCommand::PlayPause),
            Key::PauseOnly if playing => self.send(PlayerCommand::PlayPause),
            Key::NextTrack => self.send(PlayerCommand::NextTrack),
            Key::Previous => self.send(PlayerCommand::Previous),
            Key::Play | Key::PauseOnly => {}
            Key::Lyrics(_) | Key::Erase if self.screen != Screen::SearchFor || !self.in_content() => {}
            Key::Back if !connected => return true,
            _ if !connected => {}
            // hidden controls: the first key only brings them back
            _ if self.screen == Screen::NowPlaying && hidden && self.in_content() => {}
            Key::Back => self.go_back(),
            _ if !self.sheets.is_empty() => self.sheet_key(key),
            _ if self.menu.is_some() => self.menu_key(key),
            _ if self.in_mini => self.mini_key(key),
            _ => match self.screen {
                Screen::Home => self.home_key(key),
                Screen::SearchFor => self.search_key(key),
                Screen::Library => self.library_key(key),
                Screen::List => self.list_key(key),
                Screen::NowPlaying => self.playing_key(key),
                Screen::Friends => self.friends_key(key),
                Screen::Settings => self.settings_key(key),
                Screen::Account => self.account_key(key),
                Screen::Wrapped => self.wrapped_key(key),
            },
        }
        self.close
    }

    fn go_back(&mut self) {
        if self.sheets.pop().is_some() {
            return;
        }
        if self.menu.is_some() {
            return self.sheets.push(Sheet::close_app());
        }
        if self.in_mini {
            self.in_mini = false;
            return;
        }
        match self.screen {
            Screen::NowPlaying if self.playing.in_queue() => self.playing.focus = PlayingFocus::Button(playing::QUEUE),
            Screen::NowPlaying if matches!(self.playing.focus, PlayingFocus::Verse(_)) => self.playing.focus = PlayingFocus::Button(self.playing.output),
            Screen::List | Screen::NowPlaying | Screen::Wrapped => self.undo_path(),
            Screen::Friends if self.friends.open_amount.is_some() => self.friends.close_chat(),
            Screen::Library if self.library.leave_folder() => self.request_shelf(),
            // opened from the account's numbers
            Screen::Library if !self.path.is_empty() => self.undo_path(),
            Screen::SearchFor if self.search.in_results => self.search.in_results = false,
            _ => self.open_menu(),
        }
    }

    fn undo_path(&mut self) {
        let (lap, list) = self.path.pop().unwrap_or((Screen::Home, List::default()));
        self.list = list;
        self.change_screen(lap, -1);
    }

    /// Another account came in from the phone: what the previous one opened and fetched isn't its.
    fn watch_account(&mut self, user: &str) {
        if user.is_empty() || self.user == user {
            return;
        }
        if !std::mem::replace(&mut self.user, user.to_owned()).is_empty() {
            self.sheets.clear();
            self.forget_searches();
            self.playing = Default::default();
            self.account = Default::default();
            self.friends = Default::default();
            self.library = Default::default();
            self.go_to(Screen::Home);
        }
    }

    fn mini_key(&mut self, key: Key) {
        match key {
            Key::Ok => self.go_to(Screen::NowPlaying),
            Key::Up => self.in_mini = false,
            Key::Left => {
                self.in_mini = false;
                self.open_menu();
            }
            Key::Menu => self.playing_options(),
            _ => {}
        }
    }

    /// ▼ at the end of the content goes down to the mini player, if there is one.
    fn down_to_mini(&mut self) {
        self.in_mini = self.screen != Screen::NowPlaying && !self.state.lock().unwrap().title.is_empty();
    }

    /// Magic Remote's pointer or a mouse: pointing gives focus, clicking presses. true: close the app.
    pub fn point_at(&mut self, x: i32, y: i32, click: bool) -> bool {
        // pressing: a shaky hand doesn't change the item under OK
        if self.ok_since.is_some() {
            return false;
        }
        self.playing.touched_at = Instant::now();
        let Some((area, hit)) = self.hits.iter().rev().find(|(area, _)| area.contains_point(Point::new(x, y))).copied() else {
            return false;
        };
        let before = self.glows.iter().find(|(_, (v, _))| v.0 > 0.5).map(|((_, a), _)| *a);
        if before != Some(hit) {
            self.focus_since = Instant::now();
        }
        match hit {
            Hit::Sheet(i) => self.focus_sheet(i),
            Hit::Outside => {
                if click {
                    self.go_back();
                }
                return self.close;
            }
            Hit::Menu(i) => (self.menu, self.in_mini) = (Some(i), false),
            _ => {
                self.menu = None;
                self.in_mini = hit == Hit::Mini;
            }
        }
        match (self.screen, hit) {
            (Screen::Home | Screen::SearchFor, Hit::Card(line, column)) => {
                self.search.in_results = self.screen == Screen::SearchFor;
                let rows = if self.screen == Screen::SearchFor { &mut self.search.results } else { &mut self.home };
                // only a click changes rows: if pointing scrolled the screen, the card would run from the pointer
                if click || line == rows.line {
                    rows.line = line;
                    if let Some(current) = rows.columns.get_mut(line) {
                        *current = column;
                    }
                }
            }
            (Screen::SearchFor, Hit::RowAt(i)) => (self.search.recent, self.search.in_results) = (i, true),
            (_, Hit::SearchKey(i)) => (self.search.key, self.search.in_results) = (i, false),
            (Screen::Library, Hit::Grid(i)) if click || self.library.grid.focus.abs_diff(i) < self.library.grid.columns => {
                (self.library.grid.focus, self.library.in_filters) = (i, false);
            }
            (Screen::Library, Hit::Tab(i)) if click => self.library.set_filter(i),
            (Screen::List, Hit::Button(i)) => self.list.focus = ListFocus::Button(i),
            (Screen::List, Hit::Tab(i)) if click => self.list.switch_tab(i),
            (Screen::List, Hit::RowAt(i)) => self.list.focus = ListFocus::RowAt(i, false),
            (Screen::List, Hit::More(i)) => self.list.focus = ListFocus::RowAt(i, true),
            (Screen::List, Hit::Grid(i)) => (self.list.grid.focus, self.list.focus) = (i, ListFocus::RowAt(i, false)),
            (Screen::NowPlaying, Hit::Button(i)) => self.playing.focus = PlayingFocus::Button(i),
            (Screen::NowPlaying, Hit::Progress) => self.playing.focus = PlayingFocus::Progress,
            (Screen::NowPlaying, Hit::RowAt(i)) => self.playing.focus = PlayingFocus::Queue(i, false),
            (Screen::NowPlaying, Hit::More(i)) => self.playing.focus = PlayingFocus::Queue(i, true),
            (Screen::Friends, Hit::Tab(i)) if click => self.friends.switch_tab(i == 1),
            (Screen::Friends, hit) => self.friends.point_at(hit),
            (Screen::Settings, Hit::RowAt(i)) => self.panel.focus = i,
            (Screen::Wrapped, Hit::RowAt(i)) => self.wrapped.item = i,
            (Screen::Account, Hit::Button(i)) => self.account.focus = i,
            (Screen::Account, Hit::Tab(i)) if click => self.show_account_tab(i),
            _ => {}
        }
        if !click {
            return false;
        }
        if hit == Hit::Progress {
            let state = self.state.lock().unwrap().clone();
            let target_ms = i64::from(state.duration_ms) * i64::from(x - area.x) / i64::from(area.width());
            self.send(PlayerCommand::Seek(target_ms as i32 - state.position_now() as i32));
            return false;
        }
        self.press_ok(false)
    }

    /// Position being heard: follows the sound closely, without jerks, and jumps along when the person jumps.
    fn settle_position(&mut self, state: &State, dt: f32) {
        let hit = self.clock.position_now().filter(|_| state.playing && state.remote.is_none()).unwrap_or_else(|| state.position_now()).min(state.duration_ms);
        let hit = f64::from(hit);
        if state.playing {
            self.position_now += f64::from(dt) * 1000.0;
        }
        let err = hit - self.position_now;
        self.position_now = if err.abs() > 1200.0 || !state.playing { hit } else { self.position_now + err * f64::from(1.0 - (-dt / 0.3).exp()) };
    }

    /// Pauses when the sleep timer runs out.
    fn watch_sleep(&mut self, state: &State) {
        let expired = match self.sleep_timer {
            Some(SleepTimer::Until(when)) => Instant::now() >= when,
            Some(SleepTimer::EndOfSong) => state.playing && state.duration_ms > 0 && f64::from(state.duration_ms) - self.position_now < 350.0,
            None => false,
        };
        if expired {
            self.sleep_timer = None;
            if state.playing {
                self.send(PlayerCommand::PlayPause);
                self.notify("Good night. The music stopped");
            }
        }
    }

    /// How far the content can go without entering the mini player or the margin.
    fn base(&self, c: &Stage, state: &State) -> i32 {
        c.p.height - MARGIN_Y - if state.title.is_empty() { 0 } else { MINI_HEIGHT + 20 }
    }

    /// Draws a frame.
    pub fn draw_frame(&mut self, p: &mut Painter, images: &mut Images, dt: f32) -> Result<Pace> {
        let state = self.state.lock().unwrap().clone();
        self.pace = Pace::Idle;
        self.hits.clear();
        self.settle_position(&state, dt);
        self.watch_sleep(&state);
        self.watch_account(&state.user);
        if let Some(notice) = self.app_data.lock().unwrap().notice.take() {
            self.notice = Some((notice, Instant::now()));
        }
        let animate = self.settings.animate();
        self.follow_theme(images, &state, if animate { dt } else { 1.0 });
        // the sign-in fits tight on any screen; enlarging it would cut the text beside the QR
        p.enlarge(if state.connected { self.settings.scale() } else { 1.0 });
        p.begin(self.theme.background);
        let mut scene = Stage { p, img: images, dt: if animate { dt } else { 10.0 } };
        let c = &mut scene;
        if !state.connected {
            self.draw_sign_in(c, &state)?;
            return Ok(self.pace);
        }
        self.watch_ok();
        let swap = if animate { ease(self.opened_at, CHANGE_S) } else { 1.0 };
        if swap < 1.0 {
            c.p.offset.0 = ((1.0 - swap) * 90.0) as i32 * self.side;
            self.set_pace(Pace::Lively);
        }
        match self.screen {
            Screen::Home => self.draw_home(c, &state)?,
            Screen::SearchFor => self.draw_search(c, &state)?,
            Screen::Library => self.draw_library(c, &state)?,
            Screen::List => self.draw_list(c, &state)?,
            Screen::NowPlaying => self.draw_playing(c, &state)?,
            Screen::Friends => self.draw_friends(c, &state)?,
            Screen::Settings => self.draw_settings(c, &state)?,
            Screen::Account => self.draw_account(c, &state)?,
            Screen::Wrapped => self.draw_wrapped(c, &state)?,
        }
        c.p.offset = (0, 0);
        if swap < 1.0 {
            c.p.cover_all(with_alpha(self.theme.background, 1.0 - swap))?;
        }
        if !matches!(self.screen, Screen::NowPlaying | Screen::Wrapped) && !state.title.is_empty() {
            self.draw_mini(c, &state)?;
        }
        self.draw_menu(c, &state)?;
        self.draw_sheet(c)?;
        self.draw_notices(c, &state)?;
        self.glows.retain(|_, (value, seen)| std::mem::take(seen) && value.0 > 0.0);
        Ok(self.pace)
    }

    fn follow_theme(&mut self, images: &mut Images, state: &State, dt: f32) {
        let mut from_cover = || images.ask(&state.cover, Shape::Card(88)).map(|cover| cover.color);
        let color = match self.settings.fixed_color() {
            Some((r, g, b)) => Some(Color::RGB(r, g, b)),
            None if state.cover.is_empty() => Some(Color::RGB(140, 110, 230)),
            None => from_cover(),
        };
        let Some(hit) = color.map(|color| Theme::from(color, self.settings.black_background())) else { return };
        if self.theme != hit {
            let before = self.theme;
            self.theme = self.theme.towards(hit, (dt * 5.0).min(1.0));
            // the step got smaller than one shade: it arrived
            if self.theme == before {
                self.theme = hit;
            }
            self.set_pace(Pace::Lively);
        }
    }

    fn draw_mini(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let theme = self.theme;
        let focused = self.in_mini && self.menu.is_none() && self.sheets.is_empty();
        let lit = self.glow(c.dt, Hit::Mini, focused);
        let area = rect_of(X0, c.p.height - MARGIN_Y - MINI_HEIGHT, c.p.width - X0 - MARGIN_X, MINI_HEIGHT);
        c.p.rounded(area, 28, mix(theme.surface, theme.primary, lit))?;
        let (lively, faint) = (mix(theme.primary, theme.on_primary, lit), mix(DIM_TEXT, theme.on_primary, lit));
        self.cover(c, &state.cover, rect_of(area.x + 10, area.y + 10, 84, 84), 84, Shape::Card, icon::SONG, 1.0)?;
        let room = area.width() as i32 - 120 - 560;
        let color = mix(TEXT, theme.on_primary, lit);
        self.marquee(c, &state.title, area.x + 118, area.y + 14, room, 32, Weight::Bold, color, focused)?;
        c.p.text(&state.artist_and_where(), area.x + 118, area.y + 54, room, 28, Weight::Normal, faint)?;
        let x = area.right() - 540;
        let clock = format!("{} / {}", time_text(self.position_now as u32), time_text(state.duration_ms));
        c.p.text(&clock, x - 10, area.y + 33, 200, 28, Weight::Normal, faint)?;
        let fraction = self.position_now as f32 / state.duration_ms.max(1) as f32;
        c.p.rounded(rect_of(x + 200, area.y + 48, 230, 8), 4, with_alpha(mix(TEXT, theme.on_primary, lit), 0.2))?;
        c.p.rounded(rect_of(x + 200, area.y + 48, (222.0 * fraction.min(1.0)) as i32 + 8, 8), 4, lively)?;
        let symbol = if state.remote.is_some() { icon::DEVICE } else if state.playing { icon::PLAYING } else { icon::PAUSE };
        c.p.text_centered(symbol, rect_of(area.right() - 100, area.y + 8, 88, 88), 44, Weight::Icon, lively)?;
        self.hits.push((area, Hit::Mini));
        Ok(())
    }

    fn draw_notices(&mut self, c: &mut Stage, state: &State) -> Result<()> {
        let notice = self.notice.filter(|(_, at)| at.elapsed() < NOTICE_TIME);
        if !state.offline {
            self.offline_since = None;
        }
        // the notice comes first: without internet the timer can still be set, and people want to know it was
        let (text, symbol, entered) = if let Some((text, at)) = notice {
            // wakes the screen up when it's time to go away
            self.set_pace(Pace::Calm);
            let leaving = (NOTICE_TIME - at.elapsed()).as_secs_f32() / 0.25;
            (t(text), icon::ABOUT, if self.settings.animate() { ease(at, 0.25).min(leaving) } else { 1.0 })
        } else if state.offline {
            // spelled out only at first: staying there it would cover the tabs and the top of the lyrics
            let does = self.offline_since.get_or_insert_with(Instant::now).elapsed();
            if does >= OFFLINE_SPELLED {
                return self.offline_corner(c);
            }
            (t("No internet. Trying again…"), icon::OFFLINE, 1.0)
        } else if !state.notice_text.is_empty() {
            (translated(&state.notice_text), icon::ABOUT, 1.0)
        } else {
            return Ok(());
        };
        let width = c.p.measure_text(text, 30, Weight::Bold).min(c.p.width - 500);
        // in the corner, level with the titles: doesn't cover the artwork
        let area = rect_of(c.p.width - MARGIN_X - width - 112, 40 - ((1.0 - entered) * 60.0) as i32, width + 112, 64);
        c.p.rounded(area, 32, with_alpha(self.theme.primary, entered))?;
        let color = with_alpha(self.theme.on_primary, entered);
        c.p.text_centered(symbol, rect_of(area.x + 14, area.y, 60, 64), 36, Weight::Icon, color)?;
        c.p.text(text, area.x + 78, area.y + 13, width + 8, 30, Weight::Bold, color)?;
        Ok(())
    }

    /// Above the menu, where there's nothing to cover; on the Now Playing screen, which has no menu, in the right corner.
    fn offline_corner(&mut self, c: &mut Stage) -> Result<()> {
        let area = if self.screen == Screen::NowPlaying { rect_of(c.p.width - MARGIN_X - 64, 38, 64, 64) } else { rect_of(MARGIN_X - 12, MARGIN_Y, 64, 64) };
        // filled with the primary color it would look like a focused menu item
        c.p.rounded(area, 32, self.theme.container)?;
        c.p.text_centered(icon::OFFLINE, area, 36, Weight::Icon, self.theme.primary)
    }
}
