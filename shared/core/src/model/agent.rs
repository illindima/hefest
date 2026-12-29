//! Agents: Claude Code, Copilot CLI or any other agent CLI running in a pane, and what each
//! is doing right now (from Claude Code's hooks, or from terminal activity).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A program Hefest knows how to start, listen to and answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Program {
    /// In the settings, in a folder's setup and in the names of its agents.
    pub name: &'static str,
    /// On a button.
    pub title: &'static str,
    /// Where there is room.
    pub full: &'static str,
    /// The command, unless the settings say another.
    pub command: &'static str,
    /// How to get it.
    pub install: &'static str,
}

pub const PROGRAMS: [Program; 4] = [
    Program {
        name: "claude",
        title: "Claude",
        full: "Claude Code",
        command: "claude",
        install: "Install it from https://claude.com/claude-code",
    },
    Program {
        name: "copilot",
        title: "Copilot",
        full: "Copilot CLI",
        command: "copilot",
        install: "Install it with npm install -g @github/copilot",
    },
    Program {
        name: "codex",
        title: "Codex",
        full: "Codex CLI",
        command: "codex",
        install: "Install it with npm install -g @openai/codex",
    },
    Program {
        name: "kiro",
        title: "Kiro",
        full: "Kiro CLI",
        command: "kiro-cli",
        install: "Install it from https://kiro.dev/cli",
    },
];

/// The program of that name, if Hefest knows it.
pub fn program(name: &str) -> Option<&'static Program> {
    PROGRAMS.iter().find(|p| p.name == name)
}

/// What kind of thing an agent wants to do. It comes from the tool it uses, not from its words.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wish {
    /// A command in a shell.
    Run,
    /// Files get another content.
    Change,
    #[default]
    #[serde(other)]
    Other,
}

impl Wish {
    /// After "Claude" or "It".
    pub fn title(self) -> &'static str {
        match self {
            Wish::Run => "wants to run a command",
            Wish::Change => "wants to change a file",
            Wish::Other => "wants to do this",
        }
    }
}

/// Something an agent may only do if you say so.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    /// What an answer is given to.
    pub id: String,
    pub wish: Wish,
    /// What it wants to do, word for word.
    pub what: String,
    /// That is all of it, and all of it can be seen. If not, it is answered in its terminal.
    pub whole: bool,
    /// Its terminal does not ask as long as Hefest does.
    pub hidden: bool,
}

/// Your answer to a [`Request`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Allow,
    Deny,
    /// The agent's program is to ask in its terminal.
    There,
}

impl Request {
    /// What it can be answered with from where there is little room, such as a notification.
    pub fn short(&self) -> bool {
        self.whole && self.what.chars().count() <= 160 && self.what.lines().count() <= 3
    }
}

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
    /// One of [`PROGRAMS`], or a custom agent's name (`[agents.custom.<name>]`).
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
    /// The process that keeps it running when Hefest is closed, if it has one.
    pub live: Option<String>,
    /// What it asks to be allowed.
    pub request: Option<Request>,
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
            live: None,
            request: None,
        }
    }

    /// One that was saved, or is found running.
    pub fn restored(saved: AgentSaved) -> Self {
        AgentInfo {
            session: saved.session,
            folder: saved.folder,
            live: saved.live,
            // What happened since is news.
            since: saved.seen,
            ..Self::new(&saved.program, saved.name)
        }
    }

    /// Asking something, or done and not looked at yet.
    pub fn waits(&self) -> bool {
        match self.status {
            AgentStatus::NeedsYou => true,
            AgentStatus::Done => !self.seen,
            _ => false,
        }
    }

    /// What a saved layout keeps of it.
    pub fn saved(&self) -> AgentSaved {
        AgentSaved {
            program: self.program.clone(),
            name: self.name.clone(),
            session: self.session.clone(),
            folder: self.folder.clone(),
            live: self.live.clone(),
            seen: if self.live.is_some() && self.seen {
                self.since
            } else {
                0
            },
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSaved {
    pub program: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// The process it was left running in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
    /// When what was last seen of it happened; what is later is news.
    #[serde(default, skip_serializing_if = "zero")]
    pub seen: u64,
}

fn zero(n: &u64) -> bool {
    *n == 0
}

/// An agent that is running, but in no window of this Hefest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Background {
    /// The process that keeps it.
    pub id: String,
    pub program: String,
    pub name: String,
    pub folder: PathBuf,
    pub session: Option<String>,
    /// None: it does not say.
    pub status: Option<AgentStatus>,
    pub detail: String,
    pub since: u64,
    pub request: Option<Request>,
}

impl Background {
    pub fn needs_you(&self) -> bool {
        self.status == Some(AgentStatus::NeedsYou)
    }

    pub fn saved(&self) -> AgentSaved {
        AgentSaved {
            program: self.program.clone(),
            name: self.name.clone(),
            session: self.session.clone(),
            folder: Some(self.folder.clone()),
            live: Some(self.id.clone()),
            seen: 0,
        }
    }
}

/// A conversation with an agent that can be continued.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Past {
    pub session: String,
    pub program: String,
    /// Its name, or its first request.
    pub title: String,
    /// The start of its first request.
    pub first: String,
    pub folder: PathBuf,
    /// The folder is no longer there. Agents only find a conversation in the folder it was in.
    pub gone: bool,
    /// The branch it was last on.
    pub branch: Option<String>,
    /// When it was last asked something.
    pub last: u64,
}

impl Past {
    /// Whether each word of `words` is somewhere in it.
    pub fn matches(&self, words: &str) -> bool {
        let folder = self.folder.to_string_lossy();
        let branch = self.branch.as_deref().unwrap_or("");
        let all: [&str; 5] = [&self.title, &self.first, branch, &self.program, &folder];
        let all = all.join("\n").to_lowercase();
        let words = words.to_lowercase();
        words.split_whitespace().all(|w| all.contains(w))
    }

    pub fn saved(&self) -> AgentSaved {
        AgentSaved {
            program: self.program.clone(),
            name: self.title.clone(),
            session: Some(self.session.clone()),
            folder: Some(self.folder.clone()),
            ..AgentSaved::default()
        }
    }
}

/// A folder's own name.
pub fn place(folder: &std::path::Path) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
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

/// Whether an agent is called by this text already. One without a name of its own is called by
/// how its first request begins, and to read that twice helps nobody.
pub fn repeats(name: &str, text: &str) -> bool {
    let name = name.trim_end_matches('…').trim().to_lowercase();
    !name.is_empty() && text.trim().to_lowercase().starts_with(&name)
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
    fn a_name_made_of_the_request_is_not_said_twice() {
        assert!(repeats("Fix the cart total", "fix the cart total"));
        assert!(repeats(
            "Retry failed pay…",
            "Retry failed payments, please"
        ));
        assert!(!repeats("claude 1", "Fix the cart total"));
        assert!(!repeats("Fix the cart total", "Edits cart.ts"));
        assert!(!repeats("", "Edits cart.ts"));
    }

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
