//! Mouse event encoding for programs that enabled mouse reporting (xterm
//! protocol). Coordinates are 0-based cells.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// Motion without any button held (mode 1003).
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Press,
    Release,
    Motion,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseMods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// Encode a mouse event. `sgr` = DEC mode 1006 active (else legacy X10 encoding).
pub fn encode(button: Button, kind: Kind, col: u16, row: u16, mods: MouseMods, sgr: bool) -> Option<Vec<u8>> {
    let mut code: u32 = match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::None => 3,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    if kind == Kind::Motion {
        code += 32;
    }
    if mods.shift {
        code += 4;
    }
    if mods.alt {
        code += 8;
    }
    if mods.ctrl {
        code += 16;
    }
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    if sgr {
        let end = if kind == Kind::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    // Legacy: release is reported as button 3; coordinates limited to 223.
    if kind == Kind::Release && !matches!(button, Button::WheelUp | Button::WheelDown) {
        code = (code & !3) | 3;
    }
    if x > 223 || y > 223 {
        return None;
    }
    Some(vec![0x1b, b'[', b'M', (32 + code) as u8, (32 + x) as u8, (32 + y) as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO: MouseMods = MouseMods { shift: false, alt: false, ctrl: false };

    #[test]
    fn sgr() {
        assert_eq!(encode(Button::Left, Kind::Press, 0, 0, NO, true).unwrap(), b"\x1b[<0;1;1M");
        assert_eq!(encode(Button::Left, Kind::Release, 9, 4, NO, true).unwrap(), b"\x1b[<0;10;5m");
        assert_eq!(encode(Button::Left, Kind::Motion, 1, 1, NO, true).unwrap(), b"\x1b[<32;2;2M");
        assert_eq!(encode(Button::WheelDown, Kind::Press, 0, 0, NO, true).unwrap(), b"\x1b[<65;1;1M");
        let ctrl = MouseMods { ctrl: true, ..NO };
        assert_eq!(encode(Button::Right, Kind::Press, 0, 0, ctrl, true).unwrap(), b"\x1b[<18;1;1M");
    }

    #[test]
    fn legacy() {
        assert_eq!(encode(Button::Left, Kind::Press, 0, 0, NO, false).unwrap(), b"\x1b[M !!");
        assert_eq!(encode(Button::Left, Kind::Release, 0, 0, NO, false).unwrap(), b"\x1b[M#!!");
        assert!(encode(Button::Left, Kind::Press, 300, 0, NO, false).is_none());
    }
}
