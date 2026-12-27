//! `hefest hook`, run the way an agent's program runs it: the event on its input, the answer on
//! its output.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use hefest_agents::{Answer, Asks, ask, checks};
use hefest_core::model::agent::Request;
use serde_json::{Value, json};

struct Agent {
    dir: tempfile::TempDir,
    program: &'static str,
}

impl Agent {
    /// A repository with a second worktree that changed `a.txt`.
    fn new(program: &'static str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let agent = Self { dir, program };
        for d in ["repo", "data", "state", "run", "run/1"] {
            std::fs::create_dir(agent.at(d)).unwrap();
        }
        std::fs::write(agent.at("repo/a.txt"), "one\n").unwrap();
        agent.git(&["init", "-q", "-b", "main"]);
        agent.git(&["add", "."]);
        agent.git(&["commit", "-qm", "First"]);
        agent.git(&["worktree", "add", "-q", "-b", "login", "../other"]);
        std::fs::write(agent.at("other/a.txt"), "theirs\n").unwrap();
        agent
    }

    fn at(&self, name: &str) -> PathBuf {
        dunce::canonicalize(self.dir.path()).unwrap().join(name)
    }

    fn git(&self, args: &[&str]) {
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let mut git = Command::new("git");
        git.current_dir(self.at("repo")).args(who).args(args);
        assert!(git.status().unwrap().success(), "{args:?}");
    }

    fn start(&self, mut event: Value) -> Child {
        event["session_id"] = "s-1".into();
        event["cwd"] = self.at("repo").display().to_string().into();
        let mut child = Command::new(env!("CARGO_BIN_EXE_hefest"))
            .arg("hook")
            .current_dir(self.at("repo"))
            .env("HEFEST_AGENT_EVENTS", self.at("run/1/events.jsonl"))
            .env("HEFEST_AGENT_PROGRAM", self.program)
            .env("HEFEST_AGENT_FOLDER", self.at("repo"))
            .env("HEFEST_AGENT_ASKS", ask::dir(&self.at("state")))
            .env("HEFEST_AGENT_DATA", self.at("data"))
            .env("HEFEST_AGENT_WARN", "1")
            .env_remove("HEFEST_AGENT_HISTORY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let text = event.to_string();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        child
    }

    fn hook(&self, event: Value) -> Output {
        self.start(event).wait_with_output().unwrap()
    }

    fn reports(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.at("run/1/events.jsonl")).unwrap_or_default();
        let name = |l: &str| {
            let e: Value = serde_json::from_str(l).unwrap();
            let state = e["state"].as_str().map(|s| format!(" {s}"));
            e["hook_event_name"].as_str().unwrap().to_string() + &state.unwrap_or_default()
        };
        text.lines().map(name).collect()
    }
}

fn said(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
}

fn asked(asks: &mut Asks) -> Request {
    for _ in 0..500 {
        if let Some((_, r)) = asks.look().into_iter().next() {
            // Nobody reads faster, and Hefest does not believe it.
            std::thread::sleep(Duration::from_millis(600));
            return r;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("nothing was asked");
}

fn bash(command: &str) -> Value {
    json!({
        "hook_event_name": "PermissionRequest",
        "tool_name": "Bash",
        "tool_input": {"command": command},
    })
}

#[test]
fn a_request_is_answered_from_hefest_or_in_the_terminal() {
    let agent = Agent::new("claude");
    // Without a Hefest that could answer, the terminal does at once.
    let out = agent.hook(bash("cargo test"));
    assert!(out.status.success() && out.stdout.is_empty());
    assert_eq!(agent.reports(), ["PermissionRequest"]);

    let mut asks = Asks::new(Some(&agent.at("state")));
    asks.look();
    for (answer, word) in [(Answer::Allow, "allow"), (Answer::Deny, "deny")] {
        let hook = agent.start(bash("cargo test"));
        let request = asked(&mut asks);
        assert_eq!((request.what.as_str(), request.whole), ("cargo test", true));
        asks.answer(&request, answer).unwrap();
        let out = said(&hook.wait_with_output().unwrap());
        assert_eq!(out["hookSpecificOutput"]["decision"]["behavior"], word);
    }

    // Somebody answered in the terminal: the hook sees the command's end and goes.
    let hook = agent.start(bash("ls"));
    asked(&mut asks);
    let mut done = bash("ls");
    done["hook_event_name"] = "PostToolUse".into();
    agent.hook(done);
    let out = hook.wait_with_output().unwrap();
    assert!(out.status.success() && out.stdout.is_empty());
    assert!(asks.look().is_empty());
}

#[test]
fn an_agent_is_told_once_that_others_change_a_file() {
    let edit = |agent: &Agent, name: &str| {
        let path = agent.at("repo").join(name).display().to_string();
        agent.hook(json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Edit",
            "tool_input": {"file_path": path, "old_string": "one", "new_string": "two"},
        }))
    };
    let agent = Agent::new("claude");
    let out = said(&edit(&agent, "a.txt"));
    let out = &out["hookSpecificOutput"];
    assert_eq!(out["permissionDecision"], "deny");
    let why = out["permissionDecisionReason"].as_str().unwrap();
    assert!(
        why.contains("a.txt: branch \"login\", not committed yet"),
        "{why}"
    );
    // Not again, and not for files that are only here.
    assert!(edit(&agent, "a.txt").stdout.is_empty());
    assert!(edit(&agent, "new.txt").stdout.is_empty());

    let agent = Agent::new("copilot");
    let out = said(&edit(&agent, "a.txt"));
    assert_eq!(out["permissionDecision"], "deny");
    let agent = Agent::new("kiro");
    let out = edit(&agent, "a.txt");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("login"));
}

#[test]
fn an_agent_is_told_who_else_is_changing_a_file_in_its_folder() {
    let agent = Agent::new("claude");
    let path = agent.at("repo/b.txt");
    std::fs::write(&path, "one\n").unwrap();
    let edit = || {
        agent.hook(json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Edit",
            "tool_input": {"file_path": path, "old_string": "one", "new_string": "two"},
        }))
    };
    let events = agent.at("run/2/events.jsonl");
    std::fs::create_dir(events.parent().unwrap()).unwrap();
    let says = |all: &[Value]| {
        let text: String = all.iter().map(|e| format!("{e}\n")).collect();
        std::fs::write(&events, text).unwrap();
    };
    let asked = json!({"hook_event_name": "UserPromptSubmit", "prompt": "Take a gift card"});
    let edited = json!({"hook_event_name": "PostToolUse", "edits": [[path, 1, 1]]});
    // It is done: what it wrote is there to be read.
    says(&[
        asked.clone(),
        edited.clone(),
        json!({"hook_event_name": "Stop"}),
    ]);
    assert!(edit().stdout.is_empty());
    says(&[asked, edited]);
    let out = said(&edit());
    let why = &out["hookSpecificOutput"]["permissionDecisionReason"];
    let why = why.as_str().unwrap();
    assert!(why.contains("b.txt: \"Take a gift card\""), "{why}");
    // Once is enough.
    assert!(edit().stdout.is_empty());
}

fn trust(folder: &Path, data: &Path) {
    let file = data.join("trusted.json");
    let mut trusts = hefest_sys::trust::Trusts::of(Some(file), std::iter::once(folder));
    trusts.say(folder, true).unwrap();
}

#[test]
fn done_means_that_the_tests_pass() {
    let agent = Agent::new("claude");
    let stop = || agent.hook(json!({"hook_event_name": "Stop"}));
    let repo = agent.at("repo");
    // `git` is there on every system these run on.
    let file = checks::file(&agent.at("data"));
    checks::set(&file, &repo, "git grep -q fixed -- a.txt").unwrap();
    let change = |text: &str| std::fs::write(repo.join("a.txt"), text).unwrap();

    agent.hook(json!({"hook_event_name": "UserPromptSubmit", "prompt": "Fix it"}));
    change("two\n");
    // They run what the agent wrote: never where you did not say that you trust the folder.
    assert!(stop().stdout.is_empty());
    assert_eq!(agent.reports().last().unwrap(), "HefestTests untrusted");

    trust(&repo, &agent.at("data"));
    change("three\n");
    let out = said(&stop());
    assert_eq!(out["decision"], "block", "{out}");
    assert_eq!(agent.reports().last().unwrap(), "HefestTests back");
    change("fixed\n");
    assert!(stop().stdout.is_empty());
    assert_eq!(agent.reports().last().unwrap(), "HefestTests passed");
}
