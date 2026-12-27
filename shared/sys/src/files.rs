//! Reading files that may be anything, and writing a file so that a crash never leaves half of
//! it: a temporary file first, then a rename over the target.

use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Whether everybody may make symbolic links here. On Windows only some may.
pub const LINKS: bool = cfg!(unix);

/// The ending of the temporary files, for those who watch folders.
pub const TMP_SUFFIX: &str = ".hefest-tmp";

/// The most that is read of a project's file: one that is shown, and one with settings.
pub const LARGE: u64 = 512 * 1024 * 1024;
pub const SMALL: u64 = 8 * 1024 * 1024;

/// Writes a file that is not there yet. A link of that name is not followed, wherever it leads:
/// it is an error, like a file.
pub fn create(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(bytes)
}

/// Reads a file of at most `most` bytes. A project's file may be a link to something that never
/// ends or never answers (`/dev/zero`, a pipe): only a regular file is read.
pub fn read(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    let no = |why: &str| Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    // Before it is opened: opening a pipe can wait forever.
    if !std::fs::metadata(path)?.is_file() {
        return no("not a file");
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path)?;
    file.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return no("too large");
    }
    Ok(bytes)
}

/// The same for text.
pub fn read_text(path: &Path, most: u64) -> io::Result<String> {
    String::from_utf8(read(path, most)?).map_err(io::Error::other)
}

/// Whether `path` leads to a place outside `workspace`, or cannot be followed. A project comes
/// from someone else: a link in it must not reach the user's own files.
pub fn leaves(workspace: &Path, path: &Path) -> bool {
    let Ok(root) = std::fs::canonicalize(workspace) else {
        return true;
    };
    // What is not there yet goes where its folder is.
    let there = path.ancestors().find(|p| p.symlink_metadata().is_ok());
    let real = there.and_then(|p| std::fs::canonicalize(p).ok());
    !real.is_some_and(|p| p.starts_with(root))
}

/// Changes one thing in `config.yaml`, which begins as the template. `by_hand` is what is left to
/// do where `change` cannot.
pub fn change_settings(
    file: &Path,
    change: impl FnOnce(&str) -> Option<String>,
    by_hand: &str,
) -> io::Result<()> {
    let text = match std::fs::read_to_string(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            hefest_core::config::Config::template().into()
        }
        read => read?,
    };
    let new = change(&text).ok_or_else(|| io::Error::other(by_hand.to_string()))?;
    if new == text {
        return Ok(());
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    write_whole(file, new.as_bytes())
}

/// Writes through a temporary file and a rename, so a crash never leaves half a file.
pub fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // Renaming over a link would replace the link.
    let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    if link {
        return std::fs::write(path, bytes);
    }
    let tmp = temp_beside(path, bytes)?;
    std::fs::rename(&tmp, path).or_else(|_| {
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(path, bytes)
    })
}

/// Writes a file that only this user can read.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = temp_beside(path, b"")?;
    let write = || {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Makes the folder (and those above it) for this user only. One that was there is closed to
/// others too.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    let mut new = std::fs::DirBuilder::new();
    new.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        new.mode(0o700).create(dir)?;
        if std::fs::metadata(dir)?.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    new.create(dir)
}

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

/// A path as somebody types it: `~` in front is the home folder.
pub fn expand_home(text: &str) -> PathBuf {
    const SLASH: [char; 2] = ['/', '\\'];
    match (text.strip_prefix('~'), std::env::home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(SLASH) => {
            home.join(rest.trim_start_matches(SLASH))
        }
        _ => PathBuf::from(text),
    }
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

    #[test]
    fn only_regular_files_of_a_sensible_size_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        std::fs::write(&path, "1234").unwrap();
        assert_eq!(read_text(&path, 4).unwrap(), "1234");
        assert!(read(&path, 3).is_err());
        assert!(read(dir.path(), 99).is_err());
        #[cfg(unix)]
        {
            let endless = dir.path().join("endless");
            std::os::unix::fs::symlink("/dev/zero", &endless).unwrap();
            assert!(read(&endless, 99).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn private_folders_are_closed_to_others() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("a/b"));
        std::fs::create_dir(&old).unwrap();
        for d in [&old, &new] {
            private_dir(d).unwrap();
            let mode = std::fs::metadata(d).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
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

    #[test]
    fn the_home_folder_is_expanded_only_in_front() {
        let home = std::env::home_dir().unwrap_or_default();
        assert_eq!(expand_home("~/src/x"), home.join("src/x"));
        assert_eq!(expand_home("~other/x"), PathBuf::from("~other/x"));
        assert_eq!(expand_home("/a/~b"), PathBuf::from("/a/~b"));
    }
}
