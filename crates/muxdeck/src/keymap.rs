//! Keyboard handling: iced key events → (a) tmux key names, used to look up
//! the server's key bindings (prefix table), and (b) terminal bytes for the pane.

use iced::keyboard::{key::Named as IN, Key, Modifiers};
use std::collections::HashMap;
use term_core::keys::{self, Mods, Named};

/// Canonical tmux key name, e.g. `C-b`, `M-Left`, `%`, `S-Up`.
/// Modifiers are normalised to the order C-, M-, S-.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyName(pub String);

impl KeyName {
    fn build(ctrl: bool, alt: bool, shift: bool, base: &str) -> Self {
        let mut s = String::new();
        if ctrl {
            s.push_str("C-");
        }
        if alt {
            s.push_str("M-");
        }
        if shift {
            s.push_str("S-");
        }
        s.push_str(base);
        KeyName(s)
    }

    /// Parse a key as printed by `list-keys` / `show -gv prefix`.
    pub fn parse(s: &str) -> Self {
        let (mut ctrl, mut alt, mut shift) = (false, false, false);
        let mut rest = s;
        // A bare "C-" style string of length 1 after the dash is the base key ("C--" = Ctrl+-).
        loop {
            if rest.len() > 2 && rest.starts_with("C-") {
                ctrl = true;
            } else if rest.len() > 2 && rest.starts_with("M-") {
                alt = true;
            } else if rest.len() > 2 && rest.starts_with("S-") {
                shift = true;
            } else {
                break;
            }
            rest = &rest[2..];
        }
        // tmux prints ^X as an alias for C-x in some versions.
        if let Some(c) = rest.strip_prefix('^').filter(|r| r.len() == 1) {
            return Self::build(true, alt, shift, &c.to_lowercase());
        }
        let base = if ctrl && rest.len() == 1 { rest.to_lowercase() } else { rest.to_owned() };
        Self::build(ctrl, alt, shift, &base)
    }
}

/// The key the user means. iced's `key` ignores all modifiers including NumLock
/// (numpad 7 is always Home, Shift+5 is `5`); `modified` applies all but Ctrl. Use
/// the latter when it is a character, so the numpad types digits and bindings
/// like `%` match. Otherwise keep `key` (e.g. Tab, arrows).
pub fn effective_key(key: Key, modified: Key) -> Key {
    if matches!(modified, Key::Character(_)) {
        modified
    } else {
        key
    }
}

/// tmux name for an iced key press, if it has one.
pub fn tmux_key_name(key: &Key, mods: Modifiers) -> Option<KeyName> {
    let (ctrl, alt, shift) = (mods.control(), mods.alt(), mods.shift());
    match key {
        Key::Character(c) => {
            let base = if ctrl { c.to_lowercase() } else { c.to_string() };
            // Shift is already folded into the character.
            Some(KeyName::build(ctrl, alt, false, &base))
        }
        Key::Named(n) => {
            let base = match n {
                IN::Space => "Space",
                IN::Enter => "Enter",
                IN::Tab if shift => return Some(KeyName::build(ctrl, alt, false, "BTab")),
                IN::Tab => "Tab",
                IN::Backspace => "BSpace",
                IN::Escape => "Escape",
                IN::ArrowUp => "Up",
                IN::ArrowDown => "Down",
                IN::ArrowLeft => "Left",
                IN::ArrowRight => "Right",
                IN::Home => "Home",
                IN::End => "End",
                IN::PageUp => "PPage",
                IN::PageDown => "NPage",
                IN::Insert => "IC",
                IN::Delete => "DC",
                IN::F1 => "F1",
                IN::F2 => "F2",
                IN::F3 => "F3",
                IN::F4 => "F4",
                IN::F5 => "F5",
                IN::F6 => "F6",
                IN::F7 => "F7",
                IN::F8 => "F8",
                IN::F9 => "F9",
                IN::F10 => "F10",
                IN::F11 => "F11",
                IN::F12 => "F12",
                _ => return None,
            };
            Some(KeyName::build(ctrl, alt, shift, base))
        }
        _ => None,
    }
}

/// Terminal bytes for an iced key press (`text` is the text the key produced).
pub fn encode(key: &Key, text: Option<&str>, mods: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    let m = Mods { shift: mods.shift(), alt: mods.alt(), ctrl: mods.control() };
    let k = match key {
        Key::Named(n) => keys::Key::Named(match n {
            IN::Enter => Named::Enter,
            IN::Tab => Named::Tab,
            IN::Backspace => Named::Backspace,
            IN::Escape => Named::Escape,
            IN::ArrowUp => Named::Up,
            IN::ArrowDown => Named::Down,
            IN::ArrowLeft => Named::Left,
            IN::ArrowRight => Named::Right,
            IN::Home => Named::Home,
            IN::End => Named::End,
            IN::PageUp => Named::PageUp,
            IN::PageDown => Named::PageDown,
            IN::Insert => Named::Insert,
            IN::Delete => Named::Delete,
            IN::F1 => Named::F(1),
            IN::F2 => Named::F(2),
            IN::F3 => Named::F(3),
            IN::F4 => Named::F(4),
            IN::F5 => Named::F(5),
            IN::F6 => Named::F(6),
            IN::F7 => Named::F(7),
            IN::F8 => Named::F(8),
            IN::F9 => Named::F(9),
            IN::F10 => Named::F(10),
            IN::F11 => Named::F(11),
            IN::F12 => Named::F(12),
            IN::Space => return Some(keys::encode(&keys::Key::Text(" ".into()), m, app_cursor)),
            _ => return None,
        }),
        Key::Character(c) => {
            // With Ctrl the layout text is often a control char already; use the key itself.
            let t = if m.ctrl || m.alt { c.to_string() } else { text.unwrap_or(c).to_string() };
            keys::Key::Text(t)
        }
        _ => return text.map(|t| t.as_bytes().to_vec()),
    };
    Some(keys::encode(&k, m, app_cursor))
}

/// One key table from the server (`list-keys -T <table>`): key → command.
#[derive(Debug, Default, Clone)]
pub struct KeyTable(pub HashMap<KeyName, String>);

impl KeyTable {
    /// Parse `list-keys -T prefix` output lines, e.g.
    /// `bind-key -r -T prefix Up  select-pane -U`.
    pub fn parse(lines: &[String]) -> Self {
        let mut map = HashMap::new();
        for line in lines {
            if let Some((key, cmd)) = parse_bind_line(line) {
                map.insert(KeyName::parse(&key), cmd);
            }
        }
        KeyTable(map)
    }

    pub fn get(&self, k: &KeyName) -> Option<&str> {
        self.0.get(k).map(String::as_str)
    }
}

fn parse_bind_line(line: &str) -> Option<(String, String)> {
    let mut rest = line.trim_start().strip_prefix("bind-key")?;
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("-T ") {
            let r = r.trim_start();
            let end = r.find(char::is_whitespace)?;
            rest = &r[end..];
        } else if let Some(r) = rest.strip_prefix("-N ") {
            // Note: a quoted string.
            let r = r.trim_start();
            let (_, after) = take_token(r)?;
            rest = after;
        } else if rest.starts_with('-') && rest[1..].starts_with(|c: char| c.is_ascii_alphabetic())
            && rest[2..].starts_with(' ')
        {
            rest = &rest[2..];
        } else {
            break;
        }
    }
    let (key, after) = take_token(rest)?;
    let cmd = after.trim();
    (!cmd.is_empty()).then(|| (key, cmd.to_owned()))
}

/// Read one tmux token (handles backslash escapes and quotes); returns (token, remainder).
pub fn take_token(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = s.char_indices().peekable();
    let mut quote: Option<char> = None;
    while let Some((i, c)) = chars.next() {
        match (quote, c) {
            (None, c) if c.is_whitespace() => return Some((out, &s[i..])),
            (None, '\\') => {
                if let Some((_, n)) = chars.next() {
                    out.push(n);
                }
            }
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (_, c) => out.push(c),
        }
    }
    (!out.is_empty()).then_some((out, ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numlock_and_shift_are_applied() {
        let ch = |c: &str| Key::Character(c.into());
        let none = Modifiers::empty();
        // NumLock on: digit; off: navigation key.
        let k = effective_key(Key::Named(IN::Home), ch("7"));
        assert_eq!(encode(&k, Some("7"), none, false), Some(b"7".to_vec()));
        let k = effective_key(Key::Named(IN::Home), Key::Named(IN::Home));
        assert_eq!(encode(&k, None, none, false), Some(b"\x1b[H".to_vec()));
        // Shifted characters match bindings such as `prefix %`.
        let k = effective_key(ch("5"), ch("%"));
        assert_eq!(tmux_key_name(&k, Modifiers::SHIFT), Some(KeyName::parse("%")));
        // Ctrl+Shift+letter still encodes as the control character.
        let k = effective_key(ch("a"), ch("A"));
        assert_eq!(encode(&k, None, Modifiers::CTRL | Modifiers::SHIFT, false), Some(vec![1]));
    }

    #[test]
    fn key_names() {
        assert_eq!(KeyName::parse("C-b"), KeyName("C-b".into()));
        assert_eq!(KeyName::parse("C-B"), KeyName("C-b".into()));
        assert_eq!(KeyName::parse("M-C-Up"), KeyName("C-M-Up".into()));
        assert_eq!(KeyName::parse("^B"), KeyName("C-b".into()));
        assert_eq!(KeyName::parse("C--"), KeyName("C--".into()));
        assert_eq!(
            tmux_key_name(&Key::Character("b".into()), Modifiers::CTRL),
            Some(KeyName("C-b".into()))
        );
        assert_eq!(
            tmux_key_name(&Key::Character("%".into()), Modifiers::SHIFT),
            Some(KeyName("%".into()))
        );
        assert_eq!(
            tmux_key_name(&Key::Named(IN::ArrowUp), Modifiers::ALT),
            Some(KeyName("M-Up".into()))
        );
    }

    #[test]
    fn list_keys() {
        // Lines as printed by tmux 3.2a `list-keys -T prefix`.
        let lines: Vec<String> = [
            r#"bind-key    -T prefix C-b                  send-prefix"#,
            r#"bind-key    -T prefix %                    split-window -h"#,
            r#"bind-key    -T prefix \"                   split-window"#,
            r#"bind-key    -T prefix \;                   last-pane"#,
            r#"bind-key -r -T prefix Up                   select-pane -U"#,
            r##"bind-key    -T prefix ,                    command-prompt -I "#W" "rename-window -- '%%'""##,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let t = KeyTable::parse(&lines);
        assert_eq!(t.get(&KeyName("C-b".into())), Some("send-prefix"));
        assert_eq!(t.get(&KeyName("%".into())), Some("split-window -h"));
        assert_eq!(t.get(&KeyName("\"".into())), Some("split-window"));
        assert_eq!(t.get(&KeyName(";".into())), Some("last-pane"));
        assert_eq!(t.get(&KeyName("Up".into())), Some("select-pane -U"));
        assert!(t.get(&KeyName(",".into())).unwrap().starts_with("command-prompt"));
    }
}
