//! The sidebar's rows, from the flat, sorted file list.

use std::collections::HashSet;
use std::path::Path;

use hefest_core::model::files::Places;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// As the list of files calls it.
    pub path: String,
    pub depth: usize,
    /// For folders: whether it is open.
    pub folder: Option<bool>,
    /// One of the folders that are open together.
    pub place: bool,
    /// Git ignores it.
    pub ignored: bool,
}

impl Row {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// `files` must be sorted. Folders come first, then files, ignoring case. Folders that are open
/// together are in the order they were added.
pub fn rows(places: &Places, files: &[&str], open: &HashSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    if !places.many() {
        level(files, "", 0, open, &mut out);
        return out;
    }
    for place in places.all() {
        let is_open = open.contains(&place.name);
        out.push(Row {
            path: place.name.clone(),
            depth: 0,
            folder: Some(is_open),
            place: true,
            ignored: false,
        });
        if is_open {
            let prefix = format!("{}/", place.name);
            let from = files.partition_point(|f| **f < *prefix);
            let n = files[from..].partition_point(|f| f.starts_with(&prefix));
            level(&files[from..from + n], &prefix, 1, open, &mut out);
        }
    }
    out
}

fn level(files: &[&str], prefix: &str, depth: usize, open: &HashSet<String>, out: &mut Vec<Row>) {
    let mut folders: Vec<(&str, &[&str])> = Vec::new();
    let mut plain: Vec<&str> = Vec::new();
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
                // Of a folder whose files are not known, only its name is there.
                plain.extend((!rest.is_empty()).then_some(files[i]));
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
            place: false,
            ignored: false,
        });
        if is_open {
            level(inside, folder, depth + 1, open, out);
        }
    }
    out.extend(plain.into_iter().map(|f| Row {
        path: f.to_string(),
        depth,
        folder: None,
        place: false,
        ignored: false,
    }));
}

/// `a/b/c.rs` is in `a/b`, which is in `a`; the path itself too, in case it is a folder.
pub fn folders_of(path: &str) -> impl Iterator<Item = String> + '_ {
    Path::new(path)
        .ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_in_all_its_folders() {
        let all: Vec<_> = folders_of("a/b/c.rs").collect();
        assert_eq!(all, ["a/b/c.rs", "a/b", "a"]);
        assert_eq!(folders_of("").count(), 0);
    }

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
        let alone = Places::one("/web".into());
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let shown: Vec<_> = rows(&alone, &files, &open)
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

    #[test]
    fn folders_open_together_keep_their_order_and_show_when_empty() {
        let places = Places::new("/web".into(), vec!["/api".into(), "/new".into()]);
        let mut files = ["web/b", "api/src/a", "api/c", "web-old/x"].map(String::from);
        files.sort_unstable();
        let open = ["web", "api", "new"].map(String::from).into();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let shown = rows(&places, &files, &open);
        let shown: Vec<_> = shown.iter().map(|r| (&*r.path, r.depth, r.place)).collect();
        let want = [
            ("web", 0, true),
            ("web/b", 1, false),
            ("api", 0, true),
            ("api/src", 1, false),
            ("api/c", 1, false),
            ("new", 0, true),
        ];
        assert_eq!(shown, want);
    }
}
