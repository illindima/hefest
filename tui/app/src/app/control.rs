//! What agents do with this window (see `hefest_agents::control`). It is done beside what the user
//! has in front, who keeps the keyboard: an agent shows something, and never takes over.

use std::path::PathBuf;

use hefest_agents::control::{self, MOST, Panel, Request, Taken};
use hefest_agents::names::branch_of;
use hefest_core::model::find::SearchQuery;
use hefest_core::model::layout::Axis;
use hefest_core::{DiffTarget, PaneId, PaneKind};
use hefest_git::GitError;
use hefest_sys::trust;
use hefest_tui_state::{Action, Mode, StatusLevel};
use hefest_tui_view::PaneMsg;

use super::App;
use super::trees::TreesReply;

impl App {
    /// Does it, or says why not, and tells the agent and the user.
    pub(super) fn do_for_agent(&mut self, id: PaneId, taken: Taken) {
        let Some(name) = self.state.agents.get(&id).map(|a| a.name.clone()) else {
            return;
        };
        if !self.state.config.agents.control {
            return taken.answer(Err("The user has turned this off (agents.control)".into()));
        }
        let said = match taken.request.clone() {
            Request::Look => return taken.answer(Ok(self.told_of_window(id))),
            Request::NewSession { name, task, agent } => {
                return self.session_of_agent(id, taken, name, task, agent.as_deref());
            }
            Request::GoToSession { .. } => {
                Err("In the terminal every session is a pane, so all are in view already".into())
            }
            _ if self.state.mode != Mode::Normal => {
                Err("The user has a menu or a question open. Try again in a moment".into())
            }
            request => {
                let front = self.state.focused();
                let said = self.show_for_agent(id, request);
                // The user goes on where they were.
                if self.state.panes.contains_key(&front) {
                    self.dispatch(Action::FocusPane(front));
                }
                said
            }
        };
        if let Ok(said) = &said {
            self.set_status(format!("“{name}”: {said}"), StatusLevel::Info);
        }
        taken.answer(said);
    }

    fn show_for_agent(&mut self, id: PaneId, request: Request) -> Result<String, String> {
        let folder = self.agent_folder(id);
        let folders: Vec<PathBuf> = self.folders().cloned().collect();
        let said = match request {
            Request::OpenFile { path, line } => {
                let path = control::file_in(&path, &folder, &folders)?;
                let shown = self.index.places().show(&path);
                self.make_room();
                let line = line.map(|n| n.saturating_sub(1));
                self.dispatch(Action::OpenFile { path, line });
                format!("opened {shown}")
            }
            Request::OpenChanges { path: Some(path) } => {
                let path = control::file_in(&path, &folder, &folders)?;
                let shown = self.index.places().show(&path);
                let of = self.repo_of(&path);
                let of = of.ok_or(format!("{shown} is in no repository that is open"))?;
                let target = self.at_repo(of, |app| app.change_at(&path)).flatten();
                let target =
                    target.ok_or(format!("{shown} has not changed since the last commit"))?;
                self.make_room();
                self.at_repo(of, |app| app.dispatch(Action::OpenDiff(target)));
                format!("opened the changes of {shown}")
            }
            // One in a worktree that is not open here: git shows this window another.
            Request::OpenChanges { path: None } if !folders.contains(&folder) => {
                self.make_room();
                self.dispatch(Action::OpenDiff(DiffTarget::Tree(folder)));
                "opened the changes of its worktree".into()
            }
            Request::OpenChanges { path: None } => self.panel_for_agent(Panel::Changes),
            Request::Search {
                text,
                files,
                regex,
                words,
            } => {
                let said = format!("searches for “{text}”");
                self.dispatch(Action::OpenSearch);
                let all = self.state.tab().root.leaves();
                let is_it = |p: &PaneId| self.state.kind_of(*p) == Some(PaneKind::Search);
                let pane = all.into_iter().find(is_it);
                let pane = pane.ok_or("There is no room for a search")?;
                let query = SearchQuery {
                    pattern: text,
                    regex,
                    whole_word: words,
                    mask: files,
                    ..SearchQuery::default()
                };
                let (shown, hits) = (query.clone(), Vec::new());
                self.send_to(pane, PaneMsg::ShowResults { query: shown, hits });
                self.start_search(pane, query);
                said
            }
            Request::NewAgent { task, agent } => {
                let program = self.program_for(id, agent.as_deref())?;
                if self.state.agents.len() >= MOST {
                    return Err(format!("There are {MOST} agents here already"));
                }
                let waits = task.is_some();
                let before = self.state.agents.len();
                self.agent_with(program.clone(), folder, task);
                if self.state.agents.len() == before {
                    return Err(format!("There is no room for {program}"));
                }
                match waits {
                    true => format!("started {program}. Its task waits there for you to send it"),
                    false => format!("started {program}"),
                }
            }
            Request::OpenTerminal => {
                self.dispatch(Action::NewTerminal { shell: None });
                "opened a terminal".into()
            }
            Request::ShowPanel { panel } => self.panel_for_agent(panel),
            Request::Arrange { how } => {
                self.dispatch(Action::Arrange(how.into()));
                "arranged the panes".into()
            }
            Request::Look | Request::NewSession { .. } | Request::GoToSession { .. } => {
                return Err("It was to be done in another way".into());
            }
        };
        Ok(said)
    }

    /// What is opened next replaces nothing the user has in front.
    fn make_room(&mut self) {
        let front = self.state.focused();
        let kind = self.state.kind_of(front);
        if !matches!(kind, Some(PaneKind::Editor | PaneKind::Preview)) {
            return;
        }
        let all = self.state.tab().root.leaves();
        let main = |p: &PaneId| self.state.kind_of(*p).is_some_and(PaneKind::is_main);
        match all.into_iter().find(|p| *p != front && main(p)) {
            Some(other) => self.dispatch(Action::FocusPane(other)),
            None => self.dispatch(Action::Split {
                axis: Axis::Horizontal,
                kind: PaneKind::Scratch,
            }),
        }
    }

    fn panel_for_agent(&mut self, panel: Panel) -> String {
        let (kind, action, name) = match panel {
            Panel::Files => (PaneKind::FileTree, Action::ToggleFileTree, "files"),
            Panel::Changes => (PaneKind::Git, Action::ToggleGit, "changes"),
            Panel::Worktrees => (PaneKind::Worktrees, Action::OpenWorktrees, "worktrees"),
            Panel::Agents => (PaneKind::Agents, Action::OpenAgents, "agents"),
            Panel::Tasks => (PaneKind::Tickets, Action::OpenTickets, "tasks"),
            Panel::Notes => (PaneKind::Brain, Action::OpenBrain, "notes"),
        };
        let all = self.state.tab().root.leaves();
        let shown = all.into_iter().any(|p| self.state.kind_of(p) == Some(kind));
        // Two of these would close what is in front.
        if !shown {
            self.dispatch(action);
        }
        format!("shows {name}")
    }

    fn program_for(&self, id: PaneId, named: Option<&str>) -> Result<String, String> {
        let own = self.state.agents.get(&id).ok_or("This agent is not here")?;
        let all = self.agent_programs().into_iter().map(|(name, _)| name);
        let program = control::program(named, &own.program, all)?;
        hefest_agents::start::program(&program, &self.state.config.agents)?;
        Ok(program)
    }

    /// A worktree of its own with an agent in it, in a pane beside the others.
    fn session_of_agent(
        &mut self,
        id: PaneId,
        taken: Taken,
        name: String,
        task: Option<String>,
        agent: Option<&str>,
    ) {
        let agent = match self.program_for(id, agent) {
            Ok(program) => program,
            Err(e) => return taken.answer(Err(e)),
        };
        if self.state.agents.len() >= MOST {
            return taken.answer(Err(format!("There are {MOST} agents here already")));
        }
        let branch = branch_of(&name);
        if branch.is_empty() {
            return taken.answer(Err("Say in a word or two what it is for".into()));
        }
        let folder = self.agent_folder(id);
        let root = self.repo_of(&folder);
        let top = |app: &mut Self| Some(app.git.repo.as_ref()?.workdir().to_path_buf());
        let root = root.and_then(|of| self.at_repo(of, top)?);
        self.set_status(
            format!("Making a worktree for {branch}…"),
            StatusLevel::Info,
        );
        let trusts = self.trust_file.clone();
        self.in_repo(root.unwrap_or(folder), move |repo| {
            let make = || {
                let path = repo.add_tree(&repo.free_branch(&branch)?)?;
                // The same repository, by the same authors: git would have refused.
                if let Some(file) = trusts {
                    let kept = trust::keep(&file, &path, true);
                    kept.map_err(|e| GitError::Io(e.to_string()))?;
                }
                Ok(path)
            };
            let ask = task.or(Some(name));
            match make() {
                Ok(path) => Ok(TreesReply::Begun {
                    path,
                    agent,
                    ask,
                    taken,
                }),
                Err(e) => {
                    taken.answer(Err(match &e {
                        GitError::Untrusted => "The user has not trusted this repository".into(),
                        e => e.to_string(),
                    }));
                    Err(e)
                }
            }
        });
    }

    pub(super) fn session_begun(
        &mut self,
        path: PathBuf,
        agent: String,
        ask: Option<String>,
        taken: Taken,
    ) {
        let front = self.state.focused();
        let folder = path.display().to_string();
        let said = format!(
            "It has begun in {folder}. Its task waits in the prompt of {agent} there: the user reads and sends it"
        );
        self.agent_with(agent, path, ask);
        if self.state.panes.contains_key(&front) {
            self.dispatch(Action::FocusPane(front));
        }
        self.set_status(format!("A new agent waits in {folder}"), StatusLevel::Info);
        taken.answer(Ok(said));
    }

    /// What is open, for an agent to read.
    fn told_of_window(&self, id: PaneId) -> String {
        let mut out = String::from("Folders:");
        for folder in self.folders() {
            out += &format!("\n- {}", folder.display());
        }
        out += "\n\nPanes:";
        for pane in self.state.tab().root.leaves() {
            let Some(kind) = self.state.kind_of(pane).filter(|k| *k != PaneKind::Agent) else {
                continue;
            };
            let path = self.state.paths.get(&pane);
            let kind = || format!("{kind:?}").to_lowercase();
            let what = path.map_or_else(kind, |p| self.index.places().show(p));
            out += &format!("\n- {what}");
        }
        out += "\n\nAgents:";
        for (pane, a) in &self.state.agents {
            let you = if *pane == id { " (you)" } else { "" };
            let detail = Some(a.detail.trim()).filter(|d| !d.is_empty());
            let detail = detail.map(|d| format!(", {d}")).unwrap_or_default();
            let (name, program, status) = (&a.name, &a.program, a.status.label());
            out += &format!("\n- {name}{you}: {program}, {status}{detail}");
            if let Some(folder) = &a.folder {
                out += &format!(", in {}", folder.display());
            }
        }
        for b in &self.state.background {
            let status = b.status.map_or("running", |s| s.label());
            out += &format!("\n- {}: {}, {status}, not shown", b.name, b.program);
        }
        out
    }
}
