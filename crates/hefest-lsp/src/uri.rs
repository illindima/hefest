//! `file://` URIs for paths, and back.

use std::path::{Component, Path, PathBuf, Prefix};

fn keep(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/')
}

/// `/home/me/a b.rs` → `file:///home/me/a%20b.rs`; `C:\x\y.rs` → `file:///C:/x/y.rs`.
pub fn from_path(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('\\', "/");
    // A Windows drive (`C:/…`) gets the leading slash of an absolute URI path.
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        s.insert(0, '/');
    }
    let mut out = String::from("file://");
    for (i, b) in s.bytes().enumerate() {
        // The drive colon stays readable (`/C:/`), as editors write it.
        if keep(b) || (b == b':' && i == 2) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The path of a `file://` URI; `None` for other schemes.
pub fn to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // Skip an authority (`file://localhost/…`).
    let rest = &rest[rest.find('/')?..];
    let mut bytes = Vec::with_capacity(rest.len());
    let raw = rest.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && let Some(hex) = rest.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            bytes.push(b);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    let mut s = String::from_utf8(bytes).ok()?;
    // `/C:/x` is a Windows drive path.
    let b = s.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        s.remove(0);
        if std::path::MAIN_SEPARATOR == '\\' {
            s = s.replace('/', "\\");
        }
    }
    Some(PathBuf::from(s))
}

/// Whether a server names a file on another computer than the opened folder's. Windows would
/// sign in there just to look at it.
pub fn elsewhere(path: &Path, root: &Path) -> bool {
    let first = path.components().next();
    let network = match first {
        Some(Component::Prefix(p)) => {
            !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        _ => false,
    };
    network && first != root.components().next()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn unix_paths_round_trip_with_escapes() {
        let p = Path::new("/home/me/my project/naïve#1.rs");
        let uri = from_path(p);
        assert_eq!(uri, "file:///home/me/my%20project/na%C3%AFve%231.rs");
        assert_eq!(to_path(&uri).unwrap(), p);
        assert_eq!(
            to_path("file://localhost/tmp/a.rs").unwrap(),
            Path::new("/tmp/a.rs")
        );
        assert!(to_path("untitled:Untitled-1").is_none());
    }

    #[test]
    fn windows_drives() {
        assert_eq!(
            from_path(Path::new(r"C:\x\a b.rs")),
            "file:///C:/x/a%20b.rs"
        );
        let back = to_path("file:///c%3A/x/y.rs").unwrap();
        let expected = if std::path::MAIN_SEPARATOR == '\\' {
            r"c:\x\y.rs"
        } else {
            "c:/x/y.rs"
        };
        assert_eq!(back, Path::new(expected));
    }
}
