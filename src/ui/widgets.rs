//! Small custom widgets drawn straight into the buffer: level meters with
//! peak hold, faders, sliders, the spectrum, badges and key hints.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::theme;
use crate::engine::params::Control;

const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn spinner(tick: u64) -> &'static str {
    SPINNER[(tick as usize / 2) % SPINNER.len()]
}

pub fn to_db(lin: f32) -> f32 {
    20.0 * lin.max(1e-5).log10()
}

/// Level meter state with a peak marker that holds, then falls.
#[derive(Default, Clone, Copy)]
pub struct MeterState {
    pub level: f32,
    pub peak: f32,
    hold: u32,
}

impl MeterState {
    pub fn update(&mut self, level: f32) {
        self.level = level;
        if level >= self.peak {
            self.peak = level;
            self.hold = 30; // about a second at 30 fps
        } else if self.hold > 0 {
            self.hold -= 1;
        } else {
            self.peak *= 0.93;
        }
    }
}

/// A vertical meter: -60 dB at the bottom, 0 dB at the top, coloured by
/// level, with the held peak drawn as a line. Label and reading below.
pub fn meter(buf: &mut Buffer, area: Rect, label: &str, m: MeterState, tint: Color) {
    if area.height < 3 || area.width < 1 {
        return;
    }
    let bar_h = area.height - 2;
    let frac = |lin: f32| ((to_db(lin) + 60.0) / 60.0).clamp(0.0, 1.0);
    let eighths = (frac(m.level) * bar_h as f32 * 8.0).round() as u32;
    let peak_row = (frac(m.peak) * bar_h as f32).ceil() as u16;
    let bar_w = area.width.clamp(1, 3);
    let x0 = area.x + (area.width - bar_w) / 2;
    for row in 0..bar_h {
        let y = area.y + bar_h - 1 - row;
        // dB at the middle of this row, for its colour.
        let row_db = (row as f32 + 0.5) / bar_h as f32 * 60.0 - 60.0;
        let filled = eighths.saturating_sub(row as u32 * 8).min(8) as usize;
        let (sym, fg) = if filled > 0 {
            (EIGHTHS[filled], theme::level(row_db))
        } else if peak_row > 0 && row == peak_row - 1 && m.peak > 0.001 {
            ("▔", theme::level(row_db))
        } else {
            (" ", theme::border())
        };
        for x in x0..x0 + bar_w {
            // The meter sits in a dark slot so it reads as a meter even at rest.
            buf[(x, y)]
                .set_symbol(sym)
                .set_fg(fg)
                .set_bg(theme::surface());
        }
    }
    let db = to_db(m.level);
    let reading = if db <= -59.0 {
        " -∞ ".to_string()
    } else {
        format!("{db:>3.0}")
    };
    centered(
        buf,
        area,
        area.y + bar_h,
        &reading,
        Style::new().fg(theme::subtext()),
    );
    centered(
        buf,
        area,
        area.y + bar_h + 1,
        label,
        Style::new().fg(tint).add_modifier(Modifier::BOLD),
    );
}

fn centered(buf: &mut Buffer, area: Rect, y: u16, text: &str, style: Style) {
    let w = text.chars().count() as u16;
    let x = area.x + area.width.saturating_sub(w) / 2;
    buf.set_stringn(x, y, text, area.width as usize, style);
}

/// Fraction of a control's range a value sits at.
pub fn fraction(c: &Control, v: f32) -> f32 {
    ((v - c.min) / (c.max - c.min)).clamp(0.0, 1.0)
}

/// Value for a fraction of a control's range, snapped to its step.
pub fn value_at(c: &Control, frac: f32) -> f32 {
    let v = c.min + frac.clamp(0.0, 1.0) * (c.max - c.min);
    (v / c.step).round() * c.step
}

pub fn is_toggle(c: &Control) -> bool {
    c.unit.is_empty() && c.min == 0.0 && c.max == 1.0 && c.step == 1.0
}

/// Controls whose zero sits in the middle (EQ, key) fill from the centre.
pub fn is_bipolar(c: &Control) -> bool {
    c.min < 0.0 && c.max > 0.0 && (c.min + c.max).abs() < 1e-3
}

pub fn format_value(c: &Control, v: f32) -> String {
    if is_toggle(c) {
        return if v >= 0.5 { "on".into() } else { "off".into() };
    }
    if c.unit == "dB" && v <= -59.5 {
        return "off".into();
    }
    let decimals = if c.step < 0.1 {
        2
    } else if c.step < 1.0 {
        1
    } else {
        0
    };
    let sign = if is_bipolar(c) && v > 0.0 { "+" } else { "" };
    let unit = if c.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", c.unit)
    };
    format!("{sign}{v:.decimals$}{unit}")
}

/// A vertical fader for the mixer. The knob shows the value; the track
/// below it is filled in the strip's colour.
pub fn fader(
    buf: &mut Buffer,
    area: Rect,
    c: &Control,
    v: f32,
    selected: bool,
    tint: Color,
) -> Rect {
    if area.height < 4 {
        return Rect::default();
    }
    let track_h = area.height - 2;
    let f = fraction(c, v);
    let knob = ((1.0 - f) * (track_h - 1) as f32).round() as u16;
    let x = area.x + area.width / 2;
    let fill = if selected { tint } else { theme::muted() };
    for row in 0..track_h {
        let y = area.y + row;
        let (sym, style) = if row == knob {
            (
                "▐█▌",
                Style::new().fg(if selected {
                    theme::text()
                } else {
                    theme::subtext()
                }),
            )
        } else if row > knob {
            ("┃", Style::new().fg(fill))
        } else {
            ("│", Style::new().fg(theme::border()))
        };
        let w = sym.chars().count() as u16;
        buf.set_string(x.saturating_sub(w / 2), y, sym, style);
    }
    let value_style = if selected {
        Style::new().fg(theme::text()).add_modifier(Modifier::BOLD)
    } else {
        theme::dim()
    };
    centered(
        buf,
        area,
        area.y + track_h,
        &format_value(c, v),
        value_style,
    );
    let label_style = if selected {
        Style::new()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme::subtext())
    };
    centered(
        buf,
        area,
        area.y + track_h + 1,
        short_label(c.label),
        label_style,
    );
    Rect::new(area.x, area.y, area.width, track_h)
}

/// Labels without the "(singer)" / "(listeners)" part, for strips that
/// already say which mix they belong to.
pub fn short_label(label: &str) -> &str {
    label.split(" (").next().unwrap_or(label)
}

/// A horizontal slider as one line: label, track, value.
pub fn slider(
    c: &Control,
    v: f32,
    selected: bool,
    label_w: usize,
    track_w: usize,
    tint: Color,
) -> Line<'static> {
    let label_style = if selected {
        Style::new()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme::subtext())
    };
    let marker = if selected { "▸ " } else { "  " };
    let mut spans = vec![
        Span::styled(marker, Style::new().fg(theme::accent())),
        Span::styled(format!("{:<label_w$}", c.label), label_style),
    ];
    let fill = if selected { tint } else { theme::muted() };
    if is_toggle(c) {
        let on = v >= 0.5;
        spans.push(Span::styled(
            if on { " ● on  " } else { " ○ off " },
            Style::new()
                .fg(if on { theme::green() } else { theme::muted() })
                .add_modifier(Modifier::BOLD),
        ));
        return Line::from(spans);
    }
    let w = track_w.max(6);
    let pos = (fraction(c, v) * (w - 1) as f32).round() as usize;
    let mut track = String::new();
    let mut styles = Vec::new();
    let centre = (w - 1) / 2;
    for i in 0..w {
        let (ch, st) = if i == pos {
            (
                '●',
                Style::new().fg(if selected {
                    theme::text()
                } else {
                    theme::subtext()
                }),
            )
        } else if is_bipolar(c) {
            let lit = (i > centre && i < pos) || (i < centre && i > pos) || (i == centre);
            if lit && pos != centre {
                ('━', Style::new().fg(fill))
            } else if i == centre {
                ('┼', Style::new().fg(theme::border()))
            } else {
                ('─', Style::new().fg(theme::border()))
            }
        } else if i < pos {
            ('━', Style::new().fg(fill))
        } else {
            ('─', Style::new().fg(theme::border()))
        };
        track.push(ch);
        styles.push(st);
    }
    // Merge runs of the same style into spans.
    let chars: Vec<char> = track.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let mut j = i;
        while j < chars.len() && styles[j] == styles[i] {
            j += 1;
        }
        spans.push(Span::styled(
            chars[i..j].iter().collect::<String>(),
            styles[i],
        ));
        i = j;
    }
    let value_style = if selected {
        Style::new().fg(theme::text()).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme::subtext())
    };
    spans.push(Span::styled(
        format!("  {}", format_value(c, v)),
        value_style,
    ));
    Line::from(spans)
}

/// Spectrum: music grows up from the middle line, the voice grows down,
/// so you can see yourself against the song.
pub fn spectrum(buf: &mut Buffer, area: Rect, song: &[f32], voice: &[f32]) {
    if area.height < 3 || area.width < 4 {
        return;
    }
    let up_h = (area.height - 1) / 2 + (area.height - 1) % 2;
    let down_h = area.height - 1 - up_h;
    let axis = area.y + up_h;
    let bands = song.len();
    // Two columns per band with a gap when there is room.
    for col in 0..area.width {
        let b = (col as usize * bands) / area.width as usize;
        let x = area.x + col;
        let gap = area.width as usize >= bands * 2
            && (col as usize * bands / area.width as usize)
                != ((col as usize + 1) * bands / area.width as usize);
        buf[(x, axis)].set_symbol("─").set_fg(theme::border());
        if gap {
            continue;
        }
        let up = (song[b] * up_h as f32 * 8.0).round() as u32;
        for row in 0..up_h {
            let filled = up.saturating_sub(row as u32 * 8).min(8) as usize;
            if filled > 0 {
                let y = axis - 1 - row;
                let shade = 0.55 + 0.45 * (row as f32 / up_h.max(1) as f32);
                buf[(x, y)]
                    .set_symbol(EIGHTHS[filled])
                    .set_fg(blend(theme::song(), shade));
            }
        }
        // The voice hangs down in half-row steps.
        let down = (voice[b] * down_h as f32 * 2.0).round() as u32;
        for row in 0..down_h {
            let filled = down.saturating_sub(row as u32 * 2).min(2);
            if filled > 0 {
                let y = axis + 1 + row;
                let sym = if filled == 2 { "█" } else { "▀" };
                let shade = 0.55 + 0.45 * (row as f32 / down_h.max(1) as f32);
                buf[(x, y)]
                    .set_symbol(sym)
                    .set_fg(blend(theme::voice(), shade));
            }
        }
    }
}

/// One spectrum growing upward, for a single signal.
pub fn spectrum_up(buf: &mut Buffer, area: Rect, bands: &[f32], tint: Color) {
    if area.height < 2 || area.width < 4 {
        return;
    }
    let n = bands.len();
    for col in 0..area.width {
        let b = (col as usize * n) / area.width as usize;
        let x = area.x + col;
        let gap = area.width as usize >= n * 2
            && (col as usize * n / area.width as usize)
                != ((col as usize + 1) * n / area.width as usize);
        let base = area.bottom() - 1;
        buf[(x, base)].set_symbol("▁").set_fg(theme::border());
        if gap {
            continue;
        }
        let up = (bands[b] * area.height as f32 * 8.0).round() as u32;
        for row in 0..area.height {
            let filled = up.saturating_sub(row as u32 * 8).min(8) as usize;
            if filled > 0 {
                let shade = 0.55 + 0.45 * (row as f32 / area.height.max(1) as f32);
                buf[(x, base - row)]
                    .set_symbol(EIGHTHS[filled])
                    .set_fg(blend(tint, shade));
            }
        }
    }
}

/// Darkens an RGB colour; indexed colours stay as they are.
fn blend(c: Color, amount: f32) -> Color {
    match c {
        Color::Rgb(r, g, b) => {
            let f = |v: u8| (v as f32 * amount) as u8;
            Color::Rgb(f(r), f(g), f(b))
        }
        other => other,
    }
}

/// A coloured chip like " KEY +2 ".
pub fn badge(text: impl Into<String>, bg: Color) -> Span<'static> {
    Span::styled(
        format!(" {} ", text.into()),
        Style::new()
            .fg(Color::Black)
            .bg(bg)
            .add_modifier(Modifier::BOLD),
    )
}

/// "key description" pairs for the footer.
pub fn key_hints(pairs: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (k, d) in pairs {
        spans.push(Span::styled(
            format!(" {k} "),
            Style::new()
                .fg(theme::text())
                .bg(theme::surface())
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {d}  "),
            Style::new().fg(theme::muted()),
        ));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::params::{self, Param};

    #[test]
    fn bipolar_values_carry_a_sign_and_snap_to_step() {
        let key = params::control(Param::KeyShift);
        assert!(is_bipolar(key));
        assert_eq!(format_value(key, 2.0), "+2 st");
        assert_eq!(value_at(key, 0.5), 0.0);
        let mic = params::control(Param::MicSinger);
        assert_eq!(format_value(mic, -60.0), "off");
        assert!(is_toggle(params::control(Param::SingerDryVoice)));
    }

    #[test]
    fn meter_peak_holds_then_falls() {
        let mut m = MeterState::default();
        m.update(0.8);
        for _ in 0..20 {
            m.update(0.0);
        }
        assert_eq!(m.peak, 0.8);
        for _ in 0..60 {
            m.update(0.0);
        }
        assert!(m.peak < 0.1);
    }
}
