//! librespot: Session + Spirc + Player + softvol (перенос spotifast/src/player.rs).
//! Local Spotify Connect playback through librespot.
//!
//! The engine owns one librespot session, player, mixer, and Spirc (the
//! Connect state machine). Player events are folded into a [`LocalState`]
//! snapshot that is pushed to the interface whenever something changed;
//! commands from the interface go straight to Spirc, which keeps Spotify's
//! cluster state in sync so phones and other clients see what this device
//! is doing.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use librespot_connect::{
    ConnectConfig, LoadContextOptions, LoadRequest, LoadRequestOptions, Options, PlayingTrack,
    Spirc,
};
use librespot_core::{
    SpotifyUri,
    authentication::Credentials,
    cache::Cache,
    config::{DeviceType, SessionConfig},
    error::ErrorKind,
    session::Session,
    spotify_id::SpotifyId,
};
use librespot_metadata::{
    Album as MetadataAlbum, Metadata,
    album::AlbumType,
    audio::{AudioItem, UniqueFields},
};
use librespot_playback::{
    audio_backend::{self, Sink},
    config::{AudioFormat, Bitrate, NormalisationType, PlayerConfig, VolumeCtrl},
    mixer::{self, Mixer, MixerConfig, NoOpVolume, VolumeGetter},
    player::{Player, PlayerEvent},
};
use sha1::{Digest, Sha1};

use sf_api::models::ArtistRef;
use super::sink::{AudioControl, ErrorHook, RodioSink};
use super::vis::{AudioTap, Tapped};

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub device_name: String,
    pub bitrate_kbps: u16,
    pub normalisation: bool,
    pub autoplay: bool,
    pub gapless: bool,
    pub backend: Option<String>,
    pub audio_device: Option<String>,
    pub initial_volume: u16,
    pub volume_dir: PathBuf,
    pub audio_cache_dir: Option<PathBuf>,
    pub audio_cache_limit: Option<u64>,
    /// Output buffer length in milliseconds.
    pub buffer_ms: u32,
    pub tap: Arc<AudioTap>,
    /// The equalizer's settings, shared with the window that sets them.
    pub eq: super::eq::SharedEq,
    /// Proxy used by the Web API client. Librespot only uses the HTTP form.
    pub proxy: sf_auth::ProxyConfig,
    /// Connect librespot only as a hidden observer (no audio output, invisible in Spotify Connect).
    pub observer_only: bool,
    /// When set, Spotify Soloist handles local audio playback while librespot runs as a hidden
    /// session observer (for library, playlists, metadata, lyrics, and Connect cluster control).
    pub soloist: Option<super::soloist::SoloistConfig>,
}

impl EngineConfig {
    /// A stable Connect device id derived from the name, so Spotify keeps
    /// recognising this computer across restarts.
    pub fn device_id(&self) -> String {
        hex(&Sha1::digest(self.device_name.as_bytes()))
    }

    /// Distinct internal Connect device id for the hidden observer session when Soloist
    /// owns the visible device on this computer.
    pub fn observer_device_id(&self) -> String {
        hex(&Sha1::digest(format!("materialfy-observer:{}", self.device_name).as_bytes()))
    }

    pub fn open_cache(&self) -> Result<Cache> {
        Cache::new(
            None,
            Some(self.volume_dir.as_path()),
            self.audio_cache_dir.as_deref(),
            self.audio_cache_limit,
        )
        .map(Cache::with_memory_credentials)
        .with_context(|| mf_i18n::t("Couldn't open the playback cache"))
    }

    fn bitrate(&self) -> Bitrate {
        match self.bitrate_kbps {
            96 => Bitrate::Bitrate96,
            160 => Bitrate::Bitrate160,
            _ => Bitrate::Bitrate320,
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Playback {
    #[default]
    Stopped,
    Loading,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatMode {
    #[default]
    Off,
    Context,
    Track,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Context,
            Self::Context => Self::Track,
            Self::Track => Self::Off,
        }
    }

    pub fn api_name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Context => "context",
            Self::Track => "track",
        }
    }

    pub fn from_api(name: &str) -> Self {
        match name {
            "context" => Self::Context,
            "track" => Self::Track,
            _ => Self::Off,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalTrack {
    pub uri: String,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: String,
    pub art_url: Option<String>,
    pub art_small_url: Option<String>,
    pub duration_ms: u32,
    pub is_episode: bool,
}

impl LocalTrack {
    pub fn artist_names(&self) -> String {
        sf_api::models::join_names(self.artists.iter().map(|artist| artist.name.as_str()))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalState {
    pub playback: Playback,
    pub track: Option<LocalTrack>,
    pub position_ms: u32,
    /// When `position_ms` was observed; `None` while not advancing.
    pub position_at: Option<Instant>,
    pub volume: u16,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// The librespot engine's Spotify session is alive. Connect device
    /// activity is separate: Spotify may make this device inactive while the
    /// session remains ready to be activated by the next load.
    pub connected: bool,
    pub username: String,
    pub active_client: String,
    pub error: Option<String>,
    pub seek_sequence: u64,
    /// The engine is fetching a track right now, even when the previous
    /// track's `playback` still reads `Playing` so its controls stay visible
    /// through the swap.
    pub loading: bool,
    /// A newly loaded track, including another play of the same URI.
    pub track_sequence: u64,
    /// Another play of the same track started, and its start position has
    /// not arrived yet. The track looks unchanged, so the `Playing` or
    /// `Paused` that brings the position counts as a seek for media
    /// controls, which would otherwise count on past the end (#587).
    pub replay_pending: bool,
    /// The DJ is saying a line around the track; the track's position
    /// holds still meanwhile.
    pub narrating: bool,
    /// Optional codec label reported by the active local backend (e.g. "FLAC 24-bit" from Soloist).
    /// When `None`, the actor derives the label from the configured librespot bitrate.
    pub codec: Option<String>,
    /// Current playback context URI reported directly by the local backend (Soloist).
    pub context_uri: Option<String>,
}

/// What local playback was doing when its session ended, so the engine
/// can pick it up again after reconnecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interrupted {
    pub uri: String,
    pub position_ms: u32,
    /// Playing or loading, as opposed to paused.
    pub playing: bool,
}

impl LocalState {
    /// The track and position to come back to, if something was on.
    pub fn interrupted(&self) -> Option<Interrupted> {
        let track = self.track.as_ref()?;
        if self.playback == Playback::Stopped {
            return None;
        }
        Some(Interrupted {
            uri: track.uri.clone(),
            position_ms: self.position_now(),
            playing: matches!(self.playback, Playback::Playing | Playback::Loading),
        })
    }

    /// The position now, interpolated from the last report while playing.
    pub fn position_now(&self) -> u32 {
        self.position_now_with_fx(true)
    }

    /// The position now; when `apply_fx_speed` is false (Soloist), interpolates at 1× wall time
    /// instead of scaling by librespot's software playback-speed stretch.
    pub fn position_now_with_fx(&self, apply_fx_speed: bool) -> u32 {
        match (self.playback, self.position_at) {
            (Playback::Playing, Some(at)) => {
                let elapsed = if apply_fx_speed {
                    super::fx::track_elapsed_ms(at.elapsed())
                } else {
                    at.elapsed().as_millis().min(u128::from(u32::MAX)) as u32
                };
                let limit = self
                    .track
                    .as_ref()
                    .map_or(u32::MAX, |track| track.duration_ms.max(self.position_ms));
                self.position_ms.saturating_add(elapsed).min(limit)
            }
            _ => self.position_ms,
        }
    }

    pub fn is_active(&self) -> bool {
        self.track.is_some() && self.playback != Playback::Stopped
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoadSpec {
    pub context_uri: Option<String>,
    pub uris: Vec<String>,
    pub offset_uri: Option<String>,
    pub offset_index: Option<u32>,
    pub position_ms: u32,
    pub play: bool,
    pub shuffle: Option<bool>,
    /// Explicit repeat preference for a new load. Otherwise retain the
    /// engine's current preference instead of librespot's default (off).
    pub repeat: Option<RepeatMode>,
    /// Play what Spotify would follow `context_uri` with, its autoplay
    /// station, rather than the context itself.
    pub autoplay: bool,
}

/// A dropped Connect session retains its complete playback state. Live
/// replacement for an audio-settings change still uses a track pickup.
#[derive(Clone, Debug)]
pub enum PlaybackResume {
    Session(Arc<librespot_connect::PlaybackSnapshot>),
    Track(LoadSpec),
}

impl LoadSpec {
    fn context_options(&self, current_repeat: RepeatMode) -> LoadContextOptions {
        if self.autoplay {
            LoadContextOptions::Autoplay
        } else {
            let repeat = self.repeat.unwrap_or(current_repeat);
            LoadContextOptions::Options(Options {
                shuffle: self.shuffle.unwrap_or(false),
                repeat: repeat == RepeatMode::Context,
                repeat_track: repeat == RepeatMode::Track,
            })
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerCommand {
    Toggle,
    Next,
    Previous,
    /// Remove manually queued tracks and keep context tracks.
    ClearQueue,
    /// Queue a track or episode after the ones already queued.
    AddToQueue(String),
    Seek(u32),
    /// The volume to keep: applied at once and told to Spotify Connect.
    Volume(u16),
    /// The slider mid-drag: applied at once, nothing sent. Every Connect
    /// update costs a round trip to Spotify, and librespot makes them one
    /// after another, so dragging through fifty values lagged by seconds.
    VolumePreview(u16),
    Shuffle(bool),
    Repeat(RepeatMode),
    Load(LoadSpec),
    /// Take over the active Connect session, including its queue and position.
    Transfer,
    /// Fetch the track's audio ahead of time, so starting it does not wait for
    /// the download (librespot keeps one preloaded track).
    Preload(String),
}

#[allow(clippy::large_enum_variant)]
pub enum EngineEvent {
    State(LocalState),
    SessionEnded,
}

pub type Notify = Arc<dyn Fn(EngineEvent) + Send + Sync>;

/// Ошибка трека, которого нет у Spotify (в LocalState.error, дальше — Player.errorText).
/// Ошибки в LocalState.error — непереведённый английский; переводит `state::core::engine_error_text`.
pub const UNAVAILABLE: &str = "Track unavailable";
pub const AUDIO_KEY_REFUSED: &str = "Spotify didn't provide a playback key. Try again later";
/// Локальное воспроизведение без Premium: librespot 0.8 на таком аккаунте завершает процесс (exit(1)).
/// Английский ключ перевода; наружу уходит `mf_i18n::t(PREMIUM_REQUIRED)` (в обоих языках есть «Premium»).
pub const PREMIUM_REQUIRED: &str = "Spotify Premium is required to play on this computer";
/// Время на точки доступа (повторы), резолвер и вход: как у spotifast.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(75);
/// Английский ключ перевода; наружу уходит `mf_i18n::t(CONNECT_TIMED_OUT)`.
pub const CONNECT_TIMED_OUT: &str = "Couldn't reach Spotify: timed out";

/// Тип аккаунта из Web API (`/me` → `product`), известный процессу. `Engine::connect` отказывает,
/// если он известен и это не Premium. `None` — неизвестен (проверяет вызывающий).
static ACCOUNT_PRODUCT: Mutex<Option<String>> = Mutex::new(None);

/// Запомнить тип аккаунта (зовёт вход после `/me`; `None` при выходе).
pub fn note_account_product(product: Option<&str>) {
    *ACCOUNT_PRODUCT.lock().unwrap_or_else(|p| p.into_inner()) =
        product.map(|product| product.trim().to_ascii_lowercase());
}

/// Можно ли поднимать librespot для этого аккаунта: да, пока тип неизвестен или это Premium.
pub fn playback_allowed() -> bool {
    ACCOUNT_PRODUCT
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_deref()
        .is_none_or(|product| product == "premium")
}

/// Ошибка подключения в виде для интерфейса (уже переведена). Текст премиум-отказа в обоих языках содержит
/// «Premium» — по нему `state::host` и sf-services узнают отказ.
pub fn friendly_connect_error(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    let lower = text.to_lowercase();
    if lower.contains("badcredentials") || lower.contains("bad credentials") {
        mf_i18n::t("Spotify didn't accept the saved sign-in. Allow playback again")
    } else if lower.contains("premium") {
        mf_i18n::t(PREMIUM_REQUIRED)
    } else if lower.contains("timed out") || lower.contains("deadline expired") {
        mf_i18n::t(CONNECT_TIMED_OUT)
    } else if lower.contains("dns") || lower.contains("connect") || lower.contains("resolve") {
        mf_i18n::tf("Couldn't reach Spotify: {0}", &[&text])
    } else {
        text
    }
}

async fn with_deadline<F: std::future::Future>(
    limit: Duration,
    work: F,
) -> Result<F::Output, tokio::time::error::Elapsed> {
    tokio::time::timeout(limit, work).await
}

/// Pushes of the account's Connect cluster (`hm://connect-state/v1/cluster`).
pub type ClusterPushes = librespot_core::dealer::manager::BoxedStreamResult<
    librespot_protocol::connect::ClusterUpdate,
>;

enum EngineMode {
    Player {
        player: Arc<Player>,
        spirc: Arc<Spirc>,
        mixer: Arc<dyn Mixer>,
        audio: Arc<AudioControl>,
    },
    Observer {
        stop: tokio::sync::watch::Sender<bool>,
        empty_playback: tokio::sync::watch::Receiver<Option<Arc<librespot_protocol::player::PlayerState>>>,
    },
}

pub struct Engine {
    mode: EngineMode,
    /// Cluster pushes subscribed before Spirc/observer started the dealer, until the
    /// app takes them: once the dealer is launching, a new subscription
    /// fails with "Builder wasn't available".
    cluster_pushes: Arc<Mutex<Option<ClusterPushes>>>,
    session: Session,
    device_id: String,
    state: Arc<Mutex<LocalState>>,
    /// What was playing when the session ended on its own.
    interrupted: Arc<Mutex<Option<Interrupted>>>,
    shutting_down: Arc<std::sync::atomic::AtomicBool>,
}

impl Engine {
    /// Переиспользуемые креды librespot после входа (патч форка: Cache::with_memory_credentials).
    pub fn credentials(&self) -> Option<Credentials> {
        self.session.cache().and_then(|cache| cache.credentials())
    }

    /// Connects a hidden librespot session observer (no audio output, invisible in Spotify Connect
    /// device pickers) for library/catalog/lyrics reads and Connect cluster control alongside Soloist.
    pub async fn connect_observer(
        config: &EngineConfig,
        proxy: Option<reqwest::Url>,
        credentials: Credentials,
        cache: Cache,
    ) -> Result<Self> {
        if !playback_allowed() {
            anyhow::bail!(mf_i18n::t(PREMIUM_REQUIRED));
        }
        match with_deadline(
            CONNECT_TIMEOUT,
            Self::connect_observer_session(config, proxy, credentials, cache),
        )
        .await
        {
            Ok(Ok(engine)) => Ok(engine),
            Ok(Err(error)) => {
                tracing::error!("observer session connect failed: {error:#}");
                Err(anyhow!(friendly_connect_error(&error)))
            }
            Err(_) => Err(anyhow!(mf_i18n::t(CONNECT_TIMED_OUT))),
        }
    }

    async fn connect_observer_session(
        config: &EngineConfig,
        proxy: Option<reqwest::Url>,
        credentials: Credentials,
        cache: Cache,
    ) -> Result<Self> {
        use futures::StreamExt;
        use librespot_core::dealer::protocol::Message;
        use librespot_protocol::connect::{Capabilities, Device, DeviceInfo, MemberType, PutStateReason, PutStateRequest};
        use librespot_protocol::devices::DeviceType as ProtoDeviceType;
        use librespot_protocol::player::PlayerState as ProtoPlayerState;
        use protobuf::{EnumOrUnknown, MessageField};

        let device_id = config.observer_device_id();
        let session_config = SessionConfig {
            client_id: sf_auth::PLAYBACK_CLIENT_ID.to_owned(),
            device_id: device_id.clone(),
            autoplay: Some(config.autoplay),
            proxy,
            ..SessionConfig::default()
        };
        let session = Session::new(session_config, Some(cache));
        let cluster_pushes = match session.dealer().listen_for(
            "hm://connect-state/v1/cluster",
            Message::from_raw::<librespot_protocol::connect::ClusterUpdate>,
        ) {
            Ok(pushes) => Some(pushes),
            Err(error) => {
                tracing::debug!("observer cluster pushes unavailable: {error}");
                None
            }
        };
        let mut connection_ids = session
            .dealer()
            .listen_for("hm://pusher/v1/connections/", |msg: Message| {
                msg.headers
                    .get("Spotify-Connection-Id")
                    .cloned()
                    .ok_or_else(|| librespot_core::Error::invalid_argument("missing connection id"))
            })
            .with_context(|| mf_i18n::t("Spotify session didn't start"))?;

        let _ = session.spclient().client_token().await;
        session
            .connect(credentials, true)
            .await
            .with_context(|| mf_i18n::t("Spotify session didn't start"))?;
        let _ = session.login5().auth_token().await;

        let put_state = PutStateRequest {
            member_type: EnumOrUnknown::new(MemberType::CONNECT_STATE),
            put_state_reason: EnumOrUnknown::new(PutStateReason::NEW_DEVICE),
            device: MessageField::some(Device {
                device_info: MessageField::some(DeviceInfo {
                    can_play: false,
                    name: config.device_name.clone(),
                    device_id: device_id.clone(),
                    device_type: EnumOrUnknown::new(ProtoDeviceType::OBSERVER),
                    client_id: session.client_id(),
                    capabilities: MessageField::some(Capabilities {
                        can_be_player: false,
                        is_observable: false,
                        is_controllable: false,
                        hidden: true,
                        needs_full_player_state: true,
                        supports_gzip_pushes: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                player_state: MessageField::some(ProtoPlayerState {
                    session_id: session.session_id(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };

        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let (_, empty_playback) = tokio::sync::watch::channel(None);
        let shutting_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let bg_session = session.clone();
        tokio::spawn(async move {
            // Start the dealer push WebSocket in the background (matching Spirc): a transient
            // dealer connect timeout shouldn't tear down an authenticated session or block Soloist.
            let started = tokio::select! {
                _ = async {
                    while !*stop_rx.borrow() {
                        if stop_rx.changed().await.is_err() {
                            break;
                        }
                    }
                } => return,
                res = bg_session.dealer().start() => res,
            };
            if let Err(err) = started {
                tracing::warn!("observer dealer didn't start (continuing without push updates): {err}");
                return;
            }
            loop {
                tokio::select! {
                    changed = stop_rx.changed() => {
                        if changed.is_err() || *stop_rx.borrow() {
                            break;
                        }
                    }
                    update = connection_ids.next() => {
                        let Some(result) = update else { break };
                        if let Ok(conn_id) = result {
                            bg_session.set_connection_id(&conn_id);
                            if let Err(err) = bg_session.spclient().put_connect_state_request(&put_state).await {
                                tracing::debug!("observer put_connect_state failed: {err}");
                            }
                        }
                    }
                }
            }
            let _ = bg_session.spclient().delete_connect_state_request().await;
        });

        let state = Arc::new(Mutex::new(LocalState {
            connected: true,
            username: session.username(),
            volume: config.initial_volume,
            ..LocalState::default()
        }));

        Ok(Self {
            mode: EngineMode::Observer { stop: stop_tx, empty_playback },
            cluster_pushes: Arc::new(Mutex::new(cluster_pushes)),
            session,
            device_id,
            state,
            interrupted: Arc::default(),
            shutting_down,
        })
    }
    /// Connects to Spotify and announces this device on Spotify Connect.
    /// Не дольше `CONNECT_TIMEOUT`; без Premium (если тип аккаунта известен) — сразу отказ.
    /// Ошибка уже в виде для интерфейса (`friendly_connect_error`).
    pub async fn connect(
        config: &EngineConfig,
        proxy: Option<reqwest::Url>,
        credentials: Credentials,
        cache: Cache,
        notify: Notify,
    ) -> Result<Self> {
        if !playback_allowed() {
            anyhow::bail!(mf_i18n::t(PREMIUM_REQUIRED));
        }
        match with_deadline(
            CONNECT_TIMEOUT,
            Self::connect_session(config, proxy, credentials, cache, notify),
        )
        .await
        {
            Ok(Ok(engine)) => Ok(engine),
            Ok(Err(error)) => {
                tracing::error!("engine connect failed: {error:#}");
                Err(anyhow!(friendly_connect_error(&error)))
            }
            Err(_) => Err(anyhow!(mf_i18n::t(CONNECT_TIMED_OUT))),
        }
    }

    async fn connect_session(
        config: &EngineConfig,
        proxy: Option<reqwest::Url>,
        credentials: Credentials,
        cache: Cache,
        notify: Notify,
    ) -> Result<Self> {
        let device_id = config.device_id();
        let session_config = SessionConfig {
            // client ID — тот, которым выдан OAuth-токен входа (sf_auth). По умолчанию librespot берёт ID по ОС:
            // на Android — ID клиента Android, и AP отвергает токен чужого клиента (INVALID_CREDENTIALS)
            client_id: sf_auth::PLAYBACK_CLIENT_ID.to_owned(),
            device_id: device_id.clone(),
            autoplay: Some(config.autoplay),
            proxy,
            ..SessionConfig::default()
        };
        let normalisation_factor = Arc::new(std::sync::atomic::AtomicU64::new(1.0f64.to_bits()));
        let audio = AudioControl::new(config.buffer_ms);
        let player_config = PlayerConfig {
            bitrate: config.bitrate(),
            gapless: config.gapless,
            normalisation: config.normalisation,
            normalisation_type: NormalisationType::Auto,
            // 5 Hz: the UI clock interpolates between samples, and a 1 s gap made it
            // overshoot with the old rate correction (the comment in LyricsView says 5 Hz).
            position_update_interval: Some(Duration::from_millis(200)),
            // The fork reports each track's normalisation factor here, so
            // the tap can undo it for the visualisers: they show the music,
            // not the loudness housekeeping.
            normalisation_report: Some(Arc::clone(&normalisation_factor)),
            // Where each packet sits in its track, for the crossfade.
            playback_report: Some(audio.report()),
            // Settings → DJ voice, read live by the player.
            narration: super::fx::dj_voice(),
            ..PlayerConfig::default()
        };

        let mixer_builder =
            mixer::find(Some("softvol")).ok_or_else(|| anyhow!("no software volume mixer"))?;
        // librespot's default curve spans 60 dB logarithmically, which puts
        // half the slider below -30 dB and every level anyone wants in its
        // top quarter. The cubic curve reaches -16 dB at the middle and -7 dB
        // at three quarters, spreading the useful range across the slider.
        let mixer = mixer_builder(MixerConfig {
            volume_ctrl: VolumeCtrl::Cubic(VolumeCtrl::DEFAULT_DB_RANGE),
            ..MixerConfig::default()
        })
        .context("couldn't create the mixer")?;

        let state = Arc::new(Mutex::new(LocalState {
            volume: config.initial_volume,
            ..LocalState::default()
        }));
        let session = Session::new(session_config, Some(cache));
        let (sink_builder, volume) = sink_builder(
            config,
            Arc::clone(&state),
            Arc::clone(&notify),
            &mixer,
            Arc::clone(&normalisation_factor),
            Arc::clone(&audio),
        );
        let player = Player::new(player_config, session.clone(), volume, sink_builder);
        let events = player.get_player_event_channel();
        tokio::spawn(run_events(
            events,
            Arc::clone(&state),
            Arc::clone(&notify),
            Arc::clone(&audio),
        ));

        let connect_config = ConnectConfig {
            name: config.device_name.clone(),
            // Android: в списке устройств Spotify — телефон, а не компьютер
            device_type: if cfg!(target_os = "android") { DeviceType::Smartphone } else { DeviceType::Computer },
            initial_volume: config.initial_volume,
            disable_volume: false,
            volume_steps: 64,
            ..ConnectConfig::default()
        };
        // Spirc starts the dealer; subscribing first is what never misses it.
        let cluster_pushes = match session.dealer().listen_for(
            "hm://connect-state/v1/cluster",
            librespot_core::dealer::protocol::Message::from_raw::<
                librespot_protocol::connect::ClusterUpdate,
            >,
        ) {
            Ok(pushes) => Some(pushes),
            Err(error) => {
                tracing::debug!("cluster pushes unavailable: {error}");
                None
            }
        };
        let (spirc, spirc_task) = Spirc::new(
            connect_config,
            session.clone(),
            credentials,
            Arc::clone(&player),
            Arc::clone(&mixer),
        )
        .await
        // без «connect»/«dns»/«premium»: friendly_connect_error ищет их в тексте ошибки
        .with_context(|| mf_i18n::t("Spotify session didn't start"))?;

        {
            let mut current = state.lock().unwrap_or_else(|p| p.into_inner());
            current.connected = true;
            current.username = session.username();
            notify(EngineEvent::State(current.clone()));
        }

        let shutting_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let interrupted: Arc<Mutex<Option<Interrupted>>> = Arc::default();
        let ended_flag = Arc::clone(&shutting_down);
        let ended_notify = Arc::clone(&notify);
        let ended_state = Arc::clone(&state);
        let ended_interrupted = Arc::clone(&interrupted);
        tokio::spawn(async move {
            spirc_task.await;
            {
                let mut current = ended_state.lock().unwrap_or_else(|p| p.into_inner());
                // Kept before the state is marked stopped, so a reconnect
                // knows what to pick up.
                *ended_interrupted.lock().unwrap_or_else(|p| p.into_inner()) =
                    current.interrupted();
                current.connected = false;
                current.playback = Playback::Stopped;
                current.position_at = None;
                ended_notify(EngineEvent::State(current.clone()));
            }
            if !ended_flag.load(std::sync::atomic::Ordering::SeqCst) {
                ended_notify(EngineEvent::SessionEnded);
            }
        });

        Ok(Self {
            mode: EngineMode::Player {
                player,
                spirc: Arc::new(spirc),
                mixer,
                audio,
            },
            cluster_pushes: Arc::new(Mutex::new(cluster_pushes)),
            session,
            device_id,
            state,
            interrupted,
            shutting_down,
        })
    }

    pub fn is_observer(&self) -> bool {
        matches!(self.mode, EngineMode::Observer { .. })
    }

    /// Playback state to resume after replacing this engine.
    pub fn interrupted(&self) -> Option<Interrupted> {
        let ended = self
            .interrupted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        ended.or_else(|| {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .interrupted()
        })
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// The cluster pushes subscribed at connect, for the first to take them.
    pub fn cluster_pushes(&self) -> Arc<Mutex<Option<ClusterPushes>>> {
        Arc::clone(&self.cluster_pushes)
    }

    /// The local Connect player's state (track, context, next tracks,
    /// options) as Spirc last published it; `None` while this device is not
    /// the active one. Every change wakes the receiver.
    pub fn playback_state(
        &self,
    ) -> tokio::sync::watch::Receiver<Option<Arc<librespot_protocol::player::PlayerState>>> {
        match &self.mode {
            EngineMode::Player { spirc, .. } => spirc.playback_state(),
            EngineMode::Observer { empty_playback, .. } => empty_playback.clone(),
        }
    }

    /// What this engine is heard at, kept past the engine itself: the next
    /// engine starts there.
    pub fn heard(&self) -> Heard {
        Heard {
            state: Arc::clone(&self.state),
        }
    }

    /// Applies a level set here to the mixer and the state at once, so the
    /// engine is heard at it from now on. Connect is told on release, not
    /// while the slider is still moving.
    fn note_volume(&self, volume: u16, preview: bool) -> Result<()> {
        let EngineMode::Player { spirc, mixer, .. } = &self.mode else {
            return Ok(());
        };
        mixer.set_volume(volume);
        self.state.lock().unwrap_or_else(|p| p.into_inner()).volume = volume;
        if !preview {
            spirc.set_volume(volume)?;
        }
        Ok(())
    }

    /// Whether Spotify classifies this album as an EP in its internal metadata.
    pub async fn album_is_ep(&self, album_uri: &str) -> Result<bool> {
        let uri = SpotifyUri::from_uri(album_uri).context("invalid album URI")?;
        let album = MetadataAlbum::get(&self.session, &uri)
            .await
            .context("album metadata")?;
        Ok(album.album_type == AlbumType::EP)
    }

    /// Spotify's own transcription of a track, as the raw JSON its clients
    /// read; `Ok(None)` when Spotify has none, an error when asking failed.
    pub async fn lyrics_json(&self, track_uri: &str) -> Result<Option<serde_json::Value>> {
        let Some(id) = track_uri
            .rsplit(':')
            .next()
            .and_then(|id| SpotifyId::from_base62(id).ok())
        else {
            return Ok(None);
        };
        match self.session.spclient().get_lyrics(&id).await {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(error) if error.kind == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(anyhow!("spotify lyrics: {error}")),
        }
    }

    /// Account playlist tree in Spotify order, including folder markers,
    /// and which of its playlists the account may add songs to.
    pub async fn rootlist(&self) -> Result<Rootlist> {
        use protobuf::Message as _;
        let mut uris = Vec::new();
        let mut editable = std::collections::BTreeSet::new();
        let mut from = 0usize;
        loop {
            let bytes = self
                .session
                .spclient()
                .get_rootlist(from, Some(500))
                .await
                .map_err(|error| anyhow!("rootlist: {error}"))?;
            let content =
                librespot_protocol::playlist4_external::SelectedListContent::parse_from_bytes(
                    &bytes,
                )?;
            let Some(contents) = content.contents.into_option() else {
                break;
            };
            let count = contents.items.len();
            let truncated = contents.truncated();
            editable.extend(editable_uris(&contents));
            uris.extend(contents.items.into_iter().filter_map(|item| item.uri));
            if !truncated || count == 0 {
                break;
            }
            from += count;
        }
        Ok(Rootlist {
            entries: parse_rootlist(&uris),
            editable,
        })
    }

    /// The streaming session, for reads that need no Web API quota.
    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn shutdown(&self) {
        self.shutting_down
            .store(true, std::sync::atomic::Ordering::SeqCst);
        match &self.mode {
            EngineMode::Player { spirc, player, .. } => {
                let _ = spirc.shutdown();
                player.stop();
            }
            EngineMode::Observer { stop, .. } => {
                let _ = stop.send(true);
                self.session.shutdown();
            }
        }
    }

    pub fn resume_point(&self) -> Option<PlaybackResume> {
        let EngineMode::Player { spirc, .. } = &self.mode else {
            return None;
        };
        if let Some(snapshot) = spirc.disconnected_playback() {
            return Some(PlaybackResume::Session(snapshot));
        }
        self.interrupted().map(|interrupted| {
            PlaybackResume::Track(LoadSpec {
                uris: vec![interrupted.uri],
                position_ms: interrupted.position_ms,
                play: interrupted.playing,
                ..LoadSpec::default()
            })
        })
    }

    pub fn resume(&self, resume: PlaybackResume) -> Result<()> {
        let EngineMode::Player { spirc, .. } = &self.mode else {
            return Ok(());
        };
        match resume {
            PlaybackResume::Session(snapshot) => {
                spirc.restore_playback(snapshot).map_err(Into::into)
            }
            PlaybackResume::Track(spec) => self.command(PlayerCommand::Load(spec)),
        }
    }

    pub fn command(&self, command: PlayerCommand) -> Result<()> {
        let EngineMode::Player { audio, .. } = &self.mode else {
            return Ok(());
        };
        let interrupts_audio = command_interrupts_audio(
            &self.state.lock().unwrap_or_else(|p| p.into_inner()),
            &command,
        );
        if interrupts_audio {
            audio.interrupt();
        }
        let result = self.send_command(command);
        if interrupts_audio && result.is_err() {
            audio.stopped();
        }
        result
    }

    fn send_command(&self, command: PlayerCommand) -> Result<()> {
        let EngineMode::Player { spirc, player, .. } = &self.mode else {
            return Ok(());
        };
        match command {
            PlayerCommand::Toggle => spirc.play_pause()?,
            PlayerCommand::Next => spirc.next()?,
            PlayerCommand::Previous => spirc.prev()?,
            PlayerCommand::ClearQueue => spirc.clear_queue()?,
            PlayerCommand::AddToQueue(uri) => spirc.add_to_queue(SpotifyUri::from_uri(&uri)?)?,
            PlayerCommand::Seek(position_ms) => spirc.set_position_ms(position_ms)?,
            PlayerCommand::Volume(volume) => self.note_volume(volume, false)?,
            PlayerCommand::VolumePreview(volume) => self.note_volume(volume, true)?,
            PlayerCommand::Shuffle(enabled) => spirc.shuffle(enabled)?,
            PlayerCommand::Repeat(mode) => match mode {
                RepeatMode::Off => {
                    spirc.repeat_track(false)?;
                    spirc.repeat(false)?;
                }
                RepeatMode::Context => {
                    spirc.repeat_track(false)?;
                    spirc.repeat(true)?;
                }
                RepeatMode::Track => {
                    spirc.repeat(false)?;
                    spirc.repeat_track(true)?;
                }
            },
            PlayerCommand::Transfer => spirc.transfer(None)?,
            PlayerCommand::Preload(uri) => player.preload(SpotifyUri::from_uri(&uri)?),
            PlayerCommand::Load(spec) => {
                let playing_track = same_row_uid(&spirc.playback_state().borrow(), &spec)
                    .map(PlayingTrack::Uid)
                    .or_else(|| spec.offset_uri.clone().map(PlayingTrack::Uri))
                    .or_else(|| spec.offset_index.map(PlayingTrack::Index));
                // A load resets librespot's options, including repeat. Pass
                // the user's preference even when shuffle is off.
                let repeat = self.state.lock().unwrap_or_else(|p| p.into_inner()).repeat;
                let context_options = Some(spec.context_options(repeat));
                let options = LoadRequestOptions {
                    start_playing: spec.play,
                    seek_to: spec.position_ms,
                    playing_track,
                    context_options,
                };
                let request = if let Some(context) = spec.context_uri {
                    LoadRequest::from_context_uri(context, options)
                } else if !spec.uris.is_empty() {
                    LoadRequest::from_tracks(spec.uris, options)
                } else {
                    anyhow::bail!("nothing to play");
                };
                spirc.activate()?;
                spirc.load(request)?;
            }
        }
        Ok(())
    }
}

/// The playing row's uid when `spec` reloads the playing context from the
/// playing track with Smart Shuffle's lens switched on or off. Spotify can
/// give a track another id (relinking) in the other form of the context, so
/// the uri may be missing there, while the playlist row keeps its uid.
fn same_row_uid(
    state: &Option<Arc<librespot_protocol::player::PlayerState>>,
    spec: &LoadSpec,
) -> Option<String> {
    let state = state.as_ref()?;
    let context = spec.context_uri.as_deref()?;
    let base = |uri: &str| uri.split('?').next().unwrap_or_default().to_owned();
    (context != state.context_uri
        && base(context) == base(&state.context_uri)
        && spec.offset_uri.as_deref() == Some(state.track.uri.as_str())
        && !state.track.uid.is_empty())
    .then(|| state.track.uid.clone())
}

fn command_interrupts_audio(state: &LocalState, command: &PlayerCommand) -> bool {
    state.playback == Playback::Playing
        && matches!(
            command,
            PlayerCommand::Next | PlayerCommand::Previous | PlayerCommand::Load(_)
        )
}

/// The librespot backend a saved setting names, when this build has it.
///
/// the app's own output has always been saved as "rodio". librespot's
/// rodio backend is no longer built in, so that name, an empty setting and
/// any backend this build lacks all play through the app's own output.
fn librespot_backend(name: Option<&str>) -> Option<audio_backend::SinkBuilder> {
    let name = name.filter(|name| *name != super::sink::NAME)?;
    let builder = audio_backend::find(Some(name.to_string()));
    if builder.is_none() {
        log::warn!("audio backend {name:?} is unavailable; using the default");
    }
    builder
}

/// Builds the audio sink and chooses where volume is applied.
///
/// The default sink opens the device on playback and reports errors instead
/// of panicking. It applies volume at output so changes affect queued audio.
/// Other librespot backends remain available through Settings.
type SinkAndVolume = (
    Box<dyn FnOnce() -> Box<dyn Sink> + Send>,
    Box<dyn VolumeGetter + Send>,
);

fn sink_builder(
    config: &EngineConfig,
    state: Arc<Mutex<LocalState>>,
    notify: Notify,
    mixer: &Arc<dyn Mixer>,
    normalisation: Arc<std::sync::atomic::AtomicU64>,
    audio: Arc<AudioControl>,
) -> SinkAndVolume {
    let device = config.audio_device.clone();
    let buffer_ms = config.buffer_ms;
    let tap = Arc::clone(&config.tap);
    let eq = Arc::clone(&config.eq);
    let report: ErrorHook = Arc::new(move |message: String| {
        let snapshot = {
            let mut current = state.lock().unwrap_or_else(|p| p.into_inner());
            current.error = Some(message);
            current.clone()
        };
        notify(EngineEvent::State(snapshot));
    });
    if let Some(builder) = librespot_backend(config.backend.as_deref()) {
        // Apply volume after the tap so visualizers are independent of
        // volume, including at zero.
        let applied = mixer.get_soft_volume();
        let normalisation = Arc::clone(&normalisation);
        return (
            Box::new(move || {
                let sink = builder(device, AudioFormat::S16);
                Box::new(Tapped::new(
                    sink,
                    audio,
                    tap,
                    applied,
                    true,
                    eq,
                    normalisation,
                )) as Box<dyn Sink>
            }),
            Box::new(NoOpVolume),
        );
    }
    let volume = mixer.get_soft_volume();
    // The output applies volume to queued audio. The wrapper reads the same
    // value to calculate the pre-volume limiter ceiling.
    let ceiling = mixer.get_soft_volume();
    (
        Box::new(move || {
            let sink = Box::new(RodioSink::new(
                device,
                report,
                volume,
                buffer_ms,
                Arc::clone(&audio),
            ));
            Box::new(Tapped::new(
                sink,
                audio,
                tap,
                ceiling,
                false,
                eq,
                normalisation,
            )) as Box<dyn Sink>
        }),
        Box::new(NoOpVolume),
    )
}

/// What an engine is heard at, for the engine that replaces it.
#[derive(Clone)]
pub struct Heard {
    state: Arc<Mutex<LocalState>>,
}

impl Heard {
    /// The level set last, which the state holds exactly: a level set here
    /// goes into the state with the mixer, and Connect reports every other
    /// change of the level.
    pub fn level(&self) -> u16 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).volume
    }

    /// An engine heard at `volume`, for tests that have no engine.
    #[cfg(test)]
    pub(crate) fn at(volume: u16) -> Self {
        Self {
            state: Arc::new(Mutex::new(LocalState {
                volume,
                ..LocalState::default()
            })),
        }
    }
}

async fn run_events(
    mut events: tokio::sync::mpsc::UnboundedReceiver<PlayerEvent>,
    state: Arc<Mutex<LocalState>>,
    notify: Notify,
    audio: Arc<AudioControl>,
) {
    let mut play_request_id = None;
    while let Some(mut event) = events.recv().await {
        if let PlayerEvent::PlayRequestIdChanged {
            play_request_id: next,
        } = &event
        {
            play_request_id = Some(*next);
            continue;
        }
        if let (Some(current), Some(incoming)) = (play_request_id, event.get_play_request_id())
            && current != incoming
        {
            continue;
        }
        audio.handle_player_event(&event);
        // The progress bar and the lyrics must follow the sound, not the decoder.
        pull_back_to_the_ear(&mut event, audio.backlog_ms());
        let snapshot = {
            let mut current = state.lock().unwrap_or_else(|p| p.into_inner());
            if apply_event(&mut current, event) {
                Some(current.clone())
            } else {
                None
            }
        };
        if let Some(snapshot) = snapshot {
            notify(EngineEvent::State(snapshot));
        }
    }
}

fn set<T: PartialEq>(target: &mut T, value: T) -> bool {
    if *target == value {
        false
    } else {
        *target = value;
        true
    }
}

/// Reports a replay's start position as a seek, once.
fn start_replay(state: &mut LocalState) -> bool {
    if std::mem::take(&mut state.replay_pending) {
        state.seek_sequence = state.seek_sequence.wrapping_add(1);
        true
    } else {
        false
    }
}

/// librespot reports where the packet it has just read starts, while the sink still holds
/// hundreds of milliseconds of decoded audio in front of the speaker. Move that packet's
/// position back by the queue, so everything driven by the position follows the sound.
/// `Playing` carries the position the stream will start at and can already have audio
/// queued on a resume; a seek keeps its requested position because its queue is dropped.
fn pull_back_to_the_ear(event: &mut PlayerEvent, backlog_ms: u32) {
    match event {
        PlayerEvent::PositionCorrection { position_ms, .. }
        | PlayerEvent::PositionChanged { position_ms, .. }
        | PlayerEvent::Playing { position_ms, .. } => {
            *position_ms = position_ms.saturating_sub(backlog_ms);
        }
        _ => {}
    }
}

fn apply_event(state: &mut LocalState, event: PlayerEvent) -> bool {
    match event {
        PlayerEvent::Stopped { .. } => {
            let mut changed = set(&mut state.playback, Playback::Stopped);
            changed |= set(&mut state.narrating, false);
            changed |= set(&mut state.loading, false);
            changed |= set(&mut state.position_ms, 0);
            changed |= set(&mut state.position_at, None);
            changed
        }
        PlayerEvent::Loading { position_ms, .. } => {
            let mut changed = if state.playback == Playback::Stopped {
                set(&mut state.playback, Playback::Loading)
            } else {
                false
            };
            changed |= set(&mut state.loading, true);
            changed |= set(&mut state.position_ms, position_ms);
            changed |= set(&mut state.position_at, None);
            changed |= set(&mut state.error, None);
            changed |= set(&mut state.narrating, false);
            changed
        }
        PlayerEvent::Playing { position_ms, .. } => {
            set(&mut state.playback, Playback::Playing);
            set(&mut state.position_ms, position_ms);
            // the track's clock starts once the DJ has finished talking
            state.position_at = (!state.narrating).then(Instant::now);
            state.loading = false;
            start_replay(state);
            true
        }
        PlayerEvent::Paused { position_ms, .. } => {
            let mut changed = set(&mut state.playback, Playback::Paused);
            changed |= set(&mut state.loading, false);
            changed |= set(&mut state.position_ms, position_ms);
            changed |= set(&mut state.position_at, None);
            changed | start_replay(state)
        }
        PlayerEvent::PositionCorrection { position_ms, .. }
        | PlayerEvent::PositionChanged { position_ms, .. } => {
            state.position_ms = position_ms;
            if state.playback == Playback::Playing && !state.narrating {
                state.position_at = Some(Instant::now());
            }
            true
        }
        PlayerEvent::Seeked { position_ms, .. } => {
            state.position_ms = position_ms;
            state.position_at = (state.playback == Playback::Playing && !state.narrating).then(Instant::now);
            state.seek_sequence = state.seek_sequence.wrapping_add(1);
            true
        }
        PlayerEvent::NarrationStarted { .. } => {
            let mut changed = set(&mut state.narrating, true);
            changed |= set(&mut state.position_at, None);
            changed
        }
        PlayerEvent::NarrationEnded { .. } => {
            let mut changed = set(&mut state.narrating, false);
            if state.playback == Playback::Playing {
                state.position_at = Some(Instant::now());
                changed = true;
            }
            changed
        }
        PlayerEvent::TrackChanged { audio_item } => {
            let track = local_track(&audio_item);
            state.narrating = false;
            state.replay_pending = state
                .track
                .as_ref()
                .is_some_and(|previous| previous.uri == track.uri);
            state.track = Some(track);
            state.error = None;
            // librespot emits this when a loaded track starts, including a
            // repeat whose URI and metadata are identical to the previous play.
            state.track_sequence = state.track_sequence.wrapping_add(1);
            true
        }
        PlayerEvent::Unavailable { track_id, .. } => {
            // A failed load never reaches Playing, so nothing else would
            // turn the spinner off.
            let mut changed = set(
                &mut state.error,
                Some(format!(
                    "{UNAVAILABLE}: {}",
                    track_id.to_uri()
                )),
            );
            changed |= set(&mut state.loading, false);
            changed
        }
        PlayerEvent::AudioKeyUnavailable { .. } => {
            let mut changed = set(
                &mut state.error,
                Some(AUDIO_KEY_REFUSED.into()),
            );
            changed |= set(&mut state.loading, false);
            changed
        }
        PlayerEvent::VolumeChanged { volume } => set(&mut state.volume, volume),
        PlayerEvent::SessionConnected { user_name, .. } => {
            let mut changed = set(&mut state.connected, true);
            changed |= set(&mut state.username, user_name);
            changed
        }
        // In librespot this event means the Connect device became inactive,
        // usually because another device took over. The engine session is
        // still alive, and `Load` activates it again before starting a track.
        PlayerEvent::SessionDisconnected { .. } => set(&mut state.active_client, String::new()),
        PlayerEvent::SessionClientChanged { client_name, .. } => {
            set(&mut state.active_client, client_name)
        }
        PlayerEvent::ShuffleChanged { shuffle } => set(&mut state.shuffle, shuffle),
        PlayerEvent::RepeatChanged { context, track } => {
            let mode = if track {
                RepeatMode::Track
            } else if context {
                RepeatMode::Context
            } else {
                RepeatMode::Off
            };
            set(&mut state.repeat, mode)
        }
        PlayerEvent::Preloading { .. }
        | PlayerEvent::TimeToPreloadNextTrack { .. }
        | PlayerEvent::EndOfTrack { .. }
        | PlayerEvent::PlayRequestIdChanged { .. }
        | PlayerEvent::AutoPlayChanged { .. }
        | PlayerEvent::FilterExplicitContentChanged { .. }
        | PlayerEvent::SetQueue { .. } => false,
    }
}

fn local_track(item: &AudioItem) -> LocalTrack {
    let (artists, album, is_episode) = match &item.unique_fields {
        UniqueFields::Track { artists, album, .. } => (
            artists
                .iter()
                .map(|artist| {
                    let uri = Some(artist.id.to_uri());
                    ArtistRef {
                        id: uri
                            .as_deref()
                            .and_then(sf_api::util::uri_id)
                            .map(str::to_string),
                        name: artist.name.clone(),
                        uri,
                    }
                })
                .collect(),
            album.clone(),
            false,
        ),
        UniqueFields::Episode { show_name, .. } => (
            vec![ArtistRef {
                name: show_name.clone(),
                ..ArtistRef::default()
            }],
            show_name.clone(),
            true,
        ),
        UniqueFields::Local { artists, album, .. } => (
            artists
                .iter()
                .map(|name| ArtistRef {
                    name: name.clone(),
                    ..ArtistRef::default()
                })
                .collect(),
            album.clone().unwrap_or_default(),
            false,
        ),
    };
    let mut covers: Vec<_> = item.covers.iter().collect();
    covers.sort_by_key(|cover| std::cmp::Reverse(cover.width));
    let art_url = covers.first().map(|cover| cover.url.clone());
    let art_small_url = covers
        .iter()
        .rev()
        .find(|cover| cover.width >= 64)
        .or(covers.last())
        .map(|cover| cover.url.clone());
    LocalTrack {
        uri: item.uri.clone(),
        title: item.name.clone(),
        artists,
        album,
        art_url,
        art_small_url,
        duration_ms: item.duration_ms,
        is_episode,
    }
}

/// The account's playlist tree, and what Spotify lets the account do to
/// the playlists in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rootlist {
    /// The rows in Spotify's order, folder markers included.
    pub entries: Vec<RootlistEntry>,
    /// Playlists the account may add songs to, by URI, as Spotify's own
    /// permission service decorates the rootlist. The Web API's
    /// `collaborative` flag stays false for a playlist shared by
    /// invitation, so this is the only word on those.
    pub editable: std::collections::BTreeSet<String>,
}

/// The playlists in one rootlist page the account may add songs to, read
/// from the `capabilities` Spotify puts beside each row.
pub fn editable_uris(
    contents: &librespot_protocol::playlist4_external::ListItems,
) -> impl Iterator<Item = String> + '_ {
    contents
        .items
        .iter()
        .zip(&contents.meta_items)
        .filter(|(_, meta)| meta.capabilities.can_edit_items())
        .filter_map(|(item, _)| item.uri.clone())
}

/// One row of the account's playlist tree.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RootlistEntry {
    /// A playlist, by its URI.
    Playlist(String),
    /// A folder opens; everything until its end sits inside it.
    FolderStart {
        id: String,
        name: String,
    },
    FolderEnd,
}

/// The rootlist's rows from its URIs: playlists pass through, and the
/// `start-group`/`end-group` markers Spotify brackets folders with become
/// folder rows, their names percent-decoded.
pub fn parse_rootlist(uris: &[String]) -> Vec<RootlistEntry> {
    let mut entries = Vec::new();
    let mut depth = 0usize;
    for uri in uris {
        if let Some(rest) = uri.strip_prefix("spotify:start-group:") {
            let (id, name) = match rest.split_once(':') {
                Some((id, name)) => (id.to_string(), decode_folder_name(name)),
                None => (rest.to_string(), String::new()),
            };
            entries.push(RootlistEntry::FolderStart { id, name });
            depth += 1;
        } else if uri.starts_with("spotify:end-group:") {
            if depth > 0 {
                entries.push(RootlistEntry::FolderEnd);
                depth -= 1;
            }
        } else if uri.starts_with("spotify:playlist:") {
            entries.push(RootlistEntry::Playlist(uri.clone()));
        }
    }
    // A folder Spotify never closed still closes here.
    entries.extend(std::iter::repeat_n(RootlistEntry::FolderEnd, depth));
    entries
}

/// Folder names arrive percent-encoded, with `+` for a space.
fn decode_folder_name(encoded: &str) -> String {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            // The digits are read from the bytes this loop is already
            // walking. Taking them by slicing the text instead put the end
            // of the slice two bytes past a `%`, which is inside a character
            // whenever the next one is not ASCII: a panic rather than the
            // parse error the arm below is written for, on exactly the names
            // that arm exists for.
            b'%' if i + 2 < bytes.len() => {
                let digit = |byte: u8| (byte as char).to_digit(16);
                match (digit(bytes[i + 1]), digit(bytes[i + 2])) {
                    (Some(high), Some(low)) => {
                        out.push((high << 4 | low) as u8);
                        i += 3;
                    }
                    _ => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn switching_smart_shuffle_finds_the_playing_row_by_uid() {
        let mut state = librespot_protocol::player::PlayerState {
            context_uri: "spotify:playlist:p".into(),
            ..Default::default()
        };
        let track = state.track.mut_or_insert_default();
        track.uri = "spotify:track:relinked".into();
        track.uid = "row1".into();
        let state = Some(Arc::new(state));
        let mut spec = LoadSpec {
            context_uri: Some("spotify:playlist:p?spotify-apply-lenses=enhance".into()),
            offset_uri: Some("spotify:track:relinked".into()),
            ..LoadSpec::default()
        };
        assert_eq!(same_row_uid(&state, &spec).as_deref(), Some("row1"));
        // the same context again, or another one, goes by the uri
        spec.context_uri = Some("spotify:playlist:p".into());
        assert_eq!(same_row_uid(&state, &spec), None);
        spec.context_uri = Some("spotify:playlist:q?spotify-apply-lenses=enhance".into());
        assert_eq!(same_row_uid(&state, &spec), None);
    }

    #[test]
    fn loading_another_song_keeps_repeat_with_or_without_shuffle() {
        for shuffle in [None, Some(false), Some(true)] {
            for mode in [RepeatMode::Off, RepeatMode::Context, RepeatMode::Track] {
                let mut spec = LoadSpec {
                    shuffle,
                    ..LoadSpec::default()
                };
                let LoadContextOptions::Options(options) = spec.context_options(mode) else {
                    panic!("ordinary playback must supply repeat options");
                };
                assert_eq!(options.shuffle, shuffle.unwrap_or(false));
                assert_eq!(options.repeat, mode == RepeatMode::Context);
                assert_eq!(options.repeat_track, mode == RepeatMode::Track);

                // A user's new preference wins over an older player event,
                // including turning repeat off immediately before a load.
                spec.repeat = Some(mode);
                let LoadContextOptions::Options(options) = spec.context_options(mode.next()) else {
                    panic!("ordinary playback must supply repeat options");
                };
                assert_eq!(options.repeat, mode == RepeatMode::Context);
                assert_eq!(options.repeat_track, mode == RepeatMode::Track);
            }
        }
        assert!(matches!(
            LoadSpec {
                autoplay: true,
                ..LoadSpec::default()
            }
            .context_options(RepeatMode::Context),
            LoadContextOptions::Autoplay
        ));
    }

    #[test]
    fn playback_metadata_preserves_each_artist_id_and_name() {
        use librespot_metadata::artist::{ArtistWithRole, ArtistsWithRole};

        let credits = [
            (
                "spotify:artist:0000000000000000000001",
                "Tyler, the Creator",
            ),
            ("spotify:artist:0000000000000000000002", "Guest"),
        ];
        let item = AudioItem {
            track_id: uri(),
            uri: uri().to_uri(),
            files: Default::default(),
            name: "Song".into(),
            covers: vec![],
            language: vec![],
            duration_ms: 200_000,
            is_explicit: false,
            availability: Ok(()),
            alternatives: None,
            unique_fields: UniqueFields::Track {
                artists: ArtistsWithRole(
                    credits
                        .iter()
                        .map(|(uri, name)| ArtistWithRole {
                            id: librespot_core::SpotifyUri::from_uri(uri).unwrap(),
                            name: (*name).into(),
                            role: Default::default(),
                        })
                        .collect(),
                ),
                album: "Album".into(),
                album_artists: vec![],
                popularity: 0,
                number: 1,
                disc_number: 1,
            },
        };

        let track = local_track(&item);
        assert_eq!(track.artist_names(), "Tyler, the Creator, Guest");
        assert_eq!(track.artists.len(), 2);
        for (artist, (uri, name)) in track.artists.iter().zip(credits) {
            assert_eq!(artist.id.as_deref(), sf_api::util::uri_id(uri));
            assert_eq!(artist.uri.as_deref(), Some(uri));
            assert_eq!(artist.name, name);
        }
    }

    #[test]
    fn the_rootlist_markers_become_folders() {
        let uris: Vec<String> = [
            "spotify:playlist:aaa",
            "spotify:start-group:f1:Late%20Night+Mix",
            "spotify:playlist:bbb",
            "spotify:playlist:ccc",
            "spotify:end-group:f1",
            "spotify:playlist:ddd",
            "spotify:start-group:f2:Open",
            "spotify:playlist:eee",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let rows = parse_rootlist(&uris);
        assert_eq!(
            rows[0],
            RootlistEntry::Playlist("spotify:playlist:aaa".into())
        );
        assert_eq!(
            rows[1],
            RootlistEntry::FolderStart {
                id: "f1".into(),
                name: "Late Night Mix".into()
            }
        );
        assert_eq!(rows[4], RootlistEntry::FolderEnd);
        // The unclosed folder still closes.
        assert_eq!(rows.last(), Some(&RootlistEntry::FolderEnd));
        assert_eq!(rows.len(), 9);
    }

    #[test]
    fn a_folder_name_with_a_bare_percent_keeps_its_percent() {
        // The decoder already has an answer for a `%` that begins no escape:
        // it keeps the `%` and moves on. That answer could not be reached
        // when the next character was multi-byte, because the two digits
        // were taken by slicing the `&str` and the second byte of a slice
        // that lands inside a character is a panic, not a parse error.
        let uris: Vec<String> = ["spotify:start-group:f1:100%25 \u{c548}\u{b155}"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            parse_rootlist(&uris)[0],
            RootlistEntry::FolderStart {
                id: "f1".into(),
                name: "100% \u{c548}\u{b155}".into()
            }
        );

        // The same shape with nothing to decode at all.
        let raw: Vec<String> = ["spotify:start-group:f2:100% \u{c548}\u{b155}"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            parse_rootlist(&raw)[0],
            RootlistEntry::FolderStart {
                id: "f2".into(),
                name: "100% \u{c548}\u{b155}".into()
            }
        );
    }

    /// A playlist shared by invitation is editable by Spotify's word in the
    /// rootlist, never by the Web API's collaborative flag.
    #[test]
    fn the_rootlist_says_which_playlists_take_songs() {
        use librespot_protocol::playlist_permission::Capabilities;
        use librespot_protocol::playlist4_external::{Item, ListItems, MetaItem};

        // #given
        let mut contents = ListItems::new();
        for (uri, can_edit) in [
            ("spotify:playlist:mine", Some(true)),
            ("spotify:playlist:theirs", Some(false)),
            ("spotify:playlist:shared", Some(true)),
            ("spotify:playlist:undecorated", None),
        ] {
            let mut item = Item::new();
            item.set_uri(uri.to_string());
            contents.items.push(item);
            let mut meta = MetaItem::new();
            if let Some(can_edit) = can_edit {
                let mut capabilities = Capabilities::new();
                capabilities.set_can_edit_items(can_edit);
                meta.capabilities = protobuf::MessageField::some(capabilities);
            }
            contents.meta_items.push(meta);
        }

        // #when
        let editable: Vec<String> = editable_uris(&contents).collect();

        // #then
        assert_eq!(
            editable,
            ["spotify:playlist:mine", "spotify:playlist:shared"]
        );
    }

    use super::*;
    use librespot_core::SpotifyUri;

    /// Settings saved before librespot's rodio backend left the build name
    /// "rodio", which has always meant the app's own output; that and any
    /// backend this build lacks still play, through that output.
    #[test]
    fn an_old_rodio_setting_plays_through_the_apps_own_output() {
        assert!(librespot_backend(Some("rodio")).is_none());
        assert!(librespot_backend(None).is_none());
        assert!(librespot_backend(Some("no-such-backend")).is_none());
        assert!(
            audio_backend::find(Some("rodio".into())).is_none(),
            "librespot's rodio backend is not built in"
        );
        if cfg!(target_os = "linux") {
            assert!(librespot_backend(Some("pulseaudio")).is_some());
        }
    }

    fn uri() -> SpotifyUri {
        SpotifyUri::from_uri("spotify:track:14XWXWv5FoCbFzLksawpEe").unwrap()
    }

    fn interlude() -> AudioItem {
        AudioItem {
            track_id: uri(),
            uri: uri().to_uri(),
            files: Default::default(),
            name: "Short interlude".into(),
            covers: vec![],
            language: vec![],
            duration_ms: 40_000,
            is_explicit: false,
            availability: Ok(()),
            alternatives: None,
            unique_fields: UniqueFields::Track {
                artists: librespot_metadata::artist::ArtistsWithRole(vec![]),
                album: "Album".into(),
                album_artists: vec![],
                popularity: 0,
                number: 1,
                disc_number: 1,
            },
        }
    }

    /// While the DJ talks the track's clock stands still; it starts when
    /// the line ends, and a new track or a stop clears the DJ.
    #[test]
    fn the_track_clock_holds_while_the_dj_talks() {
        let mut state = LocalState::default();
        apply_event(&mut state, PlayerEvent::TrackChanged { audio_item: Box::new(interlude()) });
        let playing = PlayerEvent::Playing { play_request_id: 1, track_id: uri(), position_ms: 0 };
        apply_event(&mut state, playing.clone());
        assert!(state.position_at.is_some());

        assert!(apply_event(&mut state, PlayerEvent::NarrationStarted { play_request_id: 1, track_id: uri() }));
        assert!(state.narrating);
        assert!(state.position_at.is_none());
        // a pause and a resume during the line keep the clock stopped
        apply_event(&mut state, PlayerEvent::Paused { play_request_id: 1, track_id: uri(), position_ms: 0 });
        apply_event(&mut state, playing.clone());
        assert!(state.position_at.is_none());
        apply_event(
            &mut state,
            PlayerEvent::PositionCorrection { play_request_id: 1, track_id: uri(), position_ms: 0 },
        );
        assert!(state.position_at.is_none());

        apply_event(&mut state, PlayerEvent::Seeked { play_request_id: 1, track_id: uri(), position_ms: 1000 });
        assert!(state.position_at.is_none(), "A seek must not start the song clock during narration");
        assert!(apply_event(&mut state, PlayerEvent::NarrationEnded { play_request_id: 1, track_id: uri() }));
        assert!(!state.narrating);
        assert!(state.position_at.is_some());

        apply_event(&mut state, PlayerEvent::NarrationStarted { play_request_id: 1, track_id: uri() });
        apply_event(&mut state, PlayerEvent::TrackChanged { audio_item: Box::new(interlude()) });
        assert!(!state.narrating);
        apply_event(&mut state, PlayerEvent::NarrationStarted { play_request_id: 2, track_id: uri() });
        apply_event(&mut state, PlayerEvent::Stopped { play_request_id: 2, track_id: uri() });
        assert!(!state.narrating);
    }

    /// librespot reports the packet it has just read, which is ahead of the sound by the
    /// sink queue; the audible clock pulls it back, while seek positions stay as sent.
    #[test]
    fn the_reported_position_is_pulled_back_to_the_sound() {
        let mut changed =
            PlayerEvent::PositionChanged { play_request_id: 1, track_id: uri(), position_ms: 10_000 };
        pull_back_to_the_ear(&mut changed, 267);
        assert!(matches!(changed, PlayerEvent::PositionChanged { position_ms: 9_733, .. }));

        let mut correction =
            PlayerEvent::PositionCorrection { play_request_id: 1, track_id: uri(), position_ms: 10_000 };
        pull_back_to_the_ear(&mut correction, 267);
        assert!(matches!(correction, PlayerEvent::PositionCorrection { position_ms: 9_733, .. }));

        // A resume with audio already queued starts at the paused position minus the queue;
        // a fresh track starts at zero, where the saturation above keeps it.
        let mut playing = PlayerEvent::Playing { play_request_id: 1, track_id: uri(), position_ms: 5_000 };
        pull_back_to_the_ear(&mut playing, 267);
        assert!(matches!(playing, PlayerEvent::Playing { position_ms: 4_733, .. }));

        // A queue longer than the track position cannot push it below zero.
        let mut start = PlayerEvent::PositionChanged { play_request_id: 1, track_id: uri(), position_ms: 100 };
        pull_back_to_the_ear(&mut start, 500);
        assert!(matches!(start, PlayerEvent::PositionChanged { position_ms: 0, .. }));
    }

    #[test]
    fn each_loaded_track_has_a_new_history_sequence_but_seek_and_pause_do_not() {
        let item = interlude();
        let mut state = LocalState::default();
        for sequence in [1, 2] {
            assert!(apply_event(
                &mut state,
                PlayerEvent::TrackChanged {
                    audio_item: Box::new(item.clone())
                }
            ));
            assert_eq!(state.track_sequence, sequence);
            for event in [
                PlayerEvent::Playing {
                    play_request_id: sequence,
                    track_id: uri(),
                    position_ms: 0,
                },
                PlayerEvent::Paused {
                    play_request_id: sequence,
                    track_id: uri(),
                    position_ms: 20_000,
                },
                PlayerEvent::Seeked {
                    play_request_id: sequence,
                    track_id: uri(),
                    position_ms: 0,
                },
                PlayerEvent::Playing {
                    play_request_id: sequence,
                    track_id: uri(),
                    position_ms: 0,
                },
            ] {
                apply_event(&mut state, event);
                assert_eq!(state.track_sequence, sequence);
            }
        }
    }

    /// A track on repeat plays again with the same metadata, so only a
    /// seek tells media controls that the position went back to the start
    /// (#587). The position arrives with `Playing`, after `TrackChanged`.
    #[test]
    fn a_replay_of_the_same_track_reports_its_start_as_a_seek() {
        let mut state = LocalState::default();
        apply_event(
            &mut state,
            PlayerEvent::TrackChanged {
                audio_item: Box::new(interlude()),
            },
        );
        apply_event(
            &mut state,
            PlayerEvent::Playing {
                play_request_id: 1,
                track_id: uri(),
                position_ms: 0,
            },
        );
        let first_play = state.seek_sequence;
        apply_event(
            &mut state,
            PlayerEvent::PositionChanged {
                play_request_id: 1,
                track_id: uri(),
                position_ms: 39_900,
            },
        );

        apply_event(
            &mut state,
            PlayerEvent::TrackChanged {
                audio_item: Box::new(interlude()),
            },
        );
        assert_eq!(
            state.seek_sequence, first_play,
            "the start position is not known yet"
        );
        apply_event(
            &mut state,
            PlayerEvent::Playing {
                play_request_id: 2,
                track_id: uri(),
                position_ms: 0,
            },
        );
        assert_eq!(state.seek_sequence, first_play + 1);
        assert_eq!(state.position_ms, 0);

        apply_event(
            &mut state,
            PlayerEvent::Paused {
                play_request_id: 2,
                track_id: uri(),
                position_ms: 1_000,
            },
        );
        assert_eq!(state.seek_sequence, first_play + 1, "reported once");
    }
    #[test]
    fn position_interpolates_only_while_playing() {
        let mut state = LocalState {
            playback: Playback::Paused,
            position_ms: 5_000,
            position_at: Some(Instant::now() - Duration::from_secs(2)),
            ..LocalState::default()
        };
        assert_eq!(state.position_now(), 5_000);
        state.playback = Playback::Playing;
        assert!(state.position_now() >= 7_000);
    }

    #[test]
    fn loading_keeps_a_playing_state_visible() {
        let mut state = LocalState {
            playback: Playback::Playing,
            ..LocalState::default()
        };
        apply_event(
            &mut state,
            PlayerEvent::Loading {
                play_request_id: 1,
                track_id: uri(),
                position_ms: 0,
            },
        );
        assert_eq!(state.playback, Playback::Playing);
    }

    /// Every skip and end-of-track advance loads while the previous track
    /// still shows as playing. The load itself is carried by `loading`, so
    /// the button spinner follows the engine without flipping the transport.
    #[test]
    fn a_mid_song_load_marks_the_state_loading_until_it_starts() {
        let mut state = LocalState {
            playback: Playback::Playing,
            ..LocalState::default()
        };
        assert!(apply_event(
            &mut state,
            PlayerEvent::Loading {
                play_request_id: 2,
                track_id: uri(),
                position_ms: 30_000,
            },
        ));
        assert_eq!(state.playback, Playback::Playing);
        assert!(state.loading);

        apply_event(
            &mut state,
            PlayerEvent::Playing {
                play_request_id: 2,
                track_id: uri(),
                position_ms: 0,
            },
        );
        assert!(!state.loading);

        apply_event(
            &mut state,
            PlayerEvent::Loading {
                play_request_id: 3,
                track_id: uri(),
                position_ms: 0,
            },
        );
        assert!(state.loading);
        apply_event(
            &mut state,
            PlayerEvent::Stopped {
                play_request_id: 3,
                track_id: uri(),
            },
        );
        assert!(!state.loading);

        // A load that fails has no Playing to clear the spinner, so the
        // failure events must do it themselves.
        for failure in 4..=5 {
            apply_event(
                &mut state,
                PlayerEvent::Loading {
                    play_request_id: failure,
                    track_id: uri(),
                    position_ms: 0,
                },
            );
            assert!(state.loading);
            let failed = if failure == 4 {
                PlayerEvent::Unavailable {
                    play_request_id: failure,
                    track_id: uri(),
                }
            } else {
                PlayerEvent::AudioKeyUnavailable {
                    play_request_id: failure,
                    track_id: uri(),
                }
            };
            apply_event(&mut state, failed);
            assert!(!state.loading, "failure {failure} stops the spinner");
            assert!(state.error.is_some(), "failure {failure} reports why");
        }
    }

    #[test]
    fn replacing_a_playing_track_interrupts_queued_audio() {
        let playing = LocalState {
            playback: Playback::Playing,
            ..LocalState::default()
        };
        let stopped = LocalState::default();
        let load = PlayerCommand::Load(LoadSpec::default());

        assert!(command_interrupts_audio(&playing, &PlayerCommand::Next));
        assert!(command_interrupts_audio(&playing, &PlayerCommand::Previous));
        assert!(command_interrupts_audio(&playing, &load));
        assert!(!command_interrupts_audio(&stopped, &PlayerCommand::Next));
        assert!(!command_interrupts_audio(
            &playing,
            &PlayerCommand::Seek(10)
        ));
    }

    /// Spotify making this Connect device inactive must not be mistaken for
    /// the engine session ending. A later playlist load can activate the same
    /// Spirc instance; marking it disconnected makes the UI hold that load
    /// forever while waiting for a reconnect that will never happen.
    #[test]
    fn an_inactive_connect_device_keeps_its_engine_session() {
        let mut state = LocalState {
            connected: true,
            active_client: "Materialfy".into(),
            ..LocalState::default()
        };

        assert!(apply_event(
            &mut state,
            PlayerEvent::SessionDisconnected {
                connection_id: "connection".into(),
                user_name: "listener".into(),
            },
        ));

        assert!(state.connected, "the Spotify session is still usable");
        assert!(state.active_client.is_empty());
    }

    #[test]
    fn a_rejected_audio_key_has_its_own_error() {
        let mut state = LocalState::default();

        assert!(apply_event(
            &mut state,
            PlayerEvent::AudioKeyUnavailable {
                play_request_id: 1,
                track_id: uri(),
            },
        ));
        assert_eq!(
            state.error.as_deref(),
            Some(AUDIO_KEY_REFUSED)
        );
    }

    #[test]
    fn repeat_cycles_and_maps() {
        assert_eq!(RepeatMode::Off.next(), RepeatMode::Context);
        assert_eq!(RepeatMode::Track.next(), RepeatMode::Off);
        assert_eq!(RepeatMode::from_api("track"), RepeatMode::Track);
        assert_eq!(RepeatMode::Context.api_name(), "context");
    }

    #[test]
    fn device_id_is_stable_hex() {
        let config = EngineConfig {
            buffer_ms: crate::engine::sink::DEFAULT_BUFFER_MS,
            tap: AudioTap::new(),
            eq: crate::engine::eq::shared(),
            device_name: "Materialfy".into(),
            bitrate_kbps: 320,
            normalisation: false,
            autoplay: true,
            gapless: true,
            backend: None,
            audio_device: None,
            initial_volume: 1,
            volume_dir: PathBuf::new(),
            audio_cache_dir: None,
            audio_cache_limit: None,
            proxy: sf_auth::ProxyConfig::Off,
            observer_only: false,
            soloist: None,
        };
        let id = config.device_id();
        assert_eq!(id.len(), 40);
        assert_eq!(id, config.device_id());
    }

    /// A track that was playing or paused is remembered with its position;
    /// nothing is once playback has stopped.
    #[test]
    fn an_interrupted_track_is_remembered_with_its_position() {
        let mut state = LocalState {
            track: Some(LocalTrack {
                uri: "spotify:track:x".into(),
                duration_ms: 200_000,
                ..LocalTrack::default()
            }),
            playback: Playback::Playing,
            position_ms: 10_000,
            position_at: Some(Instant::now()),
            ..LocalState::default()
        };
        let resume = state.interrupted().expect("playing");
        assert_eq!(resume.uri, "spotify:track:x");
        assert!(resume.playing);
        assert!(resume.position_ms >= 10_000);
        state.playback = Playback::Paused;
        assert!(!state.interrupted().expect("paused").playing);
        state.playback = Playback::Stopped;
        assert!(state.interrupted().is_none());
        state.playback = Playback::Playing;
        state.track = None;
        assert!(state.interrupted().is_none());
    }

    /// The next engine starts at the level set last, exactly.
    #[test]
    fn an_engine_is_heard_at_the_level_set_last() {
        let set_here = 3276;
        assert_eq!(Heard::at(set_here).level(), set_here);
    }

    /// librespot завершает процесс на не-Premium аккаунте, поэтому известный Free-аккаунт
    /// отсекается до подключения; неизвестный тип пропускается (его проверяет вход).
    #[test]
    fn only_a_known_free_account_is_refused_before_connecting() {
        note_account_product(None);
        assert!(playback_allowed());
        note_account_product(Some("Premium"));
        assert!(playback_allowed());
        note_account_product(Some("free"));
        assert!(!playback_allowed());
        note_account_product(Some("open"));
        assert!(!playback_allowed());
        note_account_product(None);
        assert!(playback_allowed());
    }

    #[test]
    fn connect_errors_read_for_the_interface() {
        let bad = anyhow!("Login failed with reason: BadCredentials");
        assert!(friendly_connect_error(&bad).starts_with("Spotify didn't accept"));
        let premium = anyhow!("account needs premium");
        assert_eq!(friendly_connect_error(&premium), PREMIUM_REQUIRED);
        let dns = anyhow!("failed to resolve ap");
        assert!(friendly_connect_error(&dns).starts_with("Couldn't reach Spotify"));
        let timeout = anyhow!("Websocket couldn't be started because: Deadline expired before operation could complete {{ timed out }}");
        assert_eq!(friendly_connect_error(&timeout), CONNECT_TIMED_OUT);
        let other = anyhow!("something else");
        assert_eq!(friendly_connect_error(&other), "something else");
    }

    #[tokio::test]
    async fn a_connect_that_outlives_its_deadline_gives_up() {
        let slow = with_deadline(Duration::from_millis(20), std::future::pending::<()>()).await;
        assert!(slow.is_err());
        let quick = with_deadline(Duration::from_secs(5), async { 7 }).await;
        assert_eq!(quick.unwrap(), 7);
    }
    /// Прокси из настроек доходит до librespot: его HTTP-клиент идёт к Spotify через CONNECT.
    #[tokio::test]
    async fn librespot_http_client_sends_connect_through_an_http_proxy() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = proxy.local_addr().unwrap();
        let proxy_thread = std::thread::spawn(move || {
            let (mut client, _) = proxy.accept().unwrap();
            client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut buf = [0u8; 4096];
            let n = client.read(&mut buf).unwrap_or(0);
            let _ = client.write_all(b"HTTP/1.1 200 Connection Established

");
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });

        let config = sf_auth::ProxyConfig::from_parts(
            sf_auth::ProxyMode::Http,
            "127.0.0.1",
            &address.port().to_string(),
            "",
            "",
        )
        .unwrap();
        let proxy_url = config.librespot_url().expect("an HTTP proxy without a password is available to the engine");
        let client = librespot_core::http_client::HttpClient::new(Some(&proxy_url));
        let request = http::Request::builder()
            .method("GET")
            .uri("https://apresolve.spotify.com/")
            .body(Default::default())
            .unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(5), client.request(request)).await;
        let seen = proxy_thread.join().unwrap();
        assert!(
            seen.to_ascii_uppercase().contains("CONNECT") && seen.contains("apresolve.spotify.com"),
            "librespot must go through the proxy, got {seen:?}"
        );
    }

    /// Аудио с CDN часто по http://: через прокси и оно идёт туннелем CONNECT, а не «GET http://…» —
    /// его многие прокси не пропускают, и треки не грузились, хотя страницы работали.
    #[tokio::test]
    async fn plain_http_audio_is_tunnelled_through_the_proxy() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = proxy.local_addr().unwrap();
        let proxy_thread = std::thread::spawn(move || {
            let (mut client, _) = proxy.accept().unwrap();
            client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut buf = [0u8; 4096];
            let n = client.read(&mut buf).unwrap_or(0);
            let _ = client.write_all(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n");
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });

        let config = sf_auth::ProxyConfig::from_parts(
            sf_auth::ProxyMode::Http,
            "127.0.0.1",
            &address.port().to_string(),
            "",
            "",
        )
        .unwrap();
        let proxy_url = config.librespot_url().unwrap();
        let client = librespot_core::http_client::HttpClient::new(Some(&proxy_url));
        let request = http::Request::builder()
            .method("GET")
            .uri("http://audio4-fa.scdn.co/audio/0123")
            .body(Default::default())
            .unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(5), client.request(request)).await;
        let seen = proxy_thread.join().unwrap();
        assert!(
            seen.starts_with("CONNECT audio4-fa.scdn.co:80 HTTP/1.1"),
            "plain-HTTP audio must be tunnelled, got {seen:?}"
        );
    }

    /// HTTP-прокси с логином: движок не отказывается от него, а отдаёт логин в Proxy-Authorization.
    #[tokio::test]
    async fn librespot_authenticates_to_an_http_proxy_with_a_login() {
        use base64::Engine as _;
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = proxy.local_addr().unwrap();
        let proxy_thread = std::thread::spawn(move || {
            let (mut client, _) = proxy.accept().unwrap();
            client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut buf = [0u8; 4096];
            let n = client.read(&mut buf).unwrap_or(0);
            let _ = client.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n");
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });

        let config = sf_auth::ProxyConfig::from_parts(
            sf_auth::ProxyMode::Http,
            "127.0.0.1",
            &address.port().to_string(),
            "alice",
            "s3cret:pass",
        )
        .unwrap();
        assert!(config.engine_unsupported().is_none());
        let proxy_url = config.librespot_url().expect("an HTTP proxy with a login is available to the engine");
        let client = librespot_core::http_client::HttpClient::new(Some(&proxy_url));
        let request = http::Request::builder()
            .method("GET")
            .uri("https://apresolve.spotify.com/")
            .body(Default::default())
            .unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(5), client.request(request)).await;
        let seen = proxy_thread.join().unwrap();
        let login = base64::engine::general_purpose::STANDARD.encode("alice:s3cret:pass");
        assert!(
            seen.contains(&format!("Basic {login}")),
            "the proxy login must go out as Proxy-Authorization, got {seen:?}"
        );
    }
}
