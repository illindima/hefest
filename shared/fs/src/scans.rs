//! A scan takes a while, and what changes meanwhile may be missing from its result. The watcher
//! tells of it, often before the result is there: it is kept, and applied again on top.

use hefest_core::model::files::FileIndex;

use crate::FsChange;

/// The scans under way in a folder, and what changed since the first of them began.
#[derive(Debug, Default)]
pub struct Scans {
    running: usize,
    changes: Vec<FsChange>,
}

impl Scans {
    pub fn begin(&mut self) {
        self.running += 1;
    }

    /// Call with every change, before the scans it leads to begin.
    pub fn changed(&mut self, changes: &[FsChange]) {
        if self.running > 0 {
            self.changes.extend_from_slice(changes);
        }
    }

    /// The result of a scan is in `index`: puts right what it may have missed. Returns the
    /// folders to scan again.
    pub fn end(&mut self, index: &mut FileIndex) -> Vec<String> {
        self.running = self.running.saturating_sub(1);
        for change in &self.changes {
            match change {
                FsChange::File(rel) => {
                    index.insert(rel.clone());
                }
                FsChange::Removed(rel) => {
                    index.remove(rel);
                }
                FsChange::Dir(_) | FsChange::GitMeta => {}
            }
        }
        if self.running > 0 {
            return Vec::new();
        }
        let mut dirs = Vec::new();
        for change in self.changes.drain(..) {
            if let FsChange::Dir(rel) = change
                && !dirs.contains(&rel)
            {
                dirs.push(rel);
            }
        }
        dirs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_scan_does_not_undo_what_changed_since() {
        let old = || {
            let mut index = FileIndex::empty("/w".into());
            index.insert("a".into());
            index.insert("gone".into());
            index
        };
        let file = |s: &str| FsChange::File(s.into());
        let mut scans = Scans::default();
        // Before a scan begins it is the scan that sees it.
        scans.changed(&[file("before")]);
        scans.begin();
        scans.begin();
        scans.changed(&[file("new"), file("short"), FsChange::Dir("d".into())]);
        scans.changed(&[
            FsChange::Removed("gone".into()),
            FsChange::Removed("short".into()),
            FsChange::Dir("d".into()),
        ]);
        let mut index = old();
        assert!(scans.end(&mut index).is_empty(), "one is still under way");
        assert_eq!(index.files(), ["a", "new"]);
        let mut index = old();
        assert_eq!(scans.end(&mut index), ["d"]);
        assert_eq!(index.files(), ["a", "new"]);
        // All of it is done with.
        scans.begin();
        let mut index = old();
        assert!(scans.end(&mut index).is_empty());
        assert_eq!(index.files(), ["a", "gone"]);
    }
}
