//! Rendering. Every screen records its clickable areas in `hits` as it
//! draws, so the mouse always matches what is on screen.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Cell, Clear, Gauge, Padding, Paragraph, Row, Scrollbar,
    ScrollbarOrientation, ScrollbarState, Table, Wrap,
};

use super::app::{App, InputKind, Level, SetupRow, TABS, Tab, Zone};
use super::songs::{Focus, ListMode};
use super::theme;
use super::widgets::{self, MeterState};
use crate::engine::calibrate::Target;
use crate::engine::params::{self, Param};

type Hits = Vec<(Rect, Zone)>;

const MIN_W: u16 = 64;
const MIN_H: u16 = 20;

pub fn draw(f: &mut Frame, app: &mut App) {
    let mut hits: Hits = Vec::new();
    let area = f.area();
    if area.width < MIN_W || area.height < MIN_H {
        let msg = Paragraph::new(vec![
            Line::styled("♪ home-karaoke", theme::title().fg(theme::accent())),
            Line::raw(""),
            Line::styled(
                format!("Make the window at least {MIN_W}×{MIN_H}"),
                theme::dim(),
            ),
            Line::styled(
                format!("(now {}×{})", area.width, area.height),
                theme::dim(),
            ),
        ])
        .alignment(Alignment::Center);
        let [mid] = Layout::vertical([Constraint::Length(4)])
            .flex(Flex::Center)
            .areas(area);
        f.render_widget(msg, mid);
        app.hits = hits;
        return;
    }

    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(area);
    draw_header(f, header, app, &mut hits);
    match app.tab {
        Tab::Songs => draw_stage(f, body, app, &mut hits),
        Tab::Mixer => draw_mixer(f, body, app, &mut hits),
        Tab::Effects => draw_effects(f, body, app, &mut hits),
        Tab::Setup => draw_setup(f, body, app, &mut hits),
    }
    draw_footer(f, footer, app);

    if app.picker.is_some() {
        draw_picker(f, area, app, &mut hits);
    }
    if app.help {
        draw_help(f, area, &mut hits);
    }
    draw_toasts(f, body, app);
    app.hits = hits;
}

// ----- frame pieces ------------------------------------------------------

fn panel(title: impl Into<Line<'static>>, focused: bool) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::panel_border(focused))
        .title(title.into())
        .title_style(if focused {
            theme::title().fg(theme::accent())
        } else {
            theme::title()
        })
}

fn title_spans(parts: Vec<Span<'static>>) -> Line<'static> {
    let mut v = vec![Span::raw(" ")];
    v.extend(parts);
    v.push(Span::raw(" "));
    Line::from(v)
}

fn draw_header(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let buf = f.buffer_mut();
    let logo = " ♪ home-karaoke ";
    buf.set_string(
        area.x,
        area.y,
        logo,
        Style::new()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD),
    );
    let mut x = area.x + logo.chars().count() as u16 + 1;
    for (i, (tab, name)) in TABS.iter().enumerate() {
        let label = format!(" {} {} ", i + 1, name);
        let w = label.chars().count() as u16;
        let style = if *tab == app.tab {
            Style::new()
                .fg(Color::Black)
                .bg(theme::accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(theme::subtext())
        };
        buf.set_string(x, area.y, &label, style);
        hits.push((Rect::new(x, area.y, w, 1), Zone::Tab(*tab)));
        x += w + 1;
    }

    // Recording indicator, clickable.
    let rec = match &app.recording {
        Some(r) => {
            let s = r.started.elapsed().as_secs();
            let dot = if (app.frame / 15).is_multiple_of(2) {
                "●"
            } else {
                " "
            };
            format!(" {dot} REC {}:{:02} ", s / 60, s % 60)
        }
        None => " ○ R record ".to_string(),
    };
    let rec_w = rec.chars().count() as u16;
    if x + rec_w + 1 < area.right() {
        let style = if app.recording.is_some() {
            Style::new()
                .fg(Color::Black)
                .bg(theme::red())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(theme::muted())
        };
        buf.set_string(x + 1, area.y, &rec, style);
        hits.push((Rect::new(x + 1, area.y, rec_w, 1), Zone::Record));
    }

    // Audio status on the right.
    let (dot, text, color) = match &app.engine {
        Some(e) => (
            "●",
            format!(
                " {:.1} kHz · {:.1} ms{} ",
                e.sample_rate as f32 / 1000.0,
                e.buffer_ms(),
                if e.listener_rate.is_some() {
                    " · listeners"
                } else {
                    ""
                }
            ),
            theme::green(),
        ),
        None => ("●", " audio off ".to_string(), theme::red()),
    };
    let help = " ? help ";
    let right_w = (1 + text.chars().count() + help.chars().count()) as u16;
    if area.width > x - area.x + right_w {
        let rx = area.right() - right_w;
        buf.set_string(rx, area.y, dot, Style::new().fg(color));
        buf.set_string(rx + 1, area.y, &text, Style::new().fg(theme::subtext()));
        let hx = rx + 1 + text.chars().count() as u16;
        buf.set_string(hx, area.y, help, Style::new().fg(theme::muted()));
        hits.push((
            Rect::new(hx, area.y, help.chars().count() as u16, 1),
            Zone::Help,
        ));
    }
}

fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let hints: &[(&str, &str)] = if let Some((kind, _)) = &app.input {
        match kind {
            InputKind::Search => &[("⏎", "search"), ("esc", "cancel"), ("^U", "clear")],
            InputKind::File => &[("⏎", "open"), ("esc", "cancel"), ("^U", "clear")],
        }
    } else if app.picker.is_some() {
        &[("↑↓", "choose"), ("⏎", "use it"), ("esc", "cancel")]
    } else {
        match app.tab {
            Tab::Songs => &[
                ("/", "search"),
                ("⏎", "queue/play"),
                ("␣", "pause"),
                ("n", "next"),
                ("+-", "key"),
                ("v", "vocals"),
                ("R", "record"),
                ("?", "help"),
                ("q", "quit"),
            ],
            Tab::Mixer => &[
                ("←→", "fader"),
                ("↑↓", "move"),
                ("⇧", "fine"),
                ("0", "reset"),
                ("?", "help"),
                ("q", "quit"),
            ],
            Tab::Effects => &[
                ("↑↓", "control"),
                ("←→", "change"),
                ("p", "preset"),
                ("0", "reset"),
                ("?", "help"),
            ],
            Tab::Setup if app.settings.separate_singer => &[
                ("↑↓", "row"),
                ("⏎", "change"),
                ("c", "measure singer"),
                ("b", "measure listeners"),
                ("r", "restart"),
            ],
            Tab::Setup => &[
                ("↑↓", "row"),
                ("⏎", "change"),
                ("c", "measure round trip"),
                ("r", "restart"),
                ("?", "help"),
            ],
        }
    };
    f.render_widget(Paragraph::new(widgets::key_hints(hints)), area);
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Keeps the selected row in view; returns the first visible row.
fn window(sel: usize, len: usize, visible: usize) -> usize {
    if visible == 0 || len <= visible {
        return 0;
    }
    sel.saturating_sub(visible / 2).min(len - visible)
}

fn empty_state(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
    let h = lines.len() as u16;
    let [mid] = Layout::vertical([Constraint::Length(h)])
        .flex(Flex::Center)
        .areas(area);
    f.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        mid,
    );
}

// ----- Stage -------------------------------------------------------------

fn draw_stage(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let spectrum_h = match area.height {
        h if h >= 34 => 10,
        h if h >= 28 => 7,
        h if h >= 24 => 5,
        _ => 0,
    };
    let [top, spec, search, lists] = Layout::vertical([
        Constraint::Length(9),
        Constraint::Length(spectrum_h),
        Constraint::Length(3),
        Constraint::Min(4),
    ])
    .areas(area);

    let meters_w = if top.width >= 90 { 26 } else { 0 };
    let [now, meters] =
        Layout::horizontal([Constraint::Min(30), Constraint::Length(meters_w)]).areas(top);
    draw_now_playing(f, now, app);
    if meters_w > 0 {
        draw_meters(f, meters, app);
    }
    if spectrum_h > 0 {
        let block = panel(
            title_spans(vec![
                Span::styled("▲ music", Style::new().fg(theme::song()).bold()),
                Span::styled("  ▼ your voice", Style::new().fg(theme::voice()).bold()),
            ]),
            false,
        );
        let inner = block.inner(spec);
        f.render_widget(block, spec);
        if let Some(a) = &app.analyzer {
            widgets::spectrum(f.buffer_mut(), inner, &a.song_bands, &a.voice_bands);
        }
    }
    draw_search_bar(f, search, app);

    let stacked = lists.width < 96;
    let [left, right] = if stacked {
        Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(lists)
    } else {
        Layout::horizontal([Constraint::Percentage(62), Constraint::Percentage(38)]).areas(lists)
    };
    draw_song_list(f, left, app, hits);
    draw_queue(f, right, app, hits);
}

fn draw_now_playing(f: &mut Frame, area: Rect, app: &App) {
    let block = panel(" Now playing ", false).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let (pos, dur, playing) = app
        .engine
        .as_ref()
        .map(|e| (e.status.seconds(), e.status.duration(), e.status.playing()))
        .unwrap_or((0.0, 0.0, false));
    let has_song = app.now_playing.is_some();

    let (icon, icon_color) = if app.loading.is_some() {
        (widgets::spinner(app.frame), theme::accent())
    } else if playing {
        ("▶", theme::green())
    } else if has_song {
        ("⏸", theme::yellow())
    } else {
        ("■", theme::muted())
    };
    let title = match (&app.loading, &app.now_playing) {
        (Some(t), _) => format!("Loading {t}"),
        (None, Some(t)) => t.clone(),
        (None, None) => "Nothing playing".into(),
    };
    let next = app.songs.queue.first().map(|q| q.title.clone());
    let subtitle = match (has_song || app.loading.is_some(), next) {
        (_, Some(n)) => format!("Up next · {n}"),
        (true, None) => "Up next · nothing queued".into(),
        (false, None) => "Press / to find a song, or o to open a file".into(),
    };

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .split(inner);
    f.render_widget(
        Line::from(vec![
            Span::styled(format!("{icon} "), Style::new().fg(icon_color).bold()),
            Span::styled(
                title,
                Style::new().fg(theme::text()).add_modifier(Modifier::BOLD),
            ),
        ]),
        rows[0],
    );
    f.render_widget(Line::styled(subtitle, theme::dim()), rows[1]);

    // Progress: elapsed ━━━━●──── remaining.
    let w = rows[3].width as usize;
    let left = fmt_time(pos);
    let right = if dur > 0.0 {
        format!("-{}", fmt_time(dur - pos))
    } else {
        "0:00".into()
    };
    let track_w = w.saturating_sub(left.len() + right.len() + 2).max(4);
    let frac = if dur > 0.0 {
        (pos / dur).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let head = (frac * (track_w - 1) as f64).round() as usize;
    let filled = if has_song {
        theme::song()
    } else {
        theme::border()
    };
    f.render_widget(
        Line::from(vec![
            Span::styled(format!("{left} "), Style::new().fg(theme::subtext())),
            Span::styled("━".repeat(head), Style::new().fg(filled)),
            Span::styled(
                if has_song { "●" } else { "─" },
                Style::new().fg(if has_song {
                    theme::text()
                } else {
                    theme::border()
                }),
            ),
            Span::styled(
                "─".repeat(track_w.saturating_sub(head + 1)),
                Style::new().fg(theme::border()),
            ),
            Span::styled(format!(" {right}"), Style::new().fg(theme::subtext())),
        ]),
        rows[3],
    );

    // Badges for what is changing the sound.
    let mut badges: Vec<Span> = Vec::new();
    let key = app.params.get(Param::KeyShift);
    if key != 0.0 {
        badges.push(widgets::badge(format!("KEY {key:+.0}"), theme::peach()));
        badges.push(Span::raw(" "));
    }
    let vr = app.params.get(Param::VocalReduction);
    if vr > 0.0 {
        badges.push(widgets::badge(
            format!("VOCALS −{:.0}%", vr * 100.0),
            theme::voice(),
        ));
        badges.push(Span::raw(" "));
    }
    if let Some(i) = app.preset {
        badges.push(widgets::badge(
            params::PRESETS[i].0.to_uppercase(),
            theme::accent(),
        ));
        badges.push(Span::raw(" "));
    }
    if app.recording.is_some() {
        badges.push(widgets::badge("● REC", theme::red()));
        badges.push(Span::raw(" "));
    }
    if app.songs.mpv.is_some() {
        badges.push(widgets::badge("VIDEO", theme::green()));
        badges.push(Span::raw(" "));
    }
    if app
        .engine
        .as_ref()
        .is_some_and(|e| e.listener_rate.is_some())
    {
        badges.push(widgets::badge(
            format!("LISTENERS +{:.0} ms", app.params.get(Param::RoundTrip)),
            theme::song(),
        ));
    }
    f.render_widget(Line::from(badges), rows[4]);
}

fn draw_meters(f: &mut Frame, area: Rect, app: &App) {
    let block = panel(" Levels ", false);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let mut specs: Vec<(&str, MeterState, Color)> = vec![("MIC", app.meters[0], theme::voice())];
    if app.settings.separate_singer {
        specs.push(("YOU", app.meters[1], theme::accent()));
        specs.push(("ROOM", app.meters[2], theme::song()));
    } else {
        specs.push(("OUT", app.meters[1], theme::song()));
    }
    let cols = Layout::horizontal(vec![Constraint::Ratio(1, specs.len() as u32); specs.len()])
        .split(inner);
    for (i, (label, m, tint)) in specs.into_iter().enumerate() {
        widgets::meter(f.buffer_mut(), cols[i], label, m, tint);
    }
}

fn draw_search_bar(f: &mut Frame, area: Rect, app: &App) {
    let (label, line, focused) = match &app.input {
        Some((kind, t)) => {
            let label = match kind {
                InputKind::Search => " Search YouTube ",
                InputKind::File => " Open a song file ",
            };
            let cursor = if (app.frame / 15).is_multiple_of(2) {
                "▏"
            } else {
                " "
            };
            (
                label,
                Line::from(vec![
                    Span::styled(
                        if *kind == InputKind::Search {
                            " "
                        } else {
                            "› "
                        },
                        Style::new().fg(theme::accent()),
                    ),
                    Span::styled(t.clone(), Style::new().fg(theme::text())),
                    Span::styled(cursor, Style::new().fg(theme::accent())),
                ]),
                true,
            )
        }
        None if app.songs.searching => (
            " Search ",
            Line::from(vec![
                Span::styled(
                    format!("{} ", widgets::spinner(app.frame)),
                    Style::new().fg(theme::accent()),
                ),
                Span::styled("Searching YouTube…", theme::dim()),
            ]),
            false,
        ),
        None => (
            " Search ",
            Line::from(vec![
                Span::styled(
                    " / ",
                    Style::new().fg(theme::text()).bg(theme::surface()).bold(),
                ),
                Span::styled(" search YouTube or paste a link    ", theme::dim()),
                Span::styled(
                    " o ",
                    Style::new().fg(theme::text()).bg(theme::surface()).bold(),
                ),
                Span::styled(" open a local file", theme::dim()),
            ]),
            false,
        ),
    };
    f.render_widget(Paragraph::new(line).block(panel(label, focused)), area);
}

fn draw_song_list(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let s = &app.songs;
    let focused = s.focus == Focus::List && app.input.is_none();
    let (title, count) = match s.mode {
        ListMode::Results => ("Results", s.results.len()),
        ListMode::Library => ("Library", s.library.len()),
    };
    let other = if s.mode == ListMode::Results {
        "library"
    } else {
        "results"
    };
    let block = panel(
        title_spans(vec![
            Span::raw(format!("{title} ")),
            Span::styled(format!("{count}"), Style::new().fg(theme::muted())),
            Span::styled(
                format!("  l {other}"),
                Style::new()
                    .fg(theme::muted())
                    .remove_modifier(Modifier::BOLD),
            ),
        ]),
        focused,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);

    if count == 0 {
        let lines = match s.mode {
            ListMode::Results if s.searching => vec![Line::styled(
                format!("{} Searching…", widgets::spinner(app.frame)),
                Style::new().fg(theme::accent()),
            )],
            ListMode::Results => vec![
                Line::styled("No search yet", theme::title()),
                Line::raw(""),
                Line::styled("Press / and type a song or artist.", theme::dim()),
                Line::styled("“karaoke” is added for you, so the", theme::dim()),
                Line::styled("videos come with lyrics on screen.", theme::dim()),
            ],
            ListMode::Library => vec![
                Line::styled("Your library is empty", theme::title()),
                Line::raw(""),
                Line::styled("Songs you download land here", theme::dim()),
                Line::styled("and play without the internet.", theme::dim()),
            ],
        };
        empty_state(f, inner, lines);
        return;
    }

    let visible = inner.height.saturating_sub(1) as usize; // header row
    let first = window(s.list_sel, count, visible);
    let header = Row::new(vec!["", "Title", "Channel", "Time"])
        .style(Style::new().fg(theme::muted()).bold());
    let mut rows = Vec::new();
    for i in first..(first + visible).min(count) {
        let (cached, title, channel, dur) = match s.mode {
            ListMode::Results => {
                let h = &s.results[i];
                let cached = s.library.iter().any(|c| c.hit.id == h.id);
                let downloading = s.downloading.contains(&h.id);
                let mark = if downloading {
                    widgets::spinner(app.frame)
                } else if cached {
                    "●"
                } else {
                    " "
                };
                (
                    mark,
                    h.title.clone(),
                    h.channel.clone().unwrap_or_default(),
                    h.duration,
                )
            }
            ListMode::Library => {
                let c = &s.library[i];
                let mark = if c.video.is_some() { "●" } else { "○" };
                (
                    mark,
                    c.hit.title.clone(),
                    c.hit.channel.clone().unwrap_or_default(),
                    c.hit.duration,
                )
            }
        };
        let style = if i == s.list_sel {
            if focused {
                theme::selected_row()
            } else {
                Style::new().bg(theme::surface())
            }
        } else {
            Style::new().fg(theme::text())
        };
        rows.push(
            Row::new(vec![
                Cell::from(Span::styled(cached, Style::new().fg(theme::green()))),
                Cell::from(title),
                Cell::from(Span::styled(channel, Style::new().fg(theme::subtext()))),
                Cell::from(Span::styled(
                    dur.map(fmt_time).unwrap_or_default(),
                    Style::new().fg(theme::subtext()),
                )),
            ])
            .style(style),
        );
        hits.push((
            Rect::new(inner.x, inner.y + 1 + (i - first) as u16, inner.width, 1),
            Zone::SongList(i),
        ));
    }
    let channel_w = if inner.width > 70 { 18 } else { 0 };
    let table = Table::new(
        rows,
        [
            Constraint::Length(1),
            Constraint::Min(10),
            Constraint::Length(channel_w),
            Constraint::Length(5),
        ],
    )
    .header(header)
    .column_spacing(1);
    f.render_widget(table, inner);
    if count > visible {
        let mut sb = ScrollbarState::new(count.saturating_sub(visible)).position(first);
        f.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .thumb_style(Style::new().fg(theme::muted()))
                .track_style(Style::new().fg(theme::border())),
            area.inner(ratatui::layout::Margin {
                horizontal: 0,
                vertical: 1,
            }),
            &mut sb,
        );
    }
}

fn draw_queue(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let s = &app.songs;
    let focused = s.focus == Focus::Queue && app.input.is_none();
    let block = panel(
        title_spans(vec![
            Span::raw("Queue "),
            Span::styled(
                format!("{}", s.queue.len()),
                Style::new().fg(theme::muted()),
            ),
        ]),
        focused,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    if s.queue.is_empty() {
        empty_state(
            f,
            inner,
            vec![
                Line::styled("Queue is empty", theme::title()),
                Line::raw(""),
                Line::styled("⏎ on a song adds it here.", theme::dim()),
                Line::styled("Songs play one after another.", theme::dim()),
            ],
        );
        return;
    }
    let visible = inner.height as usize;
    let first = window(s.queue_sel, s.queue.len(), visible);
    for (row, i) in (first..(first + visible).min(s.queue.len())).enumerate() {
        let q = &s.queue[i];
        let y = inner.y + row as u16;
        let rect = Rect::new(inner.x, y, inner.width, 1);
        let selected = i == s.queue_sel;
        let base = if selected {
            if focused {
                theme::selected_row()
            } else {
                Style::new().bg(theme::surface())
            }
        } else {
            Style::new().fg(theme::text())
        };
        let status = if q.ready() {
            Span::styled("✓", Style::new().fg(theme::green()))
        } else {
            Span::styled(
                widgets::spinner(app.frame),
                Style::new().fg(theme::accent()),
            )
        };
        let line = Line::from(vec![
            Span::styled(format!("{:>2} ", i + 1), Style::new().fg(theme::muted())),
            status,
            Span::raw(" "),
            Span::raw(q.title.clone()),
        ])
        .style(base);
        f.render_widget(Paragraph::new(line).style(base), rect);
        hits.push((rect, Zone::Queue(i)));
    }
}

// ----- Mixer -------------------------------------------------------------

fn draw_mixer(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    if !app.settings.separate_singer {
        // One mix for everyone: a single strip, centred.
        let [strip_area] = Layout::horizontal([Constraint::Max(80)])
            .flex(Flex::Center)
            .areas(area);
        let output = app
            .settings
            .singer_device
            .clone()
            .unwrap_or_else(|| "system output".into());
        strip(
            f,
            strip_area,
            app,
            hits,
            &format!("Everyone · {output}"),
            [Param::MicSinger, Param::MusicSinger, Param::MasterSinger],
            Param::RoundTrip,
            app.meters[1],
            "Round trip lines up voice and song in recordings. Measure it in Setup (c). On Bluetooth, the room hears the voice this much behind the music.",
        );
        return;
    }
    let [singer, listeners] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(area);
    strip(
        f,
        singer,
        app,
        hits,
        "◖ Singer · wired headphones",
        [Param::MicSinger, Param::MusicSinger, Param::MasterSinger],
        Param::SingerDryVoice,
        app.meters[1],
        "With direct monitoring on your audio interface, turn the dry voice off: you then hear only the effects from here.",
    );
    strip(
        f,
        listeners,
        app,
        hits,
        "◗ Listeners · Bluetooth",
        [
            Param::MicListener,
            Param::MusicListener,
            Param::MasterListener,
        ],
        Param::RoundTrip,
        app.meters[2],
        "The song is held back by the round trip so your voice lands on the beat. Measure it in Setup (c).",
    );
}

#[allow(clippy::too_many_arguments)]
fn strip(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    title: &str,
    faders: [Param; 3],
    extra: Param,
    meter: MeterState,
    note: &str,
) {
    let list = app.mixer_params();
    let sel_param = list[app.mixer_sel.min(list.len() - 1)];
    let focused = faders.contains(&sel_param) || extra == sel_param;
    let block = panel(format!(" {title} "), focused).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);
    // Faders read best at up to ~20 rows; centre the strip in taller windows.
    let fader_h = inner.height.saturating_sub(5).min(20);
    let [content] = Layout::vertical([Constraint::Length(fader_h + 5)])
        .flex(Flex::Center)
        .areas(inner);
    let [fader_area, _, extra_area, note_area] = Layout::vertical([
        Constraint::Length(fader_h),
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(2),
    ])
    .areas(content);
    let cols = Layout::horizontal([
        Constraint::Ratio(1, 4),
        Constraint::Ratio(1, 4),
        Constraint::Ratio(1, 4),
        Constraint::Ratio(1, 4),
    ])
    .split(fader_area);
    let tints = [theme::voice(), theme::song(), theme::accent()];
    for (i, p) in faders.iter().enumerate() {
        let c = params::control(*p);
        let track = widgets::fader(
            f.buffer_mut(),
            cols[i],
            c,
            app.params.get(*p),
            *p == sel_param,
            tints[i],
        );
        hits.push((
            track,
            Zone::Slider {
                param: *p,
                track,
                vertical: true,
            },
        ));
    }
    widgets::meter(f.buffer_mut(), cols[3], "OUT", meter, theme::text());

    let c = params::control(extra);
    let label_w = 20;
    let track_w = (extra_area.width as usize).saturating_sub(label_w + 14);
    f.render_widget(
        widgets::slider(
            c,
            app.params.get(extra),
            extra == sel_param,
            label_w,
            track_w,
            theme::accent(),
        ),
        Rect::new(extra_area.x, extra_area.y, extra_area.width, 1),
    );
    let track = if widgets::is_toggle(c) {
        Rect::new(extra_area.x + 2 + label_w as u16, extra_area.y, 7, 1)
    } else {
        Rect::new(
            extra_area.x + 2 + label_w as u16,
            extra_area.y,
            track_w as u16,
            1,
        )
    };
    hits.push((
        track,
        Zone::Slider {
            param: extra,
            track,
            vertical: false,
        },
    ));
    f.render_widget(
        Paragraph::new(note)
            .style(theme::dim())
            .wrap(Wrap { trim: true }),
        note_area,
    );
}

// ----- Effects -----------------------------------------------------------

const CLEANUP: &[Param] = &[
    Param::GateThreshold,
    Param::LowCut,
    Param::EqLow,
    Param::EqMid,
    Param::EqHigh,
    Param::CompThreshold,
    Param::CompRatio,
];
const SPACE: &[Param] = &[
    Param::EchoTime,
    Param::EchoFeedback,
    Param::EchoMix,
    Param::ReverbSize,
    Param::ReverbMix,
];
const SONG: &[Param] = &[Param::KeyShift, Param::VocalReduction];

fn draw_effects(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let sel = params::EFFECTS[app.effects_sel.min(params::EFFECTS.len() - 1)];
    let cleanup_h = CLEANUP.len() as u16 + 2;
    let space_h = SPACE.len() as u16 + 4;
    let song_h = SONG.len() as u16 + 2;
    let voice_bands = app.analyzer.as_ref().map(|a| a.voice_bands);
    let song_bands = app.analyzer.as_ref().map(|a| a.song_bands);
    if area.width >= 110 {
        let [l, r] = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .areas(area);
        let [cl, voice] =
            Layout::vertical([Constraint::Length(cleanup_h), Constraint::Min(0)]).areas(l);
        let [sp, so, music] = Layout::vertical([
            Constraint::Length(space_h),
            Constraint::Length(song_h),
            Constraint::Min(0),
        ])
        .areas(r);
        slider_card(
            f,
            cl,
            app,
            hits,
            "Clean-up",
            CLEANUP,
            sel,
            theme::voice(),
            false,
        );
        slider_card(f, sp, app, hits, "Space", SPACE, sel, theme::accent(), true);
        slider_card(f, so, app, hits, "Song", SONG, sel, theme::song(), false);
        spectrum_card(
            f,
            voice,
            " Your voice, after the effects ",
            voice_bands,
            theme::voice(),
        );
        spectrum_card(
            f,
            music,
            " The song, after key and vocal reduction ",
            song_bands,
            theme::song(),
        );
    } else {
        let [cl, sp, so, rest] = Layout::vertical([
            Constraint::Length(cleanup_h),
            Constraint::Length(space_h),
            Constraint::Length(song_h),
            Constraint::Min(0),
        ])
        .areas(area);
        slider_card(
            f,
            cl,
            app,
            hits,
            "Clean-up",
            CLEANUP,
            sel,
            theme::voice(),
            false,
        );
        slider_card(f, sp, app, hits, "Space", SPACE, sel, theme::accent(), true);
        slider_card(f, so, app, hits, "Song", SONG, sel, theme::song(), false);
        spectrum_card(f, rest, " Your voice ", voice_bands, theme::voice());
    }
}

fn spectrum_card(
    f: &mut Frame,
    area: Rect,
    title: &'static str,
    bands: Option<[f32; super::spectrum::BANDS]>,
    tint: Color,
) {
    if area.height < 5 {
        return;
    }
    let block = panel(title, false);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if let Some(b) = bands {
        widgets::spectrum_up(f.buffer_mut(), inner, &b, tint);
    }
}

#[allow(clippy::too_many_arguments)]
fn slider_card(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    title: &str,
    list: &[Param],
    sel: Param,
    tint: Color,
    presets: bool,
) {
    let focused = list.contains(&sel);
    let block = panel(format!(" {title} "), focused);
    let mut inner = block.inner(area);
    f.render_widget(block, area);
    if presets && inner.height > 0 {
        // Preset chips, clickable.
        let mut x = inner.x + 2;
        let buf = f.buffer_mut();
        buf.set_string(x, inner.y, "Presets", theme::dim());
        x += 9;
        for (i, (name, _)) in params::PRESETS.iter().enumerate() {
            let label = format!(" {name} ");
            let w = label.chars().count() as u16;
            if x + w > inner.right() {
                break;
            }
            let style = if app.preset == Some(i) {
                Style::new().fg(Color::Black).bg(theme::accent()).bold()
            } else {
                Style::new().fg(theme::subtext()).bg(theme::surface())
            };
            buf.set_string(x, inner.y, &label, style);
            hits.push((Rect::new(x, inner.y, w, 1), Zone::Preset(i)));
            x += w + 1;
        }
        inner = Rect::new(
            inner.x,
            inner.y + 2,
            inner.width,
            inner.height.saturating_sub(2),
        );
    }
    let label_w = 21;
    let track_w = (inner.width as usize).saturating_sub(label_w + 14).max(6);
    for (i, p) in list.iter().enumerate() {
        if i as u16 >= inner.height {
            break;
        }
        let y = inner.y + i as u16;
        let c = params::control(*p);
        f.render_widget(
            widgets::slider(c, app.params.get(*p), *p == sel, label_w, track_w, tint),
            Rect::new(inner.x, y, inner.width, 1),
        );
        let track = Rect::new(inner.x + 2 + label_w as u16, y, track_w as u16, 1);
        hits.push((
            track,
            Zone::Slider {
                param: *p,
                track,
                vertical: false,
            },
        ));
    }
}

// ----- Setup -------------------------------------------------------------

fn draw_setup(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let [top, calib, path] = Layout::vertical([
        Constraint::Length(app.setup_rows().len() as u16 * 2 + 3),
        Constraint::Length(10),
        Constraint::Min(0),
    ])
    .areas(area);
    let [devices, health] =
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(top);
    draw_devices(f, devices, app, hits);
    draw_health(f, health, app);
    draw_calibrate(f, calib, app, hits);
    if path.height >= 8 {
        draw_signal_path(f, path, app);
    }
}

fn device_detail(app: &App, name: &Option<String>, input: bool) -> String {
    let list = if input {
        &app.devices.inputs
    } else {
        &app.devices.outputs
    };
    let found = match name {
        Some(n) => list.iter().find(|d| &d.name == n),
        None => list.iter().find(|d| d.is_default),
    };
    match found {
        Some(d) => {
            let khz = d.sample_rate as f32 / 1000.0;
            let khz = if khz.fract() == 0.0 {
                format!("{khz:.0}")
            } else {
                format!("{khz:.1}")
            };
            format!("{} ch · {khz} kHz", d.channels)
        }
        None if name.is_some() => "not connected".into(),
        None => String::new(),
    }
}

fn draw_devices(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let block = panel(" Devices ", true).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let s = &app.settings;
    let setup_rows = app.setup_rows();
    let rows: Vec<(&str, String, String)> = setup_rows
        .iter()
        .map(|row| match row {
            SetupRow::Mic => (
                "Mic",
                s.mic_device.clone().unwrap_or("System default".into()),
                device_detail(app, &s.mic_device, true),
            ),
            SetupRow::Output => (
                if s.separate_singer {
                    "Singer headphones"
                } else {
                    "Output"
                },
                s.singer_device.clone().unwrap_or("System default".into()),
                device_detail(app, &s.singer_device, false),
            ),
            SetupRow::Listener => (
                "Listener output",
                s.listener_device.clone().unwrap_or("Off".into()),
                if s.listener_device.is_some() {
                    device_detail(app, &s.listener_device, false)
                } else {
                    "pick the Multi-Output Device".into()
                },
            ),
            SetupRow::Buffer => (
                "Buffer size",
                format!("{} frames", s.buffer_frames),
                app.engine
                    .as_ref()
                    .map(|e| format!("{:.1} ms each way", e.buffer_ms()))
                    .unwrap_or_default(),
            ),
            SetupRow::Mode => (
                "Singer hears",
                if s.separate_singer {
                    "own wired headphones".into()
                } else {
                    "the same output".into()
                },
                "⏎ to switch".into(),
            ),
        })
        .collect();
    for (i, (label, value, detail)) in rows.iter().enumerate() {
        let y = inner.y + 1 + i as u16 * 2;
        if y >= inner.bottom() {
            break;
        }
        let selected = i == app.setup_sel;
        let rect = Rect::new(inner.x, y, inner.width, 1);
        let marker = if selected { "▸ " } else { "  " };
        let affordance = match setup_rows[i] {
            SetupRow::Buffer => " ◂ ▸",
            SetupRow::Mode => " ⇄",
            _ => " ▾",
        };
        let label_style = if selected {
            Style::new().fg(theme::accent()).bold()
        } else {
            Style::new().fg(theme::subtext())
        };
        let value_style = if selected {
            Style::new().fg(theme::text()).bold()
        } else {
            Style::new().fg(theme::text())
        };
        let line = Line::from(vec![
            Span::styled(marker, Style::new().fg(theme::accent())),
            Span::styled(format!("{label:<19}"), label_style),
            Span::styled(value.clone(), value_style),
            Span::styled(affordance, Style::new().fg(theme::muted())),
            Span::styled(format!("  {detail}"), theme::dim()),
        ]);
        let style = if selected {
            Style::new().bg(theme::surface())
        } else {
            Style::new()
        };
        f.render_widget(Paragraph::new(line).style(style), rect);
        hits.push((rect, Zone::SetupRow(i)));
    }
}

fn draw_health(f: &mut Frame, area: Rect, app: &App) {
    let block = panel(" Latency ", false).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let s = &app.settings;
    let mut lines = Vec::new();
    let row = |k: &str, v: Span<'static>, note: &str| {
        Line::from(vec![
            Span::styled(format!("{k:<18}"), Style::new().fg(theme::subtext())),
            v,
            Span::styled(format!("  {note}"), theme::dim()),
        ])
    };
    if let Some(err) = &app.engine_error {
        lines.push(Line::styled(
            "Audio is not running",
            Style::new().fg(theme::red()).bold(),
        ));
        lines.push(Line::styled(err.clone(), Style::new().fg(theme::red())));
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
        return;
    }
    let rt = s.round_trip_ms.get(&s.round_trip_key()).copied();
    let rt_label = if s.separate_singer {
        "Singer round trip"
    } else {
        "Round trip"
    };
    lines.push(match rt {
        Some(ms) => {
            let (color, note) = if ms <= 12.0 {
                (theme::green(), "great")
            } else if ms <= 20.0 {
                (theme::yellow(), "usable")
            } else {
                (theme::red(), "try a smaller buffer")
            };
            row(
                rt_label,
                Span::styled(format!("{ms:.1} ms"), Style::new().fg(color).bold()),
                note,
            )
        }
        None => row(
            rt_label,
            Span::styled("not measured", Style::new().fg(theme::yellow())),
            "press c",
        ),
    });
    if let (true, Some(dev)) = (s.separate_singer, &s.listener_device) {
        lines.push(match s.listener_delay_ms.get(dev) {
            Some(ms) => row(
                "Listener delay",
                Span::styled(format!("{ms:.0} ms"), Style::new().fg(theme::text()).bold()),
                "Bluetooth",
            ),
            None => row(
                "Listener delay",
                Span::styled("not measured", Style::new().fg(theme::yellow())),
                "press b",
            ),
        });
    }
    if let Some(e) = &app.engine {
        if e.listener_rate.is_some() {
            lines.push(row(
                "Listener queue",
                Span::styled(
                    format!("{:.0} ms", e.status.listener_fill_ms.get()),
                    Style::new().fg(theme::text()),
                ),
                &format!("drift {:+.0} ppm", e.status.listener_drift_ppm.get()),
            ));
        }
        let (mic, lis, glitch) = app.underruns();
        let total = mic + lis + glitch;
        let color = if total == 0 {
            theme::green()
        } else {
            theme::yellow()
        };
        lines.push(row(
            "Dropouts",
            Span::styled(format!("{total}"), Style::new().fg(color).bold()),
            &format!("mic {mic} · listeners {lis} · device {glitch}"),
        ));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_calibrate(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let block = panel(" Calibrate ", app.calibrating.is_some()).padding(Padding::new(2, 2, 1, 0));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [buttons, progress, _] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Min(1),
    ])
    .areas(inner);

    let mut x = buttons.x;
    let shared = !app.settings.separate_singer;
    let targets: &[(Target, &str, &str)] = if shared {
        &[(Target::Singer, "c", "Measure the round trip")]
    } else {
        &[
            (Target::Singer, "c", "Measure singer round trip"),
            (Target::Listener, "b", "Measure listener delay"),
        ]
    };
    for &(target, key, label) in targets {
        let text = format!(" {key}  {label} ");
        let w = text.chars().count() as u16;
        let active = app.calibrating.is_some_and(|(t, _)| t == target);
        let style = if active {
            Style::new().fg(Color::Black).bg(theme::accent()).bold()
        } else {
            Style::new().fg(theme::text()).bg(theme::surface()).bold()
        };
        f.buffer_mut().set_string(x, buttons.y, &text, style);
        hits.push((Rect::new(x, buttons.y, w, 1), Zone::Calibrate(target)));
        x += w + 2;
    }

    if let Some((target, started)) = app.calibrating {
        let total = App::calibration_secs(target);
        let frac = (started.elapsed().as_secs_f32() / total).clamp(0.0, 1.0);
        let gauge_area = Rect::new(progress.x, progress.y + 1, progress.width.min(60), 1);
        f.render_widget(
            Gauge::default()
                .ratio(frac as f64)
                .label(Span::styled(
                    format!("{} listening for clicks…", widgets::spinner(app.frame)),
                    Style::new().fg(theme::text()).bold(),
                ))
                .gauge_style(Style::new().fg(theme::accent()).bg(theme::surface())),
            gauge_area,
        );
    }

    let shared_tips = Text::from(vec![
        Line::from(vec![
            Span::styled("How: ", Style::new().fg(theme::voice()).bold()),
            Span::styled(
                "hold a headphone against the mic (or put the mic by the speaker), then press c. Five clicks, two seconds.",
                theme::dim(),
            ),
        ]),
        Line::from(vec![
            Span::styled("Why: ", Style::new().fg(theme::song()).bold()),
            Span::styled(
                "recordings use it to put your voice back on the beat. Measure again after changing the output.",
                theme::dim(),
            ),
        ]),
        Line::raw(""),
        Line::styled(
            "Use a wired or USB mic, never a Bluetooth headset mic. For several Bluetooth headphones, pick a Multi-Output Device as the output.",
            theme::dim(),
        ),
    ]);
    let tips = if shared {
        shared_tips
    } else {
        Text::from(vec![
            Line::from(vec![
                Span::styled("Singer: ", Style::new().fg(theme::voice()).bold()),
                Span::styled(
                    "hold one cup of the wired headphones against the mic, then press c.",
                    theme::dim(),
                ),
            ]),
            Line::from(vec![
                Span::styled("Listeners: ", Style::new().fg(theme::song()).bold()),
                Span::styled(
                    "hold one Bluetooth headphone against the mic, then press b.",
                    theme::dim(),
                ),
            ]),
            Line::raw(""),
            Line::styled(
                "Use a wired or USB mic, never a Bluetooth headset mic. Make the Multi-Output Device in Audio MIDI Setup (tick Drift Correction).",
                theme::dim(),
            ),
        ])
    };
    let y = progress.bottom() + 1;
    let tips_rect = Rect::new(
        inner.x,
        y.min(inner.bottom()),
        inner.width,
        inner.bottom().saturating_sub(y),
    );
    f.render_widget(Paragraph::new(tips).wrap(Wrap { trim: true }), tips_rect);
}

/// How sound flows, with the live numbers that matter for sync.
fn draw_signal_path(f: &mut Frame, area: Rect, app: &App) {
    let block = panel(" Signal path ", false).padding(Padding::horizontal(2));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if !app.settings.separate_singer {
        let rt = app.params.get(Param::RoundTrip);
        let out = app
            .settings
            .singer_device
            .clone()
            .unwrap_or_else(|| "system output".into());
        let v = |t: &str| Span::styled(t.to_string(), Style::new().fg(theme::voice()).bold());
        let m = |t: &str| Span::styled(t.to_string(), Style::new().fg(theme::song()).bold());
        let a = |t: &str| Span::styled(t.to_string(), Style::new().fg(theme::accent()).bold());
        let d = |t: &str| Span::styled(t.to_string(), Style::new().fg(theme::muted()));
        let w = |t: String| Span::styled(t, Style::new().fg(theme::text()));
        let lines = vec![
            Line::from(vec![
                v("mic"),
                d("  ─▶ "),
                v("voice effects"),
                d(" ─┬─▶ "),
                a("one mix"),
                d(" ─▶ "),
                w(out),
                d("   (everyone, the singer too)"),
            ]),
            Line::from(vec![m("song"), d(" ─▶ "), m("key · vocals"), d(" ──┘")]),
            Line::raw(""),
            Line::from(vec![
                a("recording"),
                d(": song held back "),
                w(format!("{rt:.0} ms")),
                d(" so the voice in the take lands on the beat"),
            ]),
        ];
        f.render_widget(Paragraph::new(lines), inner);
        return;
    }
    let rt = app.params.get(Param::RoundTrip);
    let bt = app
        .settings
        .listener_device
        .as_ref()
        .and_then(|d| app.settings.listener_delay_ms.get(d))
        .map(|ms| format!("≈{ms:.0} ms"))
        .unwrap_or_else(|| "not measured".into());
    let buf_ms = app.engine.as_ref().map(|e| e.buffer_ms()).unwrap_or(0.0);
    let v = |t: &str| Span::styled(t.to_string(), Style::new().fg(theme::voice()).bold());
    let m = |t: &str| Span::styled(t.to_string(), Style::new().fg(theme::song()).bold());
    let a = |t: &str| Span::styled(t.to_string(), Style::new().fg(theme::accent()).bold());
    let d = |t: &str| Span::styled(t.to_string(), Style::new().fg(theme::muted()));
    let w = |t: String| Span::styled(t, Style::new().fg(theme::text()));
    // Columns line up: both inputs branch at column 23.
    let hold = format!("hold back {rt:.1} ms");
    let l3_head = " ".repeat(23) + "│ └─▶ ";
    let corner_col = l3_head.chars().count() + hold.chars().count() + 1;
    let l4_head = " ".repeat(23) + "└" + &"─".repeat(corner_col - 24) + "┴─▶ ";
    let lines = vec![
        Line::from(vec![
            v("mic"),
            d("  ─▶ "),
            v("voice effects"),
            d(" ─┬─────────────────────────▶ "),
            a("singer mix"),
            d(" ─▶ wired headphones   "),
            w(format!("{buf_ms:.1} ms buffers")),
        ]),
        Line::from(vec![
            m("song"),
            d(" ─▶ "),
            m("key · vocals"),
            d(" ──┼─┬───────────────────────▶ "),
            a("singer mix"),
        ]),
        Line::from(vec![
            d(&l3_head),
            m("hold back "),
            w(format!("{rt:.1} ms")),
            d(" ─┐"),
        ]),
        Line::from(vec![
            d(&l4_head),
            a("listener mix"),
            d(" ─▶ Bluetooth   "),
            w(bt),
        ]),
        Line::raw(""),
        Line::styled(
            "Listeners hear the song held back by your round trip, so your voice lands on the beat for them.",
            theme::dim(),
        ),
    ];
    f.render_widget(Paragraph::new(lines), inner);
}

// ----- overlays ----------------------------------------------------------

fn popup(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(4));
    let h = h.min(area.height.saturating_sub(2));
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

fn draw_picker(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let Some(p) = &app.picker else { return };
    let longest = p
        .options
        .iter()
        .map(|o| o.as_deref().unwrap_or(p.none_label).chars().count())
        .max()
        .unwrap_or(10);
    let rect = popup(
        area,
        (longest as u16 + 10).max(40),
        p.options.len() as u16 + 4,
    );
    f.render_widget(Clear, rect);
    let block = panel(format!(" Choose {} ", p.title.to_lowercase()), true)
        .padding(Padding::new(1, 1, 1, 0));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let visible = inner.height as usize;
    let first = window(p.sel, p.options.len(), visible);
    for (row, i) in (first..(first + visible).min(p.options.len())).enumerate() {
        let y = inner.y + row as u16;
        let r = Rect::new(inner.x, y, inner.width, 1);
        let name = p.options[i].as_deref().unwrap_or(p.none_label);
        let selected = i == p.sel;
        let style = if selected {
            theme::selected_row().fg(theme::accent())
        } else {
            Style::new().fg(theme::text())
        };
        let line = Line::from(vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::new().fg(theme::accent()),
            ),
            Span::raw(name.to_string()),
            Span::styled(
                if p.options[i].is_none() {
                    "  (no device)".to_string()
                } else {
                    String::new()
                },
                theme::dim(),
            ),
        ]);
        f.render_widget(Paragraph::new(line).style(style), r);
        hits.push((r, Zone::PickerRow(i)));
    }
}

fn draw_help(f: &mut Frame, area: Rect, hits: &mut Hits) {
    let rect = popup(area, 84, 24);
    f.render_widget(Clear, rect);
    let block = panel(" Keys ", true).padding(Padding::new(2, 2, 1, 0));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    hits.push((rect, Zone::Help));

    let section = |title: &str, keys: &[(&str, &str)]| {
        let mut lines = vec![Line::styled(
            title.to_string(),
            Style::new().fg(theme::accent()).bold(),
        )];
        for (k, d) in keys {
            lines.push(Line::from(vec![
                Span::styled(format!("{k:>9}  "), Style::new().fg(theme::text()).bold()),
                Span::styled(d.to_string(), Style::new().fg(theme::subtext())),
            ]));
        }
        lines.push(Line::raw(""));
        lines
    };
    let mut left = section(
        "Anywhere",
        &[
            ("1-4 Tab", "switch screen"),
            ("space", "play / pause"),
            ("[ ]", "seek 5 seconds"),
            ("+ -", "key up / down"),
            ("v", "vocal reduction"),
            ("R", "record takes (each song its own)"),
            ("F", "open the takes folder"),
            ("?", "this help"),
            ("q", "quit"),
        ],
    );
    left.extend(section(
        "Mixer",
        &[
            ("← →", "pick a fader"),
            ("↑ ↓", "move it (⇧ fine)"),
            ("0", "back to default"),
        ],
    ));
    let mut right = section(
        "Stage",
        &[
            ("/", "search YouTube or paste a link"),
            ("o", "open a local song file"),
            ("⏎", "queue it / play from queue"),
            ("← →", "results ↔ queue"),
            ("l", "results ↔ offline library"),
            ("x", "remove from queue"),
            ("n  s", "next song / stop"),
        ],
    );
    right.extend(section(
        "Effects · Setup",
        &[
            ("p", "next voice preset"),
            ("c  b", "measure singer / listeners"),
            ("r", "restart audio"),
        ],
    ));
    let [l, r] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(inner);
    f.render_widget(Paragraph::new(left), l);
    f.render_widget(Paragraph::new(right), r);
    let mouse = Line::styled(
        "Mouse: click tabs and rows, double-click to play, drag or scroll sliders.",
        theme::dim(),
    );
    if inner.height > 1 {
        f.render_widget(
            mouse,
            Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
        );
    }
}

fn draw_toasts(f: &mut Frame, area: Rect, app: &App) {
    // Bottom-right, one line each, clear of the panel borders.
    let mut y = area.bottom().saturating_sub(2);
    for t in app.toasts.iter().rev() {
        let (icon, color) = match t.level {
            Level::Info => ("ℹ", theme::song()),
            Level::Ok => ("✓", theme::green()),
            Level::Warn => ("!", theme::yellow()),
            Level::Error => ("✗", theme::red()),
        };
        let max_w = (area.width * 3 / 5).max(30) as usize;
        let mut text = t.text.clone();
        if text.chars().count() + 6 > max_w {
            text = text
                .chars()
                .take(max_w.saturating_sub(7))
                .collect::<String>()
                + "…";
        }
        let w = text.chars().count() as u16 + 6;
        if y <= area.y {
            break;
        }
        let rect = Rect::new(area.right().saturating_sub(w + 2), y, w, 1);
        f.render_widget(Clear, rect);
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("▌", Style::new().fg(color)),
                Span::styled(
                    format!(" {icon} "),
                    Style::new().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(text, Style::new().fg(theme::text())),
                Span::raw(" "),
            ]))
            .style(Style::new().bg(theme::surface())),
            rect,
        );
        y = y.saturating_sub(1);
    }
}
