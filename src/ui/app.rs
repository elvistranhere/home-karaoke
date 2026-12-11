//! Interface state and key handling.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crossterm::event::{KeyCode, KeyEvent};

use crate::config::Settings;
use crate::engine::Engine;
use crate::engine::calibrate::{self, Target};
use crate::engine::devices::{self, DeviceList};
use crate::engine::params::{self, Param, Params};
use crate::engine::song::Song;
use crate::youtube::{Cached, Hit};

use super::songs::SongsState;

/// Work finished on a background thread.
pub enum Done {
    Search(anyhow::Result<Vec<Hit>>),
    /// A YouTube download, by video id.
    Downloaded(String, anyhow::Result<Cached>),
    /// A decoded song and the video to show with it.
    SongLoaded(anyhow::Result<Song>, Option<PathBuf>),
}

/// What the input line is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Search,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Songs,
    Mixer,
    Effects,
    Setup,
}

pub const TABS: &[(Tab, &str)] = &[
    (Tab::Songs, "Songs"),
    (Tab::Mixer, "Mixer"),
    (Tab::Effects, "Effects"),
    (Tab::Setup, "Setup"),
];

/// Rows on the Setup tab.
pub const SETUP_ROWS: usize = 4;

pub struct App {
    pub quit: bool,
    pub tab: Tab,
    pub settings: Settings,
    pub params: Arc<Params>,
    pub engine: Option<Engine>,
    pub devices: DeviceList,
    pub mixer_sel: usize,
    pub effects_sel: usize,
    pub preset: Option<usize>,
    pub setup_sel: usize,
    pub message: String,
    /// Text being typed, when the input line is open.
    pub input: Option<(InputKind, String)>,
    pub now_playing: Option<String>,
    pub loading: Option<String>,
    pub songs: SongsState,
    pub(super) done_tx: Sender<Done>,
    done_rx: Receiver<Done>,
}

impl App {
    pub fn new() -> Self {
        let settings = Settings::load();
        let params = Arc::new(Params::default());
        params.apply(&settings.mix);
        let (done_tx, done_rx) = channel();
        let mut app = Self {
            quit: false,
            tab: Tab::Songs,
            settings,
            params,
            engine: None,
            devices: devices::list().unwrap_or_default(),
            mixer_sel: 0,
            effects_sel: 0,
            preset: None,
            setup_sel: 0,
            message: String::new(),
            input: None,
            now_playing: None,
            loading: None,
            songs: SongsState::new(),
            done_tx,
            done_rx,
        };
        app.restart_engine();
        app
    }

    pub fn restart_engine(&mut self) {
        // The song lives in the engine, so it stops with it.
        self.engine = None;
        self.now_playing = None;
        self.songs.mpv = None;
        match Engine::start(&self.settings, self.params.clone()) {
            Ok(e) => {
                self.message = format!(
                    "Audio running at {} Hz, {} frames ({:.1} ms per buffer){}",
                    e.sample_rate,
                    e.buffer_frames,
                    e.buffer_ms(),
                    match e.listener_rate {
                        Some(r) => format!(", listener output at {r} Hz"),
                        None => ", no listener output".into(),
                    }
                );
                self.engine = Some(e);
            }
            Err(e) => self.message = format!("Audio not running: {e:#}"),
        }
        // Use the round trip measured earlier for this mic and headphones.
        if let Some(ms) = self
            .settings
            .round_trip_ms
            .get(&self.settings.round_trip_key())
        {
            self.params.set(Param::RoundTrip, *ms);
        }
    }

    fn start_calibration(&mut self, target: Target) {
        let Some(engine) = &mut self.engine else {
            self.message = "Audio is not running".into();
            return;
        };
        if target == Target::Listener && self.settings.listener_device.is_none() {
            self.message = "Pick a listener output first".into();
            return;
        }
        engine.calibrate(target);
        self.message = match target {
            Target::Singer => "Measuring: hold one wired headphone cup against the mic…".into(),
            Target::Listener => "Measuring: hold one Bluetooth headphone against the mic…".into(),
        };
    }

    fn collect_calibrations(&mut self) {
        let Some(engine) = &mut self.engine else {
            return;
        };
        for (target, result) in engine.calibrations.drain(..) {
            match result {
                Ok(m) => {
                    match target {
                        Target::Singer => {
                            let key = self.settings.round_trip_key();
                            self.settings.round_trip_ms.insert(key, m.delay_ms);
                            self.params.set(Param::RoundTrip, m.delay_ms);
                        }
                        Target::Listener => {
                            let key = self.settings.listener_device.clone().unwrap_or_default();
                            self.settings.listener_delay_ms.insert(key, m.delay_ms);
                        }
                    }
                    let _ = self.settings.save();
                    self.message = format!(
                        "{} delay {:.1} ms (spread {:.1} ms, {} of {} clicks) saved",
                        if target == Target::Singer {
                            "Singer round trip"
                        } else {
                            "Listener"
                        },
                        m.delay_ms,
                        m.spread_ms,
                        m.clicks_heard,
                        calibrate::CLICKS
                    );
                }
                Err(e) => self.message = format!("Measurement failed: {e}"),
            }
        }
    }

    pub fn tick(&mut self) {
        while let Ok(done) = self.done_rx.try_recv() {
            self.on_done(done);
        }
        if let Some(engine) = &mut self.engine {
            engine.poll();
        }
        self.collect_calibrations();
        self.songs_tick();
        if let Some(engine) = &self.engine
            && let Ok(mut errs) = engine.errors.lock()
            && let Some(e) = errs.pop()
        {
            self.message = format!("Audio error: {e}");
            errs.clear();
        }
    }

    pub fn shutdown(&mut self) {
        self.songs.mpv = None;
        self.engine = None;
        self.settings.mix = self.params.snapshot();
        let _ = self.settings.save();
    }

    fn on_done(&mut self, done: Done) {
        match done {
            Done::Search(r) => self.on_search_done(r),
            Done::Downloaded(id, r) => self.on_downloaded(id, r),
            Done::SongLoaded(r, video) => self.on_song_loaded(r, video),
        }
    }

    fn toggle_play(&mut self) {
        if let Some(engine) = &mut self.engine {
            if engine.status.playing() {
                engine.pause();
            } else {
                engine.play();
            }
        }
    }

    fn seek_by(&mut self, secs: f64) {
        if let Some(engine) = &mut self.engine {
            let to = engine.status.seconds() + secs;
            engine.seek_seconds(to);
        }
    }

    fn on_input_key(&mut self, key: KeyEvent) {
        let Some((kind, text)) = &mut self.input else {
            return;
        };
        let kind = *kind;
        match key.code {
            KeyCode::Esc => self.input = None,
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) => text.push(c),
            KeyCode::Enter => {
                let text = self.input.take().map(|(_, t)| t).unwrap_or_default();
                let text = text.trim().to_string();
                match kind {
                    InputKind::Search => self.submit_search(text),
                    InputKind::File => self.submit_file(text),
                }
            }
            _ => {}
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if self.input.is_some() {
            return self.on_input_key(key);
        }
        match key.code {
            KeyCode::Char(' ') => self.toggle_play(),
            KeyCode::Char('+') | KeyCode::Char('=') => self.nudge(Param::KeyShift, 1.0),
            KeyCode::Char('-') => self.nudge(Param::KeyShift, -1.0),
            KeyCode::Char('v') => {
                let on = self.params.get(Param::VocalReduction) > 0.0;
                self.params
                    .set(Param::VocalReduction, if on { 0.0 } else { 1.0 });
                self.message = format!("Vocal reduction {}", if on { "off" } else { "on" });
            }
            KeyCode::Char('[') => self.seek_by(-5.0),
            KeyCode::Char(']') => self.seek_by(5.0),
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Tab => self.next_tab(1),
            KeyCode::BackTab => self.next_tab(TABS.len() - 1),
            KeyCode::Char(c @ '1'..='9') => {
                if let Some((t, _)) = TABS.get(c as usize - '1' as usize) {
                    self.tab = *t;
                }
            }
            _ => match self.tab {
                Tab::Songs => self.on_songs_key(key),
                Tab::Mixer => self.on_slider_key(key, params::MIXER, Sel::Mixer),
                Tab::Effects => {
                    if let KeyCode::Char('p') = key.code {
                        self.next_preset();
                    } else {
                        self.on_slider_key(key, params::EFFECTS, Sel::Effects);
                    }
                }
                Tab::Setup => self.on_setup_key(key),
            },
        }
    }

    fn next_tab(&mut self, by: usize) {
        let i = TABS.iter().position(|(t, _)| *t == self.tab).unwrap_or(0);
        self.tab = TABS[(i + by) % TABS.len()].0;
    }

    fn sel_mut(&mut self, which: Sel) -> &mut usize {
        match which {
            Sel::Mixer => &mut self.mixer_sel,
            Sel::Effects => &mut self.effects_sel,
        }
    }

    fn nudge(&mut self, p: Param, steps: f32) {
        let c = params::control(p);
        self.params.set(p, self.params.get(p) + steps * c.step);
        self.message = format!("{} {:+.0} {}", c.label, self.params.get(p), c.unit);
    }

    fn next_preset(&mut self) {
        let i = self.preset.map_or(0, |i| (i + 1) % params::PRESETS.len());
        let (name, values) = params::PRESETS[i];
        for (p, v) in values.iter() {
            self.params.set(*p, *v);
        }
        self.preset = Some(i);
        self.message = format!("Voice preset: {name}");
    }

    fn on_slider_key(&mut self, key: KeyEvent, list: &[Param], which: Sel) {
        let len = list.len();
        let sel = self.sel_mut(which);
        match key.code {
            KeyCode::Up => *sel = (*sel + len - 1) % len,
            KeyCode::Down => *sel = (*sel + 1) % len,
            KeyCode::Left | KeyCode::Right => {
                let p = list[*sel];
                let c = params::control(p);
                let dir = if key.code == KeyCode::Left { -1.0 } else { 1.0 };
                self.params.set(p, self.params.get(p) + dir * c.step);
            }
            _ => {}
        }
    }

    fn on_setup_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up => self.setup_sel = (self.setup_sel + SETUP_ROWS - 1) % SETUP_ROWS,
            KeyCode::Down => self.setup_sel = (self.setup_sel + 1) % SETUP_ROWS,
            KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
                let fwd = key.code != KeyCode::Left;
                match self.setup_sel {
                    0 => {
                        let names: Vec<String> =
                            self.devices.inputs.iter().map(|d| d.name.clone()).collect();
                        cycle(&mut self.settings.mic_device, &names, fwd);
                    }
                    1 => {
                        let names: Vec<String> = self
                            .devices
                            .outputs
                            .iter()
                            .map(|d| d.name.clone())
                            .collect();
                        cycle(&mut self.settings.singer_device, &names, fwd);
                    }
                    2 => {
                        let names: Vec<String> = self
                            .devices
                            .outputs
                            .iter()
                            .map(|d| d.name.clone())
                            .collect();
                        cycle(&mut self.settings.listener_device, &names, fwd);
                    }
                    3 => {
                        let sizes = [32u32, 64, 128, 256, 512];
                        let i = sizes
                            .iter()
                            .position(|s| *s == self.settings.buffer_frames)
                            .unwrap_or(2);
                        let i = if fwd {
                            (i + 1).min(4)
                        } else {
                            i.saturating_sub(1)
                        };
                        self.settings.buffer_frames = sizes[i];
                    }
                    _ => {}
                }
                self.message = "Press r to restart audio with these settings".into();
            }
            KeyCode::Char('c') => self.start_calibration(Target::Singer),
            KeyCode::Char('b') => self.start_calibration(Target::Listener),
            KeyCode::Char('r') => {
                let _ = self.settings.save();
                self.devices = devices::list().unwrap_or_default();
                self.restart_engine();
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
enum Sel {
    Mixer,
    Effects,
}

/// Steps a device choice through None (default / off) and the device names.
fn cycle(slot: &mut Option<String>, names: &[String], forward: bool) {
    let mut options: Vec<Option<String>> = vec![None];
    options.extend(names.iter().cloned().map(Some));
    let i = options.iter().position(|o| o == slot).unwrap_or(0);
    let n = options.len();
    let j = if forward {
        (i + 1) % n
    } else {
        (i + n - 1) % n
    };
    *slot = options[j].clone();
}
