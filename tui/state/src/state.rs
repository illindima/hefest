//! Plain-data application state.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::Prompt;
use crate::choose::Choose;
use crate::keymap::Keymap;
use crate::palette::PaletteState;
use hefest_core::GitSummary;
use hefest_core::config::Config;
use hefest_core::model::agent::{AgentInfo, Background, Past};
use hefest_core::model::key::Key;
use hefest_core::model::layout::{LayoutSnapshot, Node, PaneId, PaneKind, TabSnapshot};
use hefest_core::model::offer::Offers;
use hefest_core::model::task::Task;
use hefest_core::plugin::Plugins;

#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    /// From the setup; shown instead of the focused pane's title.
    pub name: Option<String>,
    pub root: Node,
    pub focused: PaneId,
    pub zoomed: bool,
    /// The most recently focused "main" pane (editor/placeholder); files open there when a
    /// tool pane (file tree, search) has focus.
    pub last_main: Option<PaneId>,
}

/// What the open folder has, for the welcome screen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Folder {
    pub root: PathBuf,
    /// A project brain (`.hefest/brain/`).
    pub brain: bool,
    /// A setup of its own (`.hefest.yaml`).
    pub setup: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    Palette(PaletteState),
    /// The file finder overlay is open; its state lives in the UI layer.
    Finder,
    /// A one-line question (URL, branch name, folder).
    Prompt(Prompt),
    /// Which of several things to do.
    Choose(Choose),
    /// The Find in Files popup is open; its state lives in the UI layer.
    FindInFiles,
    /// Moving the focused pane: arrows (or h j k l) move it, anything else ends.
    MovePane,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub level: StatusLevel,
    /// Increments with every message so a stale clear-timer cannot erase a newer message.
    pub seq: u64,
}

#[derive(Debug, Clone)]
pub struct AppState {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub panes: BTreeMap<PaneId, PaneKind>,
    /// The file shown by each editor pane.
    pub paths: BTreeMap<PaneId, PathBuf>,
    pub mode: Mode,
    /// Keys typed so far in an unfinished chord (e.g. after the leader `ctrl+]`).
    pub pending: Vec<Key>,
    /// The command the last key ran (the app logs it, so key checks can see it).
    pub key_command: Option<&'static str>,
    /// The terminal reports every key unambiguously (kitty keyboard protocol). Without it,
    /// `ctrl+shift+<letter>` arrives as `ctrl+<letter>` and Option/Alt keys may type text.
    pub full_keyboard: bool,
    pub status: Option<Status>,
    pub keymap: Keymap,
    pub config: Config,
    /// What is known about languages and tools.
    pub plugins: Plugins,
    /// What would set up the projects of the open files, for the palette.
    pub installs: Vec<Task>,
    /// What is missing and a command installs: shown at the bottom right until it is answered.
    pub offers: Offers,
    /// Branch and changes of the workspace repository, when there is one.
    pub git: Option<GitSummary>,
    /// Recently opened workspaces, newest first.
    pub recent: Vec<PathBuf>,
    /// Shell profile names found on this machine (for the "new terminal with shell" prompt).
    pub shells: Vec<String>,
    /// Terminal panes started with a chosen shell (others use the configured default).
    pub terminal_shells: BTreeMap<PaneId, String>,
    /// Commands typed into terminal panes when they start (from the setup).
    pub terminal_runs: BTreeMap<PaneId, String>,
    /// Terminal panes started for a task (running a project). Not saved: what ran is over.
    pub terminal_tasks: BTreeMap<PaneId, Task>,
    /// Agent panes: what they run and what they are doing.
    pub agents: BTreeMap<PaneId, AgentInfo>,
    /// Agents that run in no pane of this Hefest.
    pub background: Vec<Background>,
    /// Conversations that can be continued, the latest first.
    pub past: Vec<Past>,
    /// The computer is being kept awake.
    pub awake: bool,
    /// The open folder (none until the app has looked at it).
    pub folder: Option<Folder>,
    /// A newer Hefest release, once the app has found one.
    pub new_release: Option<String>,
    /// What a terminal runs to update Hefest (`/path/to/hefest update`); none disables updating.
    pub update_command: Option<String>,
    /// The same to report a problem.
    pub report_command: Option<String>,
    pub quit: bool,
    next_pane: u64,
    next_status: u64,
}

impl AppState {
    /// A fresh state with one tab holding a welcome pane. The app spawns pane objects for
    /// every entry in `panes` at startup.
    pub fn new(config: Config, keymap: Keymap) -> Self {
        let first = PaneId(1);
        let mut panes = BTreeMap::new();
        panes.insert(first, PaneKind::Welcome);
        Self {
            tabs: vec![Tab {
                name: None,
                root: Node::leaf(first),
                focused: first,
                zoomed: false,
                last_main: Some(first),
            }],
            active: 0,
            panes,
            paths: BTreeMap::new(),
            mode: Mode::Normal,
            pending: Vec::new(),
            key_command: None,
            full_keyboard: true,
            status: None,
            keymap,
            config,
            plugins: Plugins::default(),
            installs: Vec::new(),
            offers: Offers::default(),
            git: None,
            recent: Vec::new(),
            shells: Vec::new(),
            terminal_shells: BTreeMap::new(),
            terminal_runs: BTreeMap::new(),
            terminal_tasks: BTreeMap::new(),
            awake: false,
            folder: None,
            new_release: None,
            update_command: None,
            report_command: None,
            agents: BTreeMap::new(),
            background: Vec::new(),
            past: Vec::new(),
            quit: false,
            next_pane: 2,
            next_status: 1,
        }
    }

    pub fn tab(&self) -> &Tab {
        // Invariant: `tabs` is never empty and `active` is always in range.
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn focused(&self) -> PaneId {
        self.tab().focused
    }

    pub fn kind_of(&self, id: PaneId) -> Option<PaneKind> {
        self.panes.get(&id).copied()
    }

    pub fn palette(&self) -> Option<&PaletteState> {
        match &self.mode {
            Mode::Palette(p) => Some(p),
            _ => None,
        }
    }

    pub(crate) fn alloc_pane(&mut self) -> PaneId {
        let id = PaneId(self.next_pane);
        self.next_pane += 1;
        id
    }

    pub fn set_status(&mut self, text: impl Into<String>, level: StatusLevel) {
        self.status = Some(Status {
            text: text.into(),
            level,
            seq: self.next_status,
        });
        self.next_status += 1;
    }

    pub fn snapshot(&self) -> LayoutSnapshot {
        let tab = |t: &Tab| {
            let leaves = t.root.leaves();
            // What the map knows about this tab's panes.
            fn pick<V: Clone>(leaves: &[PaneId], map: &BTreeMap<PaneId, V>) -> Vec<(PaneId, V)> {
                leaves
                    .iter()
                    .filter_map(|id| map.get(id).map(|v| (*id, v.clone())))
                    .collect()
            }
            TabSnapshot {
                name: t.name.clone(),
                root: t.root.clone(),
                focused: t.focused,
                panes: pick(&leaves, &self.panes),
                paths: pick(&leaves, &self.paths),
                shells: pick(&leaves, &self.terminal_shells),
                runs: pick(&leaves, &self.terminal_runs),
                agent_panes: pick(&leaves, &self.agents)
                    .into_iter()
                    .map(|(id, a)| (id, a.saved()))
                    .collect(),
            }
        };
        LayoutSnapshot {
            version: LayoutSnapshot::VERSION,
            active: self.active,
            tabs: self.tabs.iter().map(tab).collect(),
        }
    }

    /// Replaces all tabs with `snap`. The caller must have validated it. Pane ids from the
    /// snapshot are kept, and the id counter moves past them.
    pub(crate) fn restore(&mut self, snap: LayoutSnapshot) {
        self.panes.clear();
        self.paths.clear();
        self.tabs.clear();
        self.terminal_shells.clear();
        self.terminal_runs.clear();
        self.terminal_tasks.clear();
        self.agents.clear();
        let mut max_id = 0;
        for tab in snap.tabs {
            for (id, kind) in &tab.panes {
                self.panes.insert(*id, *kind);
                max_id = max_id.max(id.0);
            }
            for (id, path) in &tab.paths {
                self.paths.insert(*id, path.clone());
            }
            self.terminal_shells.extend(tab.shells.iter().cloned());
            self.terminal_runs.extend(tab.runs.iter().cloned());
            for (id, a) in &tab.agent_panes {
                self.agents.insert(*id, AgentInfo::restored(a.clone()));
            }
            let last_main = tab
                .panes
                .iter()
                .find(|(id, k)| k.is_main() && *id == tab.focused)
                .or_else(|| tab.panes.iter().find(|(_, k)| k.is_main()))
                .map(|(id, _)| *id);
            let mut root = tab.root;
            root.sanitize();
            self.tabs.push(Tab {
                name: tab.name,
                root,
                focused: tab.focused,
                zoomed: false,
                last_main,
            });
        }
        self.active = snap.active;
        self.next_pane = max_id + 1;
    }
}

/// A recently opened workspace, for the welcome screen.
pub type RecentList = Vec<PathBuf>;
