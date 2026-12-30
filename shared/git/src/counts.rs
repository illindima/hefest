//! How many lines each change adds and removes, for the list of changes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use hefest_core::model::git::{LineCounts, Side, Status};

use crate::Repo;

/// Of more files than this nobody reads the numbers.
const MOST: usize = 400;
/// Larger files take too long.
const LARGE: u64 = 1024 * 1024;

type Seen = Option<(SystemTime, u64)>;
type Lines = Option<(u32, u32)>;

/// Counted once, and again only when the file, or what is staged, is not as it was.
#[derive(Debug, Default)]
pub struct Counts {
    known: HashMap<(String, bool), ([Seen; 2], Lines)>,
}

impl Counts {
    /// Added and removed lines. None: it is not text, too large, or not counted.
    pub fn of(&self, path: &str, staged: bool) -> Lines {
        self.known.get(&(path.to_string(), staged))?.1
    }

    pub fn all(&self) -> LineCounts {
        let known = self.known.iter();
        known
            .filter_map(|(k, (_, l))| Some((k.clone(), (*l)?)))
            .collect()
    }

    /// Looks at the files that are not as they were. Slow with many: not on the UI's thread.
    #[must_use]
    pub fn follow(&self, repo: &Repo, status: &Status) -> Self {
        let seen = |path: PathBuf| {
            let m = path.symlink_metadata().ok()?;
            Some((m.modified().ok()?, m.len()))
        };
        let index = seen(repo.git_dir().join("index"));
        let head = seen(repo.git_dir().join("logs/HEAD"));
        let staged = status.staged().map(|e| (&e.path, true));
        let not = status.unstaged().chain(status.untracked());
        let all = staged.chain(not.map(|e| (&e.path, false))).take(MOST);
        let mut new = HashMap::new();
        for (path, staged) in all {
            let file = seen(repo.abs(path));
            let now = [index, if staged { head } else { file }];
            let key = (path.clone(), staged);
            let old = self.known.get(&key).copied().filter(|(at, _)| *at == now);
            let large = file.is_some_and(|(_, len)| len > LARGE);
            let lines = old.unwrap_or_else(|| {
                let side = if staged { Side::Staged } else { Side::Unstaged };
                let view = (!large)
                    .then(|| repo.diff_file(path, side, 0).ok())
                    .flatten();
                let view = view.filter(|v| !v.binary);
                (now, view.map(|v| (v.diff.added, v.diff.removed)))
            });
            new.insert(key, lines);
        }
        Self { known: new }
    }
}
