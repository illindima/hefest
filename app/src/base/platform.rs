//! Where macOS and Windows differ. The source writes shortcuts the Mac way (`cmd-shift-f`,
//! `⇧⌘F`); here they become the ones Windows has.

/// Whether this is the Mac app, not the Windows one.
pub const MAC: bool = cfg!(target_os = "macos");

/// What the system's file manager is called.
pub const FILE_MANAGER: &str = if MAC { "Finder" } else { "Explorer" };

/// Shows and hides the terminals, from inside one too.
pub const TERMINAL_KEY: &str = if MAC { "⌘J" } else { "⌃`" };

/// Keys a shell has its own use for. On Windows, where the app's shortcuts are on `ctrl` too,
/// a terminal keeps these.
pub const SHELL_KEYS: [&str; 17] = [
    "ctrl-a", "ctrl-b", "ctrl-c", "ctrl-f", "ctrl-j", "ctrl-k", "ctrl-l", "ctrl-n", "ctrl-o",
    "ctrl-p", "ctrl-q", "ctrl-s", "ctrl-t", "ctrl-w", "ctrl-x", "ctrl-z", "ctrl-\\",
];

const SIGNS: [char; 4] = ['⌘', '⌃', '⌥', '⇧'];

#[derive(Clone, Copy, Default)]
struct Held {
    cmd: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

impl Held {
    /// The same shortcut on Windows. `ctrl+alt` with a letter or a digit types a character
    /// on many layouts (it is what AltGr sends), so those are on `alt+shift`.
    fn on_windows(self, letter: bool) -> Self {
        let Self {
            cmd,
            ctrl,
            alt,
            shift,
        } = self;
        let (ctrl, alt, shift) = match () {
            () if cmd && ctrl => (true, true, true),
            () if cmd && alt && letter => (false, true, true),
            () => (cmd || ctrl, alt, shift),
        };
        Self {
            cmd: false,
            ctrl,
            alt,
            shift,
        }
    }

    fn named(self, names: [&'static str; 3]) -> Vec<&'static str> {
        let all = [self.ctrl, self.alt, self.shift].into_iter().zip(names);
        all.filter_map(|(on, name)| on.then_some(name)).collect()
    }
}

fn is_letter(key: &str) -> bool {
    key.len() == 1 && key.starts_with(|c: char| c.is_ascii_alphanumeric())
}

/// The key binding for a Mac one. They are set once, and stay.
pub fn shortcut(mac: &'static str) -> &'static str {
    if MAC {
        mac
    } else {
        windows_shortcut(mac).leak()
    }
}

fn windows_shortcut(mac: &str) -> String {
    match mac {
        // `ctrl` with minus is taken by the zoom.
        "ctrl--" => return "alt-left".into(),
        "ctrl-_" | "ctrl-shift--" => return "alt-right".into(),
        "cmd-alt-f" => return "ctrl-h".into(),
        "ctrl-cmd-f" => return "f11".into(),
        _ => {}
    }
    let mut held = Held::default();
    let mut key = mac;
    loop {
        let (rest, flag) = if let Some(rest) = key.strip_prefix("cmd-") {
            (rest, &mut held.cmd)
        } else if let Some(rest) = key.strip_prefix("ctrl-") {
            (rest, &mut held.ctrl)
        } else if let Some(rest) = key.strip_prefix("alt-") {
            (rest, &mut held.alt)
        } else if let Some(rest) = key.strip_prefix("shift-") {
            (rest, &mut held.shift)
        } else {
            break;
        };
        *flag = true;
        key = rest;
    }
    let mut all = held
        .on_windows(is_letter(key))
        .named(["ctrl", "alt", "shift"]);
    all.push(key);
    all.join("-")
}

/// Text with shortcuts in it, as people of this system write them.
pub fn keys(mac: &str) -> String {
    if MAC {
        mac.to_string()
    } else {
        windows_keys(mac)
    }
}

fn windows_keys(mac: &str) -> String {
    let mut out = String::with_capacity(mac.len());
    let mut rest = mac.chars().peekable();
    while let Some(c) = rest.next() {
        if !SIGNS.contains(&c) {
            out.push(c);
            continue;
        }
        let mut signs = vec![c];
        while let Some(c) = rest.next_if(|c| SIGNS.contains(c)) {
            signs.push(c);
        }
        let key = rest.next_if(|c| *c != ' ');
        let held = Held {
            cmd: signs.contains(&'⌘'),
            ctrl: signs.contains(&'⌃'),
            alt: signs.contains(&'⌥'),
            shift: signs.contains(&'⇧'),
        };
        let letter = key.is_some_and(|k| k.is_ascii_alphanumeric());
        out.push_str(
            &held
                .on_windows(letter)
                .named(["Ctrl", "Alt", "Shift"])
                .join("+"),
        );
        if let Some(key) = key {
            out.push('+');
            match key {
                '↩' => out.push_str("Enter"),
                '⇥' => out.push_str("Tab"),
                key => out.push(key),
            }
        }
    }
    out
}

/// A pressed key with what is held, as this system writes it.
pub fn write_key(m: gpui::Modifiers, key: &str) -> String {
    let held = [
        (m.control, "⌃", "Ctrl+"),
        (m.alt, "⌥", "Alt+"),
        (m.shift, "⇧", "Shift+"),
        (m.platform, "⌘", "Win+"),
    ];
    let mut out: String = held
        .into_iter()
        .filter(|h| h.0)
        .map(|(_, mac, windows)| if MAC { mac } else { windows })
        .collect();
    let (mac, windows) = match key {
        "left" => ("←", "Left"),
        "right" => ("→", "Right"),
        "up" => ("↑", "Up"),
        "down" => ("↓", "Down"),
        "enter" => ("↩", "Enter"),
        "tab" => ("⇥", "Tab"),
        "escape" => ("⎋", "Esc"),
        _ => {
            out.push_str(&key.to_uppercase());
            return out;
        }
    };
    out.push_str(if MAC { mac } else { windows });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_move_to_the_keys_windows_has() {
        for (mac, windows) in [
            ("cmd-shift-f", "ctrl-shift-f"),
            ("cmd--", "ctrl--"),
            ("ctrl--", "alt-left"),
            ("cmd-alt-c", "alt-shift-c"),
            ("cmd-alt-left", "ctrl-alt-left"),
            ("ctrl-cmd-left", "ctrl-alt-shift-left"),
            ("ctrl-cmd-f", "f11"),
            ("cmd-\\", "ctrl-\\"),
            ("shift-f12", "shift-f12"),
        ] {
            assert_eq!(windows_shortcut(mac), windows);
        }
    }

    #[test]
    fn hints_say_the_same_keys() {
        for (mac, windows) in [
            ("⇧⌘F", "Ctrl+Shift+F"),
            ("⌥⌘L", "Alt+Shift+L"),
            ("⌃⌘ arrows", "Ctrl+Alt+Shift arrows"),
            ("⌥⌘ arrows", "Ctrl+Alt arrows"),
            ("⇧ ⇧", "Shift Shift"),
            ("⌘1 … ⌘9", "Ctrl+1 … Ctrl+9"),
            ("⌘↩ in the message", "Ctrl+Enter in the message"),
            (
                "No files yet. ⌘N makes one.",
                "No files yet. Ctrl+N makes one.",
            ),
            ("↑↓", "↑↓"),
            ("⌘,", "Ctrl+,"),
        ] {
            assert_eq!(windows_keys(mac), windows);
        }
    }
}
