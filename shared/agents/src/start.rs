//! The command that starts an agent.

use std::path::{Path, PathBuf};

use hefest_core::config::AgentsConfig;
use hefest_core::model::agent::{self, AgentInfo, is_session_id};
use hefest_sys::{caps, shells::which};
use hefest_term::Spawn;
use serde_json::{Map, Value, json};

use crate::{ask, control, hooks};

/// What this program needs to find its folders and yours.
const NEEDED: [&str; 11] = [
    "HEFEST_CONFIG_DIR",
    "HEFEST_DATA_DIR",
    "HEFEST_STATE_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "SYSTEMROOT",
];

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
    /// Where trust and the tests to pass are kept.
    pub data_dir: Option<&'a Path>,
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
            let mut settings = hooks::settings(self.hefest);
            if cfg.control {
                let rule = |tool| format!("mcp__{}__{tool}", control::SERVER);
                settings["permissions"] = json!({"allow": control::HARMLESS.map(rule)});
            }
            if let Some(settings) = self.file("hooks.json", &settings) {
                option("--settings", settings);
            }
            if let Some(mcp) = self.servers_file() {
                option("--mcp-config", mcp);
                if let Some(dirs) = self.brain {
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
            // As old a version may not know this either.
            if let Some(mcp) = self.servers_file().filter(|_| self.report) {
                args.push(format!("--additional-mcp-config=@{mcp}"));
                if self.config.control {
                    let rule = |tool| format!("{}({tool})", control::SERVER);
                    let rules = control::HARMLESS.map(rule).join(",");
                    args.push(format!("--allow-tool={rules}"));
                }
            }
        }
        if info.program == "codex" && self.files.is_some() {
            args.extend(hooks::codex_options());
            args.extend(self.codex_servers());
        }
        if info.has_hooks() || matches!(&*info.program, "copilot" | "codex") {
            // One word: a list would take what comes after it too.
            let more = self.more.iter();
            args.extend(more.map(|f| format!("--add-dir={}", f.display())));
        }
        match (info.program.as_str(), session) {
            ("codex", Some(s)) => args.extend(["resume".into(), s.clone()]),
            ("kiro", Some(s)) => {
                args.extend(["chat".into(), "--resume-id".into(), s.clone()]);
            }
            _ => {}
        }
        let mut env = vec![("HEFEST_AGENT_PANE".to_string(), self.pane.to_string())];
        let own = hefest_sys::process::NOT_FROM_HERE.iter();
        env.extend(own.map(|(k, v)| (k.to_string(), v.to_string())));
        // The terminal shows them. Set for other programs, or by whoever started Hefest, these
        // would leave an agent black and white.
        env.extend(caps::COLOR_VARS.map(|k| (k.to_string(), String::new())));
        let mut tell = |name: &str, path: &Path| {
            env.push((name.to_string(), path.display().to_string()));
        };
        if let Some(files) = self.files {
            tell(hooks::EVENTS, &events(files));
            tell(hooks::HOOK, self.hefest);
            tell(hooks::FOLDER, self.folder);
            tell(hooks::PROGRAM, Path::new(&info.program));
            if self.config.warn {
                tell(hooks::WARN, Path::new("1"));
            }
            // One that may write there could trust its own folder and choose what runs, or
            // answer itself.
            let may = || std::iter::once(self.folder).chain(self.more.iter().map(|f| &**f));
            let safe = |p: &Path| !may().any(|f| holds(f, p));
            if let Some(data) = self.data_dir.filter(|d| safe(d)) {
                tell(hooks::DATA, data);
            }
            if let Some(asks) = self.state_dir.map(ask::dir).filter(|a| safe(a)) {
                tell(hooks::ASKS, &asks);
            }
        }
        if let Some(history) = self.history {
            tell(hooks::HISTORY, history);
        }
        Ok(Spawn {
            name: info.name.clone(),
            program,
            args,
            cwd: self.folder.to_path_buf(),
            env,
        })
    }

    /// The tools it is given for this run only: the brain, and what it may do with the window.
    fn servers(&self) -> Map<String, Value> {
        let mut all = Map::new();
        // Programs start these with next to nothing of their own environment.
        let mut env = Map::new();
        let mut set = |name: &str, value: String| {
            // Copilot would put a variable there.
            if !value.contains('$') {
                env.insert(name.into(), value.into());
            }
        };
        for name in NEEDED {
            if let Ok(value) = std::env::var(name) {
                set(name, value);
            }
        }
        if let Some(dirs) = self.brain {
            set("HEFEST_BRAIN_DIR", dirs.global.display().to_string());
        }
        let mut add = |name: &str, args: Value, env: &Map<String, Value>| {
            let server = json!({
                "type": "stdio",
                "command": self.hefest.to_string_lossy(),
                "args": args,
                "env": env,
                "tools": ["*"],
            });
            all.insert(name.into(), server);
        };
        if self.brain.is_some() {
            let args = json!(["mcp", "--workspace", self.folder.to_string_lossy()]);
            add("hefest-brain", args, &env);
        }
        if let Some(files) = self.files.filter(|_| self.config.control) {
            let events = events(files).display().to_string();
            env.insert(hooks::EVENTS.into(), events.into());
            add(control::SERVER, json!(["do", "--mcp"]), &env);
        }
        all
    }

    /// The same as a file, for the programs that read one. `None`: there are none.
    fn servers_file(&self) -> Option<String> {
        let all = self.servers();
        let some = !all.is_empty();
        some.then(|| self.file("mcp.json", &json!({"mcpServers": all})))?
    }

    fn codex_servers(&self) -> Vec<String> {
        let mut args = Vec::new();
        for (name, server) in &self.servers() {
            for key in ["command", "args", "env"] {
                if let Some(value) = server.get(key).and_then(toml) {
                    args.extend(["-c".into(), format!("mcp_servers.{name}.{key}={value}")]);
                }
            }
        }
        args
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

/// Whether `folder` is around `path`, however the two are written.
fn holds(folder: &Path, path: &Path) -> bool {
    let real = |p: &Path| {
        let there = p
            .ancestors()
            .find_map(|a| Some((a, a.canonicalize().ok()?)));
        there.map_or(p.to_path_buf(), |(a, real)| {
            p.strip_prefix(a)
                .map_or(real.clone(), |rest| real.join(rest))
        })
    };
    real(path).starts_with(real(folder))
}

/// A value the way Codex reads it. Strings of JSON are strings of TOML, too.
fn toml(value: &Value) -> Option<String> {
    Some(match value {
        Value::String(_) | Value::Bool(_) | Value::Number(_) => value.to_string(),
        Value::Array(all) => {
            let all: Option<Vec<String>> = all.iter().map(toml).collect();
            format!("[{}]", all?.join(","))
        }
        Value::Object(all) => {
            let one =
                |(k, v): (&String, &Value)| Some(format!("{}={}", Value::from(&**k), toml(v)?));
            let all: Option<Vec<String>> = all.iter().map(one).collect();
            format!("{{{}}}", all?.join(","))
        }
        Value::Null => return None,
    })
}

/// The program that agents called `name` are, and what it is always started with.
pub fn program(name: &str, cfg: &AgentsConfig) -> Result<(PathBuf, Vec<String>), String> {
    // One of your own of that name says how it is called.
    if let Some(own) = cfg
        .custom
        .get(name)
        .filter(|_| cfg.command_of(name).is_empty())
    {
        let program = own.command.clone();
        let path = which(&program).ok_or_else(|| format!("{program} was not found"))?;
        return Ok((path, own.args.clone()));
    }
    let Some(known) = agent::program(name) else {
        return Err(format!("There is no agent named {name} in config.yaml"));
    };
    let set = cfg.command_of(name);
    let command = if set.is_empty() { known.command } else { set };
    let (full, install) = (known.full, known.install);
    let path = which(command).ok_or_else(|| {
        format!("{full} was not found. {install}, or set agents.{name} in config.yaml.")
    })?;
    let args = Vec::new();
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
            codex: own.into(),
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
                data_dir: None,
                history: None,
                report: false,
                pane: 1,
            };
            let spawn = start.spawn().unwrap();
            // Whatever this computer says of colors, agents have them.
            let empty = |k: &&str| spawn.env.contains(&(k.to_string(), String::new()));
            assert!(["NO_COLOR", "FORCE_COLOR"].iter().all(empty));
            let mut args = spawn.args;
            args.retain(|a| a.starts_with("--add-dir"));
            args
        };
        let both = ["--add-dir=/work/my api", "--add-dir=/work/docs"];
        assert_eq!(told("claude"), both);
        assert_eq!(told("copilot"), both);
        assert_eq!(told("codex"), both);
        assert!(told("other").is_empty(), "it may not know the option");
    }

    #[test]
    fn claude_copilot_and_codex_get_the_brain_and_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let own = std::env::current_exe().unwrap();
        let own = own.to_str().unwrap();
        let mut config = AgentsConfig {
            claude: own.into(),
            copilot: own.into(),
            codex: own.into(),
            kiro: own.into(),
            ..AgentsConfig::default()
        };
        let dirs = hefest_brain::Dirs::new(Some(dir.path()), &dir.path().join("notes"));
        let start = |program: &str, config: &AgentsConfig, brain: bool, report: bool| {
            let start = Start {
                info: &AgentInfo::new(program, program.into()),
                folder: dir.path(),
                config,
                brain: brain.then_some(&dirs),
                more: &[],
                hefest: Path::new("hefest"),
                files: Some(&dir.path().join("files")),
                state_dir: Some(&dir.path().join("state")),
                data_dir: None,
                history: None,
                report,
                pane: 1,
            };
            start.spawn().unwrap().args.join("\n")
        };
        let written = || -> Value {
            let text = std::fs::read(dir.path().join("files/mcp.json")).unwrap();
            serde_json::from_slice(&text).unwrap()
        };
        for program in ["claude", "copilot"] {
            let args = start(program, &config, true, true);
            assert!(args.contains("mcp-config"), "{args}");
            let all = &written()["mcpServers"];
            assert_eq!(all["hefest-brain"]["args"][0], "mcp");
            let notes = dir.path().join("notes").display().to_string();
            assert_eq!(all["hefest-brain"]["env"]["HEFEST_BRAIN_DIR"], *notes);
            assert_eq!(all["hefest-window"]["args"], json!(["do", "--mcp"]));
            let events = events(&dir.path().join("files")).display().to_string();
            assert_eq!(all["hefest-window"]["env"][hooks::EVENTS], *events);
            assert!(all["hefest-brain"]["env"].get(hooks::EVENTS).is_none());
        }
        let args = start("copilot", &config, true, true);
        assert!(args.contains("--allow-tool=hefest-window(look),hefest-window(open_file)"));
        assert!(!args.contains("(new_"), "those it asks about");
        let old = start("copilot", &config, true, false);
        assert!(
            !old.contains("mcp") && !old.contains("--allow-tool"),
            "{old}"
        );
        let args = start("codex", &config, true, true);
        assert!(args.contains("mcp_servers.hefest-brain.command=\"hefest\""));
        assert!(args.contains("mcp_servers.hefest-window.args=[\"do\",\"--mcp\"]"));
        assert!(!start("kiro", &config, true, true).contains("mcp"));
        // Each without the other, and neither.
        config.control = false;
        start("copilot", &config, true, true);
        assert_eq!(written()["mcpServers"].as_object().unwrap().len(), 1);
        for program in ["claude", "copilot", "codex"] {
            let args = start(program, &config, false, true);
            assert!(
                !args.contains("mcp") && !args.contains("--allow-tool"),
                "{args}"
            );
        }
    }

    #[test]
    fn an_agent_that_may_write_hefests_data_is_not_told_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| {
            let path = dir.path().join(n);
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        let (home, work) = (at("home"), at("work"));
        let (data, state, files) = (at("home/data"), at("home/state"), at("files"));
        let own = std::env::current_exe().unwrap();
        let config = AgentsConfig {
            claude: own.to_str().unwrap().into(),
            ..AgentsConfig::default()
        };
        let told = |folder: &Path, more: &[PathBuf]| {
            let start = Start {
                info: &AgentInfo::new("claude", "claude".into()),
                folder,
                config: &config,
                brain: None,
                more,
                hefest: Path::new("hefest"),
                files: Some(&files),
                state_dir: Some(&state),
                data_dir: Some(&data),
                history: None,
                report: false,
                pane: 1,
            };
            let env = start.spawn().unwrap().env;
            [hooks::DATA, hooks::ASKS].map(|name| env.iter().any(|(k, _)| k == name))
        };
        assert_eq!(told(&work, &[]), [true, true]);
        assert_eq!(told(&home, &[]), [false, false]);
        assert_eq!(told(&work, std::slice::from_ref(&home)), [false, false]);
        assert_eq!(told(&data, &[]), [false, true]);
    }
}
