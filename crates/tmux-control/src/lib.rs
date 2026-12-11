//! tmux control-mode protocol (`tmux -C`).
//!
//! This crate is transport-agnostic: feed it the bytes read from the control
//! client's stdout ([`Connection::feed`]) and write the bytes it produces
//! ([`Connection::send`]) to its stdin. It has no GUI or async dependencies so it
//! works identically on Linux, macOS and Windows.

pub mod command;
pub mod connection;
pub mod event;
pub mod ids;
pub mod layout;
pub mod unescape;

pub use command::{quote, Command};
pub use connection::{Connection, Message, Reply};
pub use event::Event;
pub use ids::{PaneId, SessionId, WindowId};
pub use layout::{Divider, Layout, LayoutNode, LayoutParseError, Split};
