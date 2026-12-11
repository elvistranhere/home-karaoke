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
use crate::engine::song::{self, Song};

/// Work finished on a background thread.
pub enum Done {
    SongLoaded(anyhow::Result<Song>),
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
    pub input: Option<String>,
    pub now_playing: Option<String>,
    pub loading: Option<String>,
    done_tx: Sender<Done>,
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
            done_tx,
            done_rx,
        };
        app.restart_engine();
        app
    }

    pub fn restart_engine(&mut self) {
        self.engine = None;
        match Engine::start(&self.settings, self.params.clone()) {
            Ok(e) => {
                self.message = format!(
                    "Audio running at {} Hz, {} frames ({:.1} ms per buffer)",
                    e.sample_rate,
                    e.buffer_frames,
                    e.buffer_ms()
                );
                self.engine = Some(e);
            }
            Err(e) => self.message = format!("Audio not running: {e:#}"),
        }
        // Use the round trip measured earlier for this mic and headphones.
        if let Some(ms) = self.settings.round_trip_ms.get(&self.settings.round_trip_key()) {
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
        let Some(engine) = &mut self.engine else { return };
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
                        if target == Target::Singer { "Singer round trip" } else { "Listener" },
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
        if let Some(engine) = &self.engine {
            if let Ok(mut errs) = engine.errors.lock() {
                if let Some(e) = errs.pop() {
                    self.message = format!("Audio error: {e}");
                    errs.clear();
                }
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.engine = None;
        self.settings.mix = self.params.snapshot();
        let _ = self.settings.save();
    }

    fn on_done(&mut self, done: Done) {
        match done {
            Done::SongLoaded(Ok(song)) => {
                self.loading = None;
                let title = song.title.clone();
                if let Some(engine) = &mut self.engine {
                    engine.load(Arc::new(song));
                    engine.play();
                    self.now_playing = Some(title.clone());
                    self.message = format!("Playing {title}");
                } else {
                    self.message = "Audio is not running; see Setup".into();
                }
            }
            Done::SongLoaded(Err(e)) => {
                self.loading = None;
                self.message = format!("Could not load the song: {e:#}");
            }
        }
    }

    /// Decodes a song file on a background thread.
    pub fn load_file(&mut self, path: PathBuf, title: String) {
        let Some(engine) = &self.engine else {
            self.message = "Audio is not running; see Setup".into();
            return;
        };
        let rate = engine.sample_rate;
        let tx = self.done_tx.clone();
        self.loading = Some(title.clone());
        self.message = format!("Loading {title}…");
        std::thread::spawn(move || {
            let _ = tx.send(Done::SongLoaded(song::load(&path, &title, rate)));
        });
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
        let Some(text) = &mut self.input else { return };
        match key.code {
            KeyCode::Esc => self.input = None,
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) => text.push(c),
            KeyCode::Enter => {
                let text = self.input.take().unwrap_or_default();
                self.submit_input(text.trim().to_string());
            }
            _ => {}
        }
    }

    fn submit_input(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        // Paths dragged into a terminal may be quoted or have escaped spaces.
        let cleaned = text.trim_matches(|c| c == '\'' || c == '"').replace("\\ ", " ");
        let path = PathBuf::from(&cleaned);
        if path.exists() {
            let title = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or(cleaned.clone());
            self.load_file(path, title);
        } else {
            self.message = format!("No such file: {cleaned}");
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
                self.params.set(Param::VocalReduction, if on { 0.0 } else { 1.0 });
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

    fn on_songs_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('o') | KeyCode::Char('/') | KeyCode::Enter => {
                self.input = Some(String::new())
            }
            KeyCode::Char('s') => {
                if let Some(engine) = &mut self.engine {
                    engine.unload();
                }
                self.now_playing = None;
            }
            _ => {}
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
                        cycle(&mut self.settings.mic_device, &names, fwd, false);
                    }
                    1 => {
                        let names: Vec<String> =
                            self.devices.outputs.iter().map(|d| d.name.clone()).collect();
                        cycle(&mut self.settings.singer_device, &names, fwd, false);
                    }
                    2 => {
                        let names: Vec<String> =
                            self.devices.outputs.iter().map(|d| d.name.clone()).collect();
                        cycle(&mut self.settings.listener_device, &names, fwd, true);
                    }
                    3 => {
                        let sizes = [32u32, 64, 128, 256, 512];
                        let i = sizes
                            .iter()
                            .position(|s| *s == self.settings.buffer_frames)
                            .unwrap_or(2);
                        let i = if fwd { (i + 1).min(4) } else { i.saturating_sub(1) };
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
fn cycle(slot: &mut Option<String>, names: &[String], forward: bool, _none_is_off: bool) {
    let mut options: Vec<Option<String>> = vec![None];
    options.extend(names.iter().cloned().map(Some));
    let i = options.iter().position(|o| o == slot).unwrap_or(0);
    let n = options.len();
    let j = if forward { (i + 1) % n } else { (i + n - 1) % n };
    *slot = options[j].clone();
}
