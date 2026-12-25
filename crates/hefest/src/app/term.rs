//! Terminal panes: picks the shell, starts it on a PTY and relays its activity.

use std::sync::Arc;

use hefest_core::{Action, PaneId, StatusLevel};
use hefest_sys::shells::{ShellProfile, find_profile, shell_profiles};
use hefest_term::{Spawn, Terminal};
use hefest_ui::PaneMsg;

use super::App;
use crate::services::AppMsg;

/// Size until the pane is first drawn (it resizes the PTY then).
const INITIAL: (u16, u16) = (80, 24);

impl App {
    /// The shells on this machine (looked up once).
    pub(super) fn shells(&mut self) -> &[ShellProfile] {
        if self.shells.is_none() {
            let found = shell_profiles();
            let names = found.iter().map(|p| p.name.clone()).collect();
            self.shells = Some(found);
            self.dispatch(Action::ShellsDetected(names));
        }
        self.shells.as_deref().unwrap_or_default()
    }

    /// Starts the program of terminal pane `id`: the shell chosen for it, the configured
    /// one, or the first found.
    pub(super) fn start_terminal(&mut self, id: PaneId) {
        let wanted = self
            .state
            .terminal_shells
            .get(&id)
            .cloned()
            .or_else(|| Some(self.state.config.terminal.shell.clone()))
            .filter(|s| !s.trim().is_empty());
        // Agent CLIs run interactively in a terminal may have a configured path.
        let agents = &self.state.config.agents;
        let wanted = wanted.map(|w| match w.as_str() {
            "claude" if !agents.claude.trim().is_empty() => agents.claude.trim().to_string(),
            "copilot" if !agents.copilot.trim().is_empty() => agents.copilot.trim().to_string(),
            _ => w,
        });
        let shells = self.shells();
        let profile = match &wanted {
            Some(name) => find_profile(shells, name),
            None => shells.first().cloned(),
        };
        let Some(profile) = profile else {
            let msg = match wanted.as_deref() {
                Some("copilot") => "GitHub Copilot CLI was not found (npm install -g @github/copilot), or set agents.copilot in config.yaml".to_string(),
                Some("claude") => "Claude Code was not found (https://claude.com/claude-code), or set agents.claude in config.yaml".to_string(),
                Some(name) => format!("No shell named {name} found"),
                None => "No shell found (set terminal.shell in config.yaml)".to_string(),
            };
            self.set_status(msg.clone(), StatusLevel::Error);
            self.send_to(id, PaneMsg::TerminalFailed(msg));
            return;
        };
        // A task runs in its folder, another terminal where the file in front is.
        let task = self.state.terminal_tasks.get(&id);
        let cwd = task.and_then(|t| t.folder.clone());
        let cwd = cwd.unwrap_or_else(|| self.folder_here());
        let spawn = Spawn {
            name: profile.name,
            program: profile.program,
            args: profile.args,
            cwd,
            env: Vec::new(),
        };
        let tx = self.msg_tx.clone();
        let notify = Arc::new(move || {
            let _ = tx.send(AppMsg::TerminalActivity(id));
        });
        match Terminal::spawn(spawn, INITIAL.0, INITIAL.1, notify) {
            Ok(t) => {
                // A command from the setup: typed in once the shell reads its input.
                if let Some(run) = self.state.terminal_runs.get(&id) {
                    t.write(format!("{run}\r").as_bytes());
                }
                let task = self.state.terminal_tasks.get(&id).cloned();
                if let Some(task) = &task {
                    t.write(format!("{}\r", task.command).as_bytes());
                }
                self.send_to(id, PaneMsg::Terminal(Box::new(t)));
                self.terminals_since.insert(id, std::time::Instant::now());
                if let Some(task) = task {
                    self.send_to(id, PaneMsg::Task(task.title));
                }
            }
            Err(e) => {
                self.set_status(e.clone(), StatusLevel::Error);
                self.send_to(id, PaneMsg::TerminalFailed(e));
            }
        }
    }

    /// Opens a terminal with the shell typed in the prompt.
    pub(super) fn new_terminal_with(&mut self, shell: String) {
        let shell = shell.trim().to_string();
        if shell.is_empty() {
            self.dispatch(Action::NewTerminal { shell: None });
            return;
        }
        let known = find_profile(self.shells(), &shell).is_some();
        if known {
            self.dispatch(Action::NewTerminal { shell: Some(shell) });
        } else {
            self.set_status(format!("No shell named {shell} found"), StatusLevel::Warn);
        }
    }
}
