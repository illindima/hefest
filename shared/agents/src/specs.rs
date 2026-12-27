//! The files of specs, what the user said about them, and the tests that show whether they are
//! met. What a spec says is in [`hefest_core::model::spec`].
//!
//! A spec is written by an agent, or came with the project. So its tests are only run in folders
//! you trust, and only the commands you have read and allowed. Your answers, your comments and what
//! you saw working are in Hefest's data folder: no file of the project can claim them.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hefest_core::model::spec::{FOLDER, HOW, TEMPLATE};
use hefest_sys::files::{self, leaves};
use serde::{Deserialize, Serialize};

use crate::checks::{self, end, execute, key, top_of};

const LARGE: u64 = 256 * 1024;
const MANY: usize = 500;
const PATIENCE: Duration = Duration::from_secs(15 * 60);

/// Whether a path from the root of a worktree is a spec.
pub fn is_spec(rel: &str) -> bool {
    let name = rel.strip_prefix(FOLDER).and_then(|r| r.strip_prefix('/'));
    let plain = |n: &str| !n.starts_with('.') && !n.contains(['/', '\\', ':']);
    rel != TEMPLATE && name.is_some_and(|n| n.ends_with(".md") && plain(n))
}

/// The specs there are, the one changed last first.
pub fn all(root: &Path) -> Vec<String> {
    let folder = root.join(FOLDER);
    if leaves(root, &folder) {
        return Vec::new();
    }
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let one = |e: std::fs::DirEntry| {
        let rel = format!("{FOLDER}/{}", e.file_name().to_str()?);
        let about = e.metadata().ok().filter(|m| m.is_file())?;
        is_spec(&rel).then_some((about.modified().ok(), rel))
    };
    let mut all: Vec<_> = files.take(MANY).filter_map(one).collect();
    all.sort_by(|a, b| b.cmp(a));
    all.into_iter().map(|(_, rel)| rel).collect()
}

pub fn read(root: &Path, rel: &str) -> Result<String, String> {
    let path = root.join(rel);
    if !is_spec(rel) || leaves(root, &path) {
        return Err(format!("{rel} is not a spec"));
    }
    files::read_text(&path, LARGE).map_err(|e| format!("{rel}: {e}"))
}

/// Puts the page there that says how specs are written, unless there is one.
pub fn prepare(root: &Path) -> Result<PathBuf, String> {
    let path = root.join(TEMPLATE);
    let failed = |e: io::Error| format!("{}: {e}", path.display());
    if leaves(root, &path) {
        return Err(format!("{} leads out of this folder", path.display()));
    }
    std::fs::create_dir_all(root.join(FOLDER)).map_err(failed)?;
    match files::create(&path, HOW.as_bytes()) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(failed(e)),
        _ => Ok(path),
    }
}

/// The page with the rules goes along to a new worktree, where nobody has committed it yet.
pub fn carry(from: &Path, to: &Path) -> Result<(), String> {
    let (own, there) = (from.join(TEMPLATE), to.join(TEMPLATE));
    if leaves(from, &own) || leaves(to, &there) || !own.is_file() || there.exists() {
        return Ok(());
    }
    let failed = |e: io::Error| format!("{}: {e}", there.display());
    let text = files::read_text(&own, LARGE).map_err(failed)?;
    std::fs::create_dir_all(to.join(FOLDER)).map_err(failed)?;
    files::create(&there, text.as_bytes())
        .map(drop)
        .map_err(failed)
}

// ---- what the user said ------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Comment {
    /// The words it is about.
    pub about: String,
    pub text: String,
}

/// What the user said about a spec and has not sent, and what they know of it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Notes {
    /// The text as it was when they last answered to it.
    pub read: Option<String>,
    /// By question.
    pub answers: BTreeMap<String, String>,
    pub comments: Vec<Comment>,
    /// The points they saw working, and when.
    pub seen: BTreeMap<String, u64>,
}

impl Notes {
    fn file(data_dir: &Path, root: &Path, rel: &str) -> PathBuf {
        let own = hefest_brain::store::project_key(&root.join(rel));
        data_dir.join("specs").join(format!("{own}.json"))
    }

    pub fn load(data_dir: &Path, root: &Path, rel: &str) -> Notes {
        let text = files::read(&Notes::file(data_dir, root, rel), LARGE * 4).ok();
        text.and_then(|t| serde_json::from_slice(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path, root: &Path, rel: &str) -> io::Result<()> {
        files::private_dir(&data_dir.join("specs"))?;
        let file = Notes::file(data_dir, root, rel);
        files::write_private(&file, &serde_json::to_vec(self)?)
    }
}

// ---- its tests ---------------------------------------------------------------------------

fn allowed_file(data_dir: &Path) -> PathBuf {
    data_dir.join("spec-tests.json")
}

fn allowed_all(data_dir: &Path) -> io::Result<BTreeMap<String, Vec<String>>> {
    match files::read(&allowed_file(data_dir), files::SMALL) {
        Ok(text) => serde_json::from_slice(&text).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

/// Those of `commands` that the user has not allowed for this repository.
pub fn unknown(data_dir: &Path, root: &Path, commands: &[String]) -> Vec<String> {
    let all = allowed_all(data_dir).ok();
    let known = key(root).and_then(|k| all?.remove(&k)).unwrap_or_default();
    let chosen = checks::command(&checks::file(data_dir), root);
    let new = |c: &&String| !known.contains(c) && chosen.as_ref() != Some(c);
    commands.iter().filter(new).cloned().collect()
}

/// The user has read these, and lets them run in this repository.
pub fn allow(data_dir: &Path, root: &Path, commands: &[String]) -> io::Result<()> {
    let key = key(root).ok_or_else(|| io::Error::other("the folder's name cannot be kept"))?;
    let mut all = allowed_all(data_dir)?;
    let known = all.entry(key).or_default();
    for command in commands {
        if !known.contains(command) {
            known.push(command.clone());
        }
    }
    files::write_private(&allowed_file(data_dir), &serde_json::to_vec_pretty(&all)?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ran {
    NotTrusted,
    /// Nobody has allowed this command.
    NotAllowed,
    Passed,
    /// With the end of its output.
    Failed(String),
    Stopped,
}

/// Runs one of its tests. `own`: a folder for the output. `over`: whether to give up.
pub fn run(
    data_dir: &Path,
    root: &Path,
    own: &Path,
    command: &str,
    mut over: impl FnMut() -> bool,
) -> Ran {
    let (top, trusted) = top_of(data_dir, root);
    if !trusted {
        return Ran::NotTrusted;
    }
    if !unknown(data_dir, root, &[command.to_string()]).is_empty() {
        return Ran::NotAllowed;
    }
    let ran = files::private_dir(own)
        .and_then(|()| execute(command, &top, &own.join("spec.log"), PATIENCE, &mut over));
    match ran {
        Ok(None) => Ran::Stopped,
        Ok(Some((true, _))) => Ran::Passed,
        Ok(Some((false, said))) => Ran::Failed(end(&said)),
        Err(e) => Ran::Failed(format!("It could not be run: {e}")),
    }
}

/// The line of a test's output that says most: the first that names an error, else the last.
pub fn gist(said: &str) -> String {
    let lines = || said.lines().map(str::trim).filter(|l| !l.is_empty());
    let telling = |l: &&str| {
        let l = l.to_lowercase();
        ["error", "expected", "assert", "panicked", "not ok", "✕"]
            .iter()
            .any(|w| l.contains(w))
    };
    let line = lines().find(telling).or_else(|| lines().next_back());
    line.unwrap_or("It said nothing")
        .chars()
        .take(200)
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn specs_are_files_of_one_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(all(root).is_empty());
        let how = prepare(root).unwrap();
        std::fs::write(&how, "# Ours").unwrap();
        prepare(root).unwrap();
        assert_eq!(std::fs::read_to_string(&how).unwrap(), "# Ours");
        std::fs::write(root.join(FOLDER).join("urgent.md"), "# Urgent").unwrap();
        std::fs::write(root.join(FOLDER).join("notes.txt"), "").unwrap();
        assert_eq!(all(root), [".hefest/specs/urgent.md"]);
        assert_eq!(read(root, ".hefest/specs/urgent.md").unwrap(), "# Urgent");
        for no in [
            TEMPLATE,
            "README.md",
            ".hefest/specs/../../a.md",
            ".hefest/specs/a/b.md",
        ] {
            assert!(!is_spec(no) && read(root, no).is_err(), "{no}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let (root, out) = (dir.path().join("root"), dir.path().join("out"));
        std::fs::create_dir_all(root.join(".hefest")).unwrap();
        std::fs::create_dir(&out).unwrap();
        std::fs::write(out.join("a.md"), "secret").unwrap();
        std::os::unix::fs::symlink(&out, root.join(FOLDER)).unwrap();
        assert!(prepare(&root).is_err() && all(&root).is_empty());
        assert!(read(&root, ".hefest/specs/a.md").is_err());
        assert!(!out.join("template.md").exists());
    }

    #[test]
    fn what_was_said_is_kept_apart_from_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (dir.path().join("data"), dir.path().join("root"));
        let rel = ".hefest/specs/a.md";
        assert_eq!(Notes::load(&data, &root, rel), Notes::default());
        let mut notes = Notes::default();
        notes.answers.insert("Who?".into(), "The team".into());
        notes.seen.insert("It blinks".into(), 7);
        notes.save(&data, &root, rel).unwrap();
        assert_eq!(Notes::load(&data, &root, rel), notes);
        let other = Notes::load(&data, &root, ".hefest/specs/b.md");
        assert_eq!(other, Notes::default());
        assert!(!root.exists());
    }

    #[cfg(unix)]
    #[test]
    fn only_what_was_read_and_allowed_runs() {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| {
            let path = dir.path().join(n);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::canonicalize(path).unwrap()
        };
        let (data, root, own) = (at("data"), at("root"), at("own"));
        let go = |command: &str| run(&data, &root, &own, command, || false);
        let (good, bad) = ("touch ran", "echo Error: 13:01; exit 1");
        assert_eq!(go(good), Ran::NotTrusted);
        let trusted = hefest_sys::trust::file(&data);
        hefest_sys::trust::keep(&trusted, &root, true).unwrap();
        assert_eq!(go(good), Ran::NotAllowed);
        assert!(!root.join("ran").exists());
        allow(&data, &root, &[good.into(), bad.into()]).unwrap();
        assert_eq!(go(good), Ran::Passed);
        assert!(root.join("ran").exists());
        assert_eq!(go(bad), Ran::Failed("Error: 13:01".into()));
        // Not a letter more than what was read.
        assert_eq!(go("touch ran "), Ran::NotAllowed);
        // The tests chosen for the project were allowed there.
        checks::set(&checks::file(&data), &root, "true").unwrap();
        assert_eq!(go("true"), Ran::Passed);
        let long = run(&data, &root, &own, good, || true);
        assert!(matches!(long, Ran::Stopped | Ran::Passed));
    }

    #[test]
    fn the_line_that_says_most() {
        assert_eq!(
            gist("ok 1\n  Expected 9:00\nat a.ts\n1 failed\n"),
            "Expected 9:00"
        );
        assert_eq!(gist("one\ntwo\n\n"), "two");
        assert_eq!(gist(""), "It said nothing");
    }
}
