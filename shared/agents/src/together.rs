//! Several agents in one folder: who else is changing a file right now, who changed what, and
//! whether the tests that ran say something about what is there.
//!
//! All of it comes from what the agents report. What a command changed has no author there, and
//! is not given one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use hefest_core::AgentStatus;

use crate::follow::Follow;
use crate::live;

/// One that is at work reports more often than this, unless its program was killed.
const SILENT: Duration = Duration::from_secs(30 * 60);

/// Another agent that is changing a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beside {
    /// Tells it from the others.
    pub id: String,
    pub name: String,
}

/// For each of `files`: the agents beside the one that reports to `events` that are at work and
/// changed it since they were last asked for something. What one did before that is there to be read.
pub fn changing(events: &Path, files: &[PathBuf]) -> Vec<Vec<Beside>> {
    let mut found = vec![Vec::new(); files.len()];
    for (beside, turn) in at_work(events) {
        let turn: Vec<PathBuf> = turn.iter().map(|f| real(Path::new(f))).collect();
        for (file, found) in files.iter().zip(&mut found) {
            if turn.contains(&real(file)) {
                found.push(beside.clone());
            }
        }
    }
    found
}

/// The other agents that are at work, and what they changed in this turn.
fn at_work(events: &Path) -> Vec<(Beside, Vec<String>)> {
    let own = events.parent();
    let Some(name) = events.file_name() else {
        return Vec::new();
    };
    let all = own.and_then(Path::parent).map(std::fs::read_dir);
    let Some(Ok(all)) = all else {
        return Vec::new();
    };
    let mut out: Vec<(Beside, Vec<String>)> = all
        .flatten()
        .map(|entry| entry.path())
        .filter(|folder| Some(folder.as_path()) != own)
        .filter_map(|folder| {
            let events = folder.join(name);
            let age = std::fs::metadata(&events).and_then(|m| m.modified()).ok()?;
            if age.elapsed().is_ok_and(|a| a > SILENT) || live::left(&folder) {
                return None;
            }
            let (follow, last) = Follow::join(events);
            let works = matches!(
                last?.status,
                AgentStatus::Working | AgentStatus::NeedsYou | AgentStatus::Starting
            );
            // One whose tests fail is done as well: it needs you, and changes nothing meanwhile.
            if !works || follow.over || follow.turn.is_empty() {
                return None;
            }
            let id = folder.file_name()?.to_string_lossy().into_owned();
            let name = live::name(&folder).or(follow.name);
            let name = name.unwrap_or_else(|| "another agent".into());
            Some((Beside { id, name }, follow.turn))
        })
        .collect();
    out.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    out
}

/// One path for one file, however it is written.
fn real(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    // It may be gone, or not there yet.
    let folder = path.parent().and_then(|f| std::fs::canonicalize(f).ok());
    match folder.zip(path.file_name()) {
        Some((folder, name)) => folder.join(name),
        None => path.to_path_buf(),
    }
}

/// Which of the agents changed a file of the worktree at `root`: their places in `all`, where each
/// has the files it reported. None: a command did, or somebody by hand.
pub fn authors(root: &Path, rel: &str, all: &[&[(String, usize, usize)]]) -> Vec<usize> {
    let file = root.join(rel);
    let real_file = std::cell::LazyCell::new(|| real(&file));
    let same = |path: &str| {
        let path = Path::new(path);
        // Nearly always one of them ends as the other does, and only then it is looked up.
        path == file || path.file_name() == file.file_name() && real(path) == *real_file
    };
    let mine = |files: &[(String, usize, usize)]| files.iter().any(|(path, ..)| same(path));
    let found = all.iter().enumerate().filter(|(_, files)| mine(files));
    found.map(|(i, _)| i).collect()
}

/// How tests went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Went {
    Running,
    Passed,
    Failed,
    /// The folder is not trusted, so nothing ran.
    NotTrusted,
}

/// Tests that ran, and when they began (seconds since the Unix epoch).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tested {
    pub went: Went,
    pub since: u64,
}

/// What matters of an agent for the tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Did {
    pub tests: Option<Tested>,
    /// When it last changed a file; 0: never.
    pub edited: u64,
}

/// What the tests say about the folder as it is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// None ran.
    None,
    /// Somebody changed a file after they had begun. They may have seen half of it.
    Old,
    Is(Tested),
}

/// The newest tests count, for all agents together.
pub fn verdict(all: &[Did]) -> Verdict {
    let newest = all.iter().enumerate();
    let newest = newest.filter_map(|(i, d)| Some((i, d.tests?)));
    let Some((of, tests)) = newest.max_by_key(|(_, t)| t.since) else {
        return Verdict::None;
    };
    // Its own last change is always before its tests, if only by less than a second.
    let later =
        |(i, d): (usize, &Did)| d.edited > tests.since || i != of && d.edited == tests.since;
    match tests.went {
        Went::Passed | Went::Failed if all.iter().enumerate().any(later) => Verdict::Old,
        _ => Verdict::Is(tests),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::{Value, json};

    fn write(folder: &Path, events: &[Value]) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let path = folder.join("events.jsonl");
        let text: String = events.iter().map(|e| format!("{e}\n")).collect();
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn only_one_at_work_on_the_file_is_in_the_way() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pay.ts");
        std::fs::write(&file, "").unwrap();
        let path = file.display().to_string();
        let own = write(&dir.path().join("run/1"), &[]);
        let ask = json!({"hook_event_name": "UserPromptSubmit", "prompt": "Take a gift card"});
        let edit = json!({"hook_event_name": "PostToolUse", "edits": [[path, 3, 1]]});
        let stop = json!({"hook_event_name": "Stop"});
        let other = dir.path().join("run/2");
        let now = |events: &[Value]| {
            write(&other, events);
            let all = changing(&own, &[file.clone(), dir.path().join("other.ts")]);
            assert!(all[1].is_empty());
            let all = &all[0];
            all.iter().map(|b| b.name.clone()).collect::<Vec<_>>()
        };
        assert!(now(std::slice::from_ref(&ask)).is_empty());
        let named = now(&[ask.clone(), edit.clone()]);
        assert_eq!(named, ["Take a gift card"]);
        // Done, or done with that and asked for something else.
        assert!(now(&[ask.clone(), edit.clone(), stop.clone()]).is_empty());
        assert!(now(&[ask.clone(), edit, stop, ask]).is_empty());
    }

    #[test]
    fn a_file_has_the_authors_who_said_so() {
        let dir = tempfile::tempdir().unwrap();
        let at = |rel: &str| dir.path().join(rel).display().to_string();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/a.rs"), "").unwrap();
        let first = [(at("src/a.rs"), 1, 0), (at("b.rs"), 1, 0)];
        let second = [(at("src/../src/a.rs"), 2, 2)];
        let all: [&[_]; 3] = [&first, &[], &second];
        assert_eq!(authors(dir.path(), "src/a.rs", &all), [0, 2]);
        assert_eq!(authors(dir.path(), "b.rs", &all), [0]);
        assert!(authors(dir.path(), "a.rs", &all).is_empty());
    }

    #[test]
    fn tests_count_until_somebody_changes_something() {
        let did = |went: Option<(Went, u64)>, edited| Did {
            tests: went.map(|(went, since)| Tested { went, since }),
            edited,
        };
        let passed = |since| Some((Went::Passed, since));
        assert_eq!(verdict(&[did(None, 5)]), Verdict::None);
        let is = |went, since| Verdict::Is(Tested { went, since });
        assert_eq!(verdict(&[did(passed(9), 9)]), is(Went::Passed, 9));
        assert_eq!(verdict(&[did(passed(9), 9), did(None, 9)]), Verdict::Old);
        assert_eq!(verdict(&[did(passed(9), 7), did(None, 12)]), Verdict::Old);
        let later = did(Some((Went::Failed, 13)), 12);
        assert_eq!(verdict(&[did(passed(9), 7), later]), is(Went::Failed, 13));
        let runs = did(Some((Went::Running, 9)), 0);
        assert_eq!(verdict(&[runs, did(None, 12)]), is(Went::Running, 9));
    }
}
