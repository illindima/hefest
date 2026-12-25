//! Which folders are open together: for a main folder, the others that were added to it. A
//! file in the data folder, the same for the app and the terminal version.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("workplaces.json")
}

type All = BTreeMap<PathBuf, Vec<PathBuf>>;

fn read(file: &Path) -> io::Result<All> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(All::new()),
        Err(e) => Err(e),
    }
}

/// The folders added to `main` that are there.
pub fn others(file: &Path, main: &Path) -> Vec<PathBuf> {
    let mut all = read(file).unwrap_or_default();
    let others = all.remove(main).unwrap_or_default();
    others.into_iter().filter(|p| p.is_dir()).collect()
}

/// From now on `others` are open with `main`.
pub fn keep(file: &Path, main: &Path, others: &[PathBuf]) -> io::Result<()> {
    // One that cannot be read is not written over.
    let mut all = read(file)?;
    match others.is_empty() {
        true => all.remove(main),
        false => all.insert(main.to_path_buf(), others.to_vec()),
    };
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
    fn folders_stay_together_until_they_are_gone_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let list = file(&dir.path().join("data"));
        let [web, api, docs] = ["web", "api", "docs"].map(|n| dir.path().join(n));
        for p in [&web, &api, &docs] {
            std::fs::create_dir(p).unwrap();
        }
        assert!(others(&list, &web).is_empty());
        keep(&list, &web, &[api.clone(), docs.clone()]).unwrap();
        assert_eq!(others(&list, &web), [api.clone(), docs.clone()]);
        assert!(others(&list, &api).is_empty(), "only the main one leads");
        std::fs::remove_dir(&api).unwrap();
        assert_eq!(others(&list, &web), [docs]);
        keep(&list, &web, &[]).unwrap();
        assert!(others(&list, &web).is_empty());
        std::fs::write(&list, "{").unwrap();
        assert!(keep(&list, &web, &[api]).is_err());
    }
}
