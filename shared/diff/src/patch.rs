//! Parsing `git diff` / `git show` unified patches into per-file [`FileDiff`]s, used to show
//! the changes of a commit.

use crate::{DiffLine, FileDiff, Hunk, LineKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    pub old_path: String,
    pub new_path: String,
    pub status: FileStatus,
    pub binary: bool,
    pub diff: FileDiff,
    /// The whole new file, for the lines the patch leaves out. A patch does not have it:
    /// whoever can read the file may add it.
    pub text: Option<String>,
}

impl FilePatch {
    /// The path to show: the new one, or the old one for deletions.
    pub fn path(&self) -> &str {
        if self.status == FileStatus::Deleted {
            &self.old_path
        } else {
            &self.new_path
        }
    }
}

/// Parses a patch as printed by `git diff --no-color --no-ext-diff` (`-M` renames allowed).
/// Lines that are not part of a file section (commit headers) are skipped.
pub fn parse_patch(text: &str) -> Vec<FilePatch> {
    let mut files: Vec<FilePatch> = Vec::new();
    // Old/new line counters of the current hunk.
    let (mut o, mut n) = (0u32, 0u32);
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let (a, b) = split_git_paths(rest);
            files.push(FilePatch {
                old_path: a,
                new_path: b,
                status: FileStatus::Modified,
                binary: false,
                diff: FileDiff::default(),
                text: None,
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        let in_hunk = !file.diff.hunks.is_empty();
        if !in_hunk || !matches!(line.as_bytes().first(), Some(b' ' | b'+' | b'-' | b'\\')) {
            if line.starts_with("new file mode") {
                file.status = FileStatus::Added;
            } else if line.starts_with("deleted file mode") {
                file.status = FileStatus::Deleted;
            } else if let Some(p) = line.strip_prefix("rename from ") {
                file.status = FileStatus::Renamed;
                file.old_path = unquote(p);
            } else if let Some(p) = line.strip_prefix("rename to ") {
                file.new_path = unquote(p);
            } else if let Some(p) = line.strip_prefix("copy from ") {
                file.status = FileStatus::Copied;
                file.old_path = unquote(p);
            } else if let Some(p) = line.strip_prefix("copy to ") {
                file.new_path = unquote(p);
            } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
                file.binary = true;
            } else if let Some(h) = parse_hunk_header(line) {
                o = h.old_start;
                n = h.new_start;
                file.diff.hunks.push(h);
            }
            continue;
        }
        let Some(hunk) = file.diff.hunks.last_mut() else {
            continue;
        };
        let content = &raw[1..];
        match line.as_bytes()[0] {
            b' ' => {
                o += 1;
                n += 1;
                hunk.lines.push(DiffLine {
                    kind: LineKind::Context,
                    old: Some(o),
                    new: Some(n),
                    raw: content.to_string(),
                });
            }
            b'-' => {
                o += 1;
                file.diff.removed += 1;
                hunk.lines.push(DiffLine {
                    kind: LineKind::Removed,
                    old: Some(o),
                    new: None,
                    raw: content.to_string(),
                });
            }
            b'+' => {
                n += 1;
                file.diff.added += 1;
                hunk.lines.push(DiffLine {
                    kind: LineKind::Added,
                    old: None,
                    new: Some(n),
                    raw: content.to_string(),
                });
            }
            // "\ No newline at end of file": the previous line had no terminator.
            _ => {
                if let Some(last) = hunk.lines.last_mut() {
                    let trimmed = last.raw.trim_end_matches(['\n', '\r']).len();
                    last.raw.truncate(trimmed);
                }
            }
        }
    }
    files
}

/// `@@ -a,b +c,d @@ ...` into an empty hunk with 0-based starts.
fn parse_hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |s: &str| -> Option<(u32, u32)> {
        let (start, len) = match s.split_once(',') {
            Some((a, b)) => (a.parse().ok()?, b.parse().ok()?),
            None => (s.parse().ok()?, 1),
        };
        // A 1-based start, except that empty ranges name the line before (0 for none).
        Some((if len == 0 { start } else { start - 1 }, len))
    };
    let (old_start, old_len) = range(old)?;
    let (new_start, new_len) = range(new)?;
    Some(Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
        lines: Vec::new(),
    })
}

/// Splits `a/x b/y` (paths may be quoted when they contain special characters).
fn split_git_paths(rest: &str) -> (String, String) {
    if rest.starts_with('"') {
        // "a/x y" "b/x y"
        let mut parts = Vec::new();
        let mut cur = String::new();
        let mut in_quote = false;
        let mut escaped = false;
        for c in rest.chars() {
            if escaped {
                cur.push('\\');
                cur.push(c);
                escaped = false;
            } else if c == '\\' && in_quote {
                escaped = true;
            } else if c == '"' {
                in_quote = !in_quote;
                if !in_quote {
                    parts.push(unquote(&format!("\"{cur}\"")));
                    cur.clear();
                }
            } else if in_quote || c != ' ' {
                cur.push(c);
            } else if !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            parts.push(cur);
        }
        let strip = |s: &str| s.get(2..).unwrap_or(s).to_string();
        return (
            parts.first().map(|s| strip(s)).unwrap_or_default(),
            parts.get(1).map(|s| strip(s)).unwrap_or_default(),
        );
    }
    // Unquoted: "a/<p> b/<p>". For non-renames both halves are equal, which disambiguates
    // spaces; renames are corrected by the "rename from/to" lines.
    let half = rest.len() / 2;
    if rest.len() % 2 == 1 && rest.as_bytes().get(half) == Some(&b' ') {
        let (a, b) = (&rest[..half], &rest[half + 1..]);
        if a.get(2..) == b.get(2..) {
            return (
                a[2.min(a.len())..].to_string(),
                b[2.min(b.len())..].to_string(),
            );
        }
    }
    match rest.split_once(" b/") {
        Some((a, b)) => (a.strip_prefix("a/").unwrap_or(a).to_string(), b.to_string()),
        None => (rest.to_string(), rest.to_string()),
    }
}

/// Undoes git's C-style path quoting (`"tab\there"`, octal UTF-8 bytes).
pub fn unquote(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return s.to_string();
    };
    let mut bytes = Vec::with_capacity(inner.len());
    let mut it = inner.bytes().peekable();
    while let Some(b) = it.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        match it.next() {
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(b'r') => bytes.push(b'\r'),
            Some(b'"') => bytes.push(b'"'),
            Some(b'\\') => bytes.push(b'\\'),
            Some(d @ b'0'..=b'7') => {
                let mut v = u32::from(d - b'0');
                for _ in 0..2 {
                    if let Some(&n @ b'0'..=b'7') = it.peek() {
                        v = v * 8 + u32::from(n - b'0');
                        it.next();
                    }
                }
                bytes.push(v as u8);
            }
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "commit abc\nAuthor: x\n\n    msg\n\ndiff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\ndiff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+hello\n\\ No newline at end of file\ndiff --git a/old name.txt b/new name.txt\nsimilarity index 100%\nrename from old name.txt\nrename to new name.txt\ndiff --git a/img.png b/img.png\nBinary files a/img.png and b/img.png differ\ndiff --git \"a/t\\303\\251st\" \"b/t\\303\\251st\"\ndeleted file mode 100644\n--- \"a/t\\303\\251st\"\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n";

    #[test]
    fn parses_files_hunks_and_statuses() {
        let files = parse_patch(PATCH);
        assert_eq!(files.len(), 5);
        let a = &files[0];
        assert_eq!((a.path(), a.status), ("src/a.rs", FileStatus::Modified));
        assert_eq!((a.diff.added, a.diff.removed), (1, 1));
        let h = &a.diff.hunks[0];
        assert_eq!(h.header(), "@@ -1,3 +1,3 @@");
        assert_eq!(h.lines[2].text(), "TWO");
        assert_eq!(h.lines[2].new, Some(2));
        let n = &files[1];
        assert_eq!(n.status, FileStatus::Added);
        assert_eq!(n.diff.hunks[0].header(), "@@ -0,0 +1 @@");
        assert!(!n.diff.hunks[0].lines[0].raw.ends_with('\n'));
        let r = &files[2];
        assert_eq!(r.status, FileStatus::Renamed);
        assert_eq!(
            (r.old_path.as_str(), r.new_path.as_str()),
            ("old name.txt", "new name.txt")
        );
        assert!(files[3].binary);
        assert_eq!(
            (files[4].path(), files[4].status),
            ("tést", FileStatus::Deleted)
        );
    }

    #[test]
    fn unquotes_paths() {
        assert_eq!(unquote("\"a\\tb\\\"c\""), "a\tb\"c");
        assert_eq!(unquote("plain"), "plain");
        assert_eq!(split_git_paths("a/x y b/x y"), ("x y".into(), "x y".into()));
    }
}
