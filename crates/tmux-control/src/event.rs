//! Asynchronous notifications emitted by tmux in control mode (lines starting
//! with `%` outside of a `%begin`/`%end` block).

use crate::ids::{PaneId, SessionId, WindowId};
use crate::layout::Layout;
use crate::unescape::unescape_output;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Raw bytes written by the program running in a pane.
    Output { pane: PaneId, data: Vec<u8> },
    /// Like `Output`, sent instead when the `pause-after` flag is set.
    ExtendedOutput { pane: PaneId, age_ms: u64, data: Vec<u8> },
    Pause(PaneId),
    Continue(PaneId),
    LayoutChange { window: WindowId, layout: Layout, visible: Option<Layout>, zoomed: bool },
    WindowAdd(WindowId),
    WindowClose(WindowId),
    WindowRenamed { window: WindowId, name: String },
    UnlinkedWindowAdd(WindowId),
    UnlinkedWindowClose(WindowId),
    UnlinkedWindowRenamed { window: WindowId, name: String },
    WindowPaneChanged { window: WindowId, pane: PaneId },
    PaneModeChanged(PaneId),
    SessionChanged { session: SessionId, name: String },
    ClientSessionChanged { client: String, session: SessionId, name: String },
    SessionRenamed { session: Option<SessionId>, name: String },
    SessionWindowChanged { session: SessionId, window: WindowId },
    SessionsChanged,
    ClientDetached { client: String },
    PasteBufferChanged(String),
    PasteBufferDeleted(String),
    ConfigError(String),
    Message(String),
    /// The control client is exiting; optional reason (e.g. "detached").
    Exit(Option<String>),
    /// A notification this crate doesn't know yet (forward compatible).
    Unknown(String),
}

impl Event {
    /// Parse one notification line (without the trailing newline).
    pub fn parse(line: &[u8]) -> Event {
        // %output carries arbitrary bytes; handle it before any UTF-8 conversion.
        if let Some(rest) = line.strip_prefix(b"%output ") {
            if let Some((pane, data)) = split_once(rest, b' ') {
                if let Some(pane) = std::str::from_utf8(pane).ok().and_then(PaneId::parse) {
                    return Event::Output { pane, data: unescape_output(data) };
                }
            }
        }
        if let Some(rest) = line.strip_prefix(b"%extended-output ") {
            // %extended-output %pane age [reserved...] : data
            if let Some(colon) = find(rest, b" : ") {
                let head = String::from_utf8_lossy(&rest[..colon]);
                let mut it = head.split(' ');
                if let (Some(pane), Some(age)) =
                    (it.next().and_then(PaneId::parse), it.next().and_then(|a| a.parse().ok()))
                {
                    return Event::ExtendedOutput {
                        pane,
                        age_ms: age,
                        data: unescape_output(&rest[colon + 3..]),
                    };
                }
            }
        }

        let text = String::from_utf8_lossy(line);
        parse_text(&text).unwrap_or_else(|| Event::Unknown(text.into_owned()))
    }
}

fn parse_text(line: &str) -> Option<Event> {
    let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
    let mut args = rest.splitn(2, ' ');
    let mut a1 = || args.next();
    let ev = match name {
        "%pause" => Event::Pause(PaneId::parse(rest)?),
        "%continue" => Event::Continue(PaneId::parse(rest)?),
        "%layout-change" => {
            let mut p = rest.split(' ');
            let window = WindowId::parse(p.next()?)?;
            let layout = Layout::parse(p.next()?).ok()?;
            let visible = p.next().and_then(|v| Layout::parse(v).ok());
            let zoomed = p.next().is_some_and(|f| f.contains('Z'));
            Event::LayoutChange { window, layout, visible, zoomed }
        }
        "%window-add" => Event::WindowAdd(WindowId::parse(rest)?),
        "%window-close" => Event::WindowClose(WindowId::parse(rest)?),
        "%unlinked-window-add" => Event::UnlinkedWindowAdd(WindowId::parse(rest)?),
        "%unlinked-window-close" => Event::UnlinkedWindowClose(WindowId::parse(rest)?),
        "%window-renamed" => {
            let window = WindowId::parse(a1()?)?;
            Event::WindowRenamed { window, name: a1().unwrap_or("").to_owned() }
        }
        "%unlinked-window-renamed" => {
            let window = WindowId::parse(a1()?)?;
            Event::UnlinkedWindowRenamed { window, name: a1().unwrap_or("").to_owned() }
        }
        "%window-pane-changed" => {
            let window = WindowId::parse(a1()?)?;
            Event::WindowPaneChanged { window, pane: PaneId::parse(a1()?)? }
        }
        "%pane-mode-changed" => Event::PaneModeChanged(PaneId::parse(rest)?),
        "%session-changed" => {
            let session = SessionId::parse(a1()?)?;
            Event::SessionChanged { session, name: a1().unwrap_or("").to_owned() }
        }
        "%client-session-changed" => {
            let mut p = rest.splitn(3, ' ');
            let client = p.next()?.to_owned();
            let session = SessionId::parse(p.next()?)?;
            Event::ClientSessionChanged { client, session, name: p.next().unwrap_or("").to_owned() }
        }
        "%session-renamed" => match rest.split_once(' ') {
            // tmux >= 3.2: "%session-renamed $1 name"; older: "%session-renamed name"
            Some((id, name)) if SessionId::parse(id).is_some() => {
                Event::SessionRenamed { session: SessionId::parse(id), name: name.to_owned() }
            }
            _ => Event::SessionRenamed { session: None, name: rest.to_owned() },
        },
        "%session-window-changed" => {
            let session = SessionId::parse(a1()?)?;
            Event::SessionWindowChanged { session, window: WindowId::parse(a1()?)? }
        }
        "%sessions-changed" => Event::SessionsChanged,
        "%client-detached" => Event::ClientDetached { client: rest.to_owned() },
        "%paste-buffer-changed" => Event::PasteBufferChanged(rest.to_owned()),
        "%paste-buffer-deleted" => Event::PasteBufferDeleted(rest.to_owned()),
        "%config-error" => Event::ConfigError(rest.to_owned()),
        "%message" => Event::Message(rest.to_owned()),
        "%exit" => Event::Exit((!rest.is_empty()).then(|| rest.to_owned())),
        _ => return None,
    };
    Some(ev)
}

fn split_once(s: &[u8], sep: u8) -> Option<(&[u8], &[u8])> {
    let i = s.iter().position(|&b| b == sep)?;
    Some((&s[..i], &s[i + 1..]))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output() {
        assert_eq!(
            Event::parse(br"%output %3 hi\015\012"),
            Event::Output { pane: PaneId(3), data: b"hi\r\n".to_vec() }
        );
    }

    #[test]
    fn extended_output() {
        assert_eq!(
            Event::parse(br"%extended-output %1 120 : x\033"),
            Event::ExtendedOutput { pane: PaneId(1), age_ms: 120, data: b"x\x1b".to_vec() }
        );
    }

    #[test]
    fn layout_change() {
        let ev = Event::parse(b"%layout-change @0 d67e,80x24,0,0{40x24,0,0,0,39x24,41,0[39x12,41,0,1,39x11,41,13,2]} d67e,80x24,0,0{40x24,0,0,0,39x24,41,0[39x12,41,0,1,39x11,41,13,2]} *");
        match ev {
            Event::LayoutChange { window, layout, visible, zoomed } => {
                assert_eq!(window, WindowId(0));
                assert_eq!(layout.panes().len(), 3);
                assert!(visible.is_some());
                assert!(!zoomed);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn misc() {
        assert_eq!(Event::parse(b"%window-add @4"), Event::WindowAdd(WindowId(4)));
        assert_eq!(
            Event::parse(b"%window-renamed @1 my window"),
            Event::WindowRenamed { window: WindowId(1), name: "my window".into() }
        );
        assert_eq!(
            Event::parse(b"%session-changed $0 t"),
            Event::SessionChanged { session: SessionId(0), name: "t".into() }
        );
        assert_eq!(
            Event::parse(b"%window-pane-changed @0 %1"),
            Event::WindowPaneChanged { window: WindowId(0), pane: PaneId(1) }
        );
        assert_eq!(Event::parse(b"%sessions-changed"), Event::SessionsChanged);
        assert_eq!(Event::parse(b"%exit"), Event::Exit(None));
        assert_eq!(Event::parse(b"%exit detached"), Event::Exit(Some("detached".into())));
        assert_eq!(
            Event::parse(b"%session-renamed $2 new name"),
            Event::SessionRenamed { session: Some(SessionId(2)), name: "new name".into() }
        );
        assert!(matches!(Event::parse(b"%future-thing 1"), Event::Unknown(_)));
    }
}
