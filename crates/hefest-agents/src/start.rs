//! The command that starts an agent.

use std::path::{Path, PathBuf};

use hefest_core::config::AgentsConfig;
use hefest_core::model::agent::{AgentInfo, is_session_id};
use hefest_sys::shells::which;
use hefest_term::Spawn;
use serde_json::Value;

use crate::hooks;

/// Everything there is to know for starting an agent.
#[derive(Debug, Clone, Copy)]
pub struct Start<'a> {
    pub info: &'a AgentInfo,
    /// Where it works.
    pub folder: &'a Path,
    pub config: &'a AgentsConfig,
    /// The notes it is given, if any.
    pub brain: Option<&'a hefest_brain::Dirs>,
    /// Other folders it may work in.
    pub more: &'a [PathBuf],
    /// The program its hooks run: this one.
    pub hefest: &'a Path,
    /// A folder for its files alone; without one it does not report.
    pub files: Option<&'a Path>,
    /// Hefest's own folder for such things.
    pub state_dir: Option<&'a Path>,
    /// Where conversations are noted.
    pub history: Option<&'a Path>,
    /// Ask Copilot to report what it does, which older versions cannot.
    pub report: bool,
    /// Which pane it is in, for scripts.
    pub pane: u64,
}

/// The file an agent reports to, in its folder.
pub fn events(files: &Path) -> PathBuf {
    files.join("events.jsonl")
}

impl Start<'_> {
    /// What to run. Writes the files it is told about.
    pub fn spawn(&self) -> Result<Spawn, String> {
        let info = self.info;
        let (program, mut args) = program(&info.program, self.config)?;
        let session = info.session.as_ref();
        // It may come from a saved layout, so it is checked here too.
        let session = session.filter(|s| is_session_id(s));
        if let Some(files) = self.files {
            hefest_sys::files::private_dir(files)
                .map_err(|e| format!("Cannot follow the agent: {e}"))?;
            // An agent started again gets a fresh one.
            let _ = std::fs::remove_file(events(files));
        }
        if info.has_hooks() {
            let mut option = |name: &str, value: String| args.extend([name.to_string(), value]);
            if let Some(s) = session {
                option("--resume", s.clone());
            }
            let cfg = self.config;
            if !cfg.model.trim().is_empty() {
                option("--model", cfg.model.trim().into());
            }
            if !cfg.permission_mode.trim().is_empty() {
                option("--permission-mode", cfg.permission_mode.trim().into());
            }
            if let Some(hooks) = self.file("hooks.json", &hooks::settings(self.hefest)) {
                option("--settings", hooks);
            }
            if let Some(dirs) = self.brain {
                let mcp = hefest_brain::mcp::client_config(self.hefest, self.folder);
                if let Some(mcp) = self.file("mcp.json", &mcp) {
                    option("--mcp-config", mcp);
                    let prompt = hefest_brain::store::agent_prompt(dirs);
                    option("--append-system-prompt", prompt);
                }
            }
        }
        if info.program == "copilot" {
            if let Some(s) = session {
                args.push(format!("--resume={s}"));
            }
            let state = self
                .state_dir
                .filter(|_| self.report && self.files.is_some());
            if let Some(plugin) = state.and_then(|d| hooks::copilot_plugin(d, self.hefest)) {
                args.push(format!("--plugin-dir={}", plugin.display()));
            }
        }
        if info.has_hooks() || info.program == "copilot" {
            // One word: a list would take what comes after it too.
            let more = self.more.iter();
            args.extend(more.map(|f| format!("--add-dir={}", f.display())));
        }
        let mut env = vec![("HEFEST_AGENT_PANE".to_string(), self.pane.to_string())];
        let own = hefest_sys::process::NOT_FROM_HERE.iter();
        env.extend(own.map(|(k, v)| (k.to_string(), v.to_string())));
        let mut tell = |name: &str, path: &Path| {
            env.push((name.to_string(), path.display().to_string()));
        };
        if let Some(files) = self.files {
            tell(hooks::EVENTS, &events(files));
        }
        if let Some(history) = self.history {
            tell(hooks::HISTORY, history);
            tell(hooks::FOLDER, self.folder);
            tell(hooks::PROGRAM, Path::new(&info.program));
        }
        Ok(Spawn {
            name: info.name.clone(),
            program,
            args,
            cwd: self.folder.to_path_buf(),
            env,
        })
    }

    /// Writes a file for the agent, and says where.
    fn file(&self, name: &str, content: &Value) -> Option<String> {
        let path = self.files?.join(name);
        hooks::write(&path, content)
            .map_err(|e| tracing::warn!("agents: cannot write {name}: {e}"))
            .ok()?;
        Some(path.display().to_string())
    }
}

/// The program that agents called `name` are, and what it is always started with.
pub fn program(name: &str, cfg: &AgentsConfig) -> Result<(PathBuf, Vec<String>), String> {
    let configured = |s: &str, default: &str| {
        let s = s.trim();
        if s.is_empty() { default } else { s }.to_string()
    };
    let (program, args) = match name {
        "claude" => (configured(&cfg.claude, "claude"), Vec::new()),
        "copilot" => (configured(&cfg.copilot, "copilot"), Vec::new()),
        _ => match cfg.custom.get(name) {
            Some(c) => (c.command.clone(), c.args.clone()),
            None => return Err(format!("There is no agent named {name} in config.yaml")),
        },
    };
    let path = which(&program).ok_or_else(|| match name {
        "claude" => "Claude Code was not found. Install it from https://claude.com/claude-code, or set agents.claude in config.yaml.".to_string(),
        "copilot" => "Copilot CLI was not found. Install it with npm install -g @github/copilot, or set agents.copilot in config.yaml.".to_string(),
        _ => format!("{program} was not found"),
    })?;
    Ok((path, args))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn claude_and_copilot_are_told_of_the_other_folders() {
        let own = std::env::current_exe().unwrap();
        let own = own.to_str().unwrap();
        let mut config = AgentsConfig {
            claude: own.into(),
            copilot: own.into(),
            ..AgentsConfig::default()
        };
        let other = hefest_core::config::CustomAgent {
            command: own.into(),
            ..Default::default()
        };
        config.custom.insert("other".into(), other);
        let more = [PathBuf::from("/work/my api"), PathBuf::from("/work/docs")];
        let told = |program: &str| {
            let start = Start {
                info: &AgentInfo::new(program, program.into()),
                folder: Path::new("/work/web"),
                config: &config,
                brain: None,
                more: &more,
                hefest: Path::new("hefest"),
                files: None,
                state_dir: None,
                history: None,
                report: false,
                pane: 1,
            };
            let mut args = start.spawn().unwrap().args;
            args.retain(|a| a.starts_with("--add-dir"));
            args
        };
        let both = ["--add-dir=/work/my api", "--add-dir=/work/docs"];
        assert_eq!(told("claude"), both);
        assert_eq!(told("copilot"), both);
        assert!(told("other").is_empty(), "it may not know the option");
    }
}
