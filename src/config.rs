//! Settings saved between runs: chosen devices, buffer size and the
//! measured latencies per device name.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Microphone input device name (None = system default).
    pub mic_device: Option<String>,
    /// Which channel of the input device carries the mic (0-based).
    pub mic_channel: usize,
    /// The output everyone listens on (None = system default output). With
    /// `separate_singer`, it is the singer's wired headphones instead.
    pub singer_device: Option<String>,
    /// Off (the default): one mix on one output for everyone, the singer
    /// included. On: the singer gets their own low-latency output and the
    /// listeners a second, delayed-in-sync mix on `listener_device`.
    pub separate_singer: bool,
    /// Output for listeners when `separate_singer` is on, normally the
    /// macOS Multi-Output Device. None = no listener output.
    pub listener_device: Option<String>,
    /// Buffer size in frames for the mic and singer streams.
    pub buffer_frames: u32,
    /// Measured singer round trip per "mic|singer output|buffer" setup, in ms.
    pub round_trip_ms: BTreeMap<String, f32>,
    /// Measured listener path delay per listener device, in ms.
    pub listener_delay_ms: BTreeMap<String, f32>,
    /// Effect and mixer values from the last session.
    pub mix: crate::engine::params::Snapshot,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mic_device: None,
            mic_channel: 0,
            singer_device: None,
            separate_singer: false,
            listener_device: None,
            buffer_frames: 128,
            round_trip_ms: BTreeMap::new(),
            listener_delay_ms: BTreeMap::new(),
            mix: Default::default(),
        }
    }
}

impl Settings {
    pub fn round_trip_key(&self) -> String {
        // The round trip depends on the buffer size as well as the devices.
        format!(
            "{}|{}|{}",
            self.mic_device.as_deref().unwrap_or("default"),
            self.singer_device.as_deref().unwrap_or("default"),
            self.buffer_frames
        )
    }

    pub fn load() -> Self {
        let Some(path) = settings_path() else {
            return Self::default();
        };
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = settings_path().context("no config directory")?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

fn dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("", "", "home-karaoke")
}

fn settings_path() -> Option<PathBuf> {
    dirs().map(|d| d.config_dir().join("settings.json"))
}

/// Where downloaded songs and videos are kept.
pub fn cache_dir() -> PathBuf {
    dirs()
        .map(|d| d.cache_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("home-karaoke"))
}
