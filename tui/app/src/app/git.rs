//! The git service: finds the repositories of the open folders, keeps their status fresh, runs
//! git work off the UI thread and routes results to panes. Each repository has a service of its
//! own; one of them is shown, and answers go back to the one that asked (`Each`).
//!
//! - Index and work-tree writes run one at a time on a dedicated thread (git takes a lock
//!   on the index; queuing keeps quick key presses in order).
//! - Status refreshes coalesce: while one runs, further requests set a flag and a single
//!   follow-up runs when it finishes.
//! - Network operations (fetch, pull, push, clone) run separately with progress in the
//!   status bar, one at a time.

use hefest_sys::files::expand_home;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hefest_core::model::assist::Part;
use hefest_core::model::git::{
    Blame, BlameLine, Branch, Change, Commit, CommitInfo, LineCounts, Side, Stash, Status, Worktree,
};
use hefest_core::{DiffTarget, GitSummary, PaneId, PaneKind};
use hefest_editor::merge::InMerge;
use hefest_editor::review::ReviewFile;
use hefest_git::{Counts, Due, Looks, Next, Repo, Version, Went, Writer};
use hefest_tui_state::{Action, GitCommand, PaneCommand, PromptKind, StatusLevel};
use hefest_tui_view::{DiffContent, GitInfo, GitRequest, LineMarks, PaneMsg, RepoTab};
use tokio::sync::mpsc::UnboundedSender;

use super::App;
use crate::services::AppMsg;

/// Files larger than this get no gutter marks.
const MARKS_MAX_BYTES: usize = 4 * 1024 * 1024;
const LOG_PAGE: usize = hefest_tui_view::panes::LOG_PAGE;

/// Branches, stashes and worktrees.
type Refs = (Vec<Branch>, Vec<Stash>, Vec<Worktree>);

/// Results of git work, delivered to the UI thread.
#[derive(Debug)]
pub enum GitReply {
    Repo(Option<Arc<Repo>>),
    /// With the time it took.
    MergeMessage {
        pane: PaneId,
        message: String,
    },
    Status(Result<Status, String>, Duration, Option<Counts>),
    /// It has rested since the last look.
    Rested,
    /// An operation finished: `ok` is shown as a status message.
    Done {
        result: Result<Option<String>, String>,
    },
    Committed(Result<CommitInfo, String>),
    Refs {
        pane: PaneId,
        result: Result<Refs, String>,
    },
    Log {
        pane: PaneId,
        skip: usize,
        result: Result<Vec<Commit>, String>,
    },
    HeadMessage {
        pane: PaneId,
        result: Result<Option<String>, String>,
    },
    /// What an agent is to describe in a commit message (`None`: nothing changed).
    ToDescribe {
        writer: Writer,
        cancel: Arc<AtomicBool>,
        pane: PaneId,
        result: Result<Option<String>, String>,
    },
    Written {
        cancel: Arc<AtomicBool>,
        pane: PaneId,
        result: Result<String, String>,
    },
    Blame {
        pane: PaneId,
        path: PathBuf,
        result: Result<Blame, String>,
    },
    Diff {
        pane: PaneId,
        content: DiffContent,
    },
    /// The text gutter marks compare against (`None`: the file is ignored or outside).
    Base {
        path: PathBuf,
        base: Option<Arc<String>>,
    },
    /// Who wrote the lines of a file, for the note beside the cursor's; `None`: nothing new.
    Who {
        path: PathBuf,
        blame: Option<Blame>,
    },
    Story {
        pane: PaneId,
        at: usize,
        said: Vec<Part>,
    },
    Marks {
        path: PathBuf,
        version: u64,
        marks: LineMarks,
        blame: Option<Arc<Vec<BlameLine>>>,
        news: u32,
    },
    /// Latest progress line of a network operation.
    Progress(String),
    NetworkDone {
        what: &'static str,
        result: Result<String, String>,
    },
    Cloned(Result<PathBuf, String>),
}

type Job = Box<dyn FnOnce() + Send>;

/// Runs jobs one at a time on its own thread.
#[derive(Debug)]
pub struct Worker {
    tx: std::sync::mpsc::Sender<Job>,
}

impl Worker {
    fn spawn() -> Option<Self> {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("hefest-git".into())
            .spawn(move || {
                for job in rx {
                    job();
                }
            })
            .map_err(|e| tracing::warn!("git worker: {e}"))
            .ok()?;
        Some(Self { tx })
    }
}

/// Gutter-mark bookkeeping for one open file.
#[derive(Debug, Default)]
struct MarkState {
    base: Option<Arc<String>>,
    in_flight: bool,
    /// Git is being asked who wrote the lines.
    asking: bool,
    /// Goes up with every new base or blame: marks made from older ones are not the last.
    news: u32,
    /// Document version the current marks were computed for.
    done: Option<u64>,
    /// Who wrote the committed lines, once someone asked.
    blame: Option<Arc<Blame>>,
}

#[derive(Debug, Default)]
pub struct GitService {
    /// The open folder it was looked for in.
    folder: PathBuf,
    pub repo: Option<Arc<Repo>>,
    /// Discovery finished (so `repo == None` means "not a repository").
    pub discovered: bool,
    worker: Option<Worker>,
    status: Option<Arc<Status>>,
    looks: Looks,
    counts: Arc<Counts>,
    lines: Arc<LineCounts>,
    /// A network operation is running, and its latest progress line.
    network: bool,
    busy: Option<String>,
    /// Stops the agent that is writing a commit message.
    writing: Option<Arc<AtomicBool>>,
    diff_targets: HashMap<PaneId, DiffTarget>,
    marks: HashMap<PathBuf, MarkState>,
}

impl GitService {
    /// Why there is no repository to do something in.
    fn absent(&self) -> &'static str {
        match self.discovered {
            true => "Not a git repository",
            false => "Still opening the repository. Try again in a moment",
        }
    }

    /// What the diff panes show.
    pub fn diffs(&self) -> Vec<(PaneId, DiffTarget)> {
        let all = self.diff_targets.iter();
        all.map(|(id, t)| (*id, t.clone())).collect()
    }

    #[cfg(test)]
    pub fn blamed(&self, path: &Path) -> bool {
        self.marks.get(path).is_some_and(|m| m.blame.is_some())
    }

    /// The files that are changed, as the repository calls them.
    pub fn changed(&self) -> Vec<String> {
        let all = self.status.iter().flat_map(|s| &s.entries);
        all.map(|e| e.path.clone()).collect()
    }

    fn named(folder: PathBuf) -> Self {
        Self {
            folder,
            ..Self::default()
        }
    }

    fn has(&self, path: &Path) -> bool {
        let repo = self.repo.as_ref();
        repo.is_some_and(|r| path.starts_with(r.workdir()))
    }

    /// What the repository is called: as the folder that is open, if that is all of it.
    fn name(&self) -> String {
        let dir = self.repo.as_ref().map_or(&*self.folder, |r| r.workdir());
        let name = dir.file_name().unwrap_or(dir.as_os_str());
        name.to_string_lossy().into_owned()
    }
}

fn send(tx: &UnboundedSender<AppMsg>, id: u64, reply: GitReply) {
    let _ = tx.send(AppMsg::Git(id, reply));
}

/// A commit in words, and what it did to a line.
fn story(repo: &Repo, line: &BlameLine) -> Vec<Part> {
    let who = |date: &str| format!("{}, {}{date}", line.author, line.age(hefest_sys::now()));
    if line.uncommitted {
        return vec![Part::Text(
            "You wrote this line. It is not committed yet.".into(),
        )];
    }
    match repo.story(line) {
        Ok(s) => {
            let one = |(sign, text): &(char, String)| format!("{sign} {text}");
            let change: Vec<String> = s.change.iter().map(one).collect();
            let files = if s.files == 1 { "file" } else { "files" };
            let head = who(&format!(" ({})", s.date));
            let sums = format!(
                "{}: {} {files}, +{} -{}",
                line.short, s.files, s.added, s.removed
            );
            let mut said = vec![Part::Text(format!("{head}\n\n{}\n\n{sums}", s.message))];
            if !change.is_empty() {
                let (lang, text) = ("diff".into(), change.join("\n"));
                said.push(Part::Code { lang, text });
            }
            said
        }
        Err(e) => vec![Part::Text(format!(
            "{}\n\n{}\n\n{e}",
            who(""),
            line.summary
        ))],
    }
}

fn err(e: hefest_git::GitError) -> String {
    e.to_string()
}

pub fn summary(status: &Status) -> GitSummary {
    GitSummary {
        branch: status.head.label(),
        ahead: status.ahead,
        behind: status.behind,
        changes: status
            .entries
            .iter()
            .filter(|e| e.conflict.is_none())
            .count(),
        conflicts: status
            .entries
            .iter()
            .filter(|e| e.conflict.is_some())
            .count(),
        operation: status.operation.map(|o| o.label().to_string()),
        busy: None,
    }
}

impl App {
    fn git_panes(&self, kind: PaneKind) -> Vec<PaneId> {
        self.state
            .panes
            .iter()
            .filter(|(_, k)| **k == kind)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Looks for the repositories of all open folders, anew.
    pub(super) fn discover_repos(&mut self) {
        for (_, git) in self.git.iter_mut() {
            if let Some(cancel) = git.writing.take() {
                // A message for the folder before.
                cancel.store(true, Ordering::Relaxed);
            }
        }
        let folders: Vec<PathBuf> = self.folders().cloned().collect();
        for (i, folder) in folders.into_iter().enumerate() {
            let git = GitService::named(folder);
            let id = match i {
                0 => {
                    self.git.restart(git);
                    self.git.id()
                }
                _ => self.git.push(git),
            };
            self.discover_repo(id);
        }
        self.dispatch(Action::SetGitSummary(None));
    }

    /// The same for one folder: it was added, or is trusted now, or not any more.
    pub(super) fn discover_repo_of(&mut self, folder: &Path) {
        let new = GitService::named(folder.to_path_buf());
        let id = match self.git.find(|g| g.folder == folder) {
            // What is asked of it meanwhile must not go to the one from before.
            Some(id) => {
                self.at_repo(id, |app| *app.git = new);
                self.show_git();
                id
            }
            None => self.git.push(new),
        };
        self.discover_repo(id);
    }

    /// Looks for a repository at or above the folder of a service (in the background).
    fn discover_repo(&mut self, id: u64) {
        let Some(folder) = self.git.iter().find(|(i, _)| *i == id) else {
            return;
        };
        let folder = folder.1.folder.clone();
        let (tx, trusted) = (self.msg_tx.clone(), self.trusts.yes(&folder));
        tokio::task::spawn_blocking(move || {
            let repo = match Repo::discover_as(&folder, trusted) {
                Ok(r) => r.map(Arc::new),
                Err(e) => {
                    tracing::warn!("git: {e}");
                    None
                }
            };
            send(&tx, id, GitReply::Repo(repo));
        });
    }

    /// A folder is no longer open: nor is its repository, unless another one is in it.
    pub(super) fn forget_repo_of(&mut self, folder: &Path) {
        let Some(id) = self.git.find(|g| g.folder == folder) else {
            return;
        };
        let dir = |g: &GitService| g.repo.as_ref().map(|r| r.workdir().to_path_buf());
        let dir = self
            .git
            .iter()
            .find(|(i, _)| *i == id)
            .and_then(|g| dir(g.1));
        let is_in = |f: &&PathBuf| *f != folder && dir.as_ref().is_some_and(|d| f.starts_with(d));
        let other = self.folders().find(is_in).cloned();
        if let Some(other) = other {
            self.at_repo(id, |app| app.git.folder = other);
            return;
        }
        if let Some(cancel) = self.git.remove(id).and_then(|g| g.writing) {
            cancel.store(true, Ordering::Relaxed);
        }
        self.show_git();
    }

    /// Does something in one of the repositories, whichever is shown. Nothing if it is gone.
    pub(super) fn at_repo<R>(&mut self, id: u64, work: impl FnOnce(&mut Self) -> R) -> Option<R> {
        let before = self.git.enter(id)?;
        let out = work(self);
        self.git.leave(before);
        Some(out)
    }

    fn at_each_repo(&mut self, mut work: impl FnMut(&mut Self)) {
        for id in self.git.ids() {
            self.at_repo(id, &mut work);
        }
    }

    /// The repository a file is in: the innermost, should they be in each other.
    pub(super) fn repo_of(&self, path: &Path) -> Option<u64> {
        let all = self.git.iter().filter(|(_, g)| g.has(path));
        let depth = |g: &GitService| g.repo.as_ref().map(|r| r.workdir().components().count());
        all.max_by_key(|(_, g)| depth(g)).map(|(id, _)| id)
    }

    #[cfg(test)]
    pub(super) fn repo_id(&self, folder: &Path) -> u64 {
        self.repo_of(folder).unwrap()
    }

    /// The repository of what a diff pane shows.
    fn repo_of_diff(&self, pane: PaneId) -> Option<u64> {
        self.git.find(|g| g.diff_targets.contains_key(&pane))
    }

    /// What a repository is called: with several folders open, as its folder is in the list of
    /// files. Worktrees of several may well be in folders of one name.
    fn repo_name(&self, g: &GitService) -> String {
        let places = self.index.places();
        let place = places.of(&g.folder).filter(|_| places.many());
        place.map_or_else(|| g.name(), |p| p.name.clone())
    }

    /// What the git panes are told about the repository that is worked on.
    pub(super) fn git_info(&self) -> Option<GitInfo> {
        let several = self.git.iter().filter(|(_, g)| g.repo.is_some()).count() > 1;
        let tab = |(id, g): (u64, &GitService)| {
            g.repo.as_ref()?;
            let s = g.status.as_deref().map(summary).unwrap_or_default();
            Some(RepoTab {
                id,
                name: self.repo_name(g),
                branch: s.branch,
                changes: s.changes,
                conflicts: s.conflicts,
                ahead: s.ahead,
                behind: s.behind,
                status: g.status.clone(),
                lines: g.lines.clone(),
            })
        };
        let tabs = self.git.iter().filter(|_| several).filter_map(tab);
        Some(GitInfo {
            repo: self.git.id(),
            repos: Arc::new(tabs.collect()),
            workdir: self.git.repo.as_ref()?.workdir().to_path_buf(),
            status: self.git.status.clone()?,
            lines: self.git.lines.clone(),
        })
    }

    /// The panes and the status bar show the repository that is the shown one now.
    pub(super) fn show_git(&mut self) {
        let shown = self.git.shown_id();
        self.at_repo(shown, |app| {
            app.show_summary();
            let info = app.git_info();
            // Not known yet is not the same as there is none.
            if info.is_none() && (app.git.repo.is_some() || !app.git.discovered) {
                return;
            }
            for kind in [PaneKind::Git, PaneKind::Log] {
                for id in app.git_panes(kind) {
                    app.send_to(id, PaneMsg::GitStatus(info.clone()));
                }
            }
        });
    }

    fn show_summary(&mut self) {
        if !self.git.is_shown() {
            return;
        }
        let mut s = self.git.status.as_deref().map(summary);
        if let Some(s) = &mut s
            && self.git.iter().filter(|(_, g)| g.repo.is_some()).count() > 1
        {
            s.branch = format!("{}: {}", self.repo_name(&self.git), s.branch);
        }
        let busy = self.git.busy.clone();
        if busy.is_some() {
            s.get_or_insert_default().busy = busy;
        }
        if self.state.git != s {
            self.dispatch(Action::SetGitSummary(s));
        }
    }

    fn show_repo(&mut self, id: u64) {
        if self.git.show(id) {
            self.show_git();
        }
    }

    /// The repository of the file in front is shown once that file comes to the front.
    pub(super) fn follow_repo(&mut self) {
        let Some(path) = self.state.paths.get(&self.state.focused()) else {
            return;
        };
        if self.front.as_ref() != Some(path) {
            self.front = Some(path.clone());
        }
        if self.followed.as_ref() == Some(path) {
            return;
        }
        let path = path.clone();
        // It may not be found yet: then it is looked for again.
        if let Some(id) = self.repo_of(&path) {
            self.followed = Some(path);
            self.show_repo(id);
        }
    }

    /// Runs `job` on the git worker. `job` returns the reply to deliver.
    fn on_worker(&mut self, job: impl FnOnce(&Repo) -> GitReply + Send + 'static) {
        let Some(repo) = self.git.repo.clone() else {
            self.set_status(self.git.absent(), StatusLevel::Info);
            return;
        };
        if self.git.worker.is_none() {
            self.git.worker = Worker::spawn();
        }
        let (tx, id) = (self.msg_tx.clone(), self.git.id());
        let job: Job = Box::new(move || send(&tx, id, job(&repo)));
        let sent = self.git.worker.as_ref().map(|w| w.tx.send(job));
        if !matches!(sent, Some(Ok(()))) {
            self.set_status("Git is unavailable (worker stopped)", StatusLevel::Error);
        }
    }

    /// Requests a status refresh; bursts collapse into at most one follow-up run.
    pub(super) fn refresh_git(&mut self) {
        self.at_each_repo(Self::refresh_status);
    }

    fn refresh_status(&mut self) {
        self.git.looks.ask();
        self.look_at_git();
    }

    /// Something in the open folders is not as it was. None: what git itself keeps.
    pub(super) fn git_changed(&mut self, paths: &[Option<PathBuf>]) {
        for path in paths {
            let Some(path) = path else {
                for (_, g) in self.git.iter_mut() {
                    g.looks.changed(Some(Due::GIT.into()));
                }
                continue;
            };
            let Some(id) = self.repo_of(path) else {
                continue;
            };
            self.at_repo(id, |app| {
                // Many at once: then it is all of them.
                if !app.git.looks.all_due() {
                    let rel = app.rel(path);
                    app.git.looks.changed(rel);
                }
            });
        }
        self.at_each_repo(Self::look_at_git);
    }

    /// Anything may have changed, which nobody asked about.
    pub(super) fn git_unsure(&mut self) {
        self.at_each_repo(|app| {
            app.git.looks.changed(None);
            app.look_at_git();
        });
    }

    fn look_at_git(&mut self) {
        if self.git.repo.is_none() {
            return;
        }
        match self.git.looks.next(Instant::now()) {
            Next::Nothing => {}
            Next::Wait(rest) => {
                let (tx, id) = (self.msg_tx.clone(), self.git.id());
                tokio::spawn(async move {
                    tokio::time::sleep(rest).await;
                    send(&tx, id, GitReply::Rested);
                });
            }
            Next::Look(due) => {
                // Only where they are shown: they take longer than all the rest.
                let shown = !self.git_panes(PaneKind::Git).is_empty();
                let counts = shown.then(|| self.git.counts.clone());
                self.on_worker(move |repo| {
                    let start = Instant::now();
                    let status = repo.look(&due).map_err(err);
                    let took = start.elapsed();
                    let counts = status.as_ref().ok().zip(counts);
                    let counts = counts.map(|(s, c)| c.follow(repo, s));
                    GitReply::Status(status, took, counts)
                });
            }
        }
    }

    /// The repo-relative path of an absolute path inside the work tree.
    fn rel(&self, abs: &Path) -> Option<String> {
        self.git.repo.as_ref()?.rel(abs)
    }

    /// What to show of a file's changes, if it has any.
    pub(super) fn change_at(&self, abs: &Path) -> Option<DiffTarget> {
        let path = self.rel(abs)?;
        let status = self.git.status.as_ref()?;
        let changed = status.entries.iter().find(|e| e.path == path)?;
        let staged = changed.unstaged.is_none();
        Some(DiffTarget::File { path, staged })
    }

    /// An answer for one of the repositories, which may be gone by now.
    pub(super) fn on_git(&mut self, id: u64, reply: GitReply) {
        self.at_repo(id, |app| {
            let refused = app.git.repo.as_ref().is_some_and(|r| r.cli().refused());
            let folder = app.git.folder.clone();
            app.take_git(reply);
            if refused && app.state.mode == hefest_tui_state::Mode::Normal {
                app.ask_trust(folder);
            }
        });
    }

    fn take_git(&mut self, reply: GitReply) {
        match reply {
            GitReply::Repo(repo) => {
                let id = self.git.id();
                let same = repo.as_ref().map(|r| r.workdir().to_path_buf());
                let twice = self.git.iter().any(|(i, g)| {
                    let dir = g.repo.as_ref().map(|r| r.workdir());
                    i != id && dir.is_some() && dir == same.as_deref()
                });
                self.git.repo = repo;
                self.git.discovered = true;
                self.git.status = None;
                // Folders without one, or in one that is there already.
                if (twice || self.git.repo.is_none()) && self.git.remove(id).is_some() {
                    self.show_git();
                    return;
                }
                self.remember_repo();
                self.look_at_trees();
                if self.git.repo.is_none() {
                    self.show_git();
                }
                self.refresh_status();
            }
            GitReply::Rested => {
                self.git.looks.woke();
                self.look_at_git();
            }
            GitReply::Status(result, took, counts) => {
                if let Some(counts) = counts {
                    self.git.lines = Arc::new(counts.all());
                    self.git.counts = Arc::new(counts);
                }
                self.git.looks.done(took, Instant::now());
                match result {
                    Ok(status) => {
                        self.git.status = Some(Arc::new(status));
                        self.track_changed_files();
                        // Also when another one is shown: its number is on the tab of this one.
                        self.show_git();
                        self.refresh_file_diffs();
                        self.refresh_bases();
                    }
                    Err(e) => self.set_status(format!("git status: {e}"), StatusLevel::Error),
                }
                self.look_at_git();
            }
            GitReply::Done { result } => {
                self.git_done();
                match result {
                    Ok(Some(msg)) => self.set_status(msg, StatusLevel::Info),
                    Ok(None) => {}
                    Err(e) => self.set_status(e, StatusLevel::Error),
                }
                self.refresh_git();
            }
            GitReply::Committed(result) => {
                match result {
                    Ok(c) => {
                        let repo = self.git.id();
                        for id in self.git_panes(PaneKind::Git) {
                            self.send_to(id, PaneMsg::GitCommitted(repo));
                        }
                        self.set_status(
                            format!("Committed {} {}", c.short, c.summary),
                            StatusLevel::Info,
                        );
                    }
                    Err(e) => {
                        self.git_done();
                        self.set_status(format!("Commit failed: {e}"), StatusLevel::Error);
                    }
                }
                self.refresh_git();
            }
            // Another one is shown by now, for which these would be taken.
            GitReply::Refs { .. } | GitReply::Log { .. } | GitReply::HeadMessage { .. }
                if !self.git.is_shown() => {}
            GitReply::Refs { pane, result } => match result {
                Ok((branches, stashes, worktrees)) => self.send_to(
                    pane,
                    PaneMsg::GitRefs {
                        branches,
                        stashes,
                        worktrees,
                    },
                ),
                Err(e) => self.set_status(e, StatusLevel::Error),
            },
            GitReply::Log { pane, skip, result } => match result {
                Ok(commits) => {
                    let end = commits.len() < LOG_PAGE;
                    self.send_to(pane, PaneMsg::LogPage { skip, commits, end });
                }
                Err(e) => {
                    self.send_to(
                        pane,
                        PaneMsg::LogPage {
                            skip,
                            commits: Vec::new(),
                            end: true,
                        },
                    );
                    self.set_status(format!("git log: {e}"), StatusLevel::Error);
                }
            },
            GitReply::HeadMessage { pane, result } => match result {
                Ok(Some(message)) => self.send_to(
                    pane,
                    PaneMsg::GitCompose {
                        amend: true,
                        message,
                    },
                ),
                Ok(None) => self.set_status("Nothing to amend: no commits yet", StatusLevel::Info),
                Err(e) => self.set_status(e, StatusLevel::Error),
            },
            GitReply::MergeMessage { pane, message } => {
                let amend = false;
                self.send_to(pane, PaneMsg::GitCompose { amend, message });
            }
            GitReply::ToDescribe {
                writer,
                cancel,
                pane,
                result,
            } => match result {
                _ if cancel.load(Ordering::Relaxed) => {}
                Ok(Some(changes)) => {
                    let (tx, id) = (self.msg_tx.clone(), self.git.id());
                    // Its own thread: this takes long, and other git work goes on.
                    std::thread::spawn(move || {
                        let result = writer.write(&changes, &cancel).map_err(err);
                        send(
                            &tx,
                            id,
                            GitReply::Written {
                                cancel,
                                pane,
                                result,
                            },
                        );
                    });
                }
                Ok(None) => self.not_written(pane, "Nothing has changed", StatusLevel::Info),
                Err(e) => self.not_written(pane, &e, StatusLevel::Error),
            },
            GitReply::Written {
                cancel,
                pane,
                result,
            } => match result {
                _ if cancel.load(Ordering::Relaxed) => {}
                Ok(message) => {
                    self.git.writing = None;
                    self.set_status(
                        "The message is written: read it, then commit",
                        StatusLevel::Info,
                    );
                    self.send_to(pane, PaneMsg::GitWritten(self.git.id(), Some(message)));
                }
                Err(e) => self.not_written(pane, &e, StatusLevel::Error),
            },
            GitReply::Blame { pane, path, result } => match result {
                Ok(blame) => {
                    let m = self.git.marks.entry(path).or_default();
                    m.blame = Some(Arc::new(blame));
                    m.done = None;
                    m.news += 1;
                    self.update_marks();
                }
                Err(e) => {
                    self.send_to(pane, PaneMsg::Blame(None));
                    self.set_status(format!("Blame: {e}"), StatusLevel::Warn);
                }
            },
            GitReply::Diff { pane, content } => {
                let workdir = match (&content, &self.git.repo) {
                    (DiffContent::Tree { folder, .. }, _) => Some(folder.clone()),
                    (_, Some(repo)) => Some(repo.workdir().to_path_buf()),
                    _ => None,
                };
                if let Some(workdir) = workdir.filter(|_| self.git.diff_targets.contains_key(&pane))
                {
                    let place = self.git.diff_targets.get(&pane).and_then(|target| {
                        let all = self.git.status.as_ref()?.diffs();
                        Some((all.iter().position(|d| d == target)? + 1, all.len()))
                    });
                    self.send_to(
                        pane,
                        PaneMsg::Diff {
                            workdir,
                            content,
                            place,
                        },
                    );
                }
            }
            GitReply::Who { path, blame } => {
                let m = self.git.marks.entry(path).or_default();
                m.asking = false;
                if let Some(blame) = blame {
                    m.blame = Some(Arc::new(blame));
                    m.done = None;
                    m.news += 1;
                    self.update_marks();
                }
            }
            GitReply::Story { pane, at, said } => self.send_to(pane, PaneMsg::Story { at, said }),
            GitReply::Base { path, base } => {
                let m = self.git.marks.entry(path.clone()).or_default();
                m.base = base;
                m.done = None;
                m.news += 1;
                if m.base.is_none() {
                    self.send_marks(&path, 0, Arc::new(Vec::new()));
                }
                self.update_marks();
            }
            GitReply::Marks {
                path,
                version,
                marks,
                blame,
                news,
            } => {
                if let Some(m) = self.git.marks.get_mut(&path) {
                    m.in_flight = false;
                    // Not if there was news while this was worked out.
                    m.done = (m.news == news).then_some(version);
                }
                self.send_marks(&path, version, marks);
                if blame.is_some() {
                    for pane in self.panes_of(&path) {
                        self.send_to(pane, PaneMsg::Blame(blame.clone()));
                    }
                }
                self.update_marks();
            }
            GitReply::Progress(line) => {
                if self.git.network {
                    self.git.busy = Some(line);
                    self.show_summary();
                }
            }
            GitReply::NetworkDone { what, result } => {
                self.git.network = false;
                self.git.busy = None;
                self.git_done();
                self.show_summary();
                match result {
                    Ok(out) => {
                        let last = out
                            .lines()
                            .rev()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("");
                        let msg = if last.is_empty() {
                            format!("{what}: done")
                        } else {
                            format!("{what}: {}", last.trim())
                        };
                        self.set_status(msg, StatusLevel::Info);
                    }
                    Err(e) => self.set_status(format!("{what} failed: {e}"), StatusLevel::Error),
                }
                self.refresh_git();
            }
            GitReply::Cloned(result) => {
                self.git.network = false;
                self.git.busy = None;
                self.show_summary();
                match result {
                    Ok(dest) => {
                        self.set_status(
                            format!("Cloned into {}", dest.display()),
                            StatusLevel::Info,
                        );
                        self.dispatch(Action::OpenWorkspace(dest));
                    }
                    Err(e) => {
                        self.set_status(format!("Clone failed: {e}"), StatusLevel::Error);
                        self.refresh_git();
                    }
                }
            }
        }
    }

    fn git_done(&mut self) {
        if !self.git.is_shown() {
            return;
        }
        for id in self.git_panes(PaneKind::Git) {
            self.send_to(id, PaneMsg::GitDone);
        }
    }

    // ---- commands ---------------------------------------------------------------------

    /// A git command from the palette, a key binding or a pane.
    /// Has an agent write a commit message for the box in `pane`.
    fn write_message(&mut self, pane: PaneId, amend: bool, note: String) {
        let own = self.agents.host.dir.clone();
        let own = own.unwrap_or_else(std::env::temp_dir);
        let writer = match Writer::find(&self.state.config.agents, &own) {
            Ok(w) if self.git.repo.is_some() => w,
            Ok(_) => return self.not_written(pane, self.git.absent(), StatusLevel::Info),
            Err(e) => return self.not_written(pane, &e, StatusLevel::Error),
        };
        self.set_status(
            format!("{} is writing the message…", writer.name()),
            StatusLevel::Info,
        );
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(old) = self.git.writing.replace(cancel.clone()) {
            old.store(true, Ordering::Relaxed);
        }
        self.on_worker(move |r| GitReply::ToDescribe {
            writer,
            cancel,
            pane,
            result: r.changes_to_describe(amend, &note).map_err(err),
        });
    }

    fn not_written(&mut self, pane: PaneId, why: &str, level: StatusLevel) {
        self.git.writing = None;
        self.set_status(why.to_string(), level);
        self.send_to(pane, PaneMsg::GitWritten(self.git.id(), None));
    }

    pub(super) fn git_command(&mut self, cmd: GitCommand) {
        match cmd {
            GitCommand::Refresh => {
                self.refresh_git();
                for id in self.git_panes(PaneKind::Git) {
                    self.request_refs(id);
                }
            }
            GitCommand::Fetch => self.network("Fetch", |r, c, p| r.fetch(c, p)),
            GitCommand::Pull => self.network("Pull", |r, c, p| r.pull(c, p)),
            GitCommand::Push => self.network("Push", |r, c, p| r.push(c, p)),
            GitCommand::StageAll => self.git_op(|r| r.stage_all().map(|()| None)),
            GitCommand::UnstageAll => self.git_op(|r| r.unstage_all().map(|()| None)),
            GitCommand::Commit => {
                for id in self.git_panes(PaneKind::Git) {
                    self.send_to(
                        id,
                        PaneMsg::GitCompose {
                            amend: false,
                            message: String::new(),
                        },
                    );
                }
            }
            GitCommand::WriteMessage => {
                if let Some(pane) = self.git_panes(PaneKind::Git).first().copied() {
                    self.send_to(pane, PaneMsg::GitWrite);
                }
            }
            GitCommand::Amend => {
                if let Some(pane) = self.git_panes(PaneKind::Git).first().copied() {
                    self.git_request(pane, GitRequest::LoadHeadMessage);
                }
            }
            GitCommand::StashPop => self.git_op(|r| {
                r.stash_pop("stash@{0}")
                    .map(|()| Some("Popped the latest stash".into()))
            }),
            GitCommand::Branches => {
                for id in self.git_panes(PaneKind::Git) {
                    self.send_to(id, PaneMsg::GitShowBranches);
                }
            }
            GitCommand::Blame => {
                let pane = self.state.focused();
                self.run_effects(vec![hefest_tui_state::Effect::PaneCommand {
                    pane,
                    command: PaneCommand::Blame,
                }]);
            }
            GitCommand::NextRepo => {
                let ids = self.git.ids();
                let at = ids.iter().position(|id| *id == self.git.shown_id());
                let next = at.and_then(|i| ids.get((i + 1) % ids.len()).copied());
                match next.filter(|_| ids.len() > 1) {
                    Some(id) => self.show_repo(id),
                    None => self.set_status("Only one repository is open", StatusLevel::Info),
                }
            }
            // The reducer turns these into prompts.
            GitCommand::Stash | GitCommand::Clone => {}
        }
    }

    /// An index/work-tree operation; refreshes status afterwards.
    fn git_op(
        &mut self,
        op: impl FnOnce(&Repo) -> hefest_git::Result<Option<String>> + Send + 'static,
    ) {
        self.on_worker(move |repo| GitReply::Done {
            result: op(repo).map_err(err),
        });
    }

    fn network(
        &mut self,
        what: &'static str,
        op: impl FnOnce(&Repo, &AtomicBool, &mut dyn FnMut(&str)) -> hefest_git::Result<String>
        + Send
        + 'static,
    ) {
        let Some(repo) = self.git.repo.clone() else {
            self.set_status(self.git.absent(), StatusLevel::Info);
            return;
        };
        if self.git.network {
            self.set_status(
                "A fetch, pull or push is already running",
                StatusLevel::Info,
            );
            return;
        }
        self.git.network = true;
        self.git.busy = Some(format!("{what}…"));
        self.show_summary();
        let (tx, id) = (self.msg_tx.clone(), self.git.id());
        tokio::task::spawn_blocking(move || {
            let cancel = AtomicBool::new(false);
            let progress_tx = tx.clone();
            let mut progress = |line: &str| {
                send(
                    &progress_tx,
                    id,
                    GitReply::Progress(format!("{what}: {line}")),
                )
            };
            let result = op(&repo, &cancel, &mut progress).map_err(err);
            send(&tx, id, GitReply::NetworkDone { what, result });
        });
    }

    fn request_refs(&mut self, pane: PaneId) {
        self.on_worker(move |repo| GitReply::Refs {
            pane,
            result: (|| Ok((repo.branches()?, repo.stashes()?, repo.worktrees()?)))().map_err(err),
        });
    }

    /// A request from a git, diff, log or editor pane.
    pub(super) fn git_request(&mut self, pane: PaneId, req: GitRequest) {
        let id = match &req {
            GitRequest::ShowRepo(id) => return self.show_repo(*id),
            // Said below if it is in none.
            GitRequest::Blame(path) | GitRequest::Story { path, .. } => self.repo_of(path),
            _ => self.repo_of_diff(pane),
        };
        let id = id.unwrap_or(self.git.shown_id());
        self.at_repo(id, |app| app.git_request_here(pane, req));
    }

    fn git_request_here(&mut self, pane: PaneId, req: GitRequest) {
        let paths = |v: &[String]| v.to_vec();
        match req {
            GitRequest::Stage(v) => {
                let v = paths(&v);
                self.git_op(move |r| {
                    r.stage(&v.iter().map(String::as_str).collect::<Vec<_>>())
                        .map(|()| None)
                });
            }
            GitRequest::Unstage(v) => {
                self.git_op(move |r| {
                    r.unstage(&v.iter().map(String::as_str).collect::<Vec<_>>())
                        .map(|()| None)
                });
            }
            GitRequest::Discard(v) => {
                let n = v.len();
                self.git_op(move |r| {
                    r.discard(&v.iter().map(String::as_str).collect::<Vec<_>>())
                        .map(|()| Some(format!("Discarded changes to {n} file(s)")))
                });
            }
            GitRequest::StageAll => self.git_command(GitCommand::StageAll),
            GitRequest::UnstageAll => self.git_command(GitCommand::UnstageAll),
            GitRequest::StageLines { path, lines } => {
                self.git_op(move |r| r.stage_lines(&path, &lines).map(|()| None));
            }
            GitRequest::UnstageLines { path, lines } => {
                self.git_op(move |r| r.unstage_lines(&path, &lines).map(|()| None));
            }
            GitRequest::DiscardLines { path, lines } => {
                self.git_op(move |r| {
                    r.discard_lines(&path, &lines)
                        .map(|()| Some("Discarded the selected changes".into()))
                });
            }
            GitRequest::Commit { message, amend } => {
                self.on_worker(move |r| {
                    GitReply::Committed(r.commit(&message, amend).map_err(err))
                });
            }
            GitRequest::WriteMessage { amend, note } => self.write_message(pane, amend, note),
            GitRequest::StopWriting => {
                if let Some(cancel) = self.git.writing.take() {
                    cancel.store(true, Ordering::Relaxed);
                    self.set_status("Stopped writing the message", StatusLevel::Info);
                }
            }
            GitRequest::LoadHeadMessage => {
                self.on_worker(move |r| GitReply::HeadMessage {
                    pane,
                    result: r.head_message().map_err(err),
                });
            }
            GitRequest::LoadMergeMessage => self.on_worker(move |r| GitReply::MergeMessage {
                pane,
                message: r.prepared_message().unwrap_or_default(),
            }),
            GitRequest::Take { path, side } => {
                let file = path.clone();
                self.resolve(pane, path, move |r| r.take(&file, side));
            }
            GitRequest::MarkResolved(path) => {
                let file = path.clone();
                self.resolve(pane, path, move |r| r.mark_resolved(&[&file]));
            }
            GitRequest::Unresolve(path) => {
                self.git_op(move |r| {
                    r.unresolve(&path)
                        .map(|()| Some(format!("{path} is in conflict again")))
                });
                self.show_diff(pane, DiffTarget::Conflicts(String::new()), true);
            }
            GitRequest::GoOn { skip } => {
                let op = self.git.status.as_ref().and_then(|s| s.operation);
                let Some(op) = op.filter(|o| o.has_steps()) else {
                    return;
                };
                self.git_op(move |r| {
                    let went = match skip {
                        true => r.leave_out(op),
                        false => r.go_on(op),
                    };
                    Ok(Some(match went? {
                        Went::Done => format!("The {} is finished", op.name()),
                        Went::On => "The next commit has conflicts, too".into(),
                    }))
                });
            }
            GitRequest::GiveUp => {
                let Some(op) = self.git.status.as_ref().and_then(|s| s.operation) else {
                    return;
                };
                self.git_op(move |r| {
                    r.give_up(op)
                        .map(|()| Some(format!("The {} is stopped", op.name())))
                });
            }
            GitRequest::Switch { name, remote } => {
                self.git_op(move |r| {
                    r.switch(&name, remote)
                        .map(|()| Some(format!("Switched to {name}")))
                });
                self.request_refs(pane);
            }
            GitRequest::DeleteBranch { name, force } => {
                self.git_op(move |r| {
                    r.delete_branch(&name, force)
                        .map(|()| Some(format!("Deleted branch {name}")))
                });
                self.request_refs(pane);
            }
            GitRequest::StashPop(name) => {
                self.git_op(move |r| r.stash_pop(&name).map(|()| Some(format!("Popped {name}"))));
                self.request_refs(pane);
            }
            GitRequest::StashApply(name) => {
                self.git_op(move |r| {
                    r.stash_apply(&name)
                        .map(|()| Some(format!("Applied {name}")))
                });
                self.request_refs(pane);
            }
            GitRequest::StashDrop(name) => {
                self.git_op(move |r| {
                    r.stash_drop(&name)
                        .map(|()| Some(format!("Dropped {name}")))
                });
                self.request_refs(pane);
            }
            GitRequest::LoadRefs => self.request_refs(pane),
            GitRequest::LoadLog { skip, all } => {
                self.on_worker(move |r| GitReply::Log {
                    pane,
                    skip,
                    result: r.log(skip, LOG_PAGE, all).map_err(err),
                });
            }
            GitRequest::Resolve { path, text, done } => {
                let file = path.clone();
                if done {
                    self.resolve(pane, path, move |r| r.resolve(&file, &text));
                } else {
                    self.git_op(move |r| {
                        r.write_file(&file, &text)
                            .map(|()| Some(format!("Saved {file}; conflicts remain")))
                    });
                    // Show the written file again.
                    self.show_diff(pane, DiffTarget::Conflicts(String::new()), true);
                }
            }
            GitRequest::NextDiff { forward } => {
                let next = self.git.diff_targets.get(&pane).and_then(|from| {
                    let status = self.git.status.as_ref()?;
                    status.next_diff(from, forward)
                });
                match next {
                    Some(target) => self.show_diff(pane, target, false),
                    None => {
                        let which = if forward { "last" } else { "first" };
                        self.set_status(format!("This is the {which} change"), StatusLevel::Info);
                    }
                }
            }
            GitRequest::Blame(abs) => match self.rel(&abs) {
                Some(_) if self.is_too_large(&abs) => {
                    self.send_to(pane, PaneMsg::Blame(None));
                    self.set_status("This file is too large for blame", StatusLevel::Info);
                }
                Some(rel) => self.on_worker(move |r| GitReply::Blame {
                    pane,
                    result: r.blame(&rel).map_err(err),
                    path: abs,
                }),
                None => {
                    self.send_to(pane, PaneMsg::Blame(None));
                    self.set_status("This file is not in the git repository", StatusLevel::Info);
                }
            },
            GitRequest::Story { line, at, .. } => {
                let Some(repo) = self.git.repo.clone() else {
                    return;
                };
                let (tx, id) = (self.msg_tx.clone(), self.git.id());
                tokio::task::spawn_blocking(move || {
                    let said = story(&repo, &line);
                    send(&tx, id, GitReply::Story { pane, at, said });
                });
            }
            GitRequest::Command(cmd) => self.git_command(cmd),
            GitRequest::ShowRepo(id) => self.show_repo(id),
        }
    }

    /// Loads a diff for a diff pane. `again` re-shows the pane's current target (a
    /// placeholder `target` is ignored then).
    pub(super) fn show_diff(&mut self, pane: PaneId, target: DiffTarget, again: bool) {
        if again && let Some(id) = self.repo_of_diff(pane).filter(|id| *id != self.git.id()) {
            self.at_repo(id, |app| app.show_diff(pane, target, true));
            return;
        }
        if !again {
            // It may have shown one of another repository.
            self.forget_pane(pane);
        }
        let target = if again {
            match self.git.diff_targets.get(&pane) {
                Some(t) => t.clone(),
                None => return,
            }
        } else {
            self.git.diff_targets.insert(pane, target.clone());
            target
        };
        if let DiffTarget::Tree(folder) = target {
            return self.show_tree_diff(pane, folder);
        }
        self.on_worker(move |r| {
            let content = match target {
                DiffTarget::File { path, staged } => {
                    let side = if staged { Side::Staged } else { Side::Unstaged };
                    match r.diff_file(&path, side, hefest_diff::DEFAULT_CONTEXT) {
                        Ok(v) => DiffContent::File {
                            file: Box::new(ReviewFile::of(v)),
                            side,
                        },
                        Err(e) => DiffContent::Error(format!("{path}: {e}")),
                    }
                }
                DiffTarget::Commit(oid) => match r.show(&oid) {
                    Ok((message, files)) => DiffContent::Commit {
                        oid,
                        message,
                        files: ReviewFile::of_commit(files),
                    },
                    Err(e) => DiffContent::Error(e.to_string()),
                },
                DiffTarget::Tree(_) => DiffContent::Error(String::new()),
                DiffTarget::Conflicts(path) => match r.in_conflict(&path) {
                    Ok(Some(file)) => DiffContent::Conflicts(InMerge::new(file)),
                    Ok(None) => DiffContent::Resolved(path),
                    Err(e) => DiffContent::Error(format!("{path}: {e}")),
                },
            };
            GitReply::Diff { pane, content }
        });
    }

    /// Resolves a file, and goes on to the next one in conflict where it was shown.
    fn resolve(
        &mut self,
        pane: PaneId,
        path: String,
        op: impl FnOnce(&Repo) -> hefest_git::Result<()> + Send + 'static,
    ) {
        let from = DiffTarget::Conflicts(path.clone());
        let status = self.git.status.as_ref();
        let next = status.and_then(|s| s.next_diff(&from, true));
        let next = next.filter(|t| matches!(t, DiffTarget::Conflicts(_)) && *t != from);
        // One is asked first, and what was decided has to be there after that.
        let trusted = self.git.repo.as_ref().is_some_and(|r| r.cli().trusted());
        self.git_op(move |r| op(r).map(|()| Some(format!("Resolved {path}"))));
        if !trusted || self.git.diff_targets.get(&pane) != Some(&from) {
            return;
        }
        match next {
            Some(next) => self.show_diff(pane, next, false),
            None => self.show_diff(pane, from, true),
        }
    }

    /// File diffs follow the status (staging a hunk changes both sides).
    fn refresh_file_diffs(&mut self) {
        let panes: Vec<PaneId> = self
            .git
            .diff_targets
            .iter()
            .filter(|(id, t)| {
                matches!(t, DiffTarget::File { .. } | DiffTarget::Conflicts(_))
                    && self.state.panes.contains_key(id)
            })
            .map(|(id, _)| *id)
            .collect();
        self.git
            .diff_targets
            .retain(|id, _| self.state.panes.contains_key(id));
        for pane in panes {
            self.show_diff(pane, DiffTarget::Conflicts(String::new()), true);
        }
    }

    pub(super) fn forget_pane(&mut self, pane: PaneId) {
        for (_, git) in self.git.iter_mut() {
            git.diff_targets.remove(&pane);
        }
    }

    // ---- gutter marks -----------------------------------------------------------------

    /// Re-reads the index version of every open file (after the status changed).
    fn refresh_bases(&mut self) {
        let Some(status) = self.git.status.clone() else {
            return;
        };
        let paths: Vec<PathBuf> = self
            .docs
            .all()
            .filter_map(|d| d.borrow().path.clone())
            .collect();
        self.git.marks.retain(|p, _| paths.contains(p));
        for path in paths {
            self.load_base(path, &status);
        }
    }

    /// A document was opened: start tracking its changes.
    pub(super) fn track_doc(&mut self, path: PathBuf) {
        if let Some(id) = self.repo_of(&path) {
            self.at_repo(id, |app| app.track_doc_here(path));
        }
    }

    fn track_doc_here(&mut self, path: PathBuf) {
        if self.git.marks.contains_key(&path) {
            if let Some(m) = self.git.marks.get_mut(&path) {
                m.done = None; // a new pane needs the marks too
            }
            self.update_marks();
            return;
        }
        if let Some(status) = self.git.status.clone() {
            self.load_base(path, &status);
        }
    }

    fn load_base(&mut self, path: PathBuf, status: &Status) {
        // Of a repository inside this one, that one knows.
        if self.repo_of(&path) != Some(self.git.id()) {
            return;
        }
        let Some(rel) = self.rel(&path) else { return };
        let untracked = status
            .entries
            .iter()
            .any(|e| e.path == rel && e.unstaged == Some(Change::Untracked));
        self.load_blame(path.clone(), rel.clone(), untracked);
        self.on_worker(move |r| {
            let base = if untracked {
                Some(Arc::new(String::new()))
            } else {
                match r.read(&rel, Version::Index) {
                    Ok(Some(bytes)) if !hefest_diff::is_binary(&bytes) => {
                        String::from_utf8(bytes).ok().map(Arc::new)
                    }
                    _ => None,
                }
            };
            GitReply::Base { path, base }
        });
    }

    /// Asks who wrote the lines, for the note beside the cursor's and for the column. Again
    /// only when there is a new commit. A long history takes git a while: other work with it
    /// does not wait for this.
    fn load_blame(&mut self, path: PathBuf, rel: String, new: bool) {
        let wanted = self.state.config.editor.blame && !new;
        let large = self.is_too_large(&path);
        let Some(repo) = self.git.repo.clone() else {
            return;
        };
        let m = self.git.marks.entry(path.clone()).or_default();
        if large || m.asking || !(wanted || m.blame.is_some()) {
            return;
        }
        m.asking = true;
        let known = m.blame.as_ref().map(|b| b.commit.clone());
        let (tx, id) = (self.msg_tx.clone(), self.git.id());
        tokio::task::spawn_blocking(move || {
            let new = known.is_none_or(|k| k != repo.head_commit());
            let blame = if new { repo.blame(&rel).ok() } else { None };
            send(&tx, id, GitReply::Who { path, blame });
        });
    }

    /// Computes marks for documents that changed since their last marks (one job per
    /// file at a time).
    pub(super) fn update_marks(&mut self) {
        self.at_each_repo(Self::update_marks_here);
    }

    fn update_marks_here(&mut self) {
        let mut jobs = Vec::new();
        for doc in self.docs.all() {
            let d = doc.borrow();
            let Some(path) = d.path.clone() else { continue };
            let Some(m) = self.git.marks.get_mut(&path) else {
                continue;
            };
            let (base, blame) = (m.base.clone(), m.blame.clone());
            if base.is_none() && blame.is_none() {
                continue;
            }
            let version = d.version();
            if m.in_flight || m.done == Some(version) {
                continue;
            }
            let text = d.text();
            if text.len_bytes() > MARKS_MAX_BYTES {
                continue;
            }
            m.in_flight = true;
            jobs.push((path, version, base, blame, m.news, text.to_string()));
        }
        for (path, version, base, blame, news, text) in jobs {
            let (tx, id) = (self.msg_tx.clone(), self.git.id());
            tokio::task::spawn_blocking(move || {
                // Compare without CRs so CRLF files diff cleanly against an LF index.
                let base = base.map(|b| b.replace("\r\n", "\n"));
                let text = text.replace("\r\n", "\n");
                let marks = base.map(|b| hefest_diff::line_marks(&b, &text));
                let marks = Arc::new(marks.unwrap_or_default());
                let blame = blame.map(|b| Arc::new(b.of(&text)));
                send(
                    &tx,
                    id,
                    GitReply::Marks {
                        path,
                        version,
                        marks,
                        blame,
                        news,
                    },
                );
            });
        }
    }

    /// The panes a file is open in.
    fn panes_of(&self, path: &Path) -> Vec<PaneId> {
        let paths = self.state.paths.iter();
        let of = paths.filter(|(_, p)| p.as_path() == path);
        of.map(|(id, _)| *id).collect()
    }

    fn is_too_large(&self, path: &Path) -> bool {
        self.docs.all().any(|d| {
            let d = d.borrow();
            d.path.as_deref() == Some(path) && d.text().len_bytes() > MARKS_MAX_BYTES
        })
    }

    fn send_marks(&mut self, path: &Path, version: u64, marks: LineMarks) {
        for pane in self.panes_of(path) {
            self.send_to(
                pane,
                PaneMsg::Marks {
                    version,
                    marks: marks.clone(),
                },
            );
        }
    }

    // ---- prompts and workspaces -------------------------------------------------------

    pub(super) fn prompt_submit(&mut self, kind: PromptKind, text: String) {
        match kind {
            PromptKind::CloneUrl => {
                let parent = self
                    .git
                    .repo
                    .as_ref()
                    .and_then(|r| r.workdir().parent().map(Path::to_path_buf))
                    .or_else(|| self.index.root().parent().map(Path::to_path_buf))
                    .unwrap_or_default();
                let dest = parent.join(hefest_git::clone_dir_name(&text));
                self.dispatch(Action::OpenPrompt {
                    kind: PromptKind::CloneDest { url: text },
                    text: dest.display().to_string(),
                });
            }
            PromptKind::CloneDest { url } => {
                let to = self.index.root().join(expand_home(&text));
                self.clone_repo(url, to)
            }
            PromptKind::NewBranch => {
                self.git_op(move |r| {
                    r.create_branch(&text)
                        .map(|()| Some(format!("Created and switched to {text}")))
                });
            }
            PromptKind::StashMessage => {
                self.git_op(move |r| {
                    let msg = (!text.is_empty()).then_some(text.as_str());
                    r.stash_push(msg)
                        .map(|()| Some("Stashed all changes".into()))
                });
            }
            kind @ (PromptKind::NewFile
            | PromptKind::MovePath { .. }
            | PromptKind::CopyPath { .. }
            | PromptKind::DeletePath { .. }) => self.file_op(kind, text),
            PromptKind::TerminalShell => self.new_terminal_with(text),
            PromptKind::AgentName => self.new_agent_named(text),
            PromptKind::Tests { folder } => self.set_tests(folder, &text),
            PromptKind::NewTree { root } => self.new_tree(root, text),
            PromptKind::AddRepo => self.add_repo(&text),
            kind @ (PromptKind::NewTicket(_)
            | PromptKind::ConnectTracker
            | PromptKind::TrackerUser(_)
            | PromptKind::TrackerToken(_)) => self.ticket_answer(kind, text),
            kind @ (PromptKind::OpenFolder | PromptKind::AddFolder) => {
                let path = self.index.root().join(expand_home(&text));
                match dunce::canonicalize(&path) {
                    Ok(p) if p.is_dir() => self.dispatch(match kind {
                        PromptKind::AddFolder => Action::AddFolder(p),
                        _ => Action::OpenWorkspace(p),
                    }),
                    Ok(_) => self.set_status(
                        format!("{} is not a folder", path.display()),
                        StatusLevel::Warn,
                    ),
                    Err(e) => {
                        self.set_status(format!("{}: {e}", path.display()), StatusLevel::Warn)
                    }
                }
            }
        }
    }

    fn clone_repo(&mut self, url: String, dest: PathBuf) {
        if dest.exists() {
            self.set_status(
                format!("{} already exists", dest.display()),
                StatusLevel::Warn,
            );
            self.dispatch(Action::OpenPrompt {
                kind: PromptKind::CloneDest { url },
                text: dest.display().to_string(),
            });
            return;
        }
        if self.git.network {
            self.set_status(
                "A fetch, pull or push is already running",
                StatusLevel::Info,
            );
            return;
        }
        self.git.network = true;
        self.git.busy = Some("Cloning…".into());
        self.show_summary();
        let (tx, id) = (self.msg_tx.clone(), self.git.id());
        tokio::task::spawn_blocking(move || {
            let cancel = AtomicBool::new(false);
            let progress_tx = tx.clone();
            let result = hefest_git::clone(&url, &dest, &cancel, |line| {
                send(
                    &progress_tx,
                    id,
                    GitReply::Progress(format!("Clone: {line}")),
                );
            })
            .map(|()| dest)
            .map_err(err);
            send(&tx, id, GitReply::Cloned(result));
        });
    }
}
