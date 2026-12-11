//! Loading a song file into memory as stereo f32 at the engine's rate.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// A decoded song: interleaved stereo samples at `rate`.
pub struct Song {
    pub title: String,
    pub samples: Vec<f32>,
}

impl Song {
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }
}

/// Decodes `path` and converts it to stereo at `rate`. Tries symphonia
/// first and falls back to ffmpeg for formats it cannot read.
pub fn load(path: &Path, title: &str, rate: u32) -> Result<Song> {
    let samples = match decode_symphonia(path) {
        Ok((samples, src_rate)) => resample_stereo(&samples, src_rate, rate)?,
        Err(sym_err) => decode_ffmpeg(path, rate)
            .with_context(|| format!("symphonia could not read it either: {sym_err:#}"))?,
    };
    if samples.is_empty() {
        bail!("no audio in {}", path.display());
    }
    Ok(Song {
        title: title.to_string(),
        samples,
    })
}

/// Returns interleaved stereo samples and their sample rate.
fn decode_symphonia(path: &Path) -> Result<(Vec<f32>, u32)> {
    let file = Box::new(File::open(path).with_context(|| format!("opening {}", path.display()))?);
    let mss = MediaSourceStream::new(file, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe().probe(
        &hint,
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    )?;
    let track = format
        .default_track(TrackType::Audio)
        .context("no audio track")?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .context("track has no audio parameters")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())?;
    let track_id = track.id;

    let mut out: Vec<f32> = Vec::new();
    let mut scratch: Vec<f32> = Vec::new();
    let mut rate = 0u32;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        };
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(b) => b,
            Err(SymError::DecodeError(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        let spec = buf.spec();
        rate = spec.rate();
        let ch = spec.channels().count().max(1);
        scratch.resize(buf.samples_interleaved(), 0.0);
        buf.copy_to_slice_interleaved(&mut scratch);
        for frame in scratch.chunks(ch) {
            let (l, r) = if ch == 1 {
                (frame[0], frame[0])
            } else {
                (frame[0], frame[1])
            };
            out.push(l);
            out.push(r);
        }
    }
    if rate == 0 {
        bail!("no audio decoded");
    }
    Ok((out, rate))
}

/// Uses ffmpeg to decode and resample in one go.
fn decode_ffmpeg(path: &Path, rate: u32) -> Result<Vec<f32>> {
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "f32le", "-ac", "2", "-ar", &rate.to_string(), "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("running ffmpeg (install it with `brew install ffmpeg`)")?;
    let mut bytes = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut bytes)?;
    let status = child.wait()?;
    if !status.success() {
        bail!("ffmpeg failed to decode {}", path.display());
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect())
}

/// High-quality offline sample rate conversion of interleaved stereo.
pub fn resample_stereo(input: &[f32], from: u32, to: u32) -> Result<Vec<f32>> {
    if from == to {
        return Ok(input.to_vec());
    }
    let frames_in = input.len() / 2;
    let params = SincInterpolationParameters::new(128, WindowFunction::BlackmanHarris2)
        .oversampling_factor(128)
        .interpolation(SincInterpolationType::Cubic);
    let ratio = to as f64 / from as f64;
    let mut resampler = Async::<f32>::new_sinc(ratio, 1.0, &params, 1024, 2, FixedAsync::Input)?;
    let frames_out = resampler.process_all_needed_output_len(frames_in);
    let mut output = vec![0.0f32; frames_out * 2];
    let input_adapter = InterleavedSlice::new(input, 2, frames_in)?;
    let mut output_adapter = InterleavedSlice::new_mut(&mut output, 2, frames_out)?;
    let (_, written) =
        resampler.process_all_into_buffer(&input_adapter, &mut output_adapter, frames_in, None)?;
    output.truncate(written * 2);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_keeps_duration_and_pitch() {
        let from = 44_100;
        let to = 48_000;
        let freq = 1000.0;
        let input: Vec<f32> = (0..from)
            .flat_map(|i| {
                let s = (2.0 * std::f32::consts::PI * freq * i as f32 / from as f32).sin() * 0.5;
                [s, s]
            })
            .collect();
        let out = resample_stereo(&input, from, to).unwrap();
        let frames = out.len() / 2;
        assert!(
            (frames as i64 - to as i64).abs() < 64,
            "got {frames} frames"
        );
        // Count zero crossings of the left channel in the middle part.
        let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
        let mid = &left[4800..43200];
        let crossings = mid.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        let expected = freq * mid.len() as f32 / to as f32;
        assert!(
            (crossings as f32 - expected).abs() <= 2.0,
            "{crossings} vs {expected}"
        );
    }
}

#[cfg(test)]
mod file_tests {
    /// Decodes files made by `ffmpeg` if `KARAOKE_TEST_MEDIA` points at a
    /// folder holding tone.m4a, tone.mp3 and tone.webm (3 s of 440 Hz).
    #[test]
    fn decodes_common_formats() {
        let Ok(dir) = std::env::var("KARAOKE_TEST_MEDIA") else {
            return;
        };
        for ext in ["m4a", "mp3", "webm"] {
            let path = std::path::Path::new(&dir).join(format!("tone.{ext}"));
            let song = super::load(&path, ext, 48_000).unwrap();
            let secs = song.frames() as f32 / 48_000.0;
            assert!((secs - 3.0).abs() < 0.1, "{ext}: {secs} s");
            let peak = song.samples.iter().fold(0f32, |m, s| m.max(s.abs()));
            assert!(peak > 0.05, "{ext}: silent");
        }
    }
}
