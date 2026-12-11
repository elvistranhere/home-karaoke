//! Interface state and key handling.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};

use crate::config::Settings;
use crate::engine::Engine;
use crate::engine::devices::{self, DeviceList};
use crate::engine::params::{self, Param, Params};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Mixer,
    Setup,
}

pub const TABS: &[(Tab, &str)] = &[(Tab::Mixer, "Mixer"), (Tab::Setup, "Setup")];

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
    pub setup_sel: usize,
    pub message: String,
}

impl App {
    pub fn new() -> Self {
        let settings = Settings::load();
        let params = Arc::new(Params::default());
        params.apply(&settings.mix);
        let mut app = Self {
            quit: false,
            tab: Tab::Mixer,
            settings,
            params,
            engine: None,
            devices: devices::list().unwrap_or_default(),
            mixer_sel: 0,
            setup_sel: 0,
            message: String::new(),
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
    }

    pub fn tick(&mut self) {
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

    pub fn on_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Tab => self.next_tab(1),
            KeyCode::BackTab => self.next_tab(TABS.len() - 1),
            KeyCode::Char(c @ '1'..='9') => {
                if let Some((t, _)) = TABS.get(c as usize - '1' as usize) {
                    self.tab = *t;
                }
            }
            _ => match self.tab {
                Tab::Mixer => self.on_slider_key(key, params::MIXER, Sel::Mixer),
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
        }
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
