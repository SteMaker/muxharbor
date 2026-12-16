//! Canvas widget rendering the active tmux window: every pane at its layout
//! position, drawn from the pane's local terminal emulator; plus all mouse
//! interaction (selection, mouse reporting, wheel, divider dragging).
//!
//! Performance notes:
//! - every pane has its own geometry cache, so only panes that changed are
//!   re-tessellated;
//! - text is emitted as runs of same-style ASCII (one text primitive per run,
//!   not per cell), which is safe because the cell width is measured from the
//!   font itself; non-ASCII glyphs are drawn per cell with font fallback;
//! - consecutive equal backgrounds are merged into one rectangle.

use crate::session::{PaneState, Session, Status};
use crate::{Message, Sel};
use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{Paragraph as _, Text as CoreText};
use iced::alignment::Vertical;
use iced::keyboard;
use iced::mouse;
use iced::widget::canvas::{self, Action, Event, Frame, Geometry, Path, Stroke, Text};
use iced::widget::text::{Alignment, LineHeight, Shaping, Wrapping};
use iced::{font, Color, Font, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector};
use std::time::{Duration, Instant};
use term_core::alacritty_terminal::term::cell::Flags;
use term_core::alacritty_terminal::term::TermMode;
use term_core::alacritty_terminal::vte::ansi::{Color as TColor, NamedColor, Rgb};
use term_core::mouse::{self as tmouse, MouseMods};
use term_core::palette;
use tmux_control::{Divider, Layout, PaneId, Split};

const BORDER: Color = Color::from_rgb8(0x3a, 0x3a, 0x3a);
const ACCENT: Color = Color::from_rgb8(0x3b, 0x8e, 0xea);
const SELECTION_BG: Rgb = Rgb { r: 0x26, g: 0x4f, b: 0x78 };
const MULTI_CLICK: Duration = Duration::from_millis(400);

/// Terminal font. Windows' generic monospace mapping is poor, so name a font
/// every Windows version ships; elsewhere use the system's monospace font.
#[cfg(windows)]
pub const TERM_FONT: Font = Font::with_name("Consolas");
#[cfg(not(windows))]
pub const TERM_FONT: Font = Font::MONOSPACE;

#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    pub font_size: f32,
    pub cell_w: f32,
    pub cell_h: f32,
}

impl Metrics {
    /// Cell size from the actual advance width of the monospace font, so that
    /// runs of text line up exactly with the cell grid.
    pub fn new(font_size: f32) -> Self {
        let cell_h = (font_size * 1.3).round();
        const N: usize = 100;
        let sample = "M".repeat(N);
        let p = Paragraph::with_text(CoreText {
            content: sample.as_str(),
            bounds: Size::INFINITE,
            size: Pixels(font_size),
            line_height: LineHeight::Absolute(Pixels(cell_h)),
            font: TERM_FONT,
            align_x: Alignment::Default,
            align_y: Vertical::Top,
            shaping: Shaping::Basic,
            wrapping: Wrapping::None,
        });
        let measured = p.min_width() / N as f32;
        let cell_w = if measured.is_finite() && measured > 1.0 { measured } else { font_size * 0.6 };
        Metrics { font_size, cell_w, cell_h }
    }

    pub fn grid_size(&self, size: Size) -> (u16, u16) {
        ((size.width / self.cell_w).floor() as u16, (size.height / self.cell_h).floor() as u16)
    }
}

pub struct PanesView<'a> {
    pub session: &'a Session,
    pub metrics: Metrics,
    pub theme: &'a palette::Theme,
}

enum Drag {
    Divider { div: Divider, last: u16 },
    Select { pane: PaneId, rect: Rectangle },
    /// A button pressed in a pane that has mouse reporting enabled.
    Report { pane: PaneId, rect: Rectangle, button: tmouse::Button, last_cell: (u16, u16) },
}

#[derive(Default)]
pub struct ViewState {
    last_grid: Option<(u16, u16)>,
    drag: Option<Drag>,
    mods: keyboard::Modifiers,
    last_click: Option<(Instant, PaneId, u16, u16, u8)>,
}

impl PanesView<'_> {
    fn layout(&self) -> Option<&Layout> {
        let w = self.session.windows.get(&self.session.active_window?)?;
        if w.zoomed {
            w.visible.as_ref().or(w.layout.as_ref())
        } else {
            w.layout.as_ref()
        }
    }

    fn pane_rects(&self) -> Vec<(PaneId, Rectangle)> {
        let m = self.metrics;
        let Some(layout) = self.layout() else { return Vec::new() };
        layout
            .panes()
            .into_iter()
            .map(|(id, n)| {
                let r = Rectangle {
                    x: n.x as f32 * m.cell_w,
                    y: n.y as f32 * m.cell_h,
                    width: n.width as f32 * m.cell_w,
                    height: n.height as f32 * m.cell_h,
                };
                (id, r)
            })
            .collect()
    }

    fn dividers(&self) -> Vec<(Divider, Rectangle)> {
        let m = self.metrics;
        let zoomed = self.session.active_window.and_then(|w| self.session.windows.get(&w)).is_some_and(|w| w.zoomed);
        let Some(layout) = self.layout().filter(|_| !zoomed) else { return Vec::new() };
        layout
            .dividers()
            .into_iter()
            .map(|d| {
                let r = match d.split {
                    Split::LeftRight => Rectangle {
                        x: d.pos as f32 * m.cell_w,
                        y: d.span_start as f32 * m.cell_h,
                        width: m.cell_w,
                        height: d.span_len as f32 * m.cell_h,
                    },
                    Split::TopBottom => Rectangle {
                        x: d.span_start as f32 * m.cell_w,
                        y: d.pos as f32 * m.cell_h,
                        width: d.span_len as f32 * m.cell_w,
                        height: m.cell_h,
                    },
                };
                (d, r)
            })
            .collect()
    }

    /// Cell under `pos` inside `rect` (clamped), plus whether it's the right half of the cell.
    fn cell_at(&self, rect: Rectangle, pos: Point) -> (u16, u16, bool) {
        let m = self.metrics;
        let fx = ((pos.x - rect.x) / m.cell_w).max(0.0);
        let fy = ((pos.y - rect.y) / m.cell_h).max(0.0);
        let max_c = (rect.width / m.cell_w).round().max(1.0) - 1.0;
        let max_r = (rect.height / m.cell_h).round().max(1.0) - 1.0;
        (fx.floor().min(max_c) as u16, fy.floor().min(max_r) as u16, fx.fract() > 0.5)
    }

    fn pane(&self, id: PaneId) -> Option<&PaneState> {
        self.session.panes.get(&id)
    }

    fn reports_mouse(&self, id: PaneId, mods: keyboard::Modifiers) -> bool {
        !mods.shift() && self.pane(id).is_some_and(|p| p.term.mode().intersects(TermMode::MOUSE_MODE))
    }

    fn report(&self, pane: PaneId, button: tmouse::Button, kind: tmouse::Kind, cell: (u16, u16), mods: keyboard::Modifiers) -> Option<Vec<u8>> {
        let sgr = self.pane(pane)?.term.mode().contains(TermMode::SGR_MOUSE);
        let mm = MouseMods { shift: mods.shift(), alt: mods.alt(), ctrl: mods.control() };
        tmouse::encode(button, kind, cell.0, cell.1, mm, sgr)
    }

    fn draw_pane(&self, frame: &mut Frame, ps: &PaneState, rect: Rectangle, active: bool) {
        let _t = crate::profile::Timer::new("pane-redraw");
        let m = self.metrics;
        let t = self.theme;
        frame.fill_rectangle(rect.position(), rect.size(), color(t.background));
        let term = ps.term.term();
        let content = term.renderable_content();
        let colors = content.colors;
        let offset = content.display_offset as i32;
        let cursor = content.cursor;
        let mode = content.mode;
        let selection = content.selection;

        let mut text = TextRuns::new(m, rect);
        let mut bg_run: Option<(i32, usize, usize, Rgb)> = None; // row, start col, end col (excl), color
        let flush_bg = |frame: &mut Frame, run: &mut Option<(i32, usize, usize, Rgb)>| {
            if let Some((row, c0, c1, bg)) = run.take() {
                frame.fill_rectangle(
                    Point::new(rect.x + c0 as f32 * m.cell_w, rect.y + row as f32 * m.cell_h),
                    Size::new((c1 - c0) as f32 * m.cell_w, m.cell_h),
                    color(bg),
                );
            }
        };

        for indexed in content.display_iter {
            let cell = indexed.cell;
            let row = indexed.point.line.0 + offset;
            let col = indexed.point.column.0;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let wide = cell.flags.contains(Flags::WIDE_CHAR);
            let cells = if wide { 2 } else { 1 };

            // Resolve colors.
            let mut fg_c = cell.fg;
            if cell.flags.contains(Flags::BOLD) {
                if let TColor::Named(n) = fg_c {
                    if (n as usize) < 8 {
                        fg_c = TColor::Indexed(n as u8 + 8);
                    }
                }
            }
            let mut fg = t.resolve(fg_c, colors);
            let mut bg = t.resolve(cell.bg, colors);
            let inverse = cell.flags.contains(Flags::INVERSE);
            if inverse {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(Flags::DIM) {
                fg = Rgb { r: fg.r * 2 / 3, g: fg.g * 2 / 3, b: fg.b * 2 / 3 };
            }
            let selected = selection.is_some_and(|s| s.contains(indexed.point));
            let default_bg = matches!(cell.bg, TColor::Named(NamedColor::Background)) && !inverse;
            let bg = if selected { Some(SELECTION_BG) } else { (!default_bg).then_some(bg) };

            // Backgrounds: extend or flush the current span.
            match (&mut bg_run, bg) {
                (Some((r, _, end, c)), Some(b)) if *r == row && *end == col && *c == b => *end = col + cells,
                (_, Some(b)) => {
                    flush_bg(frame, &mut bg_run);
                    bg_run = Some((row, col, col + cells, b));
                }
                (_, None) => flush_bg(frame, &mut bg_run),
            }

            // Glyphs.
            let bold = cell.flags.contains(Flags::BOLD);
            let blank = cell.c == ' ' || cell.c == '\t' || cell.flags.contains(Flags::HIDDEN);
            if blank {
                text.space(row, col);
            } else if cell.c.is_ascii() && !wide {
                text.push(frame, row, col, cell.c, fg, bold);
            } else {
                text.flush(frame);
                text.single(frame, row, col, cell.c, fg, bold);
            }

            if cell.flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
                let x = rect.x + col as f32 * m.cell_w;
                let y = rect.y + row as f32 * m.cell_h;
                let w = cells as f32 * m.cell_w;
                if cell.flags.intersects(Flags::ALL_UNDERLINES) {
                    frame.fill_rectangle(Point::new(x, y + m.cell_h - 2.0), Size::new(w, 1.0), color(fg));
                }
                if cell.flags.contains(Flags::STRIKEOUT) {
                    frame.fill_rectangle(Point::new(x, y + m.cell_h / 2.0), Size::new(w, 1.0), color(fg));
                }
            }
        }
        flush_bg(frame, &mut bg_run);
        text.flush(frame);

        if mode.contains(TermMode::SHOW_CURSOR) && offset == 0 {
            let p = Point::new(
                rect.x + cursor.point.column.0 as f32 * m.cell_w,
                rect.y + cursor.point.line.0 as f32 * m.cell_h,
            );
            let size = Size::new(m.cell_w, m.cell_h);
            let mut c = color(t.cursor);
            if active {
                c.a = 0.6;
                frame.fill_rectangle(p, size, c);
            } else {
                frame.stroke(&Path::rectangle(p, size), Stroke::default().with_color(c).with_width(1.0));
            }
        }
        if offset > 0 {
            frame.fill_text(Text {
                content: format!("↑ {offset}"),
                position: Point::new(rect.x + rect.width - 8.0, rect.y + 2.0),
                color: Color::from_rgb8(0xff, 0xc8, 0x57),
                size: Pixels(m.font_size * 0.85),
                align_x: Alignment::Right,
                ..Text::default()
            });
        }
    }
}

/// Accumulates runs of same-style ASCII text on one row into single text primitives.
struct TextRuns {
    m: Metrics,
    origin: Point,
    row: i32,
    start: usize,
    /// Next column directly after the run (incl. pending spaces).
    next: usize,
    fg: Rgb,
    bold: bool,
    buf: String,
    pending_spaces: usize,
}

impl TextRuns {
    fn new(m: Metrics, rect: Rectangle) -> Self {
        TextRuns {
            m,
            origin: rect.position(),
            row: -1,
            start: 0,
            next: 0,
            fg: Rgb { r: 0, g: 0, b: 0 },
            bold: false,
            buf: String::new(),
            pending_spaces: 0,
        }
    }

    fn space(&mut self, row: i32, col: usize) {
        if !self.buf.is_empty() && row == self.row && col == self.next {
            self.pending_spaces += 1;
            self.next += 1;
        }
    }

    fn push(&mut self, frame: &mut Frame, row: i32, col: usize, c: char, fg: Rgb, bold: bool) {
        let continues = !self.buf.is_empty() && row == self.row && col == self.next && fg == self.fg && bold == self.bold;
        if !continues {
            self.flush(frame);
            self.row = row;
            self.start = col;
            self.next = col;
            self.fg = fg;
            self.bold = bold;
        }
        for _ in 0..self.pending_spaces {
            self.buf.push(' ');
        }
        self.pending_spaces = 0;
        self.buf.push(c);
        self.next += 1;
    }

    fn flush(&mut self, frame: &mut Frame) {
        if self.buf.is_empty() {
            return;
        }
        let content = std::mem::take(&mut self.buf);
        self.pending_spaces = 0;
        frame.fill_text(self.text(content, self.row, self.start, self.fg, self.bold, Shaping::Basic));
    }

    fn single(&mut self, frame: &mut Frame, row: i32, col: usize, c: char, fg: Rgb, bold: bool) {
        // Advanced shaping enables font fallback (CJK, symbols, emoji).
        frame.fill_text(self.text(c.to_string(), row, col, fg, bold, Shaping::Advanced));
    }

    fn text(&self, content: String, row: i32, col: usize, fg: Rgb, bold: bool, shaping: Shaping) -> Text {
        let m = self.m;
        Text {
            content,
            position: Point::new(self.origin.x + col as f32 * m.cell_w, self.origin.y + row as f32 * m.cell_h),
            color: color(fg),
            size: Pixels(m.font_size),
            line_height: LineHeight::Absolute(Pixels(m.cell_h)),
            font: if bold { Font { weight: font::Weight::Bold, ..TERM_FONT } } else { TERM_FONT },
            shaping,
            ..Text::default()
        }
    }
}

impl canvas::Program<Message> for PanesView<'_> {
    type State = ViewState;

    fn update(&self, state: &mut ViewState, event: &Event, bounds: Rectangle, cursor: mouse::Cursor) -> Option<Action<Message>> {
        use tmouse::{Button as B, Kind};

        if let Event::Keyboard(keyboard::Event::ModifiersChanged(m)) = event {
            state.mods = *m;
            return None;
        }
        let grid = self.metrics.grid_size(bounds.size());
        if state.last_grid != Some(grid) && grid.0 > 0 && grid.1 > 0 {
            state.last_grid = Some(grid);
            return Some(Action::publish(Message::GridResized(grid.0, grid.1)));
        }
        let Event::Mouse(mev) = event else { return None };
        // Position relative to the canvas (also valid outside it while dragging).
        let pos = cursor.position().map(|p| p - Vector::new(bounds.x, bounds.y));
        let inside = cursor.is_over(bounds);
        let mods = state.mods;

        // Ongoing drags first.
        match (mev, &mut state.drag) {
            (mouse::Event::CursorMoved { .. }, Some(Drag::Divider { div, last })) => {
                let pos = pos?;
                let m = self.metrics;
                let target = match div.split {
                    Split::LeftRight => (pos.x / m.cell_w).floor(),
                    Split::TopBottom => (pos.y / m.cell_h).floor(),
                }
                .clamp(div.min as f32, div.max as f32) as u16;
                if target == *last {
                    return Some(Action::capture());
                }
                *last = target;
                let size = target - div.origin;
                return Some(Action::publish(Message::ResizePane(div.pane, div.split, size)).and_capture());
            }
            (mouse::Event::CursorMoved { .. }, Some(Drag::Select { pane, rect })) => {
                let (c, r, right) = self.cell_at(*rect, pos?);
                return Some(Action::publish(Message::Select(*pane, Sel::Update { row: r, col: c, right })).and_capture());
            }
            (mouse::Event::CursorMoved { .. }, Some(Drag::Report { pane, rect, button, last_cell })) => {
                let (c, r, _) = self.cell_at(*rect, pos?);
                let wants_motion = self
                    .pane(*pane)
                    .is_some_and(|p| p.term.mode().intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION));
                if !wants_motion || (c, r) == *last_cell {
                    return Some(Action::capture());
                }
                *last_cell = (c, r);
                let bytes = self.report(*pane, *button, Kind::Motion, (c, r), mods)?;
                return Some(Action::publish(Message::PaneInput(*pane, bytes)).and_capture());
            }
            (mouse::Event::ButtonReleased(_), Some(_)) => {
                let drag = state.drag.take()?;
                return match drag {
                    Drag::Divider { .. } => Some(Action::capture()),
                    Drag::Select { pane, .. } => Some(Action::publish(Message::Select(pane, Sel::End)).and_capture()),
                    Drag::Report { pane, rect, button, .. } => {
                        let (c, r, _) = self.cell_at(rect, pos?);
                        let bytes = self.report(pane, button, Kind::Release, (c, r), mods)?;
                        Some(Action::publish(Message::PaneInput(pane, bytes)).and_capture())
                    }
                };
            }
            _ => {}
        }

        if !inside {
            return None;
        }
        let pos = pos?;
        match mev {
            mouse::Event::ButtonPressed(button) => {
                if *button == mouse::Button::Left {
                    if let Some((div, _)) = self.dividers().into_iter().find(|(_, r)| r.contains(pos)) {
                        let last = div.pos;
                        state.drag = Some(Drag::Divider { div, last });
                        return Some(Action::capture());
                    }
                }
                let (pane, rect) = self.pane_rects().into_iter().find(|(_, r)| r.contains(pos))?;
                let (c, r, right) = self.cell_at(rect, pos);
                if self.reports_mouse(pane, mods) {
                    let b = match button {
                        mouse::Button::Left => B::Left,
                        mouse::Button::Middle => B::Middle,
                        mouse::Button::Right => B::Right,
                        _ => return None,
                    };
                    state.drag = Some(Drag::Report { pane, rect, button: b, last_cell: (c, r) });
                    let bytes = self.report(pane, b, Kind::Press, (c, r), mods)?;
                    return Some(Action::publish(Message::PaneInput(pane, bytes)).and_capture());
                }
                match button {
                    mouse::Button::Left => {
                        let now = Instant::now();
                        let clicks = match state.last_click {
                            Some((t, p, lc, lr, n)) if now - t < MULTI_CLICK && p == pane && lc == c && lr == r => n % 3 + 1,
                            _ => 1,
                        };
                        state.last_click = Some((now, pane, c, r, clicks));
                        state.drag = Some(Drag::Select { pane, rect });
                        Some(Action::publish(Message::Select(pane, Sel::Start { row: r, col: c, right, clicks })).and_capture())
                    }
                    mouse::Button::Middle => Some(Action::publish(Message::MiddleClick(pane)).and_capture()),
                    _ => Some(Action::publish(Message::FocusPane(pane)).and_capture()),
                }
            }
            mouse::Event::WheelScrolled { delta } => {
                let (pane, rect) = self.pane_rects().into_iter().find(|(_, r)| r.contains(pos))?;
                let lines = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => (*y * 3.0).round() as i32,
                    mouse::ScrollDelta::Pixels { y, .. } => (*y / self.metrics.cell_h).round() as i32,
                };
                if lines == 0 {
                    return None;
                }
                // Ctrl+wheel zooms, like in browsers and most terminals.
                if mods.control() && !mods.shift() && !mods.alt() {
                    return Some(Action::publish(Message::Zoom(lines.signum())).and_capture());
                }
                if self.reports_mouse(pane, mods) {
                    let (c, r, _) = self.cell_at(rect, pos);
                    let b = if lines > 0 { B::WheelUp } else { B::WheelDown };
                    let one = self.report(pane, b, Kind::Press, (c, r), mods)?;
                    let bytes = one.repeat(lines.unsigned_abs() as usize);
                    return Some(Action::publish(Message::PaneInput(pane, bytes)).and_capture());
                }
                Some(Action::publish(Message::ScrollPane(pane, lines)).and_capture())
            }
            _ => None,
        }
    }

    fn draw(&self, _state: &ViewState, renderer: &Renderer, _theme: &Theme, bounds: Rectangle, _cursor: mouse::Cursor) -> Vec<Geometry> {
        let _t = crate::profile::Timer::new("frame");
        let size = bounds.size();
        let rects = self.pane_rects();
        let active = self.session.active_pane();
        let mut geoms = Vec::with_capacity(rects.len() + 2);

        let mut chrome = Frame::new(renderer, size);
        chrome.fill_rectangle(Point::ORIGIN, size, BORDER);
        geoms.push(chrome.into_geometry());

        for (pane, rect) in &rects {
            if let Some(ps) = self.session.panes.get(pane) {
                let is_active = Some(*pane) == active;
                geoms.push(ps.cache.draw(renderer, size, |frame| self.draw_pane(frame, ps, *rect, is_active)));
            }
        }

        let mut overlay = Frame::new(renderer, size);
        if rects.len() > 1 {
            if let Some((_, r)) = rects.iter().find(|(p, _)| Some(*p) == active) {
                overlay.stroke(
                    &Path::rectangle(Point::new(r.x - 0.5, r.y - 0.5), Size::new(r.width + 1.0, r.height + 1.0)),
                    Stroke::default().with_color(ACCENT).with_width(1.0),
                );
            }
        }
        let message = match &self.session.status {
            Status::Connecting => Some("Connecting…".to_owned()),
            Status::Closed(reason) => Some(format!("Session closed: {reason}")),
            Status::Attached if self.session.windows.is_empty() => Some("Loading…".to_owned()),
            Status::Attached => None,
        };
        if let Some(text) = message {
            // Dim the (stale) pane content and show the message on a banner.
            overlay.fill_rectangle(Point::ORIGIN, size, Color::from_rgba8(0, 0, 0, 0.6));
            overlay.fill_rectangle(Point::new(0.0, 8.0), Size::new(size.width, 36.0), Color::from_rgb8(0x2b, 0x2d, 0x31));
            overlay.fill_text(Text {
                content: text,
                position: Point::new(20.0, 17.0),
                color: Color::from_rgb8(0xcc, 0xcc, 0xcc),
                size: Pixels(16.0),
                ..Text::default()
            });
        }
        geoms.push(overlay.into_geometry());
        crate::profile::frame_drawn();
        geoms
    }

    fn mouse_interaction(&self, state: &ViewState, bounds: Rectangle, cursor: mouse::Cursor) -> mouse::Interaction {
        let split = match &state.drag {
            Some(Drag::Divider { div, .. }) => Some(div.split),
            _ => cursor.position_in(bounds).and_then(|p| {
                self.dividers().into_iter().find(|(_, r)| r.contains(p)).map(|(d, _)| d.split)
            }),
        };
        match split {
            Some(Split::LeftRight) => mouse::Interaction::ResizingHorizontally,
            Some(Split::TopBottom) => mouse::Interaction::ResizingVertically,
            None if cursor.is_over(bounds) => mouse::Interaction::Text,
            None => mouse::Interaction::default(),
        }
    }
}

fn color(c: Rgb) -> Color {
    Color::from_rgb8(c.r, c.g, c.b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use canvas::Program;

    // 80x24: pane 0 | (pane 1 over pane 2)
    const LAYOUT: &str = "d67e,80x24,0,0{40x24,0,0,0,39x24,41,0[39x12,41,0,1,39x11,41,13,2]}";

    struct Rig {
        session: Session,
        theme: palette::Theme,
        metrics: Metrics,
        state: ViewState,
        bounds: Rectangle,
    }

    impl Rig {
        fn new() -> Self {
            let metrics = Metrics { font_size: 10.0, cell_w: 10.0, cell_h: 20.0 };
            let bounds = Rectangle { x: 100.0, y: 50.0, width: 800.0, height: 480.0 };
            let mut r = Rig { session: Session::with_layout(LAYOUT), theme: palette::Theme::default(), metrics, state: ViewState::default(), bounds };
            r.state.last_grid = Some(metrics.grid_size(bounds.size()));
            r
        }

        /// Send an event with the cursor at canvas-relative cell (col, row) + fraction.
        fn ev(&mut self, e: mouse::Event, col: f32, row: f32) -> Option<Message> {
            let view = PanesView { session: &self.session, metrics: self.metrics, theme: &self.theme };
            let p = Point::new(self.bounds.x + col * 10.0, self.bounds.y + row * 20.0);
            let action = view.update(&mut self.state, &Event::Mouse(e), self.bounds, mouse::Cursor::Available(p));
            action.and_then(|a| a.into_inner().0)
        }
    }

    const MOVE: mouse::Event = mouse::Event::CursorMoved { position: Point::ORIGIN };
    const DOWN: mouse::Event = mouse::Event::ButtonPressed(mouse::Button::Left);
    const UP: mouse::Event = mouse::Event::ButtonReleased(mouse::Button::Left);

    #[test]
    fn drag_vertical_divider() {
        let mut r = Rig::new();
        // Divider column 40 → press there, drag to column 30.
        assert!(r.ev(DOWN, 40.5, 5.0).is_none());
        match r.ev(MOVE, 30.2, 5.0) {
            Some(Message::ResizePane(p, Split::LeftRight, 30)) => assert_eq!(p, PaneId(0)),
            other => panic!("{other:?}"),
        }
        // Same cell again → no duplicate command.
        assert!(r.ev(MOVE, 30.7, 6.0).is_none());
        // Clamped to keep one column on the right.
        assert!(matches!(r.ev(MOVE, 200.0, 5.0), Some(Message::ResizePane(_, _, 78))));
        assert!(r.ev(UP, 78.0, 5.0).is_none());
        assert!(r.state.drag.is_none());
    }

    #[test]
    fn drag_horizontal_divider() {
        let mut r = Rig::new();
        // Divider row 12 spans columns 41..80.
        r.ev(DOWN, 50.0, 12.5);
        match r.ev(MOVE, 50.0, 8.1) {
            Some(Message::ResizePane(p, Split::TopBottom, 8)) => assert_eq!(p, PaneId(1)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn selection_flow() {
        let mut r = Rig::new();
        // Pane 2 starts at column 41, row 13.
        match r.ev(DOWN, 43.7, 14.5) {
            Some(Message::Select(p, Sel::Start { row: 1, col: 2, right: true, clicks: 1 })) => assert_eq!(p, PaneId(2)),
            other => panic!("{other:?}"),
        }
        match r.ev(MOVE, 50.2, 15.0) {
            Some(Message::Select(_, Sel::Update { row: 2, col: 9, right: false })) => {}
            other => panic!("{other:?}"),
        }
        // Dragging outside the pane clamps to its last cell.
        match r.ev(MOVE, 500.0, 500.0) {
            Some(Message::Select(_, Sel::Update { row: 10, col: 38, .. })) => {}
            other => panic!("{other:?}"),
        }
        assert!(matches!(r.ev(UP, 0.0, 0.0), Some(Message::Select(_, Sel::End))));
        // Double click on the same cell selects a word.
        r.ev(DOWN, 5.0, 3.0);
        r.ev(UP, 5.0, 3.0);
        assert!(matches!(r.ev(DOWN, 5.0, 3.0), Some(Message::Select(_, Sel::Start { clicks: 2, .. }))));
    }

    #[test]
    fn mouse_reporting_and_wheel() {
        let mut r = Rig::new();
        // Pane 0 enables button-event tracking with SGR encoding (like htop/vim).
        r.session.feed_pane(PaneId(0), b"\x1b[?1002h\x1b[?1006h");
        match r.ev(DOWN, 3.0, 4.0) {
            Some(Message::PaneInput(p, b)) => {
                assert_eq!(p, PaneId(0));
                assert_eq!(b, b"\x1b[<0;4;5M");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(r.ev(MOVE, 6.0, 4.0), Some(Message::PaneInput(_, b)) if b == b"\x1b[<32;7;5M"));
        assert!(matches!(r.ev(UP, 6.0, 4.0), Some(Message::PaneInput(_, b)) if b == b"\x1b[<0;7;5m"));
        let wheel = mouse::Event::WheelScrolled { delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 } };
        match r.ev(wheel, 3.0, 4.0) {
            Some(Message::PaneInput(_, b)) => assert_eq!(b, b"\x1b[<64;4;5M".repeat(3)),
            other => panic!("{other:?}"),
        }
        // Panes without mouse mode scroll locally.
        assert!(matches!(r.ev(wheel, 50.0, 3.0), Some(Message::ScrollPane(p, 3)) if p == PaneId(1)));
        // Shift bypasses reporting → local selection.
        r.state.mods = keyboard::Modifiers::SHIFT;
        assert!(matches!(r.ev(DOWN, 3.0, 4.0), Some(Message::Select(..))));
    }

    #[test]
    fn measured_cell_width_is_sane() {
        let m = Metrics::new(14.0);
        assert!(m.cell_w > 6.0 && m.cell_w < 12.0, "{m:?}");
    }
}
