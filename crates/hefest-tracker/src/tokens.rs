//! The tokens of trackers, in a file of the data folder that only the user can read. Each is
//! kept for the server it was given for: a connection that is pointed elsewhere has none.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hefest_core::config::Connection;
use hefest_sys::files;

pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("tracker-tokens.json")
}

fn key(of: &Connection) -> String {
    format!("{} {}", of.url, of.project)
}

fn read(file: &Path) -> BTreeMap<String, String> {
    let text = files::read_text(file, files::SMALL).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// The token for a connection: from the variable it names, or the one that is kept.
pub fn find(file: &Path, of: &Connection) -> Option<String> {
    if !of.token_env.is_empty() {
        return std::env::var(&of.token_env).ok().filter(|t| !t.is_empty());
    }
    read(file).remove(&key(of))
}

/// `None` forgets it.
pub fn keep(file: &Path, of: &Connection, token: Option<&str>) -> Result<(), String> {
    let mut all = read(file);
    match token {
        Some(t) => all.insert(key(of), t.trim().into()),
        None => all.remove(&key(of)),
    };
    let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    files::write_private(file, text.as_bytes()).map_err(|e| format!("{}: {e}", file.display()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_token_belongs_to_the_server_it_was_given_for() {
        let dir = tempfile::tempdir().unwrap();
        let file = file(dir.path());
        let mut shop = Connection::from_address("https://github.com/acme/shop").unwrap();
        assert_eq!(find(&file, &shop), None);
        keep(&file, &shop, Some("secret\n")).unwrap();
        assert_eq!(find(&file, &shop).as_deref(), Some("secret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let real = shop.url.clone();
        shop.url = "https://evil.example".into();
        assert_eq!(find(&file, &shop), None);
        shop.url = real;
        keep(&file, &shop, None).unwrap();
        assert_eq!(find(&file, &shop), None);
        shop.token_env = "HEFEST_NO_SUCH_TOKEN".into();
        assert_eq!(find(&file, &shop), None);
    }
}
