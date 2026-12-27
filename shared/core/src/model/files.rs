//! The workspace's file list: every file under the root that is not ignored, as sorted
//! `/`-separated relative paths. Scanning and watching the disk is `hefest-fs`'s job.

use std::path::{Path, PathBuf};

/// A folder that is open, by itself or with others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// What its paths begin with. No other place has it.
    pub name: String,
    pub path: PathBuf,
}

/// The folders that are open together: a workplace. The first is the main one, whose settings,
/// notes and session are used. As long as it is alone, paths are relative to it. With others,
/// they begin with the name of their folder: `web/src/a.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places(Vec<Place>);

impl Places {
    pub fn one(root: PathBuf) -> Self {
        Self::new(root, Vec::new())
    }

    /// Folders that lie in each other are left out: their files would be there twice. A worktree
    /// beside others is called as its repository: they may all be on a branch of one name.
    pub fn new(main: PathBuf, others: Vec<PathBuf>) -> Self {
        let several = !others.is_empty();
        let mut places: Vec<Place> = Vec::new();
        for path in std::iter::once(main).chain(others) {
            let inside = |p: &Place| path.starts_with(&p.path) || p.path.starts_with(&path);
            if places.iter().any(inside) {
                continue;
            }
            let name = |p: Option<&Path>| {
                let name = p.and_then(|p| p.file_name());
                name.map(|n| n.to_string_lossy().into_owned())
            };
            let own = name(Some(&path)).unwrap_or_else(|| "folder".into());
            let of = name(path.parent());
            let of = of.and_then(|p| Some(p.strip_suffix(".worktrees")?.to_string()));
            let own = of.filter(|n| several && !n.is_empty()).unwrap_or(own);
            let taken = |n: &String| places.iter().any(|p| p.name.eq_ignore_ascii_case(n));
            // `api (shop)`, else `api 2`.
            let longer = name(path.parent()).map(|p| format!("{own} ({p})"));
            let mut names = std::iter::once(own.clone())
                .chain(longer)
                .chain((2..).map(|n| format!("{own} {n}")));
            let name = names.find(|n| !taken(n)).unwrap_or(own);
            places.push(Place { name, path });
        }
        Self(places)
    }

    pub fn main(&self) -> &Path {
        &self.0[0].path
    }

    pub fn all(&self) -> &[Place] {
        &self.0
    }

    /// Whether paths begin with the name of a folder.
    pub fn many(&self) -> bool {
        self.0.len() > 1
    }

    /// The folder a file is in.
    pub fn of(&self, abs: &Path) -> Option<&Place> {
        self.0.iter().find(|p| abs.starts_with(&p.path))
    }

    /// The folder of a relative path, and the path in it (empty: the folder itself).
    pub fn split<'a>(&self, rel: &'a str) -> Option<(&Place, &'a str)> {
        if !self.many() {
            return Some((&self.0[0], rel));
        }
        let (name, rest) = rel.split_once('/').unwrap_or((rel, ""));
        let place = self.0.iter().find(|p| p.name == name)?;
        Some((place, rest))
    }

    /// A path in one of the folders, as it is called here.
    pub fn join(&self, place: &Place, inner: &str) -> String {
        match (self.many(), inner.is_empty()) {
            (false, _) => inner.to_string(),
            (true, true) => place.name.clone(),
            (true, false) => format!("{}/{inner}", place.name),
        }
    }

    /// The file of a relative path, or of an absolute one, as files elsewhere are shown.
    pub fn abs(&self, rel: &str) -> PathBuf {
        if Path::new(rel).is_absolute() {
            return PathBuf::from(rel);
        }
        let (root, inner) = match self.split(rel) {
            Some((place, inner)) => (&place.path, inner),
            None => (&self.0[0].path, rel),
        };
        let parts = inner.split('/').filter(|p| !p.is_empty());
        parts.fold(root.clone(), |p, c| p.join(c))
    }

    pub fn rel(&self, abs: &Path) -> Option<String> {
        let place = self.of(abs)?;
        match to_rel(&place.path, abs) {
            Some(inner) => Some(self.join(place, &inner)),
            None => (self.many() && abs == place.path).then(|| place.name.clone()),
        }
    }

    /// How a file is shown: relative where that is possible.
    pub fn show(&self, abs: &Path) -> String {
        self.rel(abs).unwrap_or_else(|| abs.display().to_string())
    }

    /// A file's name, after that of its folder if there are several: `api: orders.rs`.
    pub fn short(&self, rel: &str) -> String {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        match self.split(rel).filter(|_| self.many()) {
            Some((place, _)) => format!("{}: {name}", place.name),
            None => name.to_string(),
        }
    }

    /// How an agent in the main folder calls a file.
    pub fn mention(&self, abs: &Path) -> String {
        let inner = to_rel(self.main(), abs);
        inner.unwrap_or_else(|| abs.display().to_string())
    }

    /// The names of the folders, if there are several.
    pub fn names(&self) -> Vec<String> {
        let all = self.0.iter().filter(|_| self.many());
        all.map(|p| p.name.clone()).collect()
    }

    /// The folder to look in after this one: all of them (`None`), then each alone.
    pub fn after(&self, name: Option<&str>) -> Option<String> {
        let names = self.names();
        let at = name.and_then(|n| names.iter().position(|p| p == n));
        names.into_iter().nth(at.map_or(0, |i| i + 1))
    }

    /// Which of the folders in `names` one can look in alone. Empty: there is nothing to leave out.
    pub fn some_of(&self, names: &[String]) -> Vec<&Place> {
        let all = self.0.iter().filter(|p| names.contains(&p.name));
        let some: Vec<_> = all.collect();
        if some.len() == self.0.len() {
            return Vec::new();
        }
        some
    }

    /// A path from when other folders were open, as it is called now.
    pub fn renamed(&self, before: &Places, rel: &str) -> Option<String> {
        self.rel(&before.abs(rel))
    }

    /// What the workplace is called: `web + api`.
    pub fn title(&self) -> String {
        let names: Vec<&str> = self.0.iter().map(|p| p.name.as_str()).collect();
        names.join(" + ")
    }
}

#[derive(Debug, Clone)]
pub struct FileIndex {
    places: Places,
    files: Vec<String>,
    version: u64,
}

/// Converts a path relative to `root` into the index form (`a/b/c.rs`).
pub fn to_rel(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut out = String::new();
    for (i, comp) in rel.components().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(comp.as_os_str().to_str()?);
    }
    (!out.is_empty()).then_some(out)
}

impl FileIndex {
    pub fn empty(root: PathBuf) -> Self {
        Self::of(Places::one(root))
    }

    pub fn of(places: Places) -> Self {
        Self {
            places,
            files: Vec::new(),
            version: 0,
        }
    }

    /// An index of `files`, as they are called in `places`.
    pub fn new(places: Places, mut files: Vec<String>) -> Self {
        files.sort_unstable();
        files.dedup();
        Self {
            places,
            files,
            version: 1,
        }
    }

    pub fn places(&self) -> &Places {
        &self.places
    }

    /// The main folder.
    pub fn root(&self) -> &Path {
        self.places.main()
    }

    pub fn files(&self) -> &[String] {
        &self.files
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Changes whenever the file list changes.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn abs(&self, rel: &str) -> PathBuf {
        self.places.abs(rel)
    }

    pub fn rel(&self, abs: &Path) -> Option<String> {
        self.places.rel(abs)
    }

    pub fn contains(&self, rel: &str) -> bool {
        self.files.binary_search_by(|f| f.as_str().cmp(rel)).is_ok()
    }

    pub fn insert(&mut self, rel: String) -> bool {
        match self.files.binary_search(&rel) {
            Ok(_) => false,
            Err(i) => {
                self.files.insert(i, rel);
                self.version += 1;
                true
            }
        }
    }

    /// Removes `rel` and, if it was a directory, everything under it.
    pub fn remove(&mut self, rel: &str) -> usize {
        let prefix = format!("{rel}/");
        let before = self.files.len();
        self.files.retain(|f| f != rel && !f.starts_with(&prefix));
        let removed = before - self.files.len();
        if removed > 0 {
            self.version += 1;
        }
        removed
    }

    /// Replaces the contents of a directory subtree (after rescanning it).
    pub fn replace_dir(&mut self, dir_rel: &str, files: Vec<String>) {
        self.remove(dir_rel);
        for f in files {
            if let Err(i) = self.files.binary_search(&f) {
                self.files.insert(i, f);
            }
        }
        self.version += 1;
    }

    /// Replaces everything (after a full rescan), keeping the version monotonic.
    pub fn replace_all(&mut self, other: FileIndex) {
        self.files = other.files;
        self.version += 1;
    }
}

/// A file somebody looks for, and the line (from 0) they put behind it: `main.rs:42`.
pub fn split_line(query: &str) -> (&str, Option<usize>) {
    let line = query.rsplit_once(':');
    match line.and_then(|(path, n)| Some((path, n.parse::<usize>().ok()?))) {
        Some((path, n)) => (path, Some(n.saturating_sub(1))),
        None => (query, None),
    }
}

/// What a folder is called: the last part of its path.
pub fn folder_name(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn one_folder_is_not_named_and_several_are() {
        let one = Places::one("/w/web".into());
        assert_eq!(one.rel(Path::new("/w/web/src/a.ts")).unwrap(), "src/a.ts");
        assert_eq!(one.rel(Path::new("/w/web")), None);
        assert_eq!(one.abs("src/a.ts"), Path::new("/w/web/src/a.ts"));

        let two = Places::new("/w/web".into(), vec!["/w/api".into()]);
        assert_eq!(two.title(), "web + api");
        assert_eq!(
            two.rel(Path::new("/w/api/src/a.rs")).unwrap(),
            "api/src/a.rs"
        );
        assert_eq!(two.rel(Path::new("/w/api")).unwrap(), "api");
        assert_eq!(two.rel(Path::new("/w/apis/x")), None);
        for path in ["/w/web/src/a.ts", "/w/api/b", "/w/api"] {
            let rel = two.rel(Path::new(path)).unwrap();
            assert_eq!(two.abs(&rel), Path::new(path));
        }
        let (place, inner) = two.split("api/src/a.rs").unwrap();
        assert_eq!((place.name.as_str(), inner), ("api", "src/a.rs"));
        assert_eq!(two.short("api/src/a.rs"), "api: a.rs");
        assert_eq!(one.short("src/a.ts"), "a.ts");
        assert!(two.split("other/x").is_none());
        // What is elsewhere is shown, and opened, by its whole path.
        let other = if cfg!(windows) {
            r"C:\x\c.rs"
        } else {
            "/x/c.rs"
        };
        assert_eq!(two.show(Path::new(other)), other);
        assert_eq!(two.abs(other), Path::new(other));
        assert_eq!(two.renamed(&one, "src/a.ts").unwrap(), "web/src/a.ts");
        assert_eq!((two.names().len(), one.names().len()), (2, 0));
        assert_eq!(two.after(None).as_deref(), Some("web"));
        assert_eq!(two.after(Some("web")).as_deref(), Some("api"));
        assert_eq!((two.after(Some("api")), one.after(None)), (None, None));
        let some = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            let some = two.some_of(&names).into_iter();
            some.map(|p| p.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(some(&["api", "gone"]), ["api"]);
        assert!(some(&["api", "web"]).is_empty() && some(&["gone"]).is_empty());
        assert_eq!(one.renamed(&two, "api/b"), None);
    }

    #[test]
    fn folders_have_names_of_their_own_and_do_not_overlap() {
        let more = ["/b/api", "/c/b/api", "/a/api/src", "/a", "/a/api"];
        let all = Places::new("/a/api".into(), more.map(PathBuf::from).to_vec());
        assert_eq!(all.title(), "api + api (b) + api 2");
    }

    #[test]
    fn worktrees_beside_each_other_are_called_as_their_repositories() {
        let [web, api] = ["/w/web.worktrees/cart", "/w/api.worktrees/cart"].map(PathBuf::from);
        let two = Places::new(web.clone(), vec![api, "/w/docs".into()]);
        assert_eq!(two.title(), "web + api + docs");
        assert_eq!(Places::one(web).title(), "cart");
    }

    #[test]
    fn a_line_behind_a_name_is_a_number() {
        assert_eq!(split_line("main.rs:42"), ("main.rs", Some(41)));
        assert_eq!(split_line("main.rs:"), ("main.rs:", None));
        assert_eq!(split_line("a:b"), ("a:b", None));
    }

    #[test]
    fn a_folder_is_called_by_its_last_part() {
        assert_eq!(folder_name(Path::new("/a/web")), "web");
        assert_eq!(folder_name(Path::new("/")), "/");
    }
}
