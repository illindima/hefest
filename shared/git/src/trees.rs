//! The worktrees of a repository side by side: what each one changed since it left the base
//! branch, and making, merging and removing them.
//!
//! This is looked at again every few seconds, so what follows from two commits is kept, and
//! the rest is read in-process. Files are read like everywhere else: links are not followed,
//! and nothing the repository names is run.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use hefest_core::model::git::{Change, RepoTrees, Status, TreeFile, TreeState, Worktree};
use hefest_diff::{DEFAULT_CONTEXT, FileDiff, FilePatch, FileStatus, diff, is_binary};

use crate::{GitError, Repo, Result, Version, dunce_canonical};

/// Files not committed whose lines are counted, in one worktree. The others are only listed.
const COUNTED: usize = 300;
/// Worktrees looked through for changes of one file.
const LOOKED: usize = 30;
/// Commits before the last one that are named.
const EARLIER: usize = 3;

/// What a worktree committed since it left the base.
#[derive(Debug, Clone, Default)]
struct Committed {
    /// Where it left the base.
    from: Option<String>,
    ahead: u32,
    behind: u32,
    files: Vec<TreeFile>,
    summary: String,
    time: i64,
    author: String,
    earlier: Vec<String>,
    clashes: Option<Vec<String>>,
}

/// Looks at worktrees, and remembers what cannot change.
#[derive(Debug, Default)]
pub struct Trees {
    /// By the commit of a worktree, the base's, and whether the repository is trusted.
    known: HashMap<(String, Option<String>, bool), Committed>,
}

/// Everything a worktree changed, to be read like a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeDiff {
    /// `fix-login, compared with main`
    pub title: String,
    pub files: Vec<FilePatch>,
}

/// Whether a folder is a worktree that was made beside a repository, which its `.git` file says.
/// That of a submodule says something else. Quick enough to ask at any time.
pub fn is_linked(folder: &Path) -> bool {
    let file = folder.join(".git");
    let small = |m: std::fs::Metadata| m.is_file() && m.len() < 64 * 1024;
    if !file.symlink_metadata().is_ok_and(small) {
        return false;
    }
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let dir = text.lines().find_map(|l| l.strip_prefix("gitdir:"));
    let kind = dir.and_then(|d| Path::new(d.trim()).parent()?.file_name());
    kind.is_some_and(|k| k == "worktrees")
}

impl Trees {
    /// The same for the repository in `root`, with a memory that others may be using. `trusted`:
    /// see [`Repo::discover_as`].
    pub fn look_at(
        root: &Path,
        trusted: bool,
        memory: &Mutex<Trees>,
    ) -> std::result::Result<RepoTrees, String> {
        let repo = Repo::discover_as(root, trusted).map_err(|e| e.to_string())?;
        let repo = repo.ok_or("there is no repository any more")?;
        let mut memory = memory.lock().unwrap_or_else(|e| e.into_inner());
        memory.look(&repo).map_err(|e| e.to_string())
    }

    pub fn look(&mut self, repo: &Repo) -> Result<RepoTrees> {
        let all = repo.worktrees()?;
        let Some(first) = all.first() else {
            return Ok(RepoTrees::default());
        };
        let first_path = first.path.clone();
        let root = repo.main_tree()?;
        let base = repo.base_branch(first)?;
        let tip = match &base {
            Some(b) => repo.tip(b)?,
            None => None,
        };
        let mut used = Vec::new();
        let mut trees = Vec::new();
        for (i, tree) in all.into_iter().enumerate().filter(|(_, t)| !t.bare) {
            let mut state = TreeState::new(tree, i == 0);
            match repo.sibling(&state.tree.path) {
                Ok(own) => {
                    let head = own.head_commit();
                    state.tree.head = head.clone().unwrap_or_default();
                    // The base itself is only compared with its last commit.
                    let on_base = state.tree.branch.is_some() && state.tree.branch == base;
                    let to = if on_base { None } else { tip.clone() };
                    state.compared = on_base || to.is_some();
                    let key = (state.tree.head.clone(), to, own.cli().trusted());
                    let known = match self.known.get(&key) {
                        Some(known) => Ok(known.clone()),
                        None => own.committed(head.as_deref(), key.1.as_deref()),
                    };
                    // One that is damaged does not hide the others.
                    match known.and_then(|k| own.fill(&mut state, &k, own.status()?).map(|()| k)) {
                        Ok(known) => {
                            self.known.insert(key.clone(), known);
                        }
                        Err(e) => state.gone = Some(e.to_string()),
                    }
                    used.push(key);
                }
                Err(e) => state.gone = Some(e.to_string()),
            }
            trees.push(state);
        }
        // Other repositories are looked at with the same memory, so it is only kept small.
        if self.known.len() > 500 {
            self.known.retain(|k, _| used.contains(k));
        }
        let name = first_path.file_name().unwrap_or(root.as_os_str());
        Ok(RepoTrees {
            name: name.to_string_lossy().into_owned(),
            root,
            base,
            remote: !repo.local().remote_names().is_empty(),
            trees,
        })
    }
}

/// Another worktree that changed the same file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elsewhere {
    /// Its branch, or the commit where there is none.
    pub name: String,
    pub path: PathBuf,
    pub uncommitted: bool,
}

/// What [`Repo::tree_for`] found or made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeFor {
    pub path: PathBuf,
    /// Made now, on a branch that begins at the base: all in it is what the repository had, so
    /// who trusts that trusts this. Anybody may have written what is in another one.
    pub begun: bool,
}

impl Repo {
    /// Another worktree of this repository, trusted like this one. The list of them is the
    /// repository's own, and could name any folder: one of another repository is refused.
    fn sibling(&self, path: &Path) -> Result<Repo> {
        let none = || GitError::Failed("its folder is not there".into());
        if !path.is_dir() {
            return Err(none());
        }
        let other = Repo::discover_as(path, self.cli().trusted())?.ok_or_else(none)?;
        if other.shared_dir() == self.shared_dir() && other.workdir() == dunce_canonical(path) {
            return Ok(other);
        }
        Err(GitError::Failed("it belongs to another repository".into()))
    }

    /// The worktree a repository is known by: the main one, or the first of a bare one.
    pub fn main_tree(&self) -> Result<PathBuf> {
        let all = self.worktrees()?;
        let first = all.into_iter().find(|w| !w.bare);
        Ok(first.map_or(self.workdir().to_path_buf(), |w| dunce_canonical(&w.path)))
    }

    /// Where the worktrees of a repository keep what they share.
    pub fn shared_dir(&self) -> PathBuf {
        dunce_canonical(self.local().common_dir())
    }

    /// The branch work goes into: what the remote says, a usual name, or what is checked out
    /// in the main worktree.
    fn base_branch(&self, main: &Worktree) -> Result<Option<String>> {
        let repo = self.local();
        let is = |name: &str| repo.find_reference(&format!("refs/heads/{name}")).is_ok();
        let remote = repo.find_reference("refs/remotes/origin/HEAD").ok();
        let remote = remote.and_then(|r| match r.target() {
            gix::refs::TargetRef::Symbolic(to) => {
                let to = to.as_bstr().to_string();
                to.strip_prefix("refs/remotes/origin/").map(str::to_string)
            }
            gix::refs::TargetRef::Object(_) => None,
        });
        let usual = ["main", "master", "trunk"].map(str::to_string);
        let mut names = remote.into_iter().chain(usual);
        Ok(names.find(|n| is(n)).or_else(|| main.branch.clone()))
    }

    /// The worktrees that changed `rel`, too, in ways this one does not have: in a commit since
    /// the two parted, or not committed yet. What the base branch got since is not news.
    pub fn also_changed(&self, rel: &str) -> Result<Vec<Elsewhere>> {
        let all = self.worktrees()?;
        let Some(first) = all.first() else {
            return Ok(Vec::new());
        };
        let base = self.base_branch(first)?;
        let here = self.head_commit();
        let ours = [
            self.read(rel, Version::Head)?,
            self.read(rel, Version::Worktree)?,
        ];
        let others = all.iter().filter(|w| !w.bare).filter_map(|w| {
            let other = self.sibling(&w.path).ok()?;
            (other.workdir() != self.workdir()).then_some((w, other))
        });
        let mut out = Vec::new();
        for (tree, other) in others.take(LOOKED) {
            let head = other.read(rel, Version::Head)?;
            let now = other.read(rel, Version::Worktree)?;
            // Line endings may differ without a change, which only the status knows.
            let differs = now != head && !ours.contains(&now);
            let uncommitted = differs && other.status()?.entries.iter().any(|e| e.path == rel);
            let on_base = tree.branch.is_some() && tree.branch == base;
            let committed = !uncommitted && !on_base && !ours.contains(&head) && {
                let there = other.head_commit();
                let parted = match here.as_deref().zip(there.as_deref()) {
                    Some((a, b)) => self.cli().run(["merge-base", a, b]).ok(),
                    None => None,
                };
                match parted {
                    Some(at) => self.at_commit(at.trim(), rel)? != head,
                    None => true,
                }
            };
            if uncommitted || committed {
                out.push(Elsewhere {
                    name: TreeState::new(tree.clone(), false).name(),
                    path: tree.path.clone(),
                    uncommitted,
                });
            }
        }
        Ok(out)
    }

    /// The bytes of `rel` in a commit; `None` when it is not there.
    fn at_commit(&self, commit: &str, rel: &str) -> Result<Option<Vec<u8>>> {
        let repo = self.local();
        let id = gix::ObjectId::from_hex(commit.as_bytes()).map_err(GitError::gix)?;
        let commit = repo.find_commit(id).map_err(GitError::gix)?;
        let tree = commit.tree().map_err(GitError::gix)?;
        let Some(entry) = tree.lookup_entry_by_path(rel).map_err(GitError::gix)? else {
            return Ok(None);
        };
        if !entry.mode().is_blob() {
            return Ok(None);
        }
        let object = entry.object().map_err(GitError::gix)?;
        Ok(Some(object.data.clone()))
    }

    fn tip(&self, branch: &str) -> Result<Option<String>> {
        let repo = self.local();
        let Ok(mut found) = repo.find_reference(&format!("refs/heads/{branch}")) else {
            return Ok(None);
        };
        let id = found.peel_to_id().map_err(GitError::gix)?;
        Ok(Some(id.to_string()))
    }

    fn committed(&self, head: Option<&str>, base: Option<&str>) -> Result<Committed> {
        let Some(head) = head else {
            return Ok(Committed::default());
        };
        let mut out = Committed {
            from: Some(head.to_string()),
            ..Committed::default()
        };
        if let Some(c) = self.log(0, 1, false)?.into_iter().next() {
            (out.summary, out.time, out.author) = (c.summary, c.time, c.author);
        }
        let Some(base) = base.filter(|b| *b != head) else {
            return Ok(out);
        };
        let range = format!("{base}...{head}");
        let counts = self
            .cli()
            .run(["rev-list", "--left-right", "--count", &range])?;
        let mut counts = counts.split_whitespace().map(|n| n.parse().unwrap_or(0));
        out.behind = counts.next().unwrap_or(0);
        out.ahead = counts.next().unwrap_or(0);
        if out.ahead > 1 {
            let n = EARLIER.min(out.ahead as usize - 1);
            let max = format!("--max-count={n}");
            let range = format!("{base}..{head}");
            let args = [
                "log",
                "--skip=1",
                &max,
                "--format=%s",
                "--date-order",
                &range,
            ];
            out.earlier = self.cli().run(args)?.lines().map(str::to_string).collect();
        }
        out.clashes = self.clashes(base, head, out.ahead, out.behind);
        // Histories that never met have no such commit: then all of it is new.
        let from = self.cli().run(["merge-base", base, head]).ok();
        let from = from.map(|f| f.trim().to_string()).filter(|f| !f.is_empty());
        out.from = from;
        if let Some(from) = &out.from {
            let list = |what| {
                self.cli().run([
                    "diff-tree",
                    "-r",
                    "-M",
                    "-z",
                    "--no-ext-diff",
                    what,
                    from,
                    head,
                ])
            };
            out.files = parse_files(&list("--numstat")?, &list("--name-status")?);
        }
        Ok(out)
    }

    /// The files that would conflict if `head` were merged into `base`. Nothing in the folders
    /// is touched. None: that cannot be said.
    fn clashes(&self, base: &str, head: &str, ahead: u32, behind: u32) -> Option<Vec<String>> {
        if ahead == 0 || behind == 0 {
            // One already has all of the other.
            return Some(Vec::new());
        }
        // The repository's settings may name a program to merge with.
        if !self.cli().trusted() {
            return None;
        }
        let args = [
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
        ];
        let mut cmd = self.cli().command(args);
        let out = cmd.args([base, head]).output().ok()?;
        // Git before 2.38 does not know this, and ends with another code.
        match out.status.code()? {
            0 => Some(Vec::new()),
            1 => {
                let text = String::from_utf8_lossy(&out.stdout);
                // First the tree it made.
                let names = text.split('\0').skip(1).filter(|n| !n.is_empty());
                Some(names.map(str::to_string).collect())
            }
            _ => None,
        }
    }

    /// Adds what is in the folder now.
    fn fill(&self, state: &mut TreeState, known: &Committed, status: Status) -> Result<()> {
        (state.ahead, state.behind) = (known.ahead, known.behind);
        state.summary.clone_from(&known.summary);
        state.time = known.time;
        state.author.clone_from(&known.author);
        state.earlier.clone_from(&known.earlier);
        state.clashes.clone_from(&known.clashes);
        state.upstream.clone_from(&status.upstream);
        (state.to_push, state.to_pull) = (status.ahead, status.behind);
        state.operation = status.operation;
        state.conflicts = status.conflicts().count();
        state.uncommitted = status.entries.len();
        let written = status.entries.iter().take(COUNTED).filter_map(|e| {
            let about = self.abs(&e.path).symlink_metadata().ok()?;
            let since = about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            i64::try_from(since.as_secs()).ok()
        });
        state.edited = written.max();
        let mut files: BTreeMap<String, TreeFile> = BTreeMap::new();
        for f in &known.files {
            files.insert(f.path.clone(), f.clone());
        }
        for (i, e) in status.entries.iter().enumerate() {
            let renamed = [&e.staged, &e.unstaged].into_iter().find_map(|c| match c {
                Some(Change::Renamed { from }) => Some(from.clone()),
                _ => None,
            });
            // It may have been renamed in a commit already, or only now, or both.
            let before = files.remove(renamed.as_ref().unwrap_or(&e.path));
            let from = match before {
                Some(f) if f.status == FileStatus::Added => None,
                Some(f) => f.from.or(renamed),
                None => renamed,
            };
            let mut file = TreeFile {
                path: e.path.clone(),
                from,
                status: FileStatus::Modified,
                added: 0,
                removed: 0,
                uncommitted: true,
            };
            if i < COUNTED {
                let Some(patch) = self.patch(&file, known.from.as_deref()) else {
                    continue;
                };
                file.status = patch.status;
                (file.added, file.removed) = (patch.diff.added, patch.diff.removed);
            }
            files.insert(file.path.clone(), file);
        }
        state.files = files.into_values().collect();
        Ok(())
    }

    /// A file as it is in the folder, against the commit `from`. None: it is as it was there,
    /// and not only in its mode.
    fn patch(&self, file: &TreeFile, from: Option<&str>) -> Option<FilePatch> {
        let old_path = file.from.as_deref().unwrap_or(&file.path);
        let old = from.and_then(|c| self.read_at(c, old_path).ok()?);
        // Not a file (a repository in this one), too large, or not allowed to be read.
        let new = self.read(&file.path, Version::Worktree);
        let unread = new.is_err();
        let new = new.unwrap_or_default();
        let status = match (&old, &new) {
            _ if unread => FileStatus::Modified,
            (None, None) => return None,
            (None, Some(_)) => FileStatus::Added,
            (Some(_), None) => FileStatus::Deleted,
            (Some(_), Some(_)) if file.from.is_some() => FileStatus::Renamed,
            (Some(_), Some(_)) => FileStatus::Modified,
        };
        let (old, new) = (old.unwrap_or_default(), new.unwrap_or_default());
        let text = |b: &[u8]| (!is_binary(b)).then(|| String::from_utf8(b.to_vec()).ok())?;
        let texts = text(&old).zip(text(&new)).filter(|_| !unread);
        let mut patch = FilePatch {
            old_path: old_path.to_string(),
            new_path: file.path.clone(),
            status,
            binary: texts.is_none(),
            diff: FileDiff::default(),
            text: None,
        };
        if let Some((old, mut new)) = texts {
            // autocrlf: only the folder has CRLF.
            if !old.is_empty() && !old.contains('\r') {
                new = new.replace("\r\n", "\n");
            }
            patch.diff = diff(&old, &new, DEFAULT_CONTEXT);
            patch.text = Some(new);
        }
        Some(patch)
    }

    /// The bytes of a file in a commit.
    fn read_at(&self, commit: &str, rel: &str) -> Result<Option<Vec<u8>>> {
        let repo = self.local();
        let id = gix::ObjectId::from_hex(commit.as_bytes()).map_err(GitError::gix)?;
        let commit = repo.find_commit(id).map_err(GitError::gix)?;
        let tree = commit.tree().map_err(GitError::gix)?;
        let Some(entry) = tree.lookup_entry_by_path(rel).map_err(GitError::gix)? else {
            return Ok(None);
        };
        if !entry.mode().is_blob_or_symlink() {
            return Ok(None);
        }
        let object = entry.object().map_err(GitError::gix)?;
        Ok(Some(object.data.clone()))
    }

    /// Everything this worktree changed since it left the base, committed or not.
    pub fn tree_diff(&self) -> Result<TreeDiff> {
        self.tree_diff_of(self.status()?)
    }

    /// The same if the status is known, which takes longest in a large repository.
    pub fn tree_diff_of(&self, status: Status) -> Result<TreeDiff> {
        let all = self.worktrees()?;
        let first = all.first().ok_or_else(|| {
            GitError::Failed("git does not know this folder as a worktree".into())
        })?;
        let here = |w: &&Worktree| dunce_canonical(&w.path) == self.workdir();
        let tree = all.iter().find(here).unwrap_or(first).clone();
        let base = self.base_branch(first)?;
        let on_base = tree.branch.is_some() && tree.branch == base;
        let tip = match &base {
            Some(b) if !on_base => self.tip(b)?,
            _ => None,
        };
        let known = self.committed(self.head_commit().as_deref(), tip.as_deref())?;
        let mut state = TreeState::new(tree, false);
        self.fill(&mut state, &known, status)?;
        let title = match base {
            Some(b) if !on_base => format!("{}, compared with {b}", state.name()),
            _ => format!("{}, not committed", state.name()),
        };
        let files = state.files.iter();
        Ok(TreeDiff {
            title,
            files: files
                .filter_map(|f| self.patch(f, known.from.as_deref()))
                .collect(),
        })
    }

    /// Where a new worktree goes: beside the main one, `app.worktrees/fix-login`.
    pub fn new_tree_path(&self, branch: &str) -> Result<PathBuf> {
        let all = self.worktrees()?;
        let root = all.first().map_or(self.workdir(), |w| &w.path);
        let name = root.file_name().unwrap_or(root.as_os_str());
        let folder: String = branch
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || "-_.".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let folder = folder.trim_matches(['.', '-']);
        if folder.is_empty() {
            return Err(GitError::Failed(format!(
                "{branch} is no name for a branch"
            )));
        }
        let trees = format!("{}.worktrees", name.to_string_lossy());
        Ok(root.with_file_name(trees).join(folder))
    }

    /// This name for a branch, with a number if there is a branch or a folder of that name.
    pub fn free_branch(&self, name: &str) -> Result<String> {
        let mut out = name.to_string();
        for n in 2..100 {
            if self.tip(&out)?.is_none() && !self.new_tree_path(&out)?.exists() {
                return Ok(out);
            }
            out = format!("{name}-{n}");
        }
        Err(GitError::Failed(format!("There are many {name} already")))
    }

    /// Makes a worktree for a branch: a new one that starts at the base, or one there is.
    pub fn add_tree(&self, branch: &str) -> Result<PathBuf> {
        let branch = branch.trim();
        let path = self.new_tree_path(branch)?;
        if path.exists() {
            return Err(GitError::Failed(format!(
                "{} is there already",
                path.display()
            )));
        }
        let all = self.worktrees()?;
        let base = all.first().map(|w| self.base_branch(w)).transpose()?;
        let to = path.display().to_string();
        let known = self.tip(branch)?.is_some();
        let args = if known {
            vec!["worktree", "add", &to, branch]
        } else {
            let mut args = vec!["worktree", "add", "--no-track", "-b", branch, &to];
            args.extend(base.as_ref().and_then(|b| b.as_deref()));
            args
        };
        self.cli().run(args)?;
        Ok(dunce_canonical(&path))
    }

    /// The worktree with a branch of this kind, if there is one. Else a new one, on `branch`.
    /// Looking is allowed in a repository that is not trusted, making one is not.
    pub fn tree_for(&self, branch: &str, is_it: impl Fn(&str) -> bool) -> Result<TreeFor> {
        let mut all = self.worktrees()?.into_iter().skip(1);
        let found = all.find(|w| w.branch.as_deref().is_some_and(&is_it) && w.path.is_dir());
        if let Some(w) = found {
            let path = self.sibling(&w.path)?.workdir().to_path_buf();
            return Ok(TreeFor { path, begun: false });
        }
        let begun = self.tip(branch)?.is_none();
        let path = self.add_tree(branch)?;
        Ok(TreeFor { path, begun })
    }

    /// Merges a worktree's branch into the base, in the worktree that has the base. A merge
    /// that does not work out is taken back.
    pub fn merge_tree(&self, path: &Path) -> Result<String> {
        let all = self.worktrees()?;
        let no = |why: String| Err(GitError::Failed(why));
        let first = all.first().map(|w| self.base_branch(w)).transpose()?;
        let Some(base) = first.flatten() else {
            return no("there is no branch to merge into".into());
        };
        let Some(branch) = all
            .iter()
            .find(|w| w.path == path)
            .and_then(|w| w.branch.clone())
        else {
            return no("this worktree has no branch".into());
        };
        let Some(target) = all.iter().find(|w| w.branch.as_ref() == Some(&base)) else {
            return no(format!("check out {base} in one of the worktrees first"));
        };
        if branch == base {
            return no(format!("this is {base} itself"));
        }
        if !self.sibling(path)?.status()?.is_clean() {
            return no(format!("commit the changes in {branch} first"));
        }
        let into = self.sibling(&target.path)?;
        if into.status()?.operation.is_some() {
            return no(format!("finish what is going on in {base} first"));
        }
        let from = format!("refs/heads/{branch}");
        // Git's own message would have the whole name of the ref.
        let message = format!("Merge branch '{branch}'");
        if let Err(e) = into
            .cli()
            .run(["merge", "--no-edit", "-m", &message, &from])
        {
            let status = into.status()?;
            if status.operation.is_none() {
                return Err(e);
            }
            into.cli().run(["merge", "--abort"])?;
            return no(format!(
                "{branch} conflicts with {base}. Nothing was changed: merge {base} into {branch} there first"
            ));
        }
        Ok(format!("Merged {branch} into {base}"))
    }

    /// Removes a worktree and its branch. Without `force`, git refuses when something would be
    /// lost.
    pub fn remove_tree(&self, path: &Path, force: bool) -> Result<()> {
        let all = self.worktrees()?;
        let no = |why: &str| Err(GitError::Failed(why.into()));
        let Some(at) = all.iter().position(|w| w.path == path) else {
            return no("this worktree is not there any more");
        };
        if at == 0 {
            return no("this is the repository itself");
        }
        let tree = &all[at];
        // From the main one: this may be the worktree that goes.
        let main = self.sibling(&all[0].path)?;
        if !tree.path.exists() {
            // Only this one: others may be on a disk that is not connected.
            let path = path.display().to_string();
            return main.cli().run(["worktree", "remove", &path]).map(drop);
        }
        let base = main.base_branch(&all[0])?;
        let own = tree.branch.as_ref().filter(|b| Some(*b) != base.as_ref());
        if !force {
            let state = Trees::default().look(self)?;
            let kept = state.trees.iter().find(|t| t.tree.path == path);
            if let Some(why) = kept.and_then(|t| t.gone.as_ref()) {
                return no(&format!("it cannot be read: {why}"));
            }
            if !kept.is_some_and(TreeState::merged) {
                return no("it has work that is not merged");
            }
        }
        let path = path.display().to_string();
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&path);
        main.cli().run(args)?;
        match own {
            // All of it is in the base, or the user gave it up.
            Some(b) => main.delete_branch(b, true),
            None => Ok(()),
        }
    }
}

/// Reads `git diff-tree -z`, once with `--numstat` and once with `--name-status`.
fn parse_files(counts: &str, names: &str) -> Vec<TreeFile> {
    let mut lines = HashMap::new();
    let mut fields = counts.split('\0');
    while let Some(field) = fields.next().filter(|f| !f.is_empty()) {
        let mut parts = field.splitn(3, '\t');
        let mut count = || parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let both = (count(), count());
        // A rename has an empty name here, then the old one and the new one.
        let path = match parts.next() {
            Some("") => fields.nth(1),
            other => other,
        };
        lines.insert(path.unwrap_or_default(), both);
    }
    let mut files = Vec::new();
    let mut fields = names.split('\0');
    while let Some(kind) = fields.next().filter(|f| !f.is_empty()) {
        let status = match kind.as_bytes().first() {
            Some(b'A') => FileStatus::Added,
            Some(b'D') => FileStatus::Deleted,
            Some(b'R') => FileStatus::Renamed,
            Some(b'C') => FileStatus::Copied,
            _ => FileStatus::Modified,
        };
        let moved = matches!(status, FileStatus::Renamed | FileStatus::Copied);
        let from = if moved { fields.next() } else { None };
        let Some(path) = fields.next() else {
            break;
        };
        let (added, removed) = lines.get(path).copied().unwrap_or_default();
        files.push(TreeFile {
            path: path.to_string(),
            from: from.map(str::to_string),
            status,
            added,
            removed,
            uncommitted: false,
        });
    }
    files
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_worktree_is_told_from_a_submodule_and_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".git");
        assert!(!is_linked(dir.path()));
        let says = |text: &str| {
            std::fs::write(&file, text).unwrap();
            is_linked(dir.path())
        };
        assert!(says("gitdir: /w/app/.git/worktrees/fix\n"));
        assert!(says("gitdir: ../app.git/worktrees/fix"));
        assert!(!says("gitdir: ../.git/modules/fix\n") && !says("nothing"));
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(!is_linked(dir.path()));
    }

    #[test]
    fn counts_and_names_come_together() {
        let counts = "2\t1\ta b.txt\0-\t-\tpic.png\x003\t0\t\0old.rs\0new.rs\0";
        let names = "M\0a b.txt\0A\0pic.png\0R090\0old.rs\0new.rs\0";
        let files = parse_files(counts, names);
        let short: Vec<_> = files
            .iter()
            .map(|f| (f.path.as_str(), f.status, f.added, f.removed))
            .collect();
        assert_eq!(
            short,
            [
                ("a b.txt", FileStatus::Modified, 2, 1),
                ("pic.png", FileStatus::Added, 0, 0),
                ("new.rs", FileStatus::Renamed, 3, 0),
            ]
        );
        assert_eq!(files[2].from.as_deref(), Some("old.rs"));
        assert!(parse_files("", "").is_empty());
    }
}
