//! The listener output. The singer callback pushes the finished listener
//! mix into a ring buffer; this side plays it on the listener device
//! (normally a macOS Multi-Output Device of Bluetooth headphones).
//!
//! The two devices run on separate clocks, so the ring slowly fills or
//! drains. An adjustable rubato resampler stretches the audio by a few
//! hundred ppm to keep the ring near its target, and also converts between
//! the two sample rates if they differ.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use anyhow::Result;
use audioadapter_buffers::direct::InterleavedSlice;
use rtrb::Consumer;
use rubato::{Adjustable, Async, FixedAsync, PolynomialDegree, Resampler};

use super::status::{Status, publish_peak};

/// Output frames produced per resampler call.
const CHUNK: usize = 64;
/// Largest drift correction, as a fraction (0.5%).
const MAX_CORRECTION: f64 = 0.005;

pub struct ListenerOut {
    rx: Consumer<f32>,
    resampler: Async<f32>,
    status: Arc<Status>,
    /// Frames (at the singer rate) to keep queued.
    target: f64,
    smoothed_fill: f64,
    buffering: bool,
    input: Vec<f32>,
    staged: Vec<f32>,
    staged_pos: usize,
    staged_len: usize,
    in_rate: u32,
}

impl ListenerOut {
    pub fn new(
        rx: Consumer<f32>,
        status: Arc<Status>,
        in_rate: u32,
        out_rate: u32,
    ) -> Result<Self> {
        let base_ratio = out_rate as f64 / in_rate as f64;
        let resampler = Async::<f32>::new_poly(
            base_ratio,
            1.0 + 2.0 * MAX_CORRECTION,
            PolynomialDegree::Cubic,
            CHUNK,
            2,
            FixedAsync::Output,
        )?;
        let input = vec![0.0; resampler.input_frames_max() * 2];
        // 40 ms of cushion: small next to Bluetooth's own 150-350 ms.
        let target = in_rate as f64 * 0.040;
        Ok(Self {
            rx,
            resampler,
            status,
            target,
            smoothed_fill: target,
            buffering: true,
            input,
            staged: vec![0.0; CHUNK * 2],
            staged_pos: 0,
            staged_len: 0,
            in_rate,
        })
    }

    fn queued_frames(&self) -> usize {
        self.rx.slots() / 2
    }

    /// Fills an interleaved buffer for the listener device.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        let frames = out.len() / channels;
        self.adjust_ratio();

        let mut peak = 0f32;
        for i in 0..frames {
            if self.staged_pos >= self.staged_len && !self.refill() {
                out[i * channels..].fill(0.0);
                break;
            }
            let l = self.staged[self.staged_pos * 2];
            let r = self.staged[self.staged_pos * 2 + 1];
            self.staged_pos += 1;
            peak = peak.max(l.abs()).max(r.abs());
            let frame = &mut out[i * channels..(i + 1) * channels];
            match channels {
                1 => frame[0] = 0.5 * (l + r),
                _ => {
                    frame[0] = l;
                    frame[1] = r;
                    frame[2..].fill(0.0);
                }
            }
        }
        publish_peak(&self.status.listener_peak, peak);
        let fill_ms = self.queued_frames() as f32 * 1000.0 / self.in_rate as f32;
        self.status.listener_fill_ms.set(fill_ms);
    }

    /// Steers the resampler so the queue stays near its target.
    fn adjust_ratio(&mut self) {
        let fill = self.queued_frames() as f64;
        // A long stall (the singer side paused, or a device hiccup) leaves
        // far too much queued: skip ahead instead of stretching for minutes.
        if fill > self.target * 4.0 {
            let skip = (fill - self.target) as usize * 2;
            if let Ok(chunk) = self.rx.read_chunk(skip) {
                chunk.commit_all();
            }
            self.smoothed_fill = self.target;
        }
        if self.buffering {
            if fill >= self.target {
                self.buffering = false;
                self.smoothed_fill = fill;
            }
            return;
        }
        self.smoothed_fill = self.smoothed_fill * 0.99 + fill * 0.01;
        let error = (self.smoothed_fill - self.target) / self.target;
        // More queued than wanted: produce fewer output frames per input.
        let correction = (-error * 0.002).clamp(-MAX_CORRECTION, MAX_CORRECTION);
        let _ = self
            .resampler
            .set_resample_ratio_relative(1.0 + correction, true);
        self.status
            .listener_drift_ppm
            .set((correction * 1e6) as f32);
    }

    /// Resamples the next chunk. Returns false if the queue ran dry.
    fn refill(&mut self) -> bool {
        if self.buffering {
            return false;
        }
        let need = self.resampler.input_frames_next();
        if self.queued_frames() < need {
            self.buffering = true;
            self.status.listener_underruns.fetch_add(1, Relaxed);
            return false;
        }
        let Ok(chunk) = self.rx.read_chunk(need * 2) else {
            return false;
        };
        let (a, b) = chunk.as_slices();
        self.input[..a.len()].copy_from_slice(a);
        self.input[a.len()..a.len() + b.len()].copy_from_slice(b);
        chunk.commit_all();

        let Ok(input) = InterleavedSlice::new(&self.input[..need * 2], 2, need) else {
            return false;
        };
        let Ok(mut output) = InterleavedSlice::new_mut(&mut self.staged, 2, CHUNK) else {
            return false;
        };
        match self
            .resampler
            .process_into_buffer(&input, &mut output, None)
        {
            Ok((_, written)) => {
                self.staged_pos = 0;
                self.staged_len = written;
                written > 0
            }
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds the ring at a slightly faster clock than the output consumes
    /// and checks the queue settles instead of growing.
    #[test]
    fn absorbs_clock_drift() {
        let status = Arc::new(Status::default());
        let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(48_000 * 2);
        let mut out = ListenerOut::new(rx, status.clone(), 48_000, 48_000).unwrap();
        let mut buf = vec![0.0f32; 512 * 2];
        // Producer runs 300 ppm fast: 128 frames per block plus an extra
        // frame every ~26 blocks.
        let mut produced = 0.0f64;
        let mut written = 0usize;
        for step in 0..20_000 {
            produced += 128.0 * 1.0003;
            while (written as f64) < produced {
                let s = ((written as f32) * 0.05).sin() * 0.3;
                let _ = tx.push(s);
                let _ = tx.push(s);
                written += 1;
            }
            if step % 4 == 3 {
                out.process(&mut buf, 2);
            }
        }
        let fill_ms = status.listener_fill_ms.get();
        assert!(
            (fill_ms - 40.0).abs() < 10.0,
            "queue drifted to {fill_ms} ms"
        );
        assert_eq!(status.listener_underruns.load(Relaxed), 0);
        // The listener side must consume about 300 ppm faster.
        let ppm = status.listener_drift_ppm.get();
        assert!(ppm < -100.0 && ppm > -600.0, "correction {ppm} ppm");
    }
}
