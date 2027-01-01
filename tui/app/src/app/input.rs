//! Keys and mouse: the keymap through the reducer, clicks and drags on the layout.

use std::time::{Duration, Instant};

use hefest_core::{InputEvent, Key, KeyCode, Mouse, MouseButton, MouseKind, PaneId};
use hefest_tui_state::{Action, KeyResult, Mode, on_key};
use hefest_tui_view::{FinderOutcome, PaneOutcome};

use super::{App, MouseDrag};

/// Presses on the same cell within this window count as double/triple clicks.
const MULTI_CLICK: Duration = Duration::from_millis(400);

impl App {
    pub(super) fn close_finder(&mut self) {
        self.finder = None;
        self.dispatch(Action::CloseFinder);
    }

    /// Handles one input event. Returns whether anything may have changed on screen.
    pub fn on_input(&mut self, event: InputEvent) -> bool {
        match event {
            InputEvent::Key(key) => {
                let result = on_key(&mut self.state, key);
                if let Some(id) = self.state.key_command.take() {
                    // `HEFEST_LOG=hefest_keys=debug`: scripts/keys_check.py reads these.
                    tracing::debug!(target: "hefest_keys", "{key} ran {id}");
                }
                match result {
                    KeyResult::Handled(fx) => self.run_effects(fx),
                    KeyResult::Forward(id, key) => {
                        let outcome = self
                            .panes
                            .get_mut(id)
                            .map_or(PaneOutcome::Ignored, |p| p.handle_key(key));
                        self.on_pane_outcome(id, outcome);
                    }
                    KeyResult::Overlay(key) if self.state.mode == Mode::FindInFiles => {
                        match self.find.as_mut().map(|f| f.handle_key(key)) {
                            Some(outcome) => self.on_find_outcome(outcome),
                            None => self.close_find(),
                        }
                    }
                    KeyResult::Overlay(key) => {
                        let outcome = self.finder.as_mut().map(|f| f.handle_key(key));
                        match outcome {
                            Some(FinderOutcome::Continue) => {}
                            Some(FinderOutcome::Close) | None => self.close_finder(),
                            Some(FinderOutcome::Open { path, line }) => {
                                self.close_finder();
                                self.dispatch(Action::OpenFile { path, line });
                            }
                        }
                    }
                }
                self.after_update();
                true
            }
            InputEvent::Paste(text) => {
                if self.state.palette().is_some() {
                    self.dispatch(Action::PalettePaste(text));
                } else if matches!(self.state.mode, Mode::Prompt(_)) {
                    self.dispatch(Action::PromptPaste(text));
                } else if self.state.mode == Mode::Finder {
                    if let Some(f) = self.finder.as_mut() {
                        f.paste(&text);
                    }
                } else if self.state.mode == Mode::FindInFiles {
                    if let Some(outcome) = self.find.as_mut().map(|f| f.paste(&text)) {
                        self.on_find_outcome(outcome);
                    }
                } else {
                    let id = self.state.focused();
                    let outcome = self
                        .panes
                        .get_mut(id)
                        .map_or(PaneOutcome::Ignored, |p| p.handle_paste(&text));
                    self.on_pane_outcome(id, outcome);
                }
                self.after_update();
                true
            }
            InputEvent::Mouse(mouse) => self.on_mouse(mouse),
            InputEvent::Resize { .. } => true,
            InputEvent::FocusGained => {
                // Git may have run in another terminal (outside the watched folder).
                self.refresh_git();
                false
            }
            InputEvent::FocusLost => false,
        }
    }

    pub(super) fn forward_mouse(&mut self, pane: PaneId, mouse: Mouse, clicks: u8) -> bool {
        let outcome = self
            .panes
            .get_mut(pane)
            .map_or(PaneOutcome::Ignored, |p| p.handle_mouse(mouse, clicks));
        let changed = outcome != PaneOutcome::Ignored;
        self.on_pane_outcome(pane, outcome);
        self.after_update();
        changed
    }

    /// Mouse: overlays first, then tabs, split dividers (drag to resize) and panes (click
    /// focuses, the wheel scrolls whatever is under the pointer). Returns whether the screen
    /// may have changed.
    pub(super) fn on_mouse(&mut self, mouse: Mouse) -> bool {
        let (x, y) = (mouse.x, mouse.y);
        let clicks = if mouse.kind == MouseKind::Down(MouseButton::Left) {
            let n = match self.last_click {
                Some((t, lx, ly, n)) if t.elapsed() < MULTI_CLICK && (lx, ly) == (x, y) => {
                    n % 3 + 1
                }
                _ => 1,
            };
            self.last_click = Some((Instant::now(), x, y, n));
            n
        } else {
            1
        };

        if let Some((area, buttons)) = &self.layout.offer
            && area.contains((x, y).into())
        {
            let MouseKind::Down(_) = mouse.kind else {
                return false;
            };
            let hit = buttons.iter().find(|(_, r)| r.contains((x, y).into()));
            if let Some(answer) = hit.map(|(answer, _)| *answer) {
                self.dispatch(Action::AnswerOffer(answer));
            }
            return true;
        }
        if self.state.palette().is_some() {
            let palette = self.layout.palette;
            match mouse.kind {
                MouseKind::ScrollUp => self.dispatch(Action::PaletteKey(Key::plain(KeyCode::Up))),
                MouseKind::ScrollDown => {
                    self.dispatch(Action::PaletteKey(Key::plain(KeyCode::Down)))
                }
                MouseKind::Down(_) => match palette {
                    Some((_, list, first)) if list.contains((x, y).into()) => {
                        self.dispatch(Action::PaletteRun(first + usize::from(y - list.y)));
                    }
                    Some((popup, _, _)) if popup.contains((x, y).into()) => {}
                    _ => self.dispatch(Action::ClosePalette),
                },
                _ => return false,
            }
            return true;
        }
        if matches!(self.state.mode, Mode::Choose(_)) {
            let at = (x, y).into();
            match (mouse.kind, self.layout.choose) {
                (MouseKind::ScrollUp, _) => {
                    self.dispatch(Action::ChooseKey(Key::plain(KeyCode::Up)));
                }
                (MouseKind::ScrollDown, _) => {
                    self.dispatch(Action::ChooseKey(Key::plain(KeyCode::Down)));
                }
                (MouseKind::Down(_), Some((_, list, first))) if list.contains(at) => {
                    self.dispatch(Action::ChooseRun(first + usize::from(y - list.y)));
                }
                (MouseKind::Down(_), Some((area, ..))) if area.contains(at) => {}
                (MouseKind::Down(_), _) => self.dispatch(Action::CloseChoose),
                _ => return false,
            }
            return true;
        }
        if self.state.mode == Mode::FindInFiles {
            match self.find.as_mut().map(|f| f.handle_mouse(mouse, clicks)) {
                Some(outcome) => self.on_find_outcome(outcome),
                None => self.close_find(),
            }
            return true;
        }
        if self.state.mode == Mode::Finder {
            let outcome = self.finder.as_mut().map(|f| f.handle_mouse(mouse));
            match outcome {
                Some(FinderOutcome::Continue) => {}
                Some(FinderOutcome::Close) | None => self.close_finder(),
                Some(FinderOutcome::Open { path, line }) => {
                    self.close_finder();
                    self.dispatch(Action::OpenFile { path, line });
                }
            }
            return true;
        }

        match mouse.kind {
            MouseKind::Down(button) => {
                self.drag = None;
                if button == MouseButton::Left {
                    if let Some(pane) = self.layout.close_button_at(x, y) {
                        self.dispatch(Action::Dismiss(pane));
                        return true;
                    }
                    if let Some(tab) = self.layout.tab_at(x, y) {
                        self.dispatch(Action::GotoTab(tab));
                        return true;
                    }
                    if let Some(d) = self.layout.divider_at(x, y) {
                        self.drag = Some(MouseDrag::Divider(d.clone()));
                        return true;
                    }
                }
                let Some(pane) = self.layout.pane_at(x, y) else {
                    return false;
                };
                if pane != self.state.focused() {
                    self.dispatch(Action::FocusPane(pane));
                }
                if button == MouseButton::Left {
                    self.drag = Some(MouseDrag::Pane(pane));
                    self.forward_mouse(pane, mouse, clicks);
                }
                true
            }
            MouseKind::Drag(MouseButton::Left) => match &self.drag {
                Some(MouseDrag::Divider(d)) => {
                    let action = Action::SetSplitRatio {
                        path: d.path.clone(),
                        ratio: d.ratio_at(x, y),
                    };
                    self.dispatch(action);
                    true
                }
                Some(MouseDrag::Pane(pane)) => {
                    let pane = *pane;
                    self.forward_mouse(pane, mouse, 1)
                }
                None => false,
            },
            MouseKind::Up(_) => match self.drag.take() {
                Some(MouseDrag::Pane(pane)) => self.forward_mouse(pane, mouse, 1),
                Some(MouseDrag::Divider(_)) => true,
                None => false,
            },
            MouseKind::ScrollUp
            | MouseKind::ScrollDown
            | MouseKind::ScrollLeft
            | MouseKind::ScrollRight => match self.layout.pane_at(x, y) {
                Some(pane) => self.forward_mouse(pane, mouse, 1),
                None => false,
            },
            MouseKind::Moved => self.pointer_moved(x, y),
            MouseKind::Drag(_) => false,
        }
    }
}
