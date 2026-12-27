//! Translation from crossterm events to Hefest's terminal-independent [`InputEvent`].

use crossterm::event::{
    Event, KeyCode as CtCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use hefest_core::{InputEvent, Key, KeyCode, Mods, Mouse, MouseKind};

/// Returns `None` for events Hefest ignores.
///
/// On Windows crossterm reports both key *press* and *release*; releases are dropped here
/// so every key is handled exactly once on every OS.
pub fn translate(event: Event) -> Option<InputEvent> {
    match event {
        Event::Key(key) => translate_key(key).map(InputEvent::Key),
        Event::Paste(text) => Some(InputEvent::Paste(text)),
        Event::Mouse(m) => {
            let button = |b| match b {
                MouseButton::Left => hefest_core::MouseButton::Left,
                MouseButton::Right => hefest_core::MouseButton::Right,
                MouseButton::Middle => hefest_core::MouseButton::Middle,
            };
            let kind = match m.kind {
                MouseEventKind::Down(b) => MouseKind::Down(button(b)),
                MouseEventKind::Up(b) => MouseKind::Up(button(b)),
                MouseEventKind::Drag(b) => MouseKind::Drag(button(b)),
                MouseEventKind::Moved => MouseKind::Moved,
                MouseEventKind::ScrollUp => MouseKind::ScrollUp,
                MouseEventKind::ScrollDown => MouseKind::ScrollDown,
                MouseEventKind::ScrollLeft => MouseKind::ScrollLeft,
                MouseEventKind::ScrollRight => MouseKind::ScrollRight,
            };
            let mods = Mods {
                ctrl: m.modifiers.contains(KeyModifiers::CONTROL),
                alt: m.modifiers.contains(KeyModifiers::ALT),
                shift: m.modifiers.contains(KeyModifiers::SHIFT),
                cmd: m.modifiers.contains(KeyModifiers::SUPER),
            };
            Some(InputEvent::Mouse(Mouse {
                kind,
                x: m.column,
                y: m.row,
                mods,
            }))
        }
        Event::Resize(width, height) => Some(InputEvent::Resize { width, height }),
        Event::FocusGained => Some(InputEvent::FocusGained),
        Event::FocusLost => Some(InputEvent::FocusLost),
    }
}

pub fn translate_key(key: KeyEvent) -> Option<Key> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let m = key.modifiers;
    let mut mods = Mods {
        ctrl: m.contains(KeyModifiers::CONTROL),
        alt: m.contains(KeyModifiers::ALT),
        shift: m.contains(KeyModifiers::SHIFT),
        cmd: m.contains(KeyModifiers::SUPER),
    };
    let code = match key.code {
        CtCode::Char(c) => {
            // AltGr on Windows arrives as CTRL+ALT plus the composed character (e.g. '@' on
            // German layouts). A printable non-alphanumeric char with both set is text.
            if mods.ctrl && mods.alt && !c.is_ascii_alphanumeric() && !c.is_control() {
                mods.ctrl = false;
                mods.alt = false;
            }
            KeyCode::Char(c)
        }
        CtCode::Enter => KeyCode::Enter,
        CtCode::Esc => KeyCode::Esc,
        CtCode::Backspace => KeyCode::Backspace,
        CtCode::Tab => KeyCode::Tab,
        CtCode::BackTab => KeyCode::BackTab,
        CtCode::Up => KeyCode::Up,
        CtCode::Down => KeyCode::Down,
        CtCode::Left => KeyCode::Left,
        CtCode::Right => KeyCode::Right,
        CtCode::Home => KeyCode::Home,
        CtCode::End => KeyCode::End,
        CtCode::PageUp => KeyCode::PageUp,
        CtCode::PageDown => KeyCode::PageDown,
        CtCode::Delete => KeyCode::Delete,
        CtCode::Insert => KeyCode::Insert,
        CtCode::F(n) => KeyCode::F(n),
        _ => return None,
    };
    Some(Key::new(code, mods))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEventState, MouseEvent};

    fn ev(code: CtCode, mods: KeyModifiers, kind: KeyEventKind) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: mods,
            kind,
            state: KeyEventState::NONE,
        }
    }

    #[test]
    fn release_events_are_dropped() {
        let k = ev(CtCode::Char('a'), KeyModifiers::NONE, KeyEventKind::Release);
        assert_eq!(translate_key(k), None);
        let k = ev(CtCode::Char('a'), KeyModifiers::NONE, KeyEventKind::Repeat);
        assert_eq!(translate_key(k), Some(Key::char('a')));
    }

    #[test]
    fn ctrl_and_shift_normalize() {
        let k = ev(
            CtCode::Char('w'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        );
        assert_eq!(translate_key(k), Some(Key::ctrl('w')));
        let k = ev(CtCode::Char('W'), KeyModifiers::SHIFT, KeyEventKind::Press);
        assert_eq!(translate_key(k), Some(Key::char('W')));
    }

    #[test]
    fn altgr_becomes_plain_text() {
        let k = ev(
            CtCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyEventKind::Press,
        );
        assert_eq!(translate_key(k), Some(Key::char('@')));
        // Real ctrl+alt+letter combinations are preserved.
        let k = ev(
            CtCode::Char('x'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyEventKind::Press,
        );
        assert_eq!(
            translate_key(k),
            Some(Key::new(
                KeyCode::Char('x'),
                Mods {
                    ctrl: true,
                    alt: true,
                    shift: false,
                    cmd: false,
                }
            ))
        );
    }

    #[test]
    fn mouse_events_keep_kind_position_and_modifiers() {
        let ev = |kind, modifiers| {
            Event::Mouse(MouseEvent {
                kind,
                column: 3,
                row: 4,
                modifiers,
            })
        };
        assert_eq!(
            translate(ev(
                MouseEventKind::Down(MouseButton::Left),
                KeyModifiers::SHIFT
            )),
            Some(InputEvent::Mouse(Mouse {
                kind: MouseKind::Down(hefest_core::MouseButton::Left),
                x: 3,
                y: 4,
                mods: Mods::SHIFT,
            }))
        );
        assert!(matches!(
            translate(ev(MouseEventKind::ScrollDown, KeyModifiers::NONE)),
            Some(InputEvent::Mouse(Mouse {
                kind: MouseKind::ScrollDown,
                ..
            }))
        ));
    }
}
