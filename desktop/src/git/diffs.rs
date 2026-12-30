//! Differences and the history in tabs of their own.

use std::path::PathBuf;

use std::path::Path;

use gpui::{Context, Entity, Window, prelude::*};
use hefest_core::DiffTarget;
use hefest_core::config::DiffConfig;
use hefest_core::model::files::Places;
use hefest_core::model::git::{Side, Status};
use hefest_editor::merge::InMerge;
use hefest_editor::review::ReviewFile;
use hefest_git::{GitError, Repo, TreeDiff};

use crate::panes::Item;
use crate::views::diff::{Content, DiffEvent, DiffView, Land};
use crate::views::log::{LogEvent, LogView, PAGE};
use crate::workspace::Workspace;

/// What a worktree changed; or all of `all`, in one, with the files as they are called there.
fn diff_of(
    folder: &Path,
    all: Option<(Vec<PathBuf>, Places)>,
    known: &[(PathBuf, Status)],
) -> Result<Option<Result<TreeDiff, GitError>>, GitError> {
    let diff = |repo: &Repo| {
        let status = known.iter().find(|(dir, _)| dir == repo.workdir());
        status.map_or_else(|| repo.tree_diff(), |(_, s)| repo.tree_diff_of(s.clone()))
    };
    let Some((all, places)) = all else {
        return Ok(Repo::discover_as(folder, false)?.map(|r| diff(&r)));
    };
    let (mut files, mut titles) = (Vec::new(), Vec::new());
    for folder in all {
        let Some(repo) = Repo::discover_as(&folder, false)? else {
            continue;
        };
        let mut d = match diff(&repo) {
            Ok(d) => d,
            Err(e) => return Ok(Some(Err(e))),
        };
        let named = |path: &str| places.show(&repo.abs(path));
        for f in &mut d.files {
            (f.old_path, f.new_path) = (named(&f.old_path), named(&f.new_path));
        }
        files.append(&mut d.files);
        if !titles.contains(&d.title) {
            titles.push(d.title);
        }
    }
    let title = titles.join("; ");
    Ok((!titles.is_empty()).then_some(Ok(TreeDiff { title, files })))
}

impl Workspace {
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
            (
                DiffTarget::File { .. } | DiffTarget::Conflicts(_),
                DiffTarget::File { .. } | DiffTarget::Conflicts(_),
            )
            | (DiffTarget::Commit(_), DiffTarget::Commit(_))
            | (DiffTarget::Tree(_), DiffTarget::Tree(_)) => true,
            (a, b) => a == b,
        };
        let id = self.git.id();
        // What one is writing stays where it is.
        let fits = |d: &DiffView| fits(&d.target) && (!d.is_editing() || d.target == target);
        let open = self.items().find_map(|i| match i {
            Item::Diff(d) if fits(d.read(cx)) => Some(d.clone()),
            _ => None,
        });
        if let Some(view) = open {
            view.update(cx, |v, cx| {
                v.repo = id;
                v.aim(target, land, cx);
            });
            self.load_diff(&view, cx);
            self.show(&Item::Diff(view), window, cx);
            return;
        }
        let view = self.lone_diff(target, window, cx);
        self.load_diff(&view, cx);
        let pane = self.main_pane();
        self.add(Item::Diff(view), pane, window, cx);
    }

    /// One that is not in a tab yet, and has nothing to show.
    pub fn lone_diff(
        &mut self,
        target: DiffTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<DiffView> {
        let (theme, style) = (self.theme, self.diff_style());
        let folder = match &target {
            DiffTarget::Tree(folder) => self.repo_of(folder),
            _ => None,
        };
        let id = folder.unwrap_or(self.git.id());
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
        view
    }

    pub fn load_diff(&mut self, view: &Entity<DiffView>, cx: &mut Context<Self>) {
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
                DiffTarget::Conflicts(path) => match r.in_conflict(&path) {
                    Ok(Some(file)) => Content::Conflicts(InMerge::new(file)),
                    Ok(None) => Content::Resolved,
                    Err(e) => Content::Error(e.to_string()),
                },
            },
            move |this, content, _, cx| {
                let all = this.git.status.as_ref().map(|s| s.diffs());
                let id = this.git.id();
                let decided = match &asked {
                    DiffTarget::Conflicts(path) => this.git.decided.get(path).cloned(),
                    _ => None,
                };
                view.update(cx, |v, cx| {
                    // It may show something else by now.
                    if v.target == asked && v.repo == id {
                        v.place = all.and_then(|all| {
                            Some((all.iter().position(|d| *d == asked)? + 1, all.len()))
                        });
                        cx.notify();
                        v.show(content, cx);
                        if let Some(old) = decided {
                            v.follow_merge(&old, cx);
                        }
                    }
                });
            },
            cx,
        );
    }

    /// The folders of all repositories, if this is where they are open together: what is said of
    /// the main one is then said of all.
    pub fn all_repos(&self, folder: &Path) -> Option<(Vec<PathBuf>, Places)> {
        let several = self.root.as_deref() == Some(folder) && self.repos().count() > 1;
        several.then(|| {
            let all = self.repos().map(|(_, g)| g.folder.clone());
            (all.collect(), self.index.places().clone())
        })
    }

    /// Of any worktree: it need not be in the repository that is open.
    fn load_tree_diff(&mut self, folder: PathBuf, view: Entity<DiffView>, cx: &mut Context<Self>) {
        let asked = DiffTarget::Tree(folder.clone());
        let all = self.all_repos(&folder);
        let places = all.as_ref().map(|(_, places)| places.clone());
        self.job(
            // Looking is all this does, for which nobody has to be trusted.
            move || match diff_of(&folder, all, &[]) {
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
                        v.places = places;
                        v.show(content, cx);
                    }
                });
            },
            cx,
        );
    }

    /// These worktrees are not as they were: their diffs that are open follow.
    pub fn reload_tree_diffs(&mut self, changed: &[PathBuf], cx: &mut Context<Self>) {
        let one = |p: &PathBuf| match self.all_repos(p) {
            Some((all, _)) => all.iter().any(|f| changed.contains(f)),
            None => changed.contains(p),
        };
        let is_it = |t: &DiffTarget| matches!(t, DiffTarget::Tree(p) if one(p));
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
                let (file, text, done) = (path.clone(), text.clone(), *done);
                if done {
                    self.resolve(view, path, move |r| r.resolve(&file, &text), cx);
                } else {
                    let said = format!("Saved {path}. Some of its conflicts are left.");
                    self.git_op(said, move |r| r.write_file(&file, &text), cx);
                }
            }
            DiffEvent::Decided => {
                if let Some(m) = view.read(cx).merge().filter(|m| m.is_touched()) {
                    self.git.decided.insert(m.path.clone(), m.clone());
                } else if let DiffTarget::Conflicts(path) = &view.read(cx).target {
                    self.git.decided.remove(path);
                }
            }
            DiffEvent::Take(path, side) => {
                let (file, side) = (path.clone(), *side);
                self.resolve(view, path, move |r| r.take(&file, side), cx);
            }
            DiffEvent::MarkResolved(path) => {
                let file = path.clone();
                self.resolve(view, path, move |r| r.mark_resolved(&[&file]), cx);
            }
            DiffEvent::Unresolve(path) => self.unresolve(path.clone(), cx),
            DiffEvent::Edit(n, text) => {
                let DiffTarget::Conflicts(path) = view.read(cx).target.clone() else {
                    return;
                };
                if let Some(editor) = self.scratch_editor(&path, text, cx) {
                    view.update(cx, |v, cx| v.begin_edit(*n, editor, window, cx));
                }
            }
            DiffEvent::Help(path) => self.ask_to_resolve(vec![path.clone()], window, cx),
            DiffEvent::Whole { path, stage } => {
                // Where to go once this one is not there any more.
                let from = view.read(cx).target.clone();
                let status = self.git.status.as_ref();
                let next = status.and_then(|s| s.next_diff(&from, true));
                let (file, stage) = (path.clone(), *stage);
                let op = move |r: &Repo| match stage {
                    true => r.stage(&[&file]),
                    false => r.unstage(&[&file]),
                };
                self.git_op(String::new(), op, cx);
                let same = |t: &DiffTarget| matches!(t, DiffTarget::File { staged, .. } if *staged != stage);
                if let Some(next) = next.filter(same) {
                    self.open_diff(next, window, cx);
                }
            }
            DiffEvent::Comment { about, label, at } => {
                // Whoever wrote it knows best.
                let tree =
                    matches!(&view.read(cx).target, DiffTarget::Tree(f) if *f == self.home());
                let path = about.strip_prefix('@').filter(|_| tree);
                let path = path.map(|p| p.rsplit_once('#').map_or(p, |(p, _)| p));
                let author = path.and_then(|p| self.author_of(p));
                let about = match about.strip_prefix('@') {
                    // It ends with the lines, as in `src/a.rs#L2`.
                    Some(path) => format!("@{}", self.mention_of_diff(view.read(cx), path)),
                    None => about.clone(),
                };
                self.ask_comment(about, label.clone(), *at, window, cx);
                if let (Some(c), Some(id)) = (&mut self.comment, author) {
                    c.to = Some(id);
                }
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
                let tree = view.read(cx).abs(path);
                if let Some(path) = tree.or_else(|| Some(self.git.repo.as_ref()?.abs(path))) {
                    self.push_nav(cx);
                    self.open_at(&path, *line, 0, window, cx);
                }
            }
        }
    }

    pub fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.put_away(cx);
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
}
