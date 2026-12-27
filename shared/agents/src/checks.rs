//! "Done" means tested: a command you chose for a repository runs when an agent wants to stop.
//! While it fails, the agent is sent back with what it said.
//!
//! The command is kept in Hefest's data folder, never read from the project, and it only runs
//! in folders you trust: it runs what the agent wrote.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, UNIX_EPOCH};

use hefest_git::Repo;
use hefest_sys::process::{ProcessTree, shell_command};
use hefest_sys::{files, trust};
use serde::{Deserialize, Serialize};

/// How often an agent is sent back for one request of yours.
pub const TRIES: u32 = 3;
const PATIENCE: Duration = Duration::from_secs(15 * 60);
/// What an agent gets of the output: its end, where the failures are summed up.
const LINES: usize = 80;
const CHARS: usize = 6000;

/// Where the commands are.
pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("checks.json")
}

/// What a command is kept for: the main worktree, so it counts for all of them.
pub(crate) fn key(folder: &Path) -> Option<String> {
    let main = match Repo::discover_as(folder, false) {
        Ok(Some(repo)) => repo.main_tree().ok(),
        _ => None,
    };
    let main = main.or_else(|| std::fs::canonicalize(folder).ok())?;
    main.to_str().map(str::to_string)
}

fn read(file: &Path) -> io::Result<BTreeMap<String, String>> {
    match std::fs::read(file) {
        Ok(text) => serde_json::from_slice(&text).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

/// The command for the repository `folder` is in.
pub fn command(file: &Path, folder: &Path) -> Option<String> {
    let mut all = read(file).ok().filter(|all| !all.is_empty())?;
    all.remove(&key(folder)?)
}

/// Keeps it; an empty one is taken away.
pub fn set(file: &Path, folder: &Path, command: &str) -> io::Result<()> {
    let key = key(folder).ok_or_else(|| io::Error::other("the folder's name cannot be kept"))?;
    let mut all = read(file)?;
    match command.trim() {
        "" => all.remove(&key),
        text => all.insert(key, text.to_string()),
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    files::write_whole(file, &serde_json::to_vec_pretty(&all)?)
}

/// What the tests of a project are usually run with. Only offered: you read it first.
pub fn usual(folder: &Path) -> &'static str {
    let has = |name: &str| folder.join(name).is_file();
    let ends = |end: &str| {
        let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
        all.take(500)
            .any(|e| e.file_name().to_string_lossy().ends_with(end))
    };
    match () {
        () if has("Cargo.toml") => "cargo test",
        () if has("package.json") => "npm test",
        () if has("go.mod") => "go test ./...",
        () if has("pyproject.toml") || has("pytest.ini") => "pytest",
        () if ends(".sln") || ends(".slnx") || ends(".csproj") => "dotnet test",
        () => "",
    }
}

/// What came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The folder is not trusted.
    NotTrusted,
    Passed,
    /// With the end of its output, and how often that was so.
    Failed(String, u32),
    /// Something else happened meanwhile, such as that you wrote to the agent.
    Overtaken,
}

/// What is remembered of an agent's work between its hooks.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Memory {
    /// The files as they were when you asked for something, and when the tests last passed.
    asked: Option<u64>,
    passed: Option<u64>,
    tries: u32,
}

/// The tests of one agent.
#[derive(Debug)]
pub struct Checks {
    command: String,
    folder: PathBuf,
    trusted: bool,
    memory: PathBuf,
}

impl Checks {
    /// `own`: a folder for this agent's files. `None`: no command is set.
    pub fn of(data_dir: &Path, folder: &Path, own: &Path) -> Option<Self> {
        let command = command(&file(data_dir), folder)?;
        let (top, trusted) = top_of(data_dir, folder);
        Some(Self {
            command,
            trusted,
            folder: top,
            memory: own.join("tests.json"),
        })
    }

    fn remembered(&self) -> Memory {
        let text = files::read(&self.memory, 4096).ok();
        text.and_then(|t| serde_json::from_slice(&t).ok())
            .unwrap_or_default()
    }

    fn remember(&self, memory: &Memory) {
        if let Ok(text) = serde_json::to_vec(memory) {
            let _ = files::write_whole(&self.memory, &text);
        }
    }

    /// You asked for something: what is there now is not the agent's doing.
    pub fn begin(&self) {
        self.remember(&Memory {
            asked: self.now(),
            tries: 0,
            ..self.remembered()
        });
    }

    /// Whether there is something to test.
    pub fn due(&self) -> bool {
        let (now, memory) = (self.now(), self.remembered());
        now.is_none() || memory.tries > 0 || (now != memory.asked && now != memory.passed)
    }

    /// Runs the command. `over`: whether to give up.
    pub fn run(&self, over: impl FnMut() -> bool) -> Outcome {
        self.run_for(PATIENCE, over)
    }

    fn run_for(&self, patience: Duration, mut over: impl FnMut() -> bool) -> Outcome {
        if !self.trusted {
            return Outcome::NotTrusted;
        }
        let before = self.now();
        let log = self.memory.with_file_name("tests.log");
        let ran = execute(&self.command, &self.folder, &log, patience, &mut over);
        let (ok, said) = match ran {
            Ok(Some(done)) => done,
            Ok(None) => return Outcome::Overtaken,
            Err(e) => (false, format!("It could not be run: {e}")),
        };
        let mut memory = self.remembered();
        if ok {
            (memory.passed, memory.tries) = (before, 0);
        } else {
            memory.tries += 1;
        }
        self.remember(&memory);
        match ok {
            true => Outcome::Passed,
            false => Outcome::Failed(end(&said), memory.tries),
        }
    }

    fn now(&self) -> Option<u64> {
        state(&self.folder, self.trusted)
    }
}

/// The worktree a folder is in, and whether it is trusted.
pub(crate) fn top_of(data_dir: &Path, folder: &Path) -> (PathBuf, bool) {
    let repo = Repo::discover_as(folder, false).ok().flatten();
    let top = repo.map_or(folder.to_path_buf(), |r| r.workdir().to_path_buf());
    let trusts = trust::file(data_dir);
    let said = [folder, &top].map(|f| trust::answer(&trusts, f));
    let trusted = said.contains(&Some(true)) && !said.contains(&Some(false));
    (top, trusted)
}

/// The state of the files, as a number. `None`: that cannot be said.
fn state(folder: &Path, trusted: bool) -> Option<u64> {
    let repo = Repo::discover_as(folder, trusted).ok()??;
    let status = repo.status().ok()?;
    let mut hash = DefaultHasher::new();
    repo.head_commit().hash(&mut hash);
    for entry in &status.entries {
        entry.path.hash(&mut hash);
        let about = repo.abs(&entry.path).symlink_metadata().ok();
        let time = about.as_ref().and_then(|m| m.modified().ok());
        let time = time.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        (about.map(|m| m.len()), time).hash(&mut hash);
    }
    Some(hash.finish())
}

/// Runs a command, whose output goes to a file. `None`: it was given up.
pub(crate) fn execute(
    command: &str,
    folder: &Path,
    log_file: &Path,
    patience: Duration,
    over: &mut impl FnMut() -> bool,
) -> io::Result<Option<(bool, String)>> {
    let log = std::fs::File::create(log_file)?;
    let mut cmd = shell_command(command);
    cmd.current_dir(folder)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    for name in crate::hooks::OWN {
        cmd.env_remove(name);
    }
    let (mut child, mut tree) = ProcessTree::spawn(&mut cmd)?;
    let start = Instant::now();
    let ended = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        let late = start.elapsed() > patience;
        if late || over() {
            tree.kill();
            let _ = child.wait();
            if late {
                break None;
            }
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut said = tail(log_file)?;
    if ended.is_none() {
        let minutes = patience.as_secs() / 60;
        said.push_str(&format!("\nIt was stopped after {minutes} minutes."));
    }
    Ok(Some((ended.is_some_and(|s| s.success()), said)))
}

/// The last part of a file, which may be large.
fn tail(path: &Path) -> io::Result<String> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let most = CHARS as u64 * 4;
    let from = file.metadata()?.len().saturating_sub(most);
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.take(most).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(crate) fn end(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let text = lines[lines.len().saturating_sub(LINES)..].join("\n");
    let skip = text.chars().count().saturating_sub(CHARS);
    let shown = |c: &char| *c == '\n' || *c == '\t' || !c.is_control();
    text.chars().skip(skip).filter(shown).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let mut cmd = std::process::Command::new("git");
        let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
        let out = cmd.arg("-C").arg(dir).args(who).args(args).output();
        let out = out.unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    struct Place {
        _dir: tempfile::TempDir,
        data: PathBuf,
        repo: PathBuf,
        #[cfg_attr(windows, allow(dead_code))]
        own: PathBuf,
    }

    fn place() -> Place {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| {
            // Git on Windows does not take the long form of a path.
            let path = dunce::canonicalize(dir.path()).unwrap().join(n);
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        let (data, repo, own) = (at("data"), at("repo"), at("own"));
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "First"]);
        Place {
            _dir: dir,
            data,
            repo,
            own,
        }
    }

    #[test]
    fn a_command_counts_for_every_worktree() {
        let p = place();
        let tree = p.repo.with_file_name("tree");
        git(&p.repo, &["worktree", "add", "-q", tree.to_str().unwrap()]);
        let file = file(&p.data);
        assert_eq!(command(&file, &p.repo), None);
        set(&file, &tree, "  cargo test ").unwrap();
        assert_eq!(command(&file, &p.repo).as_deref(), Some("cargo test"));
        assert_eq!(command(&file, &tree).as_deref(), Some("cargo test"));
        set(&file, &p.repo, "").unwrap();
        assert_eq!(command(&file, &tree), None);
        std::fs::write(p.repo.join("Cargo.toml"), "").unwrap();
        assert_eq!(usual(&p.repo), "cargo test");
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_is_sent_back_until_the_tests_pass() {
        let p = place();
        let of = || Checks::of(&p.data, &p.repo, &p.own);
        assert!(of().is_none());
        set(
            &file(&p.data),
            &p.repo,
            "grep two a.txt || { echo no two; exit 1; }",
        )
        .unwrap();
        std::fs::write(p.repo.join("mine"), "").unwrap();
        of().unwrap().begin();
        // What was changed before is not the agent's.
        assert!(!of().unwrap().due());
        std::fs::write(p.repo.join("a.txt"), "three\n").unwrap();
        assert!(of().unwrap().due());
        assert_eq!(of().unwrap().run(|| false), Outcome::NotTrusted);
        trust::keep(&trust::file(&p.data), &p.repo, true).unwrap();
        let said = |n| Outcome::Failed("no two".into(), n);
        assert_eq!(of().unwrap().run(|| false), said(1));
        assert_eq!(of().unwrap().run(|| false), said(2));
        std::fs::write(p.repo.join("a.txt"), "two\n").unwrap();
        assert_eq!(of().unwrap().run(|| false), Outcome::Passed);
        assert!(!of().unwrap().due(), "they passed on just that");
        std::fs::write(p.repo.join("a.txt"), "two and more\n").unwrap();
        assert!(of().unwrap().due());
    }

    #[cfg(unix)]
    #[test]
    fn it_does_not_go_on_forever() {
        let p = place();
        set(&file(&p.data), &p.repo, "echo begun; sleep 60").unwrap();
        trust::keep(&trust::file(&p.data), &p.repo, true).unwrap();
        let checks = Checks::of(&p.data, &p.repo, &p.own).unwrap();
        let start = Instant::now();
        assert_eq!(checks.run(|| true), Outcome::Overtaken);
        let late = checks.run_for(Duration::from_millis(500), || false);
        assert!(matches!(late, Outcome::Failed(said, 1) if said.contains("was stopped")));
        assert!(start.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn the_end_of_the_output_is_kept() {
        let all: Vec<String> = (0..500).map(|n| format!("line {n}\u{1b}")).collect();
        let kept = end(&all.join("\n"));
        assert!(kept.ends_with("line 499") && !kept.contains("line 400\n"));
        assert_eq!(end("").len(), 0);
    }
}
