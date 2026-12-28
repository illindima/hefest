//! Branches, stashes, worktrees and blame lines.

use std::path::PathBuf;
use std::sync::Arc;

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
    /// The commit's whole id, and the file and the line in it (1-based).
    pub oid: Arc<str>,
    pub path: Arc<str>,
    pub line: usize,
}

impl BlameLine {
    /// `Ada, 3d ago: Retry payments`. `now`: seconds since the epoch.
    pub fn note(&self, now: u64) -> String {
        if self.uncommitted {
            return "You, not committed yet".into();
        }
        format!("{}, {}: {}", self.author, self.age(now), self.summary)
    }

    pub fn age(&self, now: u64) -> String {
        let then = u64::try_from(self.time).unwrap_or(0);
        match now.saturating_sub(then) {
            0..60 => "just now".into(),
            _ => format!("{} ago", crate::model::agent::ago(then, now)),
        }
    }
}

/// More about the commit that wrote a line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineStory {
    /// The whole message.
    pub message: String,
    /// When, in this computer's time.
    pub date: String,
    /// What the commit changed: files, and lines added and removed.
    pub files: usize,
    pub added: usize,
    pub removed: usize,
    /// What it did to the line, and right around it: ` `, `+` or `-`, and the text.
    pub change: Vec<(char, String)>,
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
            oid: Arc::from(""),
            path: Arc::from(""),
            line: 0,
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
