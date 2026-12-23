//! The sidebar's rows, from the flat, sorted file list.

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Relative to the open folder.
    pub path: String,
    pub depth: usize,
    /// For folders: whether it is open.
    pub folder: Option<bool>,
}

impl Row {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// `files` must be sorted. Folders come first, then files, ignoring case.
pub fn rows(files: &[String], open: &HashSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    level(files, "", 0, open, &mut out);
    out
}

fn level(files: &[String], prefix: &str, depth: usize, open: &HashSet<String>, out: &mut Vec<Row>) {
    let mut folders: Vec<(&str, &[String])> = Vec::new();
    let mut plain: Vec<&String> = Vec::new();
    let mut i = 0;
    while i < files.len() {
        let rest = &files[i][prefix.len()..];
        match rest.find('/') {
            Some(slash) => {
                let folder = &files[i][..prefix.len() + slash + 1];
                let n = files[i..].partition_point(|f| f.starts_with(folder));
                folders.push((folder, &files[i..i + n]));
                i += n;
            }
            None => {
                plain.push(&files[i]);
                i += 1;
            }
        }
    }
    folders.sort_by_cached_key(|f| f.0.trim_end_matches('/').to_lowercase());
    plain.sort_by_cached_key(|f| f.to_lowercase());
    for (folder, inside) in folders {
        let path = folder.trim_end_matches('/').to_string();
        let is_open = open.contains(&path);
        out.push(Row {
            path,
            depth,
            folder: Some(is_open),
        });
        if is_open {
            level(inside, folder, depth + 1, open, out);
        }
    }
    out.extend(plain.into_iter().map(|f| Row {
        path: f.clone(),
        depth,
        folder: None,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_first_and_only_open_ones_show_their_files() {
        // Sorted by bytes, `src-old` lands between `src` and what is inside it.
        let mut files: Vec<String> = [
            "src/a/x.rs",
            "src/b.rs",
            "src-old/z",
            "README",
            "Cargo.toml",
            "src.txt",
        ]
        .map(String::from)
        .into();
        files.sort_unstable();
        let open = HashSet::from(["src".to_string()]);
        let shown: Vec<_> = rows(&files, &open)
            .into_iter()
            .map(|r| (r.path, r.depth, r.folder))
            .collect();
        let row = |p: &str, d, f| (p.to_string(), d, f);
        assert_eq!(
            shown,
            [
                row("src", 0, Some(true)),
                row("src/a", 1, Some(false)),
                row("src/b.rs", 1, None),
                row("src-old", 0, Some(false)),
                row("Cargo.toml", 0, None),
                row("README", 0, None),
                row("src.txt", 0, None),
            ]
        );
    }
}
