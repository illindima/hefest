//! Git: the changes, committing, branches, stashes, fetching and pushing, history, and the
//! change marks and blame in editors.
//!
//! As in the terminal app, everything that touches the repository runs one at a time on its
//! own thread, and requests for the status that come while one runs become a single one.
//!
//! With several folders open there is a `Git` for each repository (`Each`): the panel has them
//! all, and what comes later is done to the one that it was asked for. The one that is `shown`
//! follows the file in front: shortcuts, history and the like are about it.

mod branches;
mod commit;
mod diffs;
mod marks;
mod merge;
mod panel;
mod remote;

pub use panel::GitList;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use futures::channel::oneshot;
use gpui::{App, Context, Entity, FocusHandle, Focusable, Subscription, Window, prelude::*};
use hefest_core::DiffTarget;
use hefest_core::model::git::{Blame, Change, Status};
use hefest_editor::merge::Merge;
use hefest_git::{Counts, Due, GitError, Looks, Next, Repo};

use crate::base::input::{Input, InputEvent};
use crate::base::theme::Theme;
use crate::frame::side::Section;
use crate::panes::Item;
use crate::views::diff::DiffView;
use crate::workspace::Workspace;

/// Larger files get no change marks.
const MARKED: usize = 4 * 1024 * 1024;

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub struct Marks {
    /// The text to compare with: what is staged or committed.
    base: Option<Arc<String>>,
    running: bool,
    /// The version of the document the marks are for.
    pub done: Option<u64>,
    /// Whether the editor shows who wrote its lines, and who wrote the committed ones.
    blame: bool,
    blamed: Option<Arc<Blame>>,
    /// Git is being asked who.
    asking: bool,
    /// Goes up with every new base or blame: marks made from older ones are not the last.
    news: u32,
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
    looks: Looks,
    /// A fetch, pull, push or clone: its latest progress.
    pub busy: Option<String>,
    cancel: Arc<AtomicBool>,
    pub message: Entity<Input>,
    amend: bool,
    committing: bool,
    /// Lines each change adds and removes.
    counts: Arc<Counts>,
    /// What was decided about files in conflict, and is not in them yet.
    pub(crate) decided: HashMap<String, Merge>,
    /// The message git had for the merge.
    prepared: Option<String>,
    /// In the panel only its name is there, if it is one of several.
    folded: bool,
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
    /// Between two parts.
    Gap,
    Head(Part, usize),
    File(Part, String, Change),
    /// Nothing is staged, though something is changed.
    NoneStaged,
}

impl Git {
    pub fn new(folder: PathBuf, t: Theme, cx: &mut Context<Workspace>) -> Self {
        let message = cx.new(|cx| Input::new("What did you change, and why?", true, t, cx));
        let events = cx.subscribe(&message, |this, message, e, cx| {
            // ⌘↩ in the message: of this repository, whichever is shown.
            let of = this.git.find(|g| g.message == message);
            if let (InputEvent::Enter, Some(id)) = (e, of) {
                this.at_repo(id, |this| this.commit_now(cx));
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
            looks: Looks::default(),
            busy: None,
            cancel: Arc::default(),
            message,
            amend: false,
            committing: false,
            counts: Arc::default(),
            decided: HashMap::new(),
            prepared: None,
            folded: false,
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
        let changed = !changes.is_empty();
        let parts = [
            (Part::Conflicts, conflicts),
            (Part::Staged, staged),
            (Part::Changes, changes),
        ];
        let mut rows = Vec::new();
        for (part, files) in parts {
            // What goes into the commit is a place that is always there.
            let none = part == Part::Staged && changed && files.is_empty();
            if files.is_empty() && !none {
                continue;
            }
            if !rows.is_empty() {
                rows.push(Row::Gap);
            }
            rows.push(Row::Head(part, files.len()));
            rows.extend(files);
            if none {
                rows.push(Row::NoneStaged);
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

    #[cfg(test)]
    pub fn git_folded(&self, id: u64) -> bool {
        self.git.iter().any(|(i, g)| i == id && g.folded)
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

    /// What a repository is called: with several folders open, as its folder is in the list of
    /// files. Worktrees of several may well be in folders of one name.
    pub fn repo_name(&self, g: &Git) -> String {
        let places = self.index.places();
        let place = places.of(&g.folder).filter(|_| places.many());
        place.map_or_else(|| g.name(), |p| p.name.clone())
    }

    pub fn count_changes(&self) -> usize {
        self.git.iter().map(|(_, g)| g.changes.len()).sum()
    }

    /// The changed files of all repositories, as each calls them: so do notes.
    pub fn changed_files(&self) -> Vec<String> {
        let all = self.git.iter().filter_map(|(_, g)| g.status.as_ref());
        let all = all.flat_map(|s| &s.entries);
        all.map(|e| e.path.clone()).collect()
    }

    /// Runs `work` after the git work already waiting, then `done` in this window.
    pub fn git_job<T: Send + 'static>(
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
    pub fn git_op(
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

    /// Something in the open folders is not as it was.
    pub fn git_changed(&mut self, paths: &[Option<PathBuf>], cx: &mut Context<Self>) {
        for path in paths {
            // What git itself did may be about any of them.
            let Some(path) = path else {
                for (_, g) in self.git.iter_mut() {
                    g.looks.changed(Some(Due::GIT.into()));
                }
                continue;
            };
            let Some(id) = self.repo_of(path) else {
                continue;
            };
            self.at_repo(id, |this| {
                // Many at once: then it is all of them.
                if !this.git.looks.all_due() {
                    let rel = this.git.repo.as_ref().and_then(|r| r.rel(path));
                    this.git.looks.changed(rel);
                }
            });
        }
        for id in self.git.ids() {
            self.at_repo(id, |this| this.look_at_git(cx));
        }
    }

    /// Anything may have changed, which nobody asked about.
    pub fn git_unsure(&mut self, cx: &mut Context<Self>) {
        for id in self.git.ids() {
            self.at_repo(id, |this| {
                this.git.looks.changed(None);
                this.look_at_git(cx);
            });
        }
    }

    /// Looks at all repositories again.
    pub fn refresh_git(&mut self, cx: &mut Context<Self>) {
        for id in self.git.ids() {
            self.at_repo(id, |this| this.refresh_status(cx));
        }
    }

    fn refresh_status(&mut self, cx: &mut Context<Self>) {
        self.git.looks.ask();
        self.look_at_git(cx);
    }

    fn look_at_git(&mut self, cx: &mut Context<Self>) {
        if self.git.repo.is_none() {
            return;
        }
        let due = match self.git.looks.next(Instant::now()) {
            Next::Nothing => return,
            Next::Wait(rest) => {
                let id = self.git.id();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(rest).await;
                    let _ = this.update(cx, |this, cx| {
                        this.at_repo(id, |this| {
                            this.git.looks.woke();
                            this.look_at_git(cx);
                        });
                    });
                })
                .detach();
                return;
            }
            Next::Look(due) => due,
        };
        // Only for the panel: they take longer than all the rest.
        let counts = (self.section == Section::Git).then(|| self.git.counts.clone());
        self.git_job(
            move |repo| {
                let start = Instant::now();
                let status = repo.look(&due);
                let took = start.elapsed();
                let counts = status.as_ref().ok().zip(counts);
                let counts = counts.map(|(s, c)| c.follow(repo, s));
                (status, took, counts)
            },
            |this, (status, took, counts), _, cx| {
                if let Some(counts) = counts {
                    this.git.counts = Arc::new(counts);
                }
                this.git.looks.done(took, Instant::now());
                match status {
                    Ok(s) => this.on_status(s, cx),
                    Err(e) => this.warn(format!("Git: {e}"), cx),
                }
                this.look_at_git(cx);
            },
            cx,
        );
    }

    fn on_status(&mut self, status: Status, cx: &mut Context<Self>) {
        let changed = self.git.status.as_ref() != Some(&status);
        self.git.decided.retain(|p, _| status.clash(p).is_some());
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
        self.prepare_message(cx);
        let editors: Vec<_> = self.editors().cloned().collect();
        let id = self.git.id();
        for e in editors {
            let path = e.read(cx).path().cloned();
            if path.and_then(|p| self.repo_of(&p)) == Some(id) {
                self.load_base(&e, cx);
            }
        }
        let is_it = |d: &DiffView| {
            let one = matches!(d.target, DiffTarget::File { .. } | DiffTarget::Conflicts(_));
            d.repo == id && one
        };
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
        if diff.places.is_some() {
            return diff.abs(path);
        }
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
}
