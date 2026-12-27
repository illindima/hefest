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

/// The answers about the folders that are open together: each has its own.
#[derive(Debug, Clone, Default)]
pub struct Trusts {
    file: Option<PathBuf>,
    said: BTreeMap<PathBuf, bool>,
}

impl Trusts {
    /// With what was said before. Without a file nothing is known, or kept.
    pub fn of<'a>(file: Option<PathBuf>, folders: impl Iterator<Item = &'a Path>) -> Self {
        let known = |f: &Path| Some((f.to_path_buf(), answer(file.as_ref()?, f)?));
        let said = folders.filter_map(known).collect();
        Self { file, said }
    }

    /// About one of the open folders. What was said about others: [`answer`].
    pub fn answer(&self, folder: &Path) -> Option<bool> {
        self.said.get(folder).copied()
    }

    pub fn yes(&self, folder: &Path) -> bool {
        self.answer(folder) == Some(true)
    }

    /// Counts from now on, also when it cannot be kept for the next time.
    pub fn say(&mut self, folder: &Path, trusted: bool) -> io::Result<()> {
        self.said.insert(folder.to_path_buf(), trusted);
        let file = self.file.as_ref();
        file.map_or(Ok(()), |file| keep(file, folder, trusted))
    }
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
        // Of folders that are open together, each has its own too.
        let both = [a.as_path(), inside.as_path()];
        keep(&file, &a, true).unwrap();
        let mut trusts = Trusts::of(Some(file.clone()), both.into_iter());
        assert!(trusts.yes(&a) && !trusts.yes(&inside));
        trusts.say(&a, false).unwrap();
        assert_eq!(
            (trusts.answer(&a), answer(&file, &a)),
            (Some(false), Some(false))
        );
        assert_eq!(trusts.answer(dir.path()), None);
        let mut lost = Trusts::default();
        lost.say(&a, true).unwrap();
        assert!(lost.yes(&a));
        // Nothing is trusted by a file that is broken, and it is left alone.
        std::fs::write(&file, "{").unwrap();
        assert_eq!(answer(&file, &a), None);
        assert!(keep(&file, &a, true).is_err());
    }
}
