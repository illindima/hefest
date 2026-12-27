//! Tabs.

use crate::action::Effect;
use crate::state::{AppState, StatusLevel};

pub(super) fn close_tab(state: &mut AppState, fx: &mut Vec<Effect>) {
    if state.tabs.len() == 1 {
        state.set_status(
            "This is the last tab. Press ctrl+q to quit.",
            StatusLevel::Info,
        );
        return;
    }
    let tab = state.tabs.remove(state.active);
    for id in tab.root.leaves() {
        state.panes.remove(&id);
        state.paths.remove(&id);
        fx.push(Effect::DropPane(id));
    }
    if state.active >= state.tabs.len() {
        state.active = state.tabs.len() - 1;
    }
}
