//! Effects on the backing track: key change and vocal reduction.

use signalsmith_stretch::Stretch;

use super::biquad::{Biquad, Kind};

/// Removes what is panned to the centre (usually the lead vocal) above
/// about 150 Hz, so bass and kick drum stay.
pub struct VocalReducer {
    lows: [Biquad; 2],
}

impl VocalReducer {
    pub fn new(rate: f32) -> Self {
        let lp = Biquad::new(Kind::LowPass, 150.0, 0.707, rate);
        Self { lows: [lp, lp] }
    }

    #[inline]
    pub fn tick(&mut self, l: f32, r: f32, amount: f32) -> (f32, f32) {
        let mid = 0.5 * (l + r);
        let first = self.lows[0].tick(mid);
        let mid_low = self.lows[1].tick(first);
        // `mid_low + mid_high == mid` exactly, so amount 0 is untouched.
        let mid_high = mid - mid_low;
        (l - amount * mid_high, r - amount * mid_high)
    }
}

/// Pitch shift without changing tempo. The shifter delays the audio by a
/// fixed amount, so when the key is unchanged the song goes through a
/// plain delay of the same length and the timing never jumps.
pub struct KeyShift {
    stretch: Stretch,
    latency: usize,
    semitones: f32,
    bypass: Vec<f32>,
    bypass_pos: usize,
    input: Vec<f32>,
    output: Vec<f32>,
}

impl KeyShift {
    pub fn new(rate: u32, max_block: usize) -> Self {
        let stretch = Stretch::preset_cheaper(2, rate);
        let latency = stretch.input_latency() + stretch.output_latency();
        Self {
            stretch,
            latency,
            semitones: 0.0,
            bypass: vec![0.0; latency.max(1) * 2],
            bypass_pos: 0,
            input: vec![0.0; max_block * 2],
            output: vec![0.0; max_block * 2],
        }
    }

    /// Frames of delay added to the song.
    pub fn latency(&self) -> usize {
        self.latency
    }

    /// Clears buffered audio, e.g. after a seek.
    pub fn reset(&mut self) {
        self.stretch.reset();
        self.bypass.fill(0.0);
    }

    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], semitones: f32) {
        let n = l.len();
        let semitones = semitones.round();
        if semitones != self.semitones {
            if self.semitones == 0.0 {
                self.stretch.reset();
            }
            self.semitones = semitones;
            self.stretch.set_transpose_factor_semitones(semitones, None);
        }
        if semitones == 0.0 || self.latency == 0 {
            // Plain delay of the same length.
            if self.latency == 0 {
                return;
            }
            for i in 0..n {
                let k = self.bypass_pos * 2;
                let (dl, dr) = (self.bypass[k], self.bypass[k + 1]);
                self.bypass[k] = l[i];
                self.bypass[k + 1] = r[i];
                self.bypass_pos = (self.bypass_pos + 1) % self.latency;
                l[i] = dl;
                r[i] = dr;
            }
            return;
        }
        for i in 0..n {
            self.input[i * 2] = l[i];
            self.input[i * 2 + 1] = r[i];
        }
        self.stretch
            .process(&self.input[..n * 2], &mut self.output[..n * 2]);
        for i in 0..n {
            l[i] = self.output[i * 2];
            r[i] = self.output[i * 2 + 1];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn zero_crossings(v: &[f32]) -> usize {
        v.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count()
    }

    #[test]
    fn up_twelve_semitones_doubles_the_pitch_and_keeps_length() {
        let rate = 48_000;
        let mut k = KeyShift::new(rate, 512);
        let mut out = Vec::new();
        for b in 0..200 {
            let mut l: Vec<f32> = (0..512)
                .map(|i| (2.0 * PI * 300.0 * (b * 512 + i) as f32 / rate as f32).sin() * 0.5)
                .collect();
            let mut r = l.clone();
            k.process(&mut l, &mut r, 12.0);
            out.extend_from_slice(&l);
        }
        assert_eq!(out.len(), 200 * 512);
        let tail = &out[out.len() - 48_000..];
        let hz = zero_crossings(tail) as f32;
        assert!((hz - 600.0).abs() < 15.0, "{hz} Hz");
    }

    #[test]
    fn unchanged_key_is_a_pure_delay_of_the_shifter_latency() {
        let mut k = KeyShift::new(48_000, 512);
        let lat = k.latency();
        let mut l = vec![0.0f32; 512];
        let mut r = vec![0.0f32; 512];
        l[0] = 1.0;
        let mut seen = None;
        for b in 0..40 {
            k.process(&mut l, &mut r, 0.0);
            if let Some(i) = l.iter().position(|s| *s == 1.0) {
                seen = Some(b * 512 + i);
            }
            l.fill(0.0);
        }
        assert_eq!(seen, Some(lat));
    }

    #[test]
    fn vocal_reducer_removes_centre_keeps_sides_and_bass() {
        let rate = 48_000.0;
        let level = |f: &dyn Fn(f32) -> (f32, f32)| {
            let mut v = VocalReducer::new(rate);
            let mut peak = 0f32;
            for i in 0..48_000 {
                let (l, r) = f(i as f32 / rate);
                let (ol, _) = v.tick(l, r, 1.0);
                if i > 24_000 {
                    peak = peak.max(ol.abs());
                }
            }
            peak
        };
        let centre_voice = level(&|t| {
            let s = (2.0 * PI * 1000.0 * t).sin();
            (s, s)
        });
        let side_guitar = level(&|t| ((2.0 * PI * 1000.0 * t).sin(), 0.0));
        let centre_bass = level(&|t| {
            let s = (2.0 * PI * 50.0 * t).sin();
            (s, s)
        });
        assert!(centre_voice < 0.05, "{centre_voice}");
        assert!(side_guitar > 0.45, "{side_guitar}");
        assert!(centre_bass > 0.85, "{centre_bass}");
    }
}
