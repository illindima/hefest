//! Agent panes: Claude Code, Copilot CLI or a custom agent CLI running in a terminal, with
//! their full interface. Hefest adds what a terminal cannot: live status and alerts, the
//! brain's tools, continuing Claude conversations after a restart, and sending code over.
//!
//! Status comes from Claude Code's hooks: Hefest starts `claude --settings <hooks.json>`,
//! whose hooks run `hefest hook`, which appends one JSON line per event to the file named
//! by `HEFEST_AGENT_EVENTS` (one per pane). The app reads new lines a few times a second.
//! Agents without hooks get a status from their terminal: output means working, a quiet
//! terminal after work means done, and the bell means it wants you.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hefest_core::model::agent::is_session_id;
use hefest_core::{Action, AgentStatus, PaneId, PaneKind, StatusLevel};
use hefest_sys::shells::which;
use hefest_term::{Spawn, Terminal};
use hefest_ui::{Attachment, PaneMsg};
use serde_json::Value;

use super::App;
use crate::services::AppMsg;

/// How often hook events are read.
const POLL: Duration = Duration::from_millis(250);
/// Agents without hooks: output this recent means working...
const BUSY: Duration = Duration::from_millis(1500);
/// ...and after this long working, going quiet means done (shorter bursts are typing).
const WORKED: Duration = Duration::from_secs(4);
/// Size until the pane is first drawn (it resizes the PTY then).
const INITIAL: (u16, u16) = (100, 30);

#[derive(Debug, Default)]
pub(crate) struct Agents {
    /// Folder for this run's hook settings and event files (none: no status from hooks).
    pub dir: Option<PathBuf>,
    /// Bytes of each pane's events file already read.
    read: HashMap<PaneId, u64>,
    /// Agents without hooks: last output, and since when it has been producing output.
    last_output: HashMap<PaneId, Instant>,
    busy_since: HashMap<PaneId, Instant>,
    pub next_poll: Option<Instant>,
    /// When each agent was last started (a quick exit after `--resume` drops the resume).
    started: HashMap<PaneId, Instant>,
    /// Alert through the outer terminal (bell, desktop notification).
    pub notify: bool,
}

/// Seconds since the Unix epoch.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl App {
    /// Where hook settings and events go (a folder of this process), and whether alerts
    /// reach the outer terminal.
    pub fn set_agent_dir(&mut self, dir: PathBuf, notify: bool) {
        self.agents.dir = Some(dir);
        self.agents.notify = notify;
    }

    /// `agent.choose`: opens the agent typed in the prompt.
    pub(super) fn new_agent_named(&mut self, name: String) {
        let name = name.trim().to_string();
        let known = matches!(name.as_str(), "" | "claude" | "copilot")
            || self.state.config.agents.custom.contains_key(&name);
        if known {
            let program = (!name.is_empty()).then(|| name.into());
            self.dispatch(Action::NewAgent { program });
        } else {
            self.set_status(
                format!("No agent named {name}: add agents.custom.{name} to config.yaml"),
                StatusLevel::Warn,
            );
        }
    }

    /// The program and arguments for agent pane `id`.
    fn agent_command(&mut self, id: PaneId) -> Result<(String, PathBuf, Vec<String>), String> {
        let Some(info) = self.state.agents.get(&id).cloned() else {
            return Err("not an agent pane".into());
        };
        let cfg = self.state.config.agents.clone();
        let configured = |s: &str, default: &str| {
            let s = s.trim();
            if s.is_empty() {
                default.to_string()
            } else {
                s.to_string()
            }
        };
        let (program, mut args) = match info.program.as_str() {
            "claude" => (configured(&cfg.claude, "claude"), Vec::new()),
            "copilot" => (configured(&cfg.copilot, "copilot"), Vec::new()),
            name => match cfg.custom.get(name) {
                Some(c) => (c.command.clone(), c.args.clone()),
                None => return Err(format!("No agent named {name} in config.yaml")),
            },
        };
        let path = which(&program).ok_or_else(|| match info.program.as_str() {
            "claude" => "Claude Code was not found: install it (https://claude.com/claude-code) or set agents.claude in config.yaml".to_string(),
            "copilot" => "GitHub Copilot CLI was not found: npm install -g @github/copilot, or set agents.copilot in config.yaml".to_string(),
            _ => format!("{program} was not found"),
        })?;
        if info.has_hooks() {
            // It may come from a saved layout, so it is checked here too.
            if let Some(s) = info.session.as_ref().filter(|s| is_session_id(s)) {
                args.extend(["--resume".into(), s.clone()]);
            }
            if !cfg.model.trim().is_empty() {
                args.extend(["--model".into(), cfg.model.trim().into()]);
            }
            if !cfg.permission_mode.trim().is_empty() {
                args.extend([
                    "--permission-mode".into(),
                    cfg.permission_mode.trim().into(),
                ]);
            }
            if let Some(hooks) = self.hooks_file() {
                args.extend(["--settings".into(), hooks.display().to_string()]);
            }
            if let Some(mcp) = self.mcp_config(&self.agent_folder(id)) {
                args.extend(["--mcp-config".into(), mcp.display().to_string()]);
                if let Some(dirs) = self.brain_dirs_of(&self.agent_folder(id)) {
                    args.extend([
                        "--append-system-prompt".into(),
                        hefest_brain::store::agent_prompt(&dirs),
                    ]);
                }
            }
        }
        Ok((info.name, path, args))
    }

    /// Where it works: another worktree, while that is there, or the open folder.
    fn agent_folder(&self, id: PaneId) -> PathBuf {
        let info = self.state.agents.get(&id);
        let folder = info.and_then(|a| a.folder.clone()).filter(|f| f.is_dir());
        folder.unwrap_or_else(|| self.index.root().to_path_buf())
    }

    /// Starts the program of agent pane `id`.
    pub(super) fn start_agent(&mut self, id: PaneId) {
        let (name, program, args) = match self.agent_command(id) {
            Ok(c) => c,
            Err(e) => {
                self.set_status(e.clone(), StatusLevel::Error);
                self.send_to(id, PaneMsg::TerminalFailed(e));
                return;
            }
        };
        let mut env = Vec::new();
        if let Some(dir) = &self.agents.dir {
            let events = dir.join(format!("{}.jsonl", id.0));
            // A restarted agent starts a fresh file.
            let _ = std::fs::remove_file(&events);
            self.agents.read.insert(id, 0);
            env.push(("HEFEST_AGENT_EVENTS".into(), events.display().to_string()));
        }
        env.push(("HEFEST_AGENT_PANE".into(), id.0.to_string()));
        let own = hefest_sys::process::NOT_FROM_HERE.iter();
        env.extend(own.map(|(k, v)| (k.to_string(), v.to_string())));
        let spawn = Spawn {
            name,
            program,
            args,
            cwd: self.agent_folder(id),
            env,
        };
        let tx = self.msg_tx.clone();
        let notify = Arc::new(move || {
            let _ = tx.send(AppMsg::TerminalActivity(id));
        });
        match Terminal::spawn(spawn, INITIAL.0, INITIAL.1, notify) {
            Ok(t) => {
                if self.agents.started.is_empty()
                    && let Some(note) = hefest_sys::caps::no_colors_note()
                {
                    self.set_status(note, StatusLevel::Warn);
                }
                self.agents.started.insert(id, Instant::now());
                self.send_to(id, PaneMsg::Terminal(Box::new(t)));
                self.agent_status(id, AgentStatus::Starting, Some(String::new()), None);
                self.agents.next_poll = Some(Instant::now() + POLL);
            }
            Err(e) => {
                self.set_status(e.clone(), StatusLevel::Error);
                self.send_to(id, PaneMsg::TerminalFailed(e));
            }
        }
    }

    /// Starts an agent again after its program ended (enter in the pane). It continues its
    /// Claude conversation, unless it ended within seconds (a conversation that cannot be
    /// resumed): then it starts fresh.
    pub(super) fn restart_agent(&mut self, id: PaneId) {
        let quick = self
            .agents
            .started
            .get(&id)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(10));
        if quick && let Some(a) = self.state.agents.get_mut(&id) {
            a.session = None;
        }
        self.start_agent(id);
    }

    fn agent_status(
        &mut self,
        pane: PaneId,
        status: AgentStatus,
        detail: Option<String>,
        session: Option<String>,
    ) {
        self.dispatch(Action::AgentStatus {
            pane,
            status,
            detail,
            session,
            at: now(),
        });
    }

    /// The hook settings for Claude Code, written once per run.
    fn hooks_file(&mut self) -> Option<PathBuf> {
        let dir = self.agents.dir.clone()?;
        let path = dir.join("hooks.json");
        if path.exists() {
            return Some(path);
        }
        let exe = std::env::current_exe().ok()?;
        let settings = hook_settings(&exe);
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&path, settings.to_string()))
            .map_err(|e| tracing::warn!("agents: cannot write the hook settings: {e}"))
            .ok()?;
        Some(path)
    }

    /// An agent pane's terminal printed something (agents without hooks: activity status).
    pub(super) fn agent_output(&mut self, pane: PaneId) {
        let Some(info) = self.state.agents.get(&pane) else {
            return;
        };
        if info.has_hooks() {
            return;
        }
        let now = Instant::now();
        let quiet = self
            .agents
            .last_output
            .get(&pane)
            .is_none_or(|t| now.duration_since(*t) > BUSY);
        if quiet {
            self.agents.busy_since.insert(pane, now);
        }
        self.agents.last_output.insert(pane, now);
        let since = self.agents.busy_since.get(&pane).copied().unwrap_or(now);
        // Only sustained output is work: a few characters are you typing.
        if now.duration_since(since) >= Duration::from_millis(800)
            && info.status != AgentStatus::Working
        {
            self.agent_status(pane, AgentStatus::Working, Some(String::new()), None);
        }
        self.agents.next_poll = Some(Instant::now() + POLL);
    }

    /// The program in an agent pane rang the bell.
    pub(super) fn agent_bell(&mut self, pane: PaneId) {
        if self.state.agents.get(&pane).is_some_and(|a| !a.has_hooks()) {
            self.agent_status(pane, AgentStatus::NeedsYou, Some(String::new()), None);
        }
    }

    /// Reads new hook events, notices quiet and exited agents. Returns whether anything
    /// changed.
    pub(super) fn poll_agents(&mut self) -> bool {
        self.agents.next_poll = None;
        let panes: Vec<PaneId> = self.state.agents.keys().copied().collect();
        if panes.is_empty() {
            return false;
        }
        let mut changed = false;
        for pane in panes {
            let Some(info) = self.state.agents.get(&pane).cloned() else {
                continue;
            };
            let exited = self.panes.get(pane).is_some_and(|p| p.exited());
            if exited {
                if info.status != AgentStatus::Exited {
                    self.agent_status(pane, AgentStatus::Exited, Some(String::new()), None);
                    changed = true;
                }
                continue;
            }
            if info.has_hooks() {
                for event in self.read_events(pane) {
                    if let Some((status, detail, session)) = hook_status(&event, info.status) {
                        self.agent_status(pane, status, detail, session);
                        changed = true;
                    }
                }
            } else if info.status == AgentStatus::Working
                && self
                    .agents
                    .last_output
                    .get(&pane)
                    .is_some_and(|t| t.elapsed() > BUSY)
            {
                let worked = self
                    .agents
                    .busy_since
                    .get(&pane)
                    .zip(self.agents.last_output.get(&pane))
                    .is_some_and(|(s, e)| e.duration_since(*s) >= WORKED);
                let next = if worked {
                    AgentStatus::Done
                } else {
                    AgentStatus::Idle
                };
                self.agent_status(pane, next, None, None);
                changed = true;
            }
        }
        self.agents.next_poll = Some(Instant::now() + POLL);
        changed
    }

    /// New lines in pane `pane`'s events file.
    fn read_events(&mut self, pane: PaneId) -> Vec<Value> {
        let Some(dir) = &self.agents.dir else {
            return Vec::new();
        };
        let path = dir.join(format!("{}.jsonl", pane.0));
        let offset = self.agents.read.get(&pane).copied().unwrap_or(0);
        let Ok(mut file) = std::fs::File::open(&path) else {
            return Vec::new();
        };
        let mut text = String::new();
        if file.seek(SeekFrom::Start(offset)).is_err() || file.read_to_string(&mut text).is_err() {
            return Vec::new();
        }
        // Only whole lines: a line being written is read next time.
        let Some(end) = text.rfind('\n') else {
            return Vec::new();
        };
        self.agents.read.insert(pane, offset + end as u64 + 1);
        text[..end]
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// Tells the outer terminal (bell, and a desktop notification where supported).
    pub(super) fn notify(&mut self, title: &str, body: &str) {
        if self.agents.notify && self.state.config.agents.notify {
            hefest_sys::terminal::notify(title, body);
        }
    }

    /// Sends the focused pane's selection (or its file and line) to an agent: the agent
    /// pane in this tab that was used last, opening Claude Code if there is none. The
    /// text is pasted into its prompt, ready to add a question to.
    pub(super) fn attach_to_agent(&mut self) {
        let from = self.state.focused();
        let attachment = self.panes.get(from).and_then(|p| p.attachment());
        let Some(att) = attachment else {
            self.set_status(
                "Select text in an editor or terminal to send it to an agent",
                StatusLevel::Info,
            );
            return;
        };
        let text = self.format_attachment(&att);
        let leaves = self.state.tab().root.leaves();
        let agent = leaves
            .iter()
            .copied()
            .find(|id| self.state.kind_of(*id) == Some(PaneKind::Agent));
        let agent = match agent {
            Some(a) => a,
            None => {
                self.set_status(
                    "No agent here: starting Claude Code; send it again once it is ready",
                    StatusLevel::Info,
                );
                self.dispatch(Action::NewAgent { program: None });
                return;
            }
        };
        if let Some(p) = self.panes.get_mut(agent) {
            p.handle_paste(&text);
        }
        self.dispatch(Action::FocusPane(agent));
    }

    fn format_attachment(&self, a: &Attachment) -> String {
        let rel = a
            .path
            .as_ref()
            .map(|p| self.index.rel(p).unwrap_or_else(|| p.display().to_string()));
        let lines = a.lines.map(|(s, e)| {
            if s == e {
                format!("{}", s + 1)
            } else {
                format!("{}-{}", s + 1, e + 1)
            }
        });
        match (&a.text, rel) {
            // Claude Code reads `@path#L1-9` itself: no need to paste the code.
            (Some(_), Some(rel)) => match lines {
                Some(l) => format!("@{rel}#L{l} "),
                None => format!("@{rel} "),
            },
            (Some(text), None) => text.trim_end_matches('\n').to_string(),
            (None, Some(rel)) => match lines {
                Some(l) => format!("@{rel}#L{l} "),
                None => format!("@{rel} "),
            },
            (None, None) => String::new(),
        }
    }
}

/// Claude Code settings whose hooks report to Hefest.
pub(crate) fn hook_settings(hefest: &Path) -> Value {
    let command = format!("\"{}\" hook", hefest.display());
    let hook =
        || serde_json::json!([{"hooks": [{"type": "command", "command": command, "timeout": 5}]}]);
    let tool = serde_json::json!([{"matcher": "*", "hooks": [{"type": "command", "command": command, "timeout": 5}]}]);
    serde_json::json!({
        "hooks": {
            "SessionStart": hook(),
            "UserPromptSubmit": hook(),
            "PreToolUse": tool,
            "Notification": hook(),
            "Stop": hook(),
            "SessionEnd": hook(),
        }
    })
}

/// A hook event (as Claude Code sends it) as a status: (status, detail, session id).
/// `None`: nothing to show.
pub(crate) fn hook_status(
    event: &Value,
    current: AgentStatus,
) -> Option<(AgentStatus, Option<String>, Option<String>)> {
    let s = |k: &str| {
        event
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let session = Some(s("session_id")).filter(|s| is_session_id(s));
    let (status, detail) = match s("hook_event_name").as_str() {
        "SessionStart" => (AgentStatus::Idle, String::new()),
        "UserPromptSubmit" => (
            AgentStatus::Working,
            hefest_brain::one_line(&s("prompt"), 60),
        ),
        "PreToolUse" => (AgentStatus::Working, tool_detail(event)),
        "Notification" => {
            let msg = s("message");
            // The reminder after a minute of waiting repeats what Stop already said.
            if msg.contains("waiting for your input") && current != AgentStatus::Working {
                return None;
            }
            let short = msg
                .trim_start_matches("Claude ")
                .replace("needs your permission to use", "permission for");
            (AgentStatus::NeedsYou, hefest_brain::one_line(&short, 60))
        }
        "Stop" => (AgentStatus::Done, String::new()),
        "SessionEnd" => (AgentStatus::Exited, String::new()),
        _ => return None,
    };
    Some((status, Some(detail), session))
}

/// `Edit src/main.rs`, `Bash cargo test`, ...
fn tool_detail(event: &Value) -> String {
    let tool = event
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("tool");
    let input = event.get("tool_input");
    let arg = [
        "file_path",
        "command",
        "pattern",
        "url",
        "query",
        "description",
        "path",
    ]
    .iter()
    .find_map(|k| input.and_then(|i| i.get(*k)).and_then(Value::as_str))
    .unwrap_or("");
    let arg = hefest_brain::one_line(arg, 50);
    if arg.is_empty() {
        tool.to_string()
    } else {
        format!("{tool} {arg}")
    }
}

/// `hefest hook`: Claude Code runs it on each hook with the event on stdin; it appends the
/// event to `$HEFEST_AGENT_EVENTS`. Outside Hefest (no variable) it does nothing. It prints
/// nothing and always succeeds, so it never gets in Claude Code's way.
pub fn run_hook(input: &str, events: Option<&Path>) {
    let Some(path) = events else {
        return;
    };
    let Ok(mut event) = serde_json::from_str::<Value>(input) else {
        return;
    };
    // Keep what the status needs, not whole tool inputs.
    if let Some(obj) = event.as_object_mut() {
        obj.retain(|k, _| {
            matches!(
                k.as_str(),
                "hook_event_name" | "session_id" | "prompt" | "tool_name" | "message"
            )
        });
        if let Some(i) = serde_json::from_str::<Value>(input)
            .ok()
            .and_then(|v| v.get("tool_input").cloned())
        {
            let keep: serde_json::Map<String, Value> = i
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, v)| v.is_string())
                .map(|(k, v)| {
                    let s = v.as_str().unwrap_or("");
                    (k.clone(), Value::String(s.chars().take(200).collect()))
                })
                .collect();
            obj.insert("tool_input".into(), Value::Object(keep));
        }
    }
    let line = event.to_string() + "\n";
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_session_id_from_a_hook_cannot_be_an_option() {
        let event = |id: &str| serde_json::json!({"hook_event_name": "Stop", "session_id": id});
        let of = |id| hook_status(&event(id), AgentStatus::Working).unwrap().2;
        assert_eq!(of("conv-1").as_deref(), Some("conv-1"));
        assert_eq!(of("--dangerously-skip-permissions"), None);
    }

    #[test]
    fn hook_events_become_statuses() {
        let st = |json: &str, cur| hook_status(&serde_json::from_str(json).unwrap(), cur);
        assert_eq!(
            st(
                r#"{"hook_event_name":"SessionStart","session_id":"s1"}"#,
                AgentStatus::Starting
            ),
            Some((AgentStatus::Idle, Some(String::new()), Some("s1".into())))
        );
        let (s, d, _) = st(
            r#"{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"src/a.rs","old_string":"x"}}"#,
            AgentStatus::Working,
        )
        .unwrap();
        assert_eq!(
            (s, d.unwrap().as_str()),
            (AgentStatus::Working, "Edit src/a.rs")
        );
        let (s, d, _) = st(
            r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}"#,
            AgentStatus::Working,
        )
        .unwrap();
        assert_eq!(
            (s, d.unwrap().as_str()),
            (AgentStatus::NeedsYou, "permission for Bash")
        );
        // The idle reminder after Stop is not news.
        assert_eq!(
            st(
                r#"{"hook_event_name":"Notification","message":"Claude is waiting for your input"}"#,
                AgentStatus::Done
            ),
            None
        );
        assert_eq!(
            st(r#"{"hook_event_name":"Stop"}"#, AgentStatus::Working).map(|x| x.0),
            Some(AgentStatus::Done)
        );
        assert_eq!(
            st(r#"{"hook_event_name":"Other"}"#, AgentStatus::Working),
            None
        );
    }

    #[test]
    fn the_hook_appends_a_short_event_and_never_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("1.jsonl");
        run_hook(
            r#"{"hook_event_name":"PreToolUse","session_id":"s","transcript_path":"/x","tool_name":"Write","tool_input":{"file_path":"a.rs","content":"long"}}"#,
            Some(&path),
        );
        run_hook("not json", Some(&path));
        run_hook(r#"{"hook_event_name":"Stop"}"#, None);
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].get("transcript_path").is_none());
        assert_eq!(lines[0]["tool_input"]["file_path"], "a.rs");
        let settings = hook_settings(Path::new("/opt/my hefest"));
        assert_eq!(
            settings["hooks"]["Stop"][0]["hooks"][0]["command"],
            "\"/opt/my hefest\" hook"
        );
    }
}
