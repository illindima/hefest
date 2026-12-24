//! What goes on in every worktree of a repository, next to the branch they all go into.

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
    pub trees: Vec<TreeState>,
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
        }
    }

    /// The branch, or the commit where there is none.
    pub fn name(&self) -> String {
        let at = || format!("at {}", super::short(&self.tree.head));
        self.tree.branch.clone().unwrap_or_else(at)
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
}
