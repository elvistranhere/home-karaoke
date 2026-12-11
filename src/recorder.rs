//! Recording takes. The singer callback copies each block of the listener
//! mix (song held back + voice, so they line up) and the voice alone into a
//! lock-free ring; a writer thread drains it into two WAV files, and when
//! the take ends converts them to M4A with ffmpeg so they are small enough
//! to send around.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use rtrb::{Consumer, Producer, RingBuffer};

/// Samples per frame in the ring: mix L, mix R, voice L, voice R.
pub const CHANNELS: usize = 4;

/// A finished take.
#[derive(Debug)]
pub struct Saved {
    pub mix: PathBuf,
    pub voice: PathBuf,
    pub seconds: f64,
}

/// A take being recorded.
pub struct Recording {
    pub title: String,
    pub started: Instant,
    writer: JoinHandle<Result<Saved>>,
}

impl Recording {
    /// Starts a take. Hand the returned producer to the engine.
    pub fn start(rate: u32, title: &str, dir: &Path) -> Result<(Self, Producer<f32>)> {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let base = format!("{} {}", local_timestamp(), clean_title(title));
        let mix_wav = unique(dir, &base, "wav");
        let voice_wav = unique(dir, &format!("{base} (voice)"), "wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mix = hound::WavWriter::create(&mix_wav, spec)?;
        let voice = hound::WavWriter::create(&voice_wav, spec)?;
        // Four seconds of slack in case the disk stalls.
        let (tx, rx) = RingBuffer::<f32>::new(rate as usize * CHANNELS * 4);
        let writer = std::thread::Builder::new()
            .name("take-writer".into())
            .spawn(move || write_take(rx, mix, voice, mix_wav, voice_wav, rate))?;
        Ok((
            Self {
                title: title.to_string(),
                started: Instant::now(),
                writer,
            },
            tx,
        ))
    }

    /// Waits for the writer to finish. Call after the engine has dropped
    /// the producer, from a background thread: converting takes a moment.
    pub fn finish(self) -> Result<Saved> {
        self.writer
            .join()
            .map_err(|_| anyhow::anyhow!("the take writer crashed"))?
    }
}

fn write_take(
    mut rx: Consumer<f32>,
    mut mix: hound::WavWriter<std::io::BufWriter<fs::File>>,
    mut voice: hound::WavWriter<std::io::BufWriter<fs::File>>,
    mix_wav: PathBuf,
    voice_wav: PathBuf,
    rate: u32,
) -> Result<Saved> {
    let mut frames = 0u64;
    loop {
        let n = rx.slots() / CHANNELS * CHANNELS;
        if n > 0 {
            let chunk = rx.read_chunk(n)?;
            let (a, b) = chunk.as_slices();
            for f in a
                .as_chunks::<CHANNELS>()
                .0
                .iter()
                .chain(b.as_chunks::<CHANNELS>().0)
            {
                mix.write_sample(f[0])?;
                mix.write_sample(f[1])?;
                voice.write_sample(f[2])?;
                voice.write_sample(f[3])?;
            }
            chunk.commit_all();
            frames += (n / CHANNELS) as u64;
        } else if rx.is_abandoned() {
            break;
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    mix.finalize()?;
    voice.finalize()?;
    Ok(Saved {
        mix: to_m4a(&mix_wav),
        voice: to_m4a(&voice_wav),
        seconds: frames as f64 / rate as f64,
    })
}

/// Converts a WAV to AAC in an M4A file and removes the WAV. Keeps the WAV
/// if ffmpeg is missing or fails.
fn to_m4a(wav: &Path) -> PathBuf {
    let m4a = wav.with_extension("m4a");
    let ok = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(wav)
        .args(["-c:a", "aac", "-b:a", "256k", "-movflags", "+faststart"])
        .arg(&m4a)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if ok && m4a.metadata().is_ok_and(|m| m.len() > 0) {
        let _ = fs::remove_file(wav);
        m4a
    } else {
        let _ = fs::remove_file(&m4a);
        wav.to_path_buf()
    }
}

/// Keeps a song title safe as part of a file name.
pub fn clean_title(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let mut out = words.join(" ");
    if out.chars().count() > 80 {
        out = out
            .chars()
            .take(80)
            .collect::<String>()
            .trim_end()
            .to_string();
    }
    if out.is_empty() { "Take".into() } else { out }
}

fn unique(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mut p = dir.join(format!("{base}.{ext}"));
    let mut n = 2;
    while p.exists() || p.with_extension("m4a").exists() {
        p = dir.join(format!("{base} {n}.{ext}"));
        n += 1;
    }
    p
}

/// "2026-12-11 21.03" in local time.
fn local_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    #[cfg(unix)]
    {
        let t: libc::time_t = secs as libc::time_t;
        // SAFETY: localtime_r writes into the zeroed struct we pass.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return format!(
                "{:04}-{:02}-{:02} {:02}.{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min
            );
        }
    }
    format!("take-{secs}")
}

/// ~/Music/home-karaoke, or a folder in the home directory.
pub fn takes_dir() -> PathBuf {
    let user = directories::UserDirs::new();
    let base = user
        .as_ref()
        .and_then(|u| u.audio_dir().map(Path::to_path_buf))
        .or_else(|| user.as_ref().map(|u| u.home_dir().join("Music")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("home-karaoke")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_become_safe_file_names() {
        assert_eq!(clean_title("AC/DC: Back In Black?"), "AC DC Back In Black");
        assert_eq!(clean_title("  \n "), "Take");
        assert_eq!(clean_title(&"x".repeat(200)).len(), 80);
    }

    #[test]
    fn writes_mix_and_voice_files() {
        let dir = std::env::temp_dir().join(format!("karaoke-takes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (rec, mut tx) = Recording::start(48_000, "Test: Song", &dir).unwrap();
        // One second: mix carries 0.5 on the left, voice 0.25 on the right.
        for _ in 0..48_000 {
            while tx.slots() < CHANNELS {
                std::thread::sleep(Duration::from_millis(1));
            }
            for s in [0.5, 0.0, 0.0, 0.25] {
                tx.push(s).unwrap();
            }
        }
        drop(tx);
        let saved = rec.finish().unwrap();
        assert!((saved.seconds - 1.0).abs() < 1e-6);
        let name = saved.mix.file_name().unwrap().to_string_lossy().to_string();
        assert!(
            name.ends_with("Test Song.m4a") || name.ends_with("Test Song.wav"),
            "{name}"
        );
        assert!(saved.voice.to_string_lossy().contains("(voice)"));
        if saved.mix.extension().unwrap() == "wav" {
            let mut r = hound::WavReader::open(&saved.mix).unwrap();
            let s: Vec<f32> = r.samples::<f32>().take(2).map(Result::unwrap).collect();
            assert_eq!(s, vec![0.5, 0.0]);
        }
        assert!(saved.mix.metadata().unwrap().len() > 1000);
        let _ = fs::remove_dir_all(&dir);
    }
}
