//! The one-line prompt overlay: asks for a URL, a branch name, a folder.

use std::path::PathBuf;

use hefest_core::TicketAt;
use hefest_core::config::{Connection, Source};
use hefest_core::model::key::{Key, KeyCode};

/// What a prompt's answer is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptKind {
    CloneUrl,
    CloneDest {
        url: String,
    },
    NewBranch,
    StashMessage,
    OpenFolder,
    /// A folder to open with the ones that are open.
    AddFolder,
    /// The branch of a new worktree of the repository at `root`.
    NewTree {
        root: PathBuf,
    },
    /// A repository to show with its worktrees.
    AddRepo,
    /// The title of a new ticket.
    NewTicket(Source),
    /// What to say about a ticket.
    TicketSay(TicketAt),
    /// The address of a tracker's project, then whose account it is, then the token.
    ConnectTracker,
    TrackerUser(Box<Connection>),
    TrackerToken(Box<Connection>),
    /// Which shell a new terminal runs.
    TerminalShell,
    /// Which agent a new agent pane runs.
    AgentName,
    /// The command agents have to pass in this repository; empty: none.
    Tests {
        folder: PathBuf,
    },
    /// A workspace-relative path to create; a trailing `/` makes a folder.
    NewFile,
    /// Where to move (rename) the workspace-relative `from`.
    MovePath {
        from: String,
    },
    /// Where to copy the workspace-relative `from`.
    CopyPath {
        from: String,
    },
    /// Confirms deleting the workspace-relative `rel` (the answer must be y or yes).
    DeletePath {
        rel: String,
    },
}

impl PromptKind {
    pub fn title(&self) -> &'static str {
        match self {
            PromptKind::CloneUrl => "Clone repository: URL",
            PromptKind::CloneDest { .. } => "Clone into folder",
            PromptKind::NewBranch => "New branch name",
            PromptKind::StashMessage => "Stash message (optional)",
            PromptKind::OpenFolder => "Open folder",
            PromptKind::AddFolder => "Add folder to the workplace",
            PromptKind::NewTree { .. } => "Branch for the new worktree",
            PromptKind::AddRepo => "Add repository: folder",
            PromptKind::NewTicket(_) => "New task",
            PromptKind::TicketSay(_) => "Comment",
            PromptKind::ConnectTracker => "Connect a tracker: address of the project",
            PromptKind::TrackerUser(_) => "Your account there (email address)",
            PromptKind::TrackerToken(_) => "Token",
            PromptKind::TerminalShell => "New terminal with shell",
            PromptKind::AgentName => "New agent",
            PromptKind::Tests { .. } => "Tests an agent has to pass",
            PromptKind::NewFile => "New file (end with / for a folder)",
            PromptKind::MovePath { .. } => "Move / rename to",
            PromptKind::CopyPath { .. } => "Copy to",
            PromptKind::DeletePath { .. } => "Delete for good? y / n",
        }
    }

    /// Whether the answer is not for the eyes of others.
    pub fn secret(&self) -> bool {
        matches!(self, PromptKind::TrackerToken(_))
    }

    /// Whether an empty answer is allowed.
    pub fn allows_empty(&self) -> bool {
        matches!(self, PromptKind::StashMessage | PromptKind::Tests { .. })
    }
}

/// A one-line text prompt. `cursor` is a char index into `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub kind: PromptKind,
    pub text: String,
    pub cursor: usize,
}

/// What a key did to a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptOutcome {
    Continue,
    Cancel,
    Submit,
}

impl Prompt {
    pub fn new(kind: PromptKind, text: String) -> Self {
        let cursor = text.chars().count();
        Self { kind, text, cursor }
    }

    fn byte(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map_or(self.text.len(), |(b, _)| b)
    }

    pub fn insert(&mut self, s: &str) {
        let clean: String = s.chars().filter(|c| !c.is_control()).collect();
        let at = self.byte(self.cursor);
        self.text.insert_str(at, &clean);
        self.cursor += clean.chars().count();
    }

    pub fn key(&mut self, key: Key) -> PromptOutcome {
        let len = self.text.chars().count();
        let m = key.mods;
        match key.code {
            KeyCode::Esc => return PromptOutcome::Cancel,
            KeyCode::Enter => {
                if self.text.trim().is_empty() && !self.kind.allows_empty() {
                    return PromptOutcome::Continue;
                }
                return PromptOutcome::Submit;
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = len,
            KeyCode::Char('a') if m.ctrl => self.cursor = 0,
            KeyCode::Char('e') if m.ctrl => self.cursor = len,
            KeyCode::Char('u') if m.ctrl || m.cmd => {
                let at = self.byte(self.cursor);
                self.text.replace_range(..at, "");
                self.cursor = 0;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                let (a, b) = (self.byte(self.cursor - 1), self.byte(self.cursor));
                self.text.replace_range(a..b, "");
                self.cursor -= 1;
            }
            KeyCode::Delete if self.cursor < len => {
                let (a, b) = (self.byte(self.cursor), self.byte(self.cursor + 1));
                self.text.replace_range(a..b, "");
            }
            KeyCode::Char(c) if !m.ctrl && !m.alt && !m.cmd => {
                let mut buf = [0u8; 4];
                self.insert(c.encode_utf8(&mut buf));
            }
            _ => {}
        }
        PromptOutcome::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_editing() {
        let mut p = Prompt::new(PromptKind::NewBranch, "feat".into());
        for c in "/x".chars() {
            p.key(Key::char(c));
        }
        assert_eq!(p.text, "feat/x");
        p.key(Key::plain(KeyCode::Left));
        p.key(Key::plain(KeyCode::Backspace));
        assert_eq!(p.text, "featx");
        p.key(Key::plain(KeyCode::Home));
        p.insert("my-é");
        assert_eq!(p.text, "my-éfeatx");
        p.key(Key::ctrl('u'));
        assert_eq!((p.text.as_str(), p.cursor), ("featx", 0));
        assert_eq!(p.key(Key::plain(KeyCode::Enter)), PromptOutcome::Submit);
        let mut empty = Prompt::new(PromptKind::CloneUrl, String::new());
        assert_eq!(
            empty.key(Key::plain(KeyCode::Enter)),
            PromptOutcome::Continue
        );
        let mut stash = Prompt::new(PromptKind::StashMessage, String::new());
        assert_eq!(stash.key(Key::plain(KeyCode::Enter)), PromptOutcome::Submit);
    }
}
