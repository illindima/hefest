//! Agents: Claude Code, Copilot CLI or any other agent CLI running in a pane, and what each
//! is doing right now (from Claude Code's hooks, or from terminal activity).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What an agent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentStatus {
    /// The program is starting.
    Starting,
    /// Ready for a first prompt.
    Idle,
    /// Thinking or running tools.
    Working,
    /// Waiting for you: a permission request or a question.
    NeedsYou,
    /// Finished its turn; your move.
    Done,
    /// The program ended.
    Exited,
}

impl AgentStatus {
    pub fn label(self) -> &'static str {
        match self {
            AgentStatus::Starting => "starting",
            AgentStatus::Idle => "ready",
            AgentStatus::Working => "working",
            AgentStatus::NeedsYou => "needs you",
            AgentStatus::Done => "done",
            AgentStatus::Exited => "exited",
        }
    }

    /// Unicode and ASCII marks.
    pub fn mark(self, unicode: bool) -> &'static str {
        match (self, unicode) {
            (AgentStatus::Starting, true) => "◌",
            (AgentStatus::Idle, true) => "○",
            (AgentStatus::Working, true) => "●",
            (AgentStatus::NeedsYou, true) => "⚑",
            (AgentStatus::Done, true) => "✓",
            (AgentStatus::Exited, true) => "✕",
            (AgentStatus::Starting, false) => ".",
            (AgentStatus::Idle, false) => "o",
            (AgentStatus::Working, false) => "*",
            (AgentStatus::NeedsYou, false) => "!",
            (AgentStatus::Done, false) => "v",
            (AgentStatus::Exited, false) => "x",
        }
    }

    /// Whether this asks for attention (an alert when it happens out of sight).
    pub fn wants_you(self) -> bool {
        matches!(self, AgentStatus::NeedsYou | AgentStatus::Done)
    }
}

/// An agent pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInfo {
    /// `claude`, `copilot`, or a custom agent's name (`[agents.custom.<name>]`).
    pub program: String,
    /// Shown in titles and the overview: `claude 1`, `copilot 2`, ...
    pub name: String,
    pub status: AgentStatus,
    /// The last thing it did or asked (`Edit src/main.rs`, `needs permission for Bash`).
    pub detail: String,
    /// When the status last changed (seconds since the Unix epoch).
    pub since: u64,
    /// Claude Code's conversation id, to continue it after a restart.
    pub session: Option<String>,
    /// The latest attention-worthy status was seen (the pane had focus since).
    pub seen: bool,
    /// Where it works, if not in the folder that is open: another worktree or repository.
    pub folder: Option<PathBuf>,
}

impl AgentInfo {
    pub fn new(program: &str, name: String) -> Self {
        AgentInfo {
            program: program.to_string(),
            name,
            status: AgentStatus::Starting,
            detail: String::new(),
            since: 0,
            session: None,
            seen: true,
            folder: None,
        }
    }

    /// Whether this agent reports its status through Claude Code hooks.
    pub fn has_hooks(&self) -> bool {
        self.program == "claude"
    }
}

/// Whether this can be the id of a conversation. Ids come from files an agent can write
/// anything into, and one that starts with a dash would reach the agent's program as an
/// option, such as one that turns its permission questions off.
pub fn is_session_id(id: &str) -> bool {
    id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// What a saved layout keeps of an agent pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSaved {
    pub program: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
}

/// Counts for the status bar: (working, waiting for you, unseen done).
pub fn summary<'a>(agents: impl Iterator<Item = &'a AgentInfo>) -> (usize, usize, usize) {
    let mut out = (0, 0, 0);
    for a in agents {
        match a.status {
            AgentStatus::Working | AgentStatus::Starting => out.0 += 1,
            AgentStatus::NeedsYou => out.1 += 1,
            AgentStatus::Done if !a.seen => out.2 += 1,
            _ => {}
        }
    }
    out
}

/// `3m`, `2h`, `5d`: how long ago `since` was, at `now`.
pub fn ago(since: u64, now: u64) -> String {
    let s = now.saturating_sub(since);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_id_cannot_be_an_option() {
        assert!(is_session_id("5f0c1a2e-8f7b-4c55-9a53-0d6c1b7e2f10"));
        for bad in [
            "--dangerously-skip-permissions",
            "-c",
            "",
            "a b",
            "a\n--b",
            "../x",
        ] {
            assert!(!is_session_id(bad), "{bad}");
        }
    }

    #[test]
    fn summary_counts_and_ago() {
        let mut a = AgentInfo::new("claude", "claude 1".into());
        a.status = AgentStatus::Working;
        let mut b = AgentInfo::new("copilot", "copilot 1".into());
        b.status = AgentStatus::NeedsYou;
        let mut c = AgentInfo::new("claude", "claude 2".into());
        c.status = AgentStatus::Done;
        c.seen = false;
        assert_eq!(summary([&a, &b, &c].into_iter()), (1, 1, 1));
        c.seen = true;
        assert_eq!(summary([&a, &b, &c].into_iter()), (1, 1, 0));
        assert_eq!(ago(100, 159), "59s");
        assert_eq!(ago(0, 7200), "2h");
    }
}
