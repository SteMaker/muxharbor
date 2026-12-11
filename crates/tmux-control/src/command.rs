//! Building tmux command lines to send over the control channel.

use crate::ids::{PaneId, WindowId};

/// Quote an argument for tmux's command parser. Single quotes disable all
/// expansion; an embedded `'` is written as `'\''` (tmux concatenates adjacent
/// quoted/escaped parts like a shell).
pub fn quote(arg: &str) -> String {
    let safe = !arg.is_empty()
        && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:@%=,+".contains(&b));
    if safe {
        return arg.to_owned();
    }
    let mut s = String::with_capacity(arg.len() + 2);
    s.push('\'');
    for c in arg.chars() {
        match c {
            '\'' => s.push_str(r"'\''"),
            // Newlines would terminate the control-mode command line.
            '\n' => s.push_str(r"'\n'"),
            _ => s.push(c),
        }
    }
    s.push('\'');
    s
}

/// A single tmux command line (without trailing newline).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command(pub String);

impl Command {
    /// Free-form command typed by the user; sent verbatim (newlines stripped).
    pub fn raw(s: &str) -> Self {
        Command(s.replace(['\n', '\r'], " "))
    }

    fn of(parts: &[&str]) -> Self {
        Command(parts.join(" "))
    }

    pub fn send_bytes(pane: PaneId, bytes: &[u8]) -> Self {
        let mut s = format!("send-keys -t {pane} -H");
        for b in bytes {
            s.push_str(&format!(" {b:02x}"));
        }
        Command(s)
    }

    /// Set the size of this control client (tmux >= 3.2, `WxH` form).
    pub fn client_size(cols: u16, rows: u16) -> Self {
        Command(format!("refresh-client -C {cols}x{rows}"))
    }

    pub fn enable_flow_control(pause_after_secs: u32) -> Self {
        Command(format!("refresh-client -f pause-after={pause_after_secs}"))
    }

    pub fn continue_pane(pane: PaneId) -> Self {
        Command(format!("refresh-client -A '{pane}:continue'"))
    }

    pub fn split(pane: PaneId, horizontal: bool) -> Self {
        Command(format!("split-window -{} -t {pane}", if horizontal { 'h' } else { 'v' }))
    }

    pub fn select_pane(pane: PaneId) -> Self {
        Command(format!("select-pane -t {pane}"))
    }

    pub fn zoom(pane: PaneId) -> Self {
        Command(format!("resize-pane -Z -t {pane}"))
    }

    pub fn resize_pane(pane: PaneId, width: Option<u16>, height: Option<u16>) -> Self {
        let mut s = format!("resize-pane -t {pane}");
        if let Some(w) = width {
            s.push_str(&format!(" -x {w}"));
        }
        if let Some(h) = height {
            s.push_str(&format!(" -y {h}"));
        }
        Command(s)
    }

    pub fn kill_pane(pane: PaneId) -> Self {
        Command(format!("kill-pane -t {pane}"))
    }

    pub fn break_pane(pane: PaneId) -> Self {
        Command(format!("break-pane -s {pane}"))
    }

    pub fn new_window(name: Option<&str>) -> Self {
        match name {
            Some(n) => Command(format!("new-window -n {}", quote(n))),
            None => Self::of(&["new-window"]),
        }
    }

    pub fn select_window(window: WindowId) -> Self {
        Command(format!("select-window -t {window}"))
    }

    pub fn rename_window(window: WindowId, name: &str) -> Self {
        Command(format!("rename-window -t {window} {}", quote(name)))
    }

    pub fn kill_window(window: WindowId) -> Self {
        Command(format!("kill-window -t {window}"))
    }

    pub fn select_layout(window: WindowId, layout: &str) -> Self {
        Command(format!("select-layout -t {window} {}", quote(layout)))
    }

    pub fn synchronize_panes(window: WindowId, on: bool) -> Self {
        Command(format!(
            "set-window-option -t {window} synchronize-panes {}",
            if on { "on" } else { "off" }
        ))
    }

    pub fn rename_session(name: &str) -> Self {
        Command(format!("rename-session {}", quote(name)))
    }

    pub fn detach() -> Self {
        Self::of(&["detach-client"])
    }

    pub fn kill_session() -> Self {
        Self::of(&["kill-session"])
    }

    /// Pane contents incl. escape sequences, one line per screen row, with `history` lines of scrollback.
    pub fn capture_pane(pane: PaneId, history: u32) -> Self {
        Command(format!("capture-pane -p -e -t {pane} -S -{history}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote("simple"), "simple");
        assert_eq!(quote("two words"), "'two words'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("a;b"), "'a;b'");
    }

    #[test]
    fn send_bytes() {
        assert_eq!(Command::send_bytes(PaneId(2), b"a\r").0, "send-keys -t %2 -H 61 0d");
    }
}
