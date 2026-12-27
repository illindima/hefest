//! Terminal-independent key representation, with parsing and display (`"ctrl+w"`, `"f1"`).

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyCode {
    Char(char),
    Enter,
    Esc,
    Backspace,
    Tab,
    BackTab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The macOS Command key (Super/Windows key elsewhere). Terminals report it only with
    /// the kitty keyboard protocol.
    pub cmd: bool,
}

impl Mods {
    pub const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
        cmd: false,
    };
    pub const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
        cmd: false,
    };
    pub const ALT: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: false,
        cmd: false,
    };
    pub const SHIFT: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: true,
        cmd: false,
    };
    pub const CMD: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
        cmd: true,
    };
}

/// A single key press. Always construct through [`Key::new`] so it is normalized.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub code: KeyCode,
    pub mods: Mods,
}

impl Key {
    /// Builds a normalized key.
    ///
    /// Terminals disagree on how they report shifted characters: some send `'V'`, some
    /// `'V' + SHIFT`, some `'v' + SHIFT`. The character already carries the shift for
    /// printable keys, so SHIFT is dropped and letters are upper-cased when it was set.
    /// This makes `"V"`, `"shift+v"` and every terminal's report compare equal.
    pub fn new(code: KeyCode, mods: Mods) -> Self {
        match code {
            KeyCode::Char(c) => {
                let c = if mods.shift && c.is_ascii_lowercase() {
                    c.to_ascii_uppercase()
                } else if mods.ctrl && !mods.alt && !mods.cmd && c == '5' {
                    // ctrl+] is byte 0x1d, which terminals without the kitty protocol
                    // deliver as ctrl+5: the same key (the leader).
                    ']'
                } else if mods.ctrl && !mods.alt && !mods.cmd && c == '7' {
                    // Likewise ctrl+/ is byte 0x1f, delivered as ctrl+7.
                    '/'
                } else if mods.alt && !mods.ctrl && !mods.cmd {
                    // `shift+alt+1` arrives as `alt+!` from terminals that send alt as an
                    // escape prefix: the digit keys are bound, so read it as the digit.
                    shifted_digit(c).unwrap_or(c)
                } else {
                    c
                };
                Key {
                    code: KeyCode::Char(c),
                    mods: Mods {
                        shift: false,
                        ..mods
                    },
                }
            }
            // shift+tab: some terminals report Tab with shift, most BackTab.
            KeyCode::Tab if mods.shift => Key {
                code: KeyCode::BackTab,
                mods: Mods {
                    shift: false,
                    ..mods
                },
            },
            KeyCode::BackTab => Key {
                code,
                mods: Mods {
                    shift: false,
                    ..mods
                },
            },
            _ => Key { code, mods },
        }
    }

    pub fn plain(code: KeyCode) -> Self {
        Key::new(code, Mods::NONE)
    }

    pub fn char(c: char) -> Self {
        Key::new(KeyCode::Char(c), Mods::NONE)
    }

    pub fn ctrl(c: char) -> Self {
        Key::new(KeyCode::Char(c), Mods::CTRL)
    }

    /// Parses one key, e.g. `"ctrl+w"`, `"shift+alt+left"`, `"f1"`, `"+"`, `"ctrl++"`.
    pub fn parse(s: &str) -> Result<Key, KeyParseError> {
        let s = s.trim();
        if s.is_empty() {
            return Err(KeyParseError::Empty);
        }
        // A trailing "+" after a separator means the plus key itself ("ctrl++").
        let (mods_part, key_part) = if s == "+" {
            ("", "+")
        } else if let Some(prefix) = s.strip_suffix("++") {
            (prefix, "+")
        } else {
            match s.rfind('+') {
                Some(i) => (&s[..i], &s[i + 1..]),
                None => ("", s),
            }
        };

        let mut mods = Mods::NONE;
        for m in mods_part.split('+').filter(|m| !m.is_empty()) {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "c" => mods.ctrl = true,
                "alt" | "meta" | "option" | "opt" | "a" => mods.alt = true,
                "shift" | "s" => mods.shift = true,
                "cmd" | "command" | "super" | "win" | "d" => mods.cmd = true,
                _ => return Err(KeyParseError::UnknownModifier(m.to_string())),
            }
        }

        let lower = key_part.to_ascii_lowercase();
        let code = match lower.as_str() {
            "enter" | "return" | "cr" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "backspace" | "bs" => KeyCode::Backspace,
            "tab" => KeyCode::Tab,
            "backtab" => KeyCode::BackTab,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" | "pgup" => KeyCode::PageUp,
            "pagedown" | "pgdn" => KeyCode::PageDown,
            "delete" | "del" => KeyCode::Delete,
            "insert" | "ins" => KeyCode::Insert,
            "space" => KeyCode::Char(' '),
            "plus" => KeyCode::Char('+'),
            "minus" => KeyCode::Char('-'),
            _ => {
                if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                    if (1..=24).contains(&n) {
                        KeyCode::F(n)
                    } else {
                        return Err(KeyParseError::UnknownKey(key_part.to_string()));
                    }
                } else {
                    let mut chars = key_part.chars();
                    match (chars.next(), chars.next()) {
                        (Some(c), None) => KeyCode::Char(c),
                        _ => return Err(KeyParseError::UnknownKey(key_part.to_string())),
                    }
                }
            }
        };
        Ok(Key::new(code, mods))
    }

    /// Parses a whitespace-separated key sequence, e.g. `"ctrl+w v"`.
    pub fn parse_seq(s: &str) -> Result<Vec<Key>, KeyParseError> {
        let keys = s
            .split_whitespace()
            .map(Key::parse)
            .collect::<Result<Vec<_>, _>>()?;
        if keys.is_empty() {
            return Err(KeyParseError::Empty);
        }
        Ok(keys)
    }
}

/// Formats a key sequence as `"ctrl+w v"`.
/// The digit under a shifted digit key (US layout): `!` → `1` … `(` → `9`, `)` → `0`.
fn shifted_digit(c: char) -> Option<char> {
    let i = "!@#$%^&*()".find(c)?;
    char::from_digit(((i + 1) % 10) as u32, 10)
}

pub fn format_seq(keys: &[Key]) -> String {
    keys.iter()
        .map(|k| k.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mods.cmd {
            f.write_str("cmd+")?;
        }
        if self.mods.ctrl {
            f.write_str("ctrl+")?;
        }
        if self.mods.shift {
            f.write_str("shift+")?;
        }
        if self.mods.alt {
            f.write_str("alt+")?;
        }
        match self.code {
            KeyCode::Char(' ') => f.write_str("space"),
            // Shift is folded into the character; spell it out so "ctrl+shift+f" reads
            // as typed rather than "ctrl+F".
            KeyCode::Char(c) if c.is_ascii_uppercase() => {
                write!(f, "shift+{}", c.to_ascii_lowercase())
            }
            KeyCode::Char(c) => write!(f, "{c}"),
            KeyCode::Enter => f.write_str("enter"),
            KeyCode::Esc => f.write_str("esc"),
            KeyCode::Backspace => f.write_str("backspace"),
            KeyCode::Tab => f.write_str("tab"),
            KeyCode::BackTab => f.write_str("shift+tab"),
            KeyCode::Up => f.write_str("up"),
            KeyCode::Down => f.write_str("down"),
            KeyCode::Left => f.write_str("left"),
            KeyCode::Right => f.write_str("right"),
            KeyCode::Home => f.write_str("home"),
            KeyCode::End => f.write_str("end"),
            KeyCode::PageUp => f.write_str("pageup"),
            KeyCode::PageDown => f.write_str("pagedown"),
            KeyCode::Delete => f.write_str("delete"),
            KeyCode::Insert => f.write_str("insert"),
            KeyCode::F(n) => write!(f, "f{n}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyParseError {
    #[error("empty key")]
    Empty,
    #[error("unknown modifier `{0}`")]
    UnknownModifier(String),
    #[error("unknown key `{0}`")]
    UnknownKey(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simple_and_modified_keys() {
        assert_eq!(Key::parse("ctrl+w").unwrap(), Key::ctrl('w'));
        assert_eq!(Key::parse("F1").unwrap(), Key::plain(KeyCode::F(1)));
        assert_eq!(
            Key::parse("alt+left").unwrap(),
            Key::new(KeyCode::Left, Mods::ALT)
        );
        assert_eq!(Key::parse("space").unwrap(), Key::char(' '));
    }

    #[test]
    fn parses_and_formats_cmd() {
        let k = Key::parse("cmd+shift+z").unwrap();
        assert_eq!(k, Key::new(KeyCode::Char('Z'), Mods::CMD));
        assert_eq!(k.to_string(), "cmd+shift+z");
        assert_eq!(Key::parse("super+s").unwrap().to_string(), "cmd+s");
    }

    #[test]
    fn parses_plus_key() {
        assert_eq!(Key::parse("+").unwrap(), Key::char('+'));
        assert_eq!(Key::parse("ctrl++").unwrap(), Key::ctrl('+'));
        assert_eq!(Key::parse("plus").unwrap(), Key::char('+'));
    }

    #[test]
    fn shift_alt_digits_read_as_digits() {
        let alt = Mods {
            alt: true,
            ..Mods::NONE
        };
        let shift_alt = Mods { shift: true, ..alt };
        // Escape-prefix terminals: the shifted symbol with alt.
        assert_eq!(
            Key::new(KeyCode::Char('!'), alt),
            Key::parse("alt+1").unwrap()
        );
        assert_eq!(
            Key::new(KeyCode::Char('('), alt),
            Key::parse("alt+9").unwrap()
        );
        // kitty / CSI u: the digit with shift and alt.
        assert_eq!(
            Key::new(KeyCode::Char('2'), shift_alt),
            Key::parse("shift+alt+2").unwrap()
        );
        assert_eq!(
            Key::parse("shift+alt+2").unwrap(),
            Key::parse("alt+2").unwrap()
        );
        // ctrl+] however it arrives: kitty reports ']', the plain control byte reads as '5'.
        assert_eq!(Key::new(KeyCode::Char('5'), Mods::CTRL), Key::ctrl(']'));
        assert_eq!(Key::parse("ctrl+]").unwrap(), Key::ctrl(']'));
        // shift+tab prints as it reads back, whichever way the terminal reports it.
        let bt = Key::parse("backtab").unwrap();
        assert_eq!(bt.to_string(), "shift+tab");
        assert_eq!(Key::parse("shift+tab").unwrap(), bt);
        // Without alt, symbols stay symbols.
        assert_eq!(Key::char('!').code, KeyCode::Char('!'));
    }

    #[test]
    fn shift_normalizes_into_char() {
        assert_eq!(Key::parse("shift+w").unwrap(), Key::char('W'));
        assert_eq!(Key::parse("W").unwrap(), Key::char('W'));
        assert_eq!(
            Key::new(KeyCode::Char('W'), Mods::SHIFT),
            Key::new(KeyCode::Char('w'), Mods::SHIFT)
        );
        // Shift on a symbol is dropped too: terminals already send '>' for shift+'.'.
        assert_eq!(Key::new(KeyCode::Char('>'), Mods::SHIFT), Key::char('>'));
    }

    #[test]
    fn parses_sequences_and_round_trips() {
        let seq = Key::parse_seq("ctrl+w  v").unwrap();
        assert_eq!(seq, vec![Key::ctrl('w'), Key::char('v')]);
        assert_eq!(format_seq(&seq), "ctrl+w v");
        for s in ["ctrl+alt+f12", "pagedown", "ctrl+space", "esc"] {
            assert_eq!(Key::parse(s).unwrap().to_string(), s);
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(matches!(
            Key::parse("hyper+x"),
            Err(KeyParseError::UnknownModifier(_))
        ));
        assert!(matches!(
            Key::parse("ctrl+banana"),
            Err(KeyParseError::UnknownKey(_))
        ));
        assert!(matches!(
            Key::parse("f99"),
            Err(KeyParseError::UnknownKey(_))
        ));
        assert_eq!(Key::parse_seq("   "), Err(KeyParseError::Empty));
    }
}
