//! Git: the changes, committing, branches, stashes, fetching and pushing, history, and the
//! change marks and blame in editors.
//!
//! As in the terminal app, everything that touches the repository runs one at a time on its
//! own thread, and requests for the status that come while one runs become a single one.
//!
//! With several folders open there is a `Git` for each repository (`Each`): the panel shows one
//! of them, and what comes later is done to the one that it was asked for.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::channel::oneshot;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, MouseButton, MouseDownEvent,
    Subscription, Window, div, prelude::*, px, uniform_list,
};
use hefest_core::DiffTarget;
use hefest_core::config::DiffConfig;
use hefest_core::model::agent::ago;
use hefest_core::model::git::{Blame, Change, Side, Status};
use hefest_editor::review::ReviewFile;
use hefest_git::{GitError, Repo, Version, Writer};

use crate::actions::{Fetch, Pull, Push};
use crate::diff_view::{Content, DiffEvent, DiffView, Land};
use crate::editor_view::EditorView;
use crate::input::{Input, InputEvent, field};
use crate::log_view::{LogEvent, LogView, PAGE};
use crate::panes::Item;
use crate::picker::{Choice, Source};
use crate::sizes::{EDGE, INSET};
use crate::theme::Theme;
use crate::ui::{button, empty, icon_button, panel_head, tip};
use crate::workspace::{Msg, Workspace};

/// Larger files get no change marks.
const MARKED: usize = 4 * 1024 * 1024;

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub struct Marks {
    /// The text to compare with: what is staged or committed.
    base: Option<Arc<String>>,
    running: bool,
    /// The version of the document the marks are for.
    done: Option<u64>,
    /// Whether the editor shows who wrote its lines, and who wrote the committed ones.
    blame: bool,
    blamed: Option<Arc<Blame>>,
}

pub struct Git {
    /// The open folder it was looked for in.
    pub folder: PathBuf,
    pub repo: Option<Arc<Repo>>,
    pub status: Option<Status>,
    worker: Option<std::sync::mpsc::Sender<Job>>,
    /// Changed files and the folders they are in, as the list of files calls them.
    pub changes: HashMap<String, Change>,
    pub folders: HashSet<String>,
    running: bool,
    again: bool,
    /// A fetch, pull, push or clone: its latest progress.
    pub busy: Option<String>,
    cancel: Arc<AtomicBool>,
    pub message: Entity<Input>,
    amend: bool,
    committing: bool,
    /// An agent is writing the message: this stops it.
    writing: Option<Arc<AtomicBool>>,
    _events: Subscription,
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Conflicts,
    Staged,
    Changes,
}

enum Row {
    Head(Part, usize),
    File(Part, String, Change),
}

impl Git {
    pub fn new(folder: PathBuf, t: Theme, cx: &mut Context<Workspace>) -> Self {
        let message = cx.new(|cx| Input::new("What did you change, and why?", true, t, cx));
        let events = cx.subscribe(&message, |this, _, e, cx| {
            // ⌘↩ in the message.
            if matches!(e, InputEvent::Enter) {
                this.commit_now(cx);
            }
            cx.notify();
        });
        Self {
            folder,
            repo: None,
            status: None,
            worker: None,
            changes: HashMap::new(),
            folders: HashSet::new(),
            running: false,
            again: false,
            busy: None,
            cancel: Arc::default(),
            message,
            amend: false,
            committing: false,
            writing: None,
            _events: events,
        }
    }

    pub fn set_theme(&self, t: Theme, cx: &mut App) {
        self.message.update(cx, |i, _| i.theme = t);
    }

    pub fn message_focus(&self, cx: &App) -> FocusHandle {
        self.message.focus_handle(cx)
    }

    /// What the repository is called: as the folder that is open, if that is all of it.
    pub fn name(&self) -> String {
        let dir = self.repo.as_ref().map_or(&*self.folder, |r| r.workdir());
        let name = dir.file_name().unwrap_or(dir.as_os_str());
        name.to_string_lossy().into_owned()
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    fn rows(&self) -> Vec<Row> {
        let Some(s) = &self.status else {
            return vec![];
        };
        let file = |part, path: &str, c: &Option<Change>| {
            Row::File(
                part,
                path.to_string(),
                c.clone().unwrap_or(Change::Modified),
            )
        };
        let conflicts: Vec<Row> = s
            .conflicts()
            .map(|e| file(Part::Conflicts, &e.path, &None))
            .collect();
        let staged: Vec<Row> = s
            .staged()
            .map(|e| file(Part::Staged, &e.path, &e.staged))
            .collect();
        let changes: Vec<Row> = s
            .unstaged()
            .chain(s.untracked())
            .map(|e| file(Part::Changes, &e.path, &e.unstaged))
            .collect();
        let parts = [
            (Part::Conflicts, conflicts),
            (Part::Staged, staged),
            (Part::Changes, changes),
        ];
        let mut rows = Vec::new();
        for (part, files) in parts {
            if !files.is_empty() {
                rows.push(Row::Head(part, files.len()));
                rows.extend(files);
            }
        }
        rows
    }
}

fn refs(paths: &[String]) -> Vec<&str> {
    paths.iter().map(String::as_str).collect()
}

/// `main ↑1 ↓2 (merging)`.
fn branch_label(s: &Status) -> String {
    let mut label = s.head.label();
    if s.ahead > 0 {
        label += &format!(" ↑{}", s.ahead);
    }
    if s.behind > 0 {
        label += &format!(" ↓{}", s.behind);
    }
    if let Some(op) = s.operation {
        label += &format!(" ({})", op.label());
    }
    label
}

/// `~` and `~/x` in the home folder.
fn expand_home(text: &str) -> PathBuf {
    match (text.strip_prefix('~'), std::env::home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(text),
    }
}

impl Workspace {
    // ---- running -----------------------------------------------------------------------

    /// Looks for the repositories of all open folders, anew.
    pub fn find_repos(&mut self, cx: &mut Context<Self>) {
        for (i, folder) in self.folders().into_iter().enumerate() {
            let git = Git::new(folder, self.theme, cx);
            let id = match i {
                0 => {
                    self.git.restart(git);
                    self.git.id()
                }
                _ => self.git.push(git),
            };
            self.find_repo(id, cx);
        }
    }

    /// The same for one folder: it was added, or is trusted now, or not any more.
    pub fn find_repo_of(&mut self, folder: &Path, cx: &mut Context<Self>) {
        let known = self.git.find(|g| g.folder == folder);
        let id = known.unwrap_or_else(|| {
            let git = Git::new(folder.to_path_buf(), self.theme, cx);
            self.git.push(git)
        });
        self.find_repo(id, cx);
    }

    fn find_repo(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(folder) = self.at_repo(id, |this| this.git.folder.clone()) else {
            return;
        };
        let trusted = self.trusts.yes(&folder);
        self.job(
            move || Repo::discover_as(&folder, trusted),
            move |this, found, _, cx| {
                this.at_repo(id, |this| this.on_repo(found, cx));
                this.follow_repo(cx);
                cx.notify();
            },
            cx,
        );
    }

    fn on_repo(&mut self, found: Result<Option<Repo>, GitError>, cx: &mut Context<Self>) {
        match found {
            Ok(repo) => self.git.repo = repo.map(Arc::new),
            Err(e) => self.warn(format!("Git: {e}"), cx),
        }
        let id = self.git.id();
        let dir = |g: &Git| g.repo.as_ref().map(|r| r.workdir().to_path_buf());
        let own = dir(&self.git);
        let twice = own.is_some() && self.git.iter().any(|(i, g)| i != id && dir(g) == own);
        // Folders without one, or in one that is there already.
        if (twice || own.is_none()) && self.git.remove(id).is_some() {
            return;
        }
        self.remember_repo(cx);
        self.refresh_status(cx);
    }

    /// A folder is no longer open: nor is its repository, unless another one is in it.
    pub fn forget_repo_of(&mut self, folder: &Path, cx: &mut Context<Self>) {
        let Some(id) = self.git.find(|g| g.folder == folder) else {
            return;
        };
        let dir = self.at_repo(id, |this| {
            let repo = this.git.repo.as_ref();
            repo.map(|r| r.workdir().to_path_buf())
        });
        let dir = dir.flatten();
        let mut others = self.folders().into_iter();
        let other = others.find(|f| f != folder && dir.as_ref().is_some_and(|d| f.starts_with(d)));
        if let Some(other) = other {
            self.at_repo(id, |this| this.git.folder = other);
            return;
        }
        self.at_repo(id, |this| this.stop_writing(cx));
        self.git.remove(id);
    }

    /// Does something in one of the repositories, whichever is shown. Nothing if it is gone.
    pub fn at_repo<T>(&mut self, id: u64, work: impl FnOnce(&mut Self) -> T) -> Option<T> {
        let before = self.git.enter(id)?;
        let out = work(self);
        self.git.leave(before);
        Some(out)
    }

    /// The repository worked on now, for what is asked about it to be done later.
    pub fn asked_of(&self) -> Option<u64> {
        self.git.repo.is_some().then(|| self.git.id())
    }

    /// Does what was asked about. Nothing if that repository is gone.
    pub fn answered(&mut self, of: Option<u64>, work: impl FnOnce(&mut Self)) {
        match of {
            Some(id) => drop(self.at_repo(id, work)),
            None => work(self),
        }
    }

    /// The repository a file is in: the innermost, should they be in each other.
    pub fn repo_of(&self, path: &Path) -> Option<u64> {
        let all = self.git.iter().filter_map(|(id, g)| {
            let dir = g.repo.as_ref()?.workdir();
            path.starts_with(dir)
                .then(|| (id, dir.components().count()))
        });
        all.max_by_key(|(_, depth)| *depth).map(|(id, _)| id)
    }

    /// The repositories that are open.
    pub fn repos(&self) -> impl Iterator<Item = (u64, &Git)> {
        self.git.iter().filter(|(_, g)| g.repo.is_some())
    }

    pub fn show_repo(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.git.show(id) {
            cx.notify();
        }
    }

    /// The repository of the file in front is shown once that file comes to the front.
    pub fn follow_repo(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.file_in_front(cx) else {
            return;
        };
        if self.followed.as_ref() == Some(&path) {
            return;
        }
        // It may not be found yet: then it is looked for again.
        if let Some(id) = self.repo_of(&path) {
            self.followed = Some(path);
            self.show_repo(id, cx);
        }
    }

    /// How a file is changed, as the list of files calls it.
    pub fn change_of(&self, rel: &str) -> Option<&Change> {
        self.git.iter().find_map(|(_, g)| g.changes.get(rel))
    }

    /// Whether a folder has changed files in it.
    pub fn has_changes(&self, rel: &str) -> bool {
        self.git.iter().any(|(_, g)| g.folders.contains(rel))
    }

    /// The changed files of all repositories, as each calls them: so do notes.
    pub fn changed_files(&self) -> Vec<String> {
        let all = self.git.iter().filter_map(|(_, g)| g.status.as_ref());
        let all = all.flat_map(|s| &s.entries);
        all.map(|e| e.path.clone()).collect()
    }

    /// Runs `work` after the git work already waiting, then `done` in this window.
    fn git_job<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Repo) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.repo.clone() else {
            self.say("This folder is not a git repository".into(), cx);
            return;
        };
        if self.git.worker.is_none() {
            let (send, jobs) = std::sync::mpsc::channel::<Job>();
            let thread = std::thread::Builder::new().name("hefest-git".into());
            if let Err(e) = thread.spawn(move || jobs.into_iter().for_each(|job| job())) {
                self.warn(format!("Git cannot run: {e}"), cx);
                return;
            }
            self.git.worker = Some(send);
        }
        let (send, result) = oneshot::channel();
        let job: Job = Box::new(move || {
            let _ = send.send(work(&repo));
        });
        // A test's window cannot be woken from another thread.
        #[cfg(test)]
        cx.background_executor()
            .spawn(async move { job() })
            .detach();
        #[cfg(not(test))]
        if let Some(worker) = &self.git.worker {
            let _ = worker.send(job);
        }
        let (window, id) = (self.window, self.git.id());
        cx.spawn(async move |this, cx| {
            if let Ok(out) = result.await {
                let _ = window.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.at_repo(id, |this| {
                            let repo = this.git.repo.as_ref();
                            let refused = repo.is_some_and(|r| r.cli().refused());
                            let folder = this.git.folder.clone();
                            done(this, out, window, cx);
                            if refused {
                                this.ask_trust(folder, window, cx);
                            }
                        });
                    })
                });
            }
        })
        .detach();
    }

    /// Changes the repository, says how it went, and looks at it again.
    fn git_op(
        &mut self,
        said: String,
        op: impl FnOnce(&Repo) -> Result<(), GitError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.git_job(
            op,
            move |this, result, _, cx| {
                match result {
                    Ok(()) if said.is_empty() => {}
                    Ok(()) => this.say(said, cx),
                    Err(e) => this.warn(e.to_string(), cx),
                }
                this.refresh_status(cx);
            },
            cx,
        );
    }

    /// Looks at all repositories again.
    pub fn refresh_git(&mut self, cx: &mut Context<Self>) {
        for id in self.git.ids() {
            self.at_repo(id, |this| this.refresh_status(cx));
        }
    }

    fn refresh_status(&mut self, cx: &mut Context<Self>) {
        if self.git.repo.is_none() {
            return;
        }
        if self.git.running {
            self.git.again = true;
            return;
        }
        self.git.running = true;
        self.git_job(
            Repo::status,
            |this, status, _, cx| {
                this.git.running = false;
                match status {
                    Ok(s) => this.on_status(s, cx),
                    Err(e) => this.warn(format!("Git: {e}"), cx),
                }
                if std::mem::take(&mut this.git.again) {
                    this.refresh_status(cx);
                }
            },
            cx,
        );
    }

    fn on_status(&mut self, status: Status, cx: &mut Context<Self>) {
        let changed = self.git.status.as_ref() != Some(&status);
        self.git.changes.clear();
        self.git.folders.clear();
        for e in &status.entries {
            let Some(rel) = self.to_index(&e.path) else {
                continue;
            };
            for (i, _) in rel.match_indices('/') {
                self.git.folders.insert(rel[..i].to_string());
            }
            let change = e.unstaged.clone().or(e.staged.clone());
            let change = change.unwrap_or(Change::Modified);
            self.git.changes.insert(rel, change);
        }
        self.git.status = Some(status);
        let editors: Vec<_> = self.editors().cloned().collect();
        let id = self.git.id();
        for e in editors {
            let path = e.read(cx).path().cloned();
            if path.and_then(|p| self.repo_of(&p)) == Some(id) {
                self.load_base(&e, cx);
            }
        }
        let is_it = |d: &DiffView| d.repo == id && matches!(d.target, DiffTarget::File { .. });
        let diffs: Vec<_> = self
            .items()
            .filter_map(|i| match i {
                Item::Diff(d) if is_it(d.read(cx)) => Some(d.clone()),
                _ => None,
            })
            .collect();
        for d in diffs {
            self.load_diff(&d, cx);
        }
        let logs: Vec<_> = self
            .items()
            .filter_map(|i| match i {
                Item::Log(l) if changed && l.read(cx).repo == id => Some(l.clone()),
                _ => None,
            })
            .collect();
        for l in logs {
            l.update(cx, |l, cx| l.reload(cx));
        }
        cx.notify();
    }

    /// A path in the repository as one in the open folder, which may be a part of it.
    fn to_index(&self, path: &str) -> Option<String> {
        self.index.rel(&self.git.repo.as_ref()?.abs(path))
    }

    /// The file of a diff, which knows its repository.
    fn abs_of_diff(&self, diff: &DiffView, path: &str) -> Option<PathBuf> {
        let (_, git) = self.git.iter().find(|(id, _)| *id == diff.repo)?;
        Some(git.repo.as_ref()?.abs(path))
    }

    /// For showing: files outside the folder keep the repository's path.
    pub fn path_of_diff(&self, diff: &DiffView, path: &str) -> String {
        let rel = self.abs_of_diff(diff, path);
        let rel = rel.and_then(|p| self.index.rel(&p));
        rel.unwrap_or_else(|| path.to_string())
    }

    /// For an agent, which looks for it from the main folder.
    pub fn mention_of_diff(&self, diff: &DiffView, path: &str) -> String {
        let abs = self.abs_of_diff(diff, path);
        abs.map_or(path.to_string(), |p| self.index.places().mention(&p))
    }

    // ---- committing --------------------------------------------------------------------

    pub fn stage_all(&mut self, stage: bool, cx: &mut Context<Self>) {
        let op = if stage {
            Repo::stage_all
        } else {
            Repo::unstage_all
        };
        self.git_op(String::new(), op, cx);
    }

    /// Commits, or goes to the message if there is none yet.
    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self.git.message.read(cx).text().trim().is_empty();
        if empty || self.section != crate::side::Section::Git {
            self.show_section(crate::side::Section::Git, window, cx);
        } else {
            self.commit_now(cx);
        }
    }

    fn commit_now(&mut self, cx: &mut Context<Self>) {
        let message = self.git.message.read(cx).text().trim().to_string();
        if message.is_empty() || self.git.committing {
            if message.is_empty() {
                self.say("Write what you changed first".into(), cx);
            }
            return;
        }
        let amend = self.git.amend;
        let all = !amend && self.nothing_staged();
        self.git.committing = true;
        self.git_job(
            move |repo| {
                if all {
                    repo.stage_all()?;
                }
                repo.commit(&message, amend)
            },
            |this, result, _, cx| {
                this.git.committing = false;
                match result {
                    Ok(c) => {
                        this.stop_writing(cx);
                        this.git.amend = false;
                        this.git.message.update(cx, |i, cx| i.set("", cx));
                        this.say(format!("Committed {} {}", c.short, c.summary), cx);
                    }
                    Err(e) => this.warn(format!("Not committed: {e}"), cx),
                }
                this.refresh_status(cx);
            },
            cx,
        );
        cx.notify();
    }

    /// Has an agent write the message into the box, to be read and committed. What is there
    /// already is a note for it. Again: stops it.
    pub fn write_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git.writing.is_some() {
            return self.stop_writing(cx);
        }
        self.show_section(crate::side::Section::Git, window, cx);
        let state = self.paths.as_ref().map(|p| p.state_dir.clone());
        let state = state.unwrap_or_else(std::env::temp_dir);
        let writer = match Writer::find(&self.config.agents, &state) {
            Ok(w) => w,
            Err(e) => return self.warn(e, cx),
        };
        if self.git.repo.is_none() {
            return self.say("This folder is not a git repository".into(), cx);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.git.writing = Some(cancel.clone());
        let was = self.git.message.read(cx).text().to_string();
        let (amend, note, id) = (self.git.amend, was.clone(), self.git.id());
        self.git_job(
            move |repo| repo.changes_to_describe(amend, &note),
            move |this, changes, _, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let changes = match changes {
                    Ok(Some(changes)) => changes,
                    other => {
                        this.git.writing = None;
                        return match other {
                            Err(e) => this.warn(e.to_string(), cx),
                            _ => this.say("Nothing has changed".into(), cx),
                        };
                    }
                };
                // Its own thread: this takes long, and other git work goes on.
                let (send, answer) = oneshot::channel();
                let stop = cancel.clone();
                std::thread::spawn(move || {
                    let _ = send.send(writer.write(&changes, &stop));
                });
                cx.spawn(async move |this, cx| {
                    let Ok(answer) = answer.await else { return };
                    let _ = this.update(cx, |this, cx| {
                        if !cancel.load(Ordering::Relaxed) {
                            this.at_repo(id, |this| this.written(answer, &was, cx));
                        }
                    });
                })
                .detach();
            },
            cx,
        );
        cx.notify();
    }

    /// `was`: what was in the box when the agent began.
    fn written(&mut self, answer: Result<String, GitError>, was: &str, cx: &mut Context<Self>) {
        self.git.writing = None;
        match answer {
            Ok(_) if self.git.message.read(cx).text() != was => self.say(
                "Kept what you wrote meanwhile; the agent's message is dropped".into(),
                cx,
            ),
            Ok(message) => self.git.message.update(cx, |i, cx| {
                i.set(message, cx);
                i.select(0..0);
            }),
            Err(e) => self.warn(format!("No message: {e}"), cx),
        }
        cx.notify();
    }

    fn stop_writing(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.git.writing.take() {
            cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    fn nothing_staged(&self) -> bool {
        let s = self.git.status.as_ref();
        s.is_none_or(|s| s.staged().next().is_none())
    }

    /// Changes the last commit: its message comes back to edit.
    pub fn start_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_section(crate::side::Section::Git, window, cx);
        self.git_job(
            Repo::head_message,
            |this, message, _, cx| match message {
                Ok(Some(m)) => {
                    this.git.amend = true;
                    this.git
                        .message
                        .update(cx, |i, cx| i.set(m.trim_end().to_string(), cx));
                    cx.notify();
                }
                Ok(None) => this.say("There is no commit to change yet".into(), cx),
                Err(e) => this.warn(e.to_string(), cx),
            },
            cx,
        );
    }

    fn discard(&mut self, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let what = match paths.as_slice() {
            [one] => format!("Discard the changes to {one}?"),
            many => format!("Discard the changes to {} files?", many.len()),
        };
        self.confirm(
            &what,
            "New files are deleted. This cannot be undone.",
            "Discard",
            move |this, _, cx| {
                this.git_op(String::new(), move |r| r.discard(&refs(&paths)), cx);
            },
            window,
            cx,
        );
    }

    // ---- branches, stashes, worktrees --------------------------------------------------

    pub fn branch_label(&self) -> Option<String> {
        self.git.status.as_ref().map(branch_label)
    }

    pub fn pick_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        self.git_job(
            Repo::branches,
            |this, branches, window, cx| {
                let branches = match branches {
                    Ok(b) => b,
                    Err(e) => return this.warn(e.to_string(), cx),
                };
                let now = crate::agents::now();
                let mut choices: Vec<Choice> = branches
                    .into_iter()
                    .map(|b| {
                        let image = match (b.head, b.remote) {
                            (true, _) => "check",
                            (_, true) => "globe",
                            _ => "branch",
                        };
                        let when = ago(u64::try_from(b.time).unwrap_or(0), now);
                        let (name, remote) = (b.name.clone(), b.remote);
                        Choice::new(image, b.name, move |w, _, cx| {
                            let to = name.clone();
                            let said = format!("Switched to {to}");
                            w.git_op(said, move |r| r.switch(&to, remote), cx);
                        })
                        .detail(b.summary)
                        .hint(when)
                    })
                    .collect();
                choices.push(Choice::new("plus", "New branch…", |w, window, cx| {
                    w.new_branch(window, cx);
                }));
                let title = match this.repos().count() {
                    0 | 1 => "Switch to a branch".to_string(),
                    _ => format!("Switch {} to a branch", this.git.name()),
                };
                this.open_picker(title, Source::Choices(choices), window, cx);
            },
            cx,
        );
    }

    pub fn new_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            "Name of the new branch",
            "",
            0..0,
            "It starts from the current commit, and your changes come along.",
            |this, name, _, cx| {
                let said = format!("Created {name} and switched to it");
                this.git_op(said, move |r| r.create_branch(&name), cx);
            },
            window,
            cx,
        );
    }

    pub fn delete_branch(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.git_job(
            Repo::branches,
            |this, branches, window, cx| {
                let branches = match branches {
                    Ok(b) => b,
                    Err(e) => return this.warn(e.to_string(), cx),
                };
                let choices = branches
                    .into_iter()
                    .filter(|b| !b.remote && !b.head)
                    .map(|b| {
                        let name = b.name.clone();
                        Choice::new("trash", b.name, move |w, _, cx| {
                            w.drop_branch(name.clone(), cx);
                        })
                        .detail(b.summary)
                    })
                    .collect();
                this.open_picker("Delete a branch", Source::Choices(choices), window, cx);
            },
            cx,
        );
    }

    fn drop_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let branch = name.clone();
        self.git_job(
            move |r| r.delete_branch(&branch, false),
            |this, result, window, cx| match result {
                Ok(()) => {
                    this.say(format!("Deleted {name}"), cx);
                    this.refresh_status(cx);
                }
                Err(e) if e.to_string().contains("not fully merged") => this.confirm(
                    &format!("Delete {name}?"),
                    "It has commits that are on no other branch. They will be lost.",
                    "Delete",
                    move |this, _, cx| {
                        let said = format!("Deleted {name}");
                        this.git_op(said, move |r| r.delete_branch(&name, true), cx);
                    },
                    window,
                    cx,
                ),
                Err(e) => this.warn(e.to_string(), cx),
            },
            cx,
        );
    }

    pub fn stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            "What are you putting aside?",
            "Work in progress",
            0..16,
            "All changes, new files too, are stashed. Stashes… brings them back.",
            |this, text, _, cx| {
                let op = move |r: &Repo| r.stash_push(Some(&text));
                this.git_op("Stashed all changes".into(), op, cx);
            },
            window,
            cx,
        );
    }

    pub fn pick_stash(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.git_job(
            Repo::stashes,
            |this, stashes, window, cx| {
                let stashes = match stashes {
                    Ok(s) if s.is_empty() => return this.say("Nothing is stashed".into(), cx),
                    Ok(s) => s,
                    Err(e) => return this.warn(e.to_string(), cx),
                };
                let now = crate::agents::now();
                let choices = stashes
                    .into_iter()
                    .map(|s| {
                        let (name, message) = (s.name.clone(), s.message.clone());
                        Choice::new("history", s.message, move |w, window, cx| {
                            let choices = w.stash_choices(&name, &message);
                            let source = Source::Choices(choices);
                            w.open_picker(message.clone(), source, window, cx);
                        })
                        .hint(ago(u64::try_from(s.time).unwrap_or(0), now))
                    })
                    .collect();
                this.open_picker("Stashes", Source::Choices(choices), window, cx);
            },
            cx,
        );
    }

    fn stash_choices(&self, name: &str, message: &str) -> Vec<Choice> {
        let [pop, apply, gone] = std::array::from_fn(|_| name.to_string());
        let message = message.to_string();
        vec![
            Choice::new("undo", "Bring back", move |w, _, cx| {
                let name = pop.clone();
                w.git_op("Brought back".into(), move |r| r.stash_pop(&name), cx);
            }),
            Choice::new("copy", "Bring back and keep the stash", move |w, _, cx| {
                let name = apply.clone();
                w.git_op("Brought back".into(), move |r| r.stash_apply(&name), cx);
            }),
            Choice::new("trash", "Delete…", move |w, window, cx| {
                let name = gone.clone();
                w.confirm(
                    &format!("Delete the stash “{message}”?"),
                    "Its changes will be lost.",
                    "Delete",
                    move |w, _, cx| w.git_op("Deleted".into(), move |r| r.stash_drop(&name), cx),
                    window,
                    cx,
                );
            }),
        ]
    }

    // ---- the network -------------------------------------------------------------------

    fn start_network(&mut self, what: &str, cx: &mut Context<Self>) -> bool {
        if self.git.busy.is_some() {
            self.say("Wait for the running git command first".into(), cx);
            return false;
        }
        self.git.busy = Some(format!("{what}…"));
        self.git.cancel = Arc::default();
        cx.notify();
        true
    }

    pub fn network(&mut self, what: &'static str, cx: &mut Context<Self>) {
        let Some(repo) = self.git.repo.clone() else {
            self.say("This folder is not a git repository".into(), cx);
            return;
        };
        if !self.start_network(what, cx) {
            return;
        }
        let (send, cancel, id) = (self.send.clone(), self.git.cancel.clone(), self.git.id());
        self.job(
            move || {
                let progress = |line: &str| {
                    let _ = send.unbounded_send(Msg::Progress(id, format!("{what}: {line}")));
                };
                match what {
                    "Fetch" => repo.fetch(&cancel, progress),
                    "Pull" => repo.pull(&cancel, progress),
                    _ => repo.push(&cancel, progress),
                }
            },
            move |this, result, _, cx| {
                this.at_repo(id, |this| {
                    this.git.busy = None;
                    let of = match this.repos().count() {
                        0 | 1 => what.to_string(),
                        _ => format!("{what} of {}", this.git.name()),
                    };
                    match result {
                        Ok(_) => this.say(format!("{of} finished"), cx),
                        Err(e) => this.warn(format!("{of} failed: {e}"), cx),
                    }
                    this.refresh_status(cx);
                });
                cx.notify();
            },
            cx,
        );
    }

    pub fn clone_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            "Address of the repository",
            "",
            0..0,
            "Such as https://github.com/owner/name or git@host:owner/name",
            |this, url, window, cx| this.ask_clone_folder(url, window, cx),
            window,
            cx,
        );
    }

    fn ask_clone_folder(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.root.as_ref().and_then(|r| r.parent());
        let parent = parent.map(Path::to_path_buf).or_else(std::env::home_dir);
        let folder = parent.unwrap_or_default();
        let folder = folder.join(hefest_git::clone_dir_name(&url));
        let folder = folder.display().to_string();
        let end = folder.len();
        self.ask_text(
            "Folder to clone into",
            &folder,
            end..end,
            "",
            move |this, folder, _, cx| this.start_clone(url.clone(), expand_home(&folder), cx),
            window,
            cx,
        );
    }

    fn start_clone(&mut self, url: String, folder: PathBuf, cx: &mut Context<Self>) {
        if folder.exists() {
            self.warn(format!("{} already exists", folder.display()), cx);
            return;
        }
        if !self.start_network("Clone", cx) {
            return;
        }
        let (send, cancel, id) = (self.send.clone(), self.git.cancel.clone(), self.git.id());
        self.job(
            move || {
                let progress = |line: &str| {
                    let _ = send.unbounded_send(Msg::Progress(id, format!("Clone: {line}")));
                };
                hefest_git::clone(&url, &folder, &cancel, progress).map(|()| folder)
            },
            move |this, result, window, cx| {
                this.at_repo(id, |this| this.git.busy = None);
                match result {
                    Ok(folder) => this.open(&folder, window, cx),
                    Err(e) => this.warn(format!("Clone failed: {e}"), cx),
                }
                cx.notify();
            },
            cx,
        );
    }

    // ---- diffs and history -------------------------------------------------------------

    /// Shows a diff. Looking through files or commits reuses one tab.
    pub fn open_diff(&mut self, target: DiffTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.open_diff_at(target, Land::First, window, cx);
    }

    fn open_diff_at(
        &mut self,
        target: DiffTarget,
        land: Land,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fits = |old: &DiffTarget| match (old, &target) {
            (DiffTarget::File { .. }, DiffTarget::File { .. })
            | (DiffTarget::Commit(_), DiffTarget::Commit(_))
            | (DiffTarget::Tree(_), DiffTarget::Tree(_)) => true,
            (a, b) => a == b,
        };
        let id = self.git.id();
        // Half resolved conflicts of another repository stay, too.
        let fits = |d: &DiffView| {
            let same = d.repo == id || !matches!(d.target, DiffTarget::Conflicts(_));
            same && fits(&d.target)
        };
        let open = self.items().find_map(|i| match i {
            Item::Diff(d) if fits(d.read(cx)) => Some(d.clone()),
            _ => None,
        });
        if let Some(view) = open {
            let keep = view.read(cx).target == target && view.read(cx).repo == id;
            // A conflict half resolved stays as it is.
            if !(keep && matches!(target, DiffTarget::Conflicts(_))) {
                view.update(cx, |v, cx| {
                    v.repo = id;
                    v.aim(target, land, cx);
                });
                self.load_diff(&view, cx);
            }
            self.show(&Item::Diff(view), window, cx);
            return;
        }
        let (theme, style) = (self.theme, self.diff_style());
        let view = cx.new(|cx| DiffView::new(target, style, theme, cx));
        view.update(cx, |v, cx| {
            v.repo = id;
            v.show(Content::Loading, cx);
        });
        let events = cx.subscribe_in(&view, window, |this, view, e, window, cx| {
            let of = view.read(cx).repo;
            this.at_repo(of, |this| this.on_diff(view, e, window, cx));
        });
        self.subscriptions.push(events);
        self.load_diff(&view, cx);
        let pane = self.main_pane();
        self.add(Item::Diff(view), pane, window, cx);
    }

    fn load_diff(&mut self, view: &Entity<DiffView>, cx: &mut Context<Self>) {
        let (target, view) = (view.read(cx).target.clone(), view.clone());
        if let DiffTarget::Tree(folder) = target {
            return self.load_tree_diff(folder, view, cx);
        }
        let id = view.read(cx).repo;
        self.at_repo(id, |this| this.load_repo_diff(target, view, cx));
    }

    fn load_repo_diff(
        &mut self,
        target: DiffTarget,
        view: Entity<DiffView>,
        cx: &mut Context<Self>,
    ) {
        let asked = target.clone();
        self.git_job(
            move |r| match target {
                DiffTarget::Tree(_) => Content::Loading,
                DiffTarget::File { path, staged } => {
                    let side = if staged { Side::Staged } else { Side::Unstaged };
                    match r.diff_file(&path, side, hefest_diff::DEFAULT_CONTEXT) {
                        Ok(v) => Content::File(Box::new(ReviewFile::of(v))),
                        Err(e) => Content::Error(e.to_string()),
                    }
                }
                DiffTarget::Commit(oid) => match r.show(&oid) {
                    Ok((message, files)) => Content::Commit {
                        message,
                        files: ReviewFile::of_commit(files),
                    },
                    Err(e) => Content::Error(e.to_string()),
                },
                DiffTarget::Conflicts(path) => match r.read(&path, Version::Worktree) {
                    Ok(Some(b)) => Content::Conflicts(String::from_utf8_lossy(&b).into_owned()),
                    Ok(None) => Content::Error(format!("{path} is not there")),
                    Err(e) => Content::Error(e.to_string()),
                },
            },
            move |this, content, _, cx| {
                let all = this.git.status.as_ref().map(|s| s.diffs());
                let id = this.git.id();
                view.update(cx, |v, cx| {
                    // It may show something else by now.
                    if v.target == asked && v.repo == id {
                        v.place = all.and_then(|all| {
                            Some((all.iter().position(|d| *d == asked)? + 1, all.len()))
                        });
                        cx.notify();
                        v.show(content, cx);
                    }
                });
            },
            cx,
        );
    }

    /// Of any worktree: it need not be in the repository that is open.
    fn load_tree_diff(&mut self, folder: PathBuf, view: Entity<DiffView>, cx: &mut Context<Self>) {
        let asked = DiffTarget::Tree(folder.clone());
        self.job(
            // Looking is all this does, for which nobody has to be trusted.
            move || match Repo::discover_as(&folder, false).map(|r| r.map(|r| r.tree_diff())) {
                Ok(Some(Ok(d))) if d.files.is_empty() => {
                    Content::Error(format!("{}: nothing has changed", d.title))
                }
                Ok(Some(Ok(d))) => Content::Commit {
                    message: d.title,
                    files: ReviewFile::of_commit(d.files),
                },
                Ok(Some(Err(e))) | Err(e) => Content::Error(e.to_string()),
                Ok(None) => Content::Error("The worktree is not there any more".into()),
            },
            move |_, content, _, cx| {
                view.update(cx, |v, cx| {
                    if v.target == asked {
                        v.show(content, cx);
                    }
                });
            },
            cx,
        );
    }

    /// These worktrees are not as they were: their diffs that are open follow.
    pub fn reload_tree_diffs(&mut self, changed: &[PathBuf], cx: &mut Context<Self>) {
        let is_it = |t: &DiffTarget| matches!(t, DiffTarget::Tree(p) if changed.contains(p));
        let open: Vec<_> = self
            .items()
            .filter_map(|i| match i {
                Item::Diff(d) if is_it(&d.read(cx).target) => Some(d.clone()),
                _ => None,
            })
            .collect();
        for d in open {
            self.load_diff(&d, cx);
        }
    }

    /// As it was last chosen in a diff, else as configured.
    fn diff_style(&self) -> DiffConfig {
        self.diff_style.unwrap_or(self.config.diff)
    }

    pub fn restyle_diffs(&mut self, cx: &mut Context<Self>) {
        let style = self.diff_style();
        for i in self.items() {
            if let Item::Diff(d) = i {
                // The one that said so is up to date.
                d.update(cx, |d, cx| d.set_style(style, cx));
            }
        }
    }

    fn on_diff(
        &mut self,
        view: &Entity<DiffView>,
        e: &DiffEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            DiffEvent::Stage(path, lines) => {
                let (path, lines) = (path.clone(), lines.clone());
                self.git_op(String::new(), move |r| r.stage_lines(&path, &lines), cx);
            }
            DiffEvent::Unstage(path, lines) => {
                let (path, lines) = (path.clone(), lines.clone());
                self.git_op(String::new(), move |r| r.unstage_lines(&path, &lines), cx);
            }
            DiffEvent::Discard(path, lines) => {
                let (path, lines) = (path.clone(), lines.clone());
                let n = lines.len();
                self.confirm(
                    &format!("Discard {n} changed line{}?", if n == 1 { "" } else { "s" }),
                    "This cannot be undone.",
                    "Discard",
                    move |this, _, cx| {
                        this.git_op(String::new(), move |r| r.discard_lines(&path, &lines), cx);
                    },
                    window,
                    cx,
                );
            }
            DiffEvent::Resolve { path, text, done } => {
                let (path, text, done) = (path.clone(), text.clone(), *done);
                let view = view.clone();
                self.git_job(
                    move |r| -> Result<(), String> {
                        r.write_file(&path, &text).map_err(|e| e.to_string())?;
                        if done {
                            r.mark_resolved(&[&path]).map_err(|e| e.to_string())?;
                        }
                        Ok(())
                    },
                    move |this, result, _, cx| {
                        match result {
                            Ok(()) if done => this.say("Conflicts resolved".into(), cx),
                            Ok(()) => this.say("Saved. Some conflicts are left.".into(), cx),
                            Err(e) => this.warn(format!("Not saved: {e}"), cx),
                        }
                        this.load_diff(&view, cx);
                        this.refresh_status(cx);
                    },
                    cx,
                );
            }
            DiffEvent::Comment { about, label, at } => {
                let about = match about.strip_prefix('@') {
                    // It ends with the lines, as in `src/a.rs#L2`.
                    Some(path) => format!("@{}", self.mention_of_diff(view.read(cx), path)),
                    None => about.clone(),
                };
                self.ask_comment(about, label.clone(), *at, window, cx);
            }
            DiffEvent::Next { forward, land } => {
                let from = view.read(cx).target.clone();
                let status = self.git.status.as_ref();
                match status.and_then(|s| s.next_diff(&from, *forward)) {
                    Some(to) => self.open_diff_at(to, *land, window, cx),
                    None if *forward => self.say("This was the last change".into(), cx),
                    None => self.say("This is the first change".into(), cx),
                }
            }
            DiffEvent::Style(style) => {
                self.diff_style = Some(*style);
                self.restyle_diffs(cx);
            }
            DiffEvent::Open(path, line) => {
                let tree = match &view.read(cx).target {
                    DiffTarget::Tree(folder) => Some(folder.join(path)),
                    _ => None,
                };
                if let Some(path) = tree.or_else(|| Some(self.git.repo.as_ref()?.abs(path))) {
                    self.push_nav(cx);
                    self.open_at(&path, *line, 0, window, cx);
                }
            }
        }
    }

    pub fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git.repo.is_none() {
            self.say("This folder is not a git repository".into(), cx);
            return;
        }
        let log = |i: &&Item| matches!(i, Item::Log(_));
        let open = self.items().find(log).cloned();
        if let Some(open) = open {
            if let Item::Log(log) = &open {
                let id = self.git.id();
                log.update(cx, |l, cx| l.of(id, cx));
            }
            self.show(&open, window, cx);
            return;
        }
        let pane = self.main_pane();
        self.add_history(pane, window, cx);
    }

    pub fn add_history(
        &mut self,
        pane: hefest_core::PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let view = cx.new(|cx| LogView::new(self.git.id(), theme, cx));
        let events = cx.subscribe_in(&view, window, |this, view, e, window, cx| {
            let of = view.read(cx).repo;
            this.at_repo(of, |this| match e {
                LogEvent::More(skip) => this.load_log(view, *skip, cx),
                LogEvent::Open(oid) => {
                    this.open_diff(DiffTarget::Commit(oid.clone()), window, cx);
                }
            });
        });
        self.subscriptions.push(events);
        view.update(cx, |v, cx| v.reload(cx));
        self.add(Item::Log(view), pane, window, cx);
    }

    fn load_log(&mut self, view: &Entity<LogView>, skip: usize, cx: &mut Context<Self>) {
        if self.git.repo.is_none() {
            return;
        }
        let (view, all) = (view.clone(), view.read(cx).all);
        self.git_job(
            move |r| r.log(skip, PAGE, all),
            move |this, commits, _, cx| {
                let commits = commits.unwrap_or_else(|e| {
                    this.warn(format!("Git: {e}"), cx);
                    Vec::new()
                });
                let id = this.git.id();
                view.update(cx, |v, cx| {
                    // It may be of another repository by now.
                    if v.repo == id {
                        v.page(skip, commits, cx);
                    }
                });
            },
            cx,
        );
    }

    // ---- in editors --------------------------------------------------------------------

    /// From the repository its file is in.
    fn load_base_of(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let path = editor.read(cx).path().cloned();
        if let Some(id) = path.and_then(|p| self.repo_of(&p)) {
            self.at_repo(id, |this| this.load_base(editor, cx));
        }
    }

    fn load_base(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let (Some(repo), Some(status)) = (&self.git.repo, &self.git.status) else {
            return;
        };
        let Some(rel) = editor.read(cx).path().and_then(|p| repo.rel(p)) else {
            return;
        };
        let id = editor.read(cx).doc().id;
        let new = |e: &&hefest_core::model::git::Entry| {
            e.path == rel && e.unstaged == Some(Change::Untracked)
        };
        let new = status.entries.iter().find(new).is_some();
        let marks = self.marks.get(&id).filter(|m| m.blame);
        // Asked again only when there is a new commit.
        let blame = marks.map(|m| m.blamed.clone());
        self.git_job(
            move |r| {
                let base = if new {
                    Some(String::new())
                } else {
                    let bytes = r.read(&rel, Version::Index).ok().flatten();
                    let text = bytes.filter(|b| !hefest_diff::is_binary(b));
                    text.and_then(|b| String::from_utf8(b).ok())
                };
                // Line ends are git's business.
                let base = base.map(|b| Arc::new(b.replace("\r\n", "\n")));
                let news = |known: &Option<Arc<Blame>>| {
                    known.as_ref().is_none_or(|b| b.commit != r.head_commit())
                };
                let blame = blame.filter(news).map(|_| r.blame(&rel));
                (base, blame)
            },
            move |this, (base, blame), _, cx| {
                // It may have been closed, or only this view of it.
                let views = this.views(id, cx);
                let Some(editor) = views.first() else {
                    return;
                };
                let m = this.marks.entry(id).or_default();
                if m.base != base {
                    m.base = base;
                    m.done = None;
                }
                let mut failed = None;
                match blame {
                    Some(Ok(blame)) if m.blame => {
                        m.blamed = Some(Arc::new(blame));
                        m.done = None;
                    }
                    Some(Err(e)) if m.blamed.is_none() => {
                        m.blame = false;
                        failed = Some(format!("Git cannot say who wrote this: {e}"));
                    }
                    _ => {}
                }
                this.mark_changes(editor, cx);
                if let Some(failed) = failed {
                    this.warn(failed, cx);
                }
            },
            cx,
        );
    }

    /// Brings an editor's change marks up to date with its text.
    pub fn mark_changes(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let (id, version, text) = {
            let doc = editor.read(cx).doc();
            (doc.id, doc.version(), doc.text().clone())
        };
        let views = self.views(id, cx);
        let Some(m) = self.marks.get_mut(&id) else {
            // Opened just now.
            self.load_base_of(editor, cx);
            return;
        };
        if m.running || m.done == Some(version) || text.len_bytes() > MARKED {
            return;
        }
        let (base, blame) = (m.base.clone(), m.blamed.clone());
        if base.is_none() && blame.is_none() {
            for e in views {
                e.update(cx, |e, _| e.marks = Arc::default());
            }
            return;
        }
        m.running = true;
        self.job(
            move || {
                let text = text.to_string().replace("\r\n", "\n");
                let marks = base.map(|b| hefest_diff::line_marks(&b, &text));
                let blame = blame.map(|b| Arc::new(b.of(&text)));
                (marks.unwrap_or_default(), blame)
            },
            move |this, (marks, blame), _, cx| {
                if let Some(m) = this.marks.get_mut(&id) {
                    m.running = false;
                    m.done = Some(version);
                    // It may have been turned off meanwhile.
                    let blame = blame.filter(|_| m.blame);
                    let marks = Arc::new(marks);
                    let views = this.views(id, cx);
                    for e in &views {
                        e.update(cx, |e, cx| {
                            e.marks = marks.clone();
                            e.blame = blame.clone();
                            cx.notify();
                        });
                    }
                    // It may have been edited meanwhile.
                    if let Some(e) = views.first() {
                        this.mark_changes(e, cx);
                    }
                }
            },
            cx,
        );
    }

    /// As if git had said who wrote the file in front.
    #[cfg(test)]
    pub fn set_blame(&mut self, blame: Blame, cx: &mut Context<Self>) {
        let editor = self.editor().cloned().unwrap();
        let id = editor.read(cx).doc().id;
        let m = self.marks.entry(id).or_default();
        (m.blame, m.blamed, m.done) = (true, Some(Arc::new(blame)), None);
        self.mark_changes(&editor, cx);
    }

    /// Shows who wrote each line, and when, or stops showing it.
    pub fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        let path = editor.read(cx).path().cloned();
        if path.and_then(|p| self.repo_of(&p)).is_none() {
            self.say("This file is not in a git repository".into(), cx);
            return;
        }
        if editor.read(cx).doc().text().len_bytes() > MARKED {
            self.say("This file is too large to show who wrote it".into(), cx);
            return;
        }
        let id = editor.read(cx).doc().id;
        let m = self.marks.entry(id).or_default();
        m.blame = !m.blame;
        if m.blame {
            self.load_base_of(&editor, cx);
        } else {
            m.blamed = None;
            for e in self.views(id, cx) {
                e.update(cx, |e, cx| {
                    e.blame = None;
                    cx.notify();
                });
            }
        }
    }

    // ---- drawing -----------------------------------------------------------------------

    fn open_change(&mut self, part: Part, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.to_string();
        let target = match part {
            Part::Conflicts => DiffTarget::Conflicts(path),
            _ => DiffTarget::File {
                path,
                staged: part == Part::Staged,
            },
        };
        self.open_diff(target, window, cx);
    }

    fn change_menu(&self, part: Part, path: &str) -> Vec<Choice> {
        let [moved, gone, opened] = std::array::from_fn(|_| path.to_string());
        let mut menu = Vec::new();
        if part == Part::Staged {
            menu.push(Choice::new("minus", "Unstage", move |w, _, cx| {
                let path = moved.clone();
                w.git_op(String::new(), move |r| r.unstage(&[&path]), cx);
            }));
        } else {
            menu.push(Choice::new("plus", "Stage", move |w, _, cx| {
                let path = moved.clone();
                w.git_op(String::new(), move |r| r.stage(&[&path]), cx);
            }));
        }
        menu.push(Choice::new(
            "edit",
            "Open the file",
            move |w, window, cx| {
                if let Some(repo) = &w.git.repo {
                    let path = repo.abs(&opened);
                    w.open_file(&path, window, cx);
                }
            },
        ));
        if let Some(repo) = &self.git.repo {
            menu.extend(self.path_menu(&repo.abs(path)));
        }
        if part == Part::Changes {
            menu.push(Choice::new(
                "undo",
                "Discard changes…",
                move |w, window, cx| {
                    w.discard(vec![gone.clone()], window, cx);
                },
            ));
        }
        menu
    }

    fn change_row(&self, i: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let line = div()
            .id(i)
            .group("change")
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(t.size.row))
            .w_full()
            .rounded_md();
        // Buttons that show under the pointer.
        let quiet =
            |d: gpui::Stateful<gpui::Div>| d.invisible().group_hover("change", |d| d.visible());
        let line = match row {
            Row::Head(part, n) => {
                let part = *part;
                let name = match part {
                    Part::Conflicts => "Conflicts",
                    Part::Staged => "Staged",
                    Part::Changes => "Changes",
                };
                line.pl(px(INSET))
                    .pr_1()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(format!("{name} {n}")),
                    )
                    .when(part == Part::Staged, |d| {
                        d.child(
                            quiet(icon_button("all", "minus", t))
                                .tooltip(tip("Unstage all", "", t))
                                .on_click(cx.listener(|this, _, _, cx| this.stage_all(false, cx))),
                        )
                    })
                    .when(part == Part::Changes, |d| {
                        d.child(
                            quiet(icon_button("none", "undo", t))
                                .tooltip(tip("Discard all…", "", t))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let files = this.git.rows().into_iter();
                                    let files = files.filter_map(|r| match r {
                                        Row::File(Part::Changes, path, _) => Some(path),
                                        _ => None,
                                    });
                                    this.discard(files.collect(), window, cx);
                                })),
                        )
                        .child(
                            quiet(icon_button("all", "plus", t))
                                .tooltip(tip("Stage all", "", t))
                                .on_click(cx.listener(|this, _, _, cx| this.stage_all(true, cx))),
                        )
                    })
            }
            Row::File(part, path, change) => {
                let part = *part;
                let in_front = match self.current() {
                    Some(Item::Diff(d)) if d.read(cx).repo != self.git.id() => false,
                    Some(Item::Diff(d)) => match &d.read(cx).target {
                        DiffTarget::File { path: p, staged } => {
                            p == path && *staged == (part == Part::Staged)
                        }
                        DiffTarget::Conflicts(p) => p == path && part == Part::Conflicts,
                        DiffTarget::Commit(_) | DiffTarget::Tree(_) => false,
                    },
                    _ => false,
                };
                let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
                let color = if part == Part::Conflicts {
                    t.removed
                } else {
                    t.change(change)
                };
                let [shown, menu, moved, gone] = std::array::from_fn(|_| path.clone());
                let letter = if part == Part::Conflicts {
                    '!'
                } else {
                    change.letter()
                };
                line.pl(px(INSET))
                    .pr_1()
                    .when(in_front, |d| d.bg(t.active))
                    .hover(|d| d.bg(t.hover))
                    .child(
                        div()
                            .flex_none()
                            .w(px(12.))
                            .text_size(px(t.size.small))
                            .text_color(color)
                            .child(letter.to_string()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(180.))
                            .truncate()
                            .when(*change == Change::Deleted, |d| d.line_through())
                            .child(name.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .text_color(t.dim)
                            .child(dir.to_string()),
                    )
                    .when(part == Part::Changes, |d| {
                        d.child(
                            quiet(icon_button("discard", "undo", t))
                                .tooltip(tip("Discard…", "", t))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.discard(vec![gone.clone()], window, cx);
                                })),
                        )
                    })
                    .when(part != Part::Conflicts, |d| {
                        let staged = part == Part::Staged;
                        let (image, what) = if staged {
                            ("minus", "Unstage")
                        } else {
                            ("plus", "Stage")
                        };
                        d.child(
                            quiet(icon_button("stage", image, t))
                                .tooltip(tip(what, "", t))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let path = moved.clone();
                                    let op = move |r: &Repo| {
                                        if staged {
                                            r.unstage(&[&path])
                                        } else {
                                            r.stage(&[&path])
                                        }
                                    };
                                    this.git_op(String::new(), op, cx);
                                })),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_change(part, &shown, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            let choices = this.change_menu(part, &menu);
                            this.open_menu(e.position, choices, cx);
                        }),
                    )
            }
        };
        div().w_full().px_2().child(line).into_any_element()
    }

    fn git_menu(&self) -> Vec<Choice> {
        vec![
            Choice::new("history", "History", |w, window, cx| {
                w.open_history(window, cx)
            }),
            Choice::new("edit", "Change the last commit", |w, window, cx| {
                w.start_amend(window, cx);
            }),
            Choice::new("branch", "New branch…", |w, window, cx| {
                w.new_branch(window, cx)
            }),
            Choice::new("trash", "Delete a branch…", |w, window, cx| {
                w.delete_branch(window, cx);
            }),
            Choice::new("down", "Stash all changes…", |w, window, cx| {
                w.stash(window, cx)
            }),
            Choice::new("up", "Stashes…", |w, window, cx| w.pick_stash(window, cx)),
            Choice::new("trees", "Worktrees", |w, window, cx| {
                w.open_board(window, cx)
            })
            .hint("⌥⌘W"),
        ]
    }

    /// The repositories, if there are several: a click shows another one below.
    fn draw_repos(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let several = self.repos().count() > 1;
        let one = |(id, g): (u64, &Git)| {
            let on = id == self.git.shown_id();
            let changes = g.status.as_ref().map_or(0, |s| s.entries.len());
            let conflicts = g
                .status
                .as_ref()
                .is_some_and(|s| s.conflicts().next().is_some());
            let mut about = g.repo.as_ref()?.workdir().display().to_string();
            if let Some(b) = g.status.as_ref().map(branch_label) {
                about = format!("{b}, {about}");
            }
            let count = match conflicts {
                true => t.removed,
                false => t.modified,
            };
            Some(
                div()
                    .id(("repo", id as usize))
                    .debug_selector(|| format!("repo-{}", g.name()))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .max_w_full()
                    .h(px(t.size.button))
                    .px_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if on {
                        t.edge
                    } else {
                        gpui::transparent_black()
                    })
                    .when(on, |d| d.bg(t.active))
                    .when(!on, |d| d.text_color(t.dim).hover(|d| d.bg(t.hover)))
                    .tooltip(tip(about, "", t))
                    .child(div().min_w_0().truncate().child(g.name()))
                    .when(changes > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(t.size.small))
                                .text_color(count)
                                .child(changes.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.show_repo(id, cx))),
            )
        };
        several.then(|| {
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .gap_1()
                .px(px(EDGE))
                .pb_2()
                .children(self.repos().filter_map(one))
        })
    }

    pub fn draw_git(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let g = &self.git;
        let whole = div().flex().flex_col().flex_1().min_h_0();
        let repos = self.draw_repos(cx);
        let Some(status) = &g.status else {
            let text = if g.repo.is_some() {
                "Reading the repository…"
            } else {
                "This folder is not a git repository."
            };
            let whole = whole.child(panel_head("Changes", t)).children(repos);
            return whole.child(empty(text, t));
        };
        let rows = Arc::new(g.rows());
        let network = |id: &'static str, image, what: &'static str, a: Box<dyn gpui::Action>| {
            icon_button(id, image, t)
                .tooltip(tip(what, "", t))
                .on_click(move |_, window, cx| window.dispatch_action(a.boxed_clone(), cx))
        };
        let clean = rows.is_empty();
        let writing = g.writing.is_some();
        let label = match (g.committing, g.amend, self.nothing_staged()) {
            (true, ..) => "Committing…",
            _ if writing => "An agent is writing…",
            (_, true, _) => "Change the last commit",
            (_, _, true) => "Commit all changes",
            _ => "Commit staged",
        };
        let ready = !g.message.read(cx).text().trim().is_empty() && (g.amend || !clean);
        whole
            .child(
                panel_head("Changes", t)
                    .child(network("fetch", "refresh", "Fetch", Box::new(Fetch)))
                    .child(network("pull", "pull", "Pull", Box::new(Pull)))
                    .child(network("push", "up", "Push", Box::new(Push)))
                    .child(
                        icon_button("more-git", "more", t)
                            .tooltip(tip("More", "", t))
                            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                                let menu = this.git_menu();
                                this.open_menu(e.position(), menu, cx);
                            })),
                    ),
            )
            .children(repos)
            .children(status.operation.map(|op| {
                let text = format!(
                    "You are {}. Resolve the conflicts, then finish in a terminal or commit.",
                    op.label()
                );
                empty(text, t).text_color(t.modified)
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_2()
                    .px(px(EDGE))
                    .pb_3()
                    .child(field(&g.message, window, t, cx))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("commit", label, ready, t)
                                    .flex_1()
                                    .when(!ready, |d| d.text_color(t.dim))
                                    .tooltip(tip("Commit", "⌘↩ in the message", t))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.commit(window, cx);
                                    })),
                            )
                            .when(g.amend || !clean, |d| {
                                let (image, what) = if writing {
                                    ("close", "Stop writing")
                                } else {
                                    ("agent", "Have an agent write the message")
                                };
                                d.child(
                                    icon_button("write-message", image, t)
                                        .tooltip(tip(what, "", t))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.write_message(window, cx);
                                        })),
                                )
                            })
                            .when(g.amend, |d| {
                                d.child(
                                    icon_button("no-amend", "close", t)
                                        .tooltip(tip("Make a new commit instead", "", t))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.stop_writing(cx);
                                            this.git.amend = false;
                                            this.git.message.update(cx, |i, cx| i.set("", cx));
                                        })),
                                )
                            }),
                    ),
            )
            .when(clean, |d| {
                d.child(empty("Nothing has changed since the last commit.", t))
            })
            .child(
                uniform_list(
                    "changes",
                    rows.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range.map(|i| this.change_row(i, &rows[i], cx)).collect()
                    }),
                )
                .flex_1()
                .pb_2(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_written_message_replaces_only_what_it_was_made_from(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| Workspace::new(None, window, cx));
        view.update(cx, |w, cx| {
            let text = |w: &Workspace, cx: &App| w.git.message.read(cx).text().to_string();
            w.git.writing = Some(Arc::default());
            w.written(Ok("Add a".into()), "", cx);
            assert_eq!(text(w, cx), "Add a");
            assert!(w.git.writing.is_none());
            // Typed while the agent was at it.
            w.git.message.update(cx, |i, cx| i.set("Mine", cx));
            w.written(Ok("Other".into()), "Add a", cx);
            assert_eq!(text(w, cx), "Mine");
            w.written(Err(GitError::Failed("no".into())), "Mine", cx);
            assert_eq!(text(w, cx), "Mine");
        });
    }

    #[test]
    fn the_home_folder_is_expanded_only_in_front() {
        let home = std::env::home_dir().unwrap_or_default();
        assert_eq!(expand_home("~/src/x"), home.join("src/x"));
        assert_eq!(expand_home("~other/x"), PathBuf::from("~other/x"));
        assert_eq!(expand_home("/a/~b"), PathBuf::from("/a/~b"));
    }
}
