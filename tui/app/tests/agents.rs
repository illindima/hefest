//! An agent goes on without the window that started it, with the real program keeping it.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hefest_agents::{Host, Keepers, Track, Watch, With, history};
use hefest_core::config::AgentsConfig;
use hefest_core::{AgentInfo, AgentStatus};
use hefest_term::Terminal;

const HEFEST: &str = env!("CARGO_BIN_EXE_hefest");

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn shows(window: &Terminal, what: &str) {
    let started = Instant::now();
    while !window.screen_text().contains(what) {
        let late = started.elapsed() > Duration::from_secs(60);
        let (why, screen) = (window.failed(), window.screen_text());
        assert!(!late && why.is_none(), "no {what:?}: {why:?}\n{screen}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Ends what a failed test leaves: agents go on by themselves.
struct EndAll(Keepers);

impl Drop for EndAll {
    fn drop(&mut self) {
        for (id, _) in self.0.list() {
            let _ = self.0.stop(&id);
        }
    }
}

/// Answers each line, and reports it as Claude Code does.
fn fake_claude(dir: &Path) -> String {
    if cfg!(windows) {
        let script = dir.join("claude.cmd");
        let text = format!(
            r#"@echo off
echo ready
:next
set "line="
set /p line=
if errorlevel 1 exit /b
echo {{"hook_event_name":"UserPromptSubmit","prompt":"%line%","session_id":"conv-1"}}| "{HEFEST}" hook
echo you said %line%
echo {{"hook_event_name":"Stop","session_id":"conv-1"}}| "{HEFEST}" hook
goto next
"#
        );
        std::fs::write(&script, text.replace('\n', "\r\n")).unwrap();
        return script.display().to_string();
    }
    let script = dir.join("claude");
    let text = format!(
        r#"#!/bin/sh
say() {{ printf '%s' "$1" | '{HEFEST}' hook; }}
echo "ready"
while IFS= read -r line; do
  say "{{\"hook_event_name\":\"UserPromptSubmit\",\"prompt\":\"$line\",\"session_id\":\"conv-1\"}}"
  echo "you said $line"
  say '{{"hook_event_name":"Stop","session_id":"conv-1"}}'
done
"#
    );
    std::fs::write(&script, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    script.display().to_string()
}

#[test]
fn an_agent_goes_on_without_its_window_is_found_again_and_ended() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dunce::canonicalize(dir.path()).unwrap();
    let (state, data) = (dir.join("state"), dir.join("data"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let keepers = Keepers::new(&state, HEFEST.into());
    let _end = EndAll(keepers.clone());
    let host = Host {
        dir: Some(state.join("run")),
        keepers: Some(keepers.clone()),
        state_dir: Some(state.clone()),
        history: Some(history::file(&data)),
        data_dir: Some(data.clone()),
        hefest: HEFEST.into(),
        env: Vec::new(),
    };
    let config = AgentsConfig {
        claude: fake_claude(&dir),
        ..AgentsConfig::default()
    };
    let show = |info: &mut AgentInfo| {
        let with = With {
            more: &[],
            id: 1,
            folder: &dir,
            config: &config,
            brain: None,
        };
        let begin = host.begin(info, &mut Track::default(), with).unwrap();
        Terminal::join(begin.spawn, 80, 24, Arc::new(|| {}), begin.open.unwrap()).unwrap()
    };
    let hefest = |args: &[&str]| {
        let mut c = Command::new(HEFEST);
        c.args(args).env("HEFEST_STATE_DIR", &state);
        c.env("HEFEST_DATA_DIR", &data);
        c.env("HEFEST_CONFIG_DIR", dir.join("config"));
        c.env("HEFEST_BRAIN_DIR", dir.join("brain"));
        let out = c.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (text, out.status.success())
    };

    // macOS checks a program that is new when it first runs, which can take a while.
    assert!(hefest(&["--version"]).1);

    let mut info = AgentInfo::new("claude", "claude 1".into());
    let window = show(&mut info);
    let live = info.live.clone().unwrap();
    shows(&window, "ready");
    // The window goes at once: what was typed still arrives.
    window.write(b"mend the bellows\r");
    shows(&window, "you said");
    drop(window);

    let mut watch = Watch::new(Some(keepers.clone()), host.history.clone());
    until("done", || {
        let look = watch.look().running;
        look.len() == 1 && look[0].status == Some(AgentStatus::Done)
    });
    let (text, _) = hefest(&["agents"]);
    assert!(
        text.contains(&live) && text.contains("Mend the bellows"),
        "{text}"
    );
    let past = history::read(&history::file(&data));
    assert_eq!((past.len(), past[0].session.as_str()), (1, "conv-1"));

    // Another window, which only knows the conversation, shows what the first one did.
    let mut again = AgentInfo::new("claude", "claude 7".into());
    again.session = Some("conv-1".into());
    let window = show(&mut again);
    assert_eq!(again.live.as_ref(), Some(&live));
    shows(&window, "you said mend the bellows");

    let (text, ok) = hefest(&["agents", "stop", &live]);
    assert!(ok && text.contains("has ended"), "{text}");
    until("ended here too", || window.exit().is_some());
    until("gone", || !keepers.is_live(&live));
    assert!(hefest(&["agents"]).0.contains("No agents"));
    assert!(!hefest(&["agents", "stop", "nobody"]).1);

    // All of them, as when Hefest is uninstalled.
    let windows = [2, 3].map(|n| {
        let mut info = AgentInfo::new("claude", format!("claude {n}"));
        let window = show(&mut info);
        shows(&window, "ready");
        window
    });
    assert_eq!(keepers.list().len(), 2);
    keepers.stop_all().unwrap();
    assert!(keepers.list().is_empty());
    until("both ended", || windows.iter().all(|w| w.exit().is_some()));
    keepers.stop_all().unwrap();
}
