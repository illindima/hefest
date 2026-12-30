//! Terminals for Hefest panes: a child process on a PTY (`portable-pty`, ConPTY on Windows)
//! whose output feeds a VT emulator (`alacritty_terminal`) with scrollback, selection and
//! search. A reader thread parses output while holding the emulator lock briefly per chunk,
//! and signals the UI once per batch (never per byte).

pub mod input;
pub mod keep;
pub mod replay;
pub mod terminal;

pub use alacritty_terminal;
pub use input::{MouseButton, MouseReport, encode_key, encode_mouse, encode_paste, typed, unsent};
pub use terminal::{Events, Exit, Listener, Spawn, TermEvent, Terminal, detached, feed};
