//! Kiro only takes hooks from files: in the project, or in `~/.kiro/hooks`. Neither is Hefest's,
//! so one is written to the second, and only after you said yes. Outside of Hefest it does
//! nothing.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::hooks;

/// What Kiro calls the events Hefest wants, and how long each may take (seconds).
const EVENTS: [(&str, u64); 7] = [
    ("SessionStart", 5),
    ("UserPromptSubmit", 30),
    ("PreToolUse", 15),
    ("PermissionRequest", hooks::LONG),
    ("PostToolUse", 5),
    ("Stop", hooks::LONG),
    ("SessionEnd", 5),
];

/// The file. `None`: there is no home, or it is not known how Kiro runs hooks here (Windows).
pub fn file() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let moved = std::env::var_os("KIRO_HOME").map(PathBuf::from);
    let home = || Some(std::env::home_dir()?.join(".kiro"));
    let kiro = moved.filter(|p| p.is_absolute()).or_else(home)?;
    Some(kiro.join("hooks").join("hefest.json"))
}

fn content() -> Value {
    let hook = |(name, timeout): (&str, u64)| {
        // Kiro may refuse a tool whose hook fails: one that is not there does not.
        let program = format!("${}", hooks::HOOK);
        let run = format!("if [ -x \"{program}\" ]; then \"{program}\" hook {name}; fi");
        json!({
            "name": format!("hefest-{name}"),
            "trigger": name,
            "action": {"type": "command", "command": run},
            "timeout": timeout,
        })
    };
    let all: Vec<Value> = EVENTS.into_iter().map(hook).collect();
    json!({"version": "v1", "hooks": all})
}

/// Whether Kiro reports to Hefest already.
pub fn is_set(file: &Path) -> bool {
    let text = std::fs::read(file).ok();
    text.and_then(|t| serde_json::from_slice::<Value>(&t).ok()) == Some(content())
}

pub fn set(file: &Path) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_vec_pretty(&content())?;
    hefest_sys::files::write_whole(file, &text)
}

/// Whether you should be asked: only once, whatever you say.
pub fn ask_once(state_dir: &Path) -> Option<PathBuf> {
    let file = file().filter(|f| !is_set(f))?;
    let asked = state_dir.join("kiro-asked");
    // An older version of the file is yours already, and may be renewed.
    if file.exists() {
        let _ = set(&file);
        return None;
    }
    if asked.exists() {
        return None;
    }
    std::fs::create_dir_all(state_dir).ok()?;
    std::fs::write(&asked, "").ok()?;
    Some(file)
}

/// The question, for both versions of Hefest.
pub const TITLE: &str = "Let Kiro tell Hefest what it does?";
pub const TEXT: &str = "Hefest then shows when Kiro works, asks and is done, and you can answer it \
    from Hefest. For that Hefest writes one file, ~/.kiro/hooks/hefest.json. It does nothing when \
    you use Kiro outside of Hefest.";

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn its_file_is_written_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hooks/hefest.json");
        assert!(!is_set(&file));
        set(&file).unwrap();
        assert!(is_set(&file));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("PermissionRequest") && text.contains("\"version\": \"v1\""));
        std::fs::write(&file, "{}").unwrap();
        assert!(!is_set(&file));
    }

    #[cfg(unix)]
    #[test]
    fn outside_of_hefest_it_does_nothing() {
        let all = content();
        for hook in all["hooks"].as_array().unwrap() {
            let run = hook["action"]["command"].as_str().unwrap();
            let mut cmd = std::process::Command::new("sh");
            let out = cmd.arg("-c").arg(run).env_remove(hooks::HOOK).output();
            let out = out.unwrap();
            assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty());
        }
    }
}
