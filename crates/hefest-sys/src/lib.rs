//! Hefest platform layer. This is the only crate that branches on the operating system for
//! terminal and filesystem behaviour. Everything else calls into these small, tested
//! functions.

pub mod awake;
pub mod caps;
pub mod files;
pub mod input;
pub mod local;
pub mod outside;
pub mod paths;
pub mod process;
pub mod repos;
pub mod shells;
pub mod terminal;
pub mod trust;
pub mod workplaces;

pub use caps::Capabilities;
pub use paths::Paths;
pub use terminal::{TerminalGuard, install_panic_hook, restore_terminal};
