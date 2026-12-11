//! Freeverb-style reverb: eight parallel comb filters and four series
//! all-pass filters per channel, with the right channel slightly detuned
//! for width.

const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
const STEREO_SPREAD: usize = 23;

struct Comb {
    buf: Vec<f32>,
    pos: usize,
    store: f32,
}

impl Comb {
    #[inline]
    fn tick(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.pos];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.pos] = x + self.store * feedback;
        self.pos = (self.pos + 1) % self.buf.len();
        out
    }
}

struct AllPass {
    buf: Vec<f32>,
    pos: usize,
}

impl AllPass {
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let b = self.buf[self.pos];
        self.buf[self.pos] = x + b * 0.5;
        self.pos = (self.pos + 1) % self.buf.len();
        b - x
    }
}

struct Channel {
    combs: Vec<Comb>,
    allpasses: Vec<AllPass>,
}

impl Channel {
    fn new(rate: f32, spread: usize) -> Self {
        let scale = rate / 44_100.0;
        let len = |n: usize| (((n + spread) as f32) * scale) as usize;
        Self {
            combs: COMBS
                .iter()
                .map(|&n| Comb {
                    buf: vec![0.0; len(n)],
                    pos: 0,
                    store: 0.0,
                })
                .collect(),
            allpasses: ALLPASSES
                .iter()
                .map(|&n| AllPass {
                    buf: vec![0.0; len(n)],
                    pos: 0,
                })
                .collect(),
        }
    }

    #[inline]
    fn tick(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let mut out = 0.0;
        for c in &mut self.combs {
            out += c.tick(x, feedback, damp);
        }
        for a in &mut self.allpasses {
            out = a.tick(out);
        }
        out
    }
}

pub struct Reverb {
    left: Channel,
    right: Channel,
}

impl Reverb {
    pub fn new(rate: f32) -> Self {
        Self {
            left: Channel::new(rate, 0),
            right: Channel::new(rate, STEREO_SPREAD),
        }
    }

    /// Mono in, wet stereo out. `size` 0..1 sets the decay time.
    #[inline]
    pub fn tick(&mut self, x: f32, size: f32) -> (f32, f32) {
        let feedback = 0.7 + 0.28 * size.clamp(0.0, 1.0);
        let damp = 0.3;
        let input = x * 0.015;
        (
            self.left.tick(input, feedback, damp),
            self.right.tick(input, feedback, damp),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bigger_rooms_ring_longer_and_stay_stable() {
        let tail = |size: f32| {
            let mut r = Reverb::new(48_000.0);
            let mut energy = 0f32;
            for i in 0..96_000 {
                let (l, rr) = r.tick(if i < 48 { 1.0 } else { 0.0 }, size);
                assert!(l.is_finite() && l.abs() < 4.0 && rr.abs() < 4.0);
                if i > 48_000 {
                    energy += l * l + rr * rr;
                }
            }
            energy
        };
        assert!(tail(0.9) > tail(0.2) * 10.0);
    }
}
