//! Values the audio threads publish for the interface to show.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::params::AtomicF32;

#[derive(Default)]
pub struct Status {
    pub sample_rate: AtomicU32,
    /// Current song position in frames at the engine rate.
    pub position: AtomicU64,
    pub song_frames: AtomicU64,
    pub playing: AtomicBool,
    pub mic_peak: AtomicF32,
    pub singer_peak: AtomicF32,
    pub listener_peak: AtomicF32,
    /// Times the singer callback found no mic samples waiting.
    pub mic_underruns: AtomicU32,
    /// Times the listener output ran dry.
    pub listener_underruns: AtomicU32,
    /// How much audio is queued for the listener output, in ms.
    pub listener_fill_ms: AtomicF32,
    /// Current drift correction of the listener resampler, in ppm.
    pub listener_drift_ppm: AtomicF32,
    /// Frames lost from a recording because the disk fell behind.
    pub record_dropped: AtomicU64,
    /// Glitches the audio streams reported and recovered from.
    pub stream_hiccups: AtomicU32,
    /// Frames the singer callback has produced; shows the audio is moving.
    pub singer_frames: AtomicU64,
    /// Extra delay the song effects add (key change), in frames.
    pub song_latency: AtomicU32,
}

impl Status {
    pub fn seconds(&self) -> f64 {
        let rate = self.sample_rate.load(Ordering::Relaxed).max(1) as f64;
        self.position.load(Ordering::Relaxed) as f64 / rate
    }
    pub fn duration(&self) -> f64 {
        let rate = self.sample_rate.load(Ordering::Relaxed).max(1) as f64;
        self.song_frames.load(Ordering::Relaxed) as f64 / rate
    }
    pub fn playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }
}

/// Peak meter that decays smoothly between UI frames.
pub fn publish_peak(slot: &AtomicF32, block_peak: f32) {
    let old = slot.get();
    slot.set(if block_peak > old {
        block_peak
    } else {
        old * 0.9 + block_peak * 0.1
    });
}
