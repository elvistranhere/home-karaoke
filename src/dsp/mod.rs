//! Hand-written effects. Each one processes samples in place and never
//! allocates after construction.

pub mod biquad;
pub mod dynamics;
pub mod echo;
pub mod reverb;
pub mod song_fx;
pub mod voice;

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[inline]
pub fn lin_to_db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

/// One-pole smoothing coefficient for a time constant in ms.
#[inline]
pub fn time_coeff(ms: f32, rate: f32) -> f32 {
    (-1.0 / (ms.max(0.01) * 0.001 * rate)).exp()
}
