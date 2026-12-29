//! `hefest do`, run the way an agent's program runs it, with a window that answers.
#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use hefest_agents::control::{self, Request};
use serde_json::{Value, json};

fn hefest(events: Option<&Path>, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hefest"));
    c.arg("do").args(args).env_remove("HEFEST_AGENT_EVENTS");
    if let Some(events) = events {
        c.env("HEFEST_AGENT_EVENTS", events);
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped());
    c.stderr(Stdio::piped());
    c
}

/// Waits for one request, and answers it.
fn window(events: &Path, answer: Result<String, String>) -> std::thread::JoinHandle<Request> {
    let events = events.to_path_buf();
    std::thread::spawn(move || {
        for _ in 0..1000 {
            if let Some(taken) = control::take(&events).into_iter().next() {
                let asked = taken.request.clone();
                taken.answer(answer);
                return asked;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("nothing was asked")
    })
}

#[test]
fn an_agent_finds_the_tools_and_the_window_does_what_it_asks() {
    let dir = tempfile::tempdir().unwrap();
    let events = dir.path().join("events.jsonl");
    let mut server = hefest(Some(&events), &["--mcp"]).spawn().unwrap();
    let mut to = server.stdin.take().unwrap();
    let mut from = BufReader::new(server.stdout.take().unwrap()).lines();
    let mut say = |id: u32, method: &str, params: Value| -> Value {
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(to, "{line}").unwrap();
        let answer: Value = serde_json::from_str(&from.next().unwrap().unwrap()).unwrap();
        assert_eq!(answer["id"], id);
        answer["result"].clone()
    };
    let hello = json!({"protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "t", "version": "1"}});
    let hello = say(1, "initialize", hello);
    assert_eq!(hello["serverInfo"]["name"], control::SERVER);
    let tools = say(2, "tools/list", json!({}));
    let names: Vec<&str> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        control::HARMLESS.iter().all(|n| names.contains(n)),
        "{names:?}"
    );

    let there = window(&events, Ok("opened a.rs".into()));
    let args = json!({"name": "open_file", "arguments": {"path": "a.rs", "line": 3}});
    let said = say(3, "tools/call", args);
    assert_eq!(said["content"][0]["text"], "opened a.rs");
    let asked = there.join().unwrap();
    assert_eq!(
        asked,
        Request::of("open_file", &json!({"path": "a.rs", "line": 3})).unwrap()
    );

    let there = window(&events, Err("a.rs has not changed".into()));
    let args = json!({"name": "open_changes", "arguments": {"path": "a.rs"}});
    let said = say(4, "tools/call", args);
    assert_eq!(
        (said["isError"].as_bool(), &said["content"][0]["text"]),
        (Some(true), &json!("a.rs has not changed"))
    );
    there.join().unwrap();
    // What there is no tool for reaches no window.
    let said = say(5, "tools/call", json!({"name": "answer", "arguments": {}}));
    assert!(said["isError"] == true || said.is_null(), "{said}");
    assert!(control::take(&events).is_empty());
    drop(to);
    assert!(server.wait().unwrap().success());
}

#[test]
fn a_program_without_tools_uses_the_command() {
    let dir = tempfile::tempdir().unwrap();
    let events = dir.path().join("events.jsonl");
    let there = window(&events, Ok("searches".into()));
    let out = hefest(Some(&events), &["search", "text=a = b", "files=*.rs"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "searches");
    let asked = json!({"text": "a = b", "files": "*.rs"});
    assert_eq!(
        there.join().unwrap(),
        Request::of("search", &asked).unwrap()
    );

    let out = hefest(Some(&events), &["search"]).output().unwrap();
    assert!(!out.status.success());
    // Outside of Hefest it says so, and waits for nobody.
    let out = hefest(None, &["look"]).output().unwrap();
    assert!(!out.status.success() && !out.stderr.is_empty());
}
