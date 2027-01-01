//! A short piece of a song (Spotify's 30-second previews) on its own output, next to the player and outside its
//! queue, history and play reports. One at a time: a new one replaces the last.
use std::io::Cursor;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rodio::Source;

use crate::engine::sink::{PreviewOutput, open_preview};

/// Quieter than a song: it plays behind text.
const LEVEL: f32 = 0.6;
const FADE_IN: Duration = Duration::from_millis(400);

struct Playing {
    _device: PreviewOutput,
    sink: rodio::Sink,
}

static PLAYING: Mutex<Option<Playing>> = Mutex::new(None);

pub fn stop() {
    PLAYING.lock().unwrap_or_else(PoisonError::into_inner).take();
}

/// Plays an mp3 over and over until `stop`, at `volume` of 0…1.
pub fn play(mp3: Vec<u8>, volume: f32) -> Result<(), String> {
    let decoder = rodio::Decoder::try_from(Cursor::new(mp3)).map_err(|error| error.to_string())?;
    let mut playing = PLAYING.lock().unwrap_or_else(PoisonError::into_inner);
    if playing.is_none() {
        let (device, mixer) = open_preview()?;
        *playing = Some(Playing { _device: device, sink: rodio::Sink::connect_new(&mixer) });
    }
    if let Some(playing) = playing.as_ref() {
        playing.sink.clear();
        playing.sink.set_volume(volume.clamp(0.0, 1.0) * LEVEL);
        playing.sink.append(decoder.buffered().repeat_infinite().fade_in(FADE_IN));
        playing.sink.play();
    }
    Ok(())
}
