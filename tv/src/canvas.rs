//! Canvas: the short video Spotify puts behind some songs.
//! A weak TV can't decode this live (the 2018 LG does 9 to 21 frames per second), so it is decoded once,
//! slowly and off the screen thread, and only the middle band is kept, which is what a landscape screen shows.
//! The first lap already shows while the frames come out; on a slow TV it runs in slow motion.
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, ensure};
use mp4::{Mp4Reader, TrackType};
use openh264::OpenH264API;
use openh264::decoder::{DecodedYUV, Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource;
use sdl2::pixels::PixelFormatEnum;
use sdl2::rect::Rect;
use sdl2::render::{BlendMode, Texture};

use crate::drawing::Painter;

/// Stored frames: the LG has about 110 MB left with everything open.
const MAX_MEMORY: usize = if cfg!(webos) { 34 << 20 } else { 120 << 20 };
const MAX_WIDTH: usize = if cfg!(webos) { 640 } else { 1080 };
const MIN_WIDTH: usize = 320;
/// Anything bigger is not a Canvas.
const MAX_DURATION: Duration = Duration::from_secs(20);
/// With this many ready the video fades in.
const ENOUGH_TO_START: usize = 6;

/// Y, U and V in sequence, already at the stored size.
type Frame = Vec<u8>;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Measure {
    width: usize,
    height: usize,
    /// keeps one frame out of this many; only above 1 for a video that is too long
    step: usize,
}

impl Measure {
    /// 16:9 band from the middle of the video, shrunk until it fits in memory.
    fn from(width: usize, frames: usize) -> Self {
        let mut width = width.min(MAX_WIDTH) & !15;
        let mut step = 1;
        loop {
            let height = (width * 9 / 16) & !1;
            let measure = Self { width, height, step };
            if measure.bytes() * frames.div_ceil(step) <= MAX_MEMORY {
                return measure;
            }
            if width - 16 >= MIN_WIDTH { width -= 16 } else { step += 1 }
        }
    }

    fn bytes(self) -> usize {
        self.width * self.height * 3 / 2
    }
}

struct Loaded {
    measure: Measure,
    frames: Vec<Frame>,
    lap_s: f32,
    /// frames the whole video should give; becomes the exact count at the end
    expected: usize,
    finished: bool,
}

pub struct Canvas {
    pub uri: String,
    ready: Arc<Mutex<Option<Loaded>>>,
    stop_all: Arc<AtomicBool>,
    /// the current frame and the next one, with their numbers
    textures: Vec<(Texture, usize)>,
    time_s: f32,
    /// fading in, from 0 to 1
    pub visible: f32,
    born: Instant,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        self.stop_all.store(true, Ordering::Relaxed);
    }
}

impl Canvas {
    pub fn new_value(uri: String, mp4: Arc<Vec<u8>>) -> Self {
        let (ready, stop_all) = (Arc::new(Mutex::new(None)), Arc::new(AtomicBool::new(false)));
        let (deliver, stopped_at) = (ready.clone(), stop_all.clone());
        let thread = std::thread::Builder::new().name("canvas".into()).spawn(move || {
            yield_priority();
            let started = Instant::now();
            match decode_video(&mp4, &stopped_at, &deliver) {
                Ok(frames) => log::info!("canvas: {frames} frames in {:?}", started.elapsed()),
                Err(e) => {
                    // halfway through it would freeze on the last frame
                    *deliver.lock().unwrap() = None;
                    log::info!("canvas: {e:#}");
                }
            }
        });
        if let Err(e) = thread {
            log::warn!("no thread for the canvas: {e}");
        }
        Self { uri, ready, stop_all, textures: Vec::new(), time_s: 0.0, visible: 0.0, born: Instant::now() }
    }

    /// The GPU forgot everything.
    pub fn forget(&mut self) {
        self.textures.clear();
    }

    /// Covers the screen. true: a video is moving and the screen needs frames.
    pub fn draw_frame(&mut self, p: &mut Painter, dt: f32, playing: bool, alpha: f32) -> Result<bool> {
        let ready = self.ready.clone();
        let ready = ready.lock().unwrap();
        let Some(video) = ready.as_ref().filter(|v| v.finished || v.frames.len() >= ENOUGH_TO_START.min(v.expected)) else { return Ok(false) };
        if playing {
            self.time_s += dt;
            if video.finished {
                self.time_s %= video.lap_s;
            } else {
                // waits for the next frame instead of going back to the start
                let until = (video.frames.len() - 1) as f32 / video.expected as f32 * video.lap_s;
                self.time_s = self.time_s.min(until);
            }
        }
        if self.visible == 0.0 {
            log::info!("canvas: showed up in {:?}", self.born.elapsed());
        }
        self.visible = (self.visible + dt * 1.6).min(1.0);
        let total = if video.finished { video.frames.len() } else { video.expected };
        let place = self.time_s / video.lap_s * total as f32;
        let current = (place as usize).min(video.frames.len() - 1);
        let next_frame = (current + 1) % video.frames.len();
        let full_height = p.fullscreen();
        self.copy_scaled(p, video, current, full_height, alpha * self.visible)?;
        // the next one fades in on top: fewer frames look like all of them
        // with every frame there is no need, and it would leave ghosts in fast scenes
        let blend = if video.measure.step > 1 { place.fract() } else { 0.0 };
        if blend > 0.02 {
            self.copy_scaled(p, video, next_frame, full_height, alpha * self.visible * blend)?;
        }
        Ok(playing)
    }

    fn copy_scaled(&mut self, p: &mut Painter, video: &Loaded, number: usize, full_height: Rect, alpha: f32) -> Result<()> {
        let Measure { width, height, .. } = video.measure;
        let slot = match self.textures.iter().position(|(_, n)| *n == number) {
            Some(slot) => slot,
            None => {
                if self.textures.len() < 2 {
                    let mut texture = p.creator().create_texture_streaming(PixelFormatEnum::IYUV, width as u32, height as u32)?;
                    texture.set_blend_mode(BlendMode::Blend);
                    self.textures.push((texture, usize::MAX));
                } else {
                    // the oldest is always the first
                    self.textures.swap(0, 1);
                }
                let slot = self.textures.len() - 1;
                let (y, tail) = video.frames[number].split_at(width * height);
                let (u, v) = tail.split_at(tail.len() / 2);
                self.textures[slot].0.update_yuv(None, y, width, u, width / 2, v, width / 2)?;
                self.textures[slot].1 = number;
                slot
            }
        };
        p.copy_scaled(&mut self.textures[slot].0, fill(full_height, width as i32, height as i32), alpha)
    }
}

/// The smallest rectangle with the video's proportions that covers the whole screen.
fn fill(screen: Rect, width: i32, height: i32) -> Rect {
    let (l, a) = (screen.width() as i32, screen.height() as i32);
    let (nl, na) = if l * height > a * width { (l, l * height / width) } else { (a * width / height, a) };
    Rect::new(screen.x + (l - nl) / 2, screen.y + (a - na) / 2, nl as u32, na as u32)
}

/// Sound and screen come first.
fn yield_priority() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        unsafe extern "C" {
            fn setpriority(which: std::ffi::c_int, who: u32, priority: std::ffi::c_int) -> std::ffi::c_int;
        }
        // SAFETY: only changes the priority of this thread (PRIO_PROCESS 0, on Linux, is the calling thread)
        unsafe { setpriority(0, 0, 5) };
    }
}

/// Hands over each frame as soon as it is out. Returns how many there were.
fn decode_video(mp4: &[u8], stop_all: &AtomicBool, deliver: &Mutex<Option<Loaded>>) -> Result<usize> {
    let mut reader = Mp4Reader::read_header(Cursor::new(mp4), mp4.len() as u64)?;
    let track = reader.tracks().values().find(|t| t.track_type().is_ok_and(|t| t == TrackType::Video)).context("mp4 without video")?;
    let (id, total, duration) = (track.track_id(), track.sample_count(), track.duration());
    ensure!(total > 0 && !duration.is_zero() && duration <= MAX_DURATION, "{duration:?} video with {total} frames");
    let measure = Measure::from(usize::from(track.width()), total as usize);
    let mut h264 = [&[0, 0, 0, 1], track.sequence_parameter_set()?, &[0, 0, 0, 1], track.picture_parameter_set()?].concat();
    // without NoFlush, videos with B-frames lose almost everything
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    let mut h264_decoder = Decoder::with_api_config(OpenH264API::from_source(), config).map_err(|e| anyhow!("{e}"))?;
    let expected = (total as usize).div_ceil(measure.step);
    *deliver.lock().unwrap() = Some(Loaded { measure, frames: Vec::with_capacity(expected), lap_s: duration.as_secs_f32(), expected, finished: false });
    let mut seen_list = 0;
    let mut store_result = |frame: &DecodedYUV| {
        if seen_list % measure.step == 0 {
            // shrinks before locking: the screen uses the same lock
            let small = shrink(frame, measure);
            if let Some(video) = deliver.lock().unwrap().as_mut() {
                video.frames.push(small);
            }
        }
        seen_list += 1;
    };
    for sample in 1..=total {
        ensure!(!stop_all.load(Ordering::Relaxed), "the song changed");
        let Some(sample) = reader.read_sample(id, sample)? else { continue };
        with_markers(&sample.bytes, &mut h264);
        if let Some(frame) = h264_decoder.decode(&h264).map_err(|e| anyhow!("{e}"))? {
            store_result(&frame);
        }
        h264.clear();
    }
    for frame in h264_decoder.flush_remaining().map_err(|e| anyhow!("{e}"))? {
        store_result(&frame);
    }
    let mut deliver = deliver.lock().unwrap();
    let video = deliver.as_mut().context("video gone")?;
    let how_many = video.frames.len();
    // releases the lock before the error: the caller locks again to clean up
    video.finished = how_many > 1;
    drop(deliver);
    ensure!(how_many > 1, "video without frames");
    Ok(how_many)
}

/// mp4 puts the size before each piece; the decoder wants a marker.
fn with_markers(mut sample: &[u8], h264: &mut Vec<u8>) {
    while let Some((size, tail)) = sample.split_first_chunk::<4>() {
        let size = (u32::from_be_bytes(*size) as usize).min(tail.len());
        h264.extend([0, 0, 0, 1]);
        h264.extend(&tail[..size]);
        sample = &tail[size..];
    }
}

/// Middle band, shrunk, of the three planes.
fn shrink(frame: &DecodedYUV, measure: Measure) -> Frame {
    let (width, height) = frame.dimensions();
    let (step_y, step_u, step_v) = frame.strides();
    let mut output = Vec::with_capacity(measure.bytes());
    plane(frame.y(), step_y, (width, height), (measure.width, measure.height), &mut output);
    for (color, step) in [(frame.u(), step_u), (frame.v(), step_v)] {
        plane(color, step, (width / 2, height / 2), (measure.width / 2, measure.height / 2), &mut output);
    }
    output
}

fn plane(origin: &[u8], step: usize, (width, height): (usize, usize), (new_w, new_h): (usize, usize), output: &mut Vec<u8>) {
    // a landscape video has spare sides, a portrait one has spare top and bottom
    let (used_w, used_h) = if width * new_h > height * new_w { (height * new_w / new_h, height) } else { (width, width * new_h / new_w) };
    let (x0, y0) = ((width - used_w) / 2, (height - used_h) / 2);
    for y in 0..new_h {
        let (from, until) = (y0 + y * used_h / new_h, y0 + ((y + 1) * used_h / new_h).max(y * used_h / new_h + 1));
        for x in 0..new_w {
            let (left_side, right_side) = (x0 + x * used_w / new_w, x0 + ((x + 1) * used_w / new_w).max(x * used_w / new_w + 1));
            let (mut total_of, mut how_many) = (0u32, 0u32);
            for line in from..until.min(height) {
                for &dot in &origin[line * step + left_side..line * step + right_side.min(width)] {
                    total_of += u32::from(dot);
                    how_many += 1;
                }
            }
            output.push((total_of / how_many.max(1)) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_what_fits_in_memory() {
        for (width, frames) in [(498, 200), (720, 192), (1080, 480), (300, 9000)] {
            let measure = Measure::from(width, frames);
            assert!(measure.bytes() * frames.div_ceil(measure.step) <= MAX_MEMORY, "{measure:?}");
            assert_eq!((measure.width % 16, measure.height % 2), (0, 0));
        }
    }

    #[test]
    fn keeps_the_middle_of_a_portrait_video() {
        // 4x8, each row holding its own number; the middle 4x2 band is left
        let origin: Vec<u8> = (0..8).flat_map(|l| [l; 4]).collect();
        let mut output = Vec::new();
        plane(&origin, 4, (4, 8), (4, 2), &mut output);
        assert_eq!(output, [3, 3, 3, 3, 4, 4, 4, 4]);
    }

    #[test]
    fn covers_the_screen_at_any_aspect() {
        for (l, a) in [(1920, 1080), (1440, 1080), (2560, 1080)] {
            let full = fill(Rect::new(0, 0, l, a), 640, 360);
            assert!(full.x <= 0 && full.y <= 0 && full.right() >= l as i32 && full.bottom() >= a as i32, "{l}x{a} {full:?}");
        }
    }

    #[test]
    fn mp4_becomes_h264_with_markers() {
        let mut h264 = Vec::new();
        with_markers(&[0, 0, 0, 2, 7, 8, 0, 0, 0, 1, 9], &mut h264);
        assert_eq!(h264, [0, 0, 0, 1, 7, 8, 0, 0, 0, 1, 9]);
        with_markers(&[0, 0, 0, 99, 1], &mut h264);
        assert_eq!(h264.len(), 16, "a lying size doesn't go past the end");
    }
}
