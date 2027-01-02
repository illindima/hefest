//! Pane placement: focus, splits, sidebars, opening files and views, closing.

use std::path::PathBuf;

use super::tabs::close_tab;
use crate::action::Effect;
use crate::state::{AppState, StatusLevel};
use hefest_core::model::layout::{Axis, PaneId, PaneKind};
use hefest_core::model::preview::Preview;

pub(super) fn focus(state: &mut AppState, id: PaneId) {
    if let Some(a) = state.agents.get_mut(&id) {
        a.seen = true;
    }
    let is_main = state.kind_of(id).is_some_and(PaneKind::is_main);
    let tab = state.tab_mut();
    if tab.focused != id {
        tab.focused = id;
        // Zoom follows focus: moving to another pane leaves zoom.
        tab.zoomed = false;
    }
    if is_main {
        tab.last_main = Some(id);
    }
}

/// Focuses a pane in whichever tab it is.
pub(super) fn go_to(state: &mut AppState, id: PaneId) {
    let tab = state.tabs.iter().position(|t| t.root.contains(id));
    if let Some(tab) = tab {
        state.active = tab;
        focus(state, id);
    }
}

/// The existing pane of `kind` in this tab, or a new one wrapping the layout on the right
/// (`ratio`: the share kept by the rest).
pub(super) fn open_side(
    state: &mut AppState,
    kind: PaneKind,
    ratio: f32,
    fx: &mut Vec<Effect>,
) -> PaneId {
    if let Some(id) = find_kind(state, kind) {
        return id;
    }
    let id = state.alloc_pane();
    state.panes.insert(id, kind);
    let tab = state.tab_mut();
    tab.root.wrap(id, Axis::Horizontal, ratio, false);
    tab.zoomed = false;
    fx.push(Effect::SpawnPane { id, kind });
    id
}

/// Focuses the main area if a side view (file tree, git, ...) has focus, so new terminals
/// and agents split the editor rather than a narrow sidebar.
pub(super) fn focus_main(state: &mut AppState) {
    let leaves = state.tab().root.leaves();
    let is_side = |k: Option<PaneKind>| {
        !k.is_some_and(|k| k.is_main() || matches!(k, PaneKind::Terminal | PaneKind::Agent))
    };
    if is_side(state.kind_of(state.focused())) {
        let main = state
            .tab()
            .last_main
            .filter(|id| leaves.contains(id))
            .or_else(|| {
                leaves
                    .iter()
                    .copied()
                    .find(|id| !is_side(state.kind_of(*id)))
            });
        if let Some(main) = main {
            focus(state, main);
        }
    }
}

pub(super) fn find_kind(state: &AppState, kind: PaneKind) -> Option<PaneId> {
    state
        .tab()
        .root
        .leaves()
        .into_iter()
        .find(|id| state.kind_of(*id) == Some(kind))
}

/// Opens a file as what it is: a picture as a picture, all else as text. With a line it is
/// text.
pub(super) fn open_file(
    state: &mut AppState,
    path: PathBuf,
    line: Option<usize>,
    fx: &mut Vec<Effect>,
) {
    let shows = Preview::of(&path).is_some_and(Preview::comes_first);
    let kind = match line {
        None if shows => PaneKind::Preview,
        _ => PaneKind::Editor,
    };
    open_as(state, kind, path, line, fx);
}

/// Opening a file in an editor or a preview (`kind`):
/// 1. If one in this tab already shows it, focus that.
/// 2. Otherwise use the focused pane if it is a main pane, else the last focused main pane.
///    One of the same kind switches to the file; another one, or a placeholder
///    (welcome/scratch), is replaced in the same spot.
/// 3. With no main pane at all, split one off the focused pane.
pub(super) fn open_as(
    state: &mut AppState,
    kind: PaneKind,
    path: PathBuf,
    line: Option<usize>,
    fx: &mut Vec<Effect>,
) {
    let leaves = state.tab().root.leaves();
    let focused = state.focused();
    let shows = |id: &PaneId| state.kind_of(*id) == Some(kind);
    let open = leaves.iter().copied();
    let open = open
        .filter(shows)
        .find(|id| state.paths.get(id) == Some(&path));
    let target = if state.kind_of(focused).is_some_and(PaneKind::is_main) {
        Some(focused)
    } else {
        state.tab().last_main.filter(|id| leaves.contains(id))
    };
    let pane = match open.or_else(|| target.filter(shows)) {
        Some(id) => id,
        None => {
            let id = state.alloc_pane();
            match target {
                Some(t) => {
                    state.tab_mut().root.replace_leaf(t, id);
                    state.panes.remove(&t);
                    state.paths.remove(&t);
                    fx.push(Effect::DropPane(t));
                }
                None if !state.tab_mut().root.split(focused, Axis::Horizontal, id) => return,
                None => {}
            }
            state.panes.insert(id, kind);
            fx.push(Effect::SpawnPane { id, kind });
            id
        }
    };
    state.paths.insert(pane, path.clone());
    focus(state, pane);
    fx.push(Effect::OpenInPane { pane, path, line });
}

/// From the text of a file to what it shows, to the right of it, and back.
pub(super) fn toggle_preview(state: &mut AppState, fx: &mut Vec<Effect>) {
    let from = state.focused();
    let path = state.paths.get(&from).cloned();
    let known = path.and_then(|p| Some((Preview::of(&p)?, p)));
    match (state.kind_of(from), known) {
        (Some(PaneKind::Preview), Some((shown, path))) if shown.is_text() => {
            open_as(state, PaneKind::Editor, path, None, fx);
        }
        (Some(PaneKind::Editor), Some((_, path))) => {
            let kind = PaneKind::Preview;
            let leaves = state.tab().root.leaves();
            // One is enough: it goes along to the next text. Pictures and PDFs stay.
            let of_text = |id: &PaneId| {
                let path = state.paths.get(id);
                let shown = path.and_then(|p| Preview::of(p));
                state.kind_of(*id) == Some(kind) && shown.is_some_and(Preview::is_text)
            };
            let pane = match leaves.into_iter().find(of_text) {
                Some(id) => id,
                None => {
                    let id = state.alloc_pane();
                    if !state.tab_mut().root.split(from, Axis::Horizontal, id) {
                        return;
                    }
                    state.panes.insert(id, kind);
                    fx.push(Effect::SpawnPane { id, kind });
                    id
                }
            };
            state.paths.insert(pane, path.clone());
            focus(state, pane);
            let line = None;
            fx.push(Effect::OpenInPane { pane, path, line });
        }
        _ => state.set_status(
            "Only Markdown, HTML and SVG files have a text and a preview",
            StatusLevel::Info,
        ),
    }
}

/// Closes a tool pane (tree, source control) and goes back to the last main pane.
pub(super) fn close_tool(state: &mut AppState, id: PaneId, fx: &mut Vec<Effect>) {
    if let Some(next) = state.tab_mut().root.remove(id) {
        state.panes.remove(&id);
        fx.push(Effect::DropPane(id));
        let back = state
            .tab()
            .last_main
            .filter(|m| state.tab().root.contains(*m))
            .unwrap_or(next);
        state.tab_mut().focused = back;
    }
}

/// Focuses the source control pane, opening it in the sidebar if needed: under the file
/// tree when there is one, else on the left.
pub(super) fn show_git(state: &mut AppState, fx: &mut Vec<Effect>) -> PaneId {
    if let Some(id) = find_kind(state, PaneKind::Git) {
        focus(state, id);
        return id;
    }
    let id = state.alloc_pane();
    let placed = match find_kind(state, PaneKind::FileTree) {
        Some(tree) => state.tab_mut().root.split(tree, Axis::Vertical, id),
        None => {
            state.tab_mut().root.wrap(id, Axis::Horizontal, 0.28, true);
            true
        }
    };
    if placed {
        state.panes.insert(id, PaneKind::Git);
        state.tab_mut().zoomed = false;
        fx.push(Effect::SpawnPane {
            id,
            kind: PaneKind::Git,
        });
        focus(state, id);
    }
    id
}

/// Focuses this tab's pane of `kind`, or opens one where content goes: it replaces a
/// welcome/scratch placeholder, or splits off to the right of the main pane.
pub(super) fn open_in_main(state: &mut AppState, kind: PaneKind, fx: &mut Vec<Effect>) -> PaneId {
    if let Some(id) = find_kind(state, kind) {
        focus(state, id);
        return id;
    }
    let leaves = state.tab().root.leaves();
    let focused = state.focused();
    let target = if state.kind_of(focused).is_some_and(PaneKind::is_main) {
        focused
    } else {
        state
            .tab()
            .last_main
            .filter(|id| leaves.contains(id))
            .unwrap_or(focused)
    };
    let id = state.alloc_pane();
    let placeholder = matches!(
        state.kind_of(target),
        Some(PaneKind::Welcome | PaneKind::Scratch)
    );
    if placeholder {
        state.tab_mut().root.replace_leaf(target, id);
        state.panes.remove(&target);
        fx.push(Effect::DropPane(target));
    } else if !state.tab_mut().root.split(target, Axis::Horizontal, id) {
        return focused;
    }
    state.panes.insert(id, kind);
    state.tab_mut().zoomed = false;
    fx.push(Effect::SpawnPane { id, kind });
    focus(state, id);
    id
}

/// No tree: open one on the left. Tree without focus: focus it. Tree with focus: close it.
pub(super) fn toggle_file_tree(state: &mut AppState, fx: &mut Vec<Effect>) {
    match find_kind(state, PaneKind::FileTree) {
        Some(id) if state.focused() == id => close_tool(state, id, fx),
        Some(id) => focus(state, id),
        None => {
            let id = state.alloc_pane();
            state.panes.insert(id, PaneKind::FileTree);
            let tab = state.tab_mut();
            tab.root.wrap(id, Axis::Horizontal, 0.22, true);
            tab.zoomed = false;
            fx.push(Effect::SpawnPane {
                id,
                kind: PaneKind::FileTree,
            });
            focus(state, id);
        }
    }
}

pub(super) fn split(state: &mut AppState, axis: Axis, kind: PaneKind, fx: &mut Vec<Effect>) {
    let id = state.alloc_pane();
    let focused = state.focused();
    if state.tab_mut().root.split(focused, axis, id) {
        state.panes.insert(id, kind);
        let tab = state.tab_mut();
        tab.focused = id;
        tab.zoomed = false;
        fx.push(Effect::SpawnPane { id, kind });
    }
}

pub(super) fn close_pane(state: &mut AppState, fx: &mut Vec<Effect>) {
    let focused = state.focused();
    match state.tab_mut().root.remove(focused) {
        Some(next) => {
            state.panes.remove(&focused);
            state.paths.remove(&focused);
            state.terminal_shells.remove(&focused);
            let tab = state.tab_mut();
            tab.zoomed = false;
            if tab.last_main == Some(focused) {
                tab.last_main = None;
            }
            focus(state, next);
            fx.push(Effect::DropPane(focused));
        }
        // Last pane of the tab: closing it closes the tab.
        None => close_tab(state, fx),
    }
}

/// Sidebar panes: they stay at the side, files never open in them.
pub(super) fn is_sidebar(kind: Option<PaneKind>) -> bool {
    matches!(kind, Some(PaneKind::FileTree | PaneKind::Git))
}

pub(super) fn dismiss(state: &mut AppState, id: PaneId, fx: &mut Vec<Effect>) {
    if !state.tab().root.contains(id) {
        return;
    }
    let kind = state.kind_of(id);
    if is_sidebar(kind) {
        close_tool(state, id, fx);
        return;
    }
    let leaves = state.tab().root.leaves();
    let others_with_content = leaves
        .iter()
        .any(|l| *l != id && !is_sidebar(state.kind_of(*l)));
    if !others_with_content {
        if kind == Some(PaneKind::Welcome) {
            return; // already the placeholder
        }
        // Keep the layout: the pane turns into the welcome pane.
        let welcome = state.alloc_pane();
        state.tab_mut().root.replace_leaf(id, welcome);
        state.panes.remove(&id);
        state.paths.remove(&id);
        state.panes.insert(welcome, PaneKind::Welcome);
        fx.push(Effect::DropPane(id));
        fx.push(Effect::SpawnPane {
            id: welcome,
            kind: PaneKind::Welcome,
        });
        state.tab_mut().zoomed = false;
        focus(state, welcome);
        return;
    }
    let back = state
        .tab()
        .last_main
        .filter(|m| *m != id && leaves.contains(m));
    if let Some(next) = state.tab_mut().root.remove(id) {
        state.panes.remove(&id);
        state.paths.remove(&id);
        let tab = state.tab_mut();
        tab.zoomed = false;
        if tab.last_main == Some(id) {
            tab.last_main = None;
        }
        fx.push(Effect::DropPane(id));
        focus(state, back.unwrap_or(next));
    }
}
