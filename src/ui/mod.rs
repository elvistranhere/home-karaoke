//! Terminal interface built with ratatui.

use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::DefaultTerminal;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem};
use ratatui::Frame;

use crate::engine::devices::{self, DeviceList};

pub fn run() -> Result<()> {
    let devices = devices::list().unwrap_or_default();
    let terminal = ratatui::init();
    let result = event_loop(terminal, devices);
    ratatui::restore();
    result
}

fn event_loop(mut terminal: DefaultTerminal, devices: DeviceList) -> Result<()> {
    loop {
        terminal.draw(|f| draw(f, &devices))?;
        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press && matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                    return Ok(());
                }
            }
        }
    }
}

fn draw(f: &mut Frame, devices: &DeviceList) {
    let [inputs, outputs, help] = Layout::vertical([
        Constraint::Percentage(45),
        Constraint::Percentage(45),
        Constraint::Length(1),
    ])
    .areas(f.area());
    let item = |d: &devices::DeviceInfo| {
        let style = if d.is_default {
            Style::new().add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        ListItem::new(Line::styled(
            format!("{}  ({} ch, {} Hz)", d.name, d.channels, d.sample_rate),
            style,
        ))
    };
    f.render_widget(
        List::new(devices.inputs.iter().map(item)).block(Block::bordered().title(" Inputs ")),
        inputs,
    );
    f.render_widget(
        List::new(devices.outputs.iter().map(item)).block(Block::bordered().title(" Outputs ")),
        outputs,
    );
    f.render_widget(Line::styled(" q quit · bold = system default", Style::new().fg(Color::DarkGray)), help);
}
