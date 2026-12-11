//! Rendering.

use std::sync::atomic::Ordering;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Gauge, List, ListItem, ListState, Paragraph, Tabs};

use super::app::{App, TABS, Tab};
use crate::engine::params::{self, Param};

const ACCENT: Color = Color::Cyan;

pub fn draw(f: &mut Frame, app: &mut App) {
    let [tabs, body, meters, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(5),
        Constraint::Length(3),
        Constraint::Length(2),
    ])
    .areas(f.area());

    let titles: Vec<String> = TABS
        .iter()
        .enumerate()
        .map(|(i, (_, name))| format!(" {} {} ", i + 1, name))
        .collect();
    let sel = TABS.iter().position(|(t, _)| *t == app.tab).unwrap_or(0);
    f.render_widget(
        Tabs::new(titles)
            .select(sel)
            .highlight_style(Style::new().fg(Color::Black).bg(ACCENT))
            .divider(""),
        tabs,
    );

    match app.tab {
        Tab::Songs => draw_songs(f, body, app),
        Tab::Mixer => draw_sliders(f, body, app, params::MIXER, app.mixer_sel, " Mixer "),
        Tab::Effects => {
            let title = match app.preset {
                Some(i) => format!(" Effects · preset {} (p for next) ", params::PRESETS[i].0),
                None => " Effects · p cycles presets ".to_string(),
            };
            draw_sliders(f, body, app, params::EFFECTS, app.effects_sel, &title)
        }
        Tab::Setup => draw_setup(f, body, app),
    }
    draw_meters(f, meters, app);
    draw_status(f, status, app);
}

fn slider_line(app: &App, p: Param, selected: bool, width: usize) -> Line<'static> {
    let c = params::control(p);
    let v = app.params.get(p);
    let frac = ((v - c.min) / (c.max - c.min)).clamp(0.0, 1.0);
    let bar_w = width.saturating_sub(40).clamp(10, 40);
    let filled = (frac * bar_w as f32).round() as usize;
    let value = if c.unit.is_empty() && c.max == 1.0 && c.step == 1.0 {
        if v >= 0.5 { "on".to_string() } else { "off".to_string() }
    } else if c.unit == "dB" && v <= -59.5 {
        "off".to_string()
    } else {
        format!("{v:.1} {}", c.unit)
    };
    let style = if selected {
        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    Line::from(vec![
        Span::styled(format!("{:<22}", c.label), style),
        Span::styled("█".repeat(filled), Style::new().fg(ACCENT)),
        Span::styled("─".repeat(bar_w - filled), Style::new().fg(Color::DarkGray)),
        Span::styled(format!("  {value}"), style),
    ])
}

pub fn draw_sliders(f: &mut Frame, area: Rect, app: &App, list: &[Param], sel: usize, title: &str) {
    let items: Vec<ListItem> = list
        .iter()
        .enumerate()
        .map(|(i, p)| ListItem::new(slider_line(app, *p, i == sel, area.width as usize)))
        .collect();
    let mut state = ListState::default().with_selected(Some(sel));
    f.render_stateful_widget(
        List::new(items).block(Block::bordered().title(title)),
        area,
        &mut state,
    );
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn draw_songs(f: &mut Frame, area: Rect, app: &App) {
    let [now, input, help] =
        Layout::vertical([Constraint::Length(4), Constraint::Length(3), Constraint::Min(1)]).areas(area);

    let (pos, dur, playing) = app
        .engine
        .as_ref()
        .map(|e| (e.status.seconds(), e.status.duration(), e.status.playing()))
        .unwrap_or((0.0, 0.0, false));
    let title = match (&app.loading, &app.now_playing) {
        (Some(t), _) => format!("Loading {t}…"),
        (None, Some(t)) => format!("{} {t}", if playing { "▶" } else { "⏸" }),
        (None, None) => "Nothing loaded".into(),
    };
    let ratio = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) } else { 0.0 };
    let block = Block::bordered().title(" Now playing ");
    let inner = block.inner(now);
    f.render_widget(block, now);
    let [t, g] = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(inner);
    f.render_widget(Line::raw(title).bold(), t);
    f.render_widget(
        Gauge::default()
            .ratio(ratio)
            .label(format!("{} / {}", fmt_time(pos), fmt_time(dur)))
            .gauge_style(Style::new().fg(ACCENT).bg(Color::Black)),
        g,
    );

    let (text, style) = match &app.input {
        Some(t) => (format!("{t}█"), Style::new().fg(ACCENT)),
        None => ("press o to open a song file".to_string(), Style::new().dark_gray()),
    };
    f.render_widget(
        Paragraph::new(Line::styled(text, style)).block(Block::bordered().title(" Song file ")),
        input,
    );
    f.render_widget(
        Paragraph::new("o open a file (drag it into the terminal) · space play/pause · [ ] seek 5 s · s stop · +/- key · v vocal reduction")
            .dark_gray(),
        help,
    );
}

fn draw_setup(f: &mut Frame, area: Rect, app: &App) {
    let s = &app.settings;
    let rows = [
        ("Mic", s.mic_device.clone().unwrap_or("System default".into())),
        ("Singer headphones", s.singer_device.clone().unwrap_or("System default".into())),
        ("Listener output", s.listener_device.clone().unwrap_or("Off".into())),
        ("Buffer size", format!("{} frames", s.buffer_frames)),
    ];
    let mut lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .map(|(i, (k, v))| {
            let style = if i == app.setup_sel {
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            Line::from(vec![Span::styled(format!("{k:<20}"), style), Span::styled(v.clone(), style)])
        })
        .collect();
    lines.push(Line::raw(""));
    let rt = s.round_trip_ms.get(&s.round_trip_key());
    lines.push(Line::raw(match rt {
        Some(ms) => format!("Singer round trip: {ms:.1} ms (measured)"),
        None => "Singer round trip: not measured yet, press c".to_string(),
    }));
    if let Some(dev) = &s.listener_device {
        lines.push(Line::raw(match s.listener_delay_ms.get(dev) {
            Some(ms) => format!("Listener delay: {ms:.0} ms (measured)"),
            None => "Listener delay: not measured yet, press b".to_string(),
        }));
    }
    lines.push(Line::raw(""));
    lines.push(Line::raw("←/→ change · r restart audio · c measure singer round trip · b measure listener delay").dark_gray());
    lines.push(Line::raw(
        "Use wired headphones for the singer and a wired or USB mic. Pick the Multi-Output Device (Audio MIDI Setup) as the listener output.",
    ).dark_gray());
    f.render_widget(
        Paragraph::new(lines)
            .wrap(ratatui::widgets::Wrap { trim: true })
            .block(Block::bordered().title(" Setup ")),
        area,
    );
}

fn meter(label: &str, v: f32) -> Gauge<'_> {
    let db = 20.0 * v.max(1e-5).log10();
    let ratio = ((db + 60.0) / 60.0).clamp(0.0, 1.0) as f64;
    let color = if v > 0.9 { Color::Red } else if v > 0.5 { Color::Yellow } else { Color::Green };
    Gauge::default()
        .label(format!("{label} {db:>5.0} dB"))
        .ratio(ratio)
        .gauge_style(Style::new().fg(color).bg(Color::Black))
}

fn draw_meters(f: &mut Frame, area: Rect, app: &App) {
    let [a, b, c] = Layout::horizontal([Constraint::Ratio(1, 3); 3]).areas(area);
    let block = Block::bordered();
    let inner = |r: Rect| block.inner(r);
    if let Some(engine) = &app.engine {
        let st = &engine.status;
        f.render_widget(block.clone().title(" Mic "), a);
        f.render_widget(meter("", st.mic_peak.get()), inner(a));
        f.render_widget(block.clone().title(" Singer "), b);
        f.render_widget(meter("", st.singer_peak.get()), inner(b));
        f.render_widget(block.clone().title(" Listeners "), c);
        f.render_widget(meter("", st.listener_peak.get()), inner(c));
    } else {
        f.render_widget(Paragraph::new("Audio stopped").block(block), area);
    }
}

fn draw_status(f: &mut Frame, area: Rect, app: &App) {
    let mut info = String::new();
    if let Some(engine) = &app.engine {
        let st = &engine.status;
        info = format!(
            "mic underruns {} · listener underruns {} · listener queue {:.0} ms · drift {:+.0} ppm",
            st.mic_underruns.load(Ordering::Relaxed),
            st.listener_underruns.load(Ordering::Relaxed),
            st.listener_fill_ms.get(),
            st.listener_drift_ppm.get(),
        );
    }
    let lines = vec![
        Line::raw(app.message.clone()).fg(ACCENT),
        Line::raw(format!("Tab/1-9 switch · ↑↓ select · ←→ adjust · q quit   {info}")).dark_gray(),
    ];
    f.render_widget(Paragraph::new(lines), area);
}
