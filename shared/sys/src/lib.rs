//! Hefest platform layer. This is the only crate that branches on the operating system for
//! terminal and filesystem behaviour. Everything else calls into these small, tested
//! functions.

pub mod awake;
pub mod caps;
pub mod files;
pub mod input;
pub mod local;
pub mod offers;
pub mod outside;
pub mod paths;
pub mod process;
pub mod repos;
pub mod shells;
pub mod speak;
pub mod terminal;
pub mod trust;
pub mod workplaces;

pub use caps::Capabilities;
pub use paths::Paths;
pub use terminal::{TerminalGuard, install_panic_hook, restore_terminal};

/// Seconds since the Unix epoch.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `text` for a part of a path or of a query in an address.
pub fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
