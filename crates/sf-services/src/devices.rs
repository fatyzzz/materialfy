//! Spotify Connect (исполнитель «services-extra»): список устройств (/me/player/devices, свежесть 12 с) +
//! приёмники из локальной сети (zeroconf, которых ещё нет в аккаунте), перенос (PlayerHandle::transfer_*),
//! громкость устройства, активация приёмника (addUser → ждём появления ≤ 20 с → перенос), имя этого устройства.
//! Активное устройство и «идёт перенос» — из снимка плеера (он держит оптимистичное состояние и сам сообщает
//! «{имя} не ответил»). Логика перенесена из spotifast (src/ui/devices.rs).
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use md3_model::DeviceItem;
use sf_api::Operation;
use sf_player::engine::cast;
use sf_player::engine::zeroconf::{self, Receiver};
use sf_player::{PlayerEvent, PlayerHandle};
use tokio::runtime::Handle;
use tokio::sync::{broadcast, watch};
use mf_platform::{SettingKey, SettingsStore};

use crate::ServiceError;
use crate::auth::{AuthEvent, AuthService};
use crate::extra::connect::{self, SOURCE_ZEROCONF, ThisDevice};
use crate::lock;

/// Список устройств считается свежим (reference app.rs DEVICES_FRESH).
pub const DEVICES_FRESH: Duration = Duration::from_secs(12);
/// Поиск приёмников mDNS.
pub const DISCOVER_TIMEOUT: Duration = Duration::from_secs(3);
/// Ждём, пока активированный приёмник появится в Spotify Connect.
pub const RECEIVER_WAIT: Duration = Duration::from_secs(20);
/// Приёмник, не ответивший дольше, пропадает из списка (один короткий поиск может его и пропустить).
const RECEIVER_KEPT: Duration = Duration::from_secs(30);
const RECEIVER_POLL: Duration = Duration::from_secs(2);
/// Громкость при перетягивании уходит не чаще.
const VOLUME_DEBOUNCE: Duration = Duration::from_millis(150);
/// Показанная громкость держится до ответа списка.
const VOLUME_HOLD: Duration = Duration::from_millis(2500);
/// Имя, которым мы представляемся приёмнику при addUser.
const CLIENT_NAME: &str = "Materialfy";
const NEED_PLAYBACK: &str = "Turn on playback on this computer first — the receiver needs something to connect to";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DevicesSnapshot {
    /// активное первым, затем этот ПК, затем остальные; приёмники zeroconf — source = "zeroconf"
    pub devices: Arc<Vec<DeviceItem>>,
    pub active: Option<DeviceItem>,
    pub loading: bool,
    /// id устройства, на которое идёт перенос ("" — нет)
    pub transferring_to: String,
    pub error_text: String,
    /// id и имя Connect-устройства этого ПК (пусто, пока движок не готов)
    pub this_device_id: String,
    pub this_device_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevicesEvent {
    /// ошибки активации приёмника и т. п.; «{имя} не ответил» шлёт только плеер (PlayerEvent::Notice)
    Notice(String),
}

#[derive(Default)]
struct State {
    api: Vec<DeviceItem>,
    /// приёмник и когда он последний раз ответил
    receivers: Vec<(Receiver, Instant)>,
    fetched_at: Option<Instant>,
    api_in_flight: bool,
    discover_in_flight: bool,
    /// идёт фоновый повтор поиска (открытое меню) — без индикатора загрузки
    discover_quiet: bool,
    error_text: String,
    /// цель последнего transfer
    transfer_target: String,
    /// строка приёмника, который подключается
    activating: Option<String>,
    /// оптимистичная громкость: id → (проценты, когда)
    volumes: HashMap<String, (i32, Instant)>,
    volume_seq: HashMap<String, u64>,
    /// поколение входа: ответы до выхода не принимаются
    account_generation: u64,
}

impl State {
    /// Что запросить: (список аккаунта, поиск в сети). Свежесть списка на поиск не влияет: её продлевает каждый
    /// пуш кластера, и во время игры приёмники не искались бы вовсе.
    fn plan(&self) -> (bool, bool) {
        let fresh = self.fetched_at.is_some_and(|at| at.elapsed() < DEVICES_FRESH);
        (!fresh && !self.api_in_flight, !self.discover_in_flight)
    }

    fn receiver_found(&mut self, receiver: Receiver) {
        let id = connect::receiver_row_id(&receiver);
        let now = Instant::now();
        match self.receivers.iter_mut().find(|(r, _)| connect::receiver_row_id(r) == id) {
            Some(known) => *known = (receiver, now),
            None => self.receivers.push((receiver, now)),
        }
    }
}

pub struct DevicesService {
    rt: Handle,
    auth: Arc<AuthService>,
    player: PlayerHandle,
    settings: Arc<SettingsStore>,
    snapshot: watch::Sender<DevicesSnapshot>,
    events: broadcast::Sender<DevicesEvent>,
    state: Mutex<State>,
    me: Weak<DevicesService>,
}

impl DevicesService {
    pub fn new(rt: Handle, auth: Arc<AuthService>, player: PlayerHandle, settings: Arc<SettingsStore>) -> Arc<Self> {
        let service = Arc::new_cyclic(|me| Self {
            rt: rt.clone(),
            auth,
            player,
            settings,
            snapshot: watch::channel(DevicesSnapshot::default()).0,
            events: broadcast::channel(64).0,
            state: Mutex::new(State::default()),
            me: me.clone(),
        });
        rt.spawn(listen(Arc::downgrade(&service)));
        service
    }

    /// Запросить список (Web API + mDNS); вызывается при открытии меню и по refresh.
    pub fn refresh(&self) {
        if !self.auth.is_signed_in() {
            lock(&self.state).error_text = ServiceError::NotSignedIn.to_string();
            self.recompute();
            return;
        }
        let (fetch_api, discover, generation) = {
            let mut st = lock(&self.state);
            let (fetch_api, discover) = st.plan();
            st.api_in_flight |= fetch_api;
            st.discover_in_flight |= discover;
            st.discover_quiet = false;
            (fetch_api, discover, st.account_generation)
        };
        self.recompute();
        let Some(me) = self.me.upgrade() else { return };
        if fetch_api {
            let me = me.clone();
            self.rt.spawn(async move {
                let result = me.fetch_devices().await;
                {
                    let mut st = lock(&me.state);
                    if st.account_generation != generation {
                        return;
                    }
                    st.api_in_flight = false;
                    match result {
                        Ok(devices) => {
                            st.api = devices;
                            st.error_text.clear();
                            st.fetched_at = Some(Instant::now());
                        }
                        // прежний список остаётся, ошибка видна в меню
                        Err(e) => st.error_text = mf_i18n::tf("Couldn’t get the device list: {0}", &[&e]),
                    }
                }
                me.recompute();
            });
        }
        if discover {
            self.discover(generation);
        }
    }

    /// Повторить поиск приёмников, пока меню открыто: без индикатора и без запроса списка (его ведут пуши).
    pub fn rescan(&self) {
        if !self.auth.is_signed_in() {
            return;
        }
        let generation = {
            let mut st = lock(&self.state);
            if st.discover_in_flight {
                return;
            }
            st.discover_in_flight = true;
            st.discover_quiet = true;
            st.account_generation
        };
        self.discover(generation);
    }

    /// Поиск в локальной сети; каждый приёмник появляется в списке сразу, как ответил.
    fn discover(&self, generation: u64) {
        let Some(me) = self.me.upgrade() else { return };
        self.rt.spawn_blocking(move || {
            let result = zeroconf::discover(DISCOVER_TIMEOUT, |receiver| {
                {
                    let mut st = lock(&me.state);
                    if st.account_generation != generation {
                        return;
                    }
                    st.receiver_found(receiver);
                }
                me.recompute();
            });
            if let Err(e) = result {
                tracing::debug!("receiver discovery failed: {e:#}");
            }
            {
                let mut st = lock(&me.state);
                if st.account_generation != generation {
                    return;
                }
                st.discover_in_flight = false;
                st.receivers.retain(|(_, seen)| seen.elapsed() < RECEIVER_KEPT);
            }
            me.recompute();
        });
    }

    /// Перенести воспроизведение на устройство (id этого ПК → transfer_here).
    pub fn transfer(&self, device_id: String, play: bool) {
        let row = self.snapshot().devices.iter().find(|d| d.id == device_id).cloned();
        if let Some(row) = row.filter(|d| d.source == SOURCE_ZEROCONF) {
            self.activate_receiver(row.id);
            return;
        }
        {
            let mut st = lock(&self.state);
            st.transfer_target = device_id.clone();
            // после переноса флаги is_active в кэше Web API устарели
            st.fetched_at = None;
        }
        if self.player.this_device_id().as_deref() == Some(device_id.as_str()) {
            self.player.transfer_here(play);
        } else {
            self.player.transfer_to(device_id, play);
        }
        self.recompute();
    }

    pub fn transfer_here(&self) {
        let Some(id) = self.player.this_device_id() else {
            self.player.transfer_here(true);
            return;
        };
        self.transfer(id, true);
    }

    /// Громкость устройства 0..100 (с задержкой 150 мс при перетягивании).
    pub fn set_volume(&self, device_id: String, percent: u8) {
        let percent = percent.min(100);
        let active = self.player.snapshot().device.map(|d| d.id).unwrap_or_default();
        let this = self.player.this_device_id().unwrap_or_default();
        let seq = {
            let mut st = lock(&self.state);
            st.volumes.insert(device_id.clone(), (i32::from(percent), Instant::now()));
            let seq = st.volume_seq.entry(device_id.clone()).or_default();
            *seq += 1;
            *seq
        };
        self.recompute();
        // играющее устройство и этот ПК — через плеер: он держит показанную громкость сам
        if device_id == active || device_id == this {
            self.player.set_volume(f64::from(percent) / 100.0);
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        self.rt.spawn(async move {
            tokio::time::sleep(VOLUME_DEBOUNCE).await;
            if lock(&me.state).volume_seq.get(&device_id) != Some(&seq) {
                return;
            }
            // сначала через сессию (connect-state), Web API — только если её нет или она отказала
            let connect = me.player.connect_volume(&device_id, percent).await;
            if let Some(Err(e)) = &connect {
                tracing::debug!("volume via session failed ({e}); trying Web API");
            }
            let result = match connect {
                Some(Ok(())) => Ok(()),
                _ => async {
                    let client = me.auth.api().client_for(Operation::Playback).await?;
                    client.set_volume(percent, Some(device_id.as_str())).await
                }
                .await
                .map_err(ServiceError::from),
            };
            if let Err(e) = result {
                let name = me.snapshot().devices.iter().find(|d| d.id == device_id).map(|d| d.name.clone()).unwrap_or_default();
                {
                    let mut st = lock(&me.state);
                    if st.volume_seq.get(&device_id) == Some(&seq) {
                        st.volumes.remove(&device_id);
                    }
                }
                me.recompute();
                me.notice(mf_i18n::tf("Couldn’t change the volume of “{0}”: {1}", &[&name, &e]));
            }
        });
    }

    /// Подключить приёмник из локальной сети по id строки (zeroconf addUser или Cast), затем перенести.
    pub fn activate_receiver(&self, id: String) {
        let receiver = lock(&self.state).receivers.iter().map(|(r, _)| r).find(|r| connect::receiver_row_id(r) == id).cloned();
        let Some(receiver) = receiver else {
            let name = self.snapshot().devices.iter().find(|d| d.id == id).map(|d| d.name.clone()).unwrap_or(id);
            self.notice(mf_i18n::tf("“{0}” is no longer visible on the network", &[&name]));
            return;
        };
        let Some(session) = self.player.session() else {
            self.notice(mf_i18n::t(NEED_PLAYBACK));
            return;
        };
        let credentials = zeroconf::Credentials {
            username: session.username(),
            // AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS: переиспользуемые креды сессии
            auth_type: 1,
            auth_data: session.auth_data(),
        };
        if credentials.username.is_empty() || credentials.auth_data.is_empty() {
            self.notice(mf_i18n::t(NEED_PLAYBACK));
            return;
        }
        let row = connect::receiver_row_id(&receiver);
        let generation = {
            let mut st = lock(&self.state);
            if st.activating.is_some() {
                return;
            }
            st.activating = Some(row);
            st.account_generation
        };
        self.recompute();
        let Some(me) = self.me.upgrade() else { return };
        self.rt.spawn(async move {
            let result = me.activate(receiver.clone(), session, credentials, generation).await;
            {
                let mut st = lock(&me.state);
                if st.account_generation != generation {
                    return;
                }
                st.activating = None;
            }
            match result {
                Ok(device_id) => {
                    lock(&me.state).transfer_target = device_id.clone();
                    me.player.transfer_to(device_id, true);
                }
                Err(text) => me.notice(text),
            }
            me.recompute();
        });
    }

    /// Имя этого устройства по умолчанию: «Materialfy · <имя ПК>».
    /// HOSTNAME в Linux обычно не экспортируется — тогда имя берём у ядра.
    pub fn default_device_name() -> String {
        let host = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .or_else(|_| std::fs::read_to_string("/proc/sys/kernel/hostname"))
            .unwrap_or_default();
        let host = host.trim();
        if host.is_empty() { "Materialfy".to_owned() } else { format!("Materialfy · {host}") }
    }

    pub fn snapshot(&self) -> DevicesSnapshot {
        self.snapshot.borrow().clone()
    }

    pub fn watch(&self) -> watch::Receiver<DevicesSnapshot> {
        self.snapshot.subscribe()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DevicesEvent> {
        self.events.subscribe()
    }

    // --- внутреннее ----------------------------------------------------------------------------

    fn notice(&self, text: String) {
        let _ = self.events.send(DevicesEvent::Notice(text));
    }

    fn device_name(&self) -> String {
        let name = self.settings.get_str(SettingKey::DeviceName);
        if name.trim().is_empty() { Self::default_device_name() } else { name }
    }

    /// Список из кластера connect-state сессии; Web API — только без движка или при отказе сессии.
    async fn fetch_devices(&self) -> Result<Vec<DeviceItem>, ServiceError> {
        let this = self.player.this_device_id();
        let devices = match self.player.connect_devices().await {
            Some(devices) => devices,
            None => self.auth.api().client_for(Operation::Playback).await?.devices().await?,
        };
        Ok(devices.iter().map(|d| sf_api::map::device_item(d, this.as_deref())).collect())
    }

    /// Кластер изменился (пуш сессии): перечитать список из него — без сети, пока кластер свежий.
    fn refresh_connect(&self) {
        let generation = lock(&self.state).account_generation;
        let Some(me) = self.me.upgrade() else { return };
        self.rt.spawn(async move {
            let Some(devices) = me.player.connect_devices().await else { return };
            let this = me.player.this_device_id();
            {
                let mut st = lock(&me.state);
                if st.account_generation != generation {
                    return;
                }
                st.api = devices.iter().map(|d| sf_api::map::device_item(d, this.as_deref())).collect();
                st.error_text.clear();
                st.fetched_at = Some(Instant::now());
            }
            me.recompute();
        });
    }

    /// addUser на приёмнике, затем ждём, пока Spotify покажет его в списке устройств; Ok — id устройства.
    async fn activate(
        &self,
        receiver: Receiver,
        session: sf_player::Session,
        credentials: zeroconf::Credentials,
        generation: u64,
    ) -> Result<String, String> {
        let name = receiver.name.clone();
        let our_name = CLIENT_NAME.to_owned();
        let handed = tokio::task::spawn_blocking({
            let receiver = receiver.clone();
            let rt = self.rt.clone();
            move || -> Result<String, String> {
                if receiver.cast {
                    return cast::start(receiver.address, receiver.port, &receiver.name, |client, device| {
                        rt.block_on(cast::device_token(&session, client, device))
                    })
                    .map(|()| cast::device_id(&receiver.name))
                    .map_err(|e| format!("{e:#}"));
                }
                // адреса приёмников — локальная сеть: мимо прокси
                let http = reqwest::blocking::Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(8))
                    .build()
                    .map_err(|e| e.to_string())?;
                let info = zeroconf::get_info(&http, &receiver).map_err(|e| format!("{e:#}"))?;
                zeroconf::add_user(&http, &receiver, &info, &credentials, &our_name).map_err(|e| format!("{e:#}"))?;
                Ok(info.device_id)
            }
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r)
        .map_err(|e| mf_i18n::tf("Couldn’t connect “{0}”: {1}", &[&name, &e]))?;
        let wanted_id = receiver.device_id.clone().filter(|id| !id.is_empty()).or_else(|| {
            (!handed.is_empty()).then_some(handed)
        });
        let deadline = Instant::now() + RECEIVER_WAIT;
        loop {
            if lock(&self.state).account_generation != generation {
                return Err(String::new());
            }
            if let Ok(devices) = self.fetch_devices().await {
                let found = devices
                    .iter()
                    .find(|d| match wanted_id.as_deref() {
                        Some(id) => d.id == id,
                        None => d.name == name,
                    })
                    .map(|d| d.id.clone());
                {
                    let mut st = lock(&self.state);
                    st.api = devices;
                    st.fetched_at = Some(Instant::now());
                }
                self.recompute();
                if let Some(id) = found.filter(|id| !id.is_empty()) {
                    return Ok(id);
                }
            }
            if Instant::now() >= deadline {
                return Err(mf_i18n::tf("“{0}” didn’t show up in Spotify Connect — try again", &[&name]));
            }
            tokio::time::sleep(RECEIVER_POLL).await;
        }
    }

    /// Снимок из кэша списка + снимка плеера (активное устройство, перенос, громкость этого ПК).
    fn recompute(&self) {
        let p = self.player.snapshot();
        let this_id = self.player.this_device_id().unwrap_or_default();
        let this_name = if this_id.is_empty() { String::new() } else { self.device_name() };
        let mut st = lock(&self.state);
        st.volumes.retain(|_, (_, at)| at.elapsed() < VOLUME_HOLD);
        let active_id = match &p.device {
            Some(d) => d.id.clone(),
            None if p.is_local && p.has_track() => this_id.clone(),
            None => String::new(),
        };
        let this = (!this_id.is_empty()).then(|| ThisDevice {
            id: this_id.clone(),
            name: this_name.clone(),
            volume: if p.is_local { (p.volume * 100.0).round() as i32 } else { -1 },
        });
        let receivers: Vec<Receiver> = st.receivers.iter().map(|(r, _)| r.clone()).collect();
        let mut devices = connect::merge(&st.api, &receivers, this.as_ref(), &active_id);
        for d in &mut devices {
            if d.is_this_computer && p.is_local {
                d.volume = (p.volume * 100.0).round() as i32;
            }
            if let Some((volume, _)) = st.volumes.get(&d.id) {
                d.volume = *volume;
            }
        }
        let active = devices.iter().find(|d| d.is_active).cloned().or_else(|| p.device.clone());
        let transferring_to = match &st.activating {
            Some(row) => row.clone(),
            None if p.transferring => st.transfer_target.clone(),
            None => String::new(),
        };
        let next = DevicesSnapshot {
            devices: Arc::new(devices),
            active,
            loading: st.api_in_flight || (st.discover_in_flight && !st.discover_quiet),
            transferring_to,
            error_text: st.error_text.clone(),
            this_device_id: this_id,
            this_device_name: this_name,
        };
        drop(st);
        self.snapshot.send_if_modified(|s| {
            if *s == next {
                return false;
            }
            *s = next;
            true
        });
    }

    fn reset(&self) {
        {
            let mut st = lock(&self.state);
            let generation = st.account_generation + 1;
            *st = State { account_generation: generation, ..State::default() };
        }
        self.recompute();
    }
}

/// Плеер (активное устройство, перенос, громкость), вход и имя устройства → снимок.
async fn listen(weak: Weak<DevicesService>) {
    let Some(me) = weak.upgrade() else { return };
    let mut player = me.player.subscribe().events;
    let mut auth = me.auth.subscribe();
    let mut settings = me.settings.subscribe();
    let mut connect = me.player.connect_changes();
    me.recompute();
    drop(me);
    loop {
        tokio::select! {
            changed = connect.changed() => {
                if changed.is_err() {
                    break;
                }
                let Some(me) = weak.upgrade() else { break };
                me.refresh_connect();
            },
            event = player.recv() => match event {
                Ok(PlayerEvent::DeviceChanged | PlayerEvent::LocalChanged | PlayerEvent::VolumeChanged | PlayerEvent::TrackChanged)
                | Err(broadcast::error::RecvError::Lagged(_)) => {
                    let Some(me) = weak.upgrade() else { break };
                    me.recompute();
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            event = auth.recv() => {
                let Some(me) = weak.upgrade() else { break };
                match event {
                    Ok(AuthEvent::SignedOut) => me.reset(),
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => me.recompute(),
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            },
            key = settings.recv() => match key {
                Ok(SettingKey::DeviceName) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    let Some(me) = weak.upgrade() else { break };
                    me.recompute();
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receiver(name: &str, id: &str) -> Receiver {
        Receiver {
            name: name.into(),
            device_id: Some(id.into()),
            address: std::net::Ipv4Addr::LOCALHOST.into(),
            port: 80,
            path: "/".into(),
            kind: "tv".into(),
            cast: false,
        }
    }

    #[test]
    fn a_fresh_account_list_does_not_skip_the_network_search() {
        let mut st = State { fetched_at: Some(Instant::now()), ..State::default() };
        assert_eq!(st.plan(), (false, true));
        st.discover_in_flight = true;
        assert_eq!(st.plan(), (false, false));
        assert_eq!(State::default().plan(), (true, true));
    }

    #[test]
    fn a_receiver_that_answers_again_updates_its_row() {
        let mut st = State::default();
        st.receiver_found(receiver("Sala", "one"));
        st.receiver_found(receiver("Quarto", "two"));
        st.receiver_found(receiver("Sala nova", "one"));
        let names: Vec<_> = st.receivers.iter().map(|(r, _)| r.name.as_str()).collect();
        assert_eq!(names, ["Sala nova", "Quarto"]);
    }
}
