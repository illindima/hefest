//! Writing a file so that a crash never leaves half of it: a temporary file first, then a
//! rename over the target.

use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The ending of the temporary files, for those who watch folders.
pub const TMP_SUFFIX: &str = ".hefest-tmp";

/// Writes `bytes` to a new file beside `path`, with the permissions of `path` if it exists.
/// The caller renames it over `path`.
///
/// The folder may be someone else's work, such as a cloned repository with a link planted
/// where the temporary file goes. So its name cannot be guessed, and the file has to be new:
/// nothing that already has the name is opened or followed.
pub fn temp_beside(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    // Std's hash keys are random.
    let random = std::hash::RandomState::new().build_hasher().finish();
    let tmp = path.with_file_name(format!(".{random:016x}{TMP_SUFFIX}"));
    write_new(&tmp, path, bytes)?;
    Ok(tmp)
}

fn write_new(tmp: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let like = std::fs::metadata(path).ok().map(|m| m.permissions());
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if like.is_some() {
        // Private until it has the permissions of the file it replaces.
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(tmp)?;
    let written = file.write_all(bytes);
    if let Some(like) = like {
        // Some file systems have no permissions to set.
        let _ = file.set_permissions(like);
    }
    drop(file);
    written.inspect_err(|_| {
        let _ = std::fs::remove_file(tmp);
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_temporary_file_is_beside_the_target_and_named_differently_each_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let a = temp_beside(&path, b"one").unwrap();
        let b = temp_beside(&path, b"two").unwrap();
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(dir.path()));
        assert!(a.to_string_lossy().ends_with(TMP_SUFFIX));
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_link_is_never_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let (victim, tmp) = (dir.path().join("victim"), dir.path().join("tmp"));
        std::fs::write(&victim, "precious").unwrap();
        std::os::unix::fs::symlink(&victim, &tmp).unwrap();
        let e = write_new(&tmp, &dir.path().join("a.txt"), b"new").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
    }

    #[cfg(unix)]
    #[test]
    fn permissions_are_those_of_the_file_it_replaces() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.sh");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        std::fs::write(&path, "old").unwrap();
        // A new file gets what any new file gets here.
        let usual = mode(&path);
        assert_eq!(
            mode(&temp_beside(&dir.path().join("new"), b"").unwrap()),
            usual
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750)).unwrap();
        assert_eq!(mode(&temp_beside(&path, b"").unwrap()), 0o750);
    }
}
