//! Scanning the workspace into a [`FileIndex`], and the ignore rules the watcher shares
//! with the scan.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use hefest_core::model::files::{Beside, FileIndex, Places, to_rel};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::{WalkBuilder, WalkState};

/// Whether the ignore rules of `dir` can be read: a link to something without an end, or a
/// pipe, would never be done.
fn readable(dir: &Path) -> bool {
    let rules = [".gitignore", ".ignore", ".git/info/exclude"];
    rules.iter().all(|name| {
        let meta = std::fs::metadata(dir.join(name));
        meta.map_or(true, |m| m.is_file() && m.len() <= MAX_RULES)
    })
}

/// The largest file of ignore rules that is read.
const MAX_RULES: u64 = 4 * 1024 * 1024;

fn walker(root: &Path) -> WalkBuilder {
    let mut b = WalkBuilder::new(root);
    // Those of the folders above count too, and are read if any are.
    let own = root.ancestors().all(readable);
    b.hidden(false) // dotfiles are shown; .gitignore decides
        .ignore(own)
        .git_ignore(own)
        .git_global(true)
        .git_exclude(own)
        .parents(own)
        .require_git(false) // respect .gitignore even outside a git repository
        .follow_links(false)
        .filter_entry(|e| {
            let dir = e.depth() > 0 && e.file_type().is_some_and(|t| t.is_dir());
            e.file_name() != ".git" && (!dir || readable(e.path()))
        });
    b
}

/// Walks the folders in parallel, honoring .gitignore/.ignore/global excludes.
pub fn scan(places: &Places) -> FileIndex {
    let mut files = Vec::new();
    for place in places.all() {
        let found = scan_dir(&place.path, &place.path);
        files.extend(found.into_iter().map(|f| places.join(place, &f)));
    }
    FileIndex::new(places.clone(), files)
}

/// The files under a folder of the index.
pub fn scan_again(places: &Places, rel: &str) -> Vec<String> {
    let Some((place, _)) = places.split(rel) else {
        return Vec::new();
    };
    let found = scan_dir(&place.path, &places.abs(rel));
    let found = found.into_iter().map(|f| places.join(place, &f));
    found.collect()
}

/// The most that is read of one folder.
const MAX_ENTRIES: usize = 20_000;

/// Never shown: git's own folder, and what the system leaves in folders.
const NOT_SHOWN: [&str; 3] = [".git", ".DS_Store", "Thumbs.db"];

/// All that is in these folders of `places`, ignored or not, but for [`NOT_SHOWN`]. `folders` are
/// those that are unfolded; the open ones are read, too.
pub fn beside(places: &Places, folders: Vec<String>) -> Beside {
    let mut all = match places.many() {
        true => places.names(),
        false => vec![String::new()],
    };
    all.extend(folders);
    let read = |folder: String| {
        // Nothing is looked for outside: a link is shown, and not followed.
        let path = places.abs(&folder);
        let inside = places.of(&path).is_some_and(|p| {
            let up = path.ancestors().take_while(|a| *a != p.path);
            up.into_iter().all(|a| !a.is_symlink())
        });
        let entries = std::fs::read_dir(path).ok().filter(|_| inside)?;
        let names = entries.flatten().take(MAX_ENTRIES).filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if NOT_SHOWN.contains(&name.as_str()) {
                return None;
            }
            let end = if e.file_type().ok()?.is_dir() {
                "/"
            } else {
                ""
            };
            Some(match folder.as_str() {
                "" => format!("{name}{end}"),
                folder => format!("{folder}/{name}{end}"),
            })
        });
        let names = names.collect();
        Some((folder, names))
    };
    all.into_iter().filter_map(read).collect()
}

/// Files under `dir` (inside `root`), relative to `root`, unsorted.
fn scan_dir(root: &Path, dir: &Path) -> Vec<String> {
    let found = Mutex::new(Vec::new());
    walker(dir).build_parallel().run(|| {
        let found = &found;
        Box::new(move |entry| {
            if let Ok(e) = entry
                && e.file_type().is_some_and(|t| t.is_file() || t.is_symlink())
                && let Some(rel) = to_rel(root, e.path())
            {
                found.lock().unwrap_or_else(|p| p.into_inner()).push(rel);
            }
            WalkState::Continue
        })
    });
    found.into_inner().unwrap_or_else(|p| p.into_inner())
}

/// Decides whether a changed path is ignored, using the same rules as the scan. Matchers
/// are built lazily per directory and cached.
#[derive(Debug)]
pub struct IgnoreFilter {
    root: PathBuf,
    cache: HashMap<PathBuf, Option<Gitignore>>,
    global: Gitignore,
}

impl IgnoreFilter {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            cache: HashMap::new(),
            global: Gitignore::global().0,
        }
    }

    /// Forget cached matchers (after a .gitignore changes).
    pub fn clear(&mut self) {
        self.cache.clear();
    }

    fn matcher(&mut self, dir: &Path) -> Option<&Gitignore> {
        self.cache
            .entry(dir.to_path_buf())
            .or_insert_with(|| {
                let mut b = GitignoreBuilder::new(dir);
                let mut any = false;
                for name in [".gitignore", ".ignore"] {
                    let p = dir.join(name);
                    if std::fs::metadata(&p).is_ok_and(|m| m.is_file() && m.len() <= MAX_RULES) {
                        any |= b.add(p).is_none();
                    }
                }
                if dir.join(".git").is_dir()
                    && let Some(e) = b.add(dir.join(".git").join("info").join("exclude"))
                {
                    tracing::trace!("no git exclude file: {e}");
                }
                any.then(|| b.build().ok()).flatten()
            })
            .as_ref()
    }

    pub fn is_ignored(&mut self, path: &Path, is_dir: bool) -> bool {
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return true;
        };
        if rel.components().any(|c| c.as_os_str() == ".git") {
            return true;
        }
        if matches_with_parents(&self.global, &self.root, path, is_dir) == Some(true) {
            return true;
        }
        // Check matchers from the root down; deeper rules override shallower ones.
        let mut ignored = false;
        let mut dir = self.root.clone();
        let parents: Vec<_> = rel
            .parent()
            .map(|p| p.components().collect())
            .unwrap_or_default();
        let mut dirs = vec![dir.clone()];
        for c in parents {
            dir = dir.join(c);
            dirs.push(dir.clone());
        }
        for d in dirs {
            if let Some(m) = self.matcher(&d) {
                match matches_with_parents(m, &d, path, is_dir) {
                    Some(true) => ignored = true,
                    Some(false) => ignored = false,
                    None => {}
                }
            }
        }
        ignored
    }
}

/// Like `Gitignore::matched_path_or_any_parents`, but never panics for paths outside the
/// matcher's root. Checks the ancestors of `path` below `base` (an ignored directory
/// ignores everything inside it), then `path` itself. `Some(true)` = ignored,
/// `Some(false)` = explicitly whitelisted, `None` = no rule applies.
fn matches_with_parents(m: &Gitignore, base: &Path, path: &Path, is_dir: bool) -> Option<bool> {
    let rel = path.strip_prefix(base).ok()?;
    let mut ancestor = base.to_path_buf();
    let comps: Vec<_> = rel.components().collect();
    for c in comps.iter().take(comps.len().saturating_sub(1)) {
        ancestor.push(c);
        if m.matched(&ancestor, true).is_ignore() {
            return Some(true);
        }
    }
    let r = m.matched(path, is_dir);
    if r.is_ignore() {
        Some(true)
    } else if r.is_whitelist() {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    pub(crate) fn tree(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for f in files {
            let p = dir.path().join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, f.as_bytes()).unwrap();
        }
        dir
    }

    #[test]
    fn what_git_ignores_is_read_folder_by_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        for f in [
            "web/src/a.ts",
            "web/node_modules/x/i.js",
            "web/.git/HEAD",
            "out/b",
        ] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        let sorted = |all: &Beside, folder: &str| {
            let mut all = all[folder].clone();
            all.sort();
            all
        };
        let one = Places::one(root.join("web"));
        let all = beside(&one, vec!["node_modules".into(), "gone".into()]);
        assert_eq!(sorted(&all, ""), ["node_modules/", "src/"]);
        assert_eq!(sorted(&all, "node_modules"), ["node_modules/x/"]);
        assert_eq!(all.len(), 2);
        let two = Places::new(root.join("web"), vec![root.join("out")]);
        let all = beside(&two, Vec::new());
        assert_eq!(sorted(&all, "web"), ["web/node_modules/", "web/src/"]);
        assert_eq!(sorted(&all, "out"), ["out/b"]);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("out"), root.join("web/link")).unwrap();
            let all = beside(&one, vec!["link".into()]);
            assert!(!all.contains_key("link") && all[""].contains(&"link".to_string()));
        }
    }

    #[test]
    fn scan_respects_gitignore_and_hides_dot_git() {
        let dir = tree(&[
            ".gitignore",
            "src/main.rs",
            "src/lib.rs",
            "target/debug/app",
            "notes.log",
            ".github/ci.yml",
            ".git/HEAD",
            "sub/.gitignore",
            "sub/keep.txt",
            "sub/skip.tmp",
        ]);
        fs::write(dir.path().join(".gitignore"), "target/\n*.log\n").unwrap();
        fs::write(dir.path().join("sub/.gitignore"), "*.tmp\n").unwrap();
        let idx = crate::scan(&Places::one(dir.path().into()));
        assert_eq!(
            idx.files(),
            &[
                ".github/ci.yml",
                ".gitignore",
                "src/lib.rs",
                "src/main.rs",
                "sub/.gitignore",
                "sub/keep.txt"
            ]
        );
        assert_eq!(
            idx.abs("src/main.rs"),
            dir.path().join("src").join("main.rs")
        );
        assert_eq!(
            idx.rel(&dir.path().join("src").join("main.rs")).as_deref(),
            Some("src/main.rs")
        );
    }

    #[test]
    fn insert_remove_dir() {
        let mut idx = FileIndex::empty(PathBuf::from("/r"));
        idx.insert("b".into());
        idx.insert("a/x".into());
        idx.insert("a/y".into());
        assert!(!idx.insert("a/x".into()));
        assert_eq!(idx.files(), &["a/x", "a/y", "b"]);
        let v = idx.version();
        assert_eq!(idx.remove("a"), 2);
        assert!(idx.version() > v);
        assert_eq!(idx.files(), &["b"]);
        idx.replace_dir("c", vec!["c/1".into(), "c/0".into()]);
        assert_eq!(idx.files(), &["b", "c/0", "c/1"]);
    }

    #[test]
    fn ignore_filter_matches_scan_rules() {
        let dir = tree(&[".gitignore", "sub/.gitignore", "x.rs"]);
        fs::write(dir.path().join(".gitignore"), "target/\n*.log\n!keep.log\n").unwrap();
        fs::write(dir.path().join("sub/.gitignore"), "*.rs\n").unwrap();
        let mut f = IgnoreFilter::new(dir.path());
        let p = |s: &str| dir.path().join(s);
        assert!(f.is_ignored(&p("target/debug/x"), false));
        assert!(f.is_ignored(&p("target"), true));
        assert!(f.is_ignored(&p("a.log"), false));
        assert!(!f.is_ignored(&p("keep.log"), false));
        assert!(f.is_ignored(&p("sub/y.rs"), false));
        assert!(!f.is_ignored(&p("y.rs"), false));
        assert!(f.is_ignored(&p(".git/index"), false));
        assert!(!f.is_ignored(&p("src/new.rs"), false));
    }

    #[cfg(unix)]
    #[test]
    fn rules_without_an_end_are_not_read() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in ["a.txt", "bad/b.txt", "good/c.txt"] {
            let p = root.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "").unwrap();
        }
        // A pipe nobody writes to: reading it waits forever, but fills no memory.
        let pipe = root.join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = done.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(20));
            if !seen.load(std::sync::atomic::Ordering::Relaxed) {
                eprintln!("a scan waits for a pipe");
                std::process::abort();
            }
        });
        symlink(&pipe, root.join("bad/.ignore")).unwrap();
        let mut found = scan_dir(root, root);
        found.sort();
        assert_eq!(found, ["a.txt", "good/c.txt"]);
        symlink(&pipe, root.join(".gitignore")).unwrap();
        assert!(scan_dir(root, root).contains(&"a.txt".to_string()));
        assert!(scan_dir(root, &root.join("good")).contains(&"good/c.txt".to_string()));
        done.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
