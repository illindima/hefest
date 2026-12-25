//! Agent panes: where a new one goes, and what its status changes do.

use std::path::PathBuf;

use crate::app::action::{Action, Effect};
use crate::app::choose::{Choice, Choose};
use crate::app::state::{AppState, Mode, StatusLevel};
use crate::model::agent::{AgentInfo, AgentSaved, AgentStatus, Background, Past};
use crate::model::layout::{Axis, PaneId, PaneKind};

use super::panes::{close_pane, focus, focus_main, go_to, split};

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
    let Some(id) = place(state, fx) else {
        return;
    };
    let n = (1..)
        .find(|n| {
            let name = format!("{program} {n}");
            !state.agents.values().any(|a| a.name == name)
        })
        .unwrap_or(1);
    let mut info = AgentInfo::new(&program, format!("{program} {n}"));
    info.folder = elsewhere(state, folder);
    state.agents.insert(id, info);
}

/// The folder, unless it is the one that is open.
fn elsewhere(state: &AppState, folder: Option<PathBuf>) -> Option<PathBuf> {
    let open = state.folder.as_ref().map(|f| &f.root);
    folder.filter(|f| Some(f) != open)
}

/// A pane for one more agent.
fn place(state: &mut AppState, fx: &mut Vec<Effect>) -> Option<PaneId> {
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
    (state.kind_of(id) == Some(PaneKind::Agent)).then_some(id)
}

/// Shows an agent that runs in the background, or continues a past conversation. One that is
/// here already is gone to.
pub(super) fn open_agent(state: &mut AppState, saved: AgentSaved, fx: &mut Vec<Effect>) {
    let same = |a: &AgentInfo| {
        let talks = saved.session.is_some() && a.session == saved.session;
        (saved.live.is_some() && a.live == saved.live) || (talks && a.status != AgentStatus::Exited)
    };
    let here = state.agents.iter().find(|(_, a)| same(a));
    if let Some(id) = here.map(|(id, _)| *id) {
        go_to(state, id);
        return;
    }
    // A conversation cannot be had twice: the one that runs is joined.
    let running = |b: &&Background| saved.session.is_some() && b.session == saved.session;
    let running = state.background.iter().find(running).map(Background::saved);
    let mut saved = running.filter(|_| saved.live.is_none()).unwrap_or(saved);
    saved.folder = elsewhere(state, saved.folder);
    if let Some(id) = place(state, fx) {
        state
            .background
            .retain(|b| Some(&b.id) != saved.live.as_ref());
        state.agents.insert(id, AgentInfo::restored(saved));
    }
}

/// Closes an agent's pane and lets it go on.
pub(super) fn leave_agent(state: &mut AppState, pane: Option<PaneId>, fx: &mut Vec<Effect>) {
    let back = state.focused();
    let pane = pane.unwrap_or(back);
    let Some(a) = state.agents.get(&pane) else {
        state.set_status("This pane is not an agent", StatusLevel::Info);
        return;
    };
    if a.live.is_none() || a.status == AgentStatus::Exited {
        let text = "This agent cannot go on without its pane";
        state.set_status(text, StatusLevel::Warn);
        return;
    }
    let name = a.name.clone();
    go_to(state, pane);
    close_pane(state, fx);
    if state.panes.contains_key(&pane) {
        return;
    }
    for e in fx.iter_mut().filter(|e| **e == Effect::DropPane(pane)) {
        *e = Effect::LeavePane(pane);
    }
    if back != pane {
        go_to(state, back);
    }
    let text = format!("“{name}” goes on in the background");
    state.set_status(text, StatusLevel::Info);
}

/// The agent to look at next: one that asks before one that is done, the longest first.
pub(super) fn next_waiting(state: &mut AppState, fx: &mut Vec<Effect>) {
    let focused = state.focused();
    let here = state.agents.iter();
    let here = here
        .filter(|(id, a)| a.waits() && **id != focused)
        .map(|(id, a)| (a.status != AgentStatus::NeedsYou, a.since, *id))
        .min();
    let background = state.background.iter().filter(|b| b.needs_you());
    let background = background
        .min_by_key(|b| b.since)
        .map(|b| (b.since, b.saved()));
    match (here, background) {
        (Some((false, since, id)), Some((later, _))) if since <= later => go_to(state, id),
        (_, Some((_, saved))) => open_agent(state, saved, fx),
        (Some((.., id)), None) => go_to(state, id),
        (None, None) => state.set_status("No other agent is waiting for you", StatusLevel::Info),
    }
}

pub(super) fn set_agents(
    state: &mut AppState,
    background: Vec<Background>,
    past: Option<Vec<Past>>,
    fx: &mut Vec<Effect>,
) {
    if let Some(past) = past {
        state.past = past;
    }
    let shown = |b: &Background| {
        let mut here = state.agents.values();
        here.any(|a| a.live.as_ref() == Some(&b.id))
    };
    let background = background.into_iter().filter(|b| !shown(b)).collect();
    let old = std::mem::replace(&mut state.background, background);
    // One that has started to ask since the last look.
    let asks = |b: &&Background| {
        let before = old.iter().find(|o| o.id == b.id);
        b.needs_you() && before.is_some_and(|o| !o.needs_you())
    };
    let Some(b) = state.background.iter().find(asks) else {
        return;
    };
    let what = match b.detail.trim() {
        "" => "needs you".to_string(),
        d => format!("needs you: {d}"),
    };
    let title = format!("{} needs you", b.name);
    let key = state.keymap.bindings_for("agents.next").into_iter().next();
    let key = key.map(|k| format!(" ({k})")).unwrap_or_default();
    let text = format!("{} {what}{key}", b.name);
    state.set_status(text, StatusLevel::Warn);
    fx.push(Effect::Notify { title, body: what });
}

pub(super) fn ask_to_stop(state: &mut AppState, id: String, name: String) {
    let choice = |title: &str, action| Choice {
        title: title.into(),
        detail: String::new(),
        action,
    };
    let title = format!("Stop “{name}”?");
    let stop = Action::StopAgent {
        id,
        name,
        sure: true,
    };
    // First the one that a key pressed by accident may take.
    let items = vec![
        choice("Let it run", Action::CloseChoose),
        choice("Stop it", stop),
    ];
    let mut choose = Choose::new(title, items).careful();
    choose.about = vec!["Its program ends. The conversation can be continued.".into()];
    choose.about.push(String::new());
    state.mode = Mode::Choose(choose);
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
