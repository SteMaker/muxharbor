//! Muxharbor: a native GUI for local and remote (SSH) tmux sessions using tmux
//! control mode. tmux windows are tabs, panes are drawn natively.

// Release builds on Windows are GUI apps: no console window behind them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod conn;
mod field_keys;
mod hosts;
mod keymap;
mod panes;
mod profile;
mod session;

use config::Config;
use conn::{ConnEvent, Spec};
use field_keys::{field_keys, FieldKey};
use hosts::RemoteSession;
use std::collections::HashMap;
use iced::keyboard::{self, key::Named, Key, Modifiers};
use iced::widget::{
    button, column, container, operation, row, rule, scrollable, space, text, text_input, tooltip,
    Id,
};
use iced::{Element, Fill, Subscription, Task, Theme};
use keymap::KeyName;
use panes::{Metrics, PanesView};
use session::{Session, Status};
use term_core::alacritty_terminal::term::TermMode;
use term_core::palette;
use tmux_control::{Command, PaneId, Split, WindowId};

const COMMAND_BAR: &str = "command-bar";
const MACHINE_FIELD: &str = "machine-field";
const SESSION_FIELD: &str = "session-field";

fn main() -> iced::Result {
    select_display_backend();
    iced::application(App::new, App::update, App::view)
        .title(App::title)
        .settings(iced::Settings { id: Some("muxharbor".into()), ..Default::default() })
        .window(window_settings(valid_zoom(Config::load().zoom)))
        .subscription(App::subscription)
        .theme(|_: &App| Theme::Dark)
        .scale_factor(App::zoom)
        .run()
}

/// Choose X11 or Wayland before the windowing system starts.
///
/// `MUXHARBOR_BACKEND=x11|wayland` forces one. Otherwise, under WSLg we prefer
/// X11: there the window gets a server-side frame (shown as a normal Windows
/// window with native resize borders and cursors), whereas on WSLg's Wayland
/// the window draws its own thin frame and no cursor theme is installed, so
/// resizing is hard to grab and the cursor doesn't change.
fn select_display_backend() {
    #[cfg(target_os = "linux")]
    {
        let forced = std::env::var("MUXHARBOR_BACKEND").unwrap_or_default().to_ascii_lowercase();
        let has_x11 = std::env::var_os("DISPLAY").is_some();
        let prefer_x11 = match forced.as_str() {
            "x11" => true,
            "wayland" => false,
            _ => is_wsl(),
        };
        if prefer_x11 && has_x11 {
            // Read only by winit at startup; no other threads exist yet.
            std::env::remove_var("WAYLAND_DISPLAY");
            // Without Xft.dpi, winit derives a scale factor per monitor from its
            // physical size. WSLg reports bogus sizes (0 mm for some screens), so the
            // window would grow or shrink when moved between identical screens.
            // Use one factor everywhere; WINIT_X11_SCALE_FACTOR still overrides it.
            if is_wsl() && std::env::var_os("WINIT_X11_SCALE_FACTOR").is_none() {
                std::env::set_var("WINIT_X11_SCALE_FACTOR", "1");
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn is_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|r| r.to_ascii_lowercase().contains("microsoft"))
}

/// `zoom` scales the whole content, the window size included; divide it out so
/// the window always opens at the same size on screen.
fn window_settings(zoom: f32) -> iced::window::Settings {
    iced::window::Settings {
        size: iced::Size::new(1200.0 / zoom, 760.0 / zoom),
        icon: iced::window::icon::from_rgba(include_bytes!("../../../assets/muxharbor-128.rgba").to_vec(), 128, 128).ok(),
        // Application ID (Wayland) / WM_CLASS (X11), used by Linux desktops
        // for window grouping and matching the .desktop file.
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "muxharbor".into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Act {
    SplitRight,
    SplitDown,
    NewWindow,
    Zoom,
    ClosePane,
    CloseWindow,
    NextLayout,
    ToggleSync,
    Detach,
    PrevWindow,
    NextWindow,
}

/// Local text selection in a pane (cells relative to the visible area).
#[derive(Debug, Clone, Copy)]
pub enum Sel {
    Start { row: u16, col: u16, right: bool, clicks: u8 },
    Update { row: u16, col: u16, right: bool },
    End,
}

#[derive(Debug, Clone)]
pub enum Message {
    Conn(u64, ConnEvent),
    NewHost(String),
    NewName(String),
    Connect,
    SelectSession(u64),
    DetachSession(u64),
    KillSession(u64),
    RemoveSession(u64),
    Reconnect(u64),
    /// Re-read the list of tmux sessions running on a host.
    RefreshHost(String),
    HostListed(String, Result<Vec<RemoteSession>, String>),
    AttachRemote(String, String),
    KillRemote(String, String),
    RemoteKilled(String, Result<(), String>),
    ForgetHost(String),
    SelectWindow(WindowId),
    Act(Act),
    FocusPane(PaneId),
    ScrollPane(PaneId, i32),
    /// Raw bytes for a specific pane (mouse reports).
    PaneInput(PaneId, Vec<u8>),
    Select(PaneId, Sel),
    /// Divider drag: new width (LeftRight) or height (TopBottom) of the cell containing the pane.
    ResizePane(PaneId, Split, u16),
    MiddleClick(PaneId),
    Copy,
    GridResized(u16, u16),
    /// Zoom in (> 0), out (< 0) one step, or back to 100 % (0).
    Zoom(i32),
    Key(keyboard::Event),
    FieldKey(FieldKey),
    Paste(Option<String>),
    CommandInput(String),
    CommandSubmit,
}

struct App {
    sessions: Vec<Session>,
    active: Option<u64>,
    next_id: u64,
    new_host: String,
    new_name: String,
    command: String,
    prefix_mode: bool,
    metrics: Metrics,
    palette: palette::Theme,
    grid: Option<(u16, u16)>,
    config: Config,
    /// Sessions running on each known host (from `tmux list-sessions`).
    host_lists: HashMap<String, HostList>,
}

#[derive(Default)]
struct HostList {
    loading: bool,
    sessions: Vec<RemoteSession>,
    error: Option<String>,
}

/// "" and "local" both mean this machine.
fn canonical_host(h: &str) -> String {
    let h = h.trim();
    if h.is_empty() { "local".into() } else { h.to_owned() }
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let mut app = App {
            sessions: Vec::new(),
            active: None,
            next_id: 1,
            new_host: "local".into(),
            new_name: "main".into(),
            command: String::new(),
            prefix_mode: false,
            metrics: Metrics::new(14.0),
            palette: palette::Theme::default(),
            grid: None,
            config: Config::load(),
            host_lists: HashMap::new(),
        };
        // `muxharbor [HOST [SESSION]]` connects right away.
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let Some(host) = args.first() {
            let name = args.get(1).cloned().unwrap_or_else(|| "main".into());
            app.open(host.clone(), name);
        }
        // List what's running on every known host, so sessions can be re-attached.
        let hosts = app.config.hosts.clone();
        let refresh = Task::batch(hosts.into_iter().map(|h| app.refresh_host(h)));
        (app, refresh)
    }

    fn refresh_host(&mut self, host: String) -> Task<Message> {
        self.host_lists.entry(host.clone()).or_default().loading = true;
        let h = host.clone();
        Task::perform(hosts::list_sessions(h), move |r| Message::HostListed(host.clone(), r))
    }

    /// Hosts to show: remembered ones plus any with an open session.
    fn known_hosts(&self) -> Vec<String> {
        let mut v = self.config.hosts.clone();
        for s in &self.sessions {
            let h = canonical_host(&s.spec.host);
            if !v.contains(&h) {
                v.push(h);
            }
        }
        v
    }

    /// Remove sessions that tmux ended cleanly (detach / kill) and refresh
    /// their hosts' lists; also refresh when a server reports session changes.
    fn after_session_events(&mut self) -> Task<Message> {
        let mut refresh = Vec::new();
        for s in &mut self.sessions {
            if s.sessions_changed || s.clean_exit {
                s.sessions_changed = false;
                refresh.push(canonical_host(&s.spec.host));
            }
        }
        let before = self.sessions.len();
        self.sessions.retain(|s| !s.clean_exit);
        if self.sessions.len() != before && !self.sessions.iter().any(|s| Some(s.spec.id) == self.active) {
            self.active = self.sessions.last().map(|s| s.spec.id);
        }
        refresh.sort();
        refresh.dedup();
        Task::batch(refresh.into_iter().map(|h| self.refresh_host(h)))
    }

    fn title(&self) -> String {
        match self.session() {
            Some(s) => format!("{} — Muxharbor", s.spec.label()),
            None => "Muxharbor".into(),
        }
    }

    fn session(&self) -> Option<&Session> {
        self.sessions.iter().find(|s| Some(s.spec.id) == self.active)
    }

    fn session_mut(&mut self) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| Some(s.spec.id) == self.active)
    }

    fn by_id(&mut self, id: u64) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.spec.id == id)
    }

    fn open(&mut self, host: String, session: String) {
        let host = canonical_host(&host);
        // Focus an already open session instead of attaching twice.
        if let Some(s) = self.sessions.iter().find(|s| s.is_open() && s.spec.host == host && s.session_name == session) {
            self.active = Some(s.spec.id);
            return;
        }
        if self.config.add_host(&host) {
            if let Err(e) = self.config.save() {
                eprintln!("muxharbor: could not save config: {e}");
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut s = Session::new(Spec { id, host, session });
        if let Some((c, r)) = self.grid {
            s.set_client_size(c, r);
        }
        self.sessions.push(s);
        self.active = Some(id);
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Conn(id, ev) => {
                if let Some(s) = self.by_id(id) {
                    match ev {
                        ConnEvent::Ready(tx) => s.connected(tx),
                        ConnEvent::Data(d) => {
                            let _t = profile::Timer::new("data");
                            s.data(&d)
                        }
                        ConnEvent::Closed(reason) => {
                            if s.is_open() {
                                s.closed(reason)
                            }
                        }
                    }
                }
                return self.after_session_events();
            }
            Message::RefreshHost(h) => return self.refresh_host(h),
            Message::HostListed(h, result) => {
                let list = self.host_lists.entry(h).or_default();
                list.loading = false;
                match result {
                    Ok(sessions) => {
                        list.sessions = sessions;
                        list.error = None;
                    }
                    Err(e) => list.error = Some(e),
                }
            }
            Message::AttachRemote(h, name) => self.open(h, name),
            Message::KillRemote(h, name) => {
                let host = h.clone();
                return Task::perform(hosts::kill_session(h, name), move |r| Message::RemoteKilled(host.clone(), r));
            }
            Message::RemoteKilled(h, result) => {
                if let Err(e) = result {
                    self.host_lists.entry(h.clone()).or_default().error = Some(e);
                }
                return self.refresh_host(h);
            }
            Message::ForgetHost(h) => {
                // Drop disconnected entries of that host too (open ones keep it listed).
                self.sessions.retain(|s| s.is_open() || canonical_host(&s.spec.host) != h);
                if !self.sessions.iter().any(|s| Some(s.spec.id) == self.active) {
                    self.active = self.sessions.last().map(|s| s.spec.id);
                }
                self.config.remove_host(&h);
                if let Err(e) = self.config.save() {
                    eprintln!("muxharbor: could not save config: {e}");
                }
                self.host_lists.remove(&h);
            }
            Message::NewHost(h) => self.new_host = h,
            Message::NewName(n) => self.new_name = n,
            Message::Connect => {
                let name = self.new_name.trim();
                let name = if name.is_empty() { "main" } else { name };
                self.open(self.new_host.trim().to_owned(), name.to_owned());
            }
            Message::SelectSession(id) => {
                self.active = Some(id);
                self.prefix_mode = false;
                let grid = self.grid;
                if let Some(s) = self.session_mut() {
                    s.invalidate();
                    if let Some((c, r)) = grid {
                        s.set_client_size(c, r);
                    }
                }
            }
            Message::DetachSession(id) => {
                if let Some(s) = self.by_id(id) {
                    s.run(Command::detach());
                }
            }
            Message::KillSession(id) => {
                if let Some(s) = self.by_id(id) {
                    s.run(Command::kill_session());
                }
            }
            Message::RemoveSession(id) => {
                self.sessions.retain(|s| s.spec.id != id);
                if self.active == Some(id) {
                    self.active = self.sessions.first().map(|s| s.spec.id);
                }
            }
            Message::Reconnect(id) => {
                if let Some(pos) = self.sessions.iter().position(|s| s.spec.id == id) {
                    let old = self.sessions.remove(pos);
                    self.open(old.spec.host, old.session_name);
                }
            }
            Message::SelectWindow(w) => {
                if let Some(s) = self.session_mut() {
                    s.run(Command::select_window(w));
                }
            }
            Message::Act(a) => return self.act(a),
            Message::FocusPane(p) => {
                if let Some(s) = self.session_mut() {
                    s.focus_pane(p);
                }
                return operation::focus(Id::new("none"));
            }
            Message::ScrollPane(p, lines) => {
                if let Some(s) = self.session_mut() {
                    if let Some(ps) = s.panes.get_mut(&p) {
                        if ps.term.mode().contains(TermMode::ALT_SCREEN) {
                            // Let full-screen apps scroll themselves (arrow keys like most terminals).
                            let key = if lines > 0 { b"\x1b[A" } else { b"\x1b[B" };
                            let bytes = key.repeat(lines.unsigned_abs() as usize);
                            s.focus_pane(p);
                            s.run(Command::send_bytes(p, &bytes));
                        } else {
                            ps.term.scroll(lines);
                            ps.cache.clear();
                        }
                    }
                }
            }
            Message::PaneInput(p, bytes) => {
                if let Some(s) = self.session_mut() {
                    s.focus_pane(p);
                    s.run(Command::send_bytes(p, &bytes));
                }
            }
            Message::Select(p, sel) => return self.select(p, sel),
            Message::ResizePane(p, split, size) => {
                if let Some(s) = self.session_mut() {
                    let (w, h) = match split {
                        Split::LeftRight => (Some(size), None),
                        Split::TopBottom => (None, Some(size)),
                    };
                    s.run(Command::resize_pane(p, w, h));
                }
            }
            Message::MiddleClick(p) => {
                if let Some(s) = self.session_mut() {
                    s.focus_pane(p);
                }
                return iced::clipboard::read().map(Message::Paste);
            }
            Message::Copy => {
                if let Some(text) = self.selected_text() {
                    return iced::clipboard::write(text);
                }
            }
            Message::Zoom(dir) => self.set_zoom(zoom_step(self.zoom(), dir)),
            Message::GridResized(c, r) => {
                self.grid = Some((c, r));
                if let Some(s) = self.session_mut() {
                    s.set_client_size(c, r);
                }
            }
            Message::Key(keyboard::Event::KeyPressed { key, modified_key, modifiers, text, .. }) => {
                if let Some(dir) = zoom_key(&key, modifiers) {
                    return self.update(Message::Zoom(dir));
                }
                return self.key(keymap::effective_key(key, modified_key), modifiers, text.as_deref());
            }
            Message::Key(_) => {}
            Message::FieldKey(k) => return self.field_key(k),
            Message::Paste(Some(t)) => self.paste(&t),
            Message::Paste(None) => {}
            Message::CommandInput(c) => self.command = c,
            Message::CommandSubmit => {
                let cmd = std::mem::take(&mut self.command);
                if !cmd.trim().is_empty() {
                    if let Some(s) = self.session_mut() {
                        s.run(Command::raw(cmd.trim()));
                    }
                }
                return operation::focus(Id::new("none"));
            }
        }
        Task::none()
    }

    /// Zoom of the whole window, 1.0 = 100 %.
    fn zoom(&self) -> f32 {
        valid_zoom(self.config.zoom)
    }

    fn set_zoom(&mut self, zoom: f32) {
        let zoom = (zoom != 1.0).then_some(zoom);
        if zoom != self.config.zoom {
            self.config.zoom = zoom;
            if let Err(e) = self.config.save() {
                eprintln!("muxharbor: could not save config: {e}");
            }
        }
    }

    fn act(&mut self, a: Act) -> Task<Message> {
        let Some(s) = self.session_mut() else { return Task::none() };
        let pane = s.active_pane();
        let window = s.active_window;
        let cmd = match (a, pane, window) {
            (Act::SplitRight, Some(p), _) => Command::split(p, true),
            (Act::SplitDown, Some(p), _) => Command::split(p, false),
            (Act::NewWindow, ..) => Command::new_window(None),
            (Act::Zoom, Some(p), _) => Command::zoom(p),
            (Act::ClosePane, Some(p), _) => Command::kill_pane(p),
            (Act::CloseWindow, _, Some(w)) => Command::kill_window(w),
            (Act::NextLayout, _, Some(w)) => Command(format!("next-layout -t {w}")),
            (Act::ToggleSync, _, Some(w)) => {
                let on = s.windows.get_mut(&w).map(|win| {
                    win.synchronized = !win.synchronized;
                    win.synchronized
                });
                Command::synchronize_panes(w, on.unwrap_or(false))
            }
            (Act::Detach, ..) => Command::detach(),
            (Act::PrevWindow, ..) => Command::raw("previous-window"),
            (Act::NextWindow, ..) => Command::raw("next-window"),
            _ => return Task::none(),
        };
        s.run(cmd);
        Task::none()
    }

    /// A key the focused text field has no use for: Tab moves between the fields of
    /// the "New session" form, app shortcuts work, anything else is dropped. It
    /// must not end up in the terminal.
    fn field_key(&mut self, FieldKey { field, key, modifiers }: FieldKey) -> Task<Message> {
        if let Some(dir) = zoom_key(&key, modifiers) {
            return self.update(Message::Zoom(dir));
        }
        if let Key::Named(Named::Tab) = key {
            // Two fields, so Tab and Shift+Tab both go to the other one.
            return if field == Some(Id::new(MACHINE_FIELD)) {
                operation::focus(Id::new(SESSION_FIELD))
            } else if field == Some(Id::new(SESSION_FIELD)) {
                operation::focus(Id::new(MACHINE_FIELD))
            } else {
                Task::none()
            };
        }
        self.app_shortcut(&key, modifiers).unwrap_or_else(Task::none)
    }

    /// App shortcuts: Ctrl+Shift+<key>.
    fn app_shortcut(&mut self, key: &Key, mods: Modifiers) -> Option<Task<Message>> {
        if mods.control() && mods.shift() {
            let act = match key {
                Key::Character(c) => match c.to_lowercase().as_str() {
                    "d" => Some(Act::SplitRight),
                    "e" => Some(Act::SplitDown),
                    "t" => Some(Act::NewWindow),
                    "w" => Some(Act::ClosePane),
                    "z" => Some(Act::Zoom),
                    "v" => return Some(iced::clipboard::read().map(Message::Paste)),
                    "c" => return Some(self.update(Message::Copy)),
                    "p" => return Some(operation::focus(Id::new(COMMAND_BAR))),
                    "l" if profile::enabled() => {
                        profile::mark();
                        return Some(Task::none());
                    }
                    _ => None,
                },
                Key::Named(Named::PageUp) => Some(Act::PrevWindow),
                Key::Named(Named::PageDown) => Some(Act::NextWindow),
                _ => None,
            };
            return act.map(|a| self.act(a));
        }
        None
    }

    fn key(&mut self, key: Key, mods: Modifiers, text: Option<&str>) -> Task<Message> {
        // App shortcuts never reach the terminal.
        if let Some(task) = self.app_shortcut(&key, mods) {
            return task;
        }
        // Local scrollback.
        if mods.shift() && !mods.control() {
            if let Key::Named(n @ (Named::PageUp | Named::PageDown)) = &key {
                if let Some(s) = self.session_mut() {
                    if let Some(p) = s.active_pane() {
                        let rows = s.panes.get(&p).map(|ps| ps.term.size().rows as i32).unwrap_or(10);
                        let delta = if *n == Named::PageUp { rows - 1 } else { 1 - rows };
                        if let Some(ps) = s.panes.get_mut(&p) {
                            ps.term.scroll(delta);
                            ps.cache.clear();
                        }
                    }
                }
                return Task::none();
            }
        }

        let prefix_mode = self.prefix_mode;
        let Some(s) = self.session_mut() else { return Task::none() };
        if !s.is_open() {
            return Task::none();
        }
        let name = keymap::tmux_key_name(&key, mods);

        if prefix_mode {
            if matches!(key, Key::Named(Named::Shift | Named::Control | Named::Alt | Named::Super)) {
                return Task::none();
            }
            let binding = name.as_ref().and_then(|n| s.prefix_table.get(n)).map(str::to_owned);
            self.prefix_mode = false;
            return match binding {
                Some(cmd) => self.run_binding(&cmd),
                None => Task::none(),
            };
        }
        if let (Some(n), Some(p)) = (&name, &s.prefix) {
            if n == p {
                self.prefix_mode = true;
                return Task::none();
            }
        }
        if let Some(cmd) = name.as_ref().and_then(|n| s.root_table.get(n)).map(str::to_owned) {
            return self.run_binding(&cmd);
        }
        let app_cursor = s
            .active_pane()
            .and_then(|p| s.panes.get(&p))
            .is_some_and(|ps| ps.term.mode().contains(TermMode::APP_CURSOR));
        if let Some(bytes) = keymap::encode(&key, text, mods, app_cursor) {
            if !bytes.is_empty() {
                profile::key_sent();
                s.send_bytes(&bytes);
            }
        }
        Task::none()
    }

    /// Execute a command bound to a key on the server, handling the ones that
    /// need tmux's own (non-existent in control mode) client UI.
    fn run_binding(&mut self, cmd: &str) -> Task<Message> {
        let Some(s) = self.session_mut() else { return Task::none() };
        let verb = cmd.split_whitespace().next().unwrap_or("");
        match verb {
            "send-prefix" => {
                if let Some(bytes) = s.prefix.as_ref().and_then(prefix_bytes) {
                    s.send_bytes(&bytes);
                }
            }
            "command-prompt" => {
                self.command = if cmd.contains("rename-window") {
                    "rename-window ".into()
                } else if cmd.contains("rename-session") {
                    "rename-session ".into()
                } else if cmd.contains("new-window") || cmd.contains("select-window") {
                    "select-window -t ".into()
                } else {
                    String::new()
                };
                return operation::focus(Id::new(COMMAND_BAR));
            }
            "confirm-before" | "confirm" => {
                if let Some(inner) = confirm_inner(cmd) {
                    s.run(Command::raw(&inner));
                }
            }
            "copy-mode" => {
                s.message = Some("Scrollback: mouse wheel or Shift+PageUp/PageDown".into());
            }
            "choose-tree" | "choose-session" | "choose-window" | "choose-client" | "choose-buffer" => {
                s.message = Some("Use the sidebar and tabs to switch sessions and windows".into());
            }
            "display-panes" | "display-menu" | "display-popup" | "list-keys" | "show-messages"
            | "customize-mode" | "clock-mode" => {
                s.message = Some(format!("'{verb}' is not available in the GUI"));
            }
            _ => s.run(Command::raw(cmd)),
        }
        Task::none()
    }

    /// Local selection handling; finishing a selection copies it to the clipboard.
    fn select(&mut self, pane: PaneId, sel: Sel) -> Task<Message> {
        let Some(s) = self.session_mut() else { return Task::none() };
        match sel {
            Sel::Start { row, col, right, clicks } => {
                s.focus_pane(pane);
                // Only one selection at a time.
                for (id, ps) in s.panes.iter_mut() {
                    if *id != pane && ps.term.has_selection() {
                        ps.term.clear_selection();
                        ps.cache.clear();
                    }
                }
                if let Some(ps) = s.panes.get_mut(&pane) {
                    ps.term.start_selection(row, col, right, clicks);
                    ps.cache.clear();
                }
                // Clicking the terminal takes focus away from text inputs.
                return operation::focus(Id::new("none"));
            }
            Sel::Update { row, col, right } => {
                if let Some(ps) = s.panes.get_mut(&pane) {
                    ps.term.update_selection(row, col, right);
                    ps.cache.clear();
                }
            }
            Sel::End => {
                let text = s.panes.get(&pane).and_then(|ps| ps.term.selection_text());
                if let Some(text) = text {
                    s.message = Some(format!("copied {} characters", text.chars().count()));
                    return iced::clipboard::write(text);
                }
                if let Some(ps) = s.panes.get_mut(&pane) {
                    ps.term.clear_selection();
                    ps.cache.clear();
                }
            }
        }
        Task::none()
    }

    fn selected_text(&self) -> Option<String> {
        self.session()?.panes.values().find_map(|ps| ps.term.selection_text())
    }

    fn paste(&mut self, t: &str) {
        let Some(s) = self.session_mut() else { return };
        let Some(p) = s.active_pane() else { return };
        let bracketed = s.panes.get(&p).is_some_and(|ps| ps.term.mode().contains(TermMode::BRACKETED_PASTE));
        let mut bytes = Vec::new();
        if bracketed {
            bytes.extend_from_slice(b"\x1b[200~");
        }
        bytes.extend(t.replace("\r\n", "\r").replace('\n', "\r").bytes());
        if bracketed {
            bytes.extend_from_slice(b"\x1b[201~");
        }
        for chunk in bytes.chunks(2048) {
            s.send_bytes(chunk);
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let conns = self
            .sessions
            .iter()
            .filter(|s| s.is_open())
            .map(|s| Subscription::run_with(s.spec.clone(), conn::connect).map(|(id, ev)| Message::Conn(id, ev)));
        Subscription::batch(conns.chain([keyboard::listen().map(Message::Key)]))
    }

    // ---- view --------------------------------------------------------------

    fn view(&self) -> Element<'_, Message> {
        field_keys(row![self.sidebar(), rule::vertical(1), self.main_area()], Message::FieldKey).into()
    }

    fn sidebar(&self) -> Element<'_, Message> {
        let small = |t: &'static str| text(t).size(12);
        let mut list = column![text("Sessions").size(18)].spacing(10);
        for host in self.known_hosts() {
            let listing = self.host_lists.get(&host);
            let open: Vec<&Session> = self.sessions.iter().filter(|s| canonical_host(&s.spec.host) == host).collect();
            let title = if conn::is_local(&host) { "local".to_owned() } else { host.clone() };
            let title = text(title).size(15).width(Fill).wrapping(iced::widget::text::Wrapping::WordOrGlyph);
            let mut header = row![title].spacing(2).align_y(iced::Alignment::Center);
            header = header.push(tip(
                button(small("Refresh")).on_press(Message::RefreshHost(host.clone())).style(button::text).padding([2, 4]),
                "List the tmux sessions running on this host",
            ));
            if !open.iter().any(|s| s.is_open()) {
                header = header.push(tip(
                    button(small("Forget")).on_press(Message::ForgetHost(host.clone())).style(button::text).padding([2, 4]),
                    "Remove this host from the list (sessions keep running)",
                ));
            }
            let mut group = column![header].spacing(4);

            // Sessions open in this app.
            for s in &open {
                group = group.push(self.open_session_entry(s));
            }
            // Other sessions running on the host.
            if let Some(l) = listing {
                for rs in &l.sessions {
                    if open.iter().any(|s| s.is_open() && s.session_name == rs.name) {
                        continue;
                    }
                    let state = match rs.attached {
                        0 => format!("{} win · detached", rs.windows),
                        n => format!("{} win · attached elsewhere ({n})", rs.windows),
                    };
                    let name = rs.name.clone();
                    group = group.push(
                        column![
                            text(format!("○ {}", rs.name)).size(14),
                            row![
                                text(state).size(11),
                                space::horizontal(),
                                tip(
                                    button(text("Attach").size(12)).padding([2, 8]).on_press(Message::AttachRemote(host.clone(), name.clone())),
                                    "Open this session here",
                                ),
                                tip(
                                    button(text("Kill").size(12))
                                        .padding([2, 8])
                                        .on_press(Message::KillRemote(host.clone(), name))
                                        .style(button::danger),
                                    "Terminate the tmux session and all its programs",
                                ),
                            ]
                            .spacing(4),
                        ]
                        .spacing(2),
                    );
                }
                if l.loading {
                    group = group.push(text("checking…").size(11));
                } else if l.sessions.is_empty() && open.is_empty() && l.error.is_none() {
                    group = group.push(text("no tmux sessions running").size(11));
                }
                // A disconnected entry already shows the (same) connection error.
                let entry_shows_error = open.iter().any(|s| !s.is_open());
                if let (Some(e), false) = (&l.error, entry_shows_error) {
                    group = group.push(text(e.clone()).size(11).style(text::danger));
                }
            }
            list = list.push(group);
        }
        if self.known_hosts().is_empty() {
            list = list.push(text("No hosts yet — connect below.").size(12));
        }
        let label = |t: &'static str, hint: &'static str| row![text(t).size(13), info(hint)].spacing(6).align_y(iced::Alignment::Center);
        let form = column![
            text("New session").size(16),
            label(
                "Machine",
                "The computer to run the tmux session on.\n\n\
                 Enter an SSH host name or alias from ~/.ssh/config, an IP address, or user@host. \
                 Muxharbor connects with ssh using your SSH keys or ssh-agent.\n\n\
                 Enter \"local\" for this computer (on Windows: tmux inside WSL).",
            ),
            text_input("e.g. myserver, user@10.0.0.5, local", &self.new_host)
                .id(Id::new(MACHINE_FIELD))
                .on_input(Message::NewHost)
                .size(13),
            label(
                "Session name",
                "Name of the tmux session.\n\n\
                 If a session with this name is already running on the machine, Muxharbor attaches to it; \
                 otherwise a new session is started.",
            ),
            text_input("e.g. work", &self.new_name)
                .id(Id::new(SESSION_FIELD))
                .on_input(Message::NewName)
                .on_submit(Message::Connect)
                .size(13),
            tip_at(
                button(text("Start or attach")).on_press(Message::Connect).width(Fill),
                "Open the session in Muxharbor; it keeps running on the machine when you close the app",
                tooltip::Position::Top,
            ),
        ]
        .spacing(6);
        container(column![scrollable(list).height(Fill), rule::horizontal(1), form].spacing(10))
            .padding(10)
            .width(250)
            .height(Fill)
            .into()
    }

    fn open_session_entry<'a>(&'a self, s: &'a Session) -> Element<'a, Message> {
        let id = s.spec.id;
        let (dot, state) = match &s.status {
            Status::Connecting => ("◌", "connecting…".to_owned()),
            Status::Attached => ("●", format!("{} win · open here", s.windows.len())),
            Status::Closed(_) => ("✕", "disconnected".to_owned()),
        };
        let style = if Some(id) == self.active { button::primary } else { button::secondary };
        let label = button(text(format!("{dot} {}", s.session_name)).size(14))
            .on_press(Message::SelectSession(id))
            .style(style)
            .width(Fill);
        let actions = if s.is_open() {
            row![
                tip(button(text("Detach").size(12)).padding([2, 8]).on_press(Message::DetachSession(id)), "Close here; the session keeps running on the server (prefix d)"),
                tip(button(text("Kill").size(12)).padding([2, 8]).on_press(Message::KillSession(id)).style(button::danger), "Terminate the tmux session and all its programs"),
            ]
        } else {
            row![
                tip(button(text("Reconnect").size(12)).padding([2, 8]).on_press(Message::Reconnect(id)), "Try to connect again"),
                tip(
                    button(text("Remove").size(12)).padding([2, 8]).on_press(Message::RemoveSession(id)).style(button::secondary),
                    "Remove this entry from the list",
                ),
            ]
        }
        .spacing(4);
        let mut entry = column![label, row![text(state).size(11), space::horizontal(), actions].spacing(4)].spacing(2);
        if let Status::Closed(reason) = &s.status {
            // On its own line so a long error wraps instead of pushing the buttons away.
            entry = entry.push(text(reason.clone()).size(11).style(text::danger));
        }
        entry.into()
    }

    fn main_area(&self) -> Element<'_, Message> {
        let Some(s) = self.session() else {
            return container(text("Create or attach a tmux session using the panel on the left."))
                .center(Fill)
                .into();
        };
        let tb = |label: &'static str, act: Act, hint: &'static str| {
            let label = text(label).size(13).wrapping(iced::widget::text::Wrapping::None);
            tip(button(label).on_press(Act::into_msg(act)).style(button::secondary), hint)
        };
        let sync_on = s.active_window.and_then(|w| s.windows.get(&w)).is_some_and(|w| w.synchronized);
        let toolbar = row![
            tb("Split right", Act::SplitRight, "Split pane side by side — prefix %  ·  Ctrl+Shift+D"),
            tb("Split down", Act::SplitDown, "Split pane top/bottom — prefix \"  ·  Ctrl+Shift+E"),
            tb("Zoom", Act::Zoom, "Toggle pane zoom — prefix z  ·  Ctrl+Shift+Z"),
            tb("Close pane", Act::ClosePane, "Kill the active pane — prefix x  ·  Ctrl+Shift+W"),
            tb("Layout", Act::NextLayout, "Cycle pane layouts — prefix Space"),
            tb(if sync_on { "Sync: on" } else { "Sync: off" }, Act::ToggleSync, "Type into all panes of this window at once"),
            space().width(16),
            tb("New window", Act::NewWindow, "New window (tab) — prefix c  ·  Ctrl+Shift+T"),
            tb("Close window", Act::CloseWindow, "Kill the window and its panes — prefix &"),
            tb("Detach", Act::Detach, "Detach; session keeps running — prefix d"),
        ]
        .spacing(4)
        // Second row when zoomed in or the window is narrow.
        .wrap()
        .vertical_spacing(4);

        let mut tabs = row![].spacing(2);
        for w in s.ordered_windows() {
            let style = if Some(w.id) == s.active_window { button::primary } else { button::secondary };
            let label = format!("{}:{}{}", w.index, w.name, if w.zoomed { " (Z)" } else { "" });
            tabs = tabs.push(button(text(label).size(13)).on_press(Message::SelectWindow(w.id)).style(style));
        }
        tabs = tabs.push(tip(button(text("+").size(13)).on_press(Message::Act(Act::NewWindow)), "New window — prefix c"));

        let view = iced::widget::canvas(PanesView { session: s, metrics: self.metrics, theme: &self.palette })
            .width(Fill)
            .height(Fill);

        let cmd = text_input("tmux command (Ctrl+Shift+P or prefix :) — e.g. rename-window logs", &self.command)
            .id(Id::new(COMMAND_BAR))
            .on_input(Message::CommandInput)
            .on_submit(Message::CommandSubmit)
            .size(13);

        let pane_txt = match (s.active_pane(), s.active_window.and_then(|w| s.windows.get(&w))) {
            (Some(p), Some(w)) => {
                let n = w.layout.as_ref().map(|l| l.panes().len()).unwrap_or(0);
                format!("window {}:{} · pane {p} of {n}", w.index, w.name)
            }
            _ => String::new(),
        };
        let status = row![
            text(format!("{} · {}", s.spec.label(), pane_txt)).size(12),
            space::horizontal(),
            text(s.message.clone().unwrap_or_default()).size(12),
            text(if self.prefix_mode { "  PREFIX" } else { "" }).size(12),
            text(self.grid.map(|(c, r)| format!("  {c}×{r}")).unwrap_or_default()).size(12),
            space::horizontal().width(12),
            self.zoom_control(),
        ]
        .align_y(iced::Alignment::Center);

        column![toolbar, tabs, view, cmd, status].spacing(4).padding(6).into()
    }
}

impl App {
    /// "− 100 % +" in the status bar; a click on the percentage resets to 100 %.
    fn zoom_control(&self) -> Element<'_, Message> {
        let small = |label: String, msg: Message| button(text(label).size(12)).padding([0, 6]).on_press(msg).style(button::text);
        let pct = format!("{:.0} %", self.zoom() * 100.0);
        row![
            tip_at(small("−".into(), Message::Zoom(-1)), "Zoom out  ·  Ctrl+Shift+Minus or Ctrl+wheel", tooltip::Position::Top),
            tip_at(small(pct, Message::Zoom(0)), "Reset zoom to 100 %  ·  Ctrl+Shift+0", tooltip::Position::Top),
            tip_at(small("+".into(), Message::Zoom(1)), "Zoom in  ·  Ctrl+Shift+Plus or Ctrl+wheel", tooltip::Position::Top),
        ]
        .align_y(iced::Alignment::Center)
        .into()
    }
}

/// Zoom levels, as in web browsers.
const ZOOM_STEPS: [f32; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

/// The configured zoom, limited to the supported range.
fn valid_zoom(zoom: Option<f32>) -> f32 {
    zoom.filter(|z| z.is_finite()).unwrap_or(1.0).clamp(ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1])
}

/// The next zoom level in direction `dir` (0 = back to 100 %).
fn zoom_step(current: f32, dir: i32) -> f32 {
    match dir.signum() {
        0 => 1.0,
        1 => ZOOM_STEPS.iter().copied().find(|&z| z > current + 0.001).unwrap_or(current),
        _ => ZOOM_STEPS.iter().rev().copied().find(|&z| z < current - 0.001).unwrap_or(current),
    }
}

/// Ctrl+Shift with Plus, Minus or 0. Uses the key without Shift applied, so this
/// works on keyboards where "+" is a key of its own as well as where it is
/// Shift+"=" (the numpad keys work too).
fn zoom_key(key: &Key, mods: Modifiers) -> Option<i32> {
    if !(mods.control() && mods.shift()) || mods.alt() {
        return None;
    }
    match key {
        Key::Character(c) => match c.as_str() {
            "+" | "=" => Some(1),
            "-" => Some(-1),
            "0" => Some(0),
            _ => None,
        },
        _ => None,
    }
}

impl Act {
    fn into_msg(self) -> Message {
        Message::Act(self)
    }
}

fn tip<'a>(content: impl Into<Element<'a, Message>>, hint: &'a str) -> Element<'a, Message> {
    tip_at(content, hint, tooltip::Position::Bottom)
}

fn tip_at<'a>(content: impl Into<Element<'a, Message>>, hint: &'a str, pos: tooltip::Position) -> Element<'a, Message> {
    tooltip(content, container(text(hint).size(12)).padding(6).max_width(320).style(container::rounded_box), pos)
        .gap(4)
        .into()
}

/// A small "i" badge that shows `hint` when hovered.
fn info<'a>(hint: &'a str) -> Element<'a, Message> {
    let badge = container(text("i").size(11).font(iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::DEFAULT }))
        .padding([0, 6])
        .style(container::rounded_box);
    tooltip(
        badge,
        container(text(hint).size(12)).padding(8).max_width(300).style(container::rounded_box),
        tooltip::Position::Top,
    )
    .gap(4)
    .into()
}

/// Bytes for the prefix key itself (for `send-prefix`), e.g. `C-b` → 0x02.
fn prefix_bytes(k: &KeyName) -> Option<Vec<u8>> {
    let c = k.0.strip_prefix("C-")?;
    let c = c.chars().next().filter(|c| c.is_ascii_lowercase() && k.0.len() == 3)?;
    Some(vec![c as u8 - b'a' + 1])
}

/// `confirm-before -p "kill-pane #P? (y/n)" kill-pane` → `kill-pane`.
fn confirm_inner(cmd: &str) -> Option<String> {
    let mut rest = cmd.split_once(char::is_whitespace)?.1.trim_start();
    loop {
        if let Some(r) = rest.strip_prefix("-p ").or_else(|| rest.strip_prefix("-t ")) {
            let (_, after) = keymap::take_token(r.trim_start())?;
            rest = after.trim_start();
        } else if rest.starts_with('-') && rest.len() > 2 && rest.as_bytes()[2] == b' ' {
            rest = rest[3..].trim_start();
        } else {
            break;
        }
    }
    if rest.starts_with(['"', '\'']) {
        keymap::take_token(rest).map(|(inner, _)| inner)
    } else {
        (!rest.is_empty()).then(|| rest.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use iced::event::Status::{Captured, Ignored};
    use iced::{event, mouse, Event, Renderer, Size};
    use iced_test::core::renderer::Headless;
    use iced_test::futures::futures::{executor::block_on, StreamExt};
    use iced_test::runtime::user_interface::{Cache, UserInterface};
    use iced_test::runtime::{task, Action};
    use iced_test::{core::clipboard, simulator};

    /// Runs the real app UI without a window, including focus changes.
    struct Ui {
        app: App,
        cache: Cache,
        renderer: Renderer,
        cursor: mouse::Cursor,
    }

    impl Ui {
        /// The app with one attached session, so that its pane could receive keys.
        fn new() -> Self {
            let app = App {
                sessions: vec![Session::with_layout("b25d,80x24,0,0,0")],
                active: Some(1),
                next_id: 2,
                new_host: String::new(),
                new_name: String::new(),
                command: String::new(),
                prefix_mode: false,
                metrics: Metrics::new(14.0),
                palette: palette::Theme::default(),
                grid: None,
                config: Config::default(),
                host_lists: HashMap::new(),
            };
            let renderer = block_on(Renderer::new(iced::Font::DEFAULT, 16.0.into(), Some("tiny-skia"))).unwrap();
            Ui { app, cache: Cache::new(), renderer, cursor: mouse::Cursor::Unavailable }
        }

        /// Returns whether the first event was used by the UI; ignored keys go to the pane.
        fn events(&mut self, events: Vec<Event>) -> event::Status {
            let size = Size::new(1200.0, 760.0);
            let mut messages = Vec::new();
            let cache = std::mem::take(&mut self.cache);
            let mut ui = UserInterface::build(self.app.view(), size, cache, &mut self.renderer);
            let (_, status) = ui.update(&events, self.cursor, &mut self.renderer, &mut clipboard::Null, &mut messages);
            self.cache = ui.into_cache();
            for m in messages {
                let task = self.app.update(m);
                let Some(mut actions) = task::into_stream(task) else { continue };
                while let Some(a) = block_on(actions.next()) {
                    if let Action::Widget(mut op) = a {
                        let cache = std::mem::take(&mut self.cache);
                        let mut ui = UserInterface::build(self.app.view(), size, cache, &mut self.renderer);
                        ui.operate(&self.renderer, op.as_mut());
                        self.cache = ui.into_cache();
                    }
                }
            }
            status[0]
        }

        fn click(&mut self, field: &'static str) {
            let mut sim = iced_test::Simulator::with_size(iced::Settings::default(), (1200.0, 760.0), self.app.view());
            let target = sim.find(iced_test::selector::id(Id::new(field))).unwrap();
            drop(sim);
            self.cursor = mouse::Cursor::Available(target.bounds().center());
            self.events(simulator::click().collect());
        }

        fn key(&mut self, key: Named, modifiers: Modifiers) -> event::Status {
            let mut e = simulator::press_key(Key::Named(key), None);
            if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers: m, .. }) = &mut e {
                *m = modifiers;
            }
            self.events(vec![e])
        }

        fn write(&mut self, text: &str) {
            for c in text.chars() {
                self.events(simulator::typewrite(&c.to_string()).collect());
            }
        }
    }

    #[test]
    fn tab_moves_between_the_new_session_fields() {
        let mut ui = Ui::new();
        // Nothing focused: keys belong to the pane.
        assert_eq!(ui.key(Named::Tab, Modifiers::empty()), Ignored);

        ui.click(MACHINE_FIELD);
        ui.write("myserver");
        assert_eq!(ui.key(Named::Tab, Modifiers::empty()), Captured);
        ui.write("work");
        assert_eq!((ui.app.new_host.as_str(), ui.app.new_name.as_str()), ("myserver", "work"));
        assert_eq!(ui.key(Named::Tab, Modifiers::SHIFT), Captured);
        ui.write("2");
        assert_eq!((ui.app.new_host.as_str(), ui.app.new_name.as_str()), ("myserver2", "work"));
    }

    #[test]
    fn field_keys_do_not_reach_the_pane() {
        let mut ui = Ui::new();
        for field in [MACHINE_FIELD, COMMAND_BAR] {
            ui.click(field);
            for key in [Named::Enter, Named::ArrowUp, Named::ArrowDown, Named::PageUp, Named::F5, Named::Tab] {
                assert_eq!(ui.key(key, Modifiers::empty()), Captured, "{key:?} in {field}");
                ui.click(field);
            }
        }
        // Leaving the field gives the keyboard back to the pane.
        ui.key(Named::Escape, Modifiers::empty());
        assert_eq!(ui.key(Named::ArrowUp, Modifiers::empty()), Ignored);
    }

    #[test]
    fn confirm() {
        assert_eq!(confirm_inner(r#"confirm-before -p "kill-pane #P? (y/n)" kill-pane"#).as_deref(), Some("kill-pane"));
        assert_eq!(confirm_inner(r#"confirm-before -p "kill-window #W? (y/n)" kill-window"#).as_deref(), Some("kill-window"));
        assert_eq!(prefix_bytes(&KeyName("C-b".into())), Some(vec![2]));
        assert_eq!(prefix_bytes(&KeyName("C-a".into())), Some(vec![1]));
    }

    #[test]
    fn zoom_steps_and_keys() {
        assert_eq!(zoom_step(1.0, 1), 1.1);
        assert_eq!(zoom_step(1.0, -1), 0.9);
        assert_eq!(zoom_step(1.3, -1), 1.25);
        assert_eq!(zoom_step(3.0, 1), 3.0);
        assert_eq!(zoom_step(0.5, -1), 0.5);
        assert_eq!(zoom_step(2.0, 0), 1.0);
        assert_eq!(valid_zoom(Some(9.0)), 3.0);
        assert_eq!(valid_zoom(Some(f32::NAN)), 1.0);
        let cs = Modifiers::CTRL | Modifiers::SHIFT;
        let ch = |c: &str| Key::Character(c.into());
        assert_eq!(zoom_key(&ch("="), cs), Some(1));
        assert_eq!(zoom_key(&ch("+"), cs), Some(1));
        assert_eq!(zoom_key(&ch("-"), cs), Some(-1));
        assert_eq!(zoom_key(&ch("0"), cs), Some(0));
        // Plain Ctrl+- is the terminal's (e.g. undo in emacs).
        assert_eq!(zoom_key(&ch("-"), Modifiers::CTRL), None);
    }

    #[test]
    fn zoom_is_kept_in_the_config() {
        let mut ui = Ui::new();
        assert_eq!(ui.app.zoom(), 1.0);
        let _ = ui.app.update(Message::Zoom(1));
        let _ = ui.app.update(Message::Zoom(1));
        assert_eq!(ui.app.zoom(), 1.25);
        assert_eq!(ui.app.config.zoom, Some(1.25));
        let _ = ui.app.update(Message::Zoom(0));
        assert_eq!(ui.app.config.zoom, None);
    }
}
