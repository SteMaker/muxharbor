//! Resolve alacritty cell colors to concrete RGB.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

#[derive(Clone, Debug)]
pub struct Theme {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// The 16 ANSI colors (normal 0-7, bright 8-15).
    pub ansi: [Rgb; 16],
}

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            foreground: rgb(0xd4, 0xd4, 0xd4),
            background: rgb(0x1e, 0x1e, 0x1e),
            cursor: rgb(0xae, 0xaf, 0xad),
            ansi: [
                rgb(0x00, 0x00, 0x00),
                rgb(0xcd, 0x31, 0x31),
                rgb(0x0d, 0xbc, 0x79),
                rgb(0xe5, 0xe5, 0x10),
                rgb(0x24, 0x72, 0xc8),
                rgb(0xbc, 0x3f, 0xbc),
                rgb(0x11, 0xa8, 0xcd),
                rgb(0xe5, 0xe5, 0xe5),
                rgb(0x66, 0x66, 0x66),
                rgb(0xf1, 0x4c, 0x4c),
                rgb(0x23, 0xd1, 0x8b),
                rgb(0xf5, 0xf5, 0x43),
                rgb(0x3b, 0x8e, 0xea),
                rgb(0xd6, 0x70, 0xd6),
                rgb(0x29, 0xb8, 0xdb),
                rgb(0xff, 0xff, 0xff),
            ],
        }
    }
}

impl Theme {
    /// Resolve a cell color; `overrides` are palette changes made by the program (OSC 4/10/11).
    pub fn resolve(&self, c: Color, overrides: &Colors) -> Rgb {
        match c {
            Color::Spec(rgb) => rgb,
            Color::Indexed(i) => overrides[i as usize].unwrap_or_else(|| self.indexed(i)),
            Color::Named(n) => overrides[n].unwrap_or_else(|| self.named(n)),
        }
    }

    pub fn indexed(&self, i: u8) -> Rgb {
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let i = i - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                rgb(level(i / 36), level((i / 6) % 6), level(i % 6))
            }
            _ => {
                let v = 8 + (i - 232) * 10;
                rgb(v, v, v)
            }
        }
    }

    pub fn named(&self, n: NamedColor) -> Rgb {
        use NamedColor::*;
        let idx = n as usize;
        match n {
            Foreground | BrightForeground => self.foreground,
            Background => self.background,
            Cursor => self.cursor,
            DimForeground => dim(self.foreground),
            DimBlack | DimRed | DimGreen | DimYellow | DimBlue | DimMagenta | DimCyan | DimWhite => {
                dim(self.ansi[idx - DimBlack as usize])
            }
            _ if idx < 16 => self.ansi[idx],
            _ => self.foreground,
        }
    }
}

fn dim(c: Rgb) -> Rgb {
    rgb((c.r as u16 * 2 / 3) as u8, (c.g as u16 * 2 / 3) as u8, (c.b as u16 * 2 / 3) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_and_gray() {
        let t = Theme::default();
        assert_eq!(t.indexed(16), rgb(0, 0, 0));
        assert_eq!(t.indexed(231), rgb(255, 255, 255));
        assert_eq!(t.indexed(196), rgb(255, 0, 0));
        assert_eq!(t.indexed(232), rgb(8, 8, 8));
        assert_eq!(t.indexed(255), rgb(238, 238, 238));
        assert_eq!(t.named(NamedColor::Red), t.ansi[1]);
    }
}
