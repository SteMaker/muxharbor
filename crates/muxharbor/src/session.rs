//! State of one attached tmux session, driven by control-mode messages.

use crate::conn::Spec;
use crate::keymap::{KeyName, KeyTable};
use iced::widget::canvas;
use std::collections::{BTreeMap, HashMap};
use term_core::{Pane, SeedModes, Size};
use tmux_control::connection::Tag;
use tmux_control::layout::Layout;
use tmux_control::{Command, Connection, Event, Message as Msg, PaneId, Reply, WindowId};
use tokio::sync::mpsc::UnboundedSender;

const SCROLLBACK: usize = 10_000;
const CAPTURE_HISTORY: u32 = 2_000;
const MIN_TMUX: (u32, u32) = (3, 2);

const WINDOW_FMT: &str = "#{window_id} #{window_index} #{window_active} #{window_zoomed_flag} #{window_layout} #{window_visible_layout} #{window_name}";
const PANE_FMT: &str = "#{pane_id} #{window_id} #{pane_active} #{pane_width} #{pane_height} #{cursor_x} #{cursor_y} #{cursor_flag} #{alternate_on} #{keypad_cursor_flag} #{keypad_flag}";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Attached,
    Closed(String),
}

pub struct Window {
    pub id: WindowId,
    pub index: u32,
    pub name: String,
    pub layout: Option<Layout>,
    /// Layout actually shown (differs from `layout` when zoomed).
    pub visible: Option<Layout>,
    pub zoomed: bool,
    pub active_pane: Option<PaneId>,
    pub synchronized: bool,
}

pub struct PaneState {
    pub term: Pane,
    pub window: Option<WindowId>,
    /// While a capture-pane is in flight, live output is dropped (it is part of the capture).
    capturing: bool,
    pending_modes: Option<SeedModes>,
    /// Rendered geometry of this pane; cleared whenever its content changes.
    pub cache: canvas::Cache,
}

#[derive(Debug)]
enum Req {
    Version,
    Prefix,
    ListKeys(&'static str),
    ListWindows,
    ListPanes,
    Capture(PaneId),
    /// Command issued by the user (toolbar, shortcut, command bar).
    User(String),
    Ignore,
}

pub struct Session {
    pub spec: Spec,
    pub status: Status,
    pub windows: BTreeMap<WindowId, Window>,
    pub panes: HashMap<PaneId, PaneState>,
    pub active_window: Option<WindowId>,
    pub session_name: String,
    pub prefix: Option<KeyName>,
    pub prefix_table: KeyTable,
    pub root_table: KeyTable,
    /// Last message to show in the status bar (command errors, etc.).
    pub message: Option<String>,
    /// tmux ended the client itself (detach or session killed), as opposed to a lost connection.
    pub clean_exit: bool,
    /// The server's session list changed; the app should refresh the host's list.
    pub sessions_changed: bool,
    /// Number of full re-renders requested (all pane caches cleared); for tests/profiling.
    pub invalidations: u64,
    conn: Connection,
    tx: Option<UnboundedSender<Vec<u8>>>,
    pending: HashMap<Tag, Req>,
    client_size: Option<(u16, u16)>,
    sent_size: Option<(u16, u16)>,
}

impl Session {
    pub fn new(spec: Spec) -> Self {
        Session {
            session_name: spec.session.clone(),
            spec,
            status: Status::Connecting,
            windows: BTreeMap::new(),
            panes: HashMap::new(),
            active_window: None,
            prefix: None,
            prefix_table: KeyTable::default(),
            root_table: KeyTable::default(),
            message: None,
            clean_exit: false,
            sessions_changed: false,
            invalidations: 0,
            conn: Connection::new(),
            tx: None,
            pending: HashMap::new(),
            client_size: None,
            sent_size: None,
        }
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.status, Status::Closed(_))
    }

    pub fn active_pane(&self) -> Option<PaneId> {
        self.windows.get(&self.active_window?)?.active_pane
    }

    /// Windows sorted by tmux index (tab order).
    pub fn ordered_windows(&self) -> Vec<&Window> {
        let mut w: Vec<_> = self.windows.values().collect();
        w.sort_by_key(|w| w.index);
        w
    }

    // ---- sending ---------------------------------------------------------

    fn send_req(&mut self, cmd: Command, req: Req) {
        let Some(tx) = &self.tx else { return };
        let (tag, bytes) = self.conn.send(&cmd);
        if tx.send(bytes).is_ok() {
            self.pending.insert(tag, req);
        }
    }

    /// Run a tmux command on behalf of the user; errors appear in the status bar.
    pub fn run(&mut self, cmd: Command) {
        let text = cmd.0.clone();
        self.send_req(cmd, Req::User(text));
    }

    pub fn send_bytes(&mut self, bytes: &[u8]) {
        if let Some(p) = self.active_pane() {
            if let Some(ps) = self.panes.get_mut(&p) {
                if ps.term.term().grid().display_offset() != 0 {
                    ps.term.scroll_to_bottom();
                    ps.cache.clear();
                }
            }
            self.send_req(Command::send_bytes(p, bytes), Req::Ignore);
        }
    }

    pub fn focus_pane(&mut self, pane: PaneId) {
        if self.active_pane() != Some(pane) {
            self.run(Command::select_pane(pane));
        }
    }

    pub fn set_client_size(&mut self, cols: u16, rows: u16) {
        self.client_size = Some((cols.max(10), rows.max(3)));
        self.sync_size();
    }

    fn sync_size(&mut self) {
        if self.status != Status::Attached || self.client_size == self.sent_size {
            return;
        }
        if let Some((c, r)) = self.client_size {
            self.sent_size = Some((c, r));
            self.send_req(Command::client_size(c, r), Req::Ignore);
        }
    }

    // ---- receiving -------------------------------------------------------

    pub fn connected(&mut self, tx: UnboundedSender<Vec<u8>>) {
        self.tx = Some(tx);
        self.status = Status::Attached;
        self.send_req(Command::raw("display-message -p '#{version}'"), Req::Version);
        self.send_req(Command::raw("show-options -gv prefix"), Req::Prefix);
        self.send_req(Command::raw("list-keys -T prefix"), Req::ListKeys("prefix"));
        self.send_req(Command::raw("list-keys -T root"), Req::ListKeys("root"));
        self.sync_size();
        self.refresh_windows();
        self.send_req(Command(format!("list-panes -s -F '{PANE_FMT}'")), Req::ListPanes);
    }

    pub fn closed(&mut self, reason: String) {
        self.tx = None;
        self.pending.clear();
        self.status = Status::Closed(reason);
        self.invalidate();
    }

    /// Force all panes to be re-rendered (layout, focus or status changes).
    pub fn invalidate(&mut self) {
        self.invalidations += 1;
        self.panes.values().for_each(|p| p.cache.clear());
    }

    pub fn data(&mut self, bytes: &[u8]) {
        let mut structural = false;
        for m in self.conn.feed(bytes) {
            match m {
                Msg::Reply(r) => {
                    // Most replies (e.g. to send-keys for every keystroke) change nothing
                    // that is drawn; only re-render everything for those that do.
                    let req = r.tag.and_then(|t| self.pending.get(&t));
                    structural |= r.ok && matches!(req, Some(Req::ListWindows | Req::ListPanes | Req::Capture(_)));
                    self.reply(r)
                }
                // Output only invalidates its own pane (done in `event`).
                Msg::Event(e) => {
                    structural |= affects_layout(&e);
                    self.event(e)
                }
            }
        }
        if structural {
            self.invalidate();
        }
    }

    fn refresh_windows(&mut self) {
        self.send_req(Command(format!("list-windows -F '{WINDOW_FMT}'")), Req::ListWindows);
    }

    fn reply(&mut self, r: Reply) {
        let Some(req) = r.tag.and_then(|t| self.pending.remove(&t)) else { return };
        if !r.ok {
            if let Req::Capture(p) = req {
                if let Some(ps) = self.panes.get_mut(&p) {
                    ps.capturing = false;
                }
            }
            let err = r.lines.join(" ");
            self.message = Some(match req {
                Req::User(cmd) => format!("{cmd}: {err}"),
                _ => err,
            });
            return;
        }
        match req {
            Req::Version => {
                let v = r.lines.first().cloned().unwrap_or_default();
                if !version_ok(&v) {
                    self.message = Some(format!(
                        "tmux {v} on the server is too old; {}.{} or newer is required",
                        MIN_TMUX.0, MIN_TMUX.1
                    ));
                }
            }
            Req::Prefix => {
                self.prefix = r.lines.first().filter(|p| *p != "None").map(|p| KeyName::parse(p));
            }
            Req::ListKeys("prefix") => self.prefix_table = KeyTable::parse(&r.lines),
            Req::ListKeys(_) => self.root_table = KeyTable::parse(&r.lines),
            Req::ListWindows => self.apply_window_list(&r.lines),
            Req::ListPanes => self.apply_pane_list(&r.lines),
            Req::Capture(p) => {
                if let Some(ps) = self.panes.get_mut(&p) {
                    ps.capturing = false;
                    if let Some(modes) = ps.pending_modes.take() {
                        ps.term.seed(&r.lines, modes);
                    }
                }
            }
            Req::User(_) => {
                if !r.lines.is_empty() {
                    self.message = Some(r.lines.join("  |  "));
                }
            }
            Req::Ignore => {}
        }
    }

    fn apply_window_list(&mut self, lines: &[String]) {
        let mut seen = Vec::new();
        for l in lines {
            let mut f = l.splitn(7, ' ');
            let (Some(id), Some(index), Some(active), Some(zoom), Some(layout), Some(vis)) =
                (f.next(), f.next(), f.next(), f.next(), f.next(), f.next())
            else {
                continue;
            };
            let Some(id) = WindowId::parse(id) else { continue };
            let name = f.next().unwrap_or("").to_owned();
            let w = self.windows.entry(id).or_insert_with(|| Window {
                id,
                index: 0,
                name: String::new(),
                layout: None,
                visible: None,
                zoomed: false,
                active_pane: None,
                synchronized: false,
            });
            w.index = index.parse().unwrap_or(0);
            w.name = name;
            w.zoomed = zoom == "1";
            w.layout = Layout::parse(layout).ok();
            w.visible = Layout::parse(vis).ok();
            if active == "1" {
                self.active_window = Some(id);
            }
            seen.push(id);
        }
        self.windows.retain(|id, _| seen.contains(id));
        self.apply_layouts();
    }

    fn apply_pane_list(&mut self, lines: &[String]) {
        for l in lines {
            let f: Vec<&str> = l.split(' ').collect();
            if f.len() < 11 {
                continue;
            }
            let (Some(pane), Some(window)) = (PaneId::parse(f[0]), WindowId::parse(f[1])) else {
                continue;
            };
            let num = |i: usize| f[i].parse::<u16>().unwrap_or(0);
            let size = Size { cols: num(3), rows: num(4) };
            let modes = SeedModes {
                cursor_x: num(5),
                cursor_y: num(6),
                cursor_visible: f[7] == "1",
                alternate_on: f[8] == "1",
                app_cursor: f[9] == "1",
                app_keypad: f[10] == "1",
                bracketed_paste: false,
            };
            if f[2] == "1" {
                if let Some(w) = self.windows.get_mut(&window) {
                    w.active_pane = Some(pane);
                }
            }
            let ps = self.pane_entry(pane, size);
            ps.window = Some(window);
            ps.term.resize(size);
            ps.capturing = true;
            ps.pending_modes = Some(modes);
            self.send_req(Command::capture_pane(pane, CAPTURE_HISTORY), Req::Capture(pane));
        }
    }

    fn pane_entry(&mut self, pane: PaneId, size: Size) -> &mut PaneState {
        self.panes.entry(pane).or_insert_with(|| PaneState {
            term: Pane::new(size, SCROLLBACK),
            window: None,
            capturing: false,
            pending_modes: None,
            cache: canvas::Cache::new(),
        })
    }

    /// Resize pane emulators to their layout cells; create panes we don't know yet.
    fn apply_layouts(&mut self) {
        let mut sizes = Vec::new();
        for w in self.windows.values() {
            let Some(layout) = &w.layout else { continue };
            for (pane, node) in layout.panes() {
                sizes.push((pane, w.id, Size { cols: node.width, rows: node.height }));
            }
        }
        // When zoomed, the zoomed pane fills the window.
        for w in self.windows.values() {
            if let (true, Some(vis)) = (w.zoomed, &w.visible) {
                for (pane, node) in vis.panes() {
                    if let Some(s) = sizes.iter_mut().find(|s| s.0 == pane) {
                        s.2 = Size { cols: node.width, rows: node.height };
                    }
                }
            }
        }
        let mut new = Vec::new();
        for (pane, window, size) in sizes {
            if !self.panes.contains_key(&pane) {
                new.push(pane);
            }
            let ps = self.pane_entry(pane, size);
            ps.window = Some(window);
            ps.term.resize(size);
        }
        let live: Vec<PaneId> = self
            .windows
            .values()
            .filter_map(|w| w.layout.as_ref())
            .flat_map(|l| l.panes().into_iter().map(|(p, _)| p))
            .collect();
        self.panes.retain(|p, _| live.contains(p));
        if !new.is_empty() {
            // Fetch cursor/modes and contents of new panes.
            self.send_req(Command(format!("list-panes -s -F '{PANE_FMT}'")), Req::ListPanes);
        }
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Output { pane, data } | Event::ExtendedOutput { pane, data, .. } => {
                let ps = self.pane_entry(pane, Size { cols: 80, rows: 24 });
                if !ps.capturing {
                    crate::profile::output_arrived();
                    ps.term.feed(&data);
                    ps.cache.clear();
                    let n = ps.term.take_notifications();
                    if let Some(clip) = n.clipboard {
                        self.message = Some(format!("copied {} chars (OSC 52)", clip.len()));
                    }
                }
            }
            Event::Pause(pane) => self.send_req(Command::continue_pane(pane), Req::Ignore),
            Event::LayoutChange { window, layout, visible, zoomed } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    w.layout = Some(layout);
                    w.visible = visible;
                    w.zoomed = zoomed;
                    self.apply_layouts();
                } else {
                    self.refresh_windows();
                }
            }
            Event::WindowAdd(_) | Event::WindowClose(_) | Event::UnlinkedWindowClose(_) => {
                self.refresh_windows()
            }
            Event::WindowRenamed { window, name } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    w.name = name;
                }
            }
            Event::WindowPaneChanged { window, pane } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    w.active_pane = Some(pane);
                }
            }
            Event::SessionWindowChanged { window, .. } => self.active_window = Some(window),
            Event::SessionChanged { name, .. } if name != self.session_name => {
                // Switched to another session (e.g. `switch-client`): rebuild everything.
                self.session_name = name;
                self.windows.clear();
                self.panes.clear();
                self.refresh_windows();
                self.send_req(Command(format!("list-panes -s -F '{PANE_FMT}'")), Req::ListPanes);
            }
            Event::SessionRenamed { name, .. } => self.session_name = name,
            Event::Message(m) | Event::ConfigError(m) => self.message = Some(m),
            Event::SessionsChanged => self.sessions_changed = true,
            Event::Exit(reason) => {
                self.clean_exit = true;
                self.closed(reason.unwrap_or_else(|| "session ended".into()));
            }
            _ => {}
        }
    }
}

/// Events that change pane positions, the visible window, the active pane or the
/// session state, i.e. require re-rendering every pane. Everything else (output,
/// renames shown in tabs, status messages, ...) doesn't.
fn affects_layout(e: &Event) -> bool {
    matches!(
        e,
        Event::LayoutChange { .. }
            | Event::WindowAdd(_)
            | Event::WindowClose(_)
            | Event::UnlinkedWindowClose(_)
            | Event::WindowPaneChanged { .. }
            | Event::SessionWindowChanged { .. }
            | Event::SessionChanged { .. }
            | Event::Exit(_)
    )
}

fn version_ok(v: &str) -> bool {
    // "3.2a", "3.4", "next-3.5", "master"
    let v = v.trim_start_matches(|c: char| !c.is_ascii_digit());
    let mut parts = v.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty());
    let major: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(99);
    let minor: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor) >= MIN_TMUX
}

#[cfg(test)]
impl Session {
    /// An attached session with one window using `layout` (for widget tests).
    pub fn with_layout(layout: &str) -> Self {
        let mut s = Session::new(Spec { id: 1, host: "local".into(), session: "t".into() });
        s.status = Status::Attached;
        let w = WindowId(0);
        let layout = Layout::parse(layout).unwrap();
        let first = layout.panes()[0].0;
        s.windows.insert(
            w,
            Window {
                id: w,
                index: 0,
                name: "w".into(),
                visible: Some(layout.clone()),
                layout: Some(layout),
                zoomed: false,
                active_pane: Some(first),
                synchronized: false,
            },
        );
        s.active_window = Some(w);
        s.apply_layouts();
        s
    }

    pub fn feed_pane(&mut self, pane: PaneId, bytes: &[u8]) {
        self.panes.get_mut(&pane).unwrap().term.feed(bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(version_ok("3.2a"));
        assert!(version_ok("3.4"));
        assert!(version_ok("next-3.6"));
        assert!(!version_ok("3.1c"));
        assert!(!version_ok("2.9"));
        assert!(version_ok("master"));
    }

    /// End-to-end against a real tmux server on a separate socket (skipped
    /// without tmux). Set `MUXHARBOR_TEST_HOST=<ssh host>` to run it over SSH.
    #[cfg(unix)]
    #[test]
    fn live_session() {
        use std::io::{Read, Write};
        use std::process::{Command as Proc, Stdio};
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let host = std::env::var("MUXHARBOR_TEST_HOST").ok();
        let sock = format!("muxharbor-test-{}", std::process::id());
        // Builds `tmux -L <sock> <args>`, locally or through ssh.
        let tmux_cmd = |args: &[&str]| -> Proc {
            let base = ["-L", sock.as_str(), "-f", "/dev/null"];
            match &host {
                None => {
                    let mut c = Proc::new("tmux");
                    c.args(base).args(args);
                    c
                }
                Some(h) => {
                    let q = |a: &str| format!("'{}'", a.replace('\'', r"'\''"));
                    let line: Vec<String> = base.iter().chain(args).map(|a| q(a)).collect();
                    let mut c = Proc::new("ssh");
                    c.args(["-T", "-o", "BatchMode=yes", "-o", "RemoteCommand=none", "-o", "RequestTTY=no", h, "--"]).arg(format!("tmux {}", line.join(" ")));
                    c
                }
            }
        };
        let tmux = |args: &[&str]| tmux_cmd(args).stdout(Stdio::null()).stderr(Stdio::null()).status();
        if !matches!(tmux(&["-V"]), Ok(st) if st.success()) {
            eprintln!("tmux not available; skipping");
            return;
        }
        tmux(&["new-session", "-d", "-s", "t", "-x", "80", "-y", "24"]).unwrap();
        tmux(&["send-keys", "-t", "t", "echo PRE''SEED", "Enter"]).unwrap();
        std::thread::sleep(Duration::from_millis(800));

        let mut child = tmux_cmd(&["-C", "attach-session", "-t", "t"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        std::thread::spawn(move || {
            while let Some(b) = cmd_rx.blocking_recv() {
                if stdin.write_all(&b).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let (data_tx, data_rx) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 || data_tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });

        let mut s = Session::new(Spec { id: 1, host: "local".into(), session: "t".into() });
        s.set_client_size(101, 30);
        s.connected(tx);
        let pump_until = |s: &mut Session, what: &str, cond: &dyn Fn(&Session) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !cond(s) {
                assert!(Instant::now() < deadline, "timeout waiting for {what}; message={:?}", s.message);
                if let Ok(d) = data_rx.recv_timeout(Duration::from_millis(100)) {
                    s.data(&d);
                }
            }
        };
        let screen = |s: &Session| {
            s.active_pane().and_then(|p| s.panes.get(&p)).map(|p| p.term.screen_text()).unwrap_or_default()
        };

        // Initial sync: window list, pane content seeded from capture-pane, size applied.
        pump_until(&mut s, "seeded content", &|s| screen(s).contains("PRESEED"));
        pump_until(&mut s, "client size", &|s| {
            s.active_pane().and_then(|p| s.panes.get(&p)).is_some_and(|p| p.term.size().cols == 101)
        });
        assert_eq!(s.windows.len(), 1);
        assert!(s.prefix.is_some());
        assert!(!s.prefix_table.0.is_empty());

        // Typing goes through send-keys -H and comes back as %output; it must only
        // re-render the pane itself, not invalidate the whole window per keystroke.
        // Let the attach phase settle (resize → layout change, captures), then measure.
        let settle = Instant::now() + Duration::from_millis(700);
        pump_until(&mut s, "settled", &|s| s.pending.is_empty() && Instant::now() > settle);
        let before = s.invalidations;
        s.send_bytes(b"echo HELLO-$((6*7))\r");
        pump_until(&mut s, "echo output", &|s| screen(s).contains("HELLO-42") && s.pending.is_empty());
        assert_eq!(s.invalidations, before, "keystroke replies/output must not re-render all panes");

        // Split: layout-change creates a second pane, sizes follow the layout.
        let first = s.active_pane().unwrap();
        s.run(Command::split(first, true));
        pump_until(&mut s, "split", &|s| s.panes.len() == 2);
        let widths: u16 = s.panes.values().map(|p| p.term.size().cols).sum();
        assert_eq!(widths, 100, "two panes plus a 1-column border fill 101 columns");
        let second = *s.panes.keys().find(|p| **p != first).unwrap();
        pump_until(&mut s, "new pane active", &|s| s.active_pane() == Some(second));

        // Divider drag → resize-pane -x: the layout follows.
        s.run(Command::resize_pane(first, Some(30), None));
        pump_until(&mut s, "resize", &|s| s.panes.get(&first).is_some_and(|p| p.term.size().cols == 30));
        assert_eq!(s.panes.get(&second).unwrap().term.size().cols, 70);

        // Focus back via select-pane.
        s.focus_pane(first);
        pump_until(&mut s, "focus change", &|s| s.active_pane() == Some(first));

        // A failing user command surfaces in the status message.
        s.run(Command::raw("no-such-command"));
        pump_until(&mut s, "error message", &|s| {
            s.message.as_deref().is_some_and(|m| m.contains("no-such-command"))
        });

        s.run(Command::kill_session());
        pump_until(&mut s, "exit", &|s| !s.is_open());
        let _ = child.wait();
        let _ = tmux(&["kill-server"]);
    }
}
