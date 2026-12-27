//! What agents ask to be allowed, answered from Hefest.
//!
//! An agent's program runs a hook before it lets the agent do something you have to allow. The
//! hook writes the question into a folder only you can read, and waits for the answer there.
//! An answer counts for that one question. Without one the program asks in its terminal, as it
//! always does: that is what happens when no Hefest is open, too.
//!
//! In the folder are, for each question: `<id>.json`, what is asked; `<id>.lock`, held as long
//! as the hook waits, however it ends; and `<id>.answer`. Every Hefest that shows questions
//! holds `open`, which the hooks can see.

use std::collections::HashMap;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hefest_core::model::agent::Request;
pub use hefest_core::model::agent::{Answer, Wish};
use hefest_sys::{files, local};
use serde::{Deserialize, Serialize};

const OPEN: &str = "open";
/// What was meant for something else must not allow a question that only just came up.
const READ: Duration = Duration::from_millis(500);
const EACH: Duration = Duration::from_millis(100);
/// How often a hook looks whether anybody could answer.
const ANYBODY: Duration = Duration::from_secs(1);

fn word(answer: Answer) -> &'static str {
    match answer {
        Answer::Allow => "allow",
        Answer::Deny => "deny",
        Answer::There => "there",
    }
}

/// A question, as it is written down.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// The file the agent reports to, which tells whose question it is.
    pub agent: PathBuf,
    /// Agents that run since before an update do not say it.
    #[serde(default)]
    pub wish: Wish,
    pub what: String,
    pub whole: bool,
    pub hidden: bool,
    /// Tells the order (milliseconds since the Unix epoch).
    pub at: u64,
}

/// Where the questions are. Agents that may write there could answer themselves, so none are
/// asked of an agent whose folder it is in.
pub fn dir(state_dir: &Path) -> PathBuf {
    state_dir.join("asks")
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn lock_file(dir: &Path, name: &str) -> io::Result<File> {
    let mut open = File::options();
    open.create(true).truncate(false).write(true).read(true);
    open.open(dir.join(name))
}

/// Whether a Hefest is open that shows questions.
fn anybody(dir: &Path) -> bool {
    let Ok(file) = File::options().read(true).write(true).open(dir.join(OPEN)) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

/// In the hook: asks, and waits. `None`: the terminal asks. `begun` is called in any case, when
/// the question can be answered; what it returns says whether it was settled in another way.
pub fn ask<Over: FnMut() -> bool>(
    dir: &Path,
    asked: &Asked,
    patience: Duration,
    begun: impl FnOnce() -> Over,
) -> Option<Answer> {
    let id = local::random(12).ok().filter(|_| anybody(dir));
    let Some(id) = id else {
        begun();
        return None;
    };
    let [question, lock, answer] =
        ["json", "lock", "answer"].map(|kind| dir.join(format!("{id}.{kind}")));
    // Held before there is a question: one without a lock is left over.
    let held = lock_file(dir, &format!("{id}.lock")).ok();
    let held = held.filter(|f| f.try_lock().is_ok());
    let text = serde_json::to_vec(asked).ok().filter(|_| held.is_some());
    let written = text.and_then(|text| files::write_whole(&question, &text).ok());
    let mut over = begun();
    let start = Instant::now();
    let mut looked = Instant::now();
    let mut said = None;
    while written.is_some() && start.elapsed() < patience {
        if let Ok(text) = files::read_text(&answer, 16) {
            let all = [Answer::Allow, Answer::Deny];
            said = all.into_iter().find(|a| word(*a) == text);
            break;
        }
        if over() {
            break;
        }
        if looked.elapsed() > ANYBODY {
            looked = Instant::now();
            if !anybody(dir) {
                break;
            }
        }
        std::thread::sleep(EACH);
    }
    let _ = std::fs::remove_file(&question);
    let _ = std::fs::remove_file(&answer);
    drop(held);
    let _ = std::fs::remove_file(&lock);
    said
}

/// The oldest question of the agent that reports to `events`.
pub fn of(all: &[(Asked, Request)], events: &Path) -> Option<Request> {
    let own = all.iter().find(|(a, _)| a.agent == events);
    own.map(|(_, r)| r.clone())
}

/// In Hefest: the questions that wait.
#[derive(Debug, Default)]
pub struct Asks {
    dir: Option<PathBuf>,
    open: Option<File>,
    /// Since when each could be read.
    seen: HashMap<String, Instant>,
}

impl Asks {
    pub fn new(state_dir: Option<&Path>) -> Self {
        Self {
            dir: state_dir.map(dir),
            open: None,
            seen: HashMap::new(),
        }
    }

    /// Says that somebody is here who can answer.
    fn be_here(&mut self) -> Option<&Path> {
        let dir = self.dir.as_deref()?;
        if self.open.is_none() {
            files::private_dir(dir).ok()?;
            let file = lock_file(dir, OPEN).ok()?;
            // A hook that looks holds it for a moment: then it is tried again next time.
            self.open = file.try_lock_shared().is_ok().then_some(file);
        }
        Some(dir)
    }

    /// All of them, the oldest first.
    pub fn look(&mut self) -> Vec<(Asked, Request)> {
        let Some(dir) = self.be_here().map(Path::to_path_buf) else {
            return Vec::new();
        };
        let mut all = Vec::new();
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_suffix(".json").filter(|id| is_id(id)) else {
                continue;
            };
            let lock = dir.join(format!("{id}.lock"));
            let waits = File::open(&lock)
                .is_ok_and(|f| matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock)));
            if !waits {
                for kind in ["json", "answer", "lock"] {
                    let _ = std::fs::remove_file(dir.join(format!("{id}.{kind}")));
                }
                continue;
            }
            // Answered already; the hook has not seen it yet.
            if dir.join(format!("{id}.answer")).exists() {
                continue;
            }
            let asked = files::read(&entry.path(), 1 << 20).ok();
            let asked = asked.and_then(|text| serde_json::from_slice::<Asked>(&text).ok());
            if let Some(asked) = asked {
                let request = Request {
                    id: id.to_string(),
                    wish: asked.wish,
                    what: asked.what.clone(),
                    whole: asked.whole,
                    hidden: asked.hidden,
                };
                all.push((asked, request));
            }
        }
        self.seen
            .retain(|id, _| all.iter().any(|(_, r)| r.id == *id));
        for (_, r) in &all {
            self.seen.entry(r.id.clone()).or_insert_with(Instant::now);
        }
        all.sort_by(|a, b| (a.0.at, &a.1.id).cmp(&(b.0.at, &b.1.id)));
        all
    }

    /// Answers one. What cannot be seen in full is not allowed from here.
    pub fn answer(&mut self, request: &Request, answer: Answer) -> Result<(), String> {
        let gone = || "It is not waiting for that answer any more".to_string();
        if answer == Answer::Allow && !request.whole {
            return Err("Read it in the agent's terminal, and answer there".into());
        }
        let waits = self.look().into_iter().any(|(_, r)| r == *request);
        let dir = self.dir.as_deref().filter(|_| waits).ok_or_else(gone)?;
        let fresh = |t: &Instant| t.elapsed() < READ;
        if answer == Answer::Allow && self.seen.get(&request.id).is_none_or(fresh) {
            return Err("It has only just asked: read it first".into());
        }
        let to = dir.join(format!("{}.answer", request.id));
        files::write_whole(&to, word(answer).as_bytes())
            .map_err(|e| format!("Cannot answer the agent: {e}"))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn asked(what: &str, whole: bool) -> Asked {
        Asked {
            agent: "/a/events.jsonl".into(),
            wish: Wish::Run,
            what: what.into(),
            whole,
            hidden: false,
            at: 1,
        }
    }

    /// Asks in a thread, as a hook would.
    fn start(dir: &Path, what: Asked) -> std::thread::JoinHandle<Option<Answer>> {
        let dir = dir.to_path_buf();
        std::thread::spawn(move || ask(&dir, &what, Duration::from_secs(20), || || false))
    }

    fn first(asks: &mut Asks) -> Request {
        for _ in 0..200 {
            if let Some((_, r)) = asks.look().into_iter().next() {
                return r;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no question arrived");
    }

    #[test]
    fn a_question_gets_its_own_answer() {
        let state = tempfile::tempdir().unwrap();
        let dir = dir(state.path());
        let mut asks = Asks::new(Some(state.path()));
        assert!(asks.look().is_empty());
        for answer in [Answer::Allow, Answer::Deny] {
            let hook = start(&dir, asked("cargo test", true));
            let request = first(&mut asks);
            assert_eq!(request.what, "cargo test");
            assert_eq!(request.wish, Wish::Run);
            if answer == Answer::Allow {
                assert!(asks.answer(&request, answer).is_err(), "nobody read it yet");
                std::thread::sleep(READ);
            }
            asks.answer(&request, answer).unwrap();
            assert_eq!(hook.join().unwrap(), Some(answer));
            assert!(asks.answer(&request, answer).is_err(), "it is over");
        }
        // The terminal is to ask.
        let hook = start(&dir, asked("ls", true));
        let request = first(&mut asks);
        asks.answer(&request, Answer::There).unwrap();
        assert_eq!(hook.join().unwrap(), None);
        let left = std::fs::read_dir(&dir).unwrap().flatten();
        let left: Vec<_> = left.map(|e| e.file_name()).collect();
        assert_eq!(left, [OPEN], "nothing is left over");
    }

    #[test]
    fn what_cannot_be_read_in_full_is_not_allowed() {
        let state = tempfile::tempdir().unwrap();
        let mut asks = Asks::new(Some(state.path()));
        asks.look();
        let hook = start(&dir(state.path()), asked("rm -rf \u{202e}", false));
        let request = first(&mut asks);
        assert!(asks.answer(&request, Answer::Allow).is_err());
        // Nor with a request that was made up to look different.
        let other = Request {
            whole: true,
            ..request.clone()
        };
        assert!(asks.answer(&other, Answer::Allow).is_err());
        asks.answer(&request, Answer::Deny).unwrap();
        assert_eq!(hook.join().unwrap(), Some(Answer::Deny));
    }

    #[test]
    fn nobody_is_waited_for_when_hefest_is_closed() {
        let state = tempfile::tempdir().unwrap();
        let dir = dir(state.path());
        let long = Duration::from_secs(60);
        let mut told = false;
        let begun = || {
            told = true;
            || panic!("it did not wait")
        };
        assert_eq!(ask(&dir, &asked("ls", true), long, begun), None);
        assert!(told);
        let mut asks = Asks::new(Some(state.path()));
        asks.look();
        let hook = start(&dir, asked("ls", true));
        first(&mut asks);
        let since = Instant::now();
        drop(asks);
        assert_eq!(hook.join().unwrap(), None);
        assert!(since.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn what_a_killed_hook_left_is_cleared_away() {
        let state = tempfile::tempdir().unwrap();
        let mut asks = Asks::new(Some(state.path()));
        asks.look();
        let dir = dir(state.path());
        let text = serde_json::to_vec(&asked("ls", true)).unwrap();
        std::fs::write(dir.join("abc.json"), text).unwrap();
        std::fs::write(dir.join("abc.lock"), "").unwrap();
        assert!(asks.look().is_empty());
        assert!(!dir.join("abc.json").exists() && !dir.join("abc.lock").exists());
    }
}
