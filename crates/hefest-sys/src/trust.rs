//! Which folders may run programs of their own: language servers, linters and build scripts
//! that came with a project. The user says so once for each folder; the answers are kept in
//! Hefest's data folder, never in the project.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// Where the answers are.
pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("trusted.json")
}

/// One folder has one name, however it is reached.
fn key(root: &Path) -> Option<String> {
    let root = std::fs::canonicalize(root).ok()?;
    root.to_str().map(str::to_string)
}

fn read(file: &Path) -> io::Result<BTreeMap<String, bool>> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

/// What the user said about this very folder, if anything.
pub fn answer(file: &Path, root: &Path) -> Option<bool> {
    read(file).ok()?.get(&key(root)?).copied()
}

/// Keeps what the user said.
pub fn keep(file: &Path, root: &Path, trusted: bool) -> io::Result<()> {
    let key = key(root).ok_or_else(|| io::Error::other("the folder's name cannot be kept"))?;
    // One that cannot be read is not written over.
    let mut all = read(file)?;
    all.insert(key, trusted);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = crate::files::temp_beside(file, &serde_json::to_vec_pretty(&all)?)?;
    std::fs::rename(&new, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn each_folder_has_its_own_answer() {
        let dir = tempfile::tempdir().unwrap();
        let (a, inside) = (dir.path().join("a"), dir.path().join("a/b"));
        std::fs::create_dir_all(&inside).unwrap();
        let file = file(&dir.path().join("data"));
        assert_eq!(answer(&file, &a), None);
        keep(&file, &a, true).unwrap();
        assert_eq!(answer(&file, &a.join("b/..")), Some(true));
        assert_eq!(answer(&file, &inside), None, "only the folder itself");
        keep(&file, &inside, false).unwrap();
        keep(&file, &a, false).unwrap();
        assert_eq!(answer(&file, &a), Some(false));
        // Nothing is trusted by a file that is broken, and it is left alone.
        std::fs::write(&file, "{").unwrap();
        assert_eq!(answer(&file, &a), None);
        assert!(keep(&file, &a, true).is_err());
    }
}
