//! Terminal setup and guaranteed restoration (on normal exit, error, and panic).

use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Which optional features were enabled, so restore undoes exactly those.
static FEATURES: AtomicU8 = AtomicU8::new(0);
static RESTORE_LOCK: Mutex<()> = Mutex::new(());

const F_MOUSE: u8 = 1;
const F_PASTE: u8 = 2;
const F_FOCUS: u8 = 4;
const F_KEYBOARD: u8 = 8;

/// Asks the terminal whether it speaks the kitty keyboard protocol (iTerm2 3.5+, kitty,
/// Ghostty, WezTerm, foot, Alacritty, recent Konsole…). Without it, `ctrl+shift+b` cannot be
/// told from `ctrl+b`, and Option/Alt combinations are unreliable. Answers `false` when
/// stdin or stdout is not a terminal; a terminal that does not answer at all costs up to
/// two seconds (crossterm's timeout), but every real terminal answers the attribute query
/// sent with it at once.
pub fn query_keyboard_protocol() -> bool {
    use std::io::IsTerminal;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return false;
    }
    crossterm::terminal::supports_keyboard_enhancement().unwrap_or_else(|e| {
        tracing::debug!("keyboard protocol query failed: {e}");
        false
    })
}

/// Asks the terminal Hefest runs in to get the user's attention: a bell, and a desktop
/// notification (OSC 9: iTerm2, kitty, WezTerm, Ghostty, Windows Terminal; others ignore
/// it). Only while Hefest owns the terminal.
pub fn notify(title: &str, body: &str) {
    if !ACTIVE.load(Ordering::SeqCst) {
        return;
    }
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    let text = match body.trim() {
        "" => clean(title),
        b => format!("{}: {}", clean(title), clean(b)),
    };
    let mut out = io::stdout();
    let _ = write!(out, "\x1b]9;{text}\x07\x07");
    let _ = out.flush();
}

#[derive(Debug, Clone, Copy)]
pub struct TerminalOptions {
    pub mouse: bool,
    /// Turn on the kitty keyboard protocol (reports Command/Super). Terminals without it
    /// ignore the request.
    pub kitty_keyboard: bool,
}

/// Puts the terminal into raw mode and the alternate screen. Dropping it restores the
/// terminal. Call [`install_panic_hook`] first so panics restore it too.
#[derive(Debug)]
pub struct TerminalGuard {
    _private: (),
}

impl TerminalGuard {
    pub fn enter(opts: TerminalOptions) -> io::Result<Self> {
        enable_raw_mode()?;
        ACTIVE.store(true, Ordering::SeqCst);
        let mut out = io::stdout();
        if let Err(e) = execute!(out, EnterAlternateScreen) {
            restore_terminal();
            return Err(e);
        }
        let mut features = 0;
        // Optional features: not every terminal supports them (legacy Windows consoles
        // in particular), so failures are logged and ignored.
        match execute!(out, EnableBracketedPaste) {
            Ok(()) => features |= F_PASTE,
            Err(e) => tracing::debug!("bracketed paste unavailable: {e}"),
        }
        match execute!(out, EnableFocusChange) {
            Ok(()) => features |= F_FOCUS,
            Err(e) => tracing::debug!("focus events unavailable: {e}"),
        }
        if opts.mouse {
            match execute!(out, EnableMouseCapture) {
                Ok(()) => features |= F_MOUSE,
                Err(e) => tracing::debug!("mouse capture unavailable: {e}"),
            }
        }
        if opts.kitty_keyboard {
            // Only disambiguation: plain text still arrives as text, and no key-release
            // events are requested.
            let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
            match execute!(out, PushKeyboardEnhancementFlags(flags)) {
                Ok(()) => features |= F_KEYBOARD,
                Err(e) => tracing::debug!("keyboard enhancement unavailable: {e}"),
            }
        }
        FEATURES.store(features, Ordering::SeqCst);
        Ok(Self { _private: () })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Restores the terminal. Idempotent and safe to call from a panic hook or another thread.
pub fn restore_terminal() {
    let _lock = RESTORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let features = FEATURES.swap(0, Ordering::SeqCst);
    let mut out = io::stdout();
    // Best effort: keep going even if one step fails.
    if features & F_KEYBOARD != 0 {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    if features & F_MOUSE != 0 {
        let _ = execute!(out, DisableMouseCapture);
    }
    if features & F_FOCUS != 0 {
        let _ = execute!(out, DisableFocusChange);
    }
    if features & F_PASTE != 0 {
        let _ = execute!(out, DisableBracketedPaste);
    }
    let _ = execute!(out, LeaveAlternateScreen, crossterm::cursor::Show);
    let _ = disable_raw_mode();
    let _ = out.flush();
}

/// Installs a panic hook that restores the terminal before the default hook prints the panic,
/// so the message is readable and the user's shell is not left in raw mode.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        previous(info);
    }));
}
