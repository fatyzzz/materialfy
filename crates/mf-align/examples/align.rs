//! Times the words of a song whose lyrics only have line times:
//!
//! ```sh
//! ffmpeg -i song.mp3 -ac 1 -ar 16000 -f f32le song.pcm
//! cargo run --release -p mf-align --features model --example align -- model.onnx vocab.json song.pcm song.lrc TRACK_ID
//! ```
//!
//! The model is any wav2vec2 CTC export for the song's language with its vocab.json. Prints the record to share.
use std::error::Error;
use std::path::Path;

use mf_align::model::AcousticModel;
use mf_align::shared::SharedTiming;
use mf_align::{SAMPLE_RATE, Vocab, align_lines};
use mf_lyrics::lrc::{build_from_timed_lines, lines_from_lrc};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model, vocab, pcm, lrc, track_id] = args.as_slice() else {
        return Err("usage: align model.onnx vocab.json song.pcm song.lrc TRACK_ID".into());
    };
    let samples: Vec<f32> =
        std::fs::read(pcm)?.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let duration = samples.len() as f64 / SAMPLE_RATE as f64;
    let mut lines = build_from_timed_lines(&lines_from_lrc(&std::fs::read_to_string(lrc)?), duration);
    let vocab = Vocab::from_json(&std::fs::read_to_string(vocab)?).ok_or("not a character vocabulary")?;
    let name = Path::new(model).file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let model = AcousticModel::load(Path::new(model))?;
    let changed = align_lines(&mut lines, &samples, &vocab, |piece| model.emissions(piece))?;
    eprintln!("{changed} of {} lines timed by voice", lines.len());
    println!("{}", serde_json::to_string(&SharedTiming::new(track_id, &name, &lines))?);
    Ok(())
}
