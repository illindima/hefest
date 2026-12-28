//! Agents that go on when Hefest is closed. Each has a keeper: this program again, run with
//! `keep`, which has the agent's terminal (see [`hefest_term::keep`]) and ends with it. One for
//! each, so that none takes others along, and one started before an update goes on after it.
//!
//! A keeper has a folder of its own, in one only you can read. In it are, besides its door:
//!
//! - `start.json`: what to run, read and deleted by the keeper;
//! - `alive`: locked while the keeper runs, however it ends;
//! - `record.json`: what others see of the agent, written by the keeper alone;
//! - the agent's own files, such as its events (see [`crate::start`]).

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use hefest_core::AgentStatus;
use hefest_sys::{files, local, process};
use hefest_term::keep::{Keep, Open, serve};
use hefest_term::{Spawn, Terminal};
use serde::{Deserialize, Serialize};

use crate::follow::Follow;
use crate::start::events;

const START: &str = "start.json";
const ALIVE: &str = "alive";
const RECORD: &str = "record.json";

/// How long a keeper may take to start, and one that runs to answer.
const STARTS: Duration = Duration::from_secs(20);
const ANSWERS: Duration = Duration::from_secs(3);

/// An agent that nobody looked at and that did nothing for this long is ended, if its
/// conversation can be continued.
const FORGOTTEN: Duration = Duration::from_secs(24 * 60 * 60);

/// What a keeper says about its agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub program: String,
    pub name: String,
    pub folder: PathBuf,
    /// When it started (seconds since the Unix epoch).
    pub started: u64,
}

#[derive(Serialize, Deserialize)]
struct ToRun {
    record: Record,
    size: (u16, u16),
    program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    env: Vec<(String, String)>,
}

/// What a window may want noted.
#[derive(Serialize, Deserialize)]
struct Noted {
    name: String,
}

/// The folders of all keepers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keepers {
    dir: PathBuf,
    /// The program that keeps: this one.
    hefest: PathBuf,
}

impl Keepers {
    pub fn new(state_dir: &Path, hefest: PathBuf) -> Self {
        Self {
            dir: state_dir.join("live"),
            hefest,
        }
    }

    pub fn folder(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    /// What an agent reports to.
    pub fn events(&self, id: &str) -> PathBuf {
        events(&self.folder(id))
    }

    /// A new folder for an agent; none where agents cannot be kept.
    pub fn make(&self) -> Option<String> {
        let id = local::random(6).ok()?;
        let folder = self.folder(&id);
        if !local::fits(&folder) {
            tracing::warn!("agents: {} is too long for a socket", folder.display());
            return None;
        }
        files::private_dir(&self.dir).ok()?;
        files::private_dir(&folder).ok()?;
        Some(id)
    }

    pub fn record(&self, id: &str) -> Option<Record> {
        read(&self.folder(id))
    }

    /// The running agent that has this conversation.
    pub fn having(&self, session: &str) -> Option<String> {
        let ids = self.list().into_iter().map(|(id, _)| id);
        ids.into_iter().find(|id| {
            let last = Follow::join(events(&self.folder(id))).1;
            last.and_then(|n| n.session).as_deref() == Some(session)
        })
    }

    /// Whether that agent is still running.
    pub fn is_live(&self, id: &str) -> bool {
        known(id) && self.folder(id).join(RECORD).is_file() && !self.dead(id)
    }

    /// Nobody holds the lock of a keeper that is gone. One that cannot be asked counts as there.
    fn dead(&self, id: &str) -> bool {
        let folder = self.folder(id);
        matches!(folder.join(ALIVE).try_exists(), Ok(false)) || left(&folder)
    }

    /// Starts `spawn` with a keeper in the folder of `id`.
    pub fn start(&self, id: &str, program: &str, spawn: &Spawn, size: (u16, u16)) -> Open {
        let run = ToRun {
            record: Record {
                program: program.into(),
                name: spawn.name.clone(),
                folder: spawn.cwd.clone(),
                started: crate::now(),
            },
            size,
            program: spawn.program.clone(),
            args: spawn.args.clone(),
            cwd: spawn.cwd.clone(),
            env: spawn.env.clone(),
        };
        let (folder, hefest) = (self.folder(id), self.hefest.clone());
        Box::new(move || {
            let no = |e: std::io::Error| format!("cannot start it on its own: {e}");
            let run = serde_json::to_vec(&run).map_err(|e| no(e.into()))?;
            files::create(&folder.join(START), &run).map_err(no)?;
            let mut keeper = process::background_command(&hefest);
            keeper.arg("keep").arg(&folder);
            // Not the project's: that could not be deleted on Windows then.
            keeper.current_dir(hefest.parent().unwrap_or(Path::new("/")));
            process::start_apart(&mut keeper).map_err(no)?;
            Ok((folder, STARTS))
        })
    }

    /// Finds the keeper of an agent that is running.
    pub fn join(&self, id: &str) -> Open {
        let folder = self.folder(id);
        Box::new(move || Ok((folder, ANSWERS)))
    }

    /// The agents that are running, the oldest first, with their ids. What is left of others is
    /// cleared away.
    pub fn list(&self) -> Vec<(String, Record)> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut all = Vec::new();
        for entry in entries.flatten() {
            let id = entry.file_name().to_string_lossy().into_owned();
            if !known(&id) {
                continue;
            }
            let folder = entry.path();
            if self.is_live(&id) {
                if let Some(record) = read(&folder) {
                    all.push((id, record));
                }
                continue;
            }
            // It may be one that is just being started.
            let age = entry.metadata().and_then(|m| m.modified());
            let age = age.ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a > STARTS * 3) && self.dead(&id) {
                let _ = std::fs::remove_dir_all(&folder);
            }
        }
        all.sort_by(|a, b| (a.1.started, &a.0).cmp(&(b.1.started, &b.0)));
        all
    }

    /// Ends all of them, at the same time: each may take a moment. Which did not end.
    pub fn stop_all(&self) -> Result<(), String> {
        let all = self.list();
        let wrong: Vec<String> = std::thread::scope(|s| {
            let each = all.iter().map(|(id, r)| (r, s.spawn(|| self.stop(id))));
            let each: Vec<_> = each.collect();
            let ended = each.into_iter().filter_map(|(r, t)| {
                let e = t.join().unwrap_or(Err("it does not end".into())).err()?;
                Some(format!("{} is still running: {e}", r.name))
            });
            ended.collect()
        });
        match wrong.is_empty() {
            true => Ok(()),
            false => Err(wrong.join("; ")),
        }
    }

    /// Ends an agent, wherever it is shown. Whether it did.
    pub fn stop(&self, id: &str) -> Result<(), String> {
        let spawn = Spawn {
            name: String::new(),
            program: PathBuf::new(),
            args: Vec::new(),
            cwd: PathBuf::new(),
            env: Vec::new(),
        };
        let (woke, wake) = std::sync::mpsc::channel();
        let notify = std::sync::Arc::new(move || {
            let _ = woke.send(());
        });
        let mut t = Terminal::join(spawn, 80, 24, notify, self.join(id))?;
        t.kill();
        let started = std::time::Instant::now();
        while t.exit().is_none() && started.elapsed() < ANSWERS * 3 {
            let _ = wake.recv_timeout(Duration::from_millis(100));
        }
        // Its keeper tidies up after it. Until then it would still be listed.
        while t.exit().is_some() && self.is_live(id) && started.elapsed() < ANSWERS * 3 {
            std::thread::sleep(Duration::from_millis(10));
        }
        match (t.exit(), t.failed()) {
            // The connection may close before the last word came through.
            (Some(_), _) if !self.is_live(id) => Ok(()),
            (_, Some(e)) => Err(e),
            (Some(_), None) => Ok(()),
            (None, None) => Err("it does not end".into()),
        }
    }
}

/// Gives a kept agent another name, for everyone to see.
pub fn rename(terminal: &Terminal, name: &str) {
    let noted = Noted { name: name.into() };
    if let Ok(bytes) = serde_json::to_vec(&noted) {
        terminal.note(&bytes);
    }
}

/// Whether this can be the name of a keeper's folder. It may come from a saved layout, and
/// folders are deleted here.
fn known(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What the agent kept in this folder is called.
pub(crate) fn name(folder: &Path) -> Option<String> {
    Some(read(folder)?.name)
}

/// The folder had a keeper, and it is gone.
pub(crate) fn left(folder: &Path) -> bool {
    match File::open(folder.join(ALIVE)) {
        Ok(f) => !matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock)),
        Err(_) => false,
    }
}

fn read(folder: &Path) -> Option<Record> {
    let bytes = files::read(&folder.join(RECORD), 64 * 1024).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write(folder: &Path, record: &Record) {
    let value = serde_json::to_value(record).unwrap_or_default();
    if let Err(e) = crate::hooks::write(&folder.join(RECORD), &value) {
        tracing::warn!("agents: cannot write what is running: {e}");
    }
}

/// `hefest keep <folder>`: keeps the agent described there until it ends.
pub fn main(folder: &Path) {
    process::stand_alone();
    let alive = File::create(folder.join(ALIVE));
    let Ok(alive) = alive.and_then(|f| f.lock().map(|()| f)) else {
        return;
    };
    let start = folder.join(START);
    let run = files::read(&start, files::SMALL).ok();
    let run = run.and_then(|b| serde_json::from_slice::<ToRun>(&b).ok());
    // It has what the agent was started with.
    let _ = std::fs::remove_file(&start);
    let Some(run) = run else {
        return;
    };
    let mut record = run.record;
    write(folder, &record);
    let noted = folder.to_path_buf();
    let followed = events(folder);
    let keep = Keep {
        spawn: Spawn {
            name: record.name.clone(),
            program: run.program,
            args: run.args,
            cwd: run.cwd,
            env: run.env,
        },
        size: run.size,
        note: Box::new(move |bytes| {
            if let Ok(Noted { name }) = serde_json::from_slice(bytes) {
                record.name = name;
                write(&noted, &record);
            }
        }),
        enough: Box::new(move |quiet| {
            quiet > FORGOTTEN && {
                let news = Follow::join(followed.clone()).1;
                news.is_some_and(|n| n.session.is_some() && n.status != AgentStatus::Working)
            }
        }),
    };
    match serve(folder, keep) {
        Ok(_) => {
            // Windows deletes no file that is open.
            drop(alive);
            let _ = std::fs::remove_dir_all(folder);
        }
        // The window reads why. What is left is cleared away later.
        Err(_) => {
            let _ = std::fs::remove_file(folder.join(RECORD));
        }
    }
}

/// Makes a folder look like that of a running agent, while the file is held.
#[cfg(test)]
pub(crate) fn pretend(folder: &Path, program: &str, name: &str) -> File {
    let record = Record {
        program: program.into(),
        name: name.into(),
        folder: "/w".into(),
        started: 1,
    };
    write(folder, &record);
    let lock = File::create(folder.join(ALIVE));
    let lock = lock.and_then(|f| f.lock().map(|()| f));
    lock.unwrap_or_else(|e| panic!("{e}"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// A program that another test starts holds every lock of this process until it runs, also
    /// one that was just let go.
    fn soon(is_so: impl Fn() -> bool) -> bool {
        (0..200).any(|_| {
            let done = is_so();
            if !done {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            done
        })
    }

    #[test]
    fn only_running_agents_are_listed_and_what_is_left_is_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let keepers = Keepers::new(dir.path(), "hefest".into());
        assert!(keepers.list().is_empty());
        let (live, dead, new) = (
            keepers.make().unwrap(),
            keepers.make().unwrap(),
            keepers.make().unwrap(),
        );
        let _lock = pretend(&keepers.folder(&live), "claude", "claude 1");
        drop(pretend(&keepers.folder(&dead), "claude", "claude 2"));
        assert!(keepers.is_live(&live) && soon(|| !keepers.is_live(&dead)));
        assert!(!keepers.is_live("../x") && !keepers.is_live(""));
        let ids = |k: &Keepers| k.list().into_iter().map(|l| l.0).collect::<Vec<_>>();
        assert!(soon(|| ids(&keepers) == [live.as_str()]));
        // Not at once: it could be starting.
        assert!(keepers.folder(&new).exists() && keepers.folder(&dead).exists());
        // A folder's time cannot be set this way on Windows.
        if cfg!(windows) {
            return;
        }
        let old = std::time::SystemTime::now() - STARTS * 4;
        for id in [&live, &dead, &new] {
            let f = File::open(keepers.folder(id)).unwrap();
            f.set_modified(old).unwrap();
        }
        assert!(soon(|| ids(&keepers) == [live.as_str()]));
        let gone = |id: &str| !keepers.folder(id).exists();
        assert!(gone(&new) && gone(&dead));
    }
}
