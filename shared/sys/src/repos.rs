//! The repositories the user works with: those shown side by side with their worktrees. A
//! file in the data folder, the same for the app and the terminal version.

use std::io;
use std::path::{Path, PathBuf};

/// More would be a list of everything that was ever opened.
const MOST: usize = 40;

pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("repos.json")
}

fn read(file: &Path) -> io::Result<Vec<PathBuf>> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Those that are there, in the order they came: a place in the view stays.
pub fn all(file: &Path) -> Vec<PathBuf> {
    let all = read(file).unwrap_or_default();
    all.into_iter().filter(|p| p.is_dir()).collect()
}

fn write(file: &Path, all: &[PathBuf]) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = crate::files::temp_beside(file, &serde_json::to_vec_pretty(all)?)?;
    std::fs::rename(&new, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })
}

pub fn add(file: &Path, root: &Path) -> io::Result<()> {
    let mut all = read(file)?;
    if all.iter().any(|p| p == root) {
        return Ok(());
    }
    all.push(root.to_path_buf());
    // The oldest go, first those that are no longer there.
    if all.len() > MOST {
        all.retain(|p| p.is_dir());
        let over = all.len().saturating_sub(MOST);
        all.drain(..over);
    }
    write(file, &all)
}

pub fn remove(file: &Path, root: &Path) -> io::Result<()> {
    let mut all = read(file)?;
    all.retain(|p| p != root);
    write(file, &all)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn repositories_keep_their_place() {
        let dir = tempfile::tempdir().unwrap();
        let list = file(&dir.path().join("data"));
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        assert!(all(&list).is_empty());
        for p in [&b, &a, &b] {
            add(&list, p).unwrap();
        }
        assert_eq!(all(&list), [b.clone(), a.clone()]);
        std::fs::remove_dir(&b).unwrap();
        assert_eq!(all(&list), std::slice::from_ref(&a));
        remove(&list, &a).unwrap();
        assert!(all(&list).is_empty());
        // One that cannot be read is not written over.
        std::fs::write(&list, "{").unwrap();
        assert!(add(&list, &a).is_err());
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "{");
    }
}
