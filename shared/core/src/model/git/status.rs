//! Repository status: the branch, its upstream, an operation in progress, and every
//! changed path with its staged and unstaged change.

use super::DiffTarget;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    Branch(String),
    /// Detached at this (short) commit.
    Detached(String),
    /// A branch with no commits yet.
    Unborn(String),
}

impl Head {
    pub fn label(&self) -> String {
        match self {
            Head::Branch(b) | Head::Unborn(b) => b.clone(),
            Head::Detached(oid) => format!("detached at {oid}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Bisect,
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Operation::Merge => "merging",
            Operation::Rebase => "rebasing",
            Operation::CherryPick => "cherry-picking",
            Operation::Revert => "reverting",
            Operation::Bisect => "bisecting",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Added,
    Modified,
    Deleted,
    Renamed { from: String },
    TypeChange,
    Untracked,
}

impl Change {
    /// The one-letter code `git status --short` uses.
    pub fn letter(&self) -> char {
        match self {
            Change::Added => 'A',
            Change::Modified => 'M',
            Change::Deleted => 'D',
            Change::Renamed { .. } => 'R',
            Change::TypeChange => 'T',
            Change::Untracked => 'U',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Repo-relative, `/`-separated.
    pub path: String,
    /// Between `HEAD` and the index.
    pub staged: Option<Change>,
    /// Between the index and the work tree (`Untracked` for new files).
    pub unstaged: Option<Change>,
    /// Unmerged: has conflict stages in the index.
    pub conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub head: Head,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub operation: Option<Operation>,
    /// Sorted by path.
    pub entries: Vec<Entry>,
}

impl Status {
    pub fn conflicts(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.conflict)
    }
    pub fn staged(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| !e.conflict && e.staged.is_some())
    }
    pub fn unstaged(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| !e.conflict && e.unstaged.as_ref().is_some_and(|c| *c != Change::Untracked))
    }
    pub fn untracked(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| e.unstaged == Some(Change::Untracked))
    }
    pub fn is_clean(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every change there is to look at, in the order Source Control lists them.
    pub fn diffs(&self) -> Vec<DiffTarget> {
        let file = |staged| {
            move |e: &Entry| DiffTarget::File {
                path: e.path.clone(),
                staged,
            }
        };
        let conflicts = self.conflicts().map(|e| &e.path).cloned();
        conflicts
            .map(DiffTarget::Conflicts)
            .chain(self.staged().map(file(true)))
            .chain(self.unstaged().map(file(false)))
            .chain(self.untracked().map(file(false)))
            .collect()
    }

    /// The change to look at after `from`, or before it. When `from` itself is no longer
    /// one (all of it was staged): what took its place.
    pub fn next_diff(&self, from: &DiffTarget, forward: bool) -> Option<DiffTarget> {
        let all = self.diffs();
        if let Some(i) = all.iter().position(|d| d == from) {
            let next = if forward {
                Some(i + 1)
            } else {
                i.checked_sub(1)
            };
            return next.and_then(|n| all.get(n)).cloned();
        }
        let DiffTarget::File { path, staged } = from else {
            return None;
        };
        let mut alike = all.iter().filter(|d| match d {
            DiffTarget::File { staged: s, .. } => s == staged,
            _ => false,
        });
        let past = |d: &&DiffTarget| matches!(d, DiffTarget::File { path: p, .. } if p > path);
        let found = if forward {
            let first = alike.clone().next();
            alike.find(past).or(first)
        } else {
            alike.rfind(|d| !past(d)).or_else(|| alike.next())
        };
        found.cloned()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn changes_are_looked_at_one_after_the_other() {
        let entry = |path: &str, staged: bool, unstaged: Option<Change>| Entry {
            path: path.into(),
            staged: staged.then_some(Change::Modified),
            unstaged,
            conflict: false,
        };
        let some = Some(Change::Modified);
        let mut status = Status {
            head: Head::Branch("main".into()),
            upstream: None,
            ahead: 0,
            behind: 0,
            operation: None,
            entries: vec![
                entry("a", false, some.clone()),
                entry("b", true, some.clone()),
                entry("c", false, Some(Change::Untracked)),
                entry("d", false, some),
            ],
        };
        let file = |path: &str, staged| DiffTarget::File {
            path: path.into(),
            staged,
        };
        let all = [
            file("b", true),
            file("a", false),
            file("b", false),
            file("d", false),
            file("c", false),
        ];
        assert_eq!(status.diffs(), all);
        assert_eq!(status.next_diff(&all[0], true).as_ref(), Some(&all[1]));
        assert_eq!(status.next_diff(&all[1], false).as_ref(), Some(&all[0]));
        assert_eq!(status.next_diff(&all[4], true), None);
        assert_eq!(status.next_diff(&all[0], false), None);
        // All of `b` was staged: on to `d`, and back to `a`.
        status.entries[1].unstaged = None;
        assert_eq!(status.next_diff(&all[2], true).as_ref(), Some(&all[3]));
        assert_eq!(status.next_diff(&all[2], false).as_ref(), Some(&all[1]));
        // Nothing comes after it: the first one again.
        status.entries.truncate(2);
        assert_eq!(status.next_diff(&all[3], true).as_ref(), Some(&all[1]));
        let commit = DiffTarget::Commit("c".into());
        assert_eq!(status.next_diff(&commit, true), None);
    }
}
