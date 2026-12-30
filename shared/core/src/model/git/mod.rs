//! Git as the domain sees it: status, commits, branches, diffs and the status bar summary.
//! Reading and changing a repository is the job of `hefest-git`; these are its answers.

use std::path::PathBuf;

/// What a diff pane shows. Paths are repo-relative and `/`-separated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffTarget {
    /// One file's unstaged (index → work tree) or staged (`HEAD` → index) changes.
    File { path: String, staged: bool },
    /// Everything a commit changed.
    Commit(String),
    /// Everything the worktree in this folder changed since it left the base branch.
    Tree(PathBuf),
    /// The merge conflicts in a file, to resolve hunk by hunk.
    Conflicts(String),
}

/// Branch and change counts for the status bar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitSummary {
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    /// Changed paths (staged, unstaged, untracked) and conflicts.
    pub changes: usize,
    pub conflicts: usize,
    /// "merging", "rebasing", … when an operation is in progress.
    pub operation: Option<String>,
    /// A fetch/pull/push/clone running: its latest progress line.
    pub busy: Option<String>,
}

mod diff;
mod log;
mod refs;
mod status;
mod trees;

pub use diff::{CommitInfo, FileDiffView, PickedLine, Side};
pub use log::{Commit, GraphBuilder};
pub use refs::{Blame, BlameLine, Branch, LineStory, Stash, Worktree};
pub use status::{
    Change, Clash, Entry, Head, InConflict, LineCounts, Merging, Operation, Status, Taken,
};
pub use trees::{RepoTrees, TreeFile, TreeState, home_of};

/// Short form of an object id.
pub fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}
