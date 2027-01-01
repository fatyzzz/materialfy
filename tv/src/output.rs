//! Audio output through SDL. librespot's sink doesn't work here: it calls sdl2::init on the player's thread,
//! and SDL is already open on the window's thread.
use std::collections::VecDeque;
use std::ffi::CStr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use librespot_playback::audio_backend::{Sink, SinkError, SinkResult};
use librespot_playback::config::PlaybackReport;
use librespot_playback::convert::Converter;
use librespot_playback::decoder::AudioPacket;
use librespot_playback::{NUM_CHANNELS, SAMPLE_RATE};
use sdl2::sys;

use crate::settings::{Settings, Item};
use crate::crossfade::{Moment, Crossfade};

/// Half a second queued: survives a hiccup in the TV's Wi-Fi without delaying pause too much.
const MAX_QUEUE_BYTES: u32 = SAMPLE_RATE * NUM_CHANNELS as u32 * 2 / 2;

const BYTES_PER_MS: u32 = SAMPLE_RATE * NUM_CHANNELS as u32 * 2 / 1000;

/// While waiting for the next song the speaker is fed little by little, so there is some ending left to mix.
const MIN_QUEUE_MS: u32 = 250;
const PIECE_MS: u32 = 100;

/// Position of the song coming out of the speaker now: the player runs ahead by what is queued.
#[derive(Clone, Default)]
pub struct Clock(Arc<Mutex<Option<(u32, Instant)>>>, Arc<Mutex<Volumes>>, Arc<Mixer>);

/// What the screen changes in the sound without restarting the player.
#[derive(Default)]
struct Mixer {
    crossfade_ms: AtomicU32,
    /// someone skipped: the kept ending of the song is dropped
    cut_short: AtomicBool,
    dj_voice: Arc<AtomicBool>,
}

/// Volume of each packet and when it comes out of the speaker.
type Volumes = VecDeque<(Instant, f32)>;
const MAX_VOLUMES: usize = 128;

impl Clock {
    pub fn fit_rows(&self, settings: &Settings) {
        self.2.crossfade_ms.store(settings.crossfade_ms(), Ordering::Relaxed);
        self.2.dj_voice.store(settings.is_on(Item::DjVoice), Ordering::Relaxed);
    }

    /// librespot looks at this on every track change.
    pub fn dj_voice(&self) -> Arc<AtomicBool> {
        self.2.dj_voice.clone()
    }

    pub fn cut_short(&self) {
        self.2.cut_short.store(true, Ordering::Relaxed);
    }

    fn adjust_by(&self, position_now: Option<u32>) {
        *self.0.lock().unwrap() = position_now.map(|p| (p, Instant::now()));
    }

    pub fn stop_all(&self) {
        self.adjust_by(None);
    }

    fn note_volume(&self, in_ms: u32, volume: f32) {
        let mut volumes = self.1.lock().unwrap();
        volumes.push_back((Instant::now() + Duration::from_millis(in_ms.into()), volume));
        // nobody reads it with the screen idle
        if volumes.len() > MAX_VOLUMES {
            volumes.pop_front();
        }
    }

    /// Average volume, from 0 to 1, of what is heard now.
    pub fn volume(&self) -> f32 {
        let mut volumes = self.1.lock().unwrap();
        let now = Instant::now();
        let passed = volumes.partition_point(|(at, _)| *at <= now);
        volumes.drain(..passed.saturating_sub(1));
        volumes.front().filter(|(at, _)| *at <= now && now - *at < Duration::from_millis(300)).map_or(0.0, |(_, v)| *v)
    }

    /// None: nothing coming out (stopped, changing songs).
    pub fn position_now(&self) -> Option<u32> {
        let (position, at) = (*self.0.lock().unwrap())?;
        let elapsed = at.elapsed();
        (elapsed < Duration::from_secs(1)).then(|| position + elapsed.as_millis() as u32)
    }
}

/// The player's output, 0 until it opens. LG gives one per app: Wrapped borrows this one while the player is paused.
pub static OPENED: AtomicU32 = AtomicU32::new(0);

pub struct SdlOutput {
    device_id: sys::SDL_AudioDeviceID,
    report: Arc<PlaybackReport>,
    clock: Clock,
    crossfade: Crossfade,
}

fn sdl_error() -> String {
    // SAFETY: SDL_GetError always returns a valid C string
    unsafe { CStr::from_ptr(sys::SDL_GetError()) }.to_string_lossy().into_owned()
}

impl SdlOutput {
    pub fn new(report: Arc<PlaybackReport>, clock: Clock) -> Self {
        Self { device_id: 0, report, clock, crossfade: Crossfade::default() }
    }
}

impl Sink for SdlOutput {
    fn start(&mut self) -> SinkResult<()> {
        crate::preview::stop();
        if self.device_id == 0 {
            // SAFETY: a zeroed SDL_AudioSpec is valid (null callback = queue mode)
            let mut format: sys::SDL_AudioSpec = unsafe { std::mem::zeroed() };
            format.freq = SAMPLE_RATE as i32;
            format.format = sys::AUDIO_S16LSB as u16;
            format.channels = NUM_CHANNELS;
            format.samples = 2048;
            // SAFETY: SDL's audio was started in main and `format` lives through the call
            self.device_id =
                unsafe { sys::SDL_OpenAudioDevice(std::ptr::null(), 0, &format, std::ptr::null_mut(), 0) };
            if self.device_id == 0 {
                return Err(SinkError::ConnectionRefused(sdl_error()));
            }
            OPENED.store(self.device_id, Ordering::Relaxed);
            log::info!("audio output open: {SAMPLE_RATE} Hz, {NUM_CHANNELS} channels");
        }
        // SAFETY: device opened right above
        unsafe { sys::SDL_PauseAudioDevice(self.device_id, 0) };
        Ok(())
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.clock.adjust_by(None);
        // SAFETY: id 0 is ignored by SDL
        unsafe {
            sys::SDL_PauseAudioDevice(self.device_id, 1);
            sys::SDL_ClearQueuedAudio(self.device_id);
        }
        Ok(())
    }

    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        let sample_list = packet.samples().map_err(|e| SinkError::OnWrite(e.to_string()))?;
        let pcm = converter.f64_to_s16(sample_list);
        let total_of: f64 = sample_list.iter().step_by(4).map(|a| a * a).sum();
        let volume = (total_of / sample_list.len().div_ceil(4).max(1) as f64).sqrt() as f32;
        if self.clock.2.cut_short.swap(false, Ordering::Relaxed) {
            self.crossfade.cut_short();
        }
        let dot = Moment {
            track: self.report.track.load(Ordering::Relaxed),
            position_now: self.report.position_ms.load(Ordering::Relaxed),
            duration_ms: self.report.duration_ms.load(Ordering::Relaxed),
            next_follows: self.report.next_ready.load(Ordering::Relaxed),
            talking: self.report.narrating.load(Ordering::Relaxed),
        };
        let mut pcm = self.crossfade.pass_through(pcm, dot, self.clock.2.crossfade_ms.load(Ordering::Relaxed));
        if pcm.is_empty() {
            // SAFETY: id opened in start
            if unsafe { sys::SDL_GetQueuedAudioSize(self.device_id) } / BYTES_PER_MS > MIN_QUEUE_MS {
                return Ok(());
            }
            pcm = self.crossfade.take_ahead(PIECE_MS);
        }
        // SAFETY: the pointer and the size are the Vec's above; SDL copies before returning
        unsafe {
            while sys::SDL_GetQueuedAudioSize(self.device_id) > MAX_QUEUE_BYTES {
                if sys::SDL_GetAudioDeviceStatus(self.device_id) == sys::SDL_AudioStatus::SDL_AUDIO_STOPPED {
                    return Err(SinkError::NotConnected("the TV closed the audio output".into()));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let in_queue = sys::SDL_GetQueuedAudioSize(self.device_id) / BYTES_PER_MS;
            self.clock.adjust_by(self.report.position_ms.load(Ordering::Relaxed).checked_sub(in_queue + self.crossfade.kept_ms()));
            self.clock.note_volume(in_queue, volume);
            if sys::SDL_QueueAudio(self.device_id, pcm.as_ptr().cast(), (pcm.len() * 2) as u32) != 0 {
                return Err(SinkError::OnWrite(sdl_error()));
            }
        }
        Ok(())
    }
}

impl Drop for SdlOutput {
    fn drop(&mut self) {
        crate::preview::stop();
        OPENED.store(0, Ordering::Relaxed);
        // SAFETY: id 0 is ignored by SDL
        unsafe { sys::SDL_CloseAudioDevice(self.device_id) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_waits_its_turn_in_the_queue() {
        let clock = Clock::default();
        clock.note_volume(0, 0.3);
        clock.note_volume(60_000, 0.9);
        assert!((clock.volume() - 0.3).abs() < 0.001, "what is still queued doesn't count");
    }
}
