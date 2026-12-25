//! What agents report. Claude Code and Copilot run a command on what happens to them (a "hook")
//! with the event on its input; that command is this program with `hook`, which appends one
//! line per event to the file named by `HEFEST_AGENT_EVENTS`.

use std::io::Write;
use std::path::{Path, PathBuf};

use hefest_core::model::agent::is_session_id;
use serde_json::{Map, Value, json};

use crate::history;

/// How an agent's program is told where to report, and what for.
pub const EVENTS: &str = "HEFEST_AGENT_EVENTS";
pub const HISTORY: &str = "HEFEST_AGENT_HISTORY";
pub const PROGRAM: &str = "HEFEST_AGENT_PROGRAM";
pub const FOLDER: &str = "HEFEST_AGENT_FOLDER";

const NAMES: [&str; 7] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
    "SessionEnd",
];

/// Claude Code settings whose hooks report to Hefest.
pub fn settings(hefest: &Path) -> Value {
    let command = format!("\"{}\" hook", hefest.display());
    let run = json!([{"type": "command", "command": command, "timeout": 5}]);
    let hooks: Map<String, Value> = NAMES
        .into_iter()
        .map(|n| {
            let hook = if n.ends_with("ToolUse") {
                json!([{ "matcher": "*", "hooks": run }])
            } else {
                json!([{ "hooks": run }])
            };
            (n.to_string(), hook)
        })
        .collect();
    json!({ "hooks": hooks })
}

/// Copilot's hooks. Named the way Claude Code names them, its events arrive in the same form.
fn copilot_hooks(hefest: &Path) -> Value {
    // Copilot refuses a tool whose hook fails, so these never do.
    let exe = hefest.display().to_string().replace('\'', r"'\''");
    let run = format!("'{exe}' hook || true");
    let hook = json!([{"type": "command", "bash": run, "timeoutSec": 5}]);
    let names = NAMES.into_iter().map(|n| (n.to_string(), hook.clone()));
    let hooks: Map<String, Value> = names.collect();
    json!({"version": 1, "hooks": hooks})
}

/// A plugin for Hefest's own Copilots alone: nothing is written to the repository or to
/// `~/.copilot`. The folder is the same in every run, as Copilot keeps data for each.
pub fn copilot_plugin(state_dir: &Path, hefest: &Path) -> Option<PathBuf> {
    let dir = state_dir.join("copilot-plugin");
    hefest_sys::files::private_dir(&dir).ok()?;
    let about = json!({
        "name": "hefest",
        "description": "Shows in Hefest what Copilot is doing",
        "version": env!("CARGO_PKG_VERSION"),
    });
    write(&dir.join("plugin.json"), &about).ok()?;
    write(&dir.join("hooks.json"), &copilot_hooks(hefest)).ok()?;
    Some(dir)
}

/// Whole or not at all: another agent may be reading it.
pub(crate) fn write(path: &Path, value: &Value) -> std::io::Result<()> {
    let tmp = hefest_sys::files::temp_beside(path, value.to_string().as_bytes())?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `hefest hook`: takes the event from the input. It prints nothing and always succeeds, so it
/// never gets in the agent's way. Outside of Hefest it does nothing.
pub fn main() {
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut input);
    let var = |name: &str| std::env::var_os(name);
    let Some(event) = short(&input) else {
        return;
    };
    if let Some(events) = var(EVENTS) {
        append(Path::new(&events), &event);
    }
    let text = |k: &str| event.get(k).and_then(Value::as_str).unwrap_or("");
    let asked = text("hook_event_name") == "UserPromptSubmit";
    if let (true, Some(file), Some(folder)) = (asked, var(HISTORY), var(FOLDER)) {
        let program = std::env::var(PROGRAM).unwrap_or_else(|_| "claude".into());
        let (file, folder) = (Path::new(&file), Path::new(&folder));
        history::asked(file, &program, folder, text("session_id"), text("prompt"));
    }
}

fn append(path: &Path, event: &Value) {
    let line = event.to_string() + "\n";
    let mut open = std::fs::OpenOptions::new();
    let _ = open
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(line.as_bytes()));
}

fn cut(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

/// What Hefest needs of an event, not whole files.
fn short(input: &str) -> Option<Value> {
    let Ok(Value::Object(mut event)) = serde_json::from_str::<Value>(input) else {
        return None;
    };
    // Copilot may give what a tool was given as text.
    if let Some(Value::String(text)) = event.get("tool_input")
        && let Ok(parsed @ Value::Object(_)) = serde_json::from_str(text)
    {
        event.insert("tool_input".into(), parsed);
    }
    let done = event.get("hook_event_name").and_then(Value::as_str) == Some("PostToolUse");
    let mut edits = if done { edits(&event) } else { Vec::new() };
    if let Some(folder) = event.get("cwd").and_then(Value::as_str) {
        for (path, ..) in &mut edits {
            *path = Path::new(folder).join(&path).display().to_string();
        }
    }
    let question = question(&event);
    event.retain(|k, _| {
        matches!(
            k.as_str(),
            "hook_event_name"
                | "session_id"
                | "prompt"
                | "tool_name"
                | "message"
                | "notification_type"
                | "tool_input"
        )
    });
    for (name, most) in [("prompt", 400), ("message", 400)] {
        if let Some(Value::String(text)) = event.get_mut(name) {
            *text = cut(text, most);
        }
    }
    let id = event.get("session_id").and_then(Value::as_str);
    if !id.is_some_and(is_session_id) {
        event.remove("session_id");
    }
    match event.get_mut("tool_input") {
        Some(Value::Object(input)) => {
            input.retain(|_, v| v.is_string());
            for v in input.values_mut() {
                *v = cut(v.as_str().unwrap_or(""), 200).into();
            }
        }
        _ => {
            event.remove("tool_input");
        }
    }
    if let Some(question) = question {
        event.insert("question".into(), question.into());
    }
    if !edits.is_empty() {
        event.insert("edits".into(), json!(edits));
    }
    event.insert("at".into(), crate::now().into());
    Some(Value::Object(event))
}

/// What the agent asks you, if that is what its tool is for.
fn question(event: &Map<String, Value>) -> Option<String> {
    let tool = event.get("tool_name")?.as_str()?;
    let input = event.get("tool_input")?;
    let asked = match tool {
        "AskUserQuestion" => input.get("questions")?.get(0)?.get("question")?,
        // Copilot's.
        "ask_user" => input.get("question")?,
        _ => return None,
    };
    let line = asked.as_str()?.split_whitespace().collect::<Vec<_>>();
    Some(cut(&line.join(" "), 300)).filter(|q| !q.is_empty())
}

/// The files a finished edit changed, with the lines added and removed. Knows the tools of
/// Claude Code and of Copilot, which name the same things differently.
fn edits(event: &Map<String, Value>) -> Vec<(String, usize, usize)> {
    let tool = event.get("tool_name").and_then(Value::as_str);
    let tool = tool.unwrap_or("").to_lowercase();
    let Some(input) = event.get("tool_input") else {
        return Vec::new();
    };
    // Some models of Copilot send a patch of several files.
    let texts = [Some(input), input.get("patch"), input.get("input")];
    let mut texts = texts.into_iter().flatten().filter_map(Value::as_str);
    if let Some(patch) = texts.find(|t| t.contains("*** Begin Patch")) {
        return patched(patch);
    }
    let one = |v: &Value, keys: [&str; 2]| {
        let mut found = keys.iter().filter_map(|k| v.get(*k)?.as_str());
        found.next().map(str::to_string)
    };
    let Some(path) = one(input, ["file_path", "path"]) else {
        return Vec::new();
    };
    let patch = event
        .get("tool_response")
        .and_then(|r| r.get("structuredPatch"));
    let hunks = patch.and_then(Value::as_array).filter(|h| !h.is_empty());
    let change = |edit: &Value| {
        let old = one(edit, ["old_string", "old_str"]);
        let new = one(edit, ["new_string", "new_str"]);
        if old.is_none() && new.is_none() {
            return None;
        }
        let (old, new) = (old.unwrap_or_default(), new.unwrap_or_default());
        let d = hefest_diff::diff(&old, &new, 0);
        Some((d.added as usize, d.removed as usize))
    };
    let counted = match (tool.as_str(), hunks) {
        ("edit" | "multiedit" | "write", Some(hunks)) => {
            let lines = hunks.iter().filter_map(|h| h.get("lines")?.as_array());
            let lines: Vec<&str> = lines.flatten().filter_map(Value::as_str).collect();
            let count = |sign| lines.iter().filter(|l| l.starts_with(sign)).count();
            Some((count('+'), count('-')))
        }
        ("multiedit", None) => input.get("edits").and_then(Value::as_array).map(|all| {
            let each = all.iter().filter_map(change);
            each.fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
        }),
        ("edit" | "write" | "create" | "str_replace_editor", None) => {
            let whole = one(input, ["content", "file_text"]);
            change(input).or(whole.map(|text| (text.lines().count(), 0)))
        }
        _ => None,
    };
    counted.map(|(a, r)| (path, a, r)).into_iter().collect()
}

/// The files in an `apply_patch` patch.
fn patched(patch: &str) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    for line in patch.lines() {
        let file = ["*** Update File: ", "*** Add File: ", "*** Delete File: "]
            .iter()
            .find_map(|head| line.strip_prefix(head));
        match (file, out.last_mut()) {
            (Some(file), _) => out.push((file.trim().to_string(), 0, 0)),
            (None, Some(last)) if line.starts_with('+') => last.1 += 1,
            (None, Some(last)) if line.starts_with('-') => last.2 += 1,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn edits_are_counted_by_line() {
        let count = |json: &str| {
            let event: Value = serde_json::from_str(json).unwrap();
            edits(event.as_object().unwrap())
        };
        let one = |path: &str, added, removed| vec![(path.to_string(), added, removed)];
        // Claude Code's own patch, when there is one.
        let patch = r#"{"tool_name":"Edit","tool_input":{"file_path":"a","old_string":"x","new_string":"y"},
            "tool_response":{"structuredPatch":[{"lines":[" a","-b","+c","+d"]}]}}"#;
        assert_eq!(count(patch), one("a", 2, 1));
        let edit = r#"{"tool_name":"Edit","tool_input":{"file_path":"a","old_string":"a\nb\n","new_string":"a\nc\nd\n"}}"#;
        assert_eq!(count(edit), one("a", 2, 1));
        let new = r#"{"tool_name":"Write","tool_input":{"file_path":"a","content":"a\nb\n"},"tool_response":{"structuredPatch":[]}}"#;
        assert_eq!(count(new), one("a", 2, 0));
        assert!(count(r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#).is_empty());
    }

    #[test]
    fn copilots_edits_are_counted_too() {
        let count = |tool: &str, input: Value| {
            let event = json!({"tool_name": tool, "tool_input": input});
            edits(event.as_object().unwrap())
        };
        let edit = json!({"path": "a", "old_str": "a\nb\n", "new_str": "a\nc\nd\n"});
        assert_eq!(count("edit", edit), [("a".to_string(), 2, 1)]);
        let new = json!({"path": "a", "file_text": "a\nb\n"});
        assert_eq!(count("create", new), [("a".to_string(), 2, 0)]);
        let read = json!({"command": "view", "path": "a"});
        assert!(count("str_replace_editor", read).is_empty());
        let patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@ fn x\n one\n-two\n+2\n+3\n*** Add File: b\n+new\n*** End Patch";
        let found = [("src/a.rs".to_string(), 2, 1), ("b".to_string(), 1, 0)];
        assert_eq!(count("apply_patch", patch.into()), found);
        assert_eq!(count("apply_patch", json!({"patch": patch})), found);
    }

    #[test]
    fn an_event_is_cut_to_what_is_needed() {
        let event = format!(
            r#"{{"hook_event_name":"PreToolUse","session_id":"--bad","transcript_path":"/x","tool_input":{{"file_path":"a.rs","content":"{}","n":1}}}}"#,
            "y".repeat(5000)
        );
        let line = short(&event).unwrap();
        assert!(line.to_string().len() < 400);
        assert!(line.get("transcript_path").is_none() && line.get("session_id").is_none());
        assert_eq!(line["tool_input"]["file_path"], "a.rs");
        assert!(short("not json").is_none());
        // What a tool was given can come as text, and a path from the agent's folder.
        let event = r#"{"hook_event_name":"PostToolUse","cwd":"/w","tool_name":"edit",
            "tool_input":"{\"path\":\"a.rs\",\"old_str\":\"x\",\"new_str\":\"y\"}"}"#;
        let path = Path::new("/w").join("a.rs").display().to_string();
        assert_eq!(short(event).unwrap()["edits"], json!([[path, 1, 1]]));
    }

    #[test]
    fn a_question_is_kept() {
        let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion",
            "tool_input":{"questions":[{"question":"Which\n database?","options":[]}]}}"#;
        assert_eq!(short(ask).unwrap()["question"], "Which database?");
        let ask = r#"{"tool_name":"ask_user","tool_input":{"question":"Go on?"}}"#;
        assert_eq!(short(ask).unwrap()["question"], "Go on?");
        let other = r#"{"tool_name":"Bash","tool_input":{"question":"x"}}"#;
        assert!(short(other).unwrap().get("question").is_none());
    }

    #[test]
    fn the_programs_are_told_to_run_hefest() {
        let settings = settings(Path::new("/opt/my hefest"));
        let stop = &settings["hooks"]["Stop"][0]["hooks"][0]["command"];
        assert_eq!(stop, "\"/opt/my hefest\" hook");
        assert_eq!(settings["hooks"]["PostToolUse"][0]["matcher"], "*");
        let hooks = copilot_hooks(Path::new("/opt/it's/Hefest"));
        assert_eq!(hooks["version"], 1);
        assert_eq!(
            hooks["hooks"]["PreToolUse"][0]["bash"],
            r"'/opt/it'\''s/Hefest' hook || true"
        );
        let dir = tempfile::tempdir().unwrap();
        let plugin = copilot_plugin(dir.path(), Path::new("/opt/hefest")).unwrap();
        assert!(plugin.join("plugin.json").is_file() && plugin.join("hooks.json").is_file());
    }
}
