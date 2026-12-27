//! Reads what an agent reports, and says what it is doing.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use hefest_core::AgentStatus;
use hefest_core::model::agent::is_session_id;
use serde_json::Value;

use crate::checks::TRIES;
use crate::names;
use crate::together::{Did, Tested, Went};

/// Something new about an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct News {
    pub status: AgentStatus,
    /// What it works on, or what it asks.
    pub detail: String,
    /// The conversation, to continue it later.
    pub session: Option<String>,
    /// When (seconds since the Unix epoch).
    pub at: u64,
}

/// An agent's file of events, and what has been read of it.
#[derive(Debug)]
pub struct Follow {
    path: PathBuf,
    read: u64,
    /// It reports, so its terminal need not be watched.
    pub heard: bool,
    /// The files it changed, with the lines it added and removed.
    pub files: Vec<(String, usize, usize)>,
    /// A name for the conversation, from its first request.
    pub name: Option<String>,
    /// How many answers it gave, and the last one.
    pub answers: (u64, String),
    /// What you asked for last, and when.
    pub request: Option<(String, u64)>,
    /// The files it changed since then.
    pub turn: Vec<String>,
    /// It has stopped since then.
    pub over: bool,
    /// The tests it had to pass, and when it last changed something.
    pub did: Did,
    status: AgentStatus,
    /// The tool it wanted to use last.
    tool: String,
    /// It asked something that is known word for word.
    asked: bool,
}

impl Follow {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            read: 0,
            heard: false,
            files: Vec::new(),
            name: None,
            answers: (0, String::new()),
            request: None,
            turn: Vec::new(),
            over: false,
            did: Did::default(),
            status: AgentStatus::Starting,
            tool: String::new(),
            asked: false,
        }
    }

    /// For an agent that has been running: everything until now, as one piece of news.
    pub fn join(path: PathBuf) -> (Self, Option<News>) {
        let mut follow = Self::new(path);
        let all = follow.news();
        let session = all.iter().rev().find_map(|n| n.session.clone());
        // Since when, not when it was last said.
        let last = all.last().map(|last| {
            let same = all.iter().rev().take_while(|n| n.status == last.status);
            News {
                session,
                at: same.last().map_or(last.at, |n| n.at),
                ..last.clone()
            }
        });
        (follow, last)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What happened since the last time.
    pub fn news(&mut self) -> Vec<News> {
        let lines = self.lines();
        self.heard |= !lines.is_empty();
        lines.iter().filter_map(|e| self.hear(e)).collect()
    }

    fn lines(&mut self) -> Vec<Value> {
        lines(&self.path, &mut self.read)
    }

    fn hear(&mut self, event: &Value) -> Option<News> {
        let s = |k: &str| event.get(k).and_then(Value::as_str).unwrap_or("");
        let line = |text: &str| hefest_brain::one_line(text, 60);
        let edits = event.get("edits").and_then(Value::as_array);
        let at = event.get("at").and_then(Value::as_u64);
        let at = at.unwrap_or_else(crate::now);
        for edit in edits.into_iter().flatten() {
            self.edited(edit, at);
        }
        self.tested(event, at);
        match s("hook_event_name") {
            "Stop" => self.over = true,
            "UserPromptSubmit" | "PreToolUse" => self.over = false,
            "HefestTests" if s("state") == "back" => self.over = false,
            _ => {}
        }
        let current = self.status;
        let (status, detail) = match s("hook_event_name") {
            "SessionStart" => (AgentStatus::Idle, String::new()),
            "UserPromptSubmit" => {
                if self.name.is_none() {
                    self.name = names::from_request(s("prompt"));
                }
                self.request = Some((s("prompt").to_string(), at));
                self.turn.clear();
                (AgentStatus::Working, line(s("prompt")))
            }
            "PreToolUse" => {
                let (tool, question) = (s("tool_name"), s("question"));
                self.tool = tool_line(event);
                self.asked = true;
                match tool {
                    _ if !question.is_empty() => (AgentStatus::NeedsYou, question.to_string()),
                    "ask_user" | "AskUserQuestion" => {
                        (AgentStatus::NeedsYou, "has a question".into())
                    }
                    "ExitPlanMode" => (
                        AgentStatus::NeedsYou,
                        "has a plan for you to approve".into(),
                    ),
                    _ => {
                        self.asked = false;
                        (AgentStatus::Working, self.tool.clone())
                    }
                }
            }
            // Hefest can answer it, and shows it whole.
            "PermissionRequest" => {
                self.asked = true;
                (
                    AgentStatus::NeedsYou,
                    format!("permission for {}", asks(event)),
                )
            }
            "HefestAnswered" if event["allowed"] == true => {
                (AgentStatus::Working, self.tool.clone())
            }
            "HefestAnswered" => (AgentStatus::Working, "goes on without it".into()),
            "HefestWarned" => (AgentStatus::Working, line(s("message"))),
            "HefestTests" => match s("state") {
                "run" => (AgentStatus::Working, "the tests run".into()),
                "back" => {
                    let n = event.get("try").and_then(Value::as_u64).unwrap_or(1);
                    let text = format!("sent back: the tests fail ({n} of {TRIES})");
                    (AgentStatus::Working, text)
                }
                "failed" => (AgentStatus::NeedsYou, "is done, but the tests fail".into()),
                "passed" => (AgentStatus::Done, "the tests pass".into()),
                _ => (
                    AgentStatus::Done,
                    "not tested: you did not trust its folder".into(),
                ),
            },
            // You stopped it, so you know.
            "Interrupt" => (AgentStatus::Idle, "stopped".into()),
            // It was allowed to, or got its answer.
            "PostToolUse" | "PostToolUseFailure" if current == AgentStatus::NeedsYou => {
                (AgentStatus::Working, tool_line(event))
            }
            "Notification" => {
                let text = s("message");
                // Some only tell, such as that a command in the background ended.
                let asks = ["permission", "elicitation", "idle"];
                let kind = s("notification_type");
                if !kind.is_empty() && !asks.iter().any(|a| kind.contains(a)) {
                    return None;
                }
                // The reminder after a minute of waiting repeats what Stop already said.
                if text.contains("waiting for your input") && current != AgentStatus::Working {
                    return None;
                }
                // The question itself says more.
                if current == AgentStatus::NeedsYou && self.asked {
                    return None;
                }
                let text = text
                    .trim_start_matches("Claude ")
                    .trim_start_matches("Copilot ")
                    .replace("needs your permission to use", "permission for");
                let wanted = text.strip_prefix("permission for ");
                match wanted.filter(|t| self.tool.starts_with(t.trim())) {
                    // `Bash cargo test`, not only `Bash`.
                    Some(_) => (
                        AgentStatus::NeedsYou,
                        format!("permission for {}", self.tool),
                    ),
                    None => (AgentStatus::NeedsYou, line(&text)),
                }
            }
            "Stop" => {
                self.answers = (self.answers.0 + 1, s("answer").to_string());
                (AgentStatus::Done, String::new())
            }
            "SessionEnd" => (AgentStatus::Exited, String::new()),
            _ => return None,
        };
        self.status = status;
        let session = Some(s("session_id").to_string()).filter(|s| is_session_id(s));
        Some(News {
            status,
            detail: detail.chars().filter(|c| !c.is_control()).collect(),
            session,
            at,
        })
    }

    fn tested(&mut self, event: &Value, at: u64) {
        let running = |t: &mut Tested| t.went == Went::Running;
        let went = match event.get("hook_event_name").and_then(Value::as_str) {
            Some("HefestTests") => match event.get("state").and_then(Value::as_str) {
                Some("run") => Went::Running,
                Some("passed") => Went::Passed,
                Some("back" | "failed") => Went::Failed,
                _ => Went::NotTrusted,
            },
            // They were given up.
            Some("UserPromptSubmit" | "Interrupt" | "SessionEnd") => {
                self.did.tests.take_if(running);
                return;
            }
            _ => return,
        };
        let began = self.did.tests.filter(|t| t.went == Went::Running);
        let since = began.filter(|_| went != Went::Running).map(|t| t.since);
        let since = since.unwrap_or(at);
        self.did.tests = Some(Tested { went, since });
    }

    fn edited(&mut self, edit: &Value, at: u64) {
        let count = |i: usize| edit.get(i).and_then(Value::as_u64).map(|n| n as usize);
        let path = edit.get(0).and_then(Value::as_str);
        let (Some(path), Some(added), Some(removed)) = (path, count(1), count(2)) else {
            return;
        };
        self.did.edited = self.did.edited.max(at);
        if !self.turn.iter().any(|f| f == path) {
            self.turn.push(path.to_string());
        }
        match self.files.iter_mut().find(|f| f.0 == path) {
            Some(f) => {
                f.1 += added;
                f.2 += removed;
            }
            None => self.files.push((path.to_string(), added, removed)),
        }
    }
}

/// What was written to a file after `read`, as whole lines; one being written is read next time.
pub(crate) fn lines(path: &Path, read: &mut u64) -> Vec<Value> {
    let bytes = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        file.seek(SeekFrom::Start(*read))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = bytes().unwrap_or_default();
    let Some(end) = bytes.iter().rposition(|b| *b == b'\n') else {
        return Vec::new();
    };
    *read += end as u64 + 1;
    let lines = bytes[..end].split(|b| *b == b'\n');
    lines
        .filter_map(|l| serde_json::from_slice(l).ok())
        .collect()
}

/// The first line of what it wants to do.
fn asks(event: &Value) -> String {
    let wants = event.get("wants").and_then(Value::as_str).unwrap_or("");
    let tool = event.get("tool_name").and_then(Value::as_str);
    match hefest_brain::one_line(wants, 200) {
        line if line.is_empty() => tool.unwrap_or("something").to_string(),
        line => line,
    }
}

/// `Edit src/main.rs`, `Bash cargo test`, ...
fn tool_line(event: &Value) -> String {
    let tool = event.get("tool_name").and_then(Value::as_str);
    let input = event.get("tool_input");
    let keys = [
        "file_path",
        "command",
        "pattern",
        "url",
        "query",
        "description",
        "path",
    ];
    let mut args = keys.iter().filter_map(|k| input?.get(*k)?.as_str());
    let arg = hefest_brain::one_line(args.next().unwrap_or(""), 50);
    // Copilot's names are small.
    let mut name = tool.unwrap_or("Tool").chars();
    let first = name.next().map(|c| c.to_ascii_uppercase());
    let name: String = first.into_iter().chain(name).collect();
    format!("{name} {arg}").trim_end().to_string()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;
    use std::io::Write;

    use AgentStatus::{Done, Idle, NeedsYou, Working};

    fn after(events: &[Value]) -> (Follow, Vec<Option<(AgentStatus, String)>>) {
        let mut f = Follow::new(PathBuf::new());
        let heard = events.iter().map(|e| {
            let news = f.hear(e)?;
            Some((news.status, news.detail))
        });
        let heard = heard.collect();
        (f, heard)
    }

    fn event(name: &str, more: Value) -> Value {
        let mut e = json!({"hook_event_name": name});
        let more = more.as_object().unwrap().clone();
        e.as_object_mut().unwrap().extend(more);
        e
    }

    fn says(status: AgentStatus, detail: &str) -> Option<(AgentStatus, String)> {
        Some((status, detail.into()))
    }

    #[test]
    fn what_hefest_itself_did_is_shown() {
        let ask = event(
            "PermissionRequest",
            json!({"tool_name": "Bash", "wants": "npm test\n-- cart"}),
        );
        let (_, heard) = after(&[
            event(
                "PreToolUse",
                json!({"tool_name": "Bash", "tool_input": {"command": "npm test"}}),
            ),
            ask.clone(),
            event("HefestAnswered", json!({"allowed": true})),
            ask,
            event("HefestAnswered", json!({"allowed": false})),
            event(
                "HefestWarned",
                json!({"message": "a.rs is also changed in login"}),
            ),
            event("HefestTests", json!({"state": "run"})),
            event("HefestTests", json!({"state": "back", "try": 2})),
            event("Stop", json!({})),
            event("HefestTests", json!({"state": "passed"})),
            event("HefestTests", json!({"state": "failed"})),
            event("Interrupt", json!({})),
        ]);
        let heard: Vec<_> = heard.into_iter().flatten().collect();
        let status: Vec<_> = heard.iter().map(|h| h.0).collect();
        let want = [
            Working, NeedsYou, Working, NeedsYou, Working, Working, Working, Working, Done, Done,
            NeedsYou, Idle,
        ];
        assert_eq!(status, want);
        assert!(
            heard[1].1.starts_with("permission for npm test"),
            "{heard:?}"
        );
        assert!(heard[7].1.contains("2 of 3"), "{heard:?}");
    }

    #[test]
    fn what_was_asked_and_tested_is_kept() {
        let ask =
            |text: &str, at: u64| event("UserPromptSubmit", json!({"prompt": text, "at": at}));
        let tests = |state: &str, at: u64| event("HefestTests", json!({"state": state, "at": at}));
        let edit =
            |path: &str, at: u64| event("PostToolUse", json!({"edits": [[path, 1, 0]], "at": at}));
        let mut events = vec![
            ask("one", 1),
            edit("/a", 2),
            tests("run", 3),
            tests("back", 5),
        ];
        let (f, _) = after(&events);
        assert_eq!(
            (f.request, f.turn),
            (Some(("one".into(), 1)), vec!["/a".into()])
        );
        let failed = Tested {
            went: Went::Failed,
            since: 3,
        };
        assert_eq!((f.did.tests, f.did.edited), (Some(failed), 2));
        // Those that you interrupted say nothing.
        events.extend([
            tests("run", 7),
            ask("two", 8),
            edit("/b", 9),
            edit("/b", 10),
        ]);
        let (f, _) = after(&events);
        assert_eq!(
            (f.did.tests, f.did.edited, f.turn),
            (None, 10, vec!["/b".to_string()])
        );
        assert_eq!(f.files.len(), 2);
    }

    #[test]
    fn events_become_statuses() {
        let (f, heard) = after(&[
            event("SessionStart", json!({})),
            event("UserPromptSubmit", json!({"prompt": "/clear"})),
            event("UserPromptSubmit", json!({"prompt": "fix it\nnow"})),
            event(
                "PreToolUse",
                json!({"tool_name": "Edit", "tool_input": {"file_path": "src/a.rs"}}),
            ),
            event("PostToolUse", json!({"edits": [["/w/a.rs", 2, 1]]})),
            event("PostToolUse", json!({"edits": [["/w/a.rs", 1, 0]]})),
            event("Stop", json!({})),
            // Not news.
            event(
                "Notification",
                json!({"message": "Claude is waiting for your input"}),
            ),
            event("Other", json!({})),
        ]);
        let want = [
            says(Idle, ""),
            says(Working, "/clear"),
            says(Working, "fix it…"),
            says(Working, "Edit src/a.rs"),
            None,
            None,
            says(Done, ""),
            None,
            None,
        ];
        assert_eq!(heard, want);
        assert_eq!(f.files, [("/w/a.rs".to_string(), 3, 1)]);
        assert_eq!(f.name.as_deref(), Some("Fix it"));
    }

    #[test]
    fn what_it_asks_is_told() {
        let run = json!({"tool_name": "Bash", "tool_input": {"command": "cargo test"}});
        let may = json!({"message": "Claude needs your permission to use Bash"});
        let (_, heard) = after(&[
            event("Notification", may.clone()),
            event("PreToolUse", run.clone()),
            event("Notification", may.clone()),
            event("PostToolUse", run),
            event(
                "PreToolUse",
                json!({"tool_name": "AskUserQuestion", "question": "Which database?"}),
            ),
            // Says less than the question.
            event(
                "Notification",
                json!({"message": "Claude needs your attention"}),
            ),
            event("PostToolUse", json!({"tool_name": "AskUserQuestion"})),
            event("PreToolUse", json!({"tool_name": "ExitPlanMode"})),
            event("PreToolUse", json!({"tool_name": "ask_user"})),
        ]);
        let want = [
            says(NeedsYou, "permission for Bash"),
            says(Working, "Bash cargo test"),
            says(NeedsYou, "permission for Bash cargo test"),
            says(Working, "Bash cargo test"),
            says(NeedsYou, "Which database?"),
            None,
            says(Working, "AskUserQuestion"),
            says(NeedsYou, "has a plan for you to approve"),
            says(NeedsYou, "has a question"),
        ];
        assert_eq!(heard, want);
    }

    #[test]
    fn copilots_events_are_the_same() {
        let note = |kind: &str| {
            let more = json!({"message": "x", "notification_type": kind});
            event("Notification", more)
        };
        let run = json!({"tool_name": "bash", "tool_input": {"command": "ls"}});
        let (_, heard) = after(&[
            event("PreToolUse", run),
            note("shell_completed"),
            note("permission_prompt"),
        ]);
        assert_eq!(heard, [says(Working, "Bash ls"), None, says(NeedsYou, "x")]);
    }

    #[test]
    fn a_session_id_cannot_be_an_option() {
        let mut f = Follow::new(PathBuf::new());
        let mut of = |id: &str| {
            let news = f.hear(&event("Stop", json!({"session_id": id})));
            news.unwrap().session
        };
        let real = "5f0c1a2e-8f7b-4c55-9a53-0d6c1b7e2f10";
        assert_eq!(of(real).as_deref(), Some(real));
        for bad in ["--dangerously-skip-permissions", "-c", "", "a b", "../x"] {
            assert_eq!(of(bad), None, "{bad}");
        }
    }

    #[test]
    fn one_that_has_been_running_is_joined() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        assert_eq!(Follow::join(path.clone()).1, None);
        let mut file = std::fs::File::create(&path).unwrap();
        for e in [
            event("SessionStart", json!({"session_id": "s1", "at": 5})),
            event("UserPromptSubmit", json!({"prompt": "go on", "at": 10})),
            event("PreToolUse", json!({"tool_name": "Read", "at": 20})),
        ] {
            writeln!(file, "{e}").unwrap();
        }
        write!(file, "{{\"hook_event_name\":").unwrap();
        let (mut f, now) = Follow::join(path);
        let now = now.unwrap();
        // It has been working since it was asked to.
        assert_eq!((now.status, now.at), (Working, 10));
        assert_eq!(now.session.as_deref(), Some("s1"));
        assert_eq!(f.name.as_deref(), Some("Go on"));
        assert!(f.news().is_empty());
        writeln!(file, "\"Stop\"}}").unwrap();
        assert_eq!(f.news().len(), 1);
    }
}
