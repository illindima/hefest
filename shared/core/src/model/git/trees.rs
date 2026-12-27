//! What goes on in every worktree of a repository, next to the branch they all go into.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use hefest_diff::FileStatus;

use super::{Operation, Worktree};

/// A repository and its worktrees, the main one first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoTrees {
    /// The name of the main worktree's folder.
    pub name: String,
    /// The main worktree.
    pub root: PathBuf,
    /// The branch the work of the others goes into: `main`.
    pub base: Option<String>,
    /// It has a remote to publish branches to.
    pub remote: bool,
    pub trees: Vec<TreeState>,
}

/// Files that a worktree and another one both changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap {
    /// The other worktree.
    pub with: String,
    pub files: Vec<String>,
}

impl Overlap {
    /// `total.ts is also changed in fix-login`
    pub fn says(&self) -> String {
        let name = |p: &String| p.rsplit('/').next().unwrap_or(p).to_string();
        match self.files.as_slice() {
            [one] => format!("{} is also changed in {}", name(one), self.with),
            all => format!("{} files are also changed in {}", all.len(), self.with),
        }
    }
}

impl RepoTrees {
    pub fn on_base(&self, tree: &TreeState) -> bool {
        tree.tree.branch.is_some() && tree.tree.branch == self.base
    }

    /// The files a worktree has in common with the others: who merges second may have to sort
    /// that out.
    pub fn overlaps(&self, tree: &TreeState) -> Vec<Overlap> {
        let own: HashSet<&str> = tree.files.iter().map(|f| f.path.as_str()).collect();
        let others = self.trees.iter().filter(|t| t.tree.path != tree.tree.path);
        let both = others.map(|t| {
            let files = t.files.iter().map(|f| &f.path);
            Overlap {
                with: t.name(),
                files: files
                    .filter(|p| own.contains(p.as_str()))
                    .cloned()
                    .collect(),
            }
        });
        both.filter(|o| !o.files.is_empty()).collect()
    }

    /// `2 ahead, 1 behind main`. Nothing on the base itself.
    pub fn stands(&self, tree: &TreeState) -> Option<String> {
        let base = self.base.as_ref().filter(|_| tree.compared)?;
        if self.on_base(tree) || tree.gone.is_some() {
            return None;
        }
        Some(match (tree.ahead, tree.behind) {
            (0, 0) => format!("Level with {base}"),
            (a, 0) => format!("{a} ahead of {base}"),
            (0, b) => format!("{b} behind {base}"),
            (a, b) => format!("{a} ahead, {b} behind {base}"),
        })
    }

    /// How its branch stands to the one it is published as.
    pub fn published(&self, tree: &TreeState) -> Option<String> {
        if !self.remote || tree.gone.is_some() || tree.tree.branch.is_none() {
            return None;
        }
        let Some(up) = &tree.upstream else {
            return Some("Not published".into());
        };
        Some(match (tree.to_push, tree.to_pull) {
            (0, 0) => format!("Level with {up}"),
            (a, 0) => format!("{a} to push"),
            (0, b) => format!("{b} to pull"),
            (a, b) => format!("{a} to push, {b} to pull"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeState {
    pub tree: Worktree,
    /// The one the repository was made with, which cannot be removed.
    pub main: bool,
    /// Its folder is no longer there, or cannot be read: why.
    pub gone: Option<String>,
    /// `ahead` and `behind` are known: it is the base, or there is one to compare it with.
    pub compared: bool,
    /// Commits the base does not have, and those of the base it does not have.
    pub ahead: u32,
    pub behind: u32,
    /// All that is different from where it left the base, committed or not. On the base
    /// itself: what is not committed.
    pub files: Vec<TreeFile>,
    /// How many of them have changes that are in no commit.
    pub uncommitted: usize,
    pub conflicts: usize,
    pub operation: Option<Operation>,
    /// The last commit: its first line and time, seconds since the epoch.
    pub summary: String,
    pub time: i64,
    pub author: String,
    /// The first lines of the commits before it that the base does not have, a few of them.
    pub earlier: Vec<String>,
    /// The files that would conflict if its commits were merged into the base now. None: that
    /// is not known.
    pub clashes: Option<Vec<String>>,
    /// The branch it is published as, and the commits only one of the two has.
    pub upstream: Option<String>,
    pub to_push: u32,
    pub to_pull: u32,
    /// When one of its uncommitted files was last written, seconds since the epoch.
    pub edited: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeFile {
    pub path: String,
    /// Its name in the base, if it was another.
    pub from: Option<String>,
    pub status: FileStatus,
    pub added: u32,
    pub removed: u32,
    /// Some of it is in no commit.
    pub uncommitted: bool,
}

impl TreeState {
    pub fn new(tree: Worktree, main: bool) -> Self {
        Self {
            tree,
            main,
            gone: None,
            compared: false,
            ahead: 0,
            behind: 0,
            files: Vec::new(),
            uncommitted: 0,
            conflicts: 0,
            operation: None,
            summary: String::new(),
            time: 0,
            author: String::new(),
            earlier: Vec::new(),
            clashes: None,
            upstream: None,
            to_push: 0,
            to_pull: 0,
            edited: None,
        }
    }

    /// The branch, or the commit where there is none.
    pub fn name(&self) -> String {
        let at = || format!("at {}", super::short(&self.tree.head));
        self.tree.branch.clone().unwrap_or_else(at)
    }

    /// Whether merging it would go through, in words, and if so.
    pub fn merging(&self) -> Option<(String, bool)> {
        match self.clashes.as_deref()? {
            _ if self.ahead == 0 => None,
            [] => Some(("merges cleanly".into(), true)),
            [_] => Some(("1 file would conflict".into(), false)),
            all => Some((format!("{} files would conflict", all.len()), false)),
        }
    }

    /// Lines added and removed.
    pub fn lines(&self) -> (u32, u32) {
        let sum = |of: fn(&TreeFile) -> u32| self.files.iter().map(of).sum();
        (sum(|f| f.added), sum(|f| f.removed))
    }

    /// What the user is told before it is removed, and whether that takes force: work that is
    /// nowhere else, or may be, goes with it. `base` is the branch the work goes into.
    pub fn removing(&self, base: Option<&str>) -> (String, bool) {
        if self.gone.is_some() {
            let text = "It cannot be read. If its folder is gone already, git forgets it and its \
                        branch stays. Otherwise nothing is removed.";
            return (text.into(), false);
        }
        let own = self.tree.branch.as_deref().filter(|b| Some(*b) != base);
        let what = if own.is_some() {
            "Its folder and its branch are deleted"
        } else {
            "Its folder is deleted"
        };
        if self.merged() {
            let text = format!("{what}. All its work is in the main branch.");
            return (text, false);
        }
        let count = |n: usize, one: &str, more: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {more}")),
        };
        let commits = if self.compared {
            count(
                self.ahead as usize,
                "commit that is not merged",
                "commits that are not merged",
            )
        } else {
            let text = "every commit only it has (there is no main branch to compare it with)";
            Some(text.to_string())
        };
        let files = count(
            self.uncommitted,
            "changed file that is not committed",
            "changed files that are not committed",
        );
        let lost: Vec<String> = commits.into_iter().chain(files).collect();
        let text = format!(
            "{what}, and with that {}. This cannot be undone.",
            lost.join(" and ")
        );
        (text, true)
    }

    /// Whether removing it loses nothing.
    pub fn merged(&self) -> bool {
        self.gone.is_none() && self.compared && self.ahead == 0 && self.uncommitted == 0
    }
}

/// The worktree a folder is in: the innermost one, as they may lie in each other.
pub fn home_of<'a>(folder: &Path, trees: impl Iterator<Item = &'a Path>) -> Option<&'a Path> {
    let around = trees.filter(|t| folder.starts_with(t));
    around.max_by_key(|t| t.components().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_in_the_innermost_worktree() {
        let trees = ["/a/app", "/a/app/.claude/worktrees/x", "/a/app-2"].map(Path::new);
        let of = |p: &str| home_of(Path::new(p), trees.into_iter());
        assert_eq!(of("/a/app"), Some(trees[0]));
        assert_eq!(of("/a/app/src"), Some(trees[0]));
        assert_eq!(of("/a/app/.claude/worktrees/x/src"), Some(trees[1]));
        assert_eq!(of("/a/app-2"), Some(trees[2]));
        assert_eq!(of("/a"), None);
    }

    #[test]
    fn what_a_worktree_says_about_itself() {
        let tree = |name: &str, files: &[&str]| {
            let tree = Worktree {
                path: format!("/{name}").into(),
                branch: Some(name.into()),
                head: "abc".into(),
                bare: false,
                locked: false,
            };
            let mut s = TreeState::new(tree, name == "main");
            s.compared = true;
            let file = |p: &&str| TreeFile {
                path: p.to_string(),
                from: None,
                status: FileStatus::Modified,
                added: 1,
                removed: 0,
                uncommitted: false,
            };
            s.files = files.iter().map(file).collect();
            s
        };
        let mut login = tree("login", &["src/a.rs", "src/b.rs"]);
        (login.ahead, login.behind) = (2, 1);
        login.clashes = Some(vec!["src/a.rs".into()]);
        let mut repo = RepoTrees {
            base: Some("main".into()),
            remote: true,
            trees: vec![
                tree("main", &[]),
                login.clone(),
                tree("cart", &["src/b.rs"]),
            ],
            ..RepoTrees::default()
        };
        let says: Vec<_> = repo.overlaps(&login).iter().map(Overlap::says).collect();
        assert_eq!(says, ["b.rs is also changed in cart"]);
        assert!(repo.overlaps(&repo.trees[0]).is_empty());
        assert_eq!(
            repo.stands(&login).as_deref(),
            Some("2 ahead, 1 behind main")
        );
        assert_eq!(repo.stands(&repo.trees[0]), None);
        assert_eq!(
            login.merging(),
            Some(("1 file would conflict".into(), false))
        );
        assert_eq!(repo.published(&login).as_deref(), Some("Not published"));
        login.upstream = Some("origin/login".into());
        login.to_push = 3;
        assert_eq!(repo.published(&login).as_deref(), Some("3 to push"));
        repo.remote = false;
        assert_eq!(repo.published(&login), None);
    }
}
