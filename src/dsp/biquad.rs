//! Biquad filters (RBJ audio EQ cookbook).

use std::f32::consts::PI;

#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    HighPass,
    LowPass,
    LowShelf(f32),
    Peak(f32),
    HighShelf(f32),
}

impl Biquad {
    pub fn new(kind: Kind, freq: f32, q: f32, rate: f32) -> Self {
        let mut f = Self {
            b0: 1.0,
            ..Default::default()
        };
        f.set(kind, freq, q, rate);
        f
    }

    /// Updates the coefficients, keeping the filter state.
    pub fn set(&mut self, kind: Kind, freq: f32, q: f32, rate: f32) {
        let w0 = 2.0 * PI * (freq / rate).clamp(1e-5, 0.49);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            Kind::HighPass => {
                let b = (1.0 + cos) / 2.0;
                (b, -(1.0 + cos), b, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            Kind::LowPass => {
                let b = (1.0 - cos) / 2.0;
                (b, 1.0 - cos, b, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            Kind::Peak(db) => {
                let a = 10f32.powf(db / 40.0);
                (
                    1.0 + alpha * a,
                    -2.0 * cos,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cos,
                    1.0 - alpha / a,
                )
            }
            Kind::LowShelf(db) => {
                let a = 10f32.powf(db / 40.0);
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + s),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - s),
                    (a + 1.0) + (a - 1.0) * cos + s,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - s,
                )
            }
            Kind::HighShelf(db) => {
                let a = 10f32.powf(db / 40.0);
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + s),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - s),
                    (a + 1.0) - (a - 1.0) * cos + s,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - s,
                )
            }
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        // Transposed direct form II.
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    #[cfg(test)]
    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Steady-state gain of a filter at `freq`, measured with a sine.
    pub fn gain_at(f: &mut Biquad, freq: f32, rate: f32) -> f32 {
        f.reset();
        let n = rate as usize / 2;
        let mut peak = 0f32;
        for i in 0..n {
            let y = f.tick((2.0 * PI * freq * i as f32 / rate).sin());
            if i > n / 2 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn high_pass_cuts_rumble_and_keeps_voice() {
        let mut f = Biquad::new(Kind::HighPass, 100.0, 0.707, 48_000.0);
        assert!(gain_at(&mut f, 30.0, 48_000.0) < 0.15);
        assert!((gain_at(&mut f, 1000.0, 48_000.0) - 1.0).abs() < 0.02);
    }

    #[test]
    fn peak_boosts_by_its_gain() {
        let mut f = Biquad::new(Kind::Peak(6.0), 1500.0, 1.0, 48_000.0);
        let g = gain_at(&mut f, 1500.0, 48_000.0);
        assert!((g - 10f32.powf(6.0 / 20.0)).abs() < 0.03, "{g}");
    }
}
