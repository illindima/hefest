//! The event loop and effect executor: the only place where state, pane objects, the
//! terminal and background tasks meet.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hefest_core::model::files::FileIndex;
use hefest_core::{Action, AppState, Choice, Choose, Divider, PaneId, StatusLevel, update};
use hefest_editor::{DocId, SyntaxWorker};
use hefest_fs::{Scans, Watcher};
use hefest_ui::{Finder, FrameLayout, Glyphs, Panes, SharedClipboard, Theme};
use tokio::sync::mpsc;

use crate::services::{AppMsg, DocStore, SystemClipboard};

pub(crate) mod agent;
mod assist;
pub(crate) mod brain;
mod effects;
mod events;
mod files;
mod find;
pub(crate) mod git;
mod input;
pub(crate) mod lsp;
pub(crate) mod nav;
mod run;
pub(crate) mod session;
mod tasks;
mod term;
#[cfg(test)]
mod tests;
pub mod trees;
use git::GitService;

/// How many recent workspaces are remembered.
const RECENT_MAX: usize = 20;

/// Project search stops after this many results.
const MAX_SEARCH_HITS: usize = 10_000;

/// What a held mouse button is doing.
#[derive(Debug)]
enum MouseDrag {
    /// Resizing a split.
    Divider(Divider),
    /// Pressed inside a pane: drags and the release go to it, even outside its area.
    Pane(PaneId),
}

#[derive(Debug)]
pub struct App {
    pub state: AppState,
    pub panes: Panes,
    theme: Theme,
    glyphs: Glyphs,
    layout_file: PathBuf,
    /// Screen geometry from the last frame, for mouse hit-testing.
    layout: FrameLayout,
    tx: mpsc::UnboundedSender<Action>,
    rx: mpsc::UnboundedReceiver<Action>,
    msg_tx: mpsc::UnboundedSender<AppMsg>,
    msg_rx: mpsc::UnboundedReceiver<AppMsg>,
    /// When to clear the current status message, and which message it is.
    status_deadline: Option<(Instant, u64)>,

    pub index: Arc<FileIndex>,
    indexed: bool,
    scans: Scans,
    _watcher: Option<Watcher>,
    pub docs: DocStore,
    /// Documents with a save in flight (their own write must not look like a conflict).
    saving: HashSet<DocId>,
    syntax: Option<SyntaxWorker>,
    finder: Option<Finder>,
    /// The Find in Files popup and its running search.
    find: Option<hefest_ui::FindPopup>,
    find_cancel: Option<Arc<AtomicBool>>,
    /// Back / forward history and the definition lookup in flight.
    nav: nav::Nav,
    /// Where the next opened document puts the cursor: (path, line, column).
    pending_col: Option<(PathBuf, usize, usize)>,
    /// Per search pane: generation and cancel flag of the running search.
    searches: HashMap<PaneId, (u64, Arc<AtomicBool>)>,
    search_generation: u64,
    quit_armed: Option<Instant>,
    drag: Option<MouseDrag>,
    /// Last left press: when, where, and how many clicks in a row.
    last_click: Option<(Instant, u16, u16, u8)>,
    git: GitService,
    clipboard: SharedClipboard,
    /// Where the recent-workspaces list is kept (none in tests).
    recent_file: Option<PathBuf>,
    /// Where the answers about folders are kept (none in tests).
    trust_file: Option<PathBuf>,
    /// Whether the open folder may run programs of its own; none: not answered.
    pub(super) trusted: Option<bool>,
    /// It was asked about since it was opened.
    trust_asked: bool,
    trees: trees::TreesState,
    /// The session database and the current session.
    sessions: session::Sessions,
    /// Agent panes' event files and what they report.
    agents: agent::Agents,
    /// The project's notes, and what is being worked on.
    brain: brain::BrainState,
    /// Shells found on this machine (looked up when the first terminal opens).
    shells: Option<Vec<hefest_sys::shells::ShellProfile>>,
    /// Language servers for the open files.
    lsp: lsp::Lsp,
    /// The pointer lies still on an editor: when that counts as resting there, and where.
    rest: Option<(Instant, PaneId, u16, u16)>,
    /// The program run last (the first choice next time), and a task that waits for files
    /// to be saved.
    last_run: Option<String>,
    /// When the terminals started.
    terminals_since: std::collections::HashMap<PaneId, Instant>,
    waiting_task: Option<hefest_core::model::task::Task>,
}

impl App {
    pub fn new(state: AppState, theme: Theme, glyphs: Glyphs, layout_file: PathBuf) -> Self {
        let mut panes = Panes::from_state(&state);
        let (tx, rx) = mpsc::unbounded_channel();
        let (msg_tx, msg_rx) = mpsc::unbounded_channel();
        let parsed_tx = msg_tx.clone();
        let syntax = SyntaxWorker::spawn(move |p| {
            let _ = parsed_tx.send(AppMsg::Parsed(p));
        })
        .map_err(|e| tracing::warn!("syntax highlighting disabled: {e}"))
        .ok();
        let clipboard = SharedClipboard::new(Box::new(SystemClipboard::new()));
        panes.set_clipboard(clipboard.clone());
        let cwd = std::env::current_dir().unwrap_or_default();
        let mut app = Self {
            state,
            panes,
            theme,
            glyphs,
            layout_file,
            layout: FrameLayout::default(),
            tx,
            rx,
            msg_tx,
            msg_rx,
            status_deadline: None,
            index: Arc::new(FileIndex::empty(cwd)),
            indexed: false,
            scans: Scans::default(),
            _watcher: None,
            docs: DocStore::default(),
            saving: HashSet::new(),
            syntax,
            finder: None,
            find: None,
            find_cancel: None,
            nav: nav::Nav::default(),
            pending_col: None,
            searches: HashMap::new(),
            search_generation: 0,
            quit_armed: None,
            drag: None,
            last_click: None,
            git: GitService::default(),
            clipboard,
            recent_file: None,
            trust_file: None,
            trusted: None,
            trust_asked: false,
            trees: trees::TreesState::default(),
            shells: None,
            lsp: lsp::Lsp::default(),
            rest: None,
            last_run: None,
            terminals_since: Default::default(),
            waiting_task: None,
            sessions: session::Sessions::default(),
            agents: agent::Agents::default(),
            brain: brain::BrainState::default(),
        };
        app.track_status();
        app
    }

    /// Starts indexing and watching `root` in the background.
    pub fn open_workspace(&mut self, root: PathBuf) {
        self.index = Arc::new(FileIndex::empty(root.clone()));
        self.indexed = false;
        self.scans = Scans::default();
        self.trust_asked = false;
        if let Some(file) = &self.trust_file {
            self.trusted = hefest_sys::trust::answer(file, &root);
        }
        self.brain.brain = None;
        self.load_brain();
        self.discover_repo(root.clone());
        self.refresh_folder();
        let scan = |root: &std::path::Path, tx: &mpsc::UnboundedSender<AppMsg>| {
            let started = Instant::now();
            let index = hefest_fs::scan(root);
            tracing::info!(
                files = index.len(),
                ms = started.elapsed().as_millis() as u64,
                "indexed workspace"
            );
            let _ = tx.send(AppMsg::Indexed(index));
        };
        // Scan at once: starting a watcher can take a second or more (macOS FSEvents under
        // load), and search, the file tree and the finder wait for the index.
        let (tx, scan_root) = (self.msg_tx.clone(), root.clone());
        self.scans.begin();
        tokio::task::spawn_blocking(move || scan(&scan_root, &tx));
        // Then watch, and scan again once watching, so nothing that changed in between is
        // missed (the app replaces the first index with the second).
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let watch_tx = tx.clone();
            let watcher = Watcher::start(&root, move |batch| {
                let _ = watch_tx.send(AppMsg::Fs(batch));
            })
            .map_err(|e| e.to_string());
            let watching = watcher.is_ok();
            let _ = tx.send(AppMsg::WatcherStarted(root.clone(), watcher));
            if watching {
                scan(&root, &tx);
            }
        });
    }

    /// Lets "Hefest: update" run `command`, and (with `check`) looks for a newer release in
    /// the background, keeping the answer in `file`.
    pub fn set_updates(&mut self, command: Option<String>, check: Option<PathBuf>) {
        self.state.update_command = command;
        if let Some(file) = check {
            let tx = self.msg_tx.clone();
            tokio::task::spawn_blocking(move || {
                let current = crate::update::CURRENT;
                let new = hefest_update::newer_release(&file, current, Duration::ZERO);
                if let Some(version) = new {
                    let _ = tx.send(AppMsg::NewRelease(version));
                }
            });
        }
    }

    /// Keeps the answers about folders in `path`. Before a folder is opened.
    pub fn set_trust_file(&mut self, path: PathBuf) {
        self.trust_file = Some(path);
    }

    /// Asks whether the open folder may run programs of its own.
    fn ask_trust(&mut self) {
        self.trust_asked = true;
        let choice = |title: &str, detail: &str, yes| Choice {
            title: title.into(),
            detail: detail.into(),
            action: Action::Trust(yes),
        };
        // First the one that a key pressed by accident may take.
        let items = vec![
            choice(
                "Do not trust",
                "only what never runs the folder's code",
                false,
            ),
            choice(
                "Trust",
                "may run its tools, settings and build scripts",
                true,
            ),
        ];
        let title = "Do you trust the authors of this folder?";
        let mut choose = Choose::new(title, items).careful();
        choose.about = [
            "Checking its code, and git, run tools, settings and scripts that",
            "came with this folder. They could do anything you can.",
            "",
        ]
        .map(String::from)
        .to_vec();
        self.dispatch(Action::Choose(choose));
    }

    fn set_trust(&mut self, yes: bool) {
        self.trusted = Some(yes);
        let kept = self.trust_file.as_ref().map_or(Ok(()), |file| {
            hefest_sys::trust::keep(file, self.index.root(), yes)
        });
        // Everything starts anew, or ends.
        self.lsp.reset();
        self.discover_repo(self.index.root().to_path_buf());
        match kept {
            Err(e) => {
                self.set_status(format!("Only until Hefest ends: {e}"), StatusLevel::Warn);
            }
            Ok(()) if yes => self.set_status("This folder is trusted", StatusLevel::Info),
            Ok(()) => self.set_status(
                "This folder's tools stay off. \"Folder: trust it\" in the palette turns them on",
                StatusLevel::Info,
            ),
        }
    }

    /// Asks once, when something waits for the answer and nothing else is on top.
    pub(super) fn ask_trust_if_needed(&mut self) {
        let waits = self.lsp.held && self.trusted.is_none() && !self.trust_asked;
        if waits && self.state.mode == hefest_core::Mode::Normal {
            self.ask_trust();
        }
    }

    /// Keeps source that only a language server has, such as .NET's own, in this folder.
    pub fn set_sources_dir(&mut self, dir: PathBuf) {
        self.lsp.sources = Some(dir);
    }

    /// Reads the recent-workspaces list from `path` (in the background) and keeps it there.
    pub fn set_recent_file(&mut self, path: PathBuf) {
        self.recent_file = Some(path.clone());
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let list: Vec<PathBuf> = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            let _ = tx.send(AppMsg::Recent(list));
        });
    }

    /// Puts `path` first in the recent list and saves the list.
    pub fn remember_workspace(&mut self, path: PathBuf) {
        let mut recent = self.state.recent.clone();
        recent.retain(|p| *p != path);
        recent.insert(0, path);
        recent.truncate(RECENT_MAX);
        self.dispatch(Action::SetRecent(recent.clone()));
        let Some(file) = self.recent_file.clone() else {
            return;
        };
        tokio::task::spawn_blocking(move || {
            let write = || -> anyhow::Result<()> {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&file, serde_json::to_vec_pretty(&recent)?)?;
                Ok(())
            };
            if let Err(e) = write() {
                tracing::warn!("saving recent workspaces: {e:#}");
            }
        });
    }

    /// Switches to another folder, unless documents have unsaved changes.
    fn switch_workspace(&mut self, path: PathBuf) {
        let dirty = self.docs.dirty();
        if !dirty.is_empty() {
            self.set_status(
                format!("Save or close {} first: it has unsaved changes", dirty[0]),
                StatusLevel::Warn,
            );
            return;
        }
        self.save_session_now();
        self.reset_workspace(path.clone());
        self.remember_workspace(path.clone());
        if !self.resume_session(&path) {
            self.open_setup(&path);
        }
    }

    /// Closes everything and opens `path` (no checks).
    fn reset_workspace(&mut self, path: PathBuf) {
        for (_, (_, cancel)) in self.searches.drain() {
            cancel.store(true, Ordering::Relaxed);
        }
        self._watcher = None;
        self.finder = None;
        self.lsp.reset();
        self.last_run = None;
        self.waiting_task = None;
        self.dispatch(Action::WorkspaceOpened);
        self.open_workspace(path);
    }

    pub fn dispatch(&mut self, action: Action) {
        let fx = update(&mut self.state, action);
        self.run_effects(fx);
        self.after_update();
    }

    /// Housekeeping after anything that may have edited documents or closed panes.
    fn after_update(&mut self) {
        if let Some(worker) = &self.syntax {
            for doc in self.docs.all() {
                if let Some(job) = doc.borrow_mut().syntax_job() {
                    worker.submit(job);
                }
            }
        }
        self.docs.gc(self.syntax.as_ref());
        self.track_open_files();
        self.update_marks();
        self.sync_lsp();
        self.grant_wishes(self.state.focused());
        self.track_status();
    }

    fn set_status(&mut self, text: impl Into<String>, level: StatusLevel) {
        self.state.set_status(text, level);
        self.track_status();
    }
}

fn status(text: String, level: StatusLevel) -> Action {
    Action::SetStatus { text, level }
}

pub use run::{LoopOptions, run_loop};
use session::{load_layout, save_layout};
