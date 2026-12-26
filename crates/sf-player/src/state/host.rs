//! Хозяин локального движка: подключение (librespot или Spotify Soloist + скрытый observer-сеанс),
//! перезапуск с подхватом воспроизведения, восстановление после обрыва сессии, остановка.
//! Сообщает актору о состоянии через Msg::Local.
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use sf_api::PlayRequest;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};

use super::actor::{Command, LocalMsg, Msg};
use super::backend::{EngineLink, LocalEngine};
use super::connect::ConnectBackend;
use super::core::FetchedQueue;
use crate::engine::soloist::{BoxFuture, ConnectBridge, SoloistConfig, SoloistEngine, SoloistState};
use crate::engine::{Engine, EngineConfig, EngineEvent, LoadSpec, Notify, PlaybackResume};
use crate::{Credentials, EngineStarted};

/// Сколько обрывов сессии подряд терпим за десять минут.
const RECONNECT_LIMIT: usize = 5;
const RECONNECT_WINDOW: Duration = Duration::from_secs(600);
/// На телефоне сессия обрывается, когда Wi-Fi сменился на мобильную сеть или экран спал; первое
/// переподключение тогда падает, потому что сети ещё нет, и без повторов музыка молчала до ручного включения.
const RECONNECT_RETRY_WAITS: [Duration; 6] = [
    Duration::from_secs(3),
    Duration::from_secs(8),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
];

/// Английский ключ перевода; наружу — `mf_i18n::t(PREMIUM_REQUIRED)` (в обоих языках есть «Premium»: по нему
/// sf-services узнаёт отказ).
pub(crate) const PREMIUM_REQUIRED: &str = "Spotify Premium required";

pub(crate) struct Slot {
    /// Full librespot player OR hidden observer session (for library/playlists/lyrics/Connect).
    pub engine: Option<Arc<EngineLink>>,
    /// Managed Spotify Soloist child process when Soloist is the active local backend.
    pub soloist: Option<Arc<SoloistEngine>>,
    pub config: EngineConfig,
    pub credentials: Option<Credentials>,
}

impl Slot {
    fn shutdown(&self) {
        if let Some(soloist) = &self.soloist {
            soloist.shutdown();
        }
        if let Some(engine) = &self.engine {
            engine.engine.shutdown();
        }
    }
}

pub(crate) struct EngineHost {
    slot: Mutex<Option<Slot>>,
    /// Most recently shut down Soloist process so a restart/reconnect waits for it to release `.lock`.
    prev_soloist: Mutex<Option<Arc<SoloistEngine>>>,
    tx: mpsc::UnboundedSender<Msg>,
    connect_backend: Mutex<Option<Weak<ConnectBackend>>>,
    soloist_status: watch::Sender<SoloistState>,
    reconnects: Mutex<Vec<Instant>>,
    /// поколение подключения: устаревший connect не занимает слот
    generation: Mutex<u64>,
}

impl EngineHost {
    pub fn new(tx: mpsc::UnboundedSender<Msg>) -> Self {
        Self {
            slot: Mutex::new(None),
            prev_soloist: Mutex::new(None),
            tx,
            connect_backend: Mutex::new(None),
            soloist_status: watch::channel(SoloistState::Stopped).0,
            reconnects: Mutex::new(Vec::new()),
            generation: Mutex::new(0),
        }
    }

    pub fn set_connect_backend(&self, backend: &Arc<ConnectBackend>) {
        if let Ok(mut guard) = self.connect_backend.lock() {
            *guard = Some(Arc::downgrade(backend));
        }
    }

    fn connect_backend(&self) -> Option<Arc<ConnectBackend>> {
        self.connect_backend.lock().ok()?.as_ref()?.upgrade()
    }

    pub fn engine(&self) -> Option<Arc<EngineLink>> {
        self.slot.lock().ok()?.as_ref()?.engine.clone()
    }

    pub fn soloist(&self) -> Option<Arc<SoloistEngine>> {
        self.slot.lock().ok()?.as_ref()?.soloist.clone()
    }

    pub fn soloist_queue(&self) -> Option<watch::Receiver<Option<FetchedQueue>>> {
        self.soloist().map(|s| s.queue())
    }

    pub fn soloist_status(&self) -> watch::Receiver<SoloistState> {
        self.soloist_status.subscribe()
    }

    pub fn is_soloist(&self) -> bool {
        self.soloist().is_some()
    }

    /// Connect device id of this computer (Soloist once paired/ready, else librespot).
    pub fn this_device_id(&self) -> Option<String> {
        let guard = self.slot.lock().ok()?;
        let slot = guard.as_ref()?;
        if let Some(soloist) = &slot.soloist {
            return matches!(*soloist.status().borrow(), SoloistState::Ready { .. })
                .then(|| soloist.device_id());
        }
        slot.engine
            .as_ref()
            .filter(|e| !e.engine.is_observer())
            .map(|e| e.engine.device_id().to_owned())
    }

    fn take(&self) -> Option<Slot> {
        let taken = self.slot.lock().ok()?.take();
        if let Some(soloist) = taken.as_ref().and_then(|s| s.soloist.clone())
            && let Ok(mut prev) = self.prev_soloist.lock()
        {
            *prev = Some(soloist);
        }
        taken
    }

    async fn wait_prev_soloist(&self) {
        let prev = self.prev_soloist.lock().ok().and_then(|mut g| g.take());
        if let Some(soloist) = prev {
            soloist.shutdown();
            soloist.wait_stopped().await;
        }
    }

    fn next_generation(&self) -> u64 {
        let mut generation = self.generation.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *generation += 1;
        *generation
    }

    fn current_generation(&self) -> u64 {
        *self.generation.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_soloist_status(&self, state: SoloistState) {
        let _ = self.soloist_status.send(state);
    }

    /// Подключить движок; предыдущий останавливается.
    /// When `config.soloist` is `Some`, starts librespot in hidden observer mode (if `credentials`
    /// are provided) and launches Spotify Soloist as the local audio player.
    pub async fn connect(
        self: &Arc<Self>,
        credentials: Option<Credentials>,
        config: EngineConfig,
        resume: Option<PlaybackResume>,
    ) -> Result<EngineStarted, String> {
        if config.soloist.is_some() {
            return self.connect_with_soloist(credentials, config).await;
        }
        if config.observer_only {
            let credentials = credentials.ok_or_else(|| mf_i18n::t("Sign in to your account"))?;
            return self.connect_observer_only(credentials, config).await;
        }
        let credentials = credentials.ok_or_else(|| mf_i18n::t("Sign in to your account"))?;
        self.connect_librespot(credentials, config, resume).await
    }

    async fn connect_observer_only(
        self: &Arc<Self>,
        credentials: Credentials,
        config: EngineConfig,
    ) -> Result<EngineStarted, String> {
        let generation = self.next_generation();
        if let Some(old) = self.take() {
            old.shutdown();
        }
        self.wait_prev_soloist().await;
        self.set_soloist_status(SoloistState::Stopped);
        let _ = self.tx.send(Msg::Local(LocalMsg::Connecting));
        let result = async {
            let cache = config.open_cache().map_err(|error| format!("{error:#}"))?;
            Engine::connect_observer(&config, config.proxy.librespot_url(), credentials.clone(), cache)
                .await
                .map_err(|error| format!("{error:#}"))
        }
        .await;
        let engine = match result {
            Ok(engine) => engine,
            Err(error) => {
                let text = if error.to_lowercase().contains("premium") { mf_i18n::t(PREMIUM_REQUIRED) } else { error };
                tracing::warn!("observer session didn't start: {text}");
                if generation == self.current_generation() {
                    let _ = self.tx.send(Msg::Local(LocalMsg::Failed(text.clone())));
                }
                return Err(text);
            }
        };
        if generation != self.current_generation() {
            engine.shutdown();
            return Err(mf_i18n::t("Playback setup cancelled"));
        }
        let device_id = engine.device_id().to_owned();
        let reusable = engine.credentials();
        let link = Arc::new(EngineLink { engine, tap: config.tap.clone() });
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some(Slot {
                engine: Some(link),
                soloist: None,
                config,
                credentials: Some(reusable.clone().unwrap_or(credentials)),
            });
        }
        // Local audio playback isn't active until Soloist is installed & configured.
        let _ = self.tx.send(Msg::Local(LocalMsg::Unavailable));
        Ok(EngineStarted { device_id, reusable })
    }

    async fn connect_librespot(
        self: &Arc<Self>,
        credentials: Credentials,
        config: EngineConfig,
        resume: Option<PlaybackResume>,
    ) -> Result<EngineStarted, String> {
        let generation = self.next_generation();
        if let Some(old) = self.take() {
            old.shutdown();
        }
        self.wait_prev_soloist().await;
        self.set_soloist_status(SoloistState::Stopped);
        let _ = self.tx.send(Msg::Local(LocalMsg::Connecting));
        let notify: Notify = {
            let tx = self.tx.clone();
            Arc::new(move |event: EngineEvent| {
                let _ = tx.send(Msg::Engine(Box::new(event)));
            })
        };
        let result = async {
            let cache = config.open_cache().map_err(|error| format!("{error:#}"))?;
            Engine::connect(&config, config.proxy.librespot_url(), credentials.clone(), cache, notify)
                .await
                .map_err(|error| format!("{error:#}"))
        }
        .await;
        let engine = match result {
            Ok(engine) => engine,
            Err(error) => {
                // ошибки движка уже переведены (friendly_connect_error), а «Premium» есть в обоих языках
                let text = if error.to_lowercase().contains("premium") { mf_i18n::t(PREMIUM_REQUIRED) } else { error };
                tracing::warn!("local playback didn't start: {text}");
                if generation == self.current_generation() {
                    let _ = self.tx.send(Msg::Local(LocalMsg::Failed(text.clone())));
                }
                return Err(text);
            }
        };
        if generation != self.current_generation() {
            engine.shutdown();
            return Err(mf_i18n::t("Playback setup cancelled"));
        }
        let device_id = engine.device_id().to_owned();
        let reusable = engine.credentials();
        let link = Arc::new(EngineLink { engine, tap: config.tap.clone() });
        if let Some(resume) = resume {
            resume_playback(link.clone(), resume);
        }
        let ready = LocalMsg::Ready {
            engine: link.clone() as Arc<dyn LocalEngine>,
            device_id: device_id.clone(),
            name: config.device_name.clone(),
            bitrate: config.bitrate_kbps,
            autoplay: config.autoplay,
            queue_editable: true,
            is_soloist: false,
        };
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some(Slot {
                engine: Some(link),
                soloist: None,
                config,
                credentials: Some(reusable.clone().unwrap_or(credentials)),
            });
        }
        let _ = self.tx.send(Msg::Local(ready));
        Ok(EngineStarted { device_id, reusable })
    }

    async fn connect_with_soloist(
        self: &Arc<Self>,
        credentials: Option<Credentials>,
        config: EngineConfig,
    ) -> Result<EngineStarted, String> {
        let generation = self.next_generation();
        if let Some(old) = self.take() {
            old.shutdown();
        }
        self.wait_prev_soloist().await;
        let _ = self.tx.send(Msg::Local(LocalMsg::Connecting));
        self.set_soloist_status(SoloistState::Starting);

        // 1. Connect hidden librespot observer session (if credentials are available) so library,
        //    playlists, metadata, lyrics, and Spotify Connect cluster commands work without Web API quotas.
        let mut observer_link: Option<Arc<EngineLink>> = None;
        let mut reusable: Option<Credentials> = None;
        if let Some(creds) = credentials.clone() {
            let observer_res = async {
                let cache = config.open_cache().map_err(|error| format!("{error:#}"))?;
                Engine::connect_observer(&config, config.proxy.librespot_url(), creds, cache)
                    .await
                    .map_err(|error| format!("{error:#}"))
            }
            .await;
            match observer_res {
                Ok(engine) => {
                    reusable = engine.credentials();
                    observer_link = Some(Arc::new(EngineLink { engine, tap: config.tap.clone() }));
                }
                Err(error) => {
                    let text = if error.to_lowercase().contains("premium") {
                        mf_i18n::t(PREMIUM_REQUIRED)
                    } else {
                        error
                    };
                    tracing::warn!("observer session didn't start: {text}");
                    if generation == self.current_generation() {
                        self.set_soloist_status(SoloistState::Failed(text.clone()));
                        let _ = self.tx.send(Msg::Local(LocalMsg::Failed(text.clone())));
                    }
                    return Err(text);
                }
            }
        }
        if generation != self.current_generation() {
            if let Some(obs) = observer_link {
                obs.engine.shutdown();
            }
            return Err(mf_i18n::t("Playback setup cancelled"));
        }

        // Store the observer session first so ConnectBridge can use it during Soloist startup & pairing.
        let soloist_cfg = config.soloist.clone().expect("checked above");
        let saved_creds = reusable.clone().or(credentials);
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some(Slot {
                engine: observer_link.clone(),
                soloist: None,
                config: config.clone(),
                credentials: saved_creds.clone(),
            });
        }

        // 2. Start Spotify Soloist child process + WebSocket client.
        let notify: Notify = {
            let tx = self.tx.clone();
            Arc::new(move |event: EngineEvent| {
                let _ = tx.send(Msg::Engine(Box::new(event)));
            })
        };
        let bridge: Arc<dyn ConnectBridge> = Arc::new(HostConnectBridge {
            host: Arc::downgrade(self),
            tx: self.tx.clone(),
        });
        let soloist = match SoloistEngine::start(soloist_cfg, notify, bridge).await {
            Ok(soloist) => soloist,
            Err(error) => {
                tracing::warn!("Spotify Soloist didn't start: {error}");
                if generation == self.current_generation() {
                    let state = if error.to_lowercase().contains("expired") {
                        SoloistState::Expired
                    } else {
                        SoloistState::Failed(error.clone())
                    };
                    self.set_soloist_status(state);
                    // Keep the observer session alive so library/playlists/remote still work!
                    let _ = self.tx.send(Msg::Local(LocalMsg::Unavailable));
                }
                let fallback_id = observer_link
                    .as_ref()
                    .map(|e| e.engine.device_id().to_owned())
                    .unwrap_or_default();
                if observer_link.is_some() {
                    return Ok(EngineStarted { device_id: fallback_id, reusable });
                }
                return Err(error);
            }
        };

        if generation != self.current_generation() {
            soloist.shutdown();
            return Err(mf_i18n::t("Playback setup cancelled"));
        }

        let device_id = soloist.device_id();
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some(Slot {
                engine: observer_link,
                soloist: Some(soloist.clone()),
                config: config.clone(),
                credentials: saved_creds,
            });
        }

        // Watch Soloist's auth/lifecycle status: announce Ready to the player actor once paired,
        // or keep LocalPlayback::Unavailable while awaiting initial Spotify Connect pairing.
        let host = Arc::clone(self);
        let tx = self.tx.clone();
        let name = config.device_name.clone();
        let bitrate = config.bitrate_kbps;
        let autoplay = config.autoplay;
        let mut status_rx = soloist.status();
        tokio::spawn(async move {
            let mut announced_ready = false;
            loop {
                if host.current_generation() != generation {
                    return;
                }
                let st = status_rx.borrow_and_update().clone();
                host.set_soloist_status(st.clone());
                match st {
                    SoloistState::Ready { device_id, .. } => {
                        if !announced_ready {
                            announced_ready = true;
                            let _ = tx.send(Msg::Local(LocalMsg::Ready {
                                engine: soloist.clone() as Arc<dyn LocalEngine>,
                                device_id,
                                name: name.clone(),
                                bitrate,
                                autoplay,
                                queue_editable: false,
                                is_soloist: true,
                            }));
                        } else {
                            let _ = tx.send(Msg::Local(LocalMsg::DeviceId(device_id)));
                        }
                    }
                    SoloistState::AwaitingPairing { .. } => {
                        announced_ready = false;
                        // Library/remote don't stall waiting for local engine while user pairs Soloist.
                        let _ = tx.send(Msg::Local(LocalMsg::Unavailable));
                    }
                    SoloistState::Expired => {
                        announced_ready = false;
                        let _ = tx.send(Msg::Local(LocalMsg::Failed(mf_i18n::t(
                            "This Spotify Soloist build has expired. Download the latest build to continue",
                        ))));
                    }
                    SoloistState::Failed(text) => {
                        announced_ready = false;
                        let _ = tx.send(Msg::Local(LocalMsg::Failed(text)));
                    }
                    SoloistState::Starting | SoloistState::Stopped | SoloistState::NotInstalled | SoloistState::Downloading | SoloistState::NeedsApiKey => {}
                }
                if status_rx.changed().await.is_err() {
                    return;
                }
            }
        });

        Ok(EngineStarted { device_id, reusable })
    }

    /// Start or restart only the Soloist process while keeping an existing observer session (if any).
    pub async fn start_soloist_with_existing_session(
        self: &Arc<Self>,
        mut config: EngineConfig,
        soloist: SoloistConfig,
    ) -> Result<EngineStarted, String> {
        let creds = self.slot.lock().ok().and_then(|s| s.as_ref().and_then(|slot| slot.credentials.clone()));
        config.soloist = Some(soloist);
        self.connect_with_soloist(creds, config).await
    }

    /// Перезапуск с новыми настройками (или прежними) и подхватом трека и позиции.
    /// `load` — что загрузить в новый движок вместо одного трека (контекст, список, режимы — из ядра);
    /// оборвавшаяся сессия librespot всё равно восстанавливается своим снимком.
    pub fn restart(self: &Arc<Self>, rt: &Handle, config: Option<EngineConfig>, volume: u16, load: Option<LoadSpec>) {
        self.restart_with_retries(rt, config, volume, load, &[]);
    }

    /// `retry_waits`: паузы между повторными попытками, если подключение не удалось (сети в этот момент нет).
    fn restart_with_retries(
        self: &Arc<Self>,
        rt: &Handle,
        config: Option<EngineConfig>,
        volume: u16,
        load: Option<LoadSpec>,
        retry_waits: &'static [Duration],
    ) {
        let Some(old) = self.take() else {
            return;
        };
        let resume = old.engine.as_ref().and_then(|e| match e.engine.resume_point() {
            Some(PlaybackResume::Session(snapshot)) => Some(PlaybackResume::Session(snapshot)),
            other => load.clone().map(PlaybackResume::Track).or(other),
        });
        old.shutdown();
        let mut config = config.unwrap_or(old.config);
        // новый движок звучит на той же громкости, что и прежний
        config.initial_volume = volume;
        if let Some(s) = config.soloist.as_mut() {
            s.initial_volume = volume;
        }
        let host = self.clone();
        let credentials = old.credentials;
        rt.spawn(async move {
            let mut waits = retry_waits.iter();
            loop {
                let ours = host.current_generation() + 1;
                let Err(error) = host.connect(credentials.clone(), config.clone(), resume.clone()).await else {
                    return;
                };
                // отказ по подписке не лечится повтором; чужой connect/disconnect уже занял поколение
                let Some(wait) = waits.next().filter(|_| !error.to_lowercase().contains("premium")) else {
                    return;
                };
                if host.current_generation() != ours {
                    return;
                }
                tokio::time::sleep(*wait).await;
                if host.current_generation() != ours {
                    return;
                }
            }
        });
    }

    /// Сессия librespot или процесс Soloist оборвался сам — переподключиться (не чаще RECONNECT_LIMIT за 10 минут).
    pub fn reconnect(self: &Arc<Self>, rt: &Handle, volume: u16) {
        // Don't spin-loop on an expired 90-day Soloist binary. Check both the host mirror
        // and the live Soloist engine status to avoid racing the watcher task.
        let expired = matches!(*self.soloist_status.borrow(), SoloistState::Expired)
            || self
                .soloist()
                .is_some_and(|s| matches!(*s.status().borrow(), SoloistState::Expired));
        if expired {
            self.set_soloist_status(SoloistState::Expired);
            return;
        }
        let exhausted = {
            let mut reconnects = self.reconnects.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let now = Instant::now();
            reconnects.retain(|at| now.duration_since(*at) < RECONNECT_WINDOW);
            reconnects.push(now);
            reconnects.len() > RECONNECT_LIMIT
        };
        if exhausted {
            if let Some(old) = self.take() {
                old.shutdown();
            }
            let _ = self.tx.send(Msg::Local(LocalMsg::Failed(
                mf_i18n::t("Local playback keeps dropping. Turn it on again in Settings"),
            )));
            return;
        }
        tracing::info!("local playback session ended; reconnecting");
        self.restart_with_retries(rt, None, volume, None, &RECONNECT_RETRY_WAITS);
    }

    pub fn disconnect(&self) {
        self.next_generation();
        if let Some(old) = self.take() {
            old.shutdown();
        }
        self.set_soloist_status(SoloistState::Stopped);
        let _ = self.tx.send(Msg::Local(LocalMsg::Unavailable));
    }

    /// Выход: остановить без сообщений актору.
    pub fn shutdown(&self) {
        self.next_generation();
        if let Some(old) = self.take() {
            old.shutdown();
        }
        self.set_soloist_status(SoloistState::Stopped);
    }
}

struct HostConnectBridge {
    host: Weak<EngineHost>,
    tx: mpsc::UnboundedSender<Msg>,
}

impl ConnectBridge for HostConnectBridge {
    fn resolve_device_id(&self, raw_id: String, device_name: String) -> BoxFuture<Option<String>> {
        let backend = self.host.upgrade().and_then(|h| h.connect_backend());
        Box::pin(async move {
            let backend = backend?;
            backend.resolve_device_id(&raw_id, &device_name).await
        })
    }

    fn play_on_device(&self, device_id: String, request: PlayRequest, shuffle: bool) -> BoxFuture<Result<(), String>> {
        let backend = self.host.upgrade().and_then(|h| h.connect_backend());
        Box::pin(async move {
            let backend = backend.ok_or_else(|| "connect backend unavailable".to_owned())?;
            backend.play_on_device(&device_id, &request, shuffle).await
        })
    }

    fn transfer_to_device(&self, device_id: String, play: bool) -> BoxFuture<Result<(), String>> {
        let backend = self.host.upgrade().and_then(|h| h.connect_backend());
        Box::pin(async move {
            let backend = backend.ok_or_else(|| "connect backend unavailable".to_owned())?;
            backend.transfer_to_device(&device_id, play).await
        })
    }

    fn on_device_id(&self, device_id: String) {
        let _ = self.tx.send(Msg::Local(LocalMsg::DeviceId(device_id)));
    }

    fn on_queue_changed(&self) {
        let _ = self.tx.send(Msg::Command(Command::RefreshQueue));
    }
}

/// Подхватить воспроизведение на новой сессии; Spirc может отклонять загрузку, пока регистрируется.
fn resume_playback(link: Arc<EngineLink>, resume: PlaybackResume) {
    tokio::spawn(async move {
        for attempt in 0..3 {
            if let Err(error) = link.engine.resume(resume.clone()) {
                tracing::warn!("couldn't resume playback: {error:#}");
            }
            tokio::time::sleep(Duration::from_secs(4)).await;
            if link.engine.interrupted().is_some() {
                return;
            }
            tracing::info!("retrying playback resume (attempt {})", attempt + 2);
        }
    });
}
