//! Key presses as Hefest's own keys, which the editor and terminal already understand.

use gpui::Keystroke;
use hefest_core::{Key, KeyCode, Mods};

use crate::base::platform::MAC;

/// `None` for keys Hefest has no name for (and for lone modifiers).
pub fn to_key(ks: &Keystroke) -> Option<Key> {
    let m = &ks.modifiers;
    let mods = Mods {
        ctrl: m.control,
        alt: m.alt,
        shift: m.shift,
        cmd: m.platform,
    };
    // AltGr, as Windows reports it: a way to type, not a shortcut.
    let typed = !MAC && m.control && m.alt;
    let code = match ks.key.as_str() {
        "enter" => KeyCode::Enter,
        "escape" => KeyCode::Esc,
        "backspace" => KeyCode::Backspace,
        "tab" => KeyCode::Tab,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "delete" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        key => {
            // What the layout types (`й`, `@`, option+s as `ß`) unless it is a shortcut:
            // those go by the key itself, so they work on every layout.
            if (typed || !m.control && !m.platform)
                && let Some(c) = ks.key_char.as_deref().and_then(only_char)
            {
                return Some(Key::new(KeyCode::Char(c), Mods::NONE));
            }
            if key == "space" {
                KeyCode::Char(' ')
            } else if let Some(c) = only_char(key) {
                KeyCode::Char(c)
            } else {
                KeyCode::F(key.strip_prefix('f')?.parse().ok()?)
            }
        }
    };
    Some(Key::new(code, mods))
}

fn only_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let c = chars.next()?;
    (chars.next().is_none() && !c.is_control()).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn key(s: &str, typed: Option<&str>) -> Option<Key> {
        let mut ks = Keystroke::parse(s.to_string().leak()).ok()?;
        ks.key_char = typed.map(Into::into);
        to_key(&ks)
    }

    #[test]
    fn letters_follow_the_layout_and_shortcuts_follow_the_key() {
        let plain = |c| Some(Key::new(KeyCode::Char(c), Mods::NONE));
        assert_eq!(key("a", Some("a")), plain('a'));
        assert_eq!(key("shift-a", Some("A")), plain('A'));
        assert_eq!(key("q", Some("й")), plain('й'));
        assert_eq!(key("alt-s", Some("ß")), plain('ß'));
        assert_eq!(key("space", Some(" ")), plain(' '));
        assert_eq!(
            key("cmd-c", None),
            Some(Key::new(KeyCode::Char('c'), Mods::CMD))
        );
        assert_eq!(
            key("alt-left", None),
            Some(Key::new(KeyCode::Left, Mods::ALT))
        );
        assert_eq!(key("f5", None), Some(Key::new(KeyCode::F(5), Mods::NONE)));
    }
}
