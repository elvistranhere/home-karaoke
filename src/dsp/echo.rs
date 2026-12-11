//! Feedback echo with a darkening filter in the loop, like tape or a
//! karaoke machine's digital echo.

use super::biquad::{Biquad, Kind};

pub struct Echo {
    buf: Vec<f32>,
    write: usize,
    tone: Biquad,
    rate: f32,
    /// Smoothed delay in frames, so time changes glide instead of click.
    delay: f32,
}

impl Echo {
    pub fn new(max_ms: f32, rate: f32) -> Self {
        Self {
            buf: vec![0.0; (max_ms * 0.001 * rate) as usize + 2],
            write: 0,
            tone: Biquad::new(Kind::LowPass, 3500.0, 0.707, rate),
            rate,
            delay: 0.0,
        }
    }

    /// Returns only the echoes (the wet signal).
    #[inline]
    pub fn tick(&mut self, x: f32, time_ms: f32, feedback: f32) -> f32 {
        let len = self.buf.len();
        let target = (time_ms * 0.001 * self.rate).clamp(1.0, (len - 2) as f32);
        if self.delay == 0.0 {
            self.delay = target;
        }
        self.delay += (target - self.delay) * 0.0005;
        let pos = self.write as f32 - self.delay + len as f32;
        let i = pos as usize;
        let frac = pos - i as f32;
        let a = self.buf[i % len];
        let b = self.buf[(i + 1) % len];
        let out = a + (b - a) * frac;
        self.buf[self.write] = x + self.tone.tick(out) * feedback;
        self.write = (self.write + 1) % len;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_after_the_echo_time() {
        let mut e = Echo::new(1000.0, 48_000.0);
        let out: Vec<f32> = (0..48_000)
            .map(|i| e.tick(if i == 0 { 1.0 } else { 0.0 }, 100.0, 0.5))
            .collect();
        let first = out.iter().position(|s| s.abs() > 0.1).unwrap();
        assert!((first as i32 - 4800).abs() <= 1, "{first}");
        let second = out[first + 10..]
            .iter()
            .position(|s| s.abs() > 0.02)
            .unwrap()
            + first
            + 10;
        assert!((second as i32 - 9600).abs() <= 3, "{second}");
    }
}
