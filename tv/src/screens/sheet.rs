//! The sheet that opens from the right: song options, setting choices, timer and confirmation. A single piece for everything.
use std::time::{Duration, Instant};

use anyhow::Result;
use sdl2::pixels::Color;

use super::pieces::{Stage, rect_of, scroll_to, symbol_for};
use super::theme::{DIM_TEXT, Smooth, TEXT, mix};
use super::{Hit, Interface, MARGIN_X, MARGIN_Y, Pace, SleepTimer, Key, Screen};
use crate::settings::{OPTIONS, Item};
use crate::app_data::{Card, JamChange, Request};
use crate::drawing::{Weight, with_alpha, icon};
use crate::language::t;
use crate::images::Shape;
use crate::spotify::{PlayerCommand, State, QueueChange};

const WIDTH: i32 = 720;
const LINE: i32 = 88;
const SLEEP_CHOICES: [u64; 6] = [10, 15, 30, 45, 60, 90];

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// just closes the sheet
    Nothing,
    Play(String),
    Radio(String),
    Queued(String),
    QueueChange(QueueChange),
    Open(Box<Card>),
    /// toggles: like or unlike, save or remove, follow or unfollow
    SetSaved(String),
    ChoosePlaylist(String),
    /// choosing the name of the playlist that starts with this song
    NamePlaylist(String),
    CreatePlaylist { name: String, song: String },
    /// don't recommend, or undo it
    Avoid(String, bool),
    LeaveJam,
    AddToList { list: String, song: String },
    /// asks first: there is no undo
    AskRemove { list: String, uid: String },
    RemoveFromList { list: String, uid: String },
    ChooseSleep,
    /// minutes; 0 turns it off
    SleepIn(u64),
    SleepAtEnd,
    Adjust(Item, usize),
    SignOut,
    CloseApp,
    ShowDevices,
    MoveTo(String),
}

pub struct Choice {
    icon: &'static str,
    /// in place of the icon, if any
    cover: String,
    name: String,
    checked: bool,
    pub action: Action,
}

pub struct Sheet {
    title: String,
    detail: String,
    cover: Option<Card>,
    pub options: Vec<Choice>,
    pub focus: usize,
    scroll: Smooth,
    /// the list changes on its own when a device comes or goes
    devices: bool,
}

fn option(icon: &'static str, name: &'static str, action: Action) -> Choice {
    Choice { icon, cover: String::new(), name: t(name).into(), checked: false, action }
}

impl Sheet {
    fn new(title: &str, detail: &str, options: Vec<Choice>) -> Self {
        let focus = options.iter().position(|o| o.checked).unwrap_or(0);
        Self { title: title.into(), detail: detail.into(), cover: None, options, focus, scroll: Smooth::default(), devices: false }
    }

    fn from(card: &Card, options: Vec<Choice>) -> Self {
        Self { cover: Some(card.clone()), ..Self::new(&card.title, &card.subtitle, options) }
    }

    pub fn close_app() -> Self {
        let options = vec![option(icon::PLAYING, "Stay here", Action::Nothing), option(icon::CLOSE, "Close", Action::CloseApp)];
        Self::new(t("Close Materialfy TV?"), t("The music stops"), options)
    }

    fn of_devices(state: &State) -> Self {
        let options = state.devices.iter().map(|a| Choice {
            icon: a.icon,
            cover: String::new(),
            name: if a.here { t("This TV").into() } else { a.name.clone() },
            checked: a.active,
            action: if a.active { Action::Nothing } else { Action::MoveTo(a.id.clone()) },
        });
        Self { devices: true, ..Self::new(t("Where to play"), t("Open Spotify on the other device and it shows up here"), options.collect()) }
    }

    pub fn leave_jam(my: bool) -> Self {
        let leave = option(icon::SIGN_OUT, if my { "End it for everyone" } else { "Leave the Jam" }, Action::LeaveJam);
        Self::new(t(if my { "End the Jam?" } else { "Leave the Jam?" }), "", vec![option(icon::CHECK, "Stay in the Jam", Action::Nothing), leave])
    }

    pub fn sign_out() -> Self {
        let options = vec![option(icon::CHECK, "Stay signed in", Action::Nothing), option(icon::SIGN_OUT, "Sign out", Action::SignOut)];
        Self::new(t("Sign out?"), t("To come back, just scan the code again"), options)
    }

    pub fn of_setting(item: Item, current: usize) -> Self {
        let option_spec = &OPTIONS[item as usize];
        let options = option_spec.options.iter().enumerate().map(|(i, (_, name))| Choice { icon: "", cover: String::new(), name: t(name).into(), checked: i == current, action: Action::Adjust(item, i) });
        Self::new(t(option_spec.title), t(option_spec.detail), options.collect())
    }
}

impl Interface {
    fn saved(&self, uri: &str) -> bool {
        self.app_data.lock().unwrap().saved_items.get(uri).copied().unwrap_or(false)
    }

    /// Options of any card or song.
    pub(super) fn options_for(&mut self, card: Card) {
        self.ask(Request::IsSaved(card.uri.clone()));
        let options = self.common_options(&card);
        self.sheets.push(Sheet::from(&card, options));
    }

    fn common_options(&self, card: &Card) -> Vec<Choice> {
        let uri = card.uri.clone();
        let id = uri.rsplit(':').next().unwrap_or_default();
        let kind = card.kind();
        let mut options = Vec::new();
        // Spotify can't play a folder
        if kind == "folder" {
            return vec![option(symbol_for(kind), "Open", Action::Open(card.clone().into()))];
        }
        if !card.is_track() && !card.is_dj() && !(self.screen == Screen::List && self.list.owner.uri == uri) {
            options.push(option(symbol_for(kind), "Open", Action::Open(card.clone().into())));
        }
        options.push(option(icon::PLAY, "Play now", Action::Play(uri.clone())));
        if matches!(kind, "track" | "episode" | "album" | "playlist") && !card.is_dj() {
            options.push(option(icon::QUEUE, "Add to queue", Action::Queued(uri.clone())));
        }
        if kind == "track" {
            options.push(option(icon::HASH_ADD, "Add to a playlist", Action::ChoosePlaylist(uri.clone())));
        }
        let my = !card.owner_name.is_empty() && card.owner_name == self.state.lock().unwrap().user;
        if kind != "collection" && !my {
            options.push(option(icon::LIKED, "", Action::SetSaved(uri.clone())));
        }
        if kind == "track" {
            options.push(option(icon::RADIO, "Song radio", Action::Radio(format!("spotify:station:track:{id}"))));
        } else if kind == "artist" {
            options.push(option(icon::RADIO, "Artist radio", Action::Radio(format!("spotify:station:artist:{id}"))));
        }
        if kind == "track" {
            let is_avoided = self.app_data.lock().unwrap().avoided.contains(&uri);
            options.push(option(icon::CLOSE, if is_avoided { "Recommend again" } else { "Don't recommend" }, Action::Avoid(uri.clone(), !is_avoided)));
        }
        let name = |i: usize| card.subtitle.split(", ").nth(i).unwrap_or_default().to_owned();
        if !card.artist_uri.is_empty() {
            let artist = Card { uri: card.artist_uri.clone(), title: name(0), subtitle: t("Artist").into(), ..Default::default() };
            options.push(option(icon::PERSON, "Go to artist", Action::Open(artist.into())));
        }
        if !card.album_uri.is_empty() {
            let album = Card { uri: card.album_uri.clone(), title: t("Album").into(), subtitle: card.subtitle.clone(), cover: card.cover.clone(), ..Default::default() };
            options.push(option(icon::ALBUM, "Go to album", Action::Open(album.into())));
        }
        let owner = &self.list.owner;
        if self.screen == Screen::List && !card.uid.is_empty() && owner.kind() == "playlist" && !owner.owner_name.is_empty() && owner.owner_name == self.state.lock().unwrap().user {
            options.push(option(icon::REMOVE, "Remove from this playlist", Action::AskRemove { list: owner.uri.clone(), uid: card.uid.clone() }));
        }
        options
    }

    pub(super) fn playing_options(&mut self) {
        let state = self.state.lock().unwrap().clone();
        let (uri, current) = self.app_data.lock().unwrap().current.clone();
        let current = current.ready().filter(|_| uri == state.uri);
        let card = Card {
            uri: state.uri.clone(),
            title: state.title,
            subtitle: state.artist,
            cover: state.cover,
            album_uri: current.map(|a| a.album_uri.clone()).unwrap_or_default(),
            artist_uri: current.map(|a| a.artist_uri.clone()).unwrap_or_default(),
            ..Default::default()
        };
        let mut options = self.common_options(&card);
        // it's already playing
        options.retain(|o| !matches!(o.action, Action::Play(_) | Action::Queued(_)));
        if !state.album.is_empty() {
            for option in &mut options {
                if let Action::Open(hit) = &mut option.action
                    && hit.kind() == "album"
                {
                    hit.title.clone_from(&state.album);
                }
            }
        }
        options.push(option(icon::SLEEP, "Sleep timer", Action::ChooseSleep));
        options.push(option(icon::DEVICE, "Devices", Action::ShowDevices));
        // like already has a button on the screen; what only exists here comes first
        options.sort_by_key(|o| match o.action {
            Action::Open(_) => 0,
            Action::ChooseSleep => 1,
            Action::ShowDevices => 2,
            Action::ChoosePlaylist(_) => 3,
            Action::Radio(_) => 4,
            _ => 5,
        });
        self.sheets.push(Sheet::from(&card, options));
    }

    pub(super) fn show_devices(&mut self) {
        self.send(PlayerCommand::ShowDevices);
        let sheet = Sheet::of_devices(&self.state.lock().unwrap());
        self.sheets.push(sheet);
    }

    pub(super) fn queue_options(&mut self, i: usize) {
        let queue = self.state.lock().unwrap().queue.clone();
        let Some(line) = queue.get(i) else { return };
        let next_ones = self.app_data.lock().unwrap().queue.1.ready().cloned().unwrap_or_default();
        let card = next_ones.iter().find(|p| p.uri == line.uri).cloned().unwrap_or(Card { uri: line.uri.clone(), ..Default::default() });
        let mut options = vec![option(icon::PLAY, "Play now", Action::QueueChange(QueueChange::PlayNow(i)))];
        if i > 0 {
            options.push(option(icon::MOVE_UP, "Move up", Action::QueueChange(QueueChange::MoveUp(i))));
        }
        if i + 1 < queue.len() {
            options.push(option(icon::MOVE_DOWN, "Move down", Action::QueueChange(QueueChange::MoveDown(i))));
        }
        options.push(option(icon::REMOVE, "Remove from queue", Action::QueueChange(QueueChange::Remove(i))));
        let common = self.common_options(&card).into_iter().filter(|o| !matches!(o.action, Action::Play(_) | Action::Queued(_)));
        options.extend(common);
        self.ask(Request::IsSaved(card.uri.clone()));
        self.sheets.push(Sheet::from(&card, options));
    }

    fn choose_playlist(&mut self, song: &str) {
        let user = self.state.lock().unwrap().user.clone();
        let library = self.app_data.lock().unwrap().library.ready().cloned().unwrap_or_default();
        let my_lists = library.iter().filter(|c| c.kind() == "playlist" && !user.is_empty() && c.owner_name == user);
        let my_lists = my_lists
            .map(|c| Choice { icon: icon::SONG, cover: c.cover.clone(), name: c.title.clone(), checked: false, action: Action::AddToList { list: c.uri.clone(), song: song.into() } });
        let options: Vec<Choice> = std::iter::once(option(icon::ADD, "New playlist", Action::NamePlaylist(song.into()))).chain(my_lists).collect();
        let mut sheet = Sheet::new(t("Add to which playlist?"), "", options);
        // using an existing one is more common; the new one is one ▲ away
        sheet.focus = usize::from(sheet.options.len() > 1);
        self.sheets.push(sheet);
    }

    /// Typing with a remote is awful: the names come ready, and can be changed later on the phone.
    fn name_playlist(&mut self, song: &str) {
        let owner_name = self.sheets.iter().rev().find_map(|f| f.cover.clone()).unwrap_or_default();
        let count = self.app_data.lock().unwrap().library.ready().map_or(0, |b| b.iter().filter(|c| c.kind() == "playlist").count());
        let names = [format!("{} {}", t("My playlist #"), count + 1), owner_name.title, owner_name.subtitle, t("TV favorites").into(), t("Party").into(), t("To relax").into()];
        let options = names.into_iter().filter(|n| !n.is_empty()).map(|name| Choice { icon: icon::HASH_ADD, cover: String::new(), name: name.clone(), checked: false, action: Action::CreatePlaylist { name, song: song.into() } });
        self.sheets.push(Sheet::new(t("Playlist name"), t("You can change it later on your phone"), options.collect()));
    }

    fn choose_sleep(&mut self) {
        let mut options: Vec<Choice> = SLEEP_CHOICES.iter().map(|m| Choice { icon: icon::SLEEP, cover: String::new(), name: format!("{m} min"), checked: false, action: Action::SleepIn(*m) }).collect();
        options.push(option(icon::SONG, "At the end of this song", Action::SleepAtEnd));
        if self.sleep_timer.is_some() {
            options.insert(0, option(icon::CLOSE, "Turn off the timer", Action::SleepIn(0)));
        }
        self.sheets.push(Sheet::new(t("Stop the music in"), t("The TV stays on"), options));
    }

    pub(super) fn focus_sheet(&mut self, i: usize) {
        if let Some(sheet) = self.sheets.last_mut() {
            sheet.focus = i;
        }
    }

    pub(super) fn sheet_key(&mut self, key: Key) {
        let Some(sheet) = self.sheets.last_mut() else { return };
        match key {
            Key::Up => sheet.focus = sheet.focus.saturating_sub(1),
            Key::Down => sheet.focus = (sheet.focus + 1).min(sheet.options.len().saturating_sub(1)),
            // the sheet comes in from the right, so ◀ takes it away
            Key::Left | Key::Menu => drop(self.sheets.pop()),
            Key::Ok => {
                if let Some(action) = sheet.options.get(sheet.focus).map(|o| o.action.clone()) {
                    self.act(action);
                }
            }
            _ => {}
        }
    }

    fn act(&mut self, action: Action) {
        let chosen = self.sheets.last().and_then(|f| f.cover.clone()).unwrap_or_default();
        // these open another sheet on top; Back brings the previous one
        match &action {
            Action::ChoosePlaylist(song) => return self.choose_playlist(&song.clone()),
            Action::NamePlaylist(song) => return self.name_playlist(&song.clone()),
            Action::ChooseSleep => return self.choose_sleep(),
            Action::AskRemove { list, uid } => {
                let remove = Action::RemoveFromList { list: list.clone(), uid: uid.clone() };
                let options = vec![option(icon::CHECK, "Keep in the playlist", Action::Nothing), option(icon::REMOVE, "Remove", remove)];
                return self.sheets.push(Sheet::new(t("Remove this song from the playlist?"), &chosen.title, options));
            }
            _ => self.sheets.clear(),
        }
        match action {
            Action::Nothing | Action::ChoosePlaylist(_) | Action::NamePlaylist(_) | Action::ChooseSleep | Action::AskRemove { .. } => self.menu = None,
            Action::Play(context) | Action::Radio(context) => {
                self.play_card(context, None, false, chosen);
            }
            Action::Queued(uri) => self.send(PlayerCommand::AddToQueue(uri)),
            Action::QueueChange(change) => self.send(PlayerCommand::QueueChange(change)),
            Action::Open(card) => {
                self.in_mini = false;
                self.open_card(*card);
            }
            Action::SetSaved(uri) => {
                let yes = !self.saved(&uri);
                self.ask(Request::SetSaved(uri, yes));
            }
            Action::RemoveFromList { list, uid } => self.ask(Request::RemoveFromList(list, uid)),
            Action::CreatePlaylist { name, song } => self.ask(Request::CreatePlaylist(name, song)),
            Action::Avoid(uri, yes) => self.send(PlayerCommand::Avoid(uri, yes)),
            Action::LeaveJam => self.ask(Request::Jam(JamChange::Leave)),
            Action::AddToList { list, song } => self.ask(Request::AddToList(list, song)),
            Action::SleepIn(0) => {
                self.sleep_timer = None;
                self.notify("Timer off");
            }
            Action::SleepIn(minutes) => {
                self.sleep_timer = Some(SleepTimer::Until(Instant::now() + Duration::from_secs(minutes * 60)));
                self.notify("Timer set");
            }
            Action::SleepAtEnd => {
                self.sleep_timer = Some(SleepTimer::EndOfSong);
                self.notify("Timer set");
            }
            Action::Adjust(item, option) => self.fit_rows(item, option),
            Action::SignOut => {
                self.sleep_timer = None;
                self.forget_searches();
                self.playing = Default::default();
                self.go_to(Screen::Home);
                self.send(PlayerCommand::SignOut);
            }
            Action::CloseApp => self.close = true,
            Action::ShowDevices => self.show_devices(),
            Action::MoveTo(id) => {
                self.notify("Moving the music…");
                self.send(PlayerCommand::MoveTo(id));
            }
        }
    }

    /// "Like" or "Remove from Liked Songs": only known after Spotify answers, so the name is decided when drawing.
    fn option_name(&self, option: &Choice) -> String {
        let Action::SetSaved(uri) = &option.action else { return option.name.clone() };
        let name = match (uri.split(':').nth(1), self.saved(uri)) {
            (Some("track"), true) => "Remove from liked songs",
            (Some("track"), false) => "Like",
            (Some("artist"), true) => "Unfollow",
            (Some("artist"), false) => "Follow",
            (_, true) => "Remove from library",
            (_, false) => "Save to library",
        };
        t(name).into()
    }

    pub(super) fn draw_sheet(&mut self, c: &mut Stage) -> Result<()> {
        let open_amount = !self.sheets.is_empty();
        if self.sheet_open.fraction(if open_amount { 1.0 } else { 0.0 }, c.dt, 16.0) {
            self.set_pace(Pace::Lively);
        }
        let amount = self.sheet_open.0;
        if amount == 0.0 {
            return Ok(());
        }
        let theme = self.theme;
        c.p.cover_all(with_alpha(Color::RGB(0, 0, 0), 0.55 * amount))?;
        let x = c.p.width - (WIDTH as f32 * amount) as i32;
        let height = c.p.height;
        c.p.rounded(rect_of(x, 0, WIDTH + 60, height), 44, theme.surface)?;
        // closing: only the panel leaves, empty
        let Some(mut sheet) = self.sheets.pop() else { return Ok(()) };
        if sheet.devices {
            let new = Sheet::of_devices(&self.state.lock().unwrap());
            // focus follows the device, not its place in the list
            let spot = sheet.options.get(sheet.focus).filter(|o| o.action != Action::Nothing).and_then(|o| new.options.iter().position(|n| n.action == o.action));
            sheet.focus = spot.unwrap_or(new.focus);
            sheet.options = new.options;
        }
        self.hits = vec![(rect_of(0, 0, c.p.width, height), Hit::Outside), (rect_of(x, 0, WIDTH, height), Hit::Sheet(sheet.focus))];
        let (xt, room) = (x + 56, WIDTH - 56 - MARGIN_X);
        let mut y = MARGIN_Y + 10;
        if let Some(owner_name) = &sheet.cover {
            let shape = if owner_name.kind() == "artist" { Shape::Disc } else { Shape::Card };
            self.cover(c, &owner_name.cover, rect_of(xt, y, 112, 112), 112, shape, symbol_for(owner_name.kind()), 1.0)?;
            c.p.text(&sheet.title, xt + 136, y + 14, room - 136, 36, Weight::Bold, TEXT)?;
            c.p.text(&sheet.detail, xt + 136, y + 62, room - 136, 28, Weight::Normal, DIM_TEXT)?;
            y += 112 + 32;
        } else {
            for line in c.p.wrap(&sheet.title, 42, Weight::Bold, room) {
                c.p.text(&line, xt, y, room, 42, Weight::Bold, TEXT)?;
                y += 54;
            }
            for line in c.p.wrap(&sheet.detail, 28, Weight::Normal, room) {
                c.p.text(&line, xt, y + 4, room, 28, Weight::Normal, DIM_TEXT)?;
                y += 38;
            }
            y += 28;
        }
        let base = height - MARGIN_Y;
        let hit = scroll_to(sheet.scroll.0, sheet.focus, LINE, base - y, sheet.options.len());
        if sheet.scroll.go(hit, c.dt) {
            self.set_pace(Pace::Lively);
        }
        let before = c.p.clip_within(rect_of(x, y, WIDTH, base - y));
        for (i, option) in sheet.options.iter().enumerate() {
            let yl = y + i as i32 * LINE - sheet.scroll.0 as i32;
            if !(y - LINE..base).contains(&yl) {
                continue;
            }
            let area = rect_of(x + 32, yl, WIDTH - 32 - MARGIN_X + 24, LINE - 8);
            let lit = self.glow(c.dt, Hit::Sheet(i), i == sheet.focus);
            c.p.rounded(area, 24 + (16.0 * lit) as i32, with_alpha(theme.primary, lit))?;
            let color = mix(TEXT, theme.on_primary, lit);
            let symbol = if option.checked { icon::CHECK } else { option.icon };
            if option.cover.is_empty() {
                let color = if option.checked { mix(theme.primary, theme.on_primary, lit) } else { color };
                c.p.text_centered(symbol, rect_of(area.x + 14, yl, 64, LINE - 8), 38, Weight::Icon, color)?;
            } else {
                self.cover(c, &option.cover, rect_of(area.x + 14, yl + 10, 60, 60), 60, Shape::Card, symbol, 1.0)?;
            }
            let name = self.option_name(option);
            self.marquee(c, &name, area.x + 92, yl + 19, area.width() as i32 - 116, 32, Weight::Bold, color, i == sheet.focus)?;
            self.hits.push((area, Hit::Sheet(i)));
        }
        c.p.clip_to(before);
        // there are more options above or below
        if sheet.scroll.0 > 1.0 {
            c.p.fade(rect_of(x + 1, y, WIDTH, 60), theme.surface, true)?;
        }
        if sheet.options.len() as i32 * LINE - sheet.scroll.0 as i32 > base - y + 10 {
            c.p.fade(rect_of(x + 1, base - 80, WIDTH, 80), theme.surface, false)?;
        }
        self.sheets.push(sheet);
        Ok(())
    }
}
