//! A file's diff as shown, and the lines picked for a line operation.

use hefest_diff::FileDiff;

/// Which pair of versions a diff compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// Index → work tree: what `git add` would stage.
    Unstaged,
    /// `HEAD` → index: what `git commit` would record.
    Staged,
}

/// A file's diff as shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiffView {
    pub path: String,
    pub side: Side,
    pub diff: FileDiff,
    /// The whole new side, for the lines the diff leaves out.
    pub text: String,
    /// Binary or not valid UTF-8: shown as a summary, no line operations.
    pub binary: bool,
    /// The work tree uses CRLF where the index uses LF (`core.autocrlf`); the diff ignores
    /// that difference, as `git diff` does.
    pub crlf_worktree: bool,
}

/// One changed line picked for a line operation. Matched against a fresh diff by kind,
/// line number and text, so a file that changed in between cannot stage the wrong line.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PickedLine {
    pub added: bool,
    /// 1-based: the new line number for added lines, the old one for removed lines.
    pub line: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    pub short: String,
    pub summary: String,
}
