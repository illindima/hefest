//! Agents: Claude Code, Copilot CLI or any other agent CLI, each in a tab with its own full
//! interface. Hefest adds what a terminal cannot: what each one is doing, alerts, the brain's
//! tools, continuing Claude conversations after a restart, and sending code over.
//!
//! Works as in the terminal app: Claude Code's hooks run this program with `hook`, which
//! appends one JSON line per event to the file named by `HEFEST_AGENT_EVENTS`, read here a
//! few times a second. Agents without hooks get a status from their terminal: output means
//! working, quiet after work means done, and the bell means it wants you.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, MouseButton, MouseDownEvent, SystemNotification, Task,
    Window, div, prelude::*, px,
};
use hefest_core::model::agent::{AgentInfo, AgentSaved, ago, is_session_id};
use hefest_core::{AgentStatus, DiffTarget};
use hefest_sys::Paths;
use hefest_sys::shells::which;
use hefest_term::Spawn;
use serde_json::Value;

use crate::actions::OpenFolder;
use crate::board::{AllRunning, Running};
use crate::panes::Item;
use crate::picker::{Choice, Source};
use crate::terminal_view::{TerminalEvent, TerminalView};
use crate::theme::Theme;
use crate::ui::{button, chip, empty, heat, icon, panel_head};
use crate::workspace::Workspace;

const POLL: Duration = Duration::from_millis(250);
/// Agents without hooks: output this recent means working...
const BUSY: Duration = Duration::from_millis(1500);
/// ...and after this long working, going quiet means done (shorter bursts are typing).
const WORKED: Duration = Duration::from_secs(4);

/// A program that ends this soon, without a word from its hooks, could not start.
const AT_ONCE: Duration = Duration::from_secs(8);

/// Every window's agents share one folder of event files.
static NEXT: AtomicU64 = AtomicU64::new(1);

pub struct Agent {
    pub id: u64,
    pub info: AgentInfo,
    pub view: Entity<TerminalView>,
    /// Bytes of its events file already read.
    read: u64,
    started: Instant,
    last_output: Option<Instant>,
    busy_since: Instant,
    /// Typed into its prompt once it is ready.
    pending: Option<String>,
    /// The files it changed, with the lines it added and removed.
    files: Vec<(String, usize, usize)>,
    /// Its files are listed.
    open: bool,
    /// Its hooks have reported something, so its terminal need not be watched.
    heard: bool,
    /// Copilot only: starts that ended at once, each tried again with less asked of it.
    failed: u8,
}

pub struct Agents {
    list: Vec<Agent>,
    dir: Option<PathBuf>,
    poll: Option<Task<()>>,
    /// The one last looked at: code is sent to it.
    last: Option<u64>,
    /// The program started last.
    pub program: String,
}

/// Seconds since the Unix epoch.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// This run's hook settings and events.
pub fn dir(paths: &Paths) -> PathBuf {
    let pid = std::process::id().to_string();
    paths.state_dir.join("agents").join(pid)
}

impl Agents {
    pub fn new(paths: Option<&Paths>) -> Self {
        Self {
            list: Vec::new(),
            dir: paths.map(dir),
            poll: None,
            last: None,
            program: "claude".into(),
        }
    }

    pub fn all(&self) -> impl Iterator<Item = &Agent> {
        self.list.iter()
    }

    /// The agent code is sent to: the one last looked at, else the newest.
    pub fn addressee(&self) -> Option<u64> {
        let live = |a: &&Agent| a.info.status != AgentStatus::Exited;
        let list = || self.list.iter().filter(live);
        let last = list().find(|a| Some(a.id) == self.last);
        last.or_else(|| list().next_back()).map(|a| a.id)
    }

    pub fn of(&self, view: &Entity<TerminalView>) -> Option<&Agent> {
        self.list.iter().find(|a| a.view == *view)
    }

    pub fn get(&self, id: u64) -> Option<&Agent> {
        self.list.iter().find(|a| a.id == id)
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut Agent> {
        self.list.iter_mut().find(|a| a.id == id)
    }

    pub fn working(&self) -> usize {
        let hot = |a: &&Agent| a.info.status == AgentStatus::Working;
        self.list.iter().filter(hot).count()
    }

    /// Asking something, or done and not looked at yet.
    pub fn waiting(&self) -> usize {
        self.list.iter().filter(|a| a.wants_you()).count()
    }

    pub fn forget(&mut self, view: &Entity<TerminalView>) {
        self.list.retain(|a| a.view != *view);
        if self.list.is_empty() {
            self.poll = None;
        }
    }

    pub fn saved(&self, view: &Entity<TerminalView>) -> Option<AgentSaved> {
        self.of(view).map(|a| AgentSaved {
            program: a.info.program.clone(),
            name: a.info.name.clone(),
            session: a.info.session.clone(),
            folder: a.info.folder.clone(),
        })
    }
}

#[cfg(test)]
impl Agents {
    /// An agent that is only said to run in this terminal.
    pub fn pretend(&mut self, name: &str, status: AgentStatus, view: Entity<TerminalView>) {
        let mut info = AgentInfo::new("claude", name.to_string());
        info.status = status;
        self.list.push(Agent {
            id: 0,
            info,
            view,
            read: 0,
            started: Instant::now(),
            last_output: None,
            busy_since: Instant::now(),
            pending: None,
            files: Vec::new(),
            open: false,
            heard: true,
            failed: 0,
        });
    }
}

impl Agent {
    /// Whether its hooks say what it does. Copilot's may be off, so they have to be heard.
    fn hooks(&self) -> bool {
        self.info.has_hooks() || self.heard
    }

    fn wants_you(&self) -> bool {
        match self.info.status {
            AgentStatus::NeedsYou => true,
            AgentStatus::Done => !self.info.seen,
            _ => false,
        }
    }

    /// What it changed, and what it is about: the first prompt gives it its name.
    fn learn(&mut self, event: &Value) {
        let s = |k: &str| event.get(k).and_then(Value::as_str);
        if let (Some("UserPromptSubmit"), Some(prompt)) = (s("hook_event_name"), s("prompt")) {
            let number = self.info.name.strip_prefix(&self.info.program);
            let unnamed = number.is_some_and(|n| n.trim().parse::<u32>().is_ok());
            if unnamed && let Some(name) = prompt_name(prompt) {
                self.info.name = name;
            }
        }
        let edits = event.get("edits").and_then(Value::as_array);
        for edit in edits.into_iter().flatten() {
            let count = |i: usize| edit.get(i).and_then(Value::as_u64).map(|n| n as usize);
            let path = edit.get(0).and_then(Value::as_str);
            let (Some(path), Some(added), Some(removed)) = (path, count(1), count(2)) else {
                continue;
            };
            match self.files.iter_mut().find(|f| f.0 == path) {
                Some(f) => {
                    f.1 += added;
                    f.2 += removed;
                }
                None => self.files.push((path.to_string(), added, removed)),
            }
        }
    }

    /// Its program's mark, or how hot it is when that matters.
    pub fn mark(&self, id: impl Into<gpui::ElementId>, t: Theme) -> gpui::AnyElement {
        let quiet = match self.info.status {
            AgentStatus::Idle => true,
            AgentStatus::Done => self.info.seen,
            _ => false,
        };
        if !quiet {
            return heat(id, self.info.status, self.info.seen, t);
        }
        let image = if self.info.program == "copilot" {
            "copilot"
        } else {
            "agent"
        };
        icon(image, t.dim).into_any_element()
    }

    /// New whole lines in its events file.
    fn events(&mut self, dir: &Path) -> Vec<Value> {
        let read = |from: u64| -> std::io::Result<String> {
            let mut file = std::fs::File::open(dir.join(format!("{}.jsonl", self.id)))?;
            file.seek(SeekFrom::Start(from))?;
            let mut text = String::new();
            file.read_to_string(&mut text)?;
            Ok(text)
        };
        let Ok(text) = read(self.read) else {
            return Vec::new();
        };
        let Some(end) = text.rfind('\n') else {
            return Vec::new();
        };
        self.read += end as u64 + 1;
        text[..end]
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }
}

impl Workspace {
    // ---- starting ----------------------------------------------------------------------

    pub fn new_agent(&mut self, program: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.agents.program = program.into();
        self.start_new_agent(program, None, window, cx);
    }

    pub fn start_new_agent(
        &mut self,
        program: &str,
        pending: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_agent_with(program, pending, None, window, cx);
    }

    /// In another worktree or repository.
    pub fn start_agent_in(
        &mut self,
        program: &str,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agents.program = program.into();
        let folder = Some(folder).filter(|f| self.root.as_ref() != Some(f));
        self.start_agent_with(program, None, folder, window, cx);
    }

    fn start_agent_with(
        &mut self,
        program: &str,
        pending: Option<String>,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let free = |n: &u32| {
            let name = format!("{program} {n}");
            self.agents.list.iter().all(|a| a.info.name != name)
        };
        let n = (1..).find(free).unwrap_or(1);
        let saved = AgentSaved {
            program: program.into(),
            name: format!("{program} {n}"),
            session: None,
            folder,
        };
        let pane = self.agent_pane();
        self.open_agent(saved, pane, pending, window, cx);
    }

    /// Opens an agent, continuing its conversation if it has one.
    pub fn open_agent(
        &mut self,
        saved: AgentSaved,
        pane: hefest_core::PaneId,
        pending: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut info = AgentInfo::new(&saved.program, saved.name);
        info.session = saved.session;
        // One that is gone would keep the agent from starting at all.
        info.folder = saved.folder.filter(|f| f.is_dir());
        info.since = now();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let spawn = match self.agent_spawn(id, &info, true) {
            Ok(s) => s,
            Err(e) => {
                self.drop_if_empty(pane, window, cx);
                self.warn(e, cx);
                return;
            }
        };
        if self.agents.list.is_empty()
            && let Some(note) = hefest_sys::caps::no_colors_note()
        {
            self.say(note, cx);
        }
        let view = self.add_terminal(spawn, pane, window, cx);
        self.agents.last = Some(id);
        self.agents.list.push(Agent {
            id,
            info,
            view,
            read: 0,
            started: Instant::now(),
            last_output: None,
            busy_since: Instant::now(),
            pending,
            files: Vec::new(),
            open: false,
            heard: false,
            failed: 0,
        });
        self.poll_agents(cx);
        cx.notify();
    }

    /// `report`: ask Copilot to report what it does, which older versions cannot.
    fn agent_spawn(&self, id: u64, info: &AgentInfo, report: bool) -> Result<Spawn, String> {
        let cfg = &self.config.agents;
        let configured = |s: &str, default: &str| {
            let s = s.trim();
            if s.is_empty() { default } else { s }.to_string()
        };
        let (program, mut args) = match info.program.as_str() {
            "claude" => (configured(&cfg.claude, "claude"), Vec::new()),
            "copilot" => (configured(&cfg.copilot, "copilot"), Vec::new()),
            name => match cfg.custom.get(name) {
                Some(c) => (c.command.clone(), c.args.clone()),
                None => return Err(format!("There is no agent named {name} in config.yaml")),
            },
        };
        let path = which(&program).ok_or_else(|| match info.program.as_str() {
            "claude" => "Claude Code was not found. Install it from https://claude.com/claude-code, or set agents.claude in config.yaml.".to_string(),
            "copilot" => "Copilot CLI was not found. Install it with npm install -g @github/copilot, or set agents.copilot in config.yaml.".to_string(),
            _ => format!("{program} was not found"),
        })?;
        if info.has_hooks() {
            let mut option = |name: &str, value: String| args.extend([name.to_string(), value]);
            // It may come from a saved layout, so it is checked here too.
            if let Some(s) = info.session.as_ref().filter(|s| is_session_id(s)) {
                option("--resume", s.clone());
            }
            if !cfg.model.trim().is_empty() {
                option("--model", cfg.model.trim().into());
            }
            if !cfg.permission_mode.trim().is_empty() {
                option("--permission-mode", cfg.permission_mode.trim().into());
            }
            if let Some(hooks) = self.agent_file("hooks.json", hook_settings) {
                option("--settings", hooks);
            }
            // The project's brain is of the folder it works in.
            let root = info.folder.as_ref().or(self.root.as_ref());
            let brain = root.and_then(|r| self.brain_dirs_of(r));
            let brain = brain.filter(|_| self.config.brain.mcp);
            if let (Some(dirs), Some(root)) = (brain, root) {
                let name = format!("mcp-{}.json", hefest_brain::store::project_key(root));
                let config = |exe: &Path| hefest_brain::mcp::client_config(exe, root);
                if let Some(mcp) = self.agent_file(&name, config) {
                    option("--mcp-config", mcp);
                    let prompt = hefest_brain::store::agent_prompt(&dirs);
                    option("--append-system-prompt", prompt);
                }
            }
        }
        if info.program == "copilot" {
            if let Some(s) = info.session.as_ref().filter(|s| is_session_id(s)) {
                args.push(format!("--resume={s}"));
            }
            if let Some(plugin) = self.copilot_plugin().filter(|_| report) {
                args.push(format!("--plugin-dir={plugin}"));
            }
        }
        let mut env = vec![("HEFEST_AGENT_PANE".to_string(), id.to_string())];
        let own = hefest_sys::process::NOT_FROM_HERE.iter();
        env.extend(own.map(|(k, v)| (k.to_string(), v.to_string())));
        if let Some(dir) = &self.agents.dir {
            std::fs::create_dir_all(dir).map_err(|e| format!("Cannot follow the agent: {e}"))?;
            let events = dir.join(format!("{id}.jsonl"));
            // An agent started again gets a fresh file.
            let _ = std::fs::remove_file(&events);
            env.push(("HEFEST_AGENT_EVENTS".into(), events.display().to_string()));
        }
        Ok(Spawn {
            name: info.name.clone(),
            program: path,
            args,
            cwd: info.folder.clone().unwrap_or_else(|| self.home()),
            env,
        })
    }

    /// Writes a settings file for Claude Code that names this program.
    fn agent_file(&self, name: &str, content: impl Fn(&Path) -> Value) -> Option<String> {
        let path = self.agents.dir.as_ref()?.join(name);
        let exe = std::env::current_exe().ok()?;
        std::fs::create_dir_all(path.parent()?).ok()?;
        std::fs::write(&path, content(&exe).to_string()).ok()?;
        Some(path.display().to_string())
    }

    /// A plugin for this program's Copilots alone: nothing is written to the repository or to
    /// `~/.copilot`. The folder is the same in every run, as Copilot keeps data for each.
    fn copilot_plugin(&self) -> Option<String> {
        let dir = self
            .agents
            .dir
            .as_ref()?
            .parent()?
            .with_file_name("copilot-plugin");
        let exe = std::env::current_exe().ok()?;
        std::fs::create_dir_all(&dir).ok()?;
        let about = serde_json::json!({
            "name": "hefest",
            "description": "Shows in Hefest what Copilot is doing",
            "version": crate::updates::VERSION,
        });
        crate::files::write(&dir.join("plugin.json"), about.to_string().as_bytes()).ok()?;
        let hooks = copilot_hooks(&exe).to_string();
        crate::files::write(&dir.join("hooks.json"), hooks.as_bytes()).ok()?;
        Some(dir.display().to_string())
    }

    /// Copilot ended as soon as it started: its conversation cannot be continued, or it is
    /// too old for plugins. Starts it again without the one, then without the other.
    fn try_again(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        let Some(a) = self.agents.get_mut(id) else {
            return false;
        };
        if a.info.program != "copilot" || a.heard || a.failed > 1 || a.started.elapsed() > AT_ONCE {
            return false;
        }
        a.failed += if a.info.session.take().is_some() {
            1
        } else {
            2
        };
        a.started = Instant::now();
        a.read = 0;
        let (info, view, report) = (a.info.clone(), a.view.clone(), a.failed < 2);
        let Ok(spawn) = self.agent_spawn(id, &info, report) else {
            return false;
        };
        view.update(cx, |v, cx| v.restart(spawn, cx));
        true
    }

    /// Starts an agent again after its program ended. It continues its conversation, unless
    /// it ended within seconds (a conversation that cannot be continued): then it is new.
    pub fn restart_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get_mut(id) else {
            return;
        };
        if a.started.elapsed() < Duration::from_secs(10) {
            a.info.session = None;
        }
        a.started = Instant::now();
        a.read = 0;
        a.last_output = None;
        a.heard = false;
        let (info, view, report) = (a.info.clone(), a.view.clone(), a.failed < 2);
        match self.agent_spawn(id, &info, report) {
            Ok(spawn) => {
                view.update(cx, |v, cx| v.restart(spawn, cx));
                self.set_status(id, AgentStatus::Starting, Some(String::new()), window, cx);
            }
            Err(e) => view.update(cx, |v, cx| v.fail(e, cx)),
        }
        self.show(&Item::Terminal(view), window, cx);
    }

    // ---- what they are doing -----------------------------------------------------------

    fn set_status(
        &mut self,
        id: u64,
        status: AgentStatus,
        detail: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(a) = self.agents.get(id) else {
            return;
        };
        let item = Item::Terminal(a.view.clone());
        let looking = window.is_window_active() && self.is_shown(&item);
        let notify = self.config.agents.notify;
        let Some(a) = self.agents.get_mut(id) else {
            return;
        };
        if let Some(d) = detail {
            a.info.detail = d;
        }
        cx.notify();
        if a.info.status == status {
            return;
        }
        a.info.status = status;
        a.info.since = now();
        if status == AgentStatus::Idle
            && let Some(text) = a.pending.take()
        {
            // Its prompt is drawn just after it reports that it started.
            let (view, timer) = (a.view.clone(), cx.background_executor().timer(BUSY / 2));
            cx.spawn(async move |_, cx| {
                timer.await;
                view.update(cx, |v, cx| v.add_line(&text, cx));
            })
            .detach();
        }
        if !status.wants_you() {
            return;
        }
        a.info.seen = looking;
        if looking {
            return;
        }
        let what = match (status, a.info.detail.trim()) {
            (AgentStatus::NeedsYou, "") => "needs you".to_string(),
            (AgentStatus::NeedsYou, d) => format!("needs you: {d}"),
            _ => "finished".to_string(),
        };
        let name = a.info.name.clone();
        // macOS only takes notifications from an app bundle.
        if !window.is_window_active() && notify && cx.app_path().is_ok() {
            cx.show_system_notification(SystemNotification {
                tag: format!("agent-{id}").into(),
                title: name.clone().into(),
                body: what.clone().into(),
                actions: vec![],
            });
        }
        self.say(format!("“{name}” {what}"), cx);
    }

    fn poll_agents(&mut self, cx: &mut Context<Self>) {
        if self.agents.poll.is_some() {
            return;
        }
        let window = self.window;
        self.agents.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let looked = window.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| this.look_at_agents(window, cx))
                });
                if !matches!(looked, Ok(Ok(()))) {
                    break;
                }
            }
        }));
    }

    /// What the boards show of the agents here.
    pub fn tell_board(&self, cx: &mut Context<Self>) {
        let one = |a: &Agent| Running {
            id: a.id,
            name: a.info.name.clone(),
            status: a.info.status,
            seen: a.info.seen,
            detail: a.info.detail.clone(),
            since: a.info.since,
            folder: a.info.folder.clone().unwrap_or_else(|| self.home()),
        };
        let all = self.agents.list.iter().map(one).collect();
        AllRunning::tell(self.window.window_id(), all, cx);
    }

    fn look_at_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.agents.dir.clone();
        let ids: Vec<u64> = self.agents.list.iter().map(|a| a.id).collect();
        for id in ids {
            let Some(a) = self.agents.get_mut(id) else {
                continue;
            };
            let events = dir.as_ref().map(|d| a.events(d)).unwrap_or_default();
            a.heard |= !events.is_empty();
            for event in &events {
                a.learn(event);
                cx.notify();
            }
            if a.view.read(cx).ended() {
                if !self.try_again(id, cx) {
                    self.set_status(id, AgentStatus::Exited, Some(String::new()), window, cx);
                }
            } else if a.hooks() {
                for event in events {
                    let current = self.agents.get(id).map(|a| a.info.status);
                    let found = hook_status(&event, current.unwrap_or(AgentStatus::Idle));
                    let Some((status, detail, session)) = found else {
                        continue;
                    };
                    if let Some(a) = self.agents.get_mut(id).filter(|_| session.is_some()) {
                        a.info.session = session;
                    }
                    self.set_status(id, status, Some(detail), window, cx);
                }
            } else if a.info.status == AgentStatus::Working
                && let Some(last) = a.last_output.filter(|t| t.elapsed() > BUSY)
            {
                let next = if last.duration_since(a.busy_since) >= WORKED {
                    AgentStatus::Done
                } else {
                    AgentStatus::Idle
                };
                self.set_status(id, next, None, window, cx);
            }
        }
        self.tell_board(cx);
    }

    pub fn on_agent_terminal(
        &mut self,
        view: &Entity<TerminalView>,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(a) = self.agents.list.iter_mut().find(|a| a.view == *view) else {
            return;
        };
        let (id, hooks) = (a.id, a.hooks());
        match event {
            TerminalEvent::Output if !hooks => {
                let now = Instant::now();
                if a.last_output.is_none_or(|t| now.duration_since(t) > BUSY) {
                    a.busy_since = now;
                }
                a.last_output = Some(now);
                // Only sustained output is work: a few characters are you typing.
                let long = now.duration_since(a.busy_since) >= Duration::from_millis(800);
                if long && a.info.status != AgentStatus::Working {
                    self.set_status(id, AgentStatus::Working, Some(String::new()), window, cx);
                }
            }
            TerminalEvent::Bell if !hooks => {
                self.set_status(id, AgentStatus::NeedsYou, Some(String::new()), window, cx);
            }
            // Its last events may be unread, and say whether it had started.
            TerminalEvent::Closed if a.info.program == "copilot" => {}
            TerminalEvent::Closed => {
                self.set_status(id, AgentStatus::Exited, Some(String::new()), window, cx);
            }
            TerminalEvent::Again => self.restart_agent(id, window, cx),
            _ => {}
        }
    }

    /// The agent being looked at has nothing new to show any more.
    pub fn seen(&mut self, cx: &mut Context<Self>) {
        let Some(Item::Terminal(view)) = self.current() else {
            return;
        };
        let view = view.clone();
        if let Some(a) = self.agents.list.iter_mut().find(|a| a.view == view) {
            a.info.seen = true;
            self.agents.last = Some(a.id);
            cx.notify();
        }
    }

    pub fn show_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.agents.get(id).map(|a| a.view.clone()) {
            self.show(&Item::Terminal(view), window, cx);
        }
    }

    /// The agent that waits longest, else one that works.
    pub fn show_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = &self.agents.list;
        let waits = all.iter().filter(|a| a.wants_you());
        let works = all.iter().filter(|a| a.info.status == AgentStatus::Working);
        let first = waits.min_by_key(|a| a.info.since);
        if let Some(id) = first
            .or_else(|| works.min_by_key(|a| a.info.since))
            .map(|a| a.id)
        {
            self.show_agent(id, window, cx);
        }
    }

    // ---- sending code ------------------------------------------------------------------

    /// Sends the selection (or the file and line) to the agent last used, starting Claude
    /// Code if there is none. It lands in the prompt, ready to add a question to.
    pub fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = match self.current() {
            Some(Item::Terminal(v)) if self.agents.of(v).is_none() => v.read(cx).selected(),
            Some(Item::Diff(d)) => match &d.read(cx).target {
                hefest_core::DiffTarget::File { path, .. }
                | hefest_core::DiffTarget::Conflicts(path) => {
                    Some(format!("@{} ", self.path_shown(path)))
                }
                hefest_core::DiffTarget::Commit(oid) => Some(format!("commit {oid} ")),
                hefest_core::DiffTarget::Tree(folder) => Some(format!("@{} ", folder.display())),
            },
            _ => self.reference(cx),
        };
        match text {
            Some(text) => self.send_text(text, window, cx),
            None => self.say(
                "Select text in an editor or terminal to send it to an agent".into(),
                cx,
            ),
        }
    }

    /// `@path#L1-9`, which Claude Code reads itself.
    pub fn reference(&self, cx: &App) -> Option<String> {
        let e = self.editor()?.read(cx);
        let path = e.path()?;
        let rel = self.index.rel(path);
        let rel = rel.unwrap_or_else(|| path.display().to_string());
        let (from, to) = e.selected_lines();
        Some(if from == to {
            format!("@{rel}#L{} ", from + 1)
        } else {
            format!("@{rel}#L{}-{} ", from + 1, to + 1)
        })
    }

    pub fn send_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.agents.addressee().and_then(|id| self.agents.get(id));
        let Some(a) = to else {
            self.start_new_agent("claude", Some(text), window, cx);
            return;
        };
        let view = a.view.clone();
        view.update(cx, |v, cx| v.paste_text(&text, cx));
        self.show(&Item::Terminal(view), window, cx);
    }

    /// Types into an agent's prompt without going there.
    pub fn add_to_prompt(&mut self, id: u64, text: &str, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get_mut(id) else {
            return;
        };
        let name = a.info.name.clone();
        if a.info.status == AgentStatus::Starting {
            let pending = a.pending.get_or_insert_default();
            pending.push_str(text);
            pending.push('\n');
        } else {
            let view = a.view.clone();
            view.update(cx, |v, cx| v.add_line(text, cx));
        }
        self.say(format!("Added to the prompt of “{name}”"), cx);
    }

    // ---- choosing ----------------------------------------------------------------------

    /// Every agent that can be started.
    pub fn agent_choices(&self) -> Vec<Choice> {
        let mut names = vec!["claude".to_string(), "copilot".to_string()];
        names.extend(self.config.agents.custom.keys().cloned());
        names
            .into_iter()
            .map(|name| {
                let (image, title) = match name.as_str() {
                    "claude" => ("agent", "Claude".to_string()),
                    "copilot" => ("copilot", "Copilot".to_string()),
                    other => ("agent", other.to_string()),
                };
                Choice::new(image, title, move |w, window, cx| {
                    w.new_agent(&name, window, cx);
                })
            })
            .collect()
    }

    pub fn pick_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choices = Source::Choices(self.agent_choices());
        self.open_picker("Start an agent", choices, window, cx);
    }

    pub fn rename_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.agents.get(id).map(|a| a.info.name.clone()) else {
            return;
        };
        self.ask_text(
            "Name",
            &name,
            0..name.len(),
            "",
            move |this, name, _, cx| {
                if let Some(a) = this.agents.get_mut(id) {
                    a.info.name = name;
                    cx.notify();
                }
            },
            window,
            cx,
        );
    }

    fn agent_menu(&self, id: u64) -> Vec<Choice> {
        let Some(a) = self.agents.get(id) else {
            return vec![];
        };
        let item = Item::Terminal(a.view.clone());
        vec![
            Choice::new("edit", "Rename…", move |w, window, cx| {
                w.rename_agent(id, window, cx);
            }),
            Choice::new("refresh", "Start again", move |w, window, cx| {
                w.restart_agent(id, window, cx);
            }),
            Choice::new("close", "Close", move |w, window, cx| {
                w.remove(&item, window, cx);
            }),
        ]
    }

    // ---- drawing -----------------------------------------------------------------------

    /// `here`: it runs in this window.
    fn agent_row(&self, a: &Agent, here: bool, now: u64, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let id = a.id;
        let status = a.info.status;
        let front = matches!(self.current(), Some(Item::Terminal(v)) if *v == a.view);
        let detail = a.info.detail.trim();
        let doing = if !a.view.read(cx).started() {
            Some("Starts when you open it")
        } else if matches!(status, AgentStatus::Working | AgentStatus::NeedsYou) {
            Some(detail).filter(|d| !d.is_empty())
        } else {
            None
        };
        let (added, removed) = a.files.iter().fold((0, 0), |n, f| (n.0 + f.1, n.1 + f.2));
        let listed = a.open && here;
        let row = div()
            .id(("agent", id as usize))
            .flex()
            .flex_col()
            .w_full()
            .px_1()
            .py(px(2.))
            .rounded_md()
            .when(front, |d| d.bg(t.active))
            .hover(|d| d.bg(if front { t.active } else { t.hover }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(t.size.row - 2.))
                    .child(div().id("files").flex_none().size(px(18.)).when(
                        here && !a.files.is_empty(),
                        |d| {
                            let arrow = if listed { "down" } else { "right" };
                            d.child(icon(arrow, t.dim)).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(a) = this.agents.get_mut(id) {
                                        a.open = !a.open;
                                    }
                                    cx.notify();
                                },
                            ))
                        },
                    ))
                    .child(a.mark(("heat", id as usize), t))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(a.info.name.clone()),
                    )
                    .when(added + removed > 0, |d| {
                        d.child(lines_changed(added, removed, t))
                    })
                    .child(match status {
                        AgentStatus::NeedsYou => {
                            chip("Input required", t.steel, t).into_any_element()
                        }
                        _ => div()
                            .flex_none()
                            .text_size(px(t.size.small))
                            .text_color(t.faint)
                            .child(ago(a.info.since, now))
                            .into_any_element(),
                    }),
            )
            .children(doing.map(|text| {
                div()
                    .pl(px(48.))
                    .pb(px(4.))
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(text.to_string())
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if here {
                    this.show_agent(id, window, cx);
                } else {
                    cx.defer(move |cx| crate::show_agent(id, cx));
                }
            }))
            .when(here, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        let menu = this.agent_menu(id);
                        this.open_menu(e.position, menu, cx);
                    }),
                )
            });
        let files = a.files.iter().enumerate().filter(|_| listed);
        div()
            .child(row)
            .children(files.map(|(i, (path, added, removed))| {
                let path = PathBuf::from(path);
                let shown = path.file_name().unwrap_or_default().to_string_lossy();
                let (image, tint) = t.file(&shown);
                div()
                    .id(("edited", i))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(t.size.row))
                    .pl(px(28.))
                    .pr_1()
                    .rounded_md()
                    .hover(|d| d.bg(t.hover))
                    .child(icon(image, tint))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.steel)
                            .child(shown.into_owned()),
                    )
                    .child(lines_changed(*added, *removed, t))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_edited(&path, window, cx);
                    }))
            }))
            .into_any_element()
    }

    /// A changed file's diff, or the file if git has nothing to compare.
    fn open_edited(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.root.as_ref().map_or(path.into(), |r| r.join(path));
        let rel = self.index.rel(&path);
        let changed = rel.filter(|r| self.git.changes.contains_key(r));
        let target = changed.and_then(|_| {
            let repo = self.git.repo.as_ref()?;
            let path = repo.rel(&path)?;
            Some(DiffTarget::File {
                path,
                staged: false,
            })
        });
        match target {
            Some(target) => self.open_diff(target, window, cx),
            None => self.open_file(&path, window, cx),
        }
    }

    pub fn draw_agents(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let now = now();
        let group = |name: String, here: bool| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .h(px(t.size.row))
                .px_1()
                .text_color(if here { t.text } else { t.dim })
                .child(icon("folder", t.dim))
                .child(div().min_w_0().truncate().child(name))
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        if !self.agents.list.is_empty() {
            rows.push(group(self.project().unwrap_or("Home".into()), true).into_any_element());
        }
        rows.extend(self.agents.all().map(|a| self.agent_row(a, true, now, cx)));
        // The agents of other windows. This one cannot be read: it is being drawn.
        for w in cx.windows() {
            let Some(w) = w.downcast::<Self>().and_then(|w| w.read(cx).ok()) else {
                continue;
            };
            if w.agents.list.is_empty() || w.window == self.window {
                continue;
            }
            let name = w.project().unwrap_or("Home".into());
            rows.push(group(name, false).mt_2().into_any_element());
            rows.extend(w.agents.all().map(|a| self.agent_row(a, false, now, cx)));
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(panel_head("Agents", t))
            .child(
                div()
                    .flex()
                    .flex_none()
                    // With large text they do not fit side by side.
                    .flex_wrap()
                    .gap_3()
                    .px_3()
                    .pb_2()
                    .child(self.start_button("side", cx))
                    .child(
                        button("add-folder", "", false, t)
                            .px_2()
                            .bg(gpui::transparent_black())
                            .border_1()
                            .border_color(t.edge)
                            .font_weight(gpui::FontWeight::NORMAL)
                            .child(icon("folder-small", t.text))
                            .child("Open Folder")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.choose_folder(&OpenFolder, window, cx);
                            })),
                    ),
            )
            .when(rows.is_empty(), |d| {
                d.child(empty(
                    "Start one here. You will see what each agent is doing, what it changed, and \
                     which one waits for you.",
                    t,
                ))
            })
            .child(
                div()
                    .id("agents")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .px_2()
                    .pb_2()
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}

fn lines_changed(added: usize, removed: usize, t: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap_1()
        .text_size(px(t.size.small))
        .child(div().text_color(t.added).child(format!("+{added}")))
        .child(div().text_color(t.removed).child(format!("−{removed}")))
}

/// Claude Code settings whose hooks report to Hefest.
fn hook_settings(hefest: &Path) -> Value {
    let command = format!("\"{}\" hook", hefest.display());
    let run = serde_json::json!([{"type": "command", "command": command, "timeout": 5}]);
    let hook = serde_json::json!([{ "hooks": run }]);
    let tool = serde_json::json!([{ "matcher": "*", "hooks": run }]);
    serde_json::json!({
        "hooks": {
            "SessionStart": hook,
            "UserPromptSubmit": hook,
            "PreToolUse": tool,
            "PostToolUse": tool,
            "Notification": hook,
            "Stop": hook,
            "SessionEnd": hook,
        }
    })
}

/// Copilot's hooks. Named the way Claude Code names them, its events arrive in the same form.
fn copilot_hooks(hefest: &Path) -> Value {
    // Copilot refuses a tool whose hook fails, so these never do.
    let exe = hefest.display().to_string().replace('\'', r"'\''");
    let run = format!("'{exe}' hook || true");
    let hook = serde_json::json!([{"type": "command", "bash": run, "timeoutSec": 5}]);
    let names = [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "Notification",
        "Stop",
        "SessionEnd",
    ];
    let hooks: serde_json::Map<String, Value> = names
        .into_iter()
        .map(|n| (n.to_string(), hook.clone()))
        .collect();
    serde_json::json!({"version": 1, "hooks": hooks})
}

/// A hook event as a status: what it does, on what, and the conversation's id.
fn hook_status(
    event: &Value,
    current: AgentStatus,
) -> Option<(AgentStatus, String, Option<String>)> {
    let s = |k: &str| event.get(k).and_then(Value::as_str).unwrap_or("");
    let line = |text: &str| hefest_brain::one_line(text, 60);
    let session = Some(s("session_id").to_string()).filter(|s| is_session_id(s));
    let (status, detail) = match s("hook_event_name") {
        "SessionStart" => (AgentStatus::Idle, String::new()),
        "UserPromptSubmit" => (AgentStatus::Working, line(s("prompt"))),
        // Copilot's way to ask you something.
        "PreToolUse" if s("tool_name") == "ask_user" => {
            (AgentStatus::NeedsYou, "has a question".into())
        }
        "PreToolUse" => (AgentStatus::Working, tool_detail(event)),
        // It was allowed to.
        "PostToolUse" if current == AgentStatus::NeedsYou => {
            (AgentStatus::Working, tool_detail(event))
        }
        "Notification" => {
            let text = s("message");
            // Some only tell, such as that a command in the background ended.
            let asks = ["permission", "elicitation", "idle"];
            let kind = s("notification_type");
            if !kind.is_empty() && !asks.iter().any(|a| kind.contains(a)) {
                return None;
            }
            // The reminder after a minute of waiting repeats what Stop already said.
            if text.contains("waiting for your input") && current != AgentStatus::Working {
                return None;
            }
            let text = text
                .trim_start_matches("Claude ")
                .trim_start_matches("Copilot ")
                .replace("needs your permission to use", "permission for");
            (AgentStatus::NeedsYou, line(&text))
        }
        "Stop" => (AgentStatus::Done, String::new()),
        "SessionEnd" => (AgentStatus::Exited, String::new()),
        _ => return None,
    };
    Some((status, detail, session))
}

/// `Edit src/main.rs`, `Bash cargo test`, ...
fn tool_detail(event: &Value) -> String {
    let tool = event.get("tool_name").and_then(Value::as_str);
    let input = event.get("tool_input");
    let keys = [
        "file_path",
        "command",
        "pattern",
        "url",
        "query",
        "description",
        "path",
    ];
    let mut args = keys.iter().filter_map(|k| input?.get(*k)?.as_str());
    let arg = hefest_brain::one_line(args.next().unwrap_or(""), 50);
    // Copilot's names are small.
    let mut name = tool.unwrap_or("Tool").chars();
    let first = name.next().map(|c| c.to_ascii_uppercase());
    let name: String = first.into_iter().chain(name).collect();
    format!("{name} {arg}").trim_end().to_string()
}

/// The files a finished edit changed, with the lines added and removed. Knows the tools of
/// Claude Code and of Copilot, which name the same things differently.
fn edits(event: &serde_json::Map<String, Value>) -> Vec<(String, usize, usize)> {
    let tool = event.get("tool_name").and_then(Value::as_str);
    let tool = tool.unwrap_or("").to_lowercase();
    let Some(input) = event.get("tool_input") else {
        return Vec::new();
    };
    // Some models of Copilot send a patch of several files.
    let texts = [Some(input), input.get("patch"), input.get("input")];
    let mut texts = texts.into_iter().flatten().filter_map(Value::as_str);
    if let Some(patch) = texts.find(|t| t.contains("*** Begin Patch")) {
        return patched(patch);
    }
    let one = |v: &Value, keys: [&str; 2]| {
        let mut found = keys.iter().filter_map(|k| v.get(*k)?.as_str());
        found.next().map(str::to_string)
    };
    let Some(path) = one(input, ["file_path", "path"]) else {
        return Vec::new();
    };
    let patch = event
        .get("tool_response")
        .and_then(|r| r.get("structuredPatch"));
    let hunks = patch.and_then(Value::as_array).filter(|h| !h.is_empty());
    let change = |edit: &Value| {
        let old = one(edit, ["old_string", "old_str"]);
        let new = one(edit, ["new_string", "new_str"]);
        if old.is_none() && new.is_none() {
            return None;
        }
        let (old, new) = (old.unwrap_or_default(), new.unwrap_or_default());
        let d = hefest_diff::diff(&old, &new, 0);
        Some((d.added as usize, d.removed as usize))
    };
    let counted = match (tool.as_str(), hunks) {
        ("edit" | "multiedit" | "write", Some(hunks)) => {
            let lines = hunks.iter().filter_map(|h| h.get("lines")?.as_array());
            let lines: Vec<&str> = lines.flatten().filter_map(Value::as_str).collect();
            let count = |sign| lines.iter().filter(|l| l.starts_with(sign)).count();
            Some((count('+'), count('-')))
        }
        ("multiedit", None) => input.get("edits").and_then(Value::as_array).map(|all| {
            let each = all.iter().filter_map(change);
            each.fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
        }),
        ("edit" | "write" | "create" | "str_replace_editor", None) => {
            let whole = one(input, ["content", "file_text"]);
            change(input).or(whole.map(|text| (text.lines().count(), 0)))
        }
        _ => None,
    };
    counted.map(|(a, r)| (path, a, r)).into_iter().collect()
}

/// The files in an `apply_patch` patch.
fn patched(patch: &str) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    for line in patch.lines() {
        let file = ["*** Update File: ", "*** Add File: ", "*** Delete File: "]
            .iter()
            .find_map(|head| line.strip_prefix(head));
        match (file, out.last_mut()) {
            (Some(file), _) => out.push((file.trim().to_string(), 0, 0)),
            (None, Some(last)) if line.starts_with('+') => last.1 += 1,
            (None, Some(last)) if line.starts_with('-') => last.2 += 1,
            _ => {}
        }
    }
    out
}

/// A conversation's name from its first prompt. Commands like `/model` say nothing about it.
fn prompt_name(prompt: &str) -> Option<String> {
    let line = prompt.lines().find(|l| !l.trim().is_empty())?.trim();
    if line.starts_with('/') {
        return None;
    }
    // Files mentioned in front of the request.
    let said: Vec<&str> = line
        .split_whitespace()
        .skip_while(|w| w.starts_with('@'))
        .collect();
    let name = hefest_brain::one_line(&said.join(" "), 44);
    let mut letters = name.chars();
    let first = letters.next()?;
    Some(first.to_uppercase().chain(letters).collect())
}

/// What Claude Code runs on each hook, with the event on stdin: appends it to the file.
/// It prints nothing and always succeeds, so it never gets in Claude Code's way.
pub fn run_hook(input: &str, events: &Path) {
    let Ok(Value::Object(mut event)) = serde_json::from_str::<Value>(input) else {
        return;
    };
    // Copilot may give what a tool was given as text.
    if let Some(Value::String(text)) = event.get("tool_input")
        && let Ok(parsed @ Value::Object(_)) = serde_json::from_str(text)
    {
        event.insert("tool_input".into(), parsed);
    }
    let done = event.get("hook_event_name").and_then(Value::as_str) == Some("PostToolUse");
    let mut edits = if done { edits(&event) } else { Vec::new() };
    if let Some(folder) = event.get("cwd").and_then(Value::as_str) {
        for (path, ..) in &mut edits {
            *path = Path::new(folder).join(&path).display().to_string();
        }
    }
    // What the status needs, not whole files.
    event.retain(|k, _| {
        matches!(
            k.as_str(),
            "hook_event_name"
                | "session_id"
                | "prompt"
                | "tool_name"
                | "message"
                | "notification_type"
                | "tool_input"
        )
    });
    if let Some(Value::Object(input)) = event.get_mut("tool_input") {
        input.retain(|_, v| v.is_string());
        for v in input.values_mut() {
            let short: String = v.as_str().unwrap_or("").chars().take(200).collect();
            *v = short.into();
        }
    }
    if let Some(Value::String(_)) = event.get("tool_input") {
        event.remove("tool_input");
    }
    if !edits.is_empty() {
        event.insert("edits".into(), serde_json::json!(edits));
    }
    let line = Value::Object(event).to_string() + "\n";
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(events)
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn hook_events_become_statuses() {
        let st = |json: &str, now| {
            let (status, detail, _) = hook_status(&serde_json::from_str(json).unwrap(), now)?;
            Some((status, detail))
        };
        let work = AgentStatus::Working;
        assert_eq!(
            st(
                r#"{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"src/a.rs"}}"#,
                work
            ),
            Some((work, "Edit src/a.rs".into()))
        );
        assert_eq!(
            st(
                r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}"#,
                work
            ),
            Some((AgentStatus::NeedsYou, "permission for Bash".into()))
        );
        let idle =
            r#"{"hook_event_name":"Notification","message":"Claude is waiting for your input"}"#;
        assert_eq!(st(idle, AgentStatus::Done), None);
        assert_eq!(st(r#"{"hook_event_name":"Other"}"#, work), None);
    }

    #[test]
    fn a_session_id_cannot_be_an_option() {
        let of = |id: &str| {
            let event = serde_json::json!({"hook_event_name": "SessionStart", "session_id": id});
            hook_status(&event, AgentStatus::Starting).unwrap().2
        };
        let real = "5f0c1a2e-8f7b-4c55-9a53-0d6c1b7e2f10";
        assert_eq!(of(real).as_deref(), Some(real));
        for bad in [
            "--dangerously-skip-permissions",
            "-c",
            "",
            "a b",
            "a\n--b",
            "../x",
        ] {
            assert_eq!(of(bad), None, "{bad}");
        }
    }

    #[test]
    fn edits_are_counted_by_line() {
        let count = |json: &str| {
            edits(
                serde_json::from_str::<Value>(json)
                    .unwrap()
                    .as_object()
                    .unwrap(),
            )
        };
        let one = |path: &str, added, removed| vec![(path.to_string(), added, removed)];
        // Claude Code's own patch, when there is one.
        let patch = r#"{"tool_name":"Edit","tool_input":{"file_path":"a","old_string":"x","new_string":"y"},
            "tool_response":{"structuredPatch":[{"lines":[" a","-b","+c","+d"]}]}}"#;
        assert_eq!(count(patch), one("a", 2, 1));
        let edit = r#"{"tool_name":"Edit","tool_input":{"file_path":"a","old_string":"a\nb\n","new_string":"a\nc\nd\n"}}"#;
        assert_eq!(count(edit), one("a", 2, 1));
        let new = r#"{"tool_name":"Write","tool_input":{"file_path":"a","content":"a\nb\n"},"tool_response":{"structuredPatch":[]}}"#;
        assert_eq!(count(new), one("a", 2, 0));
        assert!(count(r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#).is_empty());
    }

    #[test]
    fn copilots_edits_are_counted_too() {
        let count = |tool: &str, input: Value| {
            let event = serde_json::json!({"tool_name": tool, "tool_input": input});
            edits(event.as_object().unwrap())
        };
        let edit = serde_json::json!({"path": "a", "old_str": "a\nb\n", "new_str": "a\nc\nd\n"});
        assert_eq!(count("edit", edit), [("a".to_string(), 2, 1)]);
        let new = serde_json::json!({"path": "a", "file_text": "a\nb\n"});
        assert_eq!(count("create", new), [("a".to_string(), 2, 0)]);
        let read = serde_json::json!({"command": "view", "path": "a"});
        assert!(count("str_replace_editor", read).is_empty());
        let patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@ fn x\n one\n-two\n+2\n+3\n*** Add File: b\n+new\n*** End Patch";
        let found = [("src/a.rs".to_string(), 2, 1), ("b".to_string(), 1, 0)];
        assert_eq!(count("apply_patch", patch.into()), found);
        assert_eq!(
            count("apply_patch", serde_json::json!({"patch": patch})),
            found
        );
    }

    #[test]
    fn copilots_hooks_never_fail_and_its_events_become_statuses() {
        let hooks = copilot_hooks(Path::new("/opt/it's/Hefest"));
        assert_eq!(hooks["version"], 1);
        assert_eq!(
            hooks["hooks"]["PreToolUse"][0]["bash"],
            r"'/opt/it'\''s/Hefest' hook || true"
        );
        let st = |event: Value, now| {
            hook_status(&event, now).map(|(status, detail, _)| (status, detail))
        };
        let work = AgentStatus::Working;
        let run = serde_json::json!({"hook_event_name": "PreToolUse", "tool_name": "bash", "tool_input": {"command": "ls"}});
        assert_eq!(st(run, work), Some((work, "Bash ls".into())));
        let ask = serde_json::json!({"hook_event_name": "PreToolUse", "tool_name": "ask_user"});
        assert_eq!(st(ask, work).unwrap().0, AgentStatus::NeedsYou);
        let note = |kind: &str| serde_json::json!({"hook_event_name": "Notification", "message": "x", "notification_type": kind});
        assert_eq!(
            st(note("permission_prompt"), work).unwrap().0,
            AgentStatus::NeedsYou
        );
        assert_eq!(st(note("shell_completed"), work), None);
    }

    #[test]
    fn the_first_prompt_names_the_conversation() {
        let name = |p: &str| prompt_name(p);
        assert_eq!(
            name("fix the heat loss\nplease").as_deref(),
            Some("Fix the heat loss")
        );
        assert_eq!(
            name("@src/a.rs#L3 why is this here").as_deref(),
            Some("Why is this here")
        );
        assert_eq!(name("/model opus"), None);
        assert_eq!(name("  \n "), None);
        assert_eq!(name("@a.rs"), None);
        assert!(name(&"long ".repeat(40)).unwrap().chars().count() <= 45);
    }

    #[test]
    fn the_hook_appends_a_short_event() {
        let path = std::env::temp_dir().join(format!("hefest-app-hook-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let event = format!(
            r#"{{"hook_event_name":"PreToolUse","transcript_path":"/x","tool_input":{{"file_path":"a.rs","content":"{}","n":1}}}}"#,
            "y".repeat(5000)
        );
        run_hook(&event, &path);
        run_hook("not json", &path);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.len() < 400 && !text.contains("transcript_path"));
        let line: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(line["tool_input"]["file_path"], "a.rs");
        // What a tool was given can come as text, and a path from the agent's folder.
        let event = r#"{"hook_event_name":"PostToolUse","cwd":"/w","tool_name":"edit",
            "tool_input":"{\"path\":\"a.rs\",\"old_str\":\"x\",\"new_str\":\"y\"}"}"#;
        run_hook(event, &path);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let line: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(line["edits"], serde_json::json!([["/w/a.rs", 1, 1]]));
        let settings = hook_settings(Path::new("/opt/my hefest"));
        assert_eq!(
            settings["hooks"]["Stop"][0]["hooks"][0]["command"],
            "\"/opt/my hefest\" hook"
        );
    }
}
