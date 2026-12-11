//! Turns the engine's (song, voice) tap into smoothed spectrum bands for
//! the visualizer. Runs on the interface thread at the frame rate.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

const FFT: usize = 2048;
pub const BANDS: usize = 48;
const LOW_HZ: f32 = 60.0;
const HIGH_HZ: f32 = 12_000.0;
/// Bands show -66 dB as empty and -6 dB as full.
const FLOOR_DB: f32 = -66.0;
const CEIL_DB: f32 = -6.0;

pub struct Analyzer {
    rate: f32,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    song: Vec<f32>,
    voice: Vec<f32>,
    write: usize,
    scratch_in: Vec<f32>,
    scratch_out: Vec<Complex<f32>>,
    /// Smoothed band heights, 0..1.
    pub song_bands: [f32; BANDS],
    pub voice_bands: [f32; BANDS],
}

impl Analyzer {
    pub fn new(rate: u32) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT);
        let scratch_out = fft.make_output_vec();
        let window = (0..FFT)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FFT as f32).cos())
            .collect();
        Self {
            rate: rate as f32,
            fft,
            window,
            song: vec![0.0; FFT],
            voice: vec![0.0; FFT],
            write: 0,
            scratch_in: vec![0.0; FFT],
            scratch_out,
            song_bands: [0.0; BANDS],
            voice_bands: [0.0; BANDS],
        }
    }

    /// Reads everything queued in the tap and updates the bands.
    pub fn update(&mut self, tap: &mut rtrb::Consumer<f32>) {
        let n = tap.slots() / 2 * 2;
        if let Ok(chunk) = tap.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            for pair in a.as_chunks::<2>().0.iter().chain(b.as_chunks::<2>().0) {
                self.song[self.write] = pair[0];
                self.voice[self.write] = pair[1];
                self.write = (self.write + 1) % FFT;
            }
            chunk.commit_all();
        }
        let song = self.bands(true);
        let voice = self.bands(false);
        smooth(&mut self.song_bands, &song);
        smooth(&mut self.voice_bands, &voice);
    }

    /// Lets the bars fall when nothing is coming in.
    pub fn decay(&mut self) {
        smooth(&mut self.song_bands, &[0.0; BANDS]);
        smooth(&mut self.voice_bands, &[0.0; BANDS]);
    }

    fn bands(&mut self, song: bool) -> [f32; BANDS] {
        let src = if song { &self.song } else { &self.voice };
        for i in 0..FFT {
            // Oldest sample first.
            self.scratch_in[i] = src[(self.write + i) % FFT] * self.window[i];
        }
        let mut out = [0f32; BANDS];
        if self
            .fft
            .process(&mut self.scratch_in, &mut self.scratch_out)
            .is_err()
        {
            return out;
        }
        let bin_hz = self.rate / FFT as f32;
        let ratio = (HIGH_HZ / LOW_HZ).powf(1.0 / BANDS as f32);
        for (b, slot) in out.iter_mut().enumerate() {
            let lo = LOW_HZ * ratio.powi(b as i32);
            let hi = lo * ratio;
            let i0 = ((lo / bin_hz) as usize).max(1);
            let i1 = ((hi / bin_hz) as usize)
                .max(i0 + 1)
                .min(self.scratch_out.len());
            let power = self.scratch_out[i0..i1]
                .iter()
                .map(|c| c.norm_sqr())
                .fold(0f32, f32::max);
            // Hann window gain and FFT size normalisation, so a full-scale
            // sine reads about 0 dB.
            let amp = power.sqrt() * 4.0 / FFT as f32;
            // Tilt up the highs a little: music has far less energy there.
            let tilt = 3.0 * (b as f32 / BANDS as f32) * 4.0;
            let db = 20.0 * amp.max(1e-9).log10() + tilt;
            *slot = ((db - FLOOR_DB) / (CEIL_DB - FLOOR_DB)).clamp(0.0, 1.0);
        }
        out
    }
}

/// Rise fast, fall slowly, like a hardware analyser.
fn smooth(bands: &mut [f32; BANDS], target: &[f32; BANDS]) {
    for (v, t) in bands.iter_mut().zip(target) {
        *v = if *t > *v {
            *v + (*t - *v) * 0.6
        } else {
            *v * 0.82 + *t * 0.18
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lights_its_own_band() {
        let mut a = Analyzer::new(48_000);
        let (mut tx, mut rx) = rtrb::RingBuffer::<f32>::new(16_384);
        for i in 0..FFT {
            let s = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin() * 0.5;
            tx.push(s).unwrap(); // song
            tx.push(0.0).unwrap(); // voice silent
        }
        for _ in 0..10 {
            a.update(&mut rx);
        }
        let peak = (0..BANDS)
            .max_by(|&x, &y| a.song_bands[x].total_cmp(&a.song_bands[y]))
            .unwrap();
        let ratio = (HIGH_HZ / LOW_HZ).powf(1.0 / BANDS as f32);
        let centre = LOW_HZ * ratio.powf(peak as f32 + 0.5);
        assert!(
            (centre / 1000.0).log2().abs() < 0.3,
            "peak band at {centre} Hz"
        );
        assert!(a.song_bands[peak] > 0.6);
        assert!(a.voice_bands.iter().all(|v| *v < 0.01));
    }
}
