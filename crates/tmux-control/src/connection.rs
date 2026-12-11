//! Byte-stream state machine for one control client.
//!
//! Lines from tmux are either notifications (`%…`) or belong to a reply block:
//! ```text
//! %begin <time> <cmd-number> <flags>
//! …output lines (may themselves start with '%')…
//! %end|%error <time> <cmd-number> <flags>
//! ```
//! Blocks with flags bit 0 set answer commands sent by this client, in order;
//! others (flags 0) answer the command that started the client.

use crate::command::Command;
use crate::event::Event;
use std::collections::VecDeque;

/// Identifies a command sent with [`Connection::send`].
pub type Tag = u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// `None` for blocks not caused by our commands (e.g. the initial attach).
    pub tag: Option<Tag>,
    pub ok: bool,
    /// Output lines (lossily converted to UTF-8).
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Reply(Reply),
    Event(Event),
}

#[derive(Default)]
pub struct Connection {
    buf: Vec<u8>,
    block: Option<Block>,
    next_tag: Tag,
    pending: VecDeque<Tag>,
}

struct Block {
    ours: bool,
    lines: Vec<String>,
}

impl Connection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a command; returns its tag and the bytes to write to tmux's stdin.
    pub fn send(&mut self, cmd: &Command) -> (Tag, Vec<u8>) {
        let tag = self.next_tag;
        self.next_tag += 1;
        self.pending.push_back(tag);
        let mut bytes = Vec::with_capacity(cmd.0.len() + 1);
        bytes.extend_from_slice(cmd.0.as_bytes());
        bytes.push(b'\n');
        (tag, bytes)
    }

    /// Number of commands still waiting for a reply.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Feed bytes read from tmux's stdout; returns all complete messages.
    pub fn feed(&mut self, data: &[u8]) -> Vec<Message> {
        let mut buf = std::mem::take(&mut self.buf);
        buf.extend_from_slice(data);
        let mut out = Vec::new();
        let mut start = 0;
        while let Some(nl) = buf[start..].iter().position(|&b| b == b'\n') {
            let end = start + nl;
            let mut line = &buf[start..end];
            if line.last() == Some(&b'\r') {
                line = &line[..line.len() - 1];
            }
            if let Some(m) = self.line(line) {
                out.push(m);
            }
            start = end + 1;
        }
        buf.drain(..start);
        self.buf = buf;
        out
    }

    fn line(&mut self, line: &[u8]) -> Option<Message> {
        if let Some(block) = &mut self.block {
            if let Some(ok) = block_guard(line) {
                let block = self.block.take().unwrap();
                let tag = if block.ours { self.pending.pop_front() } else { None };
                return Some(Message::Reply(Reply { tag, ok, lines: block.lines }));
            }
            block.lines.push(String::from_utf8_lossy(line).into_owned());
            return None;
        }
        if let Some(rest) = line.strip_prefix(b"%begin ") {
            let flags = parse_flags(rest);
            self.block = Some(Block { ours: flags & 1 == 1, lines: Vec::new() });
            return None;
        }
        if line.is_empty() {
            return None;
        }
        Some(Message::Event(Event::parse(line)))
    }
}

/// If `line` is `%end …` / `%error …`, returns whether the command succeeded.
fn block_guard(line: &[u8]) -> Option<bool> {
    if line.starts_with(b"%end ") {
        Some(true)
    } else if line.starts_with(b"%error ") {
        Some(false)
    } else {
        None
    }
}

/// Parse "<time> <number> <flags>" and return flags (0 if missing).
fn parse_flags(rest: &[u8]) -> u32 {
    String::from_utf8_lossy(rest)
        .split(' ')
        .nth(2)
        .and_then(|f| f.trim().parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::*;

    /// Recorded from tmux 3.2a (`tmux -C new -s t`).
    const TRANSCRIPT: &str = "%begin 1796984852 257 0
%end 1796984852 257 0
%window-add @0
%sessions-changed
%session-changed $0 t
%begin 1796984852 262 1
3.2a
%end 1796984852 262 1
%begin 1796984852 264 1
%0 40
%1 39
%end 1796984852 264 1
%begin 1796984852 265 1
parse error: unknown command: bogus-cmd
%error 1796984852 265 1
%window-pane-changed @0 %1
%exit
";

    #[test]
    fn transcript() {
        let mut c = Connection::new();
        let (t1, b1) = c.send(&Command::raw("display -p '#{version}'"));
        assert_eq!(b1.last(), Some(&b'\n'));
        let (t2, _) = c.send(&Command::raw("list-panes -F '#{pane_id} #{pane_width}'"));
        let (t3, _) = c.send(&Command::raw("bogus-cmd"));

        // Feed in awkward chunk sizes to exercise buffering.
        let mut msgs = Vec::new();
        for chunk in TRANSCRIPT.as_bytes().chunks(7) {
            msgs.extend(c.feed(chunk));
        }
        assert_eq!(c.pending(), 0);
        let expected = vec![
            Message::Reply(Reply { tag: None, ok: true, lines: vec![] }),
            Message::Event(Event::WindowAdd(WindowId(0))),
            Message::Event(Event::SessionsChanged),
            Message::Event(Event::SessionChanged { session: SessionId(0), name: "t".into() }),
            Message::Reply(Reply { tag: Some(t1), ok: true, lines: vec!["3.2a".into()] }),
            Message::Reply(Reply {
                tag: Some(t2),
                ok: true,
                lines: vec!["%0 40".into(), "%1 39".into()],
            }),
            Message::Reply(Reply {
                tag: Some(t3),
                ok: false,
                lines: vec!["parse error: unknown command: bogus-cmd".into()],
            }),
            Message::Event(Event::WindowPaneChanged { window: WindowId(0), pane: PaneId(1) }),
            Message::Event(Event::Exit(None)),
        ];
        assert_eq!(msgs, expected);
    }

    #[test]
    fn partial_line_is_buffered() {
        let mut c = Connection::new();
        assert!(c.feed(b"%output %1 ab").is_empty());
        assert_eq!(
            c.feed(b"c\n"),
            vec![Message::Event(Event::Output { pane: PaneId(1), data: b"abc".to_vec() })]
        );
    }
}
