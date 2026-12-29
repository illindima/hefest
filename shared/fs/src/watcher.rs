//! Debounced, gitignore-aware file watching for the workspace root.

use std::path::{Path, PathBuf};
use std::time::Duration;

use notify::RecursiveMode;
use notify::event::EventKind;
use notify_debouncer_full::{Config, DebounceEventResult, Debouncer, NoCache, new_debouncer_opt};

use crate::index::IgnoreFilter;
use hefest_core::model::files::{Place, Places, to_rel};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsChange {
    /// A file was created or modified.
    File(String),
    /// A directory was created (rescan it: its contents may have arrived with it).
    Dir(String),
    /// A path was removed (a file, or a directory with everything under it).
    Removed(String),
    /// Git metadata changed (index, HEAD, refs, merge/rebase state): refresh git status.
    /// Emitted at most once per batch.
    GitMeta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsBatch {
    Changes(Vec<FsChange>),
    /// The OS dropped events, or ignore rules changed: rescan everything.
    Rescan,
    /// The watcher failed (e.g. inotify watch limit); the index may go stale.
    Error(String),
}

/// Keeps the OS watcher alive; dropping it stops watching.
pub struct Watcher {
    _debouncers: Vec<Debouncer<notify::RecommendedWatcher, NoCache>>,
}

impl std::fmt::Debug for Watcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Watcher")
    }
}

pub const DEBOUNCE: Duration = Duration::from_millis(100);

impl Watcher {
    /// Watches the folders and all in them. `on_batch` runs on the watchers' threads.
    pub fn start(
        places: &Places,
        on_batch: impl Fn(FsBatch) + Clone + Send + 'static,
    ) -> notify::Result<Watcher> {
        let mut all = Vec::new();
        for place in places.all() {
            let (names, place) = (places.clone(), place.clone());
            let root = place.path.clone();
            let on_batch = on_batch.clone();
            let mut filter = IgnoreFilter::new(&root);
            // It could remember what each file is, to tell a rename from a new file. That goes
            // through all of the folder first, also what is ignored and what links lead to, and
            // takes much memory. `classify` looks for itself what is there.
            let mut debouncer = new_debouncer_opt(
                Config::default().with_timeout(DEBOUNCE),
                move |result: DebounceEventResult| match result {
                    Ok(events) => {
                        let events = events
                            .iter()
                            .map(|e| (&e.event.kind, &e.event.paths, e.event.need_rescan()));
                        if let Some(batch) = classify(&place.path, &mut filter, events) {
                            on_batch(named(batch, &names, &place));
                        }
                    }
                    Err(errors) => {
                        let msg = errors
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("; ");
                        tracing::warn!("file watcher error: {msg}");
                        on_batch(FsBatch::Error(msg));
                    }
                },
                NoCache::new(),
            )?;
            debouncer.watch(&root, RecursiveMode::Recursive)?;
            all.push(debouncer);
        }
        Ok(Watcher { _debouncers: all })
    }
}

/// Changes in one of the folders, as the index calls them.
fn named(batch: FsBatch, places: &Places, place: &Place) -> FsBatch {
    let FsBatch::Changes(changes) = batch else {
        return batch;
    };
    let name = |c| match c {
        FsChange::File(rel) => FsChange::File(places.join(place, &rel)),
        FsChange::Dir(rel) => FsChange::Dir(places.join(place, &rel)),
        FsChange::Removed(rel) => FsChange::Removed(places.join(place, &rel)),
        FsChange::GitMeta => FsChange::GitMeta,
    };
    FsBatch::Changes(changes.into_iter().map(name).collect())
}

/// Turns raw events into index changes. Pure apart from `stat` calls; unit-tested.
pub(crate) fn classify<'a>(
    root: &Path,
    filter: &mut IgnoreFilter,
    events: impl Iterator<Item = (&'a EventKind, &'a Vec<PathBuf>, bool)>,
) -> Option<FsBatch> {
    let mut changes: Vec<FsChange> = Vec::new();
    for (kind, paths, need_rescan) in events {
        if need_rescan {
            return Some(FsBatch::Rescan);
        }
        if matches!(kind, EventKind::Access(_)) {
            continue;
        }
        for path in paths {
            if let Some(inside) = git_dir_part(root, path) {
                if is_git_meta(&inside) && !changes.contains(&FsChange::GitMeta) {
                    changes.push(FsChange::GitMeta);
                }
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if (name == ".gitignore" || name == ".ignore")
                && !path.components().any(|c| c.as_os_str() == ".git")
            {
                filter.clear();
                return Some(FsBatch::Rescan);
            }
            let Some(rel) = to_rel(root, path) else {
                continue;
            };
            match std::fs::symlink_metadata(path) {
                Ok(meta) => {
                    let is_dir = meta.is_dir();
                    if filter.is_ignored(path, is_dir) {
                        continue;
                    }
                    changes.push(if is_dir {
                        FsChange::Dir(rel)
                    } else {
                        FsChange::File(rel)
                    });
                }
                Err(_) => {
                    // Gone. Ignored paths were never indexed, so removing is harmless.
                    if !filter.is_ignored(path, false) || !filter.is_ignored(path, true) {
                        changes.push(FsChange::Removed(rel));
                    }
                }
            }
        }
    }
    changes.dedup();
    (!changes.is_empty()).then_some(FsBatch::Changes(changes))
}

/// The part of `path` inside the work tree's `.git` directory, `/`-separated.
fn git_dir_part(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut comps = rel.components();
    if comps.next()?.as_os_str() != ".git" {
        return None;
    }
    Some(
        comps
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// Files whose change means the status, branch or operation may differ. Lock files and
/// objects are skipped: they churn during every git command.
fn is_git_meta(inside: &str) -> bool {
    if inside.ends_with(".lock") || inside.starts_with("objects") || inside.starts_with("logs") {
        return false;
    }
    matches!(
        inside,
        "index" | "HEAD" | "MERGE_HEAD" | "CHERRY_PICK_HEAD" | "REVERT_HEAD" | "packed-refs"
    ) || inside.starts_with("refs/")
        || inside.starts_with("rebase-merge")
        || inside.starts_with("rebase-apply")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::tree;
    use notify::event::{CreateKind, ModifyKind, RemoveKind};
    use std::sync::mpsc;

    #[test]
    fn git_metadata_changes_are_one_signal() {
        let dir = tree(&["src/a.rs"]);
        let root = dir.path();
        let mut filter = IgnoreFilter::new(root);
        let modify = EventKind::Modify(ModifyKind::Any);
        let p = |s: &str| vec![root.join(s)];
        let (idx, lock, head, obj, refs) = (
            p(".git/index"),
            p(".git/index.lock"),
            p(".git/HEAD"),
            p(".git/objects/ab/cdef"),
            p(".git/refs/heads/main"),
        );
        let events = vec![
            (&modify, &lock, false),
            (&modify, &idx, false),
            (&modify, &head, false),
            (&modify, &obj, false),
            (&modify, &refs, false),
        ];
        let batch = classify(root, &mut filter, events.into_iter()).unwrap();
        assert_eq!(batch, FsBatch::Changes(vec![FsChange::GitMeta]));
        let only_objects = vec![(&modify, &obj, false), (&modify, &lock, false)];
        assert_eq!(classify(root, &mut filter, only_objects.into_iter()), None);
    }

    #[test]
    fn classify_filters_and_detects_kinds() {
        let dir = tree(&[".gitignore", "src/a.rs", "target/x", "newdir/f.txt"]);
        std::fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
        let root = dir.path();
        let mut filter = IgnoreFilter::new(root);
        let create = EventKind::Create(CreateKind::Any);
        let modify = EventKind::Modify(ModifyKind::Any);
        let remove = EventKind::Remove(RemoveKind::Any);
        let p = |s: &str| vec![root.join(s)];
        let (a, t, n, gone) = (p("src/a.rs"), p("target/x"), p("newdir"), p("deleted.rs"));
        let events = vec![
            (&modify, &a, false),
            (&create, &t, false),
            (&create, &n, false),
            (&remove, &gone, false),
        ];
        let batch = classify(root, &mut filter, events.into_iter()).unwrap();
        assert_eq!(
            batch,
            FsBatch::Changes(vec![
                FsChange::File("src/a.rs".into()),
                FsChange::Dir("newdir".into()),
                FsChange::Removed("deleted.rs".into()),
            ])
        );
        let gi = p(".gitignore");
        assert_eq!(
            classify(root, &mut filter, vec![(&modify, &gi, false)].into_iter()),
            Some(FsBatch::Rescan)
        );
        assert_eq!(
            classify(root, &mut filter, vec![(&modify, &a, true)].into_iter()),
            Some(FsBatch::Rescan)
        );
    }

    #[test]
    fn a_real_watcher_reports_what_comes_and_goes() {
        let dir = tree(&["a.txt", "old/deep/c.txt"]);
        // Canonical path: on macOS the temp dir is behind a /var -> /private/var symlink.
        let root = dunce_canon(dir.path());
        let (tx, rx) = mpsc::channel();
        let _w = Watcher::start(&Places::one(root.clone()), move |b| {
            let _ = tx.send(b);
        })
        .unwrap();
        let wait = |all: &[FsChange]| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut left: Vec<_> = all.iter().collect();
            while !left.is_empty() {
                let time = deadline.saturating_duration_since(std::time::Instant::now());
                match rx.recv_timeout(time) {
                    Ok(FsBatch::Changes(c)) => left.retain(|l| !c.contains(l)),
                    Ok(_) => {}
                    Err(e) => panic!("{left:?}: {e}"),
                }
            }
        };
        let (file, gone) = (
            |f: &str| FsChange::File(f.into()),
            |f: &str| FsChange::Removed(f.into()),
        );
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(root.join("b.txt"), "hi").unwrap();
        wait(&[file("b.txt")]);
        std::fs::rename(root.join("b.txt"), root.join("d.txt")).unwrap();
        wait(&[gone("b.txt"), file("d.txt")]);
        std::fs::rename(root.join("old"), root.join("new")).unwrap();
        wait(&[gone("old"), FsChange::Dir("new".into())]);
        std::fs::remove_file(root.join("a.txt")).unwrap();
        wait(&[gone("a.txt")]);
    }

    fn dunce_canon(p: &Path) -> PathBuf {
        let c = std::fs::canonicalize(p).unwrap();
        // Strip the Windows verbatim prefix so paths match what notify reports.
        let s = c.to_string_lossy().to_string();
        PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
    }
}
