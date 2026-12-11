//! The voice chain: gate, low cut, 3-band EQ, compressor, then echo and
//! reverb as parallel sends. It runs once per block and its output feeds
//! both the singer and the listener mix.

use super::biquad::{Biquad, Kind};
use super::dynamics::{Compressor, Gate};
use super::echo::Echo;
use super::reverb::Reverb;
use crate::engine::params::Params;

pub struct VoiceChain {
    rate: f32,
    gate: Gate,
    low_cut: Biquad,
    eq_low: Biquad,
    eq_mid: Biquad,
    eq_high: Biquad,
    comp: Compressor,
    echo: Echo,
    reverb: Reverb,
    /// Filter settings last applied: (low cut, low, mid, high).
    applied: [f32; 4],
}

/// Settings read once per block.
struct Block {
    gate: f32,
    comp_threshold: f32,
    comp_ratio: f32,
    echo_time: f32,
    echo_feedback: f32,
    echo_mix: f32,
    reverb_size: f32,
    reverb_mix: f32,
}

impl VoiceChain {
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            gate: Gate::new(rate),
            low_cut: Biquad::new(Kind::HighPass, 90.0, 0.707, rate),
            eq_low: Biquad::new(Kind::LowShelf(0.0), 200.0, 0.707, rate),
            eq_mid: Biquad::new(Kind::Peak(0.0), 1500.0, 0.9, rate),
            eq_high: Biquad::new(Kind::HighShelf(0.0), 6000.0, 0.707, rate),
            comp: Compressor::new(rate),
            echo: Echo::new(1000.0, rate),
            reverb: Reverb::new(rate),
            applied: [f32::NAN; 4],
        }
    }

    fn update_filters(&mut self, p: &Params) {
        let want = [
            p.low_cut.get(),
            p.eq_low.get(),
            p.eq_mid.get(),
            p.eq_high.get(),
        ];
        if want == self.applied {
            return;
        }
        let r = self.rate;
        self.low_cut.set(Kind::HighPass, want[0], 0.707, r);
        self.eq_low.set(Kind::LowShelf(want[1]), 200.0, 0.707, r);
        self.eq_mid.set(Kind::Peak(want[2]), 1500.0, 0.9, r);
        self.eq_high.set(Kind::HighShelf(want[3]), 6000.0, 0.707, r);
        self.applied = want;
    }

    /// Processes a block of mic samples. Writes the cleaned dry voice to
    /// `dry` and the echo + reverb to `wet_l` / `wet_r`.
    pub fn process(
        &mut self,
        p: &Params,
        mic: &[f32],
        dry: &mut [f32],
        wet_l: &mut [f32],
        wet_r: &mut [f32],
    ) {
        self.update_filters(p);
        let b = Block {
            gate: p.gate_threshold.get(),
            comp_threshold: p.comp_threshold.get(),
            comp_ratio: p.comp_ratio.get(),
            echo_time: p.echo_time.get(),
            echo_feedback: p.echo_feedback.get(),
            echo_mix: p.echo_mix.get(),
            reverb_size: p.reverb_size.get(),
            reverb_mix: p.reverb_mix.get(),
        };
        for i in 0..mic.len() {
            let mut v = self.gate.tick(mic[i], b.gate);
            v = self.low_cut.tick(v);
            v = self.eq_low.tick(v);
            v = self.eq_mid.tick(v);
            v = self.eq_high.tick(v);
            v = self.comp.tick(v, b.comp_threshold, b.comp_ratio);
            let echo = self.echo.tick(v, b.echo_time, b.echo_feedback) * b.echo_mix;
            // The echoes go into the reverb too, so they sit in the same room.
            let (rl, rr) = self.reverb.tick(v + echo, b.reverb_size);
            dry[i] = v;
            wet_l[i] = echo + rl * b.reverb_mix;
            wet_r[i] = echo + rr * b.reverb_mix;
        }
    }
}
