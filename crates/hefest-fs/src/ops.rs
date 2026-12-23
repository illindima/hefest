//! File operations inside the workspace: create, delete, move (rename) and copy.
//!
//! Every path is workspace-relative, with `/` separators (or `\`, on Windows). Paths must stay inside
//! the workspace (no absolute paths, no `..`), the workspace itself is never a target,
//! and nothing is ever overwritten. Each operation returns the changes it made, in the
//! watcher's terms, so callers can update the file index without waiting for the watcher.

use std::io;
use std::path::{Component, Path, PathBuf, is_separator};

use crate::watcher::FsChange;

/// What an operation did: a message for the status line and the index changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub message: String,
    /// The new file, to open.
    pub open: Option<PathBuf>,
    /// What moved where (absolute paths), for editors showing it to follow.
    pub moved: Option<(PathBuf, PathBuf)>,
    pub changes: Vec<FsChange>,
}

/// A validated workspace path: the absolute path and its normalized relative form.
struct Target {
    abs: PathBuf,
    rel: String,
    /// The text ended with a separator: it names a folder.
    dir: bool,
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.into())
}

fn exists(rel: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{rel} already exists"),
    )
}

/// What someone typed.
fn resolve(root: &Path, text: &str) -> io::Result<Target> {
    named(root, text.trim())
}

/// Exactly this path: a name may begin or end with a space, or have a `\` on Unix, and must not
/// be taken for the file beside it that has none.
fn named(root: &Path, text: &str) -> io::Result<Target> {
    let dir = text.ends_with(is_separator);
    if text.starts_with(is_separator) || Path::new(text).is_absolute() {
        return Err(invalid("Use a path inside the workspace"));
    }
    let mut parts = Vec::new();
    for part in text.split(is_separator).filter(|p| !p.is_empty()) {
        let mut comps = Path::new(part).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => parts.push(part),
            (Some(Component::CurDir), None) => {}
            _ => return Err(invalid("Use a path inside the workspace (no ..)")),
        }
    }
    if parts.is_empty() {
        return Err(invalid("Type a name"));
    }
    let mut abs = root.to_path_buf();
    abs.extend(&parts);
    Ok(Target {
        abs,
        rel: parts.join("/"),
        dir,
    })
}

/// Creates `text` under `root`: a folder when it ends with `/`, else an empty file.
/// Missing parent folders are made too.
pub fn create(root: &Path, text: &str) -> io::Result<Done> {
    let t = resolve(root, text)?;
    if t.abs.exists() {
        return Err(exists(&t.rel));
    }
    if t.dir {
        std::fs::create_dir_all(&t.abs)?;
        return Ok(Done {
            message: format!("Created folder {}/", t.rel),
            open: None,
            moved: None,
            changes: vec![FsChange::Dir(t.rel)],
        });
    }
    if let Some(parent) = t.abs.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&t.abs)
        .map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                exists(&t.rel)
            } else {
                e
            }
        })?;
    Ok(Done {
        message: format!("Created {}", t.rel),
        open: Some(t.abs),
        moved: None,
        changes: vec![FsChange::File(t.rel)],
    })
}

/// Deletes a file, or a folder with everything in it.
pub fn delete(root: &Path, rel: &str) -> io::Result<Done> {
    let t = named(root, rel)?;
    let meta = std::fs::symlink_metadata(&t.abs)?;
    if meta.is_dir() {
        std::fs::remove_dir_all(&t.abs)?;
    } else {
        std::fs::remove_file(&t.abs)?;
    }
    Ok(Done {
        message: format!("Deleted {}{}", t.rel, if meta.is_dir() { "/" } else { "" }),
        open: None,
        moved: None,
        changes: vec![FsChange::Removed(t.rel)],
    })
}

/// Where `from` goes for a move or copy to `to`: into `to` (keeping its name) when `to`
/// ends with `/` or is an existing folder, else to `to` itself.
fn destination(root: &Path, from: &Target, to: &str) -> io::Result<Target> {
    let mut t = resolve(root, to)?;
    if t.dir || t.abs.is_dir() {
        let name = from.rel.rsplit('/').next().unwrap_or(&from.rel);
        t.abs.push(name);
        t.rel = format!("{}/{name}", t.rel);
    }
    if t.abs.symlink_metadata().is_ok() {
        return Err(exists(&t.rel));
    }
    if t.rel == from.rel || t.rel.starts_with(&format!("{}/", from.rel)) {
        return Err(invalid(format!("Cannot put {} inside itself", from.rel)));
    }
    if let Some(parent) = t.abs.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(t)
}

fn changes_for(rel: String, is_dir: bool) -> FsChange {
    if is_dir {
        FsChange::Dir(rel)
    } else {
        FsChange::File(rel)
    }
}

/// Moves (renames) a file or folder.
pub fn rename(root: &Path, from: &str, to: &str) -> io::Result<Done> {
    let from = named(root, from)?;
    let is_dir = std::fs::symlink_metadata(&from.abs)?.is_dir();
    let to = destination(root, &from, to)?;
    std::fs::rename(&from.abs, &to.abs)?;
    Ok(Done {
        message: format!("Moved {} to {}", from.rel, to.rel),
        open: None,
        moved: Some((from.abs, to.abs)),
        changes: vec![FsChange::Removed(from.rel), changes_for(to.rel, is_dir)],
    })
}

/// Copies a file, or a folder with everything in it.
pub fn copy(root: &Path, from: &str, to: &str) -> io::Result<Done> {
    let from = named(root, from)?;
    let is_dir = std::fs::symlink_metadata(&from.abs)?.is_dir();
    let to = destination(root, &from, to)?;
    if is_dir {
        copy_dir(&from.abs, &to.abs)?;
    } else {
        std::fs::copy(&from.abs, &to.abs)?;
    }
    Ok(Done {
        message: format!("Copied {} to {}", from.rel, to.rel),
        open: None,
        moved: None,
        changes: vec![changes_for(to.rel, is_dir)],
    })
}

fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &dest)?;
        }
        // Symlinks are skipped: copying them could reach outside the workspace.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn read(root: &Path, rel: &str) -> String {
        std::fs::read_to_string(root.join(rel)).unwrap()
    }

    #[test]
    fn creates_files_folders_and_missing_parents() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let done = create(root, "src/deep/new.rs").unwrap();
        assert_eq!(
            done.open,
            Some(root.join("src").join("deep").join("new.rs"))
        );
        assert_eq!(done.changes, vec![FsChange::File("src/deep/new.rs".into())]);
        assert!(root.join("src/deep/new.rs").is_file());
        let done = create(root, "docs/notes/").unwrap();
        assert_eq!(done.changes, vec![FsChange::Dir("docs/notes".into())]);
        assert!(root.join("docs/notes").is_dir());
        assert!(create(root, "./a.txt").is_ok());
        assert!(root.join("a.txt").is_file());
    }

    #[test]
    fn never_overwrites_or_leaves_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ws");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("keep.txt"), "data").unwrap();
        assert_eq!(
            create(&root, "keep.txt").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(read(&root, "keep.txt"), "data");
        for bad in [
            "../out.txt",
            "a/../../out.txt",
            "/etc/x",
            "",
            "  ",
            "/",
            "./",
            "..",
        ] {
            assert!(create(&root, bad).is_err(), "{bad:?} was accepted");
        }
        assert!(!dir.path().join("out.txt").exists());
        assert!(delete(&root, "..").is_err());
        assert!(delete(&root, "./").is_err());
        assert!(rename(&root, "keep.txt", "../keep.txt").is_err());
        assert!(copy(&root, "keep.txt", "../keep.txt").is_err());
        assert!(root.exists() && root.join("keep.txt").exists());
    }

    #[test]
    fn deletes_files_and_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        create(root, "a/b/c.txt").unwrap();
        create(root, "f.txt").unwrap();
        assert_eq!(
            delete(root, "f.txt").unwrap().changes,
            vec![FsChange::Removed("f.txt".into())]
        );
        assert!(!root.join("f.txt").exists());
        delete(root, "a").unwrap();
        assert!(!root.join("a").exists());
        assert_eq!(
            delete(root, "missing").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn moves_and_renames() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "A").unwrap();
        let done = rename(root, "a.txt", "b.txt").unwrap();
        assert_eq!(done.moved, Some((root.join("a.txt"), root.join("b.txt"))));
        assert_eq!(
            done.changes,
            vec![
                FsChange::Removed("a.txt".into()),
                FsChange::File("b.txt".into())
            ]
        );
        assert_eq!(read(root, "b.txt"), "A");
        // Into a folder, existing or named with a trailing slash.
        create(root, "src/").unwrap();
        rename(root, "b.txt", "src").unwrap();
        assert_eq!(read(root, "src/b.txt"), "A");
        rename(root, "src/b.txt", "new/dir/").unwrap();
        assert_eq!(read(root, "new/dir/b.txt"), "A");
        // A folder moves with its contents, but never into itself or over a file.
        rename(root, "new", "old").unwrap();
        assert_eq!(read(root, "old/dir/b.txt"), "A");
        assert!(rename(root, "old", "old/dir/").is_err());
        std::fs::write(root.join("x.txt"), "X").unwrap();
        assert!(rename(root, "x.txt", "old/dir/b.txt").is_err());
        assert_eq!(read(root, "old/dir/b.txt"), "A");
    }

    #[test]
    fn copies_files_and_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("lib/inner")).unwrap();
        std::fs::write(root.join("lib/one.rs"), "1").unwrap();
        std::fs::write(root.join("lib/inner/two.rs"), "2").unwrap();
        copy(root, "lib/one.rs", "lib/one_copy.rs").unwrap();
        assert_eq!(read(root, "lib/one_copy.rs"), "1");
        let done = copy(root, "lib", "lib2").unwrap();
        assert_eq!(done.changes, vec![FsChange::Dir("lib2".into())]);
        assert_eq!(read(root, "lib2/inner/two.rs"), "2");
        assert_eq!(read(root, "lib/inner/two.rs"), "2");
        assert!(copy(root, "lib", "lib/inner/").is_err());
        assert!(copy(root, "lib/one.rs", "lib/one_copy.rs").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_odd_name_is_not_taken_for_another() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        for name in ["src/a", "src\\", "a.txt", "a.txt "] {
            std::fs::write(root.join(name), name).unwrap();
        }
        delete(root, "src\\").unwrap();
        delete(root, "a.txt ").unwrap();
        assert_eq!(read(root, "src/a"), "src/a");
        assert_eq!(read(root, "a.txt"), "a.txt");
        assert!(!root.join("src\\").exists() && !root.join("a.txt ").exists());
    }
}
