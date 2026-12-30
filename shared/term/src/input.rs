//! Keys, mouse and paste as the bytes a program in a terminal expects (xterm conventions).

use alacritty_terminal::term::TermMode;
use hefest_core::{Key, KeyCode, Mods};

/// xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl (cmd counts as nothing here).
fn modifier_param(m: Mods) -> u8 {
    1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl)
}

fn has_mods(m: Mods) -> bool {
    m.shift || m.alt || m.ctrl
}

/// The bytes for a key, or nothing for keys a terminal has no encoding for.
pub fn encode_key(key: Key, mode: TermMode) -> Vec<u8> {
    let m = key.mods;
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    // Arrows, Home and End: SS3 in application cursor mode, CSI with modifiers.
    let cursor = |c: char| {
        if has_mods(m) {
            csi(&format!("1;{}{c}", modifier_param(m)))
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            csi(&c.to_string())
        }
    };
    let tilde = |n: u8| {
        if has_mods(m) {
            csi(&format!("{n};{}~", modifier_param(m)))
        } else {
            csi(&format!("{n}~"))
        }
    };
    let alt_prefix = |mut bytes: Vec<u8>| {
        if m.alt {
            bytes.insert(0, 0x1b);
        }
        bytes
    };
    match key.code {
        // macOS habits (cmd only reaches us with the kitty protocol): line start / end,
        // delete to line start, as in Terminal.app and iTerm2.
        KeyCode::Left if m.cmd => vec![0x01],
        KeyCode::Right if m.cmd => vec![0x05],
        KeyCode::Backspace if m.cmd => vec![0x15],
        // option+arrow moves by word in readline (ESC b / ESC f).
        KeyCode::Left if m.alt && !m.ctrl && !m.shift => b"\x1bb".to_vec(),
        KeyCode::Right if m.alt && !m.ctrl && !m.shift => b"\x1bf".to_vec(),
        KeyCode::Up => cursor('A'),
        KeyCode::Down => cursor('B'),
        KeyCode::Right => cursor('C'),
        KeyCode::Left => cursor('D'),
        KeyCode::Home => cursor('H'),
        KeyCode::End => cursor('F'),
        KeyCode::Insert => tilde(2),
        KeyCode::Delete => tilde(3),
        KeyCode::PageUp => tilde(5),
        KeyCode::PageDown => tilde(6),
        KeyCode::F(n @ 1..=4) => {
            let c = (b'P' + n - 1) as char;
            if has_mods(m) {
                csi(&format!("1;{}{c}", modifier_param(m)))
            } else {
                format!("\x1bO{c}").into_bytes()
            }
        }
        KeyCode::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]),
        KeyCode::F(_) => Vec::new(),
        KeyCode::Enter => alt_prefix(vec![b'\r']),
        KeyCode::Tab if m.shift => csi("Z"),
        KeyCode::Tab => alt_prefix(vec![b'\t']),
        KeyCode::BackTab => csi("Z"),
        KeyCode::Esc => alt_prefix(vec![0x1b]),
        KeyCode::Backspace if m.ctrl => alt_prefix(vec![0x08]),
        KeyCode::Backspace => alt_prefix(vec![0x7f]),
        KeyCode::Char(c) if m.ctrl => {
            let byte = match c.to_ascii_lowercase() {
                l @ 'a'..='z' => Some(l as u8 - b'a' + 1),
                ' ' | '@' | '2' => Some(0),
                '[' | '3' => Some(0x1b),
                '\\' | '4' => Some(0x1c),
                ']' | '5' => Some(0x1d),
                '^' | '6' => Some(0x1e),
                '_' | '-' | '/' | '7' => Some(0x1f),
                '?' | '8' => Some(0x7f),
                _ => None,
            };
            match byte {
                Some(b) => alt_prefix(vec![b]),
                None => alt_prefix(c.to_string().into_bytes()),
            }
        }
        KeyCode::Char(c) => alt_prefix(c.to_string().into_bytes()),
    }
}

/// Pasted text, wrapped for bracketed paste when the program asked for it. Line breaks
/// become `\r` (what the Enter key sends).
pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // A paste must not be able to end the bracket early, or to press keys such as ctrl+c.
        let text = |c: &char| !c.is_control() || matches!(c, '\t' | '\r');
        let inner: String = normalized.chars().filter(text).collect();
        format!("\x1b[200~{inner}\x1b[201~").into_bytes()
    } else {
        normalized.into_bytes()
    }
}

/// Text to paste into a program that must not take it as entered: the user is to read it
/// first. A program that does not know pasting takes every line break for the return key, so
/// it gets a single line.
pub fn typed(text: &str, mode: TermMode) -> String {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        return text.to_string();
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let plain = |c: &char| !c.is_control();
    words.join(" ").chars().filter(plain).collect::<String>() + " "
}

/// The same as a line of its own, for more to follow.
pub fn unsent(text: &str, mode: TermMode) -> String {
    let text = text.trim_end();
    if mode.contains(TermMode::BRACKETED_PASTE) {
        return format!("{text}\n");
    }
    typed(text, mode)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// Movement with no button held (reported only in any-motion mode).
    None,
}

/// A mouse event at a 0-based cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseReport {
    pub button: MouseButton,
    pub pressed: bool,
    pub motion: bool,
    pub col: u16,
    pub row: u16,
    pub mods: Mods,
}

/// The report for a mouse event if the program asked for mouse input, in SGR form when
/// enabled, else the classic X10 form.
pub fn encode_mouse(ev: MouseReport, mode: TermMode) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    if ev.motion {
        let wanted = match ev.button {
            MouseButton::None => mode.contains(TermMode::MOUSE_MOTION),
            _ => mode.intersects(TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG),
        };
        if !wanted {
            return None;
        }
    }
    let mut code: u8 = match ev.button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::None => 3,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };
    if ev.motion {
        code += 32;
    }
    code += 4 * u8::from(ev.mods.shift) + 8 * u8::from(ev.mods.alt) + 16 * u8::from(ev.mods.ctrl);
    let (x, y) = (u32::from(ev.col) + 1, u32::from(ev.row) + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if ev.pressed || ev.motion { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    // X10: release is button 3; coordinates are bytes, so the far right is unreachable.
    if !ev.pressed
        && !ev.motion
        && !matches!(ev.button, MouseButton::WheelUp | MouseButton::WheelDown)
    {
        code = (code & !3) | 3;
    }
    if x > 222 || y > 222 {
        return None;
    }
    Some(vec![
        0x1b,
        b'[',
        b'M',
        32 + code,
        32 + x as u8,
        32 + y as u8,
    ])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn k(s: &str) -> Key {
        Key::parse(s).unwrap()
    }

    #[test]
    fn keys_encode_like_xterm() {
        let n = TermMode::NONE;
        assert_eq!(encode_key(k("a"), n), b"a");
        assert_eq!(encode_key(k("ctrl+c"), n), vec![3]);
        assert_eq!(encode_key(k("ctrl+w"), n), vec![0x17]);
        assert_eq!(encode_key(k("alt+b"), n), b"\x1bb");
        assert_eq!(encode_key(k("enter"), n), b"\r");
        assert_eq!(encode_key(k("backspace"), n), vec![0x7f]);
        assert_eq!(encode_key(k("up"), n), b"\x1b[A");
        assert_eq!(encode_key(k("up"), TermMode::APP_CURSOR), b"\x1bOA");
        assert_eq!(encode_key(k("ctrl+right"), n), b"\x1b[1;5C");
        assert_eq!(encode_key(k("shift+pageup"), n), b"\x1b[5;2~");
        assert_eq!(encode_key(k("f1"), n), b"\x1bOP");
        assert_eq!(encode_key(k("f5"), n), b"\x1b[15~");
        assert_eq!(encode_key(k("f12"), n), b"\x1b[24~");
        assert_eq!(encode_key(k("shift+tab"), n), b"\x1b[Z");
        assert_eq!(encode_key(k("alt+left"), n), b"\x1bb");
        assert_eq!(encode_key(k("cmd+left"), n), vec![1]);
        assert_eq!(encode_key(k("é"), n), "é".as_bytes());
    }

    #[test]
    fn paste_is_bracketed_on_request() {
        assert_eq!(encode_paste("a\nb", TermMode::NONE), b"a\rb");
        // Nothing in it ends the bracket, also not what is left when a part is taken out.
        for text in [
            "x\x1b[201~y",
            "x\x1b[20\x1b[201~1~y",
            "x\u{9b}201~y",
            "x\x03y",
        ] {
            let sent = String::from_utf8(encode_paste(text, TermMode::BRACKETED_PASTE)).unwrap();
            let inner = sent.strip_prefix("\x1b[200~").unwrap();
            let inner = inner.strip_suffix("\x1b[201~").unwrap();
            assert!(!inner.contains(char::is_control), "{inner:?}");
        }
        let kept = encode_paste("a\tb\r\nc", TermMode::BRACKETED_PASTE);
        assert_eq!(kept, b"\x1b[200~a\tb\rc\x1b[201~");
    }

    #[test]
    fn nothing_is_sent_by_pasting_it() {
        let text = "Fix it\r\n\nrm -rf\u{3}\n";
        assert_eq!(unsent(text, TermMode::empty()), "Fix it rm -rf ");
        let sent = encode_paste(&unsent(text, TermMode::empty()), TermMode::empty());
        assert!(!sent.contains(&b'\r'));
        assert!(unsent(text, TermMode::BRACKETED_PASTE).contains('\n'));
        // The name of a file, too, may hold a line break.
        let name = "Look at @a\rrm -rf\u{1b}[201~\nb.rs ";
        for mode in [TermMode::empty(), TermMode::BRACKETED_PASTE] {
            let sent = String::from_utf8(encode_paste(&typed(name, mode), mode)).unwrap();
            let inner = sent.strip_prefix("\x1b[200~").unwrap_or(&sent);
            let inner = inner.strip_suffix("\x1b[201~").unwrap_or(inner);
            assert!(!inner.contains('\x1b'), "{inner:?}");
            assert_eq!(inner.contains('\r'), !mode.is_empty(), "{inner:?}");
        }
        assert_eq!(typed("@a.rs ", TermMode::BRACKETED_PASTE), "@a.rs ");
    }

    #[test]
    fn mouse_reports_only_when_asked() {
        let ev = MouseReport {
            button: MouseButton::Left,
            pressed: true,
            motion: false,
            col: 4,
            row: 2,
            mods: Mods::NONE,
        };
        assert_eq!(encode_mouse(ev, TermMode::NONE), None);
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(encode_mouse(ev, sgr).unwrap(), b"\x1b[<0;5;3M");
        let up = MouseReport {
            pressed: false,
            ..ev
        };
        assert_eq!(encode_mouse(up, sgr).unwrap(), b"\x1b[<0;5;3m");
        assert_eq!(
            encode_mouse(up, TermMode::MOUSE_REPORT_CLICK).unwrap(),
            vec![0x1b, b'[', b'M', 32 + 3, 32 + 5, 32 + 3]
        );
        let drag = MouseReport { motion: true, ..ev };
        assert_eq!(encode_mouse(drag, sgr), None, "click mode has no motion");
        assert!(encode_mouse(drag, sgr | TermMode::MOUSE_DRAG).is_some());
    }
}
