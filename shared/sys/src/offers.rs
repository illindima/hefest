//! What the user does not want to be offered again, such as a language's server. Kept in
//! Hefest's data folder, for every project.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

/// Where it is kept.
pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("not-offered.json")
}

fn read(file: &Path) -> io::Result<BTreeSet<String>> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(e),
    }
}

pub fn declined(file: &Path, what: &str) -> bool {
    read(file).is_ok_and(|all| all.contains(what))
}

pub fn decline(file: &Path, what: &[String]) -> io::Result<()> {
    // One that cannot be read is not written over.
    let mut all = read(file)?;
    all.extend(what.iter().cloned());
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::files::write_whole(file, &serde_json::to_vec_pretty(&all)?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn what_is_declined_stays_so() {
        let dir = tempfile::tempdir().unwrap();
        let file = file(&dir.path().join("data"));
        assert!(!declined(&file, "server lua"));
        decline(&file, &["server lua".into()]).unwrap();
        decline(&file, &["server css".into(), "server html".into()]).unwrap();
        assert!(declined(&file, "server lua") && declined(&file, "server html"));
        assert!(!declined(&file, "server go"));
        std::fs::write(&file, "{").unwrap();
        assert!(!declined(&file, "server lua"));
        assert!(decline(&file, &["server go".into()]).is_err());
    }
}
