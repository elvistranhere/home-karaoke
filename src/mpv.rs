//! The karaoke video in an mpv window, with no audio. All sound comes from
//! the engine; the app steers mpv over its JSON IPC socket so the picture
//! follows what the singer hears.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;

/// Video further off than this (in seconds) is re-seeked, e.g. after the
/// song was seeked; below it, mpv's speed is nudged by a few percent, which
/// the eye does not notice, until the picture is back in step.
const SEEK_THRESHOLD: f64 = 1.0;
/// Closer than this counts as in step.
const IN_STEP: f64 = 0.04;
/// Largest speed nudge.
const MAX_NUDGE: f64 = 0.05;
const TIME_POS_REQUEST: u64 = 7;

pub struct Mpv {
    child: Child,
    socket_path: PathBuf,
    #[cfg(unix)]
    socket: Option<(UnixStream, BufReader<UnixStream>)>,
    started: Instant,
    /// Last video position mpv reported, and when.
    reported: Option<(f64, Instant)>,
    paused: Option<bool>,
    speed: f64,
    /// Ignore position reports until a seek has had time to finish.
    settle_until: Instant,
}

impl Mpv {
    pub fn open(video: &Path, title: &str) -> Result<Self> {
        let socket_path =
            std::env::temp_dir().join(format!("home-karaoke-mpv-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket_path);
        let child = Command::new("mpv")
            .arg("--no-terminal")
            .arg("--aid=no") // the engine plays the sound
            .arg("--hwdec=auto-safe") // smooth playback via the Mac's video decoder
            .arg("--osd-level=0") // no seek messages flashing over the lyrics
            .arg("--pause")
            .arg("--keep-open=yes")
            .arg("--force-window=yes")
            .arg("--autofit=50%")
            .arg(format!("--title={title}"))
            .arg(format!("--input-ipc-server={}", socket_path.display()))
            .arg(video)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("running mpv (install it with `brew install mpv`)")?;
        Ok(Self {
            child,
            socket_path,
            #[cfg(unix)]
            socket: None,
            started: Instant::now(),
            reported: None,
            paused: None,
            speed: 1.0,
            settle_until: Instant::now(),
        })
    }

    /// True while the mpv window is open.
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    #[cfg(unix)]
    pub(crate) fn connect(&mut self) -> bool {
        if self.socket.is_some() {
            return true;
        }
        if self.started.elapsed() > Duration::from_secs(15) {
            return false;
        }
        let Ok(stream) = UnixStream::connect(&self.socket_path) else {
            return false;
        };
        if stream.set_nonblocking(true).is_err() {
            return false;
        }
        let Ok(reader) = stream.try_clone() else {
            return false;
        };
        self.socket = Some((stream, BufReader::new(reader)));
        true
    }

    #[cfg(unix)]
    fn send(&mut self, json: serde_json::Value) {
        if !self.connect() {
            return;
        }
        if let Some((stream, _)) = &mut self.socket {
            let mut line = json.to_string();
            line.push('\n');
            if stream.write_all(line.as_bytes()).is_err() {
                self.socket = None;
            }
        }
    }

    #[cfg(not(unix))]
    fn send(&mut self, _json: serde_json::Value) {}

    #[cfg(not(unix))]
    pub(crate) fn connect(&mut self) -> bool {
        false
    }

    /// Reads whatever mpv has said since last time.
    #[cfg(unix)]
    fn read_replies(&mut self) {
        let Some((_, reader)) = &mut self.socket else {
            return;
        };
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    self.socket = None;
                    return;
                }
                Ok(_) => {
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                        continue;
                    };
                    if v["request_id"].as_u64() == Some(TIME_POS_REQUEST)
                        && let Some(t) = v["data"].as_f64()
                    {
                        self.reported = Some((t, Instant::now()));
                    }
                }
                Err(_) => return, // WouldBlock: nothing more for now
            }
        }
    }

    #[cfg(not(unix))]
    fn read_replies(&mut self) {}

    /// True once mpv has opened the video and reports a position, so the
    /// song can start in step with it.
    pub fn ready(&mut self) -> bool {
        self.read_replies();
        if self.reported.is_none() && self.connect() {
            self.send(serde_json::json!({ "command": ["get_property", "time-pos"], "request_id": TIME_POS_REQUEST }));
        }
        self.reported.is_some()
    }

    /// Starts or pauses the picture right away.
    pub fn set_playing(&mut self, playing: bool) {
        if self.paused != Some(!playing) {
            self.send(serde_json::json!({ "command": ["set_property", "pause", !playing] }));
            self.paused = Some(!playing);
        }
    }

    /// Keeps the video in step with the song. `position` is the song time
    /// the singer hears now, in seconds.
    pub fn sync(&mut self, position: f64, playing: bool) {
        self.read_replies();
        self.set_playing(playing);
        if let Some((video_pos, at)) = self.reported {
            // Only trust a fresh report, and not while a seek is landing.
            if at.elapsed() < Duration::from_millis(400) && Instant::now() >= self.settle_until {
                // Where the picture is now, allowing for the report's age.
                let age = if playing {
                    at.elapsed().as_secs_f64() * self.speed
                } else {
                    0.0
                };
                let ahead = video_pos + age - position;
                if ahead.abs() > SEEK_THRESHOLD || (!playing && ahead.abs() > 0.1) {
                    self.send(
                        serde_json::json!({ "command": ["seek", position, "absolute+exact"] }),
                    );
                    self.set_speed(1.0);
                    self.settle_until = Instant::now() + Duration::from_millis(1000);
                } else if !playing || ahead.abs() < IN_STEP {
                    self.set_speed(1.0);
                } else {
                    // Behind: a touch faster; ahead: a touch slower.
                    self.set_speed(1.0 - (ahead * 0.5).clamp(-MAX_NUDGE, MAX_NUDGE));
                }
                self.reported = None;
            }
        }
        self.send(serde_json::json!({ "command": ["get_property", "time-pos"], "request_id": TIME_POS_REQUEST }));
    }

    fn set_speed(&mut self, speed: f64) {
        if (speed - self.speed).abs() > 0.005 {
            self.send(serde_json::json!({ "command": ["set_property", "speed", speed] }));
            self.speed = speed;
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.socket_path);
    }
}
