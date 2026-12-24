//! Terminal capability detection from the environment.

use std::ffi::{OsStr, OsString};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    /// 24-bit color is available.
    pub truecolor: bool,
    /// Box-drawing and other non-ASCII glyphs render correctly.
    pub unicode: bool,
    /// Running inside Windows Terminal (`WT_SESSION`).
    pub windows_terminal: bool,
    /// `TERM_PROGRAM`, if set (e.g. `iTerm.app`, `vscode`, `WezTerm`).
    pub term_program: Option<String>,
    /// The terminal speaks the kitty keyboard protocol, which can report the Command/Super
    /// key (kitty, Ghostty, WezTerm, Alacritty, foot). Decided from the environment so
    /// startup never waits for a terminal query.
    pub kitty_keyboard: bool,
}

impl Capabilities {
    pub fn detect() -> Self {
        Self::from_env(cfg!(windows), |k| std::env::var_os(k))
    }

    pub fn from_env(is_windows: bool, env: impl Fn(&str) -> Option<OsString>) -> Self {
        let get = |k: &str| {
            env(k)
                .and_then(|v| v.into_string().ok())
                .filter(|v| !v.is_empty())
        };
        let term = get("TERM").unwrap_or_default();
        let term_program = get("TERM_PROGRAM");
        let windows_terminal = get("WT_SESSION").is_some();

        let truecolor = matches!(get("COLORTERM").as_deref(), Some("truecolor" | "24bit"))
            || windows_terminal
            || matches!(
                term_program.as_deref(),
                Some("iTerm.app" | "WezTerm" | "vscode" | "ghostty" | "rio")
            )
            || term.contains("direct");

        // The Linux virtual console and `TERM=dumb` cannot draw box characters reliably.
        // Windows has no TERM; modern conhost and Windows Terminal both handle box drawing,
        // so Windows stays on Unicode unless HEFEST_ASCII forces otherwise.
        let ascii_forced = get("HEFEST_ASCII").is_some_and(|v| v != "0");
        let dumb_term = !is_windows && (term == "linux" || term == "dumb");
        let unicode = !ascii_forced && !dumb_term;

        let kitty_keyboard = get("HEFEST_KITTY_KEYBOARD").map_or_else(
            || {
                get("KITTY_WINDOW_ID").is_some()
                    || get("ALACRITTY_WINDOW_ID").is_some()
                    || matches!(
                        term.as_str(),
                        "xterm-kitty" | "xterm-ghostty" | "foot" | "foot-extra"
                    )
                    || matches!(term_program.as_deref(), Some("ghostty" | "WezTerm"))
            },
            |v| v != "0",
        );

        Self {
            truecolor,
            unicode,
            windows_terminal,
            term_program,
            kitty_keyboard,
        }
    }
}

/// Variables that turn a program's colors off, or on. On Windows a terminal's programs also
/// get what the registry says, so a terminal has to pass on Hefest's own.
pub const COLOR_VARS: [&str; 2] = ["NO_COLOR", "FORCE_COLOR"];

/// The variable that turns colors off in programs started from here (Claude Code follows it).
fn colors_off() -> Option<&'static str> {
    colors_off_in(|k| std::env::var_os(k))
}

fn colors_off_in(env: impl Fn(&str) -> Option<OsString>) -> Option<&'static str> {
    let get = |k: &str| env(k).filter(|v| !v.is_empty());
    // The one that forces them is the stronger one.
    match get("FORCE_COLOR") {
        Some(v) => (v == "0" || v == "false").then_some("FORCE_COLOR"),
        None => get("NO_COLOR").map(|_| "NO_COLOR"),
    }
}

/// What to say of that when an agent starts: its bare look has a reason.
pub fn no_colors_note() -> Option<String> {
    colors_off().map(|name| format!("{name} is set on this computer: agents may show no colors"))
}

/// `WSLENV` with which `COLORTERM` gets into WSL too. Without it, programs there see a terminal
/// of 256 colors. `now`: what it is already.
pub fn wslenv(now: Option<&OsStr>) -> Option<OsString> {
    cfg!(windows).then(|| wslenv_with_colors(now)).flatten()
}

fn wslenv_with_colors(now: Option<&OsStr>) -> Option<OsString> {
    // `/u`: only on the way into WSL.
    const COLORS: &str = "COLORTERM/u";
    let Some(now) = now.filter(|n| !n.is_empty()) else {
        return Some(COLORS.into());
    };
    let text = now.to_string_lossy();
    let mut names = text.split(':').map(|v| v.split('/').next());
    if names.any(|n| n == Some("COLORTERM")) {
        return None;
    }
    let mut all = now.to_os_string();
    if !text.ends_with(':') {
        all.push(":");
    }
    all.push(COLORS);
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn caps(windows: bool, pairs: &[(&str, &str)]) -> Capabilities {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        Capabilities::from_env(windows, move |k| map.get(k).cloned())
    }

    #[test]
    fn detects_truecolor_sources() {
        assert!(caps(false, &[("COLORTERM", "truecolor")]).truecolor);
        assert!(caps(true, &[("WT_SESSION", "abc")]).truecolor);
        assert!(caps(false, &[("TERM_PROGRAM", "WezTerm")]).truecolor);
        assert!(!caps(false, &[("TERM", "xterm-256color")]).truecolor);
    }

    #[test]
    fn detects_kitty_keyboard_terminals() {
        assert!(caps(false, &[("TERM", "xterm-kitty")]).kitty_keyboard);
        assert!(caps(false, &[("TERM_PROGRAM", "ghostty")]).kitty_keyboard);
        assert!(!caps(false, &[("TERM_PROGRAM", "Apple_Terminal")]).kitty_keyboard);
        assert!(caps(false, &[("HEFEST_KITTY_KEYBOARD", "1")]).kitty_keyboard);
        assert!(
            !caps(
                false,
                &[("TERM", "xterm-kitty"), ("HEFEST_KITTY_KEYBOARD", "0")]
            )
            .kitty_keyboard
        );
    }

    #[test]
    fn unicode_fallbacks() {
        assert!(caps(false, &[("TERM", "xterm-256color")]).unicode);
        assert!(!caps(false, &[("TERM", "linux")]).unicode);
        assert!(!caps(false, &[("HEFEST_ASCII", "1")]).unicode);
        assert!(caps(false, &[("HEFEST_ASCII", "0")]).unicode);
        assert!(caps(true, &[]).unicode);
    }

    #[test]
    fn colors_are_off_when_a_variable_says_so() {
        let off = |pairs: &[(&str, &str)]| {
            let get = |k: &str| pairs.iter().find(|p| p.0 == k).map(|p| p.1.into());
            colors_off_in(get)
        };
        assert_eq!(off(&[]), None);
        assert_eq!(off(&[("NO_COLOR", "")]), None);
        assert_eq!(off(&[("NO_COLOR", "1")]), Some("NO_COLOR"));
        assert_eq!(off(&[("FORCE_COLOR", "0")]), Some("FORCE_COLOR"));
        assert_eq!(off(&[("NO_COLOR", "1"), ("FORCE_COLOR", "3")]), None);
    }

    #[test]
    fn wsl_learns_of_the_colors() {
        let with = |now: Option<&str>| wslenv_with_colors(now.map(OsStr::new));
        assert_eq!(with(None), Some("COLORTERM/u".into()));
        assert_eq!(with(Some("")), Some("COLORTERM/u".into()));
        let own = "WT_SESSION:WT_PROFILE_ID:";
        let all = "WT_SESSION:WT_PROFILE_ID:COLORTERM/u";
        assert_eq!(with(Some(own)), Some(all.into()));
        assert_eq!(with(Some("GOPATH/l:COLORTERM")), None);
    }
}
