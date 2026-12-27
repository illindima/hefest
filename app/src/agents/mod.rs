//! Agents: Claude Code, Copilot CLI or any other agent CLI, each in a tab with its own full
//! interface. Hefest adds what a terminal cannot: what each one is doing, alerts, the brain's
//! tools, continuing Claude conversations after a restart, and sending code over.
//!
//! What it takes is in `hefest-agents`, shared with the terminal version: starting them, reading
//! what they report, and letting them go on when their window is closed.

pub mod asks;
pub mod others;
pub mod result;
pub mod voice;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, MouseButton, MouseDownEvent, Task, Window, div, prelude::*,
    px,
};
use hefest_agents::together::Did;
use hefest_agents::{BUSY, Change, Host, Keepers, Track, With, history, live, names, start};
use hefest_core::model::agent::{AgentInfo, AgentSaved, Background, Past, Request, ago, place};
use hefest_core::{AgentStatus, DiffTarget};
use hefest_sys::Paths;
use hefest_term::Spawn;

use crate::base::actions::OpenFolder;
use crate::base::sizes::EDGE;
use crate::base::theme::Theme;
use crate::base::ui::{chip, empty, heat, icon, icon_label, panel_head, program_icon};
use crate::panels::board::{AllRunning, Running};
use crate::views::terminal_view::{TerminalEvent, TerminalView};
use crate::work::Workspace;
use crate::work::panes::Item;
use crate::work::picker::{Choice, Source};

/// Between text and the Return after it.
const ENTER: Duration = Duration::from_millis(300);
const POLL: Duration = Duration::from_millis(250);
/// Said of an agent whose tab has not been seen since the folder was opened: a program is told
/// the size of its terminal when it starts.
pub const LATER: &str = "Starts when you open it";
/// Past conversations listed in the side panel.
const MOST_PAST: usize = 6;
/// Every window's agents share one folder of event files.
static NEXT: AtomicU64 = AtomicU64::new(1);

pub struct Agent {
    pub id: u64,
    pub info: AgentInfo,
    pub view: Entity<TerminalView>,
    track: Track,
    /// Of what it asks, in its tab.
    pub asked: gpui::ScrollHandle,
    /// Which question that is.
    pub asked_id: std::cell::RefCell<String>,
    /// Typed into its prompt once it is ready.
    pending: Option<String>,
    /// Its files are listed.
    open: bool,
}

impl Agent {
    /// Whether the end of what it asks was in view, in its tab.
    pub fn read_to_end(&self) -> bool {
        crate::agents::asks::to_end(&self.asked)
    }

    /// How many answers it gave, and the last one.
    pub fn answers(&self) -> (u64, &str) {
        self.track.answers()
    }

    /// The files it changed, with the lines it added and removed.
    pub fn files(&self) -> &[(String, usize, usize)] {
        self.track.files()
    }

    /// What you asked it for last, and when.
    pub fn request(&self) -> Option<&(String, u64)> {
        self.track.request()
    }

    /// Its tests, and when it last changed something.
    pub fn did(&self) -> Did {
        self.track.did()
    }

    /// It does nothing, and asks nothing. Only what it says itself counts.
    pub fn rests(&self) -> bool {
        let idle = matches!(self.info.status, AgentStatus::Idle | AgentStatus::Done);
        idle && self.info.request.is_none() && self.reports()
    }

    /// It has stopped, whatever its tests say.
    pub fn over(&self) -> bool {
        self.track.over()
    }

    /// It says itself what it does; else that is only guessed from its terminal.
    pub fn reports(&self) -> bool {
        self.track.reports(&self.info)
    }

    pub fn starts_later(&self, cx: &App) -> bool {
        !self.view.read(cx).started() && !self.track.joined()
    }
}

pub struct Agents {
    list: Vec<Agent>,
    host: Host,
    poll: Option<Task<()>>,
    /// The one last looked at: code is sent to it.
    last: Option<u64>,
    /// The program started last.
    pub program: String,
}

pub use hefest_agents::now;

/// This run's hook settings and events.
pub fn dir(paths: &Paths) -> PathBuf {
    let pid = std::process::id().to_string();
    paths.state_dir.join("agents").join(pid)
}

/// Where agents have their things.
pub fn host(paths: Option<&Paths>) -> Host {
    let hefest = std::env::current_exe().unwrap_or_default();
    // Apps started from Finder have no locale; without one, programs mangle non-ASCII text.
    let locale = std::env::var_os("LANG").is_none();
    let locale = locale.then(|| ("LANG".to_string(), "en_US.UTF-8".to_string()));
    Host {
        dir: paths.map(dir),
        keepers: paths.map(|p| Keepers::new(&p.state_dir, hefest.clone())),
        state_dir: paths.map(|p| p.state_dir.clone()),
        history: paths.map(|p| history::file(&p.data_dir)),
        data_dir: paths.map(|p| p.data_dir.clone()),
        hefest,
        env: locale.into_iter().collect(),
    }
}

impl Agents {
    pub fn new(paths: Option<&Paths>) -> Self {
        Self {
            list: Vec::new(),
            host: host(paths),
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

    #[cfg(test)]
    pub fn pretend_asks(&mut self, request: Request) {
        for a in &mut self.list {
            a.info.request = Some(request.clone());
        }
    }

    pub fn data_dir(&self) -> Option<PathBuf> {
        self.host.data_dir.clone()
    }

    pub fn state_dir(&self) -> Option<PathBuf> {
        self.host.state_dir.clone()
    }

    /// What it had to show was looked at.
    pub fn saw(&mut self, id: u64) {
        if let Some(a) = self.get_mut(id) {
            a.info.seen = true;
        }
    }

    /// It waits for that no more.
    pub fn answered(&mut self, request: &Request) {
        for a in &mut self.list {
            a.info.request.take_if(|r| r == request);
        }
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
        self.list.iter().filter(|a| a.info.waits()).count()
    }

    pub fn forget(&mut self, view: &Entity<TerminalView>) {
        self.list.retain(|a| a.view != *view);
        if self.list.is_empty() {
            self.poll = None;
        }
    }

    pub fn saved(&self, view: &Entity<TerminalView>) -> Option<AgentSaved> {
        self.of(view).map(|a| a.info.saved())
    }
}

#[cfg(test)]
impl Agents {
    /// It has reported this.
    pub fn pretend_reports(&mut self, id: u64, events: PathBuf) {
        if let Some(a) = self.get_mut(id) {
            a.track = Track::of(events);
        }
    }

    /// An agent that is only said to run in this terminal.
    pub fn pretend(&mut self, name: &str, status: AgentStatus, view: Entity<TerminalView>) {
        let mut info = AgentInfo::new("claude", name.to_string());
        info.status = status;
        self.list.push(Agent {
            id: self.list.len() as u64,
            info,
            view,
            track: Track::default(),
            asked: gpui::ScrollHandle::new(),
            asked_id: Default::default(),
            pending: None,
            open: false,
        });
    }
}

impl Agent {
    /// Whether it can go on without its tab.
    pub fn stays(&self) -> bool {
        self.info.live.is_some() && self.info.status != AgentStatus::Exited
    }

    /// How many files it changed, and the lines added and removed.
    pub fn changed(&self) -> (usize, usize, usize) {
        let files = self.track.files();
        let sum = files.iter().fold((0, 0), |n, f| (n.0 + f.1, n.1 + f.2));
        (files.len(), sum.0, sum.1)
    }

    /// Its program's mark, or how hot it is when that matters.
    pub fn mark(&self, t: Theme) -> gpui::AnyElement {
        let quiet = match self.info.status {
            AgentStatus::Idle => true,
            AgentStatus::Done => self.info.seen,
            _ => false,
        };
        if !quiet {
            return heat(self.info.status, self.info.seen, t);
        }
        icon(program_icon(&self.info.program), t.dim).into_any_element()
    }
}

impl Workspace {
    // ---- starting ----------------------------------------------------------------------

    pub fn new_agent(&mut self, program: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.tried("NewClaude");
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
        self.start_agent_on(program, folder, None, window, cx);
    }

    /// Starts one, and types `ask` for it, which the user reads and sends.
    pub fn start_agent_on(
        &mut self,
        program: &str,
        folder: PathBuf,
        ask: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_apart(&folder, window, cx) {
            let program = program.to_string();
            let start = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                w.agents.program.clone_from(&program);
                w.start_new_agent(&program, ask, window, cx);
            };
            return crate::work::sessions::open(folder, start, window, cx);
        }
        self.agents.program = program.into();
        let folder = Some(folder).filter(|f| self.root.as_ref() != Some(f));
        self.start_agent_with(program, ask, folder, window, cx);
    }

    /// In another folder, but in a pane of this session.
    pub fn start_agent_here(
        &mut self,
        program: &str,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agents.program = program.into();
        self.start_agent_with(program, None, Some(folder), window, cx);
    }

    fn start_agent_with(
        &mut self,
        program: &str,
        pending: Option<String>,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.agent_pane();
        self.start_in_pane(program, pending, folder, pane, window, cx);
    }

    pub fn start_agent_at(
        &mut self,
        program: &str,
        pane: hefest_core::PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_in_pane(program, None, None, pane, window, cx);
    }

    fn start_in_pane(
        &mut self,
        program: &str,
        pending: Option<String>,
        folder: Option<PathBuf>,
        pane: hefest_core::PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = AgentSaved {
            program: program.into(),
            name: format!("{program} 1"),
            folder,
            ..AgentSaved::default()
        };
        let before = self.agents.last;
        self.open_agent(saved, pane, pending, window, cx);
        if self.agents.last != before
            && let Some(a) = self.agents.last.and_then(|id| self.agents.get(id))
        {
            let view = a.view.clone();
            let mut others = self.agents.list.iter().rev().filter(|b| b.id != a.id);
            let near = others.find(|b| b.view.read(cx).was_shown());
            let near = near.map(|b| b.view.clone());
            view.update(cx, |v, cx| {
                if let Some(near) = near {
                    v.sized_like(near.read(cx));
                }
                v.start_soon(cx);
            });
        }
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
        let new = saved.session.is_none() && saved.live.is_none();
        let kiro = saved.program == "kiro";
        let mut info = AgentInfo::restored(saved);
        // One that is gone would keep the agent from starting at all.
        info.folder = info.folder.filter(|f| f.is_dir());
        let folder = info.folder.clone().unwrap_or_else(|| self.home());
        if new && names::stand_in(&info.program, &info.name) {
            let others = self.agents.list.iter().map(|a| &a.info);
            info.name = names::first(&info.program, &folder, others);
        }
        let mut track = Track::default();
        if self.agents.host.find(&mut info, &mut track).is_none() {
            info.since = now();
            if let Err(e) = start::program(&info.program, &self.config.agents) {
                self.drop_if_empty(pane, window, cx);
                self.warn(e, cx);
                return;
            }
        }
        if self.agents.list.is_empty()
            && let Some(note) = hefest_sys::caps::no_colors_note()
        {
            self.say(note, cx);
        }
        let spawn = Spawn {
            name: info.name.clone(),
            program: PathBuf::new(),
            args: Vec::new(),
            cwd: folder,
            env: Vec::new(),
        };
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let view = self.add_terminal(spawn, pane, window, cx);
        view.update(cx, |v, _| v.wait());
        self.agents.last = Some(id);
        self.agents.list.push(Agent {
            id,
            info,
            view,
            track,
            asked: gpui::ScrollHandle::new(),
            asked_id: Default::default(),
            pending,
            open: false,
        });
        self.poll_agents(cx);
        self.tell_board(cx);
        self.fit_result(window, cx);
        if kiro {
            self.ask_about_kiro(window, cx);
        }
        cx.notify();
    }

    /// Shows an agent that runs in the background, or continues a past conversation. One that
    /// is in a window already is gone to.
    pub fn go_to_agent(&mut self, saved: AgentSaved, window: &mut Window, cx: &mut Context<Self>) {
        self.tell_board(cx);
        let open = AllRunning::all(cx).into_iter().find(|a| {
            let talks = saved.session.is_some() && a.session == saved.session;
            a.also.is_none()
                && a.status != AgentStatus::Exited
                && (talks || saved.live.is_some() && a.live == saved.live)
        });
        match open.map(|a| a.id) {
            Some(id) if self.agents.get(id).is_some() => self.show_agent(id, window, cx),
            Some(id) => cx.defer(move |cx| crate::show_agent(id, cx)),
            None => {
                let mut saved = saved;
                // As sessions name theirs: through a link it would never be the same.
                let real = saved
                    .folder
                    .as_ref()
                    .and_then(|f| dunce::canonicalize(f).ok());
                saved.folder = real.or(saved.folder);
                let apart = saved.folder.clone();
                let apart = apart.filter(|f| f.is_dir() && self.is_apart(f, window, cx));
                if let Some(folder) = apart {
                    let show = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        w.go_to_agent(saved, window, cx);
                    };
                    return crate::work::sessions::open(folder, show, window, cx);
                }
                saved.folder = saved.folder.filter(|f| self.root.as_ref() != Some(f));
                let pane = self.agent_pane();
                self.open_agent(saved, pane, None, window, cx);
            }
        }
    }

    /// Its terminal is shown: finds the agent if it is running, or starts it.
    fn begin_agent(&mut self, id: u64, cx: &mut Context<Self>) {
        let home = self.home();
        let Some(a) = self.agents.get(id) else {
            return;
        };
        // The project's brain is of the folder it works in.
        let root = a.info.folder.as_ref().or(self.root.as_ref());
        let brain = root.and_then(|r| self.brain_dirs_of(r));
        let brain = brain.filter(|_| self.config.brain.mcp);
        let folder = a.info.folder.clone().unwrap_or(home);
        // One in the main folder works in the others too, if the user trusts them.
        let main = self.root.as_ref() == Some(&folder);
        let more = self.folders().into_iter().skip(1);
        let more: Vec<PathBuf> = more.filter(|f| main && self.trusts.yes(f)).collect();
        let with = With {
            id,
            folder: &folder,
            more: &more,
            config: &self.config.agents,
            brain: brain.as_ref(),
        };
        let host = self.agents.host.clone();
        let Some(a) = self.agents.list.iter_mut().find(|a| a.id == id) else {
            return;
        };
        let begun = host.begin(&mut a.info, &mut a.track, with);
        a.view.update(cx, |v, cx| match begun {
            Ok(b) => v.begin(b.spawn, b.open, cx),
            Err(e) => v.fail(e, cx),
        });
        self.tell_board(cx);
        cx.notify();
    }

    /// The tab of an agent is closed. That ends it, unless another window shows it too.
    pub fn end_agent(&mut self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        let Some(a) = self.agents.of(view) else {
            return;
        };
        // One that runs but was not looked at here has no terminal yet.
        let unseen = view.read(cx).terminal().is_none() && a.track.joined();
        match a.info.live.clone().filter(|_| unseen) {
            Some(live) => self.stop_agent(live, None, cx),
            None => view.update(cx, |v, _| v.close()),
        }
    }

    /// Closes an agent's tab and lets it go on.
    pub fn leave_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get(id) else {
            return;
        };
        if !a.stays() {
            return self.say("This agent cannot go on without its tab".into(), cx);
        }
        let (view, name) = (a.view.clone(), a.info.name.clone());
        // It is not this window's any more when the tab goes.
        self.agents.forget(&view);
        self.remove(&Item::Terminal(view), window, cx);
        self.say(format!("“{name}” goes on in the background"), cx);
        others::look(cx).detach();
    }

    /// Ends an agent that runs without a window. `name`: say so.
    fn stop_agent(&mut self, live: String, name: Option<String>, cx: &mut Context<Self>) {
        let Some(keepers) = self.agents.host.keepers.clone() else {
            return;
        };
        self.job(
            move || keepers.stop(&live),
            move |this, ended, _, cx| {
                match (ended, name) {
                    (Ok(()), Some(name)) => this.say(format!("“{name}” has ended"), cx),
                    (Err(e), Some(name)) => this.warn(format!("Cannot stop “{name}”: {e}"), cx),
                    _ => {}
                }
                others::look(cx).detach();
            },
            cx,
        );
    }

    /// Some got another name, here, in another window or in the terminal version.
    pub fn agents_renamed(&mut self, names: &[(String, String)], cx: &mut Context<Self>) {
        for a in &mut self.agents.list {
            let new = names.iter().find(|n| a.info.live.as_ref() == Some(&n.0));
            if let Some((_, name)) = new {
                a.info.name.clone_from(name);
                cx.notify();
            }
        }
    }

    /// Starts an agent again after its program ended. It continues its conversation, unless
    /// it ended within seconds (a conversation that cannot be continued): then it is new.
    pub fn restart_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get_mut(id) else {
            return;
        };
        a.track.again(&mut a.info);
        let view = a.view.clone();
        self.set_status(
            id,
            AgentStatus::Starting,
            Some(String::new()),
            now(),
            window,
            cx,
        );
        self.begin_agent(id, cx);
        self.show(&Item::Terminal(view), window, cx);
    }

    // ---- what they are doing -----------------------------------------------------------

    fn set_status(
        &mut self,
        id: u64,
        status: AgentStatus,
        detail: Option<String>,
        at: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(a) = self.agents.get(id) else {
            return;
        };
        let item = Item::Terminal(a.view.clone());
        let shown = self.is_shown(&item);
        let looking = window.is_window_active() && shown;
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
        a.info.since = at;
        if status == AgentStatus::NeedsYou {
            // What it reports may be read before its question was looked for.
            let request = a.track.asks(&asks::look(true, cx));
            if a.info.request != request {
                a.info.request = request;
                a.asked = gpui::ScrollHandle::new();
            }
        }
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
        let (name, request) = (a.info.name.clone(), a.info.request.clone());
        // macOS only takes notifications from an app bundle.
        if !window.is_window_active() && notify && cx.app_path().is_ok() {
            let tag = format!("agent-{id}");
            cx.show_system_notification(asks::notification(tag, &name, &what, request.as_ref()));
        }
        // In front of the question itself it would only be in the way.
        if !shown {
            self.say(format!("“{name}” {what}"), cx);
        }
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
            detail: match a.starts_later(cx) {
                true => LATER.to_string(),
                false => a.info.detail.clone(),
            },
            since: a.info.since,
            folder: a.info.folder.clone().unwrap_or_else(|| self.home()),
            session: a.info.session.clone(),
            live: a.info.live.clone(),
            also: None,
        };
        let all = self.agents.list.iter().map(one).collect();
        AllRunning::tell(cx.entity_id(), all, cx);
    }

    pub fn look_at_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<u64> = self.agents.list.iter().map(|a| a.id).collect();
        let asked = asks::look(false, cx);
        for a in &mut self.agents.list {
            let request = a.track.asks(&asked);
            if a.info.request != request {
                if request.is_none() && cx.app_path().is_ok() {
                    // Answered elsewhere: its buttons would do nothing.
                    let tag = format!("agent-{}", a.id);
                    cx.dismiss_system_notification(&tag).detach();
                }
                a.info.request = request;
                // Read from its start.
                a.asked = gpui::ScrollHandle::new();
                cx.notify();
            }
        }
        for id in ids {
            let Some(a) = self.agents.get_mut(id) else {
                continue;
            };
            let view = a.view.read(cx);
            // In tests no program runs, whatever its agent is said to do.
            let ended = view.ended() && !cfg!(test);
            let failed = view.terminal().and_then(|t| t.failed());
            let mut lost = None;
            if ended && a.info.status != AgentStatus::Exited {
                let name = a.info.name.clone();
                let again = match &failed {
                    Some(why) if a.track.stay_here() => {
                        // Better one that ends with Hefest than none.
                        lost = Some(format!("“{name}” ends when Hefest is closed: {why}"));
                        true
                    }
                    Some(why) => {
                        lost = Some(format!("“{name}”: {why}"));
                        false
                    }
                    None => a.track.try_again(&mut a.info),
                };
                if again {
                    self.begin_agent(id, cx);
                }
                if let Some(text) = lost {
                    self.warn(text, cx);
                }
                if again {
                    continue;
                }
            }
            let Some(a) = self.agents.get_mut(id) else {
                continue;
            };
            let news = a.track.look(&a.info, ended);
            if let Some(name) = a.track.name(&a.info).map(str::to_string) {
                if let Some(t) = a.view.read(cx).terminal() {
                    live::rename(t, &name);
                }
                a.info.name = name;
                cx.notify();
            }
            for change in news {
                self.agent_changed(id, change, window, cx);
            }
        }
        self.look_at_result(window, cx);
        // One of them ended, or began again.
        if self.team().len() != self.together.fitted {
            self.fit_result(window, cx);
        }
        self.tell_board(cx);
    }

    fn agent_changed(
        &mut self,
        id: u64,
        change: Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(a) = self.agents.get_mut(id)
            && change.session.is_some()
        {
            a.info.session = change.session;
        }
        self.set_status(id, change.status, change.detail, change.at, window, cx);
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
        let id = a.id;
        let change = match event {
            TerminalEvent::Output => a.track.output(&a.info),
            TerminalEvent::Bell => a.track.bell(&a.info),
            // Its last words may be unread, and say whether it had started.
            TerminalEvent::Closed => return self.look_at_agents(window, cx),
            TerminalEvent::Again => return self.restart_agent(id, window, cx),
            TerminalEvent::Begin => return self.begin_agent(id, cx),
            _ => None,
        };
        if let Some(change) = change {
            self.agent_changed(id, change, window, cx);
        }
    }

    /// The agent being looked at has nothing new to show any more.
    pub fn seen(&mut self, cx: &mut Context<Self>) {
        let Some(Item::Terminal(view)) = self.current().filter(|_| !self.behind) else {
            return;
        };
        let view = view.clone();
        if let Some(a) = self.agents.list.iter_mut().find(|a| a.view == view) {
            a.info.seen = true;
            if let Some(t) = view.read(cx).terminal() {
                t.claim();
            }
            self.agents.last = Some(a.id);
            cx.notify();
        }
    }

    pub fn show_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.agents.get(id).map(|a| a.view.clone()) {
            self.show(&Item::Terminal(view), window, cx);
        }
    }

    /// The agent that has waited longest, in any window or none: one that asks before one that
    /// is done. Without one, an agent that works.
    pub fn show_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tell_board(cx);
        let front = match self.current() {
            Some(Item::Terminal(v)) => self.agents.of(v).map(|a| a.id),
            _ => None,
        };
        let all = AllRunning::all(cx).into_iter();
        let all: Vec<Running> = all.filter(|a| Some(a.id) != front).collect();
        let asks = |a: &Running| a.status == AgentStatus::NeedsYou;
        let waits = |a: &&Running| asks(a) || a.status == AgentStatus::Done && !a.seen;
        let works = |a: &&Running| a.status == AgentStatus::Working && a.also.is_none();
        let next = all.iter().filter(waits).min_by_key(|a| (!asks(a), a.since));
        let next = next.or_else(|| all.iter().filter(works).min_by_key(|a| a.since));
        let Some(next) = next else {
            return self.say("No other agent is waiting for you".into(), cx);
        };
        let id = next.id;
        match &next.also {
            Some(saved) => self.go_to_agent(saved.clone(), window, cx),
            None if self.agents.get(id).is_some() => self.show_agent(id, window, cx),
            None => cx.defer(move |cx| crate::show_agent(id, cx)),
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
                    Some(format!("@{} ", self.mention_of_diff(d.read(cx), path)))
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
        let rel = self.index.places().mention(path);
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
        self.type_to(id, text, cx);
        if let Some(name) = self.agents.get(id).map(|a| a.info.name.clone()) {
            self.say(format!("Added to the prompt of “{name}”"), cx);
        }
    }

    /// Presses Return there in a moment: text and Return that arrive together are taken for a
    /// paste. Only for those still at rest by then, as it would say yes to a question.
    pub fn enter_later(&self, ids: Vec<u64>, cx: &mut Context<Self>) {
        let (window, timer) = (self.window, cx.background_executor().timer(ENTER));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    // What was reported since the last look.
                    this.look_at_agents(window, cx);
                    for id in ids {
                        if let Some(a) = this.agents.get(id).filter(|a| a.rests()) {
                            a.view.clone().update(cx, |v, cx| v.enter(cx));
                        }
                    }
                })
            });
        })
        .detach();
    }

    /// The same without a word about it.
    pub fn type_to(&mut self, id: u64, text: &str, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get_mut(id) else {
            return;
        };
        if a.info.status == AgentStatus::Starting {
            let pending = a.pending.get_or_insert_default();
            pending.push_str(text);
            pending.push('\n');
        } else {
            let view = a.view.clone();
            view.update(cx, |v, cx| v.add_line(text, cx));
        }
    }

    // ---- choosing ----------------------------------------------------------------------

    /// The programs that can be started: name in the settings, icon, title.
    pub fn programs(&self) -> Vec<(String, &'static str, String)> {
        let all = self.config.agents.choices().into_iter();
        all.map(|(name, known)| {
            let title = known.map_or(name.clone(), |p| p.title.to_string());
            (name.clone(), program_icon(&name), title)
        })
        .collect()
    }

    /// Every agent that can be started.
    pub fn agent_choices(&self) -> Vec<Choice> {
        let all = self.programs().into_iter();
        all.map(|(name, image, title)| {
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
                let history = this.agents.host.history.clone();
                if let Some(a) = this.agents.get_mut(id) {
                    if let Some(t) = a.view.read(cx).terminal() {
                        live::rename(t, &name);
                    }
                    if let Some((file, session)) = history.zip(a.info.session.as_ref()) {
                        history::rename(&file, session, &name);
                    }
                    a.info.name = name;
                    cx.notify();
                }
            },
            window,
            cx,
        );
    }

    pub fn agent_menu(&self, id: u64) -> Vec<Choice> {
        let Some(a) = self.agents.get(id) else {
            return vec![];
        };
        let item = Item::Terminal(a.view.clone());
        let mut menu = vec![
            Choice::new("edit", "Rename…", move |w, window, cx| {
                w.rename_agent(id, window, cx);
            }),
            Choice::new("refresh", "Start again", move |w, window, cx| {
                w.restart_agent(id, window, cx);
            }),
            Choice::new("close", "Close", move |w, window, cx| {
                w.close_items(vec![item.clone()], window, cx);
            }),
        ];
        if a.stays() {
            menu.insert(2, Self::leaving(id));
        }
        menu
    }

    pub fn leaving(id: u64) -> Choice {
        Choice::new("minus", "Leave in the background", move |w, window, cx| {
            w.leave_agent(id, window, cx);
        })
    }

    // ---- past conversations ------------------------------------------------------------

    pub fn continue_past(&mut self, p: &Past, window: &mut Window, cx: &mut Context<Self>) {
        if p.folder.is_dir() {
            return self.go_to_agent(p.saved(), window, cx);
        }
        self.warn(
            format!("It was in {}, which is gone", p.folder.display()),
            cx,
        );
    }

    /// Searches the conversations of all folders, to continue one.
    pub fn pick_past(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = now();
        let one = |p: Past| {
            let place = place_of(&p);
            let words = format!("{} {place} {} {}", p.first, p.program, p.folder.display());
            Choice::new(program_icon(&p.program), p.title.clone(), {
                let p = p.clone();
                move |w, window, cx| w.continue_past(&p, window, cx)
            })
            .detail(place)
            .hint(ago(p.last, now))
            .help(p.first)
            .words(&words)
        };
        let all: Vec<Choice> = others::past(cx).into_iter().map(one).collect();
        if all.is_empty() {
            let text = "No past conversations yet. Those you have with agents from now on are kept";
            return self.say(text.into(), cx);
        }
        let from = Source::Choices(all);
        self.open_picker("Continue a conversation", from, window, cx);
    }

    fn rename_past(&mut self, p: &Past, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(file), session) = (self.agents.host.history.clone(), p.session.clone()) else {
            return;
        };
        self.ask_text(
            "Name",
            &p.title,
            0..p.title.len(),
            "",
            move |_, name, _, cx| {
                history::rename(&file, &session, &name);
                others::look(cx).detach();
            },
            window,
            cx,
        );
    }

    fn past_menu(&self, p: &Past) -> Vec<Choice> {
        let (one, other, third) = (p.clone(), p.clone(), p.session.clone());
        vec![
            Choice::new("play", "Continue", move |w, window, cx| {
                w.continue_past(&one, window, cx);
            }),
            Choice::new("edit", "Rename…", move |w, window, cx| {
                w.rename_past(&other, window, cx);
            }),
            Choice::new("close", "Take off the list", move |w, _, cx| {
                if let Some(file) = &w.agents.host.history {
                    history::remove(file, &third);
                    others::look(cx).detach();
                }
            }),
        ]
    }

    pub fn background_menu(&self, b: &Background) -> Vec<Choice> {
        let (saved, live, name) = (b.saved(), b.id.clone(), b.name.clone());
        vec![
            Choice::new("right", "Show", move |w, window, cx| {
                w.go_to_agent(saved.clone(), window, cx);
            }),
            Choice::new("close", "Stop…", move |w, window, cx| {
                let (live, said) = (live.clone(), name.clone());
                w.confirm(
                    &format!("Stop “{name}”?"),
                    "Its program ends. The conversation can be continued.",
                    "Stop",
                    move |w, _, cx| w.stop_agent(live, Some(said), cx),
                    window,
                    cx,
                );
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
        let doing = if a.starts_later(cx) {
            Some(LATER)
        } else if a.info.request.is_some() {
            None
        } else if matches!(status, AgentStatus::Working | AgentStatus::NeedsYou) {
            Some(detail).filter(|d| !d.is_empty())
        } else {
            None
        };
        let (_, added, removed) = a.changed();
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
                        here && !a.track.files().is_empty(),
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
                    .child(a.mark(t))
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
                            chip("Needs you", t.modified, t).into_any_element()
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
            .children(a.info.request.as_ref().map(|r| {
                let ask = self.draw_request(format!("ask-{id}"), r, cx);
                div().pl(px(28.)).py_1().pr_1().child(ask)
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
        let files = a.track.files().iter().enumerate().filter(|_| listed);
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

    fn background_row(&self, b: &Background, now: u64, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let mark = match b.status {
            Some(s) if s != AgentStatus::Idle => heat(s, true, t),
            _ => icon(program_icon(&b.program), t.dim).into_any_element(),
        };
        let mut below = place(&b.folder);
        if !b.detail.trim().is_empty() && b.request.is_none() {
            below = format!("{below}: {}", b.detail.trim());
        }
        let right = if b.needs_you() {
            chip("Needs you", t.modified, t).into_any_element()
        } else {
            faint(ago(b.since, now), t)
        };
        let (saved, one) = (b.saved(), b.clone());
        let row = plain_row(
            format!("live-{}", b.id),
            mark,
            &b.name,
            right,
            Some(below),
            t,
        );
        row.children(b.request.as_ref().map(|r| {
            let ask = self.draw_request(format!("ask-{}", b.id), r, cx);
            div().pl(px(28.)).py_1().pr_1().child(ask)
        }))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.go_to_agent(saved.clone(), window, cx);
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                let menu = this.background_menu(&one);
                this.open_menu(e.position, menu, cx);
            }),
        )
        .into_any_element()
    }

    /// The latest ones; the search has all.
    fn past_rows(&self, now: u64, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let past = others::past(cx);
        if past.is_empty() {
            return Vec::new();
        }
        let head = div()
            .id("past")
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(t.size.row))
            .px_1()
            .mt_2()
            .rounded_md()
            .text_color(t.dim)
            .hover(|d| d.bg(t.hover))
            .child(icon("history", t.dim))
            .child(div().flex_1().child("Past conversations"))
            .child(icon("search", t.dim))
            .tooltip(crate::base::ui::tip("Search all of them", "⌥⌘R", t))
            .on_click(cx.listener(|this, _, window, cx| this.pick_past(window, cx)));
        let row = |p: &Past| {
            let below = place_of(p);
            let mark = icon(program_icon(&p.program), t.faint).into_any_element();
            let right = faint(ago(p.last, now), t);
            let (one, other) = (p.clone(), p.clone());
            let row = plain_row(
                format!("past-{}", p.session),
                mark,
                &p.title,
                right,
                Some(below),
                t,
            );
            row.on_click(cx.listener(move |this, _, window, cx| {
                this.continue_past(&one, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let menu = this.past_menu(&other);
                    this.open_menu(e.position, menu, cx);
                }),
            )
            .into_any_element()
        };
        let first = std::iter::once(head.into_any_element());
        first.chain(past.iter().take(MOST_PAST).map(row)).collect()
    }

    /// A changed file's diff, or the file if git has nothing to compare.
    fn open_edited(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.root.as_ref().map_or(path.into(), |r| r.join(path));
        let rel = self.index.rel(&path);
        let changed = rel.is_some_and(|r| self.change_of(&r).is_some());
        let of = self.repo_of(&path).filter(|_| changed);
        let shown = of.and_then(|of| {
            self.at_repo(of, |this| {
                let path = this.git.repo.as_ref()?.rel(&path)?;
                let target = DiffTarget::File {
                    path,
                    staged: false,
                };
                this.open_diff(target, window, cx);
                Some(())
            })
        });
        if shown.flatten().is_none() {
            self.open_file(&path, window, cx);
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
        // The agents of other sessions. This one cannot be read: it is being drawn.
        for (_, view) in crate::work::sessions::all(cx) {
            if view.entity_id() == self.id {
                continue;
            }
            let w = view.read(cx);
            if w.agents.list.is_empty() {
                continue;
            }
            let name = w.session_name();
            rows.push(group(name, false).mt_2().into_any_element());
            rows.extend(w.agents.all().map(|a| self.agent_row(a, false, now, cx)));
        }
        let background = others::background(cx);
        if !background.is_empty() {
            let head = |name: &str, image| {
                let d = div().flex().flex_none().items_center().gap_1p5();
                d.h(px(t.size.row))
                    .px_1()
                    .mt_2()
                    .text_color(t.dim)
                    .child(icon(image, t.dim))
                    .child(name.to_string())
            };
            rows.push(head("In the background", "minus").into_any_element());
        }
        rows.extend(background.iter().map(|b| self.background_row(b, now, cx)));
        rows.extend(self.past_rows(now, cx));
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
                    .gap_2()
                    .px(px(EDGE))
                    .pb_2()
                    .child(self.start_button("side", cx))
                    .child(
                        icon_label("add-folder", "folder", "Open folder", t).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.choose_folder(&OpenFolder, window, cx);
                            },
                        )),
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

/// Where a conversation was: its folder and branch. A worktree is mostly named like its branch.
fn place_of(p: &Past) -> String {
    let folder = place(&p.folder);
    match &p.branch {
        Some(branch) if *branch != folder => format!("{folder}, {branch}"),
        _ => folder,
    }
}

fn faint(text: String, t: Theme) -> AnyElement {
    let d = div().flex_none().text_size(px(t.size.small));
    d.text_color(t.faint).child(text).into_any_element()
}

/// Built like the row of an agent in this window.
fn plain_row(
    id: String,
    mark: AnyElement,
    name: &str,
    right: AnyElement,
    below: Option<String>,
    t: Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::SharedString::from(id))
        .flex()
        .flex_col()
        .w_full()
        .px_1()
        .py(px(2.))
        .rounded_md()
        .hover(|d| d.bg(t.hover))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .h(px(t.size.row - 2.))
                .child(div().flex_none().size(px(18.)))
                .child(mark)
                .child(div().flex_1().min_w_0().truncate().child(name.to_string()))
                .child(right),
        )
        .children(below.map(|text| {
            div()
                .pl(px(48.))
                .pb(px(4.))
                .truncate()
                .text_size(px(t.size.small))
                .text_color(t.dim)
                .child(text)
        }))
}
