//! Toolkit-independent key → byte encoding (xterm conventions).
//!
//! The bytes are sent with `send-keys -H`; tmux parses them as terminal input
//! and re-encodes them for the pane, so standard xterm sequences are what we want.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Mods {
    pub fn none(&self) -> bool {
        !(self.shift || self.alt || self.ctrl)
    }
    /// xterm modifier parameter: 1 + shift + 2*alt + 4*ctrl.
    fn param(&self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// Text produced by the key (already shifted / layout-mapped).
    Text(String),
    Named(Named),
}

/// Encode a key press. `app_cursor` = DECCKM state of the pane.
pub fn encode(key: &Key, mods: Mods, app_cursor: bool) -> Vec<u8> {
    match key {
        Key::Text(t) => encode_text(t, mods),
        Key::Named(n) => encode_named(*n, mods, app_cursor),
    }
}

fn encode_text(t: &str, mods: Mods) -> Vec<u8> {
    let mut out = Vec::new();
    if mods.alt {
        out.push(0x1b);
    }
    let mut chars = t.chars();
    if let (Some(c), None, true) = (chars.next(), chars.next(), mods.ctrl) {
        if let Some(b) = ctrl_byte(c) {
            out.push(b);
            return out;
        }
    }
    out.extend_from_slice(t.as_bytes());
    out
}

fn ctrl_byte(c: char) -> Option<u8> {
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        'A'..='Z' => c as u8 - b'A' + 1,
        ' ' | '@' | '2' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

fn encode_named(n: Named, mods: Mods, app_cursor: bool) -> Vec<u8> {
    let esc_prefix = |mut v: Vec<u8>| {
        if mods.alt {
            v.insert(0, 0x1b);
        }
        v
    };
    // CSI/SS3 letter keys: arrows, Home/End, F1-F4.
    let letter = |l: u8, ss3_default: bool| -> Vec<u8> {
        if !mods.none() {
            format!("\x1b[1;{}{}", mods.param(), l as char).into_bytes()
        } else if ss3_default {
            vec![0x1b, b'O', l]
        } else {
            vec![0x1b, b'[', l]
        }
    };
    let tilde = |code: u8| -> Vec<u8> {
        if mods.none() {
            format!("\x1b[{code}~").into_bytes()
        } else {
            format!("\x1b[{code};{}~", mods.param()).into_bytes()
        }
    };
    match n {
        Named::Enter => esc_prefix(vec![b'\r']),
        Named::Tab if mods.shift => b"\x1b[Z".to_vec(),
        Named::Tab => esc_prefix(vec![b'\t']),
        Named::Backspace => esc_prefix(vec![if mods.ctrl { 0x08 } else { 0x7f }]),
        Named::Escape => esc_prefix(vec![0x1b]),
        Named::Up => letter(b'A', app_cursor),
        Named::Down => letter(b'B', app_cursor),
        Named::Right => letter(b'C', app_cursor),
        Named::Left => letter(b'D', app_cursor),
        Named::Home => letter(b'H', app_cursor),
        Named::End => letter(b'F', app_cursor),
        Named::Insert => tilde(2),
        Named::Delete => tilde(3),
        Named::PageUp => tilde(5),
        Named::PageDown => tilde(6),
        Named::F(n @ 1..=4) => letter(b'P' + n - 1, true),
        Named::F(n) => match n {
            5 => tilde(15),
            6 => tilde(17),
            7 => tilde(18),
            8 => tilde(19),
            9 => tilde(20),
            10 => tilde(21),
            11 => tilde(23),
            12 => tilde(24),
            _ => Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods { shift: false, alt: false, ctrl: false };
    const CTRL: Mods = Mods { shift: false, alt: false, ctrl: true };
    const ALT: Mods = Mods { shift: false, alt: true, ctrl: false };
    const SHIFT: Mods = Mods { shift: true, alt: false, ctrl: false };

    fn t(s: &str) -> Key {
        Key::Text(s.into())
    }

    #[test]
    fn text() {
        assert_eq!(encode(&t("a"), NONE, false), b"a");
        assert_eq!(encode(&t("ä"), NONE, false), "ä".as_bytes());
        assert_eq!(encode(&t("c"), CTRL, false), b"\x03");
        assert_eq!(encode(&t("b"), CTRL, false), b"\x02"); // tmux prefix
        assert_eq!(encode(&t("x"), ALT, false), b"\x1bx");
        assert_eq!(encode(&t(" "), CTRL, false), b"\x00");
    }

    #[test]
    fn named() {
        use Named::*;
        assert_eq!(encode(&Key::Named(Up), NONE, false), b"\x1b[A");
        assert_eq!(encode(&Key::Named(Up), NONE, true), b"\x1bOA");
        assert_eq!(encode(&Key::Named(Left), CTRL, false), b"\x1b[1;5D");
        assert_eq!(encode(&Key::Named(Tab), SHIFT, false), b"\x1b[Z");
        assert_eq!(encode(&Key::Named(Delete), NONE, false), b"\x1b[3~");
        assert_eq!(encode(&Key::Named(PageUp), SHIFT, false), b"\x1b[5;2~");
        assert_eq!(encode(&Key::Named(F(1)), NONE, false), b"\x1bOP");
        assert_eq!(encode(&Key::Named(F(5)), NONE, false), b"\x1b[15~");
        assert_eq!(encode(&Key::Named(F(12)), CTRL, false), b"\x1b[24;5~");
        assert_eq!(encode(&Key::Named(Backspace), NONE, false), b"\x7f");
        assert_eq!(encode(&Key::Named(Enter), NONE, false), b"\r");
    }
}
