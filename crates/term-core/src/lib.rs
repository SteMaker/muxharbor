//! Terminal state for one tmux pane, independent of any GUI toolkit.
//!
//! In control mode tmux is the "real" terminal for the program in the pane: it
//! already answers device queries etc. We only *mirror* the pane by feeding the
//! raw `%output` bytes into a local emulator, so anything the emulator wants to
//! write back (`PtyWrite`) is intentionally dropped.

pub mod keys;
pub mod mouse;
pub mod palette;

pub use alacritty_terminal;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

/// Collects the few emulator events we care about.
#[derive(Clone, Default)]
pub struct Listener(Arc<Mutex<Notifications>>);

#[derive(Default, Debug)]
pub struct Notifications {
    pub title: Option<String>,
    pub bell: bool,
    /// OSC 52 clipboard writes from the program.
    pub clipboard: Option<String>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let mut n = self.0.lock().unwrap();
        match event {
            Event::Title(t) => n.title = Some(t),
            Event::ResetTitle => n.title = Some(String::new()),
            Event::Bell => n.bell = true,
            Event::ClipboardStore(_, s) => n.clipboard = Some(s),
            _ => {}
        }
    }
}

/// Pane modes reported by tmux, used to reproduce state when (re)attaching.
#[derive(Clone, Copy, Debug, Default)]
pub struct SeedModes {
    pub cursor_x: u16,
    pub cursor_y: u16,
    pub cursor_visible: bool,
    pub alternate_on: bool,
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
}

pub struct Pane {
    term: Term<Listener>,
    parser: Processor,
    listener: Listener,
    size: Size,
}

impl Pane {
    pub fn new(size: Size, scrollback: usize) -> Self {
        let listener = Listener::default();
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        let size = clamp(size);
        Pane { term: Term::new(config, &size, listener.clone()), parser: Processor::new(), listener, size }
    }

    /// Feed raw output bytes of the pane program.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn resize(&mut self, size: Size) {
        let size = clamp(size);
        if size != self.size {
            self.size = size;
            self.term.resize(size);
        }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn term(&self) -> &Term<Listener> {
        &self.term
    }

    pub fn term_mut(&mut self) -> &mut Term<Listener> {
        &mut self.term
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Start a selection at a visible cell (`row` relative to the current view).
    /// `clicks`: 1 = characters, 2 = word, 3 = line.
    pub fn start_selection(&mut self, row: u16, col: u16, right_half: bool, clicks: u8) {
        let ty = match clicks {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        let point = self.view_point(row, col);
        let side = if right_half { Side::Right } else { Side::Left };
        self.term.selection = Some(Selection::new(ty, point, side));
    }

    pub fn update_selection(&mut self, row: u16, col: u16, right_half: bool) {
        let point = self.view_point(row, col);
        let side = if right_half { Side::Right } else { Side::Left };
        if let Some(sel) = &mut self.term.selection {
            sel.update(point, side);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn has_selection(&self) -> bool {
        self.term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// Selected text, if any.
    pub fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    /// Grid point of a visible cell, taking scrollback offset into account.
    fn view_point(&self, row: u16, col: u16) -> Point {
        let offset = self.term.grid().display_offset() as i32;
        let row = row.min(self.size.rows - 1) as i32;
        let col = col.min(self.size.cols - 1) as usize;
        Point::new(Line(row - offset), Column(col))
    }

    /// Take pending notifications (title change, bell, clipboard).
    pub fn take_notifications(&self) -> Notifications {
        std::mem::take(&mut *self.listener.0.lock().unwrap())
    }

    /// Reproduce the current pane contents from `capture-pane -p -e -J` output.
    /// `lines` contains history followed by exactly `rows` visible lines.
    pub fn seed(&mut self, lines: &[String], modes: SeedModes) {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x1bc"); // full reset
        let rows = self.size.rows as usize;
        let (history, visible) = if modes.alternate_on {
            (&[][..], tail(lines, rows))
        } else {
            let split = lines.len().saturating_sub(rows);
            (&lines[..split], &lines[split..])
        };
        if modes.alternate_on {
            out.extend_from_slice(b"\x1b[?1049h");
        }
        for (i, l) in history.iter().chain(visible).enumerate() {
            if i > 0 {
                out.extend_from_slice(b"\r\n");
            }
            out.extend_from_slice(l.as_bytes());
            out.extend_from_slice(b"\x1b[0m");
        }
        out.extend_from_slice(
            format!("\x1b[{};{}H", modes.cursor_y as u32 + 1, modes.cursor_x as u32 + 1).as_bytes(),
        );
        let flag = |on: bool, set: &[u8], reset: &[u8], out: &mut Vec<u8>| {
            out.extend_from_slice(if on { set } else { reset })
        };
        flag(modes.cursor_visible, b"\x1b[?25h", b"\x1b[?25l", &mut out);
        flag(modes.app_cursor, b"\x1b[?1h", b"\x1b[?1l", &mut out);
        flag(modes.app_keypad, b"\x1b=", b"\x1b>", &mut out);
        flag(modes.bracketed_paste, b"\x1b[?2004h", b"\x1b[?2004l", &mut out);
        self.feed(&out);
    }

    /// Plain text of the visible screen (rows joined by '\n', right-trimmed).
    pub fn screen_text(&self) -> String {
        use alacritty_terminal::index::{Column, Line};
        let grid = self.term.grid();
        let mut s = String::new();
        for row in 0..self.size.rows as i32 {
            let line = &grid[Line(row)];
            let mut text: String = (0..self.size.cols as usize).map(|c| line[Column(c)].c).collect();
            text.truncate(text.trim_end().len());
            s.push_str(&text);
            s.push('\n');
        }
        s
    }
}

fn tail(lines: &[String], n: usize) -> &[String] {
    &lines[lines.len().saturating_sub(n)..]
}

fn clamp(s: Size) -> Size {
    Size { cols: s.cols.max(2), rows: s.rows.max(1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_and_read() {
        let mut p = Pane::new(Size { cols: 10, rows: 3 }, 100);
        p.feed(b"hello\r\n\x1b[31mred\x1b[0m");
        assert_eq!(p.screen_text(), "hello\nred\n\n");
    }

    #[test]
    fn selection() {
        let mut p = Pane::new(Size { cols: 20, rows: 3 }, 100);
        p.feed(b"hello world\r\nsecond line");
        p.start_selection(0, 0, false, 1);
        p.update_selection(0, 4, true);
        assert_eq!(p.selection_text().as_deref(), Some("hello"));
        p.start_selection(0, 7, false, 2);
        assert_eq!(p.selection_text().as_deref(), Some("world"));
        p.start_selection(1, 3, false, 3);
        assert_eq!(p.selection_text().as_deref(), Some("second line\n"));
        p.clear_selection();
        assert!(!p.has_selection());
    }

    #[test]
    fn title_notification() {
        let mut p = Pane::new(Size { cols: 10, rows: 3 }, 100);
        p.feed(b"\x1b]2;my title\x07");
        assert_eq!(p.take_notifications().title.as_deref(), Some("my title"));
    }

    #[test]
    fn seed_places_history_and_cursor() {
        let mut p = Pane::new(Size { cols: 10, rows: 2 }, 100);
        let lines: Vec<String> = ["old", "line1", "$ "].iter().map(|s| s.to_string()).collect();
        p.seed(&lines, SeedModes { cursor_x: 2, cursor_y: 1, cursor_visible: true, ..Default::default() });
        assert_eq!(p.screen_text(), "line1\n$\n");
        assert_eq!(p.term().grid().history_size(), 1);
        let cur = p.term().grid().cursor.point;
        assert_eq!((cur.line.0, cur.column.0), (1, 2));
    }
}
