//! Agent panes: Claude Code, Copilot, Codex, Kiro or a custom agent CLI running in a terminal,
//! with their full interface. What Hefest adds is in `hefest-agents`: live status, agents that go on
//! when Hefest is closed, and past conversations. Here it meets the panes and the state.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hefest_agents::{
    Answer, Asks, Change, Host, INITIAL, Look, Track, Watch, With, ask, checks, history, kiro,
    live, names,
};
use hefest_core::model::agent::Request;
use hefest_core::{AgentStatus, PaneId, PaneKind};
use hefest_term::Terminal;
use hefest_tui_state::{Action, PromptKind, StatusLevel};
use hefest_tui_view::{Attachment, PaneMsg};

use super::App;
use crate::services::AppMsg;

/// How often what the agents report is read.
const POLL: Duration = Duration::from_millis(250);
/// How often the agents that run without a pane are looked at.
const LOOK: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
pub(crate) struct Agents {
    pub host: Host,
    tracks: HashMap<PaneId, Track>,
    pub next_poll: Option<Instant>,
    /// Alert through the outer terminal (bell, desktop notification).
    pub notify: bool,
    /// Looks at those that run without a pane, and at past conversations.
    watch: Option<Arc<Mutex<Watch>>>,
    pub next_look: Option<Instant>,
    /// What agents ask to be allowed.
    asks: Asks,
}

impl App {
    /// Where the agents of this run report to, and whether alerts reach the outer terminal.
    pub fn set_agent_dir(&mut self, dir: PathBuf, notify: bool) {
        self.agents.host.dir = Some(dir);
        self.agents.host.hefest = std::env::current_exe().unwrap_or_default();
        self.agents.notify = notify;
    }

    /// Lets agents go on when Hefest is closed, notes their conversations, and looks at both.
    pub fn keep_agents(&mut self, host: Host) {
        self.agents.asks = Asks::new(host.state_dir.as_deref());
        self.agents.host = host;
        let host = &self.agents.host;
        let watch = Watch::new(host.keepers.clone(), host.history.clone());
        self.agents.watch = Some(Arc::new(Mutex::new(watch)));
        self.look_at_others();
    }

    pub(super) fn look_at_others(&mut self) {
        self.agents.next_look = None;
        let Some(watch) = self.agents.watch.clone() else {
            return;
        };
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let look = watch.lock().map(|mut w| w.look()).unwrap_or_default();
            let _ = tx.send(AppMsg::Agents(look));
        });
    }

    /// Whether there is anything new in it.
    pub(super) fn on_look(&mut self, look: Look) -> bool {
        self.agents.next_look = Some(Instant::now() + LOOK);
        let mut changed = false;
        for (id, name) in look.renamed {
            let mut here = self.state.agents.values_mut();
            if let Some(a) = here.find(|a| a.live.as_ref() == Some(&id) && a.name != name) {
                a.name = name;
                changed = true;
            }
        }
        let shown = |id: &String| {
            let mut here = self.state.agents.values();
            here.any(|a| a.live.as_ref() == Some(id))
        };
        let mut background = look.running;
        background.retain(|b| !shown(&b.id));
        let asked = self.agents.asks.look();
        if let Some(keepers) = &self.agents.host.keepers {
            for b in &mut background {
                b.request = ask::of(&asked, &keepers.events(&b.id));
            }
        }
        if background != self.state.background || look.past.is_some() {
            let past = look.past;
            self.dispatch(Action::SetAgents { background, past });
            changed = true;
        }
        changed
    }

    /// How many agents go on when this closes.
    pub fn agents_left(&self) -> usize {
        let here = self.state.agents.values();
        let here = here.filter(|a| a.live.is_some() && a.status != AgentStatus::Exited);
        here.count() + self.state.background.len()
    }

    /// `agent.choose`: opens the agent typed in the prompt.
    pub(super) fn new_agent_named(&mut self, name: String) {
        let name = name.trim().to_string();
        let all = self.state.config.agents.choices();
        let known = name.is_empty() || all.iter().any(|(n, _)| *n == name);
        if known {
            let program = (!name.is_empty()).then(|| name.into());
            self.dispatch(Action::NewAgent { program });
        } else {
            self.set_status(
                format!("No agent named {name}: add agents.custom.{name} to config.yaml"),
                StatusLevel::Warn,
            );
        }
    }

    /// Where it works: another worktree, while that is there, or the open folder.
    pub(super) fn agent_folder(&self, id: PaneId) -> PathBuf {
        let info = self.state.agents.get(&id);
        let folder = info.and_then(|a| a.folder.clone()).filter(|f| f.is_dir());
        folder.unwrap_or_else(|| self.index.root().to_path_buf())
    }

    /// Starts the program of agent pane `id`, or shows it if it is running.
    pub(super) fn start_agent(&mut self, id: PaneId) {
        let folder = self.agent_folder(id);
        let Some(mut info) = self.state.agents.get(&id).cloned() else {
            return;
        };
        let kiro = info.program == "kiro";
        let new = info.session.is_none() && info.live.is_none();
        if new && names::stand_in(&info.program, &info.name) {
            let others = self.state.agents.iter().filter(|(i, _)| **i != id);
            info.name = names::first(&info.program, &folder, others.map(|(_, a)| a));
        }
        let mut track = self.agents.tracks.remove(&id).unwrap_or_default();
        let brain = self.brain_dirs_of(&folder);
        // One in the main folder works in the others too, if the user trusts them.
        let main = folder == self.index.root();
        let more = self.folders().skip(1);
        let more = more.filter(|f| main && self.trusts.yes(f));
        let more: Vec<PathBuf> = more.cloned().collect();
        let with = With {
            id: id.0,
            folder: &folder,
            more: &more,
            config: &self.state.config.agents,
            brain: brain.as_ref().filter(|_| self.state.config.brain.mcp),
        };
        // What is not found out about it in the following is that it starts.
        info.status = AgentStatus::Starting;
        info.detail.clear();
        let begun = self.agents.host.begin(&mut info, &mut track, with);
        let tx = self.msg_tx.clone();
        let notify = Arc::new(move || {
            let _ = tx.send(AppMsg::TerminalActivity(id));
        });
        let terminal = begun.and_then(|b| match b.open {
            Some(open) => Terminal::join(b.spawn, INITIAL.0, INITIAL.1, notify, open),
            None => Terminal::spawn(b.spawn, INITIAL.0, INITIAL.1, notify),
        });
        self.agents.tracks.insert(id, track);
        match terminal {
            Ok(t) => {
                if self.state.focused() == id {
                    info.seen = true;
                }
                self.state.agents.insert(id, info);
                self.send_to(id, PaneMsg::Terminal(Box::new(t)));
                self.agents.next_poll = Some(Instant::now() + POLL);
                if kiro {
                    self.ask_about_kiro();
                }
            }
            Err(e) => {
                self.set_status(e.clone(), StatusLevel::Error);
                self.send_to(id, PaneMsg::TerminalFailed(e));
            }
        }
    }

    /// A new agent in a folder. What to `ask` it is typed for the user when it listens.
    pub(super) fn agent_with(&mut self, program: String, folder: PathBuf, ask: Option<String>) {
        self.dispatch(Action::AgentIn { program, folder });
        let track = self.agents.tracks.get_mut(&self.state.focused());
        if let Some((track, ask)) = track.zip(ask) {
            track.ask(ask);
        }
    }

    /// Starts an agent again after its program ended (enter in the pane).
    pub(super) fn restart_agent(&mut self, id: PaneId) {
        let track = self.agents.tracks.get(&id);
        if let Some((track, info)) = track.zip(self.state.agents.get_mut(&id)) {
            track.again(info);
        }
        self.start_agent(id);
    }

    // ---- what they ask, and what they have to pass ---------------------------------------

    pub(super) fn answer_agent(&mut self, request: &Request, answer: Answer) {
        match self.agents.asks.answer(request, answer) {
            Ok(()) => {
                let here = self.state.agents.values_mut();
                let requests = here.map(|a| &mut a.request);
                let others = self.state.background.iter_mut().map(|b| &mut b.request);
                for r in requests
                    .chain(others)
                    .filter(|r| r.as_ref() == Some(request))
                {
                    *r = None;
                }
                let text = match answer {
                    Answer::Allow => "Allowed, this once",
                    Answer::Deny => "You said no: the agent is told",
                    Answer::There => "The agent asks in its terminal",
                };
                self.set_status(text, StatusLevel::Info);
            }
            Err(e) => self.set_status(e, StatusLevel::Warn),
        }
    }

    /// With a key, for the agent in front. What was not on the screen in full is shown first.
    pub(super) fn answer_here(&mut self, request: &Request, answer: Answer) {
        if answer != Answer::Allow || self.panes.showed(&request.id) {
            return self.answer_agent(request, answer);
        }
        self.dispatch(Action::OpenAgents);
        let text = "Read all of it here first, then y allows it";
        self.set_status(text, StatusLevel::Info);
    }

    /// Asks for the tests of the repository the agent in front works in, or the open one.
    pub(super) fn ask_tests(&mut self) {
        let front = self.state.focused();
        let folder = match self.state.agents.contains_key(&front) {
            true => self.agent_folder(front),
            false => self.index.root().to_path_buf(),
        };
        let Some(data) = &self.agents.host.data_dir else {
            return;
        };
        let set = checks::command(&checks::file(data), &folder);
        let text = set.unwrap_or_else(|| checks::usual(&folder).to_string());
        let kind = PromptKind::Tests { folder };
        self.dispatch(Action::OpenPrompt { kind, text });
    }

    pub(super) fn set_tests(&mut self, folder: PathBuf, command: &str) {
        let Some(data) = &self.agents.host.data_dir else {
            return;
        };
        if let Err(e) = checks::set(&checks::file(data), &folder, command) {
            let text = format!("The tests could not be kept: {e}");
            return self.set_status(text, StatusLevel::Error);
        }
        let text = match command.trim() {
            "" => "Agents are done here without tests".to_string(),
            command => format!("Agents are done here when this passes: {command}"),
        };
        self.set_status(text, StatusLevel::Info);
        // They run what agents wrote, so only where you trust the folder.
        if !command.trim().is_empty() && self.trusts_folder(&folder).is_none() {
            self.ask_trust(folder);
        }
    }

    fn trusts_folder(&self, folder: &std::path::Path) -> Option<bool> {
        let file = self.trust_file.as_ref();
        let kept = || file.and_then(|f| hefest_sys::trust::answer(f, folder));
        self.trusts.answer(folder).or_else(kept)
    }

    /// Writes the file for Kiro's reports. One that runs is left alone: it reads them at its start.
    pub(super) fn let_kiro_report(&mut self) {
        let Some(file) = kiro::file() else {
            let text = "Hefest cannot do that for Kiro on this system";
            return self.set_status(text, StatusLevel::Warn);
        };
        let (text, level) = match kiro::set(&file) {
            Ok(()) => (
                "From its next start, Kiro tells Hefest what it does".to_string(),
                StatusLevel::Info,
            ),
            Err(e) => (
                format!("Cannot write {}: {e}", file.display()),
                StatusLevel::Error,
            ),
        };
        self.set_status(text, level);
    }

    /// Asks once whether Kiro may report, when the first one starts.
    fn ask_about_kiro(&mut self) {
        let state_dir = self.agents.host.state_dir.as_deref();
        if self.state.mode == hefest_tui_state::Mode::Normal
            && state_dir.and_then(kiro::ask_once).is_some()
        {
            let (title, about) = (kiro::TITLE.to_string(), kiro::TEXT.to_string());
            self.confirm(title, about, "Let it", Action::LetKiroReport);
        }
    }

    pub(super) fn forget_agent(&mut self, id: PaneId) {
        self.agents.tracks.remove(&id);
    }

    fn agent_changed(&mut self, pane: PaneId, change: Change) {
        self.dispatch(Action::AgentStatus {
            pane,
            status: change.status,
            detail: change.detail,
            session: change.session,
            at: change.at,
        });
    }

    /// An agent pane's terminal printed something.
    pub(super) fn agent_output(&mut self, pane: PaneId) {
        let track = self.agents.tracks.get_mut(&pane);
        let Some((track, info)) = track.zip(self.state.agents.get(&pane)) else {
            return;
        };
        if let Some(change) = track.output(info) {
            self.agent_changed(pane, change);
        }
        self.agents.next_poll.get_or_insert(Instant::now() + POLL);
    }

    /// The program in an agent pane rang the bell.
    pub(super) fn agent_bell(&mut self, pane: PaneId) {
        let track = self.agents.tracks.get(&pane);
        let info = self.state.agents.get(&pane);
        if let Some(change) = track.zip(info).and_then(|(t, i)| t.bell(i)) {
            self.agent_changed(pane, change);
        }
    }

    /// Reads what the agents did, notices quiet and ended ones. Returns whether anything
    /// changed.
    pub(super) fn poll_agents(&mut self) -> bool {
        self.agents.next_poll = None;
        let asked = self.agents.asks.look();
        let panes: Vec<PaneId> = self.agents.tracks.keys().copied().collect();
        let mut changed = false;
        for pane in panes {
            let shown = self.panes.get(pane);
            let ended = shown.is_some_and(|p| p.exited());
            let failed = shown.and_then(|p| p.failed());
            let track = self.agents.tracks.get_mut(&pane);
            let Some((track, info)) = track.zip(self.state.agents.get_mut(&pane)) else {
                continue;
            };
            let mut lost = None;
            if ended && info.status != AgentStatus::Exited {
                if let Some(why) = failed {
                    let name = info.name.clone();
                    if track.stay_here() {
                        // Better one that ends with Hefest than none.
                        tracing::warn!("agents: {name} has no process of its own: {why}");
                        self.start_agent(pane);
                        let text = format!("“{name}” ends when Hefest is closed: {why}");
                        self.set_status(text, StatusLevel::Warn);
                        changed = true;
                        continue;
                    }
                    lost = Some(format!("“{name}”: {why}"));
                } else if track.try_again(info) {
                    self.start_agent(pane);
                    changed = true;
                    continue;
                }
            }
            let request = track.asks(&asked);
            if info.request != request {
                info.request = request;
                changed = true;
            }
            let (news, wants) = (track.look(info, ended), track.wants());
            if let Some(ask) = track.due(info)
                && let Some(p) = self.panes.get_mut(pane)
            {
                let mode = p.as_terminal().map(Terminal::mode).unwrap_or_default();
                p.handle_paste(&hefest_term::unsent(&ask, mode));
                changed = true;
            }
            if let Some(name) = track.name(info) {
                info.name = name.to_string();
                if let Some(t) = self.panes.get(pane).and_then(|p| p.as_terminal()) {
                    live::rename(t, &info.name);
                }
                changed = true;
            }
            if let Some(text) = lost {
                self.set_status(text, StatusLevel::Warn);
            }
            for change in news {
                self.agent_changed(pane, change);
                changed = true;
            }
            for taken in wants {
                self.do_for_agent(pane, taken);
                changed = true;
            }
        }
        if !self.agents.tracks.is_empty() {
            self.agents.next_poll = Some(Instant::now() + POLL);
        }
        changed
    }

    /// The user gave the agent in `pane` another name.
    pub(super) fn agent_renamed(&mut self, pane: PaneId) {
        let Some(info) = self.state.agents.get(&pane) else {
            return;
        };
        if let Some(t) = self.panes.get(pane).and_then(|p| p.as_terminal()) {
            live::rename(t, &info.name);
        }
        if let Some((file, session)) = self.agents.host.history.as_ref().zip(info.session.as_ref())
        {
            history::rename(file, session, &info.name);
        }
    }

    /// Ends an agent that runs without a pane.
    pub(super) fn stop_agent(&mut self, id: String) {
        let Some(keepers) = self.agents.host.keepers.clone() else {
            return;
        };
        let name = self.state.background.iter().find(|b| b.id == id);
        let name = name.map_or_else(|| "agent".to_string(), |b| b.name.clone());
        let (watch, tx) = (self.agents.watch.clone(), self.msg_tx.clone());
        tokio::task::spawn_blocking(move || {
            let result = keepers.stop(&id);
            let _ = tx.send(AppMsg::AgentStopped { name, result });
            if let Some(Ok(mut watch)) = watch.as_ref().map(|w| w.lock()) {
                let _ = tx.send(AppMsg::Agents(watch.look()));
            }
        });
    }

    pub(super) fn agent_stopped(&mut self, name: &str, result: Result<(), String>) {
        match result {
            Ok(()) => self.set_status(format!("“{name}” has ended"), StatusLevel::Info),
            Err(e) => {
                let text = format!("Cannot stop “{name}”: {e}");
                self.set_status(text, StatusLevel::Error);
            }
        }
    }

    pub(super) fn change_history(&mut self, change: impl FnOnce(&std::path::Path)) {
        if let Some(file) = &self.agents.host.history {
            change(file);
        }
    }

    /// Tells the outer terminal (bell, and a desktop notification where supported).
    pub(super) fn notify(&mut self, title: &str, body: &str) {
        if self.agents.notify && self.state.config.agents.notify {
            hefest_sys::terminal::notify(title, body);
        }
    }

    /// Sends the focused pane's selection (or its file and line) to an agent: the agent
    /// pane in this tab that was used last, opening Claude Code if there is none. The
    /// text is pasted into its prompt, ready to add a question to.
    pub(super) fn attach_to_agent(&mut self) {
        let from = self.state.focused();
        let attachment = self.panes.get(from).and_then(|p| p.attachment());
        let Some(att) = attachment else {
            self.set_status(
                "Select text in an editor or terminal to send it to an agent",
                StatusLevel::Info,
            );
            return;
        };
        let text = self.format_attachment(&att);
        let leaves = self.state.tab().root.leaves();
        let agent = leaves
            .iter()
            .copied()
            .find(|id| self.state.kind_of(*id) == Some(PaneKind::Agent));
        let agent = match agent {
            Some(a) => a,
            None => {
                self.set_status(
                    "No agent here: starting Claude Code; send it again once it is ready",
                    StatusLevel::Info,
                );
                self.dispatch(Action::NewAgent { program: None });
                return;
            }
        };
        if let Some(p) = self.panes.get_mut(agent) {
            let mode = p.as_terminal().map(Terminal::mode).unwrap_or_default();
            p.handle_paste(&hefest_term::typed(&text, mode));
        }
        self.dispatch(Action::FocusPane(agent));
    }

    fn format_attachment(&self, a: &Attachment) -> String {
        let rel = a.path.as_ref().map(|p| self.index.places().mention(p));
        let lines = a.lines.map(|(s, e)| {
            if s == e {
                format!("{}", s + 1)
            } else {
                format!("{}-{}", s + 1, e + 1)
            }
        });
        match (&a.text, rel) {
            // Claude Code reads `@path#L1-9` itself: no need to paste the code.
            (Some(_), Some(rel)) => match lines {
                Some(l) => format!("@{rel}#L{l} "),
                None => format!("@{rel} "),
            },
            (Some(text), None) => text.trim_end_matches('\n').to_string(),
            (None, Some(rel)) => match lines {
                Some(l) => format!("@{rel}#L{l} "),
                None => format!("@{rel} "),
            },
            (None, None) => String::new(),
        }
    }
}
