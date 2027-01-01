//! The reducer: `update(&mut AppState, Action) -> Vec<Effect>`, plus key routing.
//!
//! [`update`] is one flat table from action to handler; the handlers live by concern:
//! [`panes`], [`tabs`], [`agents`], and [`keys`] for turning key presses into actions.

mod agents;
mod keys;
mod panes;
mod tabs;
#[cfg(test)]
mod tests;

use crate::action::{Action, Effect, KeepAwake, PaneCommand};
use crate::choose::Chosen;
use crate::palette::PaletteState;
use crate::state::{AppState, Mode, StatusLevel, Tab};
use crate::{GitCommand, Prompt, PromptKind, PromptOutcome};
use hefest_core::model::layout::{self, Arrange, Axis, Node, PaneKind, VIRTUAL_AREA};
use hefest_core::model::task::Task;

use agents::{
    agent_status, ask_to_stop, leave_agent, new_agent, next_waiting, open_agent, set_agents,
};
use keys::palette_key;
pub use keys::{KeyResult, on_key};
use panes::{
    close_pane, close_tool, dismiss, find_kind, focus, focus_main, go_to, open_as, open_file,
    open_in_main, open_side, show_git, split, toggle_file_tree, toggle_preview,
};
use tabs::close_tab;

/// How much one resize step moves a divider.
pub const RESIZE_STEP: f32 = 0.05;

pub fn update(state: &mut AppState, action: Action) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Action::Quit => {
            state.quit = true;
            fx.push(Effect::Quit);
        }

        Action::OpenPalette => {
            let plugins = state.plugins.commands().map(|c| c.task());
            let more = state.installs.iter().cloned().chain(plugins).collect();
            state.mode = Mode::Palette(PaletteState::with(more))
        }
        Action::ClosePalette => state.mode = Mode::Normal,
        Action::PaletteKey(key) => return palette_key(state, key),
        Action::PaletteRun(i) => {
            if let Mode::Palette(p) = &mut state.mode {
                let cmd = p.items.get(i).map(|item| item.action.clone());
                state.mode = Mode::Normal;
                if let Some(cmd) = cmd {
                    return update(state, cmd);
                }
            }
        }
        Action::PalettePaste(text) => {
            if let Mode::Palette(p) = &mut state.mode {
                let mut q = p.query.clone();
                // Paste may contain newlines (or CRLF on Windows); a query is one line.
                q.extend(text.chars().filter(|c| !c.is_control()));
                p.set_query(q);
            }
        }

        Action::Split { axis, kind } => split(state, axis, kind, &mut fx),
        Action::SplitBefore { axis } => {
            split(state, axis, PaneKind::Scratch, &mut fx);
            let new = state.focused();
            state.tab_mut().root.swap_sibling(new);
        }
        Action::OpenOrFocus { kind, axis } => {
            let existing = state
                .tab()
                .root
                .leaves()
                .into_iter()
                .find(|id| state.panes.get(id) == Some(&kind));
            match existing {
                Some(id) => focus(state, id),
                None => split(state, axis, kind, &mut fx),
            }
        }
        Action::ClosePane => close_pane(state, &mut fx),
        Action::Dismiss(id) => dismiss(state, id, &mut fx),
        Action::FocusNext | Action::FocusPrev => {
            let leaves = state.tab().root.leaves();
            if let Some(i) = leaves.iter().position(|id| *id == state.focused()) {
                let n = leaves.len();
                let j = if action == Action::FocusNext {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                };
                focus(state, leaves[j]);
            }
        }
        Action::FocusDir(dir) => {
            let rects = state.tab().root.rects(VIRTUAL_AREA);
            if let Some(id) = layout::neighbor(&rects, state.focused(), dir) {
                focus(state, id);
            }
        }
        Action::MovePane(dir) => {
            let id = state.focused();
            let tab = state.tab_mut();
            tab.zoomed = false;
            if !tab.root.move_pane(id, dir) {
                let msg = if tab.root.leaves().len() < 2 {
                    "Only one pane: nothing to move"
                } else {
                    "The pane is already there"
                };
                state.set_status(msg, StatusLevel::Info);
            }
        }
        Action::StartMovePane => {
            if state.tab().root.leaves().len() < 2 {
                state.set_status("Only one pane: nothing to move", StatusLevel::Info);
            } else {
                state.mode = Mode::MovePane;
            }
        }
        Action::FocusIndex(i) => match state.tab().root.leaves().get(i) {
            Some(id) => focus(state, *id),
            None => state.set_status(format!("No pane {}", i + 1), StatusLevel::Info),
        },
        Action::SetSplitRatio { path, ratio } => {
            let tab = state.tab_mut();
            tab.zoomed = false;
            tab.root.set_ratio(&path, ratio);
        }
        Action::FocusPane(id) => {
            go_to(state, id);
        }
        Action::ResizePane { axis, grow } => {
            let delta = if grow { RESIZE_STEP } else { -RESIZE_STEP };
            let focused = state.focused();
            let tab = state.tab_mut();
            tab.zoomed = false;
            if !tab.root.resize(focused, axis, delta) {
                let what = match axis {
                    Axis::Horizontal => "width",
                    Axis::Vertical => "height",
                };
                state.set_status(format!("Cannot change {what} here"), StatusLevel::Info);
            }
        }
        Action::ToggleZoom => {
            let tab = state.tab_mut();
            if tab.root.leaves().len() > 1 {
                tab.zoomed = !tab.zoomed;
            } else {
                tab.zoomed = false;
                state.set_status("Only one pane: nothing to zoom", StatusLevel::Info);
            }
        }
        Action::Arrange(how) => {
            let focused = state.focused();
            let tab = state.tab_mut();
            tab.zoomed = false;
            let mut panes = tab.root.leaves();
            if how == Arrange::Main {
                // The one in use is the large one.
                panes.retain(|p| *p != focused);
                panes.insert(0, focused);
            }
            match how.tree(&panes).filter(|_| panes.len() > 1) {
                Some(tree) => tab.root = tree,
                None => state.set_status("Only one pane: nothing to arrange", StatusLevel::Info),
            }
        }
        Action::EvenOut => {
            let tab = state.tab_mut();
            tab.zoomed = false;
            tab.root.even_out();
        }

        Action::NewTab => {
            let id = state.alloc_pane();
            state.panes.insert(id, PaneKind::Scratch);
            state.tabs.push(Tab {
                name: None,
                root: Node::leaf(id),
                focused: id,
                zoomed: false,
                last_main: Some(id),
            });
            state.active = state.tabs.len() - 1;
            fx.push(Effect::SpawnPane {
                id,
                kind: PaneKind::Scratch,
            });
        }
        Action::CloseTab => close_tab(state, &mut fx),
        Action::NextTab => state.active = (state.active + 1) % state.tabs.len(),
        Action::PrevTab => {
            state.active = (state.active + state.tabs.len() - 1) % state.tabs.len();
        }
        Action::GotoTab(i) => {
            if i < state.tabs.len() {
                state.active = i;
            } else {
                state.set_status(format!("No tab {}", i + 1), StatusLevel::Info);
            }
        }

        Action::OpenFile { path, line } => open_file(state, path, line, &mut fx),
        Action::OpenPreview(path) => open_as(state, PaneKind::Preview, path, None, &mut fx),
        Action::TogglePreview => toggle_preview(state, &mut fx),
        Action::ShowFile(path) => {
            let from = state.focused();
            open_file(state, path, None, &mut fx);
            if state.panes.contains_key(&from) {
                focus(state, from);
            }
        }
        Action::OpenFinder => {
            state.mode = Mode::Finder;
            fx.push(Effect::OpenFinder);
        }
        Action::CloseFinder => {
            if state.mode == Mode::Finder {
                state.mode = Mode::Normal;
            }
        }
        Action::ToggleFileTree => toggle_file_tree(state, &mut fx),
        Action::FindInFiles(req) => {
            state.mode = Mode::FindInFiles;
            fx.push(Effect::OpenFindInFiles(req));
        }
        Action::ShowFindPopup => state.mode = Mode::FindInFiles,
        Action::CloseFindInFiles => {
            if state.mode == Mode::FindInFiles {
                state.mode = Mode::Normal;
            }
        }
        Action::FindUsages => fx.push(Effect::FindUsages),
        Action::GotoDefinition => fx.push(Effect::GotoDefinition),
        Action::PeekDefinition => fx.push(Effect::PeekDefinition),
        Action::GotoOtherSide => fx.push(Effect::GotoOtherSide),
        Action::RestartServers => fx.push(Effect::RestartServers),
        Action::AnswerOffer(answer) => fx.push(Effect::AnswerOffer(answer)),
        Action::RewriteFile { fix } => fx.push(Effect::RewriteFile { fix }),
        Action::NewTerminal { shell } => {
            new_terminal(state, shell, &mut fx);
        }
        Action::NewRelease(version) => {
            state.set_status(
                format!("hefest {version} is out: ctrl+] p, then \"update\""),
                StatusLevel::Info,
            );
            state.new_release = Some(version);
        }
        Action::UpdateHefest => match state.update_command.clone() {
            Some(command) => {
                if let Some(id) = new_terminal(state, None, &mut fx) {
                    state.terminal_runs.insert(id, command);
                }
            }
            None => state.set_status(
                "This hefest cannot update itself: reinstall it (see the README)",
                StatusLevel::Warn,
            ),
        },
        Action::ReportProblem => {
            if let Some(command) = state.report_command.clone()
                && let Some(id) = new_terminal(state, None, &mut fx)
            {
                state.terminal_runs.insert(id, command);
            }
        }
        Action::ShellsDetected(names) => state.shells = names,
        Action::NewAgent { program } => new_agent(state, program, None, &mut fx),
        Action::AgentIn { program, folder } => {
            new_agent(state, Some(program.into()), Some(folder), &mut fx);
        }
        Action::AgentStatus {
            pane,
            status,
            detail,
            session,
            at,
        } => agent_status(state, pane, status, detail, session, at, &mut fx),
        Action::RenameAgent { pane, name } => {
            if let Some(a) = state.agents.get_mut(&pane)
                && !name.trim().is_empty()
            {
                a.name = name.trim().to_string();
                fx.push(Effect::AgentRenamed(pane));
            }
        }
        Action::AnswerAgent(request, answer) => fx.push(Effect::AnswerAgent(request, answer)),
        Action::AnswerHere(answer) => {
            let here = state.agents.get(&state.focused());
            match here.and_then(|a| a.request.clone()) {
                Some(request) => fx.push(Effect::AnswerHere(request, answer)),
                None => state.set_status(
                    "The agent in front asks for nothing. Those that do are in the overview",
                    StatusLevel::Info,
                ),
            }
        }
        Action::AskTests => fx.push(Effect::AskTests),
        Action::LetKiroReport => fx.push(Effect::LetKiroReport),
        Action::OpenHistory => {
            let pane = open_side(state, PaneKind::Agents, 0.6, &mut fx);
            focus(state, pane);
            fx.push(Effect::PaneCommand {
                pane,
                command: PaneCommand::SearchPast,
            });
        }
        Action::OpenAgent(saved) => open_agent(state, saved, &mut fx),
        Action::LeaveAgent(pane) => leave_agent(state, pane, &mut fx),
        Action::NextWaiting => next_waiting(state, &mut fx),
        Action::SetAgents { background, past } => set_agents(state, background, past, &mut fx),
        Action::StopAgent { id, name, sure } => {
            if sure {
                fx.push(Effect::StopAgent(id));
            } else {
                ask_to_stop(state, id, name);
            }
        }
        Action::RenamePast { session, name } => {
            let name = name.trim().to_string();
            if !name.is_empty() {
                if let Some(p) = state.past.iter_mut().find(|p| p.session == session) {
                    p.title.clone_from(&name);
                }
                fx.push(Effect::RenamePast { session, name });
            }
        }
        Action::ForgetPast(session) => {
            state.past.retain(|p| p.session != session);
            fx.push(Effect::ForgetPast(session));
        }
        Action::OpenAgents => {
            let id = open_side(state, PaneKind::Agents, 0.6, &mut fx);
            focus(state, id);
        }
        Action::OpenWorktrees => {
            let id = open_side(state, PaneKind::Worktrees, 0.5, &mut fx);
            focus(state, id);
        }
        Action::Tree(command) => fx.push(Effect::Tree(command)),
        Action::OpenTickets => {
            let id = open_side(state, PaneKind::Tickets, 0.5, &mut fx);
            focus(state, id);
        }
        Action::Ticket(command) => fx.push(Effect::Ticket(command)),
        Action::KeepAwake(change) => {
            let awake = &mut state.config.awake;
            match change {
                KeepAwake::When(when) => awake.when = when,
                KeepAwake::Screen => awake.screen = !awake.screen,
            }
            fx.push(Effect::KeepAwake);
        }
        Action::SwitchFilesShown(what) => {
            state.config.files.switch(what);
            fx.push(Effect::FilesShown(what));
        }
        Action::SetTheme(name) => {
            state.config.ui.theme = name;
            fx.push(Effect::Theme);
        }
        Action::AttachToAgent => fx.push(Effect::AttachToAgent),
        Action::CreateBrain => fx.push(Effect::CreateBrain),
        Action::OpenBrain => {
            let id = open_side(state, PaneKind::Brain, 0.55, &mut fx);
            focus(state, id);
            fx.push(Effect::PaneCommand {
                pane: id,
                command: PaneCommand::ListNotes,
            });
        }
        Action::NoteFromSelection => fx.push(Effect::NoteFromSelection),
        Action::CopyBrainContext => fx.push(Effect::CopyBrainContext),
        Action::NavBack => fx.push(Effect::Navigate { back: true }),
        Action::NavForward => fx.push(Effect::Navigate { back: false }),
        Action::OpenSearch => {
            let existing = find_kind(state, PaneKind::Search);
            match existing {
                Some(id) => focus(state, id),
                None => {
                    let id = state.alloc_pane();
                    state.panes.insert(id, PaneKind::Search);
                    let tab = state.tab_mut();
                    tab.root.wrap(id, Axis::Vertical, 0.6, false);
                    tab.zoomed = false;
                    fx.push(Effect::SpawnPane {
                        id,
                        kind: PaneKind::Search,
                    });
                    focus(state, id);
                }
            }
        }
        Action::ToggleGit => match find_kind(state, PaneKind::Git) {
            Some(id) if state.focused() == id => close_tool(state, id, &mut fx),
            _ => {
                show_git(state, &mut fx);
            }
        },
        Action::OpenDiff(target) => {
            let pane = open_in_main(state, PaneKind::Diff, &mut fx);
            fx.push(Effect::ShowDiff { pane, target });
        }
        Action::OpenLog => {
            open_in_main(state, PaneKind::Log, &mut fx);
        }
        Action::Git(cmd) => match cmd {
            GitCommand::Clone => {
                state.mode = Mode::Prompt(Prompt::new(PromptKind::CloneUrl, String::new()));
            }
            GitCommand::Stash => {
                state.mode = Mode::Prompt(Prompt::new(PromptKind::StashMessage, String::new()));
            }
            GitCommand::Commit
            | GitCommand::WriteMessage
            | GitCommand::Amend
            | GitCommand::NextRepo
            | GitCommand::Branches => {
                show_git(state, &mut fx);
                fx.push(Effect::Git(cmd));
            }
            _ => fx.push(Effect::Git(cmd)),
        },
        Action::SetGitSummary(summary) => state.git = summary,
        Action::OpenPrompt { kind, text } => state.mode = Mode::Prompt(Prompt::new(kind, text)),
        Action::PromptKey(key) => {
            if let Mode::Prompt(p) = &mut state.mode {
                match p.key(key) {
                    PromptOutcome::Continue => {}
                    PromptOutcome::Cancel => state.mode = Mode::Normal,
                    PromptOutcome::Submit => {
                        if let Mode::Prompt(p) = std::mem::replace(&mut state.mode, Mode::Normal) {
                            fx.push(Effect::PromptSubmit {
                                kind: p.kind,
                                text: p.text.trim().to_string(),
                            });
                        }
                    }
                }
            }
        }
        Action::PromptPaste(text) => {
            if let Mode::Prompt(p) = &mut state.mode {
                p.insert(&text);
            }
        }
        Action::ClosePrompt => {
            if matches!(state.mode, Mode::Prompt(_)) {
                state.mode = Mode::Normal;
            }
        }
        Action::Choose(choose) => {
            // A list that took a while to make does not take the place of a waiting question.
            if !matches!(&state.mode, Mode::Choose(c) if c.cancel.is_some()) {
                state.mode = Mode::Choose(choose);
            }
        }
        Action::ChooseKey(key) => {
            if let Mode::Choose(c) = &mut state.mode {
                match c.key(key) {
                    Chosen::Not => {}
                    Chosen::Cancel => return update(state, Action::CloseChoose),
                    Chosen::Run(i) => return update(state, Action::ChooseRun(i)),
                }
            }
        }
        Action::ChooseRun(i) => {
            if let Mode::Choose(c) = &mut state.mode {
                let action = c.items.get(i).map(|item| item.action.clone());
                state.mode = Mode::Normal;
                if let Some(action) = action {
                    return update(state, action);
                }
            }
        }
        Action::CloseChoose => {
            if let Mode::Choose(c) = &mut state.mode {
                let cancel = c.cancel.take();
                state.mode = Mode::Normal;
                if let Some(action) = cancel {
                    return update(state, *action);
                }
            }
        }
        Action::Task(what) => fx.push(Effect::Task(what)),
        Action::StartTask(task) => fx.push(Effect::StartTask(task)),
        Action::RunTask(task) => run_task(state, task, &mut fx),
        Action::OpenWorkspace(path) => fx.push(Effect::OpenWorkspace(path)),
        Action::AddFolder(path) => fx.push(Effect::AddFolder(path)),
        Action::RemoveFolder(path) => fx.push(Effect::RemoveFolder(path)),
        Action::FilesMoved { from, to } => {
            for (pane, path) in &mut state.paths {
                if let Ok(rest) = path.strip_prefix(&from) {
                    *path = if rest.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(rest)
                    };
                    fx.push(Effect::OpenInPane {
                        pane: *pane,
                        path: path.clone(),
                        line: None,
                    });
                }
            }
        }
        Action::SetRecent(recent) => state.recent = recent,
        Action::WorkspaceOpened => {
            fx.extend(state.panes.keys().map(|id| Effect::LeavePane(*id)));
            state.panes.clear();
            state.paths.clear();
            state.git = None;
            let id = state.alloc_pane();
            state.panes.insert(id, PaneKind::Welcome);
            state.tabs = vec![Tab {
                name: None,
                root: Node::leaf(id),
                focused: id,
                zoomed: false,
                last_main: Some(id),
            }];
            state.active = 0;
            fx.push(Effect::SpawnPane {
                id,
                kind: PaneKind::Welcome,
            });
            toggle_file_tree(state, &mut fx);
        }
        Action::PaneCommand(command) => fx.push(Effect::PaneCommand {
            pane: state.focused(),
            command,
        }),

        Action::SaveLayout => fx.push(Effect::SaveLayout(state.snapshot())),
        Action::LoadLayout => fx.push(Effect::LoadLayout),
        Action::OpenSetup => fx.push(Effect::OpenSetup),
        Action::AnswerSetup(answer) => fx.push(Effect::AnswerSetup(answer)),
        Action::AskTrust => fx.push(Effect::AskTrust),
        Action::Trust(folder, yes) => fx.push(Effect::Trust(folder, yes)),
        Action::CreateSetup => fx.push(Effect::CreateSetup),
        Action::SetFolder(folder) => state.folder = Some(folder),
        Action::ApplyLayout(snap) => match snap.validate() {
            Ok(()) => {
                fx.extend(state.panes.keys().map(|id| Effect::LeavePane(*id)));
                state.restore(snap);
                fx.extend(state.panes.iter().map(|(id, kind)| Effect::SpawnPane {
                    id: *id,
                    kind: *kind,
                }));
                fx.extend(state.paths.iter().map(|(id, path)| Effect::OpenInPane {
                    pane: *id,
                    path: path.clone(),
                    line: None,
                }));
                state.mode = Mode::Normal;
                state.set_status("Layout loaded", StatusLevel::Info);
            }
            Err(e) => state.set_status(format!("Invalid layout: {e}"), StatusLevel::Error),
        },

        Action::SetStatus { text, level } => state.set_status(text, level),
        Action::ClearStatus(seq) => {
            if state.status.as_ref().is_some_and(|s| s.seq == seq) {
                state.status = None;
            }
        }
    }
    // An agent whose pane was closed, one way or another, is no longer there.
    let panes = &state.panes;
    state.agents.retain(|id, _| panes.contains_key(id));
    fx
}

/// Runs a task in the terminal it ran in before, in whichever tab that is, or in a new one.
fn run_task(state: &mut AppState, task: Task, fx: &mut Vec<Effect>) {
    let panes = &state.panes;
    state.terminal_tasks.retain(|id, _| panes.contains_key(id));
    let mut before = state.terminal_tasks.iter();
    let before = before.find(|(_, t)| t.slot == task.slot).map(|(id, _)| *id);
    let place = before.and_then(|id| {
        let tab = state.tabs.iter().position(|t| t.root.contains(id))?;
        Some((id, tab))
    });
    if let Some((id, tab)) = place {
        state.active = tab;
        focus(state, id);
        state.terminal_tasks.insert(id, task);
        fx.push(Effect::RunAgain(id));
    } else if let Some(id) = new_terminal(state, None, fx) {
        state.terminal_tasks.insert(id, task);
    }
}

/// Opens a terminal below the main pane (in the lower third); its id.
fn new_terminal(
    state: &mut AppState,
    shell: Option<String>,
    fx: &mut Vec<Effect>,
) -> Option<hefest_core::model::layout::PaneId> {
    let panes = &state.panes;
    state.terminal_shells.retain(|id, _| panes.contains_key(id));
    focus_main(state);
    split(state, Axis::Vertical, PaneKind::Terminal, fx);
    let id = state.focused();
    if state.kind_of(id) != Some(PaneKind::Terminal) {
        return None;
    }
    state.tab_mut().root.set_ratio_of(id, 0.65);
    if let Some(shell) = shell.filter(|s| !s.trim().is_empty()) {
        state.terminal_shells.insert(id, shell);
    }
    Some(id)
}
