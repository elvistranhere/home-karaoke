//! Click-test latency measurement.
//!
//! The engine plays a short click at the start of each window and records
//! the mic for the whole window. The click reaches the mic after the round
//! trip: output buffering, the headphones (or Bluetooth link), the air gap,
//! input buffering. The onset of the loudest sound in each window gives
//! that delay in frames.

/// Which output the click is played on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The singer's wired headphones: measures the singer round trip.
    Singer,
    /// The listener output (Bluetooth group): measures its delay.
    Listener,
}

pub const CLICKS: usize = 5;
const CLICK_LEN: usize = 16;

/// The click: a short, loud burst at about 3 kHz (at 48 kHz).
#[inline]
pub fn click_sample(pos_in_window: usize) -> f32 {
    if pos_in_window < CLICK_LEN {
        if (pos_in_window / 8).is_multiple_of(2) {
            0.8
        } else {
            -0.8
        }
    } else {
        0.0
    }
}

/// A measurement in progress. It is filled in by the audio thread.
pub struct Job {
    pub target: Target,
    /// Frames per click window.
    pub window: usize,
    /// Mic recording, `window * CLICKS` frames.
    pub recorded: Vec<f32>,
    /// Frames recorded so far.
    pub written: usize,
    pub rate: u32,
}

impl Job {
    pub fn new(target: Target, rate: u32) -> Self {
        // The singer path may be Bluetooth too (one output for everyone),
        // and Bluetooth can take 300+ ms; the listener path adds its queue.
        let window_secs = match target {
            Target::Singer => 1.0,
            Target::Listener => 1.2,
        };
        let window = (window_secs * rate as f32) as usize;
        Self {
            target,
            window,
            recorded: vec![0.0; window * CLICKS],
            written: 0,
            rate,
        }
    }

    pub fn done(&self) -> bool {
        self.written >= self.recorded.len()
    }
}

#[derive(Debug, Clone)]
pub struct Measurement {
    pub delay_ms: f32,
    /// Spread between the fastest and slowest click, in ms.
    pub spread_ms: f32,
    pub clicks_heard: usize,
}

/// Finds the delay in each window and returns the median.
pub fn analyse(job: &Job) -> Result<Measurement, String> {
    let mut delays: Vec<usize> = job.recorded.chunks(job.window).filter_map(onset).collect();
    if delays.len() < CLICKS.div_ceil(2) {
        return Err(format!(
            "heard only {} of {} clicks; hold the headphone against the mic and turn the volume up",
            delays.len(),
            CLICKS
        ));
    }
    delays.sort_unstable();
    let ms = |frames: usize| frames as f32 * 1000.0 / job.rate as f32;
    let median = delays[delays.len() / 2];
    Ok(Measurement {
        delay_ms: ms(median),
        spread_ms: ms(delays[delays.len() - 1] - delays[0]),
        clicks_heard: delays.len(),
    })
}

/// Index of the first sample that reaches 30% of the window's peak, if the
/// peak stands clearly above the background noise.
fn onset(window: &[f32]) -> Option<usize> {
    let peak = window.iter().fold(0f32, |m, s| m.max(s.abs()));
    if peak < 0.005 {
        return None;
    }
    let mut mags: Vec<f32> = window.iter().map(|s| s.abs()).collect();
    let mid = mags.len() / 2;
    let (_, median, _) = mags.select_nth_unstable_by(mid, f32::total_cmp);
    if peak < 8.0 * *median {
        return None;
    }
    let threshold = 0.3 * peak;
    window.iter().position(|s| s.abs() >= threshold)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulates the round trip: the click comes back `delay` frames later,
    /// quieter and with a bit of noise.
    fn simulate(delay: usize, gain: f32) -> Job {
        let mut job = Job::new(Target::Singer, 48_000);
        let mut seed = 1u32;
        for k in 0..job.recorded.len() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((seed >> 9) as f32 / (1u32 << 23) as f32 - 0.5) * 0.002;
            let w = k % job.window;
            let click = if w >= delay {
                click_sample(w - delay)
            } else {
                0.0
            };
            job.recorded[k] = click * gain + noise;
        }
        job.written = job.recorded.len();
        job
    }

    #[test]
    fn finds_round_trip() {
        let m = analyse(&simulate(480, 0.1)).unwrap();
        assert!((m.delay_ms - 10.0).abs() < 0.05, "{m:?}");
        assert_eq!(m.clicks_heard, CLICKS);
    }

    #[test]
    fn rejects_silence() {
        assert!(analyse(&simulate(480, 0.0)).is_err());
    }
}
