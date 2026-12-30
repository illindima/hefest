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

    /// The thing itself, as in "stop the merge".
    pub fn name(self) -> &'static str {
        match self {
            Operation::Merge => "merge",
            Operation::Rebase => "rebase",
            Operation::CherryPick => "cherry-pick",
            Operation::Revert => "revert",
            Operation::Bisect => "bisect",
        }
    }

    /// Whether git takes one commit after the other, of which one can be left out.
    pub fn has_steps(self) -> bool {
        matches!(
            self,
            Operation::Rebase | Operation::CherryPick | Operation::Revert
        )
    }
}

/// One of the two versions that do not go together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Taken {
    /// What the branch had that is worked on. In a rebase: what it is put on top of.
    Ours,
    /// What comes in.
    Theirs,
}

/// How the two versions of a file in conflict came about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clash {
    BothChanged,
    BothAdded,
    BothDeleted,
    /// Deleted by ours, changed by theirs.
    OursDeleted,
    TheirsDeleted,
    /// Only one side has it, as when both gave a file another name.
    OnlyOurs,
    OnlyTheirs,
}

impl Clash {
    /// Whether a side still has the file.
    pub fn has(self, side: Taken) -> bool {
        match side {
            Taken::Ours => !matches!(
                self,
                Clash::BothDeleted | Clash::OursDeleted | Clash::OnlyTheirs
            ),
            Taken::Theirs => !matches!(
                self,
                Clash::BothDeleted | Clash::TheirsDeleted | Clash::OnlyOurs
            ),
        }
    }

    /// Whether both have it: then there is something to put together.
    pub fn both(self) -> bool {
        self.has(Taken::Ours) && self.has(Taken::Theirs)
    }

    /// What happened, in a few words: `deleted in main`.
    pub fn says(self, m: &Merging) -> String {
        match self {
            Clash::BothChanged => "both changed it".into(),
            Clash::BothAdded => "both added it".into(),
            Clash::BothDeleted => "both deleted it".into(),
            Clash::OursDeleted => format!("deleted in {}", m.ours),
            Clash::TheirsDeleted => format!("deleted in {}", m.theirs),
            Clash::OnlyOurs => format!("only in {}", m.ours),
            Clash::OnlyTheirs => format!("only in {}", m.theirs),
        }
    }
}

/// Added and removed lines of each changed file, by whether that is staged.
pub type LineCounts = std::collections::HashMap<(String, bool), (u32, u32)>;

/// Two versions are being put together: what they are called, and how far that is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Merging {
    pub ours: String,
    pub theirs: String,
    /// What each is, as in "your branch".
    pub roles: [&'static str; 2],
    /// Of a rebase: which commit this is, and how many there are.
    pub step: Option<(u32, u32)>,
    /// Files whose conflicts are resolved: they can be brought back.
    pub resolved: Vec<String>,
}

impl Merging {
    pub fn name(&self, side: Taken) -> &str {
        match side {
            Taken::Ours => &self.ours,
            Taken::Theirs => &self.theirs,
        }
    }

    pub fn role(&self, side: Taken) -> &'static str {
        self.roles[side as usize]
    }

    /// `Merging guest-orders into main`.
    pub fn title(&self, op: Option<Operation>) -> String {
        let (ours, theirs) = (&self.ours, &self.theirs);
        match op {
            Some(Operation::Rebase) => format!("Rebasing {theirs} onto {ours}"),
            Some(Operation::CherryPick) => format!("Picking {theirs}"),
            Some(Operation::Revert) => {
                let what = theirs.strip_prefix("without ").unwrap_or(theirs);
                format!("Reverting {what}")
            }
            Some(Operation::Merge) => format!("Merging {theirs} into {ours}"),
            Some(Operation::Bisect) | None => format!("Putting {theirs} back into {ours}"),
        }
    }

    pub fn is_resolved(&self, path: &str) -> bool {
        self.resolved.iter().any(|p| p == path)
    }
}

/// A file in conflict, as text. A side that does not have it, or not as text, is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InConflict {
    pub path: String,
    pub clash: Clash,
    pub names: Merging,
    /// As it is in the folder, with what was resolved so far.
    pub text: Option<String>,
    /// What both began with.
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
    /// It is not text: one version or the other.
    pub binary: bool,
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
    pub conflict: Option<Clash>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub head: Head,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub operation: Option<Operation>,
    /// During an operation, or with conflicts of a stash.
    pub merging: Option<Merging>,
    /// Sorted by path.
    pub entries: Vec<Entry>,
}

impl Status {
    pub fn conflicts(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.conflict.is_some())
    }
    pub fn staged(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| e.conflict.is_none() && e.staged.is_some())
    }
    pub fn unstaged(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| {
            e.conflict.is_none() && e.unstaged.as_ref().is_some_and(|c| *c != Change::Untracked)
        })
    }
    pub fn untracked(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| e.unstaged == Some(Change::Untracked))
    }
    /// How a file in conflict came to be so.
    pub fn clash(&self, path: &str) -> Option<Clash> {
        let entry = self.entries.iter().find(|e| e.path == path)?;
        entry.conflict
    }

    /// Of all the files that were in conflict: how many are resolved, and how many there were.
    pub fn resolved(&self) -> (usize, usize) {
        let done = self.merging.as_ref().map_or(0, |m| m.resolved.len());
        (done, done + self.conflicts().count())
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
        // Resolved: on to the one that is left, else to nothing.
        if let DiffTarget::Conflicts(path) = from {
            let left = || self.conflicts().map(|e| &e.path);
            let next = left().find(|p| *p > path).or_else(|| left().next());
            return next.cloned().map(DiffTarget::Conflicts);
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
            conflict: None,
        };
        let some = Some(Change::Modified);
        let mut status = Status {
            head: Head::Branch("main".into()),
            upstream: None,
            ahead: 0,
            behind: 0,
            operation: None,
            merging: None,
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
