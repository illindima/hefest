//! Showing things in the system's own programs.

use std::ffi::OsStr;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;

use crate::process::{background_command, start_apart};
use crate::shells::which;

/// Opens a file (its whole path) or a web address with the program the system has for it.
pub fn open(what: &OsStr) -> io::Result<()> {
    let none = || io::Error::new(io::ErrorKind::NotFound, "there is no xdg-open");
    let mut cmd = if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let run = PathBuf::from(root).join(r"System32\rundll32.exe");
        let mut cmd = background_command(run);
        cmd.arg("url.dll,FileProtocolHandler");
        cmd
    } else if cfg!(target_os = "macos") {
        background_command("/usr/bin/open")
    } else {
        background_command(which("xdg-open").ok_or_else(none)?)
    };
    start_apart(cmd.arg(what).stdin(Stdio::null()))
}

/// Whether a link leads to the web, or to somebody's mail. Others, like the ones that name a
/// program of this computer, are not opened.
pub fn is_web(link: &str) -> bool {
    let link = link.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|s| link.starts_with(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_web_is_the_web() {
        assert!(is_web("HTTPS://example.com"));
        assert!(is_web("mailto:a@example.com"));
        assert!(!is_web("file:///etc/passwd"));
        assert!(!is_web("ms-settings:"));
        assert!(!is_web("docs/https://x"));
    }
}
