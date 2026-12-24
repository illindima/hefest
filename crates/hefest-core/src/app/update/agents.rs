//! Agent panes: where a new one goes, and what its status changes do.

use std::path::PathBuf;

use crate::app::action::Effect;
use crate::app::state::{AppState, StatusLevel};
use crate::model::agent::{AgentInfo, AgentStatus};
use crate::model::layout::{Axis, PaneId, PaneKind};

use super::panes::{focus, focus_main, split};

/// A new agent pane. The first goes beside the main area; more agents stack under the
/// last agent, so code keeps its room.
pub(super) fn new_agent(
    state: &mut AppState,
    program: Option<std::borrow::Cow<'static, str>>,
    folder: Option<PathBuf>,
    fx: &mut Vec<Effect>,
) {
    let program = program
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "claude".into());
    let last_agent = state
        .tab()
        .root
        .leaves()
        .into_iter()
        .rev()
        .find(|id| state.kind_of(*id) == Some(PaneKind::Agent));
    match last_agent {
        Some(id) => {
            focus(state, id);
            split(state, Axis::Vertical, PaneKind::Agent, fx);
        }
        None => {
            focus_main(state);
            split(state, Axis::Horizontal, PaneKind::Agent, fx);
        }
    }
    let id = state.focused();
    if state.kind_of(id) == Some(PaneKind::Agent) {
        let n = (1..)
            .find(|n| {
                let name = format!("{program} {n}");
                !state.agents.values().any(|a| a.name == name)
            })
            .unwrap_or(1);
        let mut info = AgentInfo::new(&program, format!("{program} {n}"));
        let open = state.folder.as_ref().map(|f| &f.root);
        info.folder = folder.filter(|f| Some(f) != open);
        state.agents.insert(id, info);
    }
}

pub(super) fn agent_status(
    state: &mut AppState,
    pane: PaneId,
    status: AgentStatus,
    detail: Option<String>,
    session: Option<String>,
    at: u64,
    fx: &mut Vec<Effect>,
) {
    let focused = state.focused() == pane;
    let Some(a) = state.agents.get_mut(&pane) else {
        return;
    };
    if let Some(s) = session {
        a.session = Some(s);
    }
    if let Some(d) = detail {
        a.detail = d;
    }
    if a.status == status {
        return;
    }
    a.status = status;
    a.since = at;
    if !status.wants_you() {
        return;
    }
    a.seen = focused;
    if focused {
        return;
    }
    // Out of sight: say so, with the key that gets there.
    let name = a.name.clone();
    let what = match (status, a.detail.trim()) {
        (AgentStatus::NeedsYou, "") => "needs you".to_string(),
        (AgentStatus::NeedsYou, d) => format!("needs you: {d}"),
        _ => "finished".to_string(),
    };
    let n = state.tab().root.leaves().iter().position(|id| *id == pane);
    // The key that focuses it, as bound (`ctrl+] 2` by default).
    let key = n
        .filter(|i| *i < 9)
        .and_then(|i| {
            state
                .keymap
                .bindings_for(&format!("pane.focus_{}", i + 1))
                .into_iter()
                .next()
        })
        .map(|k| format!(" ({k})"))
        .unwrap_or_default();
    let level = if status == AgentStatus::NeedsYou {
        StatusLevel::Warn
    } else {
        StatusLevel::Info
    };
    state.set_status(format!("{name} {what}{key}"), level);
    fx.push(Effect::Notify {
        title: format!("{name} {}", status.label()),
        body: what,
    });
}
