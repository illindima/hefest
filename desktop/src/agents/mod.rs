//! Agents: Claude Code, Copilot CLI or any other agent CLI, each in a tab with its own full
//! interface. Hefest adds what a terminal cannot: what each one is doing, alerts, the brain's
//! tools, continuing Claude conversations after a restart, and sending code over.
//!
//! What it takes is in `hefest-agents`, shared with the terminal version: starting them, reading
//! what they report, and letting them go on when their window is closed.

pub mod asks;
mod choose;
pub mod others;
mod panel;
pub mod result;
mod send;
pub mod spec;
mod starting;
mod status;
pub mod voice;

use panel::place_of;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, MouseButton, MouseDownEvent, Task, Window, div, prelude::*,
    px,
};
use hefest_agents::together::Did;
use hefest_agents::{BUSY, Change, Host, Keepers, Track, With, history, live, names, start};
use hefest_core::model::agent::{
    AgentInfo, AgentSaved, Background, Past, Request, ago, place, repeats,
};
use hefest_core::{AgentStatus, DiffTarget};
use hefest_sys::Paths;
use hefest_term::Spawn;

use crate::base::sizes::EDGE;
use crate::base::theme::Theme;
use crate::base::ui::{chip, empty, heat, icon, panel_head, program_icon};
use crate::panes::Item;
use crate::views::terminal::{TerminalEvent, TerminalView};
use crate::workspace::Workspace;
use crate::workspace::picker::{Choice, Source};
use crate::worktrees::{AllRunning, Running};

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
    /// And sent, as the user pressed return for it already.
    sends: bool,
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

    /// Its program has ended.
    pub fn gone(&self) -> bool {
        self.info.status == AgentStatus::Exited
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
            a.info.status = AgentStatus::NeedsYou;
        }
    }

    pub fn data_dir(&self) -> Option<PathBuf> {
        self.host.data_dir.clone()
    }

    pub fn state_dir(&self) -> Option<PathBuf> {
        self.host.state_dir.clone()
    }

    /// What waits for it to start is sent then, too.
    pub fn sends_first(&mut self, id: u64) {
        if let Some(a) = self.get_mut(id) {
            a.sends = true;
        }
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

    pub fn asking(&self) -> usize {
        let asks = |a: &&Agent| a.info.status == AgentStatus::NeedsYou;
        self.list.iter().filter(asks).count()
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
    /// Nobody looked at any of them yet.
    pub fn pretend_news(&mut self) {
        for a in &mut self.list {
            a.info.seen = false;
        }
    }

    /// It has reported this.
    pub fn pretend_reports(&mut self, id: u64, events: PathBuf) {
        if let Some(a) = self.get_mut(id) {
            a.track = Track::of(events);
        }
    }

    /// What waits for it to start.
    pub fn unsent(&mut self, id: u64) -> String {
        let a = self.get_mut(id);
        a.and_then(|a| a.pending.take()).unwrap_or_default()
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
            sends: false,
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
