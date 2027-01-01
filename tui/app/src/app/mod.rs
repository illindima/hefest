//! The event loop and effect executor: the only place where state, pane objects, the
//! terminal and background tasks meet.

pub use preview::PreviewReply;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hefest_core::model::each::Each;
use hefest_core::model::files::{FileIndex, Places};
use hefest_core::{Divider, PaneId};
use hefest_editor::{DocId, SyntaxWorker};
use hefest_fs::{Scans, Watcher};
use hefest_sys::trust::Trusts;
use hefest_tui_state::{Action, AppState, Choice, Choose, StatusLevel, update};
use hefest_tui_view::{Finder, FrameLayout, Glyphs, Panes, SharedClipboard, Theme};
use tokio::sync::mpsc;

use crate::services::{AppMsg, DocStore, SystemClipboard};

pub(crate) mod agent;
mod assist;
mod awake;
pub(crate) mod brain;
mod control;
mod effects;
mod events;
mod files;
mod find;
pub(crate) mod git;
mod input;
pub(crate) mod lsp;
pub(crate) mod nav;
mod offer;
mod preview;
mod run;
pub(crate) mod session;
mod tasks;
mod term;
#[cfg(test)]
mod tests;
mod theme;
pub mod tickets;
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
    find: Option<hefest_tui_view::FindPopup>,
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
    git: Each<GitService>,
    /// The file last in front, and the last one whose repository was turned to.
    front: Option<PathBuf>,
    followed: Option<PathBuf>,
    /// The file each file tree was told to go to.
    tree_files: HashMap<PaneId, PathBuf>,
    clipboard: SharedClipboard,
    /// Where the recent-workspaces list is kept (none in tests).
    recent_file: Option<PathBuf>,
    offers_file: Option<PathBuf>,
    /// Where the answers about folders are kept (none in tests).
    trust_file: Option<PathBuf>,
    /// Whether the open folders may run programs of their own.
    pub(super) trusts: Trusts,
    /// What tests say about folders before they are open.
    #[cfg(test)]
    trust_new: Option<bool>,
    /// Those that were asked about since they were opened.
    trust_asked: HashSet<PathBuf>,
    /// Where it is kept which folders are open together (none in tests).
    workplaces_file: Option<PathBuf>,
    /// The settings, for what is changed here (none in tests).
    config_file: Option<PathBuf>,
    awake: hefest_sys::awake::Keeper,
    trees: trees::TreesState,
    tickets: tickets::TicketsState,
    previews: preview::Previews,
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
            git: Each::default(),
            front: None,
            followed: None,
            tree_files: HashMap::new(),
            clipboard,
            recent_file: None,
            offers_file: None,
            trust_file: None,
            trusts: Trusts::default(),
            #[cfg(test)]
            trust_new: None,
            trust_asked: HashSet::new(),
            workplaces_file: None,
            config_file: None,
            awake: awake::keeper(),
            trees: trees::TreesState::default(),
            tickets: tickets::TicketsState::default(),
            previews: Default::default(),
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

    /// Starts indexing and watching `root`, and the folders that were open with it, in the
    /// background.
    pub fn open_workspace(&mut self, root: PathBuf) {
        let file = self.workplaces_file.as_ref();
        let others = file.map(|f| hefest_sys::workplaces::others(f, &root));
        let places = Places::new(root, others.unwrap_or_default());
        self.trust_asked.clear();
        (self.front, self.followed) = (None, None);
        let folders = || places.all().iter().map(|p| p.path.as_path());
        self.trusts = Trusts::of(self.trust_file.clone(), folders());
        #[cfg(test)]
        if let Some(yes) = self.trust_new.filter(|_| self.trust_file.is_none()) {
            folders().for_each(|f| self.trusts.say(f, yes).unwrap());
        }
        self.brain.brain = None;
        self.index_places(places);
        self.discover_repos();
    }

    /// The open folders, the main one first.
    pub(super) fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        self.index.places().all().iter().map(|p| &p.path)
    }

    /// The folder the file in front is in, else the main one.
    pub(super) fn folder_here(&self) -> PathBuf {
        let places = self.index.places();
        let place = self.front.as_ref().and_then(|p| places.of(p));
        place.map_or(places.main(), |p| &p.path).to_path_buf()
    }

    /// Reads and watches these folders from now on.
    fn index_places(&mut self, places: Places) {
        self.index = Arc::new(FileIndex::of(places.clone()));
        self.indexed = false;
        self.scans = Scans::default();
        self.load_brain();
        self.refresh_folder();
        let scan = |places: &Places, tx: &mpsc::UnboundedSender<AppMsg>| {
            let started = Instant::now();
            let index = hefest_fs::scan(places);
            tracing::info!(
                files = index.len(),
                ms = started.elapsed().as_millis() as u64,
                "indexed workspace"
            );
            let _ = tx.send(AppMsg::Indexed(index));
        };
        // Scan at once: starting a watcher can take a while (on macOS when many files lie beside
        // this program), and search, the file tree and the finder wait for the index.
        let (tx, to_scan) = (self.msg_tx.clone(), places.clone());
        self.scans.begin();
        tokio::task::spawn_blocking(move || scan(&to_scan, &tx));
        // Then watch, and scan again once watching, so nothing that changed in between is
        // missed (the app replaces the first index with the second).
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let watch_tx = tx.clone();
            let watcher = Watcher::start(&places, move |batch| {
                let _ = watch_tx.send(AppMsg::Fs(batch));
            })
            .map_err(|e| e.to_string());
            let watching = watcher.is_ok();
            let _ = tx.send(AppMsg::WatcherStarted(places.clone(), watcher));
            if watching {
                scan(&places, &tx);
            }
        });
    }

    /// Opens another folder with those that are open.
    pub fn add_folder(&mut self, path: PathBuf) {
        let path = dunce::canonicalize(&path).unwrap_or(path);
        let before = self.index.places().clone();
        if let Some(place) = before.of(&path) {
            let said = match place.path == path {
                true => format!("{} is open already", place.name),
                false => format!("That is in {}, which is open", place.name),
            };
            return self.set_status(said, StatusLevel::Info);
        }
        if before.all().iter().any(|p| p.path.starts_with(&path)) {
            let said = "That folder has an open one inside: open it by itself instead";
            return self.set_status(said, StatusLevel::Warn);
        }
        let others = before.all()[1..].iter().map(|p| p.path.clone());
        let others: Vec<PathBuf> = others.chain([path.clone()]).collect();
        let known = self.trust_file.as_ref();
        if let Some(yes) = known.and_then(|f| hefest_sys::trust::answer(f, &path)) {
            // It was said before, and is kept already.
            let _ = self.trusts.say(&path, yes);
        }
        #[cfg(test)]
        if let Some(yes) = self.trust_new.filter(|_| self.trust_file.is_none()) {
            self.trusts.say(&path, yes).unwrap();
        }
        self.set_places(Places::new(before.main().to_path_buf(), others));
        self.discover_repo_of(&path);
        let title = self.index.places().title();
        self.set_status(format!("Open together: {title}"), StatusLevel::Info);
        if self.trusts.answer(&path).is_none() && self.trust_file.is_some() {
            self.ask_trust(path);
        }
    }

    /// Takes a folder out of the workplace; nothing happens to its files. Asks which one if
    /// that is not said.
    pub(super) fn remove_folder(&mut self, path: Option<PathBuf>) {
        let places = self.index.places().clone();
        let Some(path) = path else {
            let added = places.all()[1..].iter().map(|p| Choice {
                title: p.name.clone(),
                detail: p.path.display().to_string(),
                action: Action::RemoveFolder(Some(p.path.clone())),
            });
            let added: Vec<Choice> = added.collect();
            if added.is_empty() {
                let said = "Only one folder is open. \"Workplace: add a folder\" adds another";
                return self.set_status(said, StatusLevel::Info);
            }
            let choose = Choose::new("Take which folder out? Its files stay", added);
            return self.dispatch(Action::Choose(choose));
        };
        let dirty = self.docs.all().find_map(|d| {
            let d = d.borrow();
            let inside = d.path.as_ref().is_some_and(|p| p.starts_with(&path));
            (d.is_dirty() && inside).then(|| d.display_name())
        });
        if let Some(name) = dirty {
            let said = format!("Save or close {name} first: it has unsaved changes");
            return self.set_status(said, StatusLevel::Warn);
        }
        let others = places.all()[1..].iter().map(|p| p.path.clone());
        let others: Vec<PathBuf> = others.filter(|p| *p != path).collect();
        if others.len() + 1 == places.all().len() {
            return;
        }
        self.forget_repo_of(&path);
        self.set_places(Places::new(places.main().to_path_buf(), others));
        let title = self.index.places().title();
        self.set_status(format!("Open now: {title}"), StatusLevel::Info);
    }

    fn set_places(&mut self, places: Places) {
        if let Some(file) = &self.workplaces_file {
            let others = places.all()[1..].iter().map(|p| p.path.clone());
            let others: Vec<PathBuf> = others.collect();
            if let Err(e) = hefest_sys::workplaces::keep(file, places.main(), &others) {
                let said = format!("Only until Hefest ends: {e}");
                self.set_status(said, StatusLevel::Warn);
            }
        }
        for (_, (_, cancel)) in self.searches.drain() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.finder = None;
        self._watcher = None;
        self.index_places(places);
    }

    /// Keeps which folders are open together in `path`.
    pub fn set_workplaces_file(&mut self, path: PathBuf) {
        self.workplaces_file = Some(path);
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

    /// Asks whether one of the open folders may run programs of its own.
    fn ask_trust(&mut self, folder: PathBuf) {
        self.trust_asked.insert(folder.clone());
        let choice = |title: &str, detail: &str, yes| Choice {
            title: title.into(),
            detail: detail.into(),
            action: Action::Trust(folder.clone(), yes),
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
        let place = self.index.places().of(&folder);
        let title = match place.filter(|_| self.index.places().many()) {
            Some(place) => format!("Do you trust the authors of {}?", place.name),
            None => "Do you trust the authors of this folder?".to_string(),
        };
        let mut choose = Choose::new(&title, items).careful();
        choose.about = [
            "Checking its code, and git, run tools, settings and scripts that",
            "came with this folder. They could do anything you can.",
            "",
        ]
        .map(String::from)
        .to_vec();
        self.dispatch(Action::Choose(choose));
    }

    fn set_trust(&mut self, folder: &Path, yes: bool) {
        let kept = self.trusts.say(folder, yes);
        // Everything starts anew, or ends.
        self.lsp.reset();
        self.discover_repo_of(folder);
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
        let mut held = self.lsp.held.iter();
        let open = |f: &&PathBuf| self.trusts.answer(f).is_none() && !self.trust_asked.contains(*f);
        if let Some(folder) = held.find(open).cloned()
            && self.state.mode == hefest_tui_state::Mode::Normal
        {
            self.ask_trust(folder);
        }
    }

    /// Keeps source that only a language server has, such as .NET's own, in this folder.
    pub fn set_sources_dir(&mut self, dir: PathBuf) {
        self.lsp.sources = Some(dir);
    }

    /// Keeps what the user does not want to be offered again in this file.
    pub fn set_offers_file(&mut self, file: PathBuf) {
        self.offers_file = Some(file);
    }

    /// Keeps the build settings Hefest gets for projects in this folder.
    pub fn set_made_dir(&mut self, dir: PathBuf) {
        self.lsp.made = Some(dir);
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
        self.follow_repo();
        self.follow_file();
        self.update_marks();
        self.sync_lsp();
        self.grant_wishes(self.state.focused());
        self.stay_awake();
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
