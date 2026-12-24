//! Branches, stashes, worktrees and blame lines.

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// Short name: `main`, `origin/main`.
    pub name: String,
    pub remote: bool,
    /// Checked out in this work tree.
    pub head: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// The upstream was deleted on the remote.
    pub gone: bool,
    /// Commit time of the tip, seconds since the epoch.
    pub time: i64,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    /// `stash@{0}`.
    pub name: String,
    pub time: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    pub bare: bool,
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    pub short: String,
    pub author: String,
    pub time: i64,
    pub summary: String,
    /// Not committed yet (a work-tree change).
    pub uncommitted: bool,
}

impl BlameLine {
    /// A line that is in no commit.
    pub fn uncommitted() -> Self {
        Self {
            short: super::short(&"0".repeat(40)).to_string(),
            author: "You".into(),
            time: 0,
            summary: String::new(),
            uncommitted: true,
        }
    }
}

/// Who wrote each line of a file as last committed. The default is a file in no commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blame {
    /// The commit that was looked at.
    pub commit: Option<String>,
    /// The file there, with `\n` line ends.
    pub text: String,
    pub lines: Vec<BlameLine>,
}

impl Blame {
    /// Who wrote each line of the file as it is now, saved or not.
    pub fn of(&self, text: &str) -> Vec<BlameLine> {
        let kept = hefest_diff::kept_lines(&self.text, &text.replace("\r\n", "\n"));
        let line = |at: Option<usize>| self.lines.get(at?).cloned();
        let lines = kept.into_iter().map(line);
        lines
            .map(|l| l.unwrap_or_else(BlameLine::uncommitted))
            .collect()
    }
}
