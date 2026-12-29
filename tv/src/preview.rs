//! The music behind Wrapped: 30 s pieces in mp3, outside the player and the play count.
use std::io::Cursor;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result, anyhow};
use librespot_playback::SAMPLE_RATE;
use sdl2::sys;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// quieter than a song: it plays behind text
const LEVEL: f32 = 0.5;
/// repeats when less than this is left in the queue, in bytes (2 s)
const NEARLY_OVER: u32 = SAMPLE_RATE * 4 * 2;

struct Playing {
    output: sys::SDL_AudioDeviceID,
    /// the player's goes back to it silent; ours closes
    borrowed: bool,
    pcm: Vec<i16>,
}

struct Deck {
    /// the last request; empty is silence
    wanted: String,
    playing: Option<Playing>,
}

static DECK: Mutex<Deck> = Mutex::new(Deck { wanted: String::new(), playing: None });

impl Drop for Playing {
    fn drop(&mut self) {
        // SAFETY: id opened in `open`; if it is the player's and already closed, SDL ignores the id
        unsafe {
            if self.borrowed {
                sys::SDL_PauseAudioDevice(self.output, 1);
                sys::SDL_ClearQueuedAudio(self.output);
            } else {
                sys::SDL_CloseAudioDevice(self.output);
            }
        }
    }
}

pub fn stop() {
    let mut deck = DECK.lock().unwrap();
    deck.wanted.clear();
    deck.playing = None;
}

/// A new request silences what was playing; the sound comes once downloaded.
pub fn want(url: &str) {
    let mut deck = DECK.lock().unwrap();
    if deck.wanted != url {
        deck.wanted = url.to_owned();
        deck.playing = None;
    }
}

/// Called by the screen now and then: the piece starts over before it ends.
pub fn keep_going() {
    if let Some(t) = &DECK.lock().unwrap().playing {
        // SAFETY: id opened in `open`
        if unsafe { sys::SDL_GetQueuedAudioSize(t.output) } < NEARLY_OVER {
            enqueue(t);
        }
    }
}

fn enqueue(t: &Playing) {
    // SAFETY: pointer and size are from the same Vec; SDL copies before returning
    unsafe { sys::SDL_QueueAudio(t.output, t.pcm.as_ptr().cast(), (t.pcm.len() * 2) as u32) };
}

fn open() -> Result<(sys::SDL_AudioDeviceID, bool)> {
    let from_player = crate::output::OPENED.load(Ordering::Relaxed);
    if from_player != 0 {
        return Ok((from_player, true));
    }
    // SAFETY: a zeroed SDL_AudioSpec is valid (no callback, queue mode) and lives through the call
    let output = unsafe {
        let mut format: sys::SDL_AudioSpec = std::mem::zeroed();
        (format.freq, format.format, format.channels, format.samples) = (SAMPLE_RATE as i32, sys::AUDIO_S16LSB as u16, 2, 2048);
        sys::SDL_OpenAudioDevice(std::ptr::null(), 0, &format, std::ptr::null_mut(), 0)
    };
    if output == 0 { Err(anyhow!("the TV didn't open the audio output")) } else { Ok((output, false)) }
}

/// mp3 → stereo s16 at the player's rate.
fn decode(mp3: Vec<u8>) -> Result<Vec<i16>> {
    let source = MediaSourceStream::new(Box::new(Cursor::new(mp3)), MediaSourceStreamOptions::default());
    let mut format = symphonia::default::get_probe().format(Hint::new().with_extension("mp3"), source, &FormatOptions::default(), &MetadataOptions::default())?.format;
    let track = format.default_track().context("mp3 without sound")?.clone();
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let (mut pcm, mut rate_hz) = (Vec::new(), SAMPLE_RATE);
    while let Ok(packet) = format.next_packet() {
        let Ok(frame) = decoder.decode(&packet) else { continue };
        let shape = *frame.spec();
        rate_hz = shape.rate;
        let mut samples = SampleBuffer::<f32>::new(frame.capacity() as u64, shape);
        samples.copy_interleaved_ref(frame);
        for pair in samples.samples().chunks_exact(shape.channels.count().max(1)) {
            pcm.extend([pair[0], *pair.get(1).unwrap_or(&pair[0])].map(|a| (a.clamp(-1.0, 1.0) * LEVEL * f32::from(i16::MAX)) as i16));
        }
    }
    if pcm.is_empty() {
        return Err(anyhow!("empty mp3"));
    }
    if rate_hz != SAMPLE_RATE {
        // nearest neighbor is enough for a quiet background
        let frames = (pcm.len() / 2) as u64;
        pcm = (0..frames * u64::from(SAMPLE_RATE) / u64::from(rate_hz)).flat_map(|i| {
            let from = ((i * u64::from(rate_hz) / u64::from(SAMPLE_RATE)).min(frames - 1) * 2) as usize;
            [pcm[from], pcm[from + 1]]
        }).collect();
    }
    Ok(pcm)
}

/// Downloads and plays it, if it is still the wanted one when ready.
pub async fn play(http: &reqwest::Client, url: String) -> Result<()> {
    let mp3 = http.get(&url).send().await?.error_for_status()?.bytes().await?.to_vec();
    let pcm = tokio::task::spawn_blocking(move || decode(mp3)).await??;
    let mut deck = DECK.lock().unwrap();
    if deck.wanted != url {
        return Ok(());
    }
    let (output, borrowed) = open()?;
    let playing = Playing { output, borrowed, pcm };
    enqueue(&playing);
    // SAFETY: id opened just above
    unsafe { sys::SDL_PauseAudioDevice(playing.output, 0) };
    deck.playing = Some(playing);
    Ok(())
}
