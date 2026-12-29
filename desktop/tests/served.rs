//! What the app's own program does for the agents it starts: it is named in their options.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::process::{Command, Stdio};

/// The names of the tools a server has, asked as an agent does.
fn tools(args: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_hefest-app"))
        .args(args)
        .env("HEFEST_AGENT_EVENTS", dir.path().join("events.jsonl"))
        .env("HEFEST_BRAIN_DIR", dir.path().join("brain"))
        .env("HEFEST_CONFIG_DIR", dir.path().join("config"))
        .env("HEFEST_DATA_DIR", dir.path().join("data"))
        .env("HEFEST_STATE_DIR", dir.path().join("state"))
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ask = r#"{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}"#;
    writeln!(server.stdin.take().unwrap(), "{ask}").unwrap();
    let out = server.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn the_app_serves_the_window_and_the_brain() {
    let window = tools(&["do", "--mcp"]);
    assert!(
        window.contains("new_session") && window.contains("open_file"),
        "{window}"
    );
    let brain = tools(&["mcp", "--workspace", "."]);
    assert!(brain.contains("brain_search"), "{brain}");
}
