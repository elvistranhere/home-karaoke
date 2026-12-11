//! Noise gate and compressor.

use super::{db_to_lin, lin_to_db, time_coeff};

/// Envelope follower with separate attack and release.
#[derive(Clone, Copy)]
struct Envelope {
    attack: f32,
    release: f32,
    value: f32,
}

impl Envelope {
    fn new(attack_ms: f32, release_ms: f32, rate: f32) -> Self {
        Self {
            attack: time_coeff(attack_ms, rate),
            release: time_coeff(release_ms, rate),
            value: 0.0,
        }
    }
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let x = x.abs();
        let c = if x > self.value {
            self.attack
        } else {
            self.release
        };
        self.value = c * self.value + (1.0 - c) * x;
        self.value
    }
}

/// Mutes the mic between lines: opens fast, holds, then closes gently.
pub struct Gate {
    env: Envelope,
    gain: f32,
    open_coeff: f32,
    close_coeff: f32,
    hold: usize,
    hold_left: usize,
}

impl Gate {
    pub fn new(rate: f32) -> Self {
        Self {
            env: Envelope::new(0.5, 50.0, rate),
            gain: 0.0,
            open_coeff: time_coeff(1.0, rate),
            close_coeff: time_coeff(80.0, rate),
            hold: (rate * 0.15) as usize,
            hold_left: 0,
        }
    }

    #[inline]
    pub fn tick(&mut self, x: f32, threshold_db: f32) -> f32 {
        let level = self.env.tick(x);
        if level > db_to_lin(threshold_db) {
            self.hold_left = self.hold;
        } else if self.hold_left > 0 {
            self.hold_left -= 1;
        }
        let (target, c) = if self.hold_left > 0 {
            (1.0, self.open_coeff)
        } else {
            (0.0, self.close_coeff)
        };
        self.gain = c * self.gain + (1.0 - c) * target;
        x * self.gain
    }
}

/// Feed-forward compressor with a soft knee and automatic make-up gain.
pub struct Compressor {
    env: Envelope,
}

impl Compressor {
    pub fn new(rate: f32) -> Self {
        Self {
            env: Envelope::new(5.0, 120.0, rate),
        }
    }

    #[inline]
    pub fn tick(&mut self, x: f32, threshold_db: f32, ratio: f32) -> f32 {
        let level_db = lin_to_db(self.env.tick(x));
        let knee = 6.0;
        let over = level_db - threshold_db;
        let reduction_db = if over <= -knee / 2.0 {
            0.0
        } else if over >= knee / 2.0 {
            over * (1.0 - 1.0 / ratio)
        } else {
            let t = over + knee / 2.0;
            (1.0 - 1.0 / ratio) * t * t / (2.0 * knee)
        };
        // Make up about half of the reduction at the threshold's level.
        let makeup_db = -threshold_db * (1.0 - 1.0 / ratio) * 0.5;
        x * db_to_lin(makeup_db - reduction_db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_silences_noise_and_passes_singing() {
        let mut g = Gate::new(48_000.0);
        let mut quiet = 0f32;
        for i in 0..48_000 {
            let y = g.tick(0.001 * ((i % 7) as f32 - 3.0), -50.0);
            if i > 24_000 {
                quiet = quiet.max(y.abs());
            }
        }
        assert!(quiet < 1e-4, "{quiet}");
        let mut loud = 0f32;
        for i in 0..4800 {
            let y = g.tick(0.3 * (i as f32 * 0.1).sin(), -50.0);
            loud = loud.max(y.abs());
        }
        assert!(loud > 0.28);
    }

    #[test]
    fn compressor_narrows_the_range() {
        let level = |amp: f32| {
            let mut c = Compressor::new(48_000.0);
            let mut peak = 0f32;
            for i in 0..48_000 {
                let y = c.tick(amp * (i as f32 * 0.05).sin(), -40.0, 4.0);
                if i > 24_000 {
                    peak = peak.max(y.abs());
                }
            }
            lin_to_db(peak)
        };
        // Both tones are over the threshold: 20 dB apart in, about 5 out.
        let diff = level(0.5) - level(0.05);
        assert!(diff > 4.0 && diff < 7.0, "{diff}");
    }
}
