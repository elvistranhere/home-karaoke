//! Colours and styles. One palette for the whole app: music is always
//! sky blue, the voice always pink, so meters and the spectrum read at a
//! glance.

use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};

/// True when the terminal says it shows 24-bit colour. macOS Terminal.app
/// does not, so there the palette falls back to the nearest xterm-256
/// colour instead of showing wrong ones.
fn truecolor() -> bool {
    static TC: OnceLock<bool> = OnceLock::new();
    *TC.get_or_init(|| {
        std::env::var("COLORTERM").is_ok_and(|v| v.contains("truecolor") || v.contains("24bit"))
            || std::env::var("TERM_PROGRAM").is_ok_and(|v| {
                matches!(
                    v.as_str(),
                    "iTerm.app" | "WezTerm" | "ghostty" | "vscode" | "kitty" | "Alacritty"
                )
            })
    })
}

/// Nearest colour in the xterm-256 cube and grey ramp.
fn to_256(r: u8, g: u8, b: u8) -> u8 {
    let level = |v: u8| -> u8 {
        if v < 48 {
            0
        } else if v < 115 {
            1
        } else {
            (v - 35) / 40
        }
    };
    let (lr, lg, lb) = (level(r), level(g), level(b));
    let steps = [0u8, 95, 135, 175, 215, 255];
    let cube = 16 + 36 * lr + 6 * lg + lb;
    let cube_rgb = (steps[lr as usize], steps[lg as usize], steps[lb as usize]);
    let avg = (r as u16 + g as u16 + b as u16) / 3;
    let grey_idx = if avg > 238 {
        23
    } else {
        (avg.saturating_sub(3) / 10) as u8
    };
    let grey_v = 8 + 10 * grey_idx;
    let dist = |(a, b2, c): (u8, u8, u8)| {
        let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2);
        d(a, r) + d(b2, g) + d(c, b)
    };
    if dist((grey_v, grey_v, grey_v)) < dist(cube_rgb) {
        232 + grey_idx
    } else {
        cube
    }
}

pub fn rgb(r: u8, g: u8, b: u8) -> Color {
    if truecolor() {
        Color::Rgb(r, g, b)
    } else {
        Color::Indexed(to_256(r, g, b))
    }
}

pub fn text() -> Color {
    rgb(0xcd, 0xd6, 0xf4)
}
pub fn subtext() -> Color {
    rgb(0xa6, 0xad, 0xc8)
}
pub fn muted() -> Color {
    rgb(0x6c, 0x70, 0x86)
}
pub fn border() -> Color {
    rgb(0x45, 0x47, 0x5a)
}
pub fn surface() -> Color {
    rgb(0x31, 0x32, 0x44)
}
pub fn accent() -> Color {
    rgb(0xcb, 0xa6, 0xf7)
}
/// The music.
pub fn song() -> Color {
    rgb(0x89, 0xdc, 0xeb)
}
/// The voice.
pub fn voice() -> Color {
    rgb(0xf5, 0xa9, 0xd0)
}
pub fn green() -> Color {
    rgb(0xa6, 0xe3, 0xa1)
}
pub fn yellow() -> Color {
    rgb(0xf9, 0xe2, 0xaf)
}
pub fn red() -> Color {
    rgb(0xf3, 0x8b, 0xa8)
}
pub fn peach() -> Color {
    rgb(0xfa, 0xb3, 0x87)
}

pub fn title() -> Style {
    Style::new().fg(text()).add_modifier(Modifier::BOLD)
}
pub fn dim() -> Style {
    Style::new().fg(muted())
}
pub fn selected_row() -> Style {
    Style::new()
        .bg(surface())
        .fg(text())
        .add_modifier(Modifier::BOLD)
}

/// Border colour for a panel: accent when it has the keyboard.
pub fn panel_border(focused: bool) -> Style {
    Style::new().fg(if focused { accent() } else { border() })
}

/// Level colour along a meter: green, then yellow from -12 dB, red from -3.
pub fn level(db: f32) -> Color {
    if db > -3.0 {
        red()
    } else if db > -12.0 {
        yellow()
    } else {
        green()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_to_the_nearest_256_colour() {
        assert_eq!(to_256(0, 0, 0), 16);
        assert_eq!(to_256(255, 255, 255), 231);
        assert_eq!(to_256(0xff, 0x00, 0x00), 196);
        // A mid grey lands on the grey ramp.
        assert!((232..=255).contains(&to_256(0x80, 0x80, 0x80)));
    }
}
