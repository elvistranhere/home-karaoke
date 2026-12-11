//! The real-time mixer. `SingerCore` runs inside the singer's output
//! callback: it pulls the mic, runs the voice chain, plays the song and
//! writes the singer mix. Nothing here allocates or locks.

use std::sync::Arc;

use rtrb::{Consumer, Producer};

use super::params::{Params, db_to_gain};
use super::status::{Status, publish_peak};

/// Largest block processed in one pass; callbacks bigger than this are split.
pub const MAX_BLOCK: usize = 1024;

/// Mic samples travel from the input callback to the singer output callback
/// through a ring buffer. This keeps that ring short so the voice is never
/// held back by more than about two buffers.
pub struct MicFeed {
    rx: Consumer<f32>,
    /// Frames to keep waiting in the ring as a cushion against jitter.
    cushion: usize,
    started: bool,
}

impl MicFeed {
    pub fn new(rx: Consumer<f32>, buffer_frames: usize) -> Self {
        Self { rx, cushion: buffer_frames, started: false }
    }

    /// Fills `out` with the next mic samples. Returns false on underrun
    /// (the missing part is silence).
    pub fn read(&mut self, out: &mut [f32]) -> bool {
        let n = out.len();
        let avail = self.rx.slots();
        if !self.started {
            if avail < self.cushion {
                out.fill(0.0);
                return true;
            }
            self.started = true;
        }
        // Too much queued means the voice is running late: drop the excess.
        let limit = n + 2 * self.cushion;
        if avail > limit {
            let drop = avail - (n + self.cushion);
            if let Ok(chunk) = self.rx.read_chunk(drop) {
                chunk.commit_all();
            }
        }
        let take = self.rx.slots().min(n);
        if let Ok(chunk) = self.rx.read_chunk(take) {
            let (a, b) = chunk.as_slices();
            out[..a.len()].copy_from_slice(a);
            out[a.len()..a.len() + b.len()].copy_from_slice(b);
            chunk.commit_all();
        }
        if take < n {
            out[take..].fill(0.0);
            self.started = false;
            return false;
        }
        true
    }
}

pub struct SingerCore {
    params: Arc<Params>,
    status: Arc<Status>,
    mic: MicFeed,
    mic_buf: Vec<f32>,
}

impl SingerCore {
    pub fn new(params: Arc<Params>, status: Arc<Status>, mic: MicFeed) -> Self {
        Self { params, status, mic, mic_buf: vec![0.0; MAX_BLOCK] }
    }

    /// Fills an interleaved output buffer with `channels` channels.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        for chunk in out.chunks_mut(MAX_BLOCK * channels) {
            self.process_block(chunk, channels);
        }
    }

    fn process_block(&mut self, out: &mut [f32], channels: usize) {
        let n = out.len() / channels;
        let p = &self.params;
        let mic = &mut self.mic_buf[..n];
        if !self.mic.read(mic) {
            self.status.mic_underruns.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let mic_peak = mic.iter().fold(0f32, |m, s| m.max(s.abs()));
        publish_peak(&self.status.mic_peak, mic_peak);

        let mic_gain = db_to_gain(p.mic_singer.get()) * db_to_gain(p.master_singer.get());
        let mut peak = 0f32;
        for (i, frame) in out.chunks_mut(channels).enumerate() {
            let v = mic[i] * mic_gain;
            peak = peak.max(v.abs());
            frame.fill(v);
        }
        publish_peak(&self.status.singer_peak, peak);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_feed_waits_for_cushion_then_passes_samples_in_order() {
        let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(4096);
        let mut feed = MicFeed::new(rx, 4);
        let mut out = [9.0f32; 4];
        // Nothing queued yet: silence while the cushion fills.
        assert!(feed.read(&mut out));
        assert_eq!(out, [0.0; 4]);
        for i in 0..8 {
            tx.push(i as f32).unwrap();
        }
        assert!(feed.read(&mut out));
        assert_eq!(out, [0.0, 1.0, 2.0, 3.0]);
    }

    #[test]
    fn mic_feed_drops_excess_to_bound_latency() {
        let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(4096);
        let mut feed = MicFeed::new(rx, 4);
        for i in 0..100 {
            tx.push(i as f32).unwrap();
        }
        let mut out = [0.0f32; 4];
        feed.read(&mut out);
        // Keeps only one cushion behind the newest sample.
        assert_eq!(out, [92.0, 93.0, 94.0, 95.0]);
    }
}
