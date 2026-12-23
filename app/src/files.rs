//! Reading and writing files. Saving works the way the terminal app does it.

use std::path::Path;

use hefest_editor::document::hash_bytes;
use hefest_editor::{DocId, Document, Encoding, text};

const MAX_BYTES: u64 = 256 * 1024 * 1024;

pub fn open(id: DocId, path: &Path) -> Result<Document, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > MAX_BYTES {
        return Err("larger than 256 MB".into());
    }
    let bytes = hefest_sys::files::read(path, MAX_BYTES).map_err(|e| e.to_string())?;
    Document::from_bytes(id, Some(path.to_path_buf()), &bytes)
        .map_err(|_| "a binary file".to_string())
}

/// Saves through a temporary file and a rename, so a crash never leaves half a file.
/// Returns the hash of the bytes written.
pub fn save(path: &Path, rope: &ropey::Rope, encoding: Encoding) -> Result<u64, String> {
    let bytes = text::encode(rope, encoding);
    write(path, &bytes).map_err(|e| e.to_string())?;
    Ok(hash_bytes(&bytes))
}

pub fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // Renaming over a link would replace the link.
    let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    if link {
        return std::fs::write(path, bytes);
    }
    let tmp = hefest_sys::files::temp_beside(path, bytes)?;
    std::fs::rename(&tmp, path).or_else(|_| {
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(path, bytes)
    })
}

// Permissions and links are Unix things.
#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn saving_keeps_line_ends_and_permissions_and_leaves_no_temporary_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hefest-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("run.sh");
        std::fs::write(&path, "echo 1\r\necho 2\r\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let doc = open(DocId(1), &path).unwrap();
        let (rope, encoding, _) = doc.save_snapshot();
        save(&path, &rope, encoding).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"echo 1\r\necho 2\r\n");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_planted_under_the_temporary_name_is_not_written_through() {
        let dir = std::env::temp_dir().join(format!("hefest-app-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, victim) = (dir.join("a.txt"), dir.join("victim"));
        std::fs::write(&path, "old").unwrap();
        std::fs::write(&victim, "precious").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join(".a.txt.hefest-tmp")).unwrap();
        write(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
        assert!(!std::fs::symlink_metadata(&path).unwrap().is_symlink());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
