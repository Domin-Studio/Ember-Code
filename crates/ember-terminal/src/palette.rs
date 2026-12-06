//! Terminal colours: the 16 ANSI colours per theme plus the xterm 256-colour cube.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn hex(v: u32) -> Self {
        Self { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8 }
    }

    /// Two thirds brightness (SGR 2, "dim").
    pub fn dimmed(self) -> Self {
        let d = |c: u8| (c as u16 * 2 / 3) as u8;
        Self { r: d(self.r), g: d(self.g), b: d(self.b) }
    }

    pub fn to_u32(self) -> u32 {
        (self.r as u32) << 16 | (self.g as u32) << 8 | self.b as u32
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// Black, red, green, yellow, blue, magenta, cyan, white, then the bright variants.
    pub ansi: [Rgb; 16],
}

impl Palette {
    /// Warm palette matching Ember Dark / Midnight.
    pub fn dark() -> Self {
        Self {
            foreground: Rgb::hex(0xEDE3DC),
            background: Rgb::hex(0x161110),
            cursor: Rgb::hex(0xF9AC14),
            ansi: [
                Rgb::hex(0x2B2220),
                Rgb::hex(0xE5534B),
                Rgb::hex(0x8FBF5A),
                Rgb::hex(0xE6B450),
                Rgb::hex(0x5C9DFF),
                Rgb::hex(0xC678DD),
                Rgb::hex(0x56B6C2),
                Rgb::hex(0xD8CBC3),
                Rgb::hex(0x75655E),
                Rgb::hex(0xFF6E62),
                Rgb::hex(0xA9CF7A),
                Rgb::hex(0xF9C74F),
                Rgb::hex(0x7CB4FF),
                Rgb::hex(0xDA8EF0),
                Rgb::hex(0x7CCFD9),
                Rgb::hex(0xFFFFFF),
            ],
        }
    }

    /// Palette for Ember Light.
    pub fn light() -> Self {
        Self {
            foreground: Rgb::hex(0x2B201C),
            background: Rgb::hex(0xFFFCF9),
            cursor: Rgb::hex(0xD9480F),
            ansi: [
                Rgb::hex(0x2B201C),
                Rgb::hex(0xC0262D),
                Rgb::hex(0x3F7D20),
                Rgb::hex(0x9A6700),
                Rgb::hex(0x1F5FCC),
                Rgb::hex(0x9333C2),
                Rgb::hex(0x1A7F8E),
                Rgb::hex(0xB3A59D),
                Rgb::hex(0x6E615B),
                Rgb::hex(0xE03E3E),
                Rgb::hex(0x4E9A2A),
                Rgb::hex(0xB98200),
                Rgb::hex(0x3A78E0),
                Rgb::hex(0xAD4FD8),
                Rgb::hex(0x2496A6),
                Rgb::hex(0xF7F1EC),
            ],
        }
    }

    /// The built-in colour for a 256-colour index.
    pub fn indexed(&self, i: u8) -> Rgb {
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let i = i - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
                Rgb { r: level(i / 36), g: level((i / 6) % 6), b: level(i % 6) }
            }
            232..=255 => {
                let v = 8 + 10 * (i - 232);
                Rgb { r: v, g: v, b: v }
            }
        }
    }

    /// Resolves a cell colour, honouring colours the program changed (OSC 4/10/11).
    pub fn resolve(&self, color: Color, overrides: &Colors, is_fg: bool) -> Rgb {
        let from_override = |i: usize| overrides[i].map(|c| Rgb { r: c.r, g: c.g, b: c.b });
        match color {
            Color::Spec(c) => Rgb { r: c.r, g: c.g, b: c.b },
            Color::Indexed(i) => from_override(i as usize).unwrap_or_else(|| self.indexed(i)),
            Color::Named(n) => from_override(n as usize).unwrap_or_else(|| match n {
                NamedColor::Foreground | NamedColor::BrightForeground => self.foreground,
                NamedColor::Background => self.background,
                NamedColor::Cursor => self.cursor,
                NamedColor::DimForeground => self.foreground.dimmed(),
                n if (n as usize) < 16 => self.ansi[n as usize],
                n => {
                    // DimBlack..DimWhite follow the named colours in the enum.
                    let dim = n as usize - NamedColor::DimBlack as usize;
                    if dim < 8 {
                        self.ansi[dim].dimmed()
                    } else if is_fg {
                        self.foreground
                    } else {
                        self.background
                    }
                }
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_and_grayscale() {
        let p = Palette::dark();
        assert_eq!(p.indexed(16), Rgb::hex(0x000000));
        assert_eq!(p.indexed(196), Rgb::hex(0xFF0000));
        assert_eq!(p.indexed(231), Rgb::hex(0xFFFFFF));
        assert_eq!(p.indexed(232), Rgb::hex(0x080808));
        assert_eq!(p.indexed(255), Rgb::hex(0xEEEEEE));
        assert_eq!(p.indexed(1), p.ansi[1]);
    }

    #[test]
    fn named_colours_and_overrides() {
        let p = Palette::dark();
        let mut colors = Colors::default();
        assert_eq!(p.resolve(Color::Named(NamedColor::Foreground), &colors, true), p.foreground);
        assert_eq!(p.resolve(Color::Named(NamedColor::BrightRed), &colors, true), p.ansi[9]);
        assert_eq!(p.resolve(Color::Named(NamedColor::DimGreen), &colors, true), p.ansi[2].dimmed());
        colors[1] = Some(alacritty_terminal::vte::ansi::Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(p.resolve(Color::Indexed(1), &colors, true), Rgb { r: 1, g: 2, b: 3 }, "program override wins");
    }
}
