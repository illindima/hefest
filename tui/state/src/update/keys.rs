//! Key routing: the palette, prompts and move mode first, then the keymap, then the
//! focused pane.

use crate::action::{Action, Effect};
use crate::keymap::Resolution;
use crate::state::{AppState, Mode, StatusLevel};
use hefest_core::model::key::{Key, KeyCode, format_seq};
use hefest_core::model::layout::{self, PaneId, PaneKind};

use super::update;

/// Result of routing a key press.
#[derive(Debug, PartialEq)]
pub enum KeyResult {
    /// The core handled the key (command, palette input, chord progress).
    Handled(Vec<Effect>),
    /// Not bound: the focused pane should handle it.
    Forward(PaneId, Key),
    /// The file finder overlay is open and owns the keyboard.
    Overlay(Key),
}

/// Routes a key: palette input when the palette is open, otherwise the keymap, and finally
/// the focused pane.
pub fn on_key(state: &mut AppState, key: Key) -> KeyResult {
    match state.mode {
        Mode::Palette(_) => return KeyResult::Handled(update(state, Action::PaletteKey(key))),
        Mode::Finder | Mode::FindInFiles => return KeyResult::Overlay(key),
        Mode::Prompt(_) => return KeyResult::Handled(update(state, Action::PromptKey(key))),
        Mode::Choose(_) => return KeyResult::Handled(update(state, Action::ChooseKey(key))),
        Mode::MovePane => {
            if let Some(dir) = move_key(&key) {
                return KeyResult::Handled(update(state, Action::MovePane(dir)));
            }
            state.mode = Mode::Normal;
            // esc, enter and the key that started it just end; any other key does its job.
            let done = [KeyCode::Esc, KeyCode::Enter, KeyCode::Char('m')];
            if key.mods == hefest_core::model::key::Mods::NONE && done.contains(&key.code) {
                return KeyResult::Handled(Vec::new());
            }
        }
        Mode::Normal => {}
    }
    // A focused terminal gets the keyboard; only the window prefix and app-wide keys that
    // shells cannot receive anyway reach the keymap.
    if state.pending.is_empty()
        && state
            .kind_of(state.focused())
            .is_some_and(PaneKind::captures_keys)
        && !reserved_in_terminals(&key)
        && !runs_again(state, &key)
    {
        return KeyResult::Forward(state.focused(), key);
    }
    let mut pending = std::mem::take(&mut state.pending);
    let resolution = state.keymap.feed(&mut pending, key);
    state.pending = pending;
    match resolution {
        Resolution::Command(cmd) => {
            state.key_command = Some(cmd.id);
            KeyResult::Handled(update(state, cmd.action.clone()))
        }
        Resolution::Pending => KeyResult::Handled(Vec::new()),
        Resolution::Forward(key) => KeyResult::Forward(state.focused(), key),
        Resolution::Cancelled(seq) => {
            // Esc on its own just cancels; anything else is worth telling the user about.
            if seq.last() != Some(&Key::plain(KeyCode::Esc)) && seq.len() > 1 {
                state.set_status(
                    format!("{} is not bound", format_seq(&seq)),
                    StatusLevel::Warn,
                );
            }
            KeyResult::Handled(Vec::new())
        }
    }
}

/// F5 in the terminal of a task runs or tests again; in others it is the program's.
fn runs_again(state: &AppState, key: &Key) -> bool {
    key.code == KeyCode::F(5) && state.terminal_tasks.contains_key(&state.focused())
}

/// The direction a key moves a pane in move mode: arrows, h j k l, or H J K L.
pub(super) fn move_key(key: &Key) -> Option<layout::Dir> {
    use layout::Dir;
    if key.mods.ctrl || key.mods.alt || key.mods.cmd {
        return None;
    }
    match key.code {
        KeyCode::Left | KeyCode::Char('h' | 'H') => Some(Dir::Left),
        KeyCode::Down | KeyCode::Char('j' | 'J') => Some(Dir::Down),
        KeyCode::Up | KeyCode::Char('k' | 'K') => Some(Dir::Up),
        KeyCode::Right | KeyCode::Char('l' | 'L') => Some(Dir::Right),
        _ => None,
    }
}

/// Keys that stay with Hefest while a terminal has focus: the leader `ctrl+]`, `ctrl+q`,
/// `ctrl+pageup/pagedown` (tabs), `F6`, and anything with `cmd` or `ctrl+shift` (a shell
/// cannot tell those from their plain forms). Everything else, `ctrl+w` and `alt` keys
/// included, belongs to the program in the pane.
pub(super) fn reserved_in_terminals(key: &Key) -> bool {
    let m = key.mods;
    match key.code {
        _ if m.cmd => true,
        // ctrl+q quits even from a shell (XON is not worth losing the way out).
        KeyCode::Char(']' | 'q' | 'Q') => m.ctrl && !m.alt,
        // ctrl+shift+letter arrives as ctrl + the uppercase letter.
        KeyCode::Char(c)
            if m.ctrl && (m.shift || c.is_ascii_uppercase()) && c.is_ascii_alphabetic() =>
        {
            true
        }
        KeyCode::PageUp | KeyCode::PageDown => m.ctrl,
        KeyCode::F(6) => true,
        _ => false,
    }
}

pub(super) fn palette_key(state: &mut AppState, key: Key) -> Vec<Effect> {
    let Mode::Palette(p) = &mut state.mode else {
        return Vec::new();
    };
    let ctrl = key.mods.ctrl;
    match key.code {
        KeyCode::Esc => state.mode = Mode::Normal,
        KeyCode::Char('c') if ctrl => state.mode = Mode::Normal,
        KeyCode::Enter => {
            let cmd = p.selected_action();
            state.mode = Mode::Normal;
            if let Some(cmd) = cmd {
                return update(state, cmd);
            }
        }
        KeyCode::Up => p.move_selection(-1),
        KeyCode::Down | KeyCode::Tab => p.move_selection(1),
        KeyCode::BackTab => p.move_selection(-1),
        KeyCode::Char('p' | 'k') if ctrl => p.move_selection(-1),
        KeyCode::Char('n' | 'j') if ctrl => p.move_selection(1),
        KeyCode::PageUp => p.move_selection(-10),
        KeyCode::PageDown => p.move_selection(10),
        KeyCode::Char('u') if ctrl => p.set_query(String::new()),
        KeyCode::Backspace => {
            let mut q = p.query.clone();
            q.pop();
            p.set_query(q);
        }
        KeyCode::Char(c) if !ctrl && !key.mods.alt => {
            let mut q = p.query.clone();
            q.push(c);
            p.set_query(q);
        }
        _ => {}
    }
    Vec::new()
}
