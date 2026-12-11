//! Interface state, keyboard and mouse handling.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use super::songs::{Focus, SongsState};
use super::spectrum::Analyzer;
use super::widgets::{self, MeterState};
use crate::config::Settings;
use crate::engine::Engine;
use crate::engine::calibrate::{self, Target};
use crate::engine::devices::{self, DeviceList};
use crate::engine::params::{self, Param, Params};
use crate::engine::song::Song;
use crate::recorder::{self, Recording};
use crate::youtube::{Cached, Hit};

/// Work finished on a background thread.
pub enum Done {
    Search(anyhow::Result<Vec<Hit>>),
    /// A YouTube download, by video id.
    Downloaded(String, anyhow::Result<Cached>),
    /// A decoded song and the video to show with it.
    SongLoaded(anyhow::Result<Song>, Option<PathBuf>),
    /// A recorded take, written and converted.
    TakeSaved(anyhow::Result<crate::recorder::Saved>),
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
    (Tab::Songs, "Stage"),
    (Tab::Mixer, "Mixer"),
    (Tab::Effects, "Effects"),
    (Tab::Setup, "Setup"),
];

/// A row on the Setup screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupRow {
    Mic,
    /// The output everyone hears, or the singer's headphones in split mode.
    Output,
    /// Only with separate singer headphones.
    Listener,
    Buffer,
    /// One output for everyone, or separate singer headphones.
    Mode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Ok,
    Warn,
    Error,
}

pub struct Toast {
    pub level: Level,
    pub text: String,
    pub born: Instant,
    /// Toasts with the same key replace each other (e.g. "Key +1", "Key +2").
    pub key: Option<&'static str>,
}

impl Toast {
    pub fn alive(&self) -> bool {
        let life = if self.level == Level::Error { 8 } else { 4 };
        self.born.elapsed() < Duration::from_secs(life)
    }
}

/// Choosing a device for one of the Setup rows.
pub struct Picker {
    pub row: SetupRow,
    pub title: &'static str,
    pub options: Vec<Option<String>>,
    pub none_label: &'static str,
    pub sel: usize,
}

/// Something on screen the mouse can hit, recorded while drawing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zone {
    Tab(Tab),
    SongList(usize),
    Queue(usize),
    /// A slider or fader; the rect is its track, `vertical` for faders.
    Slider {
        param: Param,
        track: Rect,
        vertical: bool,
    },
    Preset(usize),
    SetupRow(usize),
    PickerRow(usize),
    Calibrate(Target),
    Help,
    Record,
}

pub struct App {
    pub quit: bool,
    pub tab: Tab,
    pub settings: Settings,
    pub params: Arc<Params>,
    pub engine: Option<Engine>,
    pub engine_error: Option<String>,
    pub devices: DeviceList,
    pub mixer_sel: usize,
    pub effects_sel: usize,
    pub preset: Option<usize>,
    pub setup_sel: usize,
    pub toasts: Vec<Toast>,
    pub help: bool,
    pub picker: Option<Picker>,
    pub calibrating: Option<(Target, Instant)>,
    pub recording: Option<Recording>,
    /// Text being typed, when the input line is open.
    pub input: Option<(InputKind, String)>,
    pub now_playing: Option<String>,
    pub loading: Option<String>,
    pub songs: SongsState,
    pub analyzer: Option<Analyzer>,
    /// Mic, singer mix, listener mix.
    pub meters: [MeterState; 3],
    /// Frames drawn so far, for spinners.
    pub frame: u64,
    /// Mouse targets from the last frame, topmost last.
    pub hits: Vec<(Rect, Zone)>,
    dragging: Option<Zone>,
    last_glitch_toast: Option<Instant>,
    last_click: Option<(Zone, Instant)>,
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
            engine_error: None,
            devices: devices::list().unwrap_or_default(),
            mixer_sel: 0,
            effects_sel: 0,
            preset: None,
            setup_sel: 0,
            toasts: Vec::new(),
            help: false,
            picker: None,
            calibrating: None,
            recording: None,
            input: None,
            now_playing: None,
            loading: None,
            songs: SongsState::new(),
            analyzer: None,
            meters: [MeterState::default(); 3],
            frame: 0,
            hits: Vec::new(),
            dragging: None,
            last_glitch_toast: None,
            last_click: None,
            done_tx,
            done_rx,
        };
        app.restart_engine();
        app
    }

    // ----- notifications -------------------------------------------------

    pub fn notify(&mut self, level: Level, text: impl Into<String>) {
        self.notify_keyed(level, None, text)
    }

    pub fn notify_keyed(
        &mut self,
        level: Level,
        key: Option<&'static str>,
        text: impl Into<String>,
    ) {
        let text = text.into();
        // Replace an identical or same-kind message instead of stacking.
        self.toasts
            .retain(|t| t.text != text && (key.is_none() || t.key != key));
        self.toasts.push(Toast {
            level,
            text,
            born: Instant::now(),
            key,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }
    pub fn info(&mut self, text: impl Into<String>) {
        self.notify(Level::Info, text)
    }
    pub fn ok(&mut self, text: impl Into<String>) {
        self.notify(Level::Ok, text)
    }
    pub fn warn(&mut self, text: impl Into<String>) {
        self.notify(Level::Warn, text)
    }
    pub fn err(&mut self, text: impl Into<String>) {
        self.notify(Level::Error, text)
    }

    // ----- engine --------------------------------------------------------

    pub fn restart_engine(&mut self) {
        // The song lives in the engine, so it stops with it; so does a take.
        self.stop_recording();
        self.engine = None;
        self.analyzer = None;
        self.now_playing = None;
        self.songs.mpv = None;
        self.calibrating = None;
        match Engine::start(&self.settings, self.params.clone()) {
            Ok(e) => {
                self.engine_error = None;
                self.analyzer = Some(Analyzer::new(e.sample_rate));
                self.ok(format!(
                    "Audio running · {} Hz · {:.1} ms buffers{}",
                    e.sample_rate,
                    e.buffer_ms(),
                    if e.listener_rate.is_some() {
                        " · listeners on"
                    } else {
                        ""
                    }
                ));
                self.engine = Some(e);
            }
            Err(e) => {
                let text = format!("{e:#}");
                self.err(format!("Audio not running: {text}"));
                self.engine_error = Some(text);
            }
        }
        // Use the round trip measured earlier for this setup.
        if let Some(ms) = self
            .settings
            .round_trip_ms
            .get(&self.settings.round_trip_key())
        {
            self.params.set(Param::RoundTrip, *ms);
        }
    }

    fn start_calibration(&mut self, target: Target) {
        if self.engine.is_none() {
            return self.err("Audio is not running");
        }
        if target == Target::Listener
            && (!self.settings.separate_singer || self.settings.listener_device.is_none())
        {
            return self.warn("Pick a listener output first");
        }
        if let Some(engine) = &mut self.engine {
            engine.calibrate(target);
        }
        self.calibrating = Some((target, Instant::now()));
        self.info(match target {
            Target::Singer if self.settings.separate_singer => {
                "Hold a wired headphone cup against the mic…"
            }
            Target::Singer => {
                "Hold a headphone (or the mic near the speaker) — listening for clicks…"
            }
            Target::Listener => "Hold a Bluetooth headphone against the mic…",
        });
    }

    /// Expected length of a measurement, for its progress bar.
    pub fn calibration_secs(target: Target) -> f32 {
        let window = match target {
            Target::Singer => 1.0,
            Target::Listener => 1.2,
        };
        window * calibrate::CLICKS as f32
    }

    fn collect_calibrations(&mut self) {
        let Some(engine) = &mut self.engine else {
            return;
        };
        let results = std::mem::take(&mut engine.calibrations);
        for (target, result) in results {
            self.calibrating = None;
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
                    let what = if target == Target::Singer {
                        "Singer round trip"
                    } else {
                        "Listener delay"
                    };
                    let text = format!(
                        "{what} {:.1} ms · spread {:.1} ms · {}/{} clicks",
                        m.delay_ms,
                        m.spread_ms,
                        m.clicks_heard,
                        calibrate::CLICKS
                    );
                    // Bluetooth wobbles more than a wire; allow 5% of the delay.
                    if m.spread_ms > (m.delay_ms * 0.05).max(2.0) {
                        self.warn(format!("{text} · unsteady, try again"));
                    } else {
                        self.ok(text);
                    }
                }
                Err(e) => self.err(format!("Measurement failed: {e}")),
            }
        }
    }

    /// Runs once per frame.
    pub fn tick(&mut self) {
        self.frame += 1;
        while let Ok(done) = self.done_rx.try_recv() {
            self.on_done(done);
        }
        if let Some(engine) = &mut self.engine {
            engine.poll();
            let st = &engine.status;
            self.meters[0].update(st.mic_peak.get());
            self.meters[1].update(st.singer_peak.get());
            self.meters[2].update(st.listener_peak.get());
            if let Some(a) = &mut self.analyzer {
                if engine.scope.slots() > 0 {
                    a.update(&mut engine.scope);
                } else {
                    a.decay();
                }
            }
        } else {
            for m in &mut self.meters {
                m.update(0.0);
            }
        }
        self.collect_calibrations();
        self.songs_tick();
        let audio_errors: Vec<_> = self
            .engine
            .as_ref()
            .and_then(|engine| {
                engine
                    .errors
                    .lock()
                    .ok()
                    .map(|mut v| std::mem::take(&mut *v))
            })
            .unwrap_or_default();
        for e in audio_errors {
            if e.serious {
                let hint = if e.text.to_lowercase().contains("permission") {
                    " · allow microphone access for your terminal in System Settings"
                } else {
                    " · press r in Setup to restart audio"
                };
                self.err(format!("Audio stopped: {}{hint}", e.text));
            } else if self
                .last_glitch_toast
                .is_none_or(|t| t.elapsed() > Duration::from_secs(30))
            {
                // Glitches are counted in Setup; mention them now and then.
                self.last_glitch_toast = Some(Instant::now());
                self.notify_keyed(
                    Level::Warn,
                    Some("glitch"),
                    "Audio glitch · try a bigger buffer if it keeps happening",
                );
            }
        }
        self.toasts.retain(Toast::alive);
    }

    pub fn shutdown(&mut self) {
        self.songs.mpv = None;
        // Stopping the engine ends the take; then wait for it to be saved.
        let take = self.recording.take();
        self.engine = None;
        if let Some(rec) = take {
            println!("Saving your take…");
            match rec.finish() {
                Ok(saved) => {
                    println!("Saved {}", saved.mix.display());
                    println!("  and the voice alone: {}", saved.voice.display());
                }
                Err(e) => eprintln!("Could not save the take: {e:#}"),
            }
        }
        self.settings.mix = self.params.snapshot();
        let _ = self.settings.save();
    }

    /// Mic underruns, listener underruns and stream glitches.
    pub fn underruns(&self) -> (u32, u32, u32) {
        self.engine.as_ref().map_or((0, 0, 0), |e| {
            (
                e.status.mic_underruns.load(Ordering::Relaxed),
                e.status.listener_underruns.load(Ordering::Relaxed),
                e.status.stream_hiccups.load(Ordering::Relaxed),
            )
        })
    }

    fn on_done(&mut self, done: Done) {
        match done {
            Done::Search(r) => self.on_search_done(r),
            Done::Downloaded(id, r) => self.on_downloaded(id, r),
            Done::SongLoaded(r, video) => self.on_song_loaded(r, video),
            Done::TakeSaved(Ok(saved)) => {
                let name = saved
                    .mix
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let mins = saved.seconds as u64 / 60;
                let secs = saved.seconds as u64 % 60;
                self.notify_keyed(
                    Level::Ok,
                    Some("take"),
                    format!("Saved {mins}:{secs:02} take “{name}” · F opens the folder"),
                );
            }
            Done::TakeSaved(Err(e)) => self.err(format!("Could not save the take: {e:#}")),
        }
    }

    // ----- recording -----------------------------------------------------

    pub(super) fn toggle_recording(&mut self) {
        if self.recording.is_some() {
            self.stop_recording();
        } else {
            let title = self
                .now_playing
                .clone()
                .unwrap_or_else(|| "Freestyle".into());
            self.start_recording(&title);
        }
    }

    pub(super) fn start_recording(&mut self, title: &str) {
        let Some(engine) = &mut self.engine else {
            return self.err("Audio is not running, so there is nothing to record");
        };
        match Recording::start(engine.sample_rate, title, &recorder::takes_dir()) {
            Ok((rec, tx)) => {
                engine.status.record_dropped.store(0, Ordering::Relaxed);
                engine.record(Some(tx));
                self.recording = Some(rec);
                self.notify_keyed(
                    Level::Info,
                    Some("take"),
                    format!("Recording “{title}” · R to stop"),
                );
            }
            Err(e) => self.err(format!("Could not start recording: {e:#}")),
        }
    }

    /// Ends the take; it is saved in the background.
    pub(super) fn stop_recording(&mut self) {
        let Some(rec) = self.recording.take() else {
            return;
        };
        if let Some(engine) = &mut self.engine {
            engine.record(None);
            let dropped = engine.status.record_dropped.load(Ordering::Relaxed);
            if dropped > 0 {
                self.warn(format!(
                    "The disk fell behind: {dropped} frames are missing from this take"
                ));
            }
        }
        let tx = self.done_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Done::TakeSaved(rec.finish()));
        });
    }

    fn open_takes_folder(&mut self) {
        let dir = recorder::takes_dir();
        let _ = std::fs::create_dir_all(&dir);
        match std::process::Command::new("open").arg(&dir).status() {
            Ok(s) if s.success() => {}
            _ => self.info(format!("Takes are in {}", dir.display())),
        }
    }

    // ----- transport -----------------------------------------------------

    pub(super) fn toggle_play(&mut self) {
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

    // ----- keyboard ------------------------------------------------------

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
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => text.clear(),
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

    fn on_picker_key(&mut self, key: KeyEvent) {
        let Some(p) = &mut self.picker else { return };
        let n = p.options.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.picker = None,
            KeyCode::Up | KeyCode::Char('k') => p.sel = (p.sel + n - 1) % n,
            KeyCode::Down | KeyCode::Char('j') => p.sel = (p.sel + 1) % n,
            KeyCode::Enter => self.choose_picker(),
            _ => {}
        }
    }

    fn choose_picker(&mut self) {
        let Some(p) = self.picker.take() else { return };
        let choice = p.options[p.sel].clone();
        let slot = match p.row {
            SetupRow::Mic => &mut self.settings.mic_device,
            SetupRow::Listener => &mut self.settings.listener_device,
            _ => &mut self.settings.singer_device,
        };
        if *slot != choice {
            *slot = choice;
            let _ = self.settings.save();
            self.restart_engine();
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.quit = true;
            return;
        }
        if self.input.is_some() {
            return self.on_input_key(key);
        }
        if self.picker.is_some() {
            return self.on_picker_key(key);
        }
        if self.help {
            self.help = false;
            return;
        }
        match key.code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('R') => self.toggle_recording(),
            KeyCode::Char('F') => self.open_takes_folder(),
            KeyCode::Char(' ') => self.toggle_play(),
            KeyCode::Char('+') | KeyCode::Char('=') => self.nudge(Param::KeyShift, 1.0),
            KeyCode::Char('-') => self.nudge(Param::KeyShift, -1.0),
            KeyCode::Char('v') => {
                let on = self.params.get(Param::VocalReduction) > 0.0;
                self.params
                    .set(Param::VocalReduction, if on { 0.0 } else { 1.0 });
                self.notify_keyed(
                    Level::Info,
                    Some("vocals"),
                    format!("Vocal reduction {}", if on { "off" } else { "on" }),
                );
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
                Tab::Mixer => {
                    let list = self.mixer_params();
                    self.on_slider_key(key, list, Sel::Mixer)
                }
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
        let v = widgets::format_value(c, self.params.get(p));
        self.notify_keyed(Level::Info, Some(c.label), format!("{} {v}", c.label));
    }

    pub(super) fn apply_preset(&mut self, i: usize) {
        let (name, values) = params::PRESETS[i];
        for (p, v) in values.iter() {
            self.params.set(*p, *v);
        }
        self.preset = Some(i);
        self.notify_keyed(Level::Info, Some("preset"), format!("Voice preset: {name}"));
    }

    fn next_preset(&mut self) {
        let i = self.preset.map_or(0, |i| (i + 1) % params::PRESETS.len());
        self.apply_preset(i);
    }

    fn on_slider_key(&mut self, key: KeyEvent, list: &[Param], which: Sel) {
        let len = list.len();
        if *self.sel_mut(which) >= len {
            *self.sel_mut(which) = 0;
        }
        // Faders stand side by side in the mixer, so there ←→ pick a
        // fader and ↑↓ move it; in the effects list it is the other way.
        let (prev, next, lower, raise) = match which {
            Sel::Mixer => (
                [KeyCode::Left, KeyCode::Char('h')],
                [KeyCode::Right, KeyCode::Char('l')],
                KeyCode::Down,
                KeyCode::Up,
            ),
            Sel::Effects => (
                [KeyCode::Up, KeyCode::Char('k')],
                [KeyCode::Down, KeyCode::Char('j')],
                KeyCode::Left,
                KeyCode::Right,
            ),
        };
        let fine = key.modifiers.contains(KeyModifiers::SHIFT);
        let sel = *self.sel_mut(which);
        if prev.contains(&key.code) {
            *self.sel_mut(which) = (sel + len - 1) % len;
        } else if next.contains(&key.code) {
            *self.sel_mut(which) = (sel + 1) % len;
        } else if key.code == lower || key.code == raise {
            let p = list[sel];
            let c = params::control(p);
            let dir = if key.code == lower { -1.0 } else { 1.0 };
            // Shift moves by the smallest step; plain keys a bit faster on
            // wide ranges.
            let coarse = (((c.max - c.min) / 40.0) / c.step).round().clamp(1.0, 5.0) * c.step;
            let step = if fine { c.step } else { coarse };
            self.params.set(p, self.params.get(p) + dir * step);
        } else if key.code == KeyCode::Char('0') {
            // Back to the default value.
            let p = list[sel];
            self.params.set(p, Params::default().get(p));
        }
    }

    pub(super) fn open_picker(&mut self, row: SetupRow) {
        self.devices = devices::list().unwrap_or_default();
        let inputs: Vec<String> = self.devices.inputs.iter().map(|d| d.name.clone()).collect();
        let outputs: Vec<String> = self
            .devices
            .outputs
            .iter()
            .map(|d| d.name.clone())
            .collect();
        let (title, names, current, none_label) = match row {
            SetupRow::Mic => ("Mic", inputs, &self.settings.mic_device, "System default"),
            SetupRow::Listener => (
                "Listener output",
                outputs,
                &self.settings.listener_device,
                "Off",
            ),
            _ if self.settings.separate_singer => (
                "Singer headphones",
                outputs,
                &self.settings.singer_device,
                "System default",
            ),
            _ => (
                "Output",
                outputs,
                &self.settings.singer_device,
                "System default",
            ),
        };
        let mut options: Vec<Option<String>> = vec![None];
        options.extend(names.into_iter().map(Some));
        let sel = options.iter().position(|o| o == current).unwrap_or(0);
        self.picker = Some(Picker {
            row,
            title,
            options,
            none_label,
            sel,
        });
    }

    fn change_buffer(&mut self, forward: bool) {
        let sizes = [32u32, 64, 128, 256, 512];
        let i = sizes
            .iter()
            .position(|s| *s == self.settings.buffer_frames)
            .unwrap_or(2);
        let j = if forward {
            (i + 1).min(4)
        } else {
            i.saturating_sub(1)
        };
        if i != j {
            self.settings.buffer_frames = sizes[j];
            let _ = self.settings.save();
            self.restart_engine();
        }
    }

    /// The Setup rows for the current mode.
    pub fn setup_rows(&self) -> Vec<SetupRow> {
        if self.settings.separate_singer {
            vec![
                SetupRow::Mic,
                SetupRow::Output,
                SetupRow::Listener,
                SetupRow::Buffer,
                SetupRow::Mode,
            ]
        } else {
            vec![
                SetupRow::Mic,
                SetupRow::Output,
                SetupRow::Buffer,
                SetupRow::Mode,
            ]
        }
    }

    /// Mixer controls for the current mode.
    pub fn mixer_params(&self) -> &'static [Param] {
        if self.settings.separate_singer {
            params::MIXER
        } else {
            params::SHARED_MIXER
        }
    }

    fn activate_setup_row(&mut self, row: SetupRow, forward: bool) {
        match row {
            SetupRow::Buffer => self.change_buffer(forward),
            SetupRow::Mode => {
                self.settings.separate_singer = !self.settings.separate_singer;
                let _ = self.settings.save();
                self.mixer_sel = 0;
                self.setup_sel = self
                    .setup_rows()
                    .iter()
                    .position(|r| *r == SetupRow::Mode)
                    .unwrap_or(0);
                self.restart_engine();
                if self.settings.separate_singer {
                    self.info(
                        "Separate singer headphones: pick them and the listener output above",
                    );
                }
            }
            r => self.open_picker(r),
        }
    }

    fn on_setup_key(&mut self, key: KeyEvent) {
        let rows = self.setup_rows();
        let n = rows.len();
        self.setup_sel = self.setup_sel.min(n - 1);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.setup_sel = (self.setup_sel + n - 1) % n,
            KeyCode::Down | KeyCode::Char('j') => self.setup_sel = (self.setup_sel + 1) % n,
            KeyCode::Enter | KeyCode::Right | KeyCode::Left => {
                let row = rows[self.setup_sel];
                let forward = key.code != KeyCode::Left;
                // Left only steps the buffer size back; it opens nothing.
                if forward || row == SetupRow::Buffer {
                    self.activate_setup_row(row, forward);
                }
            }
            KeyCode::Char('c') => self.start_calibration(Target::Singer),
            KeyCode::Char('b') if self.settings.separate_singer => {
                self.start_calibration(Target::Listener)
            }
            KeyCode::Char('r') => {
                self.devices = devices::list().unwrap_or_default();
                self.restart_engine();
            }
            _ => {}
        }
    }

    // ----- mouse ---------------------------------------------------------

    fn hit_at(&self, col: u16, row: u16) -> Option<Zone> {
        let pos = Position::new(col, row);
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(pos))
            .map(|(_, h)| *h)
    }

    pub fn on_mouse(&mut self, m: MouseEvent) {
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(hit) = self.hit_at(m.column, m.row) else {
                    self.help = false;
                    self.picker = None;
                    return;
                };
                let double = self
                    .last_click
                    .is_some_and(|(h, t)| h == hit && t.elapsed() < Duration::from_millis(400));
                self.last_click = Some((hit, Instant::now()));
                self.click(hit, m.column, m.row, double);
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(hit @ Zone::Slider { .. }) = self.dragging {
                    self.set_slider_from_mouse(hit, m.column, m.row);
                }
            }
            MouseEventKind::Up(_) => self.dragging = None,
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let down = m.kind == MouseEventKind::ScrollDown;
                match self.hit_at(m.column, m.row) {
                    Some(Zone::Slider { param, .. }) => {
                        // Scrolling over a control changes it.
                        let c = params::control(param);
                        let dir = if down { -1.0 } else { 1.0 };
                        self.params
                            .set(param, self.params.get(param) + dir * c.step);
                    }
                    Some(Zone::Queue(_)) => {
                        scroll(&mut self.songs.queue_sel, self.songs.queue.len(), down)
                    }
                    Some(Zone::SongList(_)) => {
                        let len = self.songs.list_len();
                        scroll(&mut self.songs.list_sel, len, down)
                    }
                    Some(Zone::PickerRow(_)) => {
                        if let Some(p) = &mut self.picker {
                            scroll(&mut p.sel, p.options.len(), down)
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn click(&mut self, hit: Zone, col: u16, row: u16, double: bool) {
        // A click outside an open popup closes it.
        if self.picker.is_some() && !matches!(hit, Zone::PickerRow(_)) {
            self.picker = None;
            return;
        }
        if self.help && hit != Zone::Help {
            self.help = false;
            return;
        }
        match hit {
            Zone::Tab(t) => self.tab = t,
            Zone::Help => self.help = !self.help,
            Zone::SongList(i) => {
                self.songs.focus = Focus::List;
                self.songs.list_sel = i;
                if double {
                    self.activate_song_list();
                }
            }
            Zone::Queue(i) => {
                self.songs.focus = Focus::Queue;
                self.songs.queue_sel = i;
                if double {
                    self.activate_queue();
                }
            }
            Zone::Slider { param, .. } => {
                let mixer = self.mixer_params();
                let (list, which) = if mixer.contains(&param) {
                    (mixer, Sel::Mixer)
                } else {
                    (params::EFFECTS, Sel::Effects)
                };
                if let Some(i) = list.iter().position(|p| *p == param) {
                    *self.sel_mut(which) = i;
                }
                self.dragging = None;
                self.set_slider_from_mouse(hit, col, row);
                self.dragging = Some(hit);
            }
            Zone::Preset(i) => self.apply_preset(i),
            Zone::SetupRow(i) => {
                self.setup_sel = i;
                if let Some(row) = self.setup_rows().get(i).copied() {
                    self.activate_setup_row(row, true);
                }
            }
            Zone::PickerRow(i) => {
                if let Some(p) = &mut self.picker {
                    p.sel = i;
                }
                self.choose_picker();
            }
            Zone::Calibrate(t) => self.start_calibration(t),
            Zone::Record => self.toggle_recording(),
        }
    }

    fn set_slider_from_mouse(&mut self, hit: Zone, col: u16, row: u16) {
        let Zone::Slider {
            param,
            track,
            vertical,
        } = hit
        else {
            return;
        };
        let c = params::control(param);
        if widgets::is_toggle(c) {
            // A click flips a switch; dragging over it does nothing.
            if self.dragging.is_none() {
                let on = self.params.get(param) >= 0.5;
                self.params.set(param, if on { 0.0 } else { 1.0 });
            }
            return;
        }
        let frac = if vertical {
            let span = track.height.saturating_sub(1).max(1) as f32;
            1.0 - (row.saturating_sub(track.y) as f32 / span)
        } else {
            let span = track.width.saturating_sub(1).max(1) as f32;
            col.saturating_sub(track.x) as f32 / span
        };
        self.params.set(param, widgets::value_at(c, frac));
    }
}

fn scroll(sel: &mut usize, len: usize, down: bool) {
    if len == 0 {
        return;
    }
    *sel = if down {
        (*sel + 1).min(len - 1)
    } else {
        sel.saturating_sub(1)
    };
}

#[derive(Clone, Copy, PartialEq)]
enum Sel {
    Mixer,
    Effects,
}
