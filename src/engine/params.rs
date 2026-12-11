//! Mixer and effect values shared between the interface and the audio
//! threads. Every value is an atomic f32, so the audio callbacks read them
//! without locks.

use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    #[inline]
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
    #[inline]
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed)
    }
}

/// Describes one adjustable control for the interface.
pub struct Control {
    pub id: Param,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub unit: &'static str,
}

macro_rules! params {
    ($( $id:ident : $field:ident = $default:expr, $label:expr, $min:expr, $max:expr, $step:expr, $unit:expr; )*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Param { $($id),* }

        pub struct Params { $(pub $field: AtomicF32),* }

        impl Default for Params {
            fn default() -> Self { Self { $($field: AtomicF32::new($default)),* } }
        }

        impl Params {
            pub fn get(&self, p: Param) -> f32 {
                match p { $(Param::$id => self.$field.get()),* }
            }
            pub fn set(&self, p: Param, v: f32) {
                let c = control(p);
                let v = v.clamp(c.min, c.max);
                match p { $(Param::$id => self.$field.set(v)),* }
            }
            pub fn snapshot(&self) -> Snapshot {
                Snapshot { $($field: self.$field.get()),* }
            }
            pub fn apply(&self, s: &Snapshot) {
                $(self.set(Param::$id, s.$field);)*
            }
        }

        /// Plain copy of all values, saved in the settings file.
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[serde(default)]
        pub struct Snapshot { $(pub $field: f32),* }

        impl Default for Snapshot {
            fn default() -> Self { Self { $($field: $default),* } }
        }

        pub const ALL: &[Control] = &[
            $(Control { id: Param::$id, label: $label, min: $min, max: $max, step: $step, unit: $unit }),*
        ];

        pub fn control(p: Param) -> &'static Control {
            ALL.iter().find(|c| c.id == p).expect("every param has a control")
        }
    };
}

params! {
    // Mixer: one slider per mix.
    MicSinger:        mic_singer        = 0.0,   "Mic (singer)",        -60.0, 12.0, 1.0, "dB";
    MusicSinger:      music_singer      = -6.0,  "Music (singer)",      -60.0, 12.0, 1.0, "dB";
    MasterSinger:     master_singer     = 0.0,   "Master (singer)",     -60.0, 6.0,  1.0, "dB";
    MicListener:      mic_listener      = 0.0,   "Mic (listeners)",     -60.0, 12.0, 1.0, "dB";
    MusicListener:    music_listener    = -6.0,  "Music (listeners)",   -60.0, 12.0, 1.0, "dB";
    MasterListener:   master_listener   = 0.0,   "Master (listeners)",  -60.0, 6.0,  1.0, "dB";
    // 1 = the singer hears the app's dry voice; 0 = wet only, for interfaces
    // with hardware direct monitoring.
    SingerDryVoice:   singer_dry_voice  = 1.0,   "Dry voice to singer", 0.0, 1.0, 1.0, "";
    // Voice chain.
    GateThreshold:    gate_threshold    = -50.0, "Noise gate",          -80.0, -20.0, 1.0, "dB";
    LowCut:           low_cut           = 90.0,  "Low cut",             20.0, 300.0, 5.0, "Hz";
    EqLow:            eq_low            = 0.0,   "EQ low (200 Hz)",     -12.0, 12.0, 0.5, "dB";
    EqMid:            eq_mid            = 0.0,   "EQ mid (1.5 kHz)",    -12.0, 12.0, 0.5, "dB";
    EqHigh:           eq_high           = 2.0,   "EQ high (6 kHz)",     -12.0, 12.0, 0.5, "dB";
    CompThreshold:    comp_threshold    = -18.0, "Compressor threshold",-40.0, 0.0, 1.0, "dB";
    CompRatio:        comp_ratio        = 3.0,   "Compressor ratio",    1.0, 10.0, 0.5, ":1";
    EchoTime:         echo_time         = 280.0, "Echo time",           50.0, 800.0, 10.0, "ms";
    EchoFeedback:     echo_feedback     = 0.35,  "Echo repeats",        0.0, 0.9, 0.05, "";
    EchoMix:          echo_mix          = 0.15,  "Echo amount",         0.0, 1.0, 0.05, "";
    ReverbSize:       reverb_size       = 0.6,   "Reverb size",         0.0, 1.0, 0.05, "";
    ReverbMix:        reverb_mix        = 0.2,   "Reverb amount",       0.0, 1.0, 0.05, "";
    // Song.
    KeyShift:         key_shift         = 0.0,   "Key",                 -6.0, 6.0, 1.0, "st";
    VocalReduction:   vocal_reduction   = 0.0,   "Vocal reduction",     0.0, 1.0, 0.1, "";
    // Alignment: how far the listener mix holds the song back. Set by
    // calibration; can be nudged by hand.
    RoundTrip:        round_trip        = 12.0,  "Round trip",          0.0, 1000.0, 1.0, "ms";
}

pub const MIXER: &[Param] = &[
    Param::MicSinger,
    Param::MusicSinger,
    Param::MasterSinger,
    Param::SingerDryVoice,
    Param::MicListener,
    Param::MusicListener,
    Param::MasterListener,
    Param::RoundTrip,
];

/// The mixer with one output for everyone: one strip, and the round trip
/// that lines up recordings.
pub const SHARED_MIXER: &[Param] = &[
    Param::MicSinger,
    Param::MusicSinger,
    Param::MasterSinger,
    Param::RoundTrip,
];

pub const EFFECTS: &[Param] = &[
    Param::GateThreshold,
    Param::LowCut,
    Param::EqLow,
    Param::EqMid,
    Param::EqHigh,
    Param::CompThreshold,
    Param::CompRatio,
    Param::EchoTime,
    Param::EchoFeedback,
    Param::EchoMix,
    Param::ReverbSize,
    Param::ReverbMix,
    Param::KeyShift,
    Param::VocalReduction,
];

/// Voice presets: (name, [(param, value)]).
pub const PRESETS: &[(&str, &[(Param, f32)])] = &[
    ("Dry", &[(Param::EchoMix, 0.0), (Param::ReverbMix, 0.0)]),
    (
        "Room",
        &[
            (Param::EchoMix, 0.0),
            (Param::ReverbSize, 0.35),
            (Param::ReverbMix, 0.18),
        ],
    ),
    (
        "Hall",
        &[
            (Param::EchoMix, 0.05),
            (Param::EchoTime, 320.0),
            (Param::EchoFeedback, 0.2),
            (Param::ReverbSize, 0.85),
            (Param::ReverbMix, 0.3),
        ],
    ),
    (
        "Stage",
        &[
            (Param::EchoMix, 0.12),
            (Param::EchoTime, 220.0),
            (Param::EchoFeedback, 0.25),
            (Param::ReverbSize, 0.6),
            (Param::ReverbMix, 0.22),
        ],
    ),
    (
        "Karaoke echo",
        &[
            (Param::EchoMix, 0.3),
            (Param::EchoTime, 300.0),
            (Param::EchoFeedback, 0.45),
            (Param::ReverbSize, 0.5),
            (Param::ReverbMix, 0.15),
        ],
    ),
];

#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    if db <= -59.5 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}
