//! The conversations with agents, in all repositories: a file with a line for each request,
//! written by the agents' hooks, so also while no Hefest is open. The conversations themselves
//! are the agents' own; this only says which there are and where they can be continued.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use hefest_core::model::agent::{Past, is_session_id};
use serde::{Deserialize, Serialize};

use crate::names;

/// A file larger than this is written anew, a line for each conversation.
const LARGE: u64 = 1024 * 1024;
/// And that many are kept, the latest.
const MOST: usize = 2000;
/// The most that is read.
const LARGEST: u64 = 64 * 1024 * 1024;

/// A line of the file: later ones about a conversation add to earlier ones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Line {
    pub session: String,
    /// `claude`, `copilot`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// Where it can be continued.
    #[serde(skip_serializing_if = "none")]
    pub folder: PathBuf,
    /// The branch it was last on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The name you gave it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What was asked first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<String>,
    /// The times of the first and the last request.
    #[serde(skip_serializing_if = "zero")]
    pub begun: u64,
    #[serde(skip_serializing_if = "zero")]
    pub last: u64,
    /// Taken off the list.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    gone: bool,
}

fn none(path: &Path) -> bool {
    path.as_os_str().is_empty()
}

fn zero(n: &u64) -> bool {
    *n == 0
}

impl Line {
    fn add(&mut self, later: Line) {
        if !later.program.is_empty() {
            self.program = later.program;
        }
        if !none(&later.folder) {
            self.folder = later.folder;
        }
        self.branch = later.branch.or(self.branch.take());
        self.name = later.name.or(self.name.take());
        self.first = self.first.take().or(later.first);
        if self.begun == 0 {
            self.begun = later.begun;
        }
        self.last = self.last.max(later.last);
        self.gone = later.gone;
    }
}

pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("conversations.jsonl")
}

/// Notes a request. The prompt is cut short, and what looks like a password or a key in it is
/// left out.
pub(crate) fn asked(file: &Path, program: &str, folder: &Path, session: &str, prompt: &str) {
    if !is_session_id(session) {
        return;
    }
    let now = crate::now();
    let telling = names::from_request(prompt).map(|_| {
        let (clean, _) = hefest_brain::secrets::redact(prompt);
        let words: Vec<&str> = clean.split_whitespace().collect();
        words.join(" ").chars().take(200).collect()
    });
    let line = Line {
        session: session.into(),
        program: program.into(),
        folder: folder.into(),
        branch: names::branch(folder),
        first: telling,
        begun: now,
        last: now,
        ..Line::default()
    };
    write(file, &line);
}

/// Gives a conversation a name of your own.
pub fn rename(file: &Path, session: &str, name: &str) {
    write(
        file,
        &Line {
            session: session.into(),
            name: Some(name.into()),
            ..Line::default()
        },
    );
}

/// Takes a conversation off the list, until it is continued. The agent still has it.
pub fn remove(file: &Path, session: &str) {
    write(
        file,
        &Line {
            session: session.into(),
            gone: true,
            ..Line::default()
        },
    );
}

/// All conversations, the latest first.
pub fn read(file: &Path) -> Vec<Past> {
    let mut there: HashMap<PathBuf, bool> = HashMap::new();
    let lines = lines(file).into_iter();
    lines
        .map(|line| {
            let first = line.first.unwrap_or_default();
            let title = line.name.or_else(|| names::from_request(&first));
            let is_there = there.entry(line.folder.clone());
            Past {
                gone: !*is_there.or_insert_with(|| line.folder.is_dir()),
                title: title.unwrap_or_else(|| "Untitled conversation".into()),
                session: line.session,
                program: line.program,
                first,
                folder: line.folder,
                branch: line.branch,
                last: line.last,
            }
        })
        .collect()
}

/// A line for each conversation.
fn lines(file: &Path) -> Vec<Line> {
    let bytes = hefest_sys::files::read(file, LARGEST).unwrap_or_default();
    let mut all: HashMap<String, Line> = HashMap::new();
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(line) = serde_json::from_slice::<Line>(line) else {
            continue;
        };
        if is_session_id(&line.session) {
            all.entry(line.session.clone()).or_default().add(line);
        }
    }
    let mut lines: Vec<Line> = all
        .into_iter()
        .map(|(session, line)| Line { session, ..line })
        // One that is only named has nothing to continue.
        .filter(|l| !l.gone && !none(&l.folder))
        .collect();
    lines.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.session.cmp(&b.session)));
    lines
}

fn write(file: &Path, line: &Line) {
    if let Err(e) = try_write(file, line) {
        tracing::warn!("agents: cannot note the conversation: {e}");
    }
}

fn try_write(file: &Path, line: &Line) -> std::io::Result<()> {
    let text = serde_json::to_string(line)? + "\n";
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Several agents write, and one of them may be writing the file anew.
    let mut open = std::fs::OpenOptions::new();
    let lock = open.create(true).truncate(false).write(true);
    let lock = lock.open(file.with_extension("lock"))?;
    lock.lock()?;
    let mut open = std::fs::OpenOptions::new();
    open.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let mut out = open.open(file)?;
    out.write_all(text.as_bytes())?;
    if out.metadata()?.len() < LARGE {
        return Ok(());
    }
    drop(out);
    let mut short = Vec::new();
    for line in lines(file).into_iter().take(MOST) {
        serde_json::to_writer(&mut short, &line)?;
        short.push(b'\n');
    }
    // Not every time, when that did not make it small.
    if short.len() as u64 > LARGE / 2 {
        short.truncate((LARGE / 2) as usize);
        let end = short.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
        short.truncate(end);
    }
    let tmp = hefest_sys::files::temp_beside(file, &short)?;
    std::fs::rename(&tmp, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn conversations_are_noted_named_found_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let file = file(dir.path());
        assert!(read(&file).is_empty());
        let folder = Path::new("/work/anvil");
        asked(&file, "claude", folder, "s1", "/model opus");
        asked(&file, "claude", folder, "s1", "fix the\n  heat loss");
        asked(&file, "claude", folder, "s1", "and the bellows");
        asked(&file, "copilot", Path::new("/work/tongs"), "s2", "bend it");
        asked(&file, "claude", folder, "--bad", "x");
        let all = read(&file);
        assert_eq!(all.len(), 2);
        let one = |s: &str| read(&file).into_iter().find(|t| t.session == s);
        let s1 = one("s1").unwrap();
        assert_eq!(s1.first, "fix the heat loss");
        assert_eq!(s1.title, "Fix the heat loss");
        assert!(s1.gone, "there is no /work/anvil");
        assert!(s1.matches("HEAT anvil") && !s1.matches("heat tongs"));
        rename(&file, "s1", "Furnace");
        assert_eq!(one("s1").unwrap().title, "Furnace");
        assert!(one("s1").unwrap().matches("furnace loss"));
        remove(&file, "s1");
        assert_eq!(one("s1"), None);
        // It is back when it is continued.
        asked(&file, "claude", folder, "s1", "go on");
        assert_eq!(one("s1").unwrap().title, "Furnace");
        // A name alone is nothing to continue, and a broken line hides nothing.
        rename(&file, "s3", "x");
        std::fs::write(&file, std::fs::read_to_string(&file).unwrap() + "{\"se").unwrap();
        assert_eq!(read(&file).len(), 2);
    }

    #[test]
    fn a_key_in_a_request_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = file(dir.path());
        let key = format!("ghp_{}", "a1B2".repeat(10));
        asked(
            &file,
            "claude",
            Path::new("/w"),
            "s",
            &format!("use {key} now"),
        );
        assert!(!std::fs::read_to_string(&file).unwrap().contains(&key));
        assert!(read(&file)[0].first.starts_with("use "));
    }

    #[test]
    fn a_large_file_is_written_anew_and_nothing_written_meanwhile_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let file = file(dir.path());
        let long = "word ".repeat(40);
        let mut text = String::new();
        for n in 0..4000 {
            let line = Line {
                session: format!("old-{}", n % 500),
                program: "claude".into(),
                folder: "/w".into(),
                first: Some(long.clone()),
                begun: 1,
                last: n,
                ..Line::default()
            };
            text += &(serde_json::to_string(&line).unwrap() + "\n");
        }
        assert!(text.len() as u64 > LARGE);
        std::fs::write(&file, text).unwrap();
        std::thread::scope(|s| {
            for n in 0..8 {
                let file = &file;
                s.spawn(move || {
                    for i in 0..5 {
                        asked(
                            file,
                            "claude",
                            Path::new("/w"),
                            &format!("new-{n}-{i}"),
                            "hi",
                        );
                    }
                });
            }
        });
        assert!(std::fs::metadata(&file).unwrap().len() < LARGE);
        let all = read(&file);
        let new = all.iter().filter(|t| t.session.starts_with("new-"));
        assert_eq!(new.count(), 40);
        assert!(all.len() > 500);
    }
}
