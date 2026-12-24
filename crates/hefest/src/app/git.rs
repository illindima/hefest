//! The git service: finds the workspace's repository, keeps its status fresh, runs git
//! work off the UI thread and routes results to panes.
//!
//! - Index and work-tree writes run one at a time on a dedicated thread (git takes a lock
//!   on the index; queuing keeps quick key presses in order).
//! - Status refreshes coalesce: while one runs, further requests set a flag and a single
//!   follow-up runs when it finishes.
//! - Network operations (fetch, pull, push, clone) run separately with progress in the
//!   status bar, one at a time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use hefest_core::model::git::{
    Blame, BlameLine, Branch, Change, Commit, CommitInfo, Side, Stash, Status, Worktree,
};
use hefest_core::{
    Action, DiffTarget, GitCommand, GitSummary, PaneCommand, PaneId, PaneKind, PromptKind,
    StatusLevel,
};
use hefest_editor::review::ReviewFile;
use hefest_git::{Repo, Version, Writer};
use hefest_ui::{DiffContent, GitInfo, GitRequest, LineMarks, PaneMsg};
use tokio::sync::mpsc::UnboundedSender;

use super::App;
use crate::services::AppMsg;

/// Files larger than this get no gutter marks.
const MARKS_MAX_BYTES: usize = 4 * 1024 * 1024;
const LOG_PAGE: usize = hefest_ui::panes::LOG_PAGE;

/// Branches, stashes and worktrees.
type Refs = (Vec<Branch>, Vec<Stash>, Vec<Worktree>);

/// Results of git work, delivered to the UI thread.
#[derive(Debug)]
pub enum GitReply {
    Repo(Option<Arc<Repo>>),
    Status(Result<Status, String>),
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
        /// Who wrote it, when that was asked before and there is a new commit.
        blame: Option<Blame>,
    },
    Marks {
        path: PathBuf,
        version: u64,
        marks: LineMarks,
        blame: Option<Arc<Vec<BlameLine>>>,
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
    /// Document version the current marks were computed for.
    done: Option<u64>,
    /// Who wrote the committed lines, once someone asked.
    blame: Option<Arc<Blame>>,
}

#[derive(Debug, Default)]
pub struct GitService {
    pub repo: Option<Arc<Repo>>,
    /// Discovery finished (so `repo == None` means "not a repository").
    pub discovered: bool,
    worker: Option<Worker>,
    status: Option<Arc<Status>>,
    status_running: bool,
    status_again: bool,
    /// A network operation is running.
    network: bool,
    /// Stops the agent that is writing a commit message.
    writing: Option<Arc<AtomicBool>>,
    diff_targets: HashMap<PaneId, DiffTarget>,
    marks: HashMap<PathBuf, MarkState>,
}

impl GitService {
    /// What the diff panes show.
    pub fn diffs(&self) -> Vec<(PaneId, DiffTarget)> {
        let all = self.diff_targets.iter();
        all.map(|(id, t)| (*id, t.clone())).collect()
    }

    pub fn info(&self) -> Option<GitInfo> {
        Some(GitInfo {
            workdir: self.repo.as_ref()?.workdir().to_path_buf(),
            status: self.status.clone()?,
        })
    }
}

fn send(tx: &UnboundedSender<AppMsg>, reply: GitReply) {
    let _ = tx.send(AppMsg::Git(reply));
}

fn err(e: hefest_git::GitError) -> String {
    e.to_string()
}

/// `~` and `~/x` to the home folder.
pub fn expand_home(text: &str) -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match (text.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            PathBuf::from(home).join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(text),
    }
}

pub fn summary(status: &Status) -> GitSummary {
    GitSummary {
        branch: status.head.label(),
        ahead: status.ahead,
        behind: status.behind,
        changes: status.entries.iter().filter(|e| !e.conflict).count(),
        conflicts: status.entries.iter().filter(|e| e.conflict).count(),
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

    /// Looks for a repository at or above `root` (in the background).
    pub(super) fn discover_repo(&mut self, root: PathBuf) {
        if let Some(cancel) = self.git.writing.take() {
            // A message for the folder before.
            cancel.store(true, Ordering::Relaxed);
            for id in self.git_panes(PaneKind::Git) {
                self.send_to(id, PaneMsg::GitWritten(None));
            }
        }
        self.git = GitService::default();
        self.dispatch(Action::SetGitSummary(None));
        let (tx, trusted) = (self.msg_tx.clone(), self.trusted == Some(true));
        tokio::task::spawn_blocking(move || {
            let repo = match Repo::discover_as(&root, trusted) {
                Ok(r) => r.map(Arc::new),
                Err(e) => {
                    tracing::warn!("git: {e}");
                    None
                }
            };
            send(&tx, GitReply::Repo(repo));
        });
    }

    /// Runs `job` on the git worker. `job` returns the reply to deliver.
    fn on_worker(&mut self, job: impl FnOnce(&Repo) -> GitReply + Send + 'static) {
        let Some(repo) = self.git.repo.clone() else {
            self.set_status("Not a git repository", StatusLevel::Info);
            return;
        };
        if self.git.worker.is_none() {
            self.git.worker = Worker::spawn();
        }
        let tx = self.msg_tx.clone();
        let job: Job = Box::new(move || send(&tx, job(&repo)));
        let sent = self.git.worker.as_ref().map(|w| w.tx.send(job));
        if !matches!(sent, Some(Ok(()))) {
            self.set_status("Git is unavailable (worker stopped)", StatusLevel::Error);
        }
    }

    /// Requests a status refresh; bursts collapse into at most one follow-up run.
    pub(super) fn refresh_git(&mut self) {
        if self.git.repo.is_none() {
            return;
        }
        if self.git.status_running {
            self.git.status_again = true;
            return;
        }
        self.git.status_running = true;
        self.on_worker(|repo| GitReply::Status(repo.status().map_err(err)));
    }

    /// The repo-relative path of an absolute path inside the work tree.
    fn rel(&self, abs: &Path) -> Option<String> {
        self.git.repo.as_ref()?.rel(abs)
    }

    pub(super) fn on_git(&mut self, reply: GitReply) {
        let refused = self.git.repo.as_ref().is_some_and(|r| r.cli().refused());
        self.take_git(reply);
        if refused && self.state.mode == hefest_core::Mode::Normal {
            self.ask_trust();
        }
    }

    fn take_git(&mut self, reply: GitReply) {
        match reply {
            GitReply::Repo(repo) => {
                self.git.repo = repo;
                self.git.discovered = true;
                self.remember_repo();
                self.look_at_trees();
                let none = self.git.repo.is_none();
                if none {
                    for id in self.git_panes(PaneKind::Git) {
                        self.send_to(id, PaneMsg::GitStatus(None));
                    }
                }
                self.refresh_git();
            }
            GitReply::Status(result) => {
                self.git.status_running = false;
                match result {
                    Ok(status) => {
                        let mut s = summary(&status);
                        s.busy = self.state.git.as_ref().and_then(|g| g.busy.clone());
                        self.track_changed_files(
                            status.entries.iter().map(|e| e.path.clone()).collect(),
                        );
                        self.git.status = Some(Arc::new(status));
                        self.dispatch(Action::SetGitSummary(Some(s)));
                        let info = self.git.info();
                        for kind in [PaneKind::Git, PaneKind::Log] {
                            for id in self.git_panes(kind) {
                                self.send_to(id, PaneMsg::GitStatus(info.clone()));
                            }
                        }
                        self.refresh_file_diffs();
                        self.refresh_bases();
                    }
                    Err(e) => self.set_status(format!("git status: {e}"), StatusLevel::Error),
                }
                if std::mem::take(&mut self.git.status_again) {
                    self.refresh_git();
                }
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
                        for id in self.git_panes(PaneKind::Git) {
                            self.send_to(id, PaneMsg::GitCommitted);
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
            GitReply::ToDescribe {
                writer,
                cancel,
                pane,
                result,
            } => match result {
                _ if cancel.load(Ordering::Relaxed) => {}
                Ok(Some(changes)) => {
                    let tx = self.msg_tx.clone();
                    // Its own thread: this takes long, and other git work goes on.
                    std::thread::spawn(move || {
                        let result = writer.write(&changes, &cancel).map_err(err);
                        send(
                            &tx,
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
                    self.send_to(pane, PaneMsg::GitWritten(Some(message)));
                }
                Err(e) => self.not_written(pane, &e, StatusLevel::Error),
            },
            GitReply::Blame { pane, path, result } => match result {
                Ok(blame) => {
                    let m = self.git.marks.entry(path).or_default();
                    m.blame = Some(Arc::new(blame));
                    m.done = None;
                    self.update_marks();
                }
                Err(e) => {
                    self.send_to(pane, PaneMsg::Blame(None));
                    self.set_status(format!("Blame: {e}"), StatusLevel::Warn);
                }
            },
            GitReply::Diff { pane, content } => {
                if let Some(repo) = &self.git.repo {
                    let workdir = match &content {
                        DiffContent::Tree { folder, .. } => folder.clone(),
                        _ => repo.workdir().to_path_buf(),
                    };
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
            GitReply::Base { path, base, blame } => {
                let m = self.git.marks.entry(path.clone()).or_default();
                m.base = base;
                if let Some(blame) = blame {
                    m.blame = Some(Arc::new(blame));
                }
                m.done = None;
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
            } => {
                if let Some(m) = self.git.marks.get_mut(&path) {
                    m.in_flight = false;
                    m.done = Some(version);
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
                if let Some(mut s) = self.state.git.clone() {
                    s.busy = Some(line);
                    self.dispatch(Action::SetGitSummary(Some(s)));
                }
            }
            GitReply::NetworkDone { what, result } => {
                self.git.network = false;
                self.git_done();
                if let Some(mut s) = self.state.git.clone() {
                    s.busy = None;
                    self.dispatch(Action::SetGitSummary(Some(s)));
                }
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
                self.dispatch(Action::SetGitSummary(None));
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
        for id in self.git_panes(PaneKind::Git) {
            self.send_to(id, PaneMsg::GitDone);
        }
    }

    // ---- commands ---------------------------------------------------------------------

    /// A git command from the palette, a key binding or a pane.
    /// Has an agent write a commit message for the box in `pane`.
    fn write_message(&mut self, pane: PaneId, amend: bool, note: String) {
        let own = self.agents.dir.clone();
        let own = own.unwrap_or_else(std::env::temp_dir);
        let writer = match Writer::find(&self.state.config.agents, &own) {
            Ok(w) if self.git.repo.is_some() => w,
            Ok(_) => return self.not_written(pane, "Not a git repository", StatusLevel::Info),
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
        self.send_to(pane, PaneMsg::GitWritten(None));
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
                self.run_effects(vec![hefest_core::Effect::PaneCommand {
                    pane,
                    command: PaneCommand::Blame,
                }]);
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
            self.set_status("Not a git repository", StatusLevel::Info);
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
        if let Some(mut s) = self.state.git.clone() {
            s.busy = Some(format!("{what}…"));
            self.dispatch(Action::SetGitSummary(Some(s)));
        }
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let cancel = AtomicBool::new(false);
            let progress_tx = tx.clone();
            let mut progress =
                |line: &str| send(&progress_tx, GitReply::Progress(format!("{what}: {line}")));
            let result = op(&repo, &cancel, &mut progress).map_err(err);
            send(&tx, GitReply::NetworkDone { what, result });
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
                self.on_worker(move |r| {
                    let result = r.write_file(&path, &text).map_err(err).and_then(|()| {
                        if done {
                            r.mark_resolved(&[path.as_str()])
                                .map(|()| Some(format!("Resolved {path}")))
                                .map_err(err)
                        } else {
                            Ok(Some(format!("Saved {path}; conflicts remain")))
                        }
                    });
                    GitReply::Done { result }
                });
                // Show the written file again.
                self.show_diff(pane, DiffTarget::Conflicts(String::new()), true);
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
            GitRequest::Command(cmd) => self.git_command(cmd),
        }
    }

    /// Loads a diff for a diff pane. `again` re-shows the pane's current target (a
    /// placeholder `target` is ignored then).
    pub(super) fn show_diff(&mut self, pane: PaneId, target: DiffTarget, again: bool) {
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
                DiffTarget::Conflicts(path) => match r.read(&path, Version::Worktree) {
                    Ok(Some(bytes)) => DiffContent::Conflicts {
                        text: String::from_utf8_lossy(&bytes).into_owned(),
                        path,
                    },
                    Ok(None) => DiffContent::Error(format!("{path} is not there")),
                    Err(e) => DiffContent::Error(format!("{path}: {e}")),
                },
            };
            GitReply::Diff { pane, content }
        });
    }

    /// File diffs follow the status (staging a hunk changes both sides).
    fn refresh_file_diffs(&mut self) {
        let panes: Vec<PaneId> = self
            .git
            .diff_targets
            .iter()
            .filter(|(id, t)| {
                matches!(t, DiffTarget::File { .. }) && self.state.panes.contains_key(id)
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
        self.git.diff_targets.remove(&pane);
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
        let Some(rel) = self.rel(&path) else { return };
        let known = self
            .git
            .marks
            .entry(path.clone())
            .or_default()
            .blame
            .clone();
        let untracked = status
            .entries
            .iter()
            .any(|e| e.path == rel && e.unstaged == Some(Change::Untracked));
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
            let news = known.filter(|b| b.commit != r.head_commit());
            let blame = news.and_then(|_| r.blame(&rel).ok());
            GitReply::Base { path, base, blame }
        });
    }

    /// Computes marks for documents that changed since their last marks (one job per
    /// file at a time).
    pub(super) fn update_marks(&mut self) {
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
            jobs.push((path, version, base, blame, text.to_string()));
        }
        for (path, version, base, blame, text) in jobs {
            let tx = self.msg_tx.clone();
            tokio::task::spawn_blocking(move || {
                // Compare without CRs so CRLF files diff cleanly against an LF index.
                let base = base.map(|b| b.replace("\r\n", "\n"));
                let text = text.replace("\r\n", "\n");
                let marks = base.map(|b| hefest_diff::line_marks(&b, &text));
                let marks = Arc::new(marks.unwrap_or_default());
                let blame = blame.map(|b| Arc::new(b.of(&text)));
                send(
                    &tx,
                    GitReply::Marks {
                        path,
                        version,
                        marks,
                        blame,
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
            PromptKind::NewTree { root } => self.new_tree(root, text),
            PromptKind::AddRepo => self.add_repo(&text),
            PromptKind::OpenFolder => {
                let path = self.index.root().join(expand_home(&text));
                match dunce::canonicalize(&path) {
                    Ok(p) if p.is_dir() => self.dispatch(Action::OpenWorkspace(p)),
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
        self.dispatch(Action::SetGitSummary(Some(GitSummary {
            branch: String::new(),
            busy: Some("Cloning…".into()),
            ..GitSummary::default()
        })));
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let cancel = AtomicBool::new(false);
            let progress_tx = tx.clone();
            let result = hefest_git::clone(&url, &dest, &cancel, |line| {
                send(&progress_tx, GitReply::Progress(format!("Clone: {line}")));
            })
            .map(|()| dest)
            .map_err(err);
            send(&tx, GitReply::Cloned(result));
        });
    }
}
