//! What agents report. Claude Code, Copilot, Codex and Kiro run a command on what happens to them
//! (a "hook") with the event on its input; that command is this program with `hook`, which
//! appends one line per event to the file named by `HEFEST_AGENT_EVENTS`.
//!
//! To three events it may answer: what the agent asks to be allowed ([`crate::ask`]), a file it is
//! about to change that another agent or another worktree changes too, and its wish to stop ([`crate::checks`]).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hefest_core::model::agent::is_session_id;
use hefest_core::model::ticket::visible;
use hefest_git::{Elsewhere, Repo};
use serde_json::{Map, Value, json};

use crate::ask::{self, Answer, Asked, Wish};
use crate::checks::{Checks, Outcome, TRIES};
use crate::history;
use crate::together::{self, Beside};

/// How an agent's program is told where to report, and what for.
pub const EVENTS: &str = "HEFEST_AGENT_EVENTS";
pub const HISTORY: &str = "HEFEST_AGENT_HISTORY";
pub const PROGRAM: &str = "HEFEST_AGENT_PROGRAM";
pub const FOLDER: &str = "HEFEST_AGENT_FOLDER";
/// This program: hooks whose text must not change name it by this.
pub const HOOK: &str = "HEFEST_AGENT_HOOK";
/// Where questions are asked; without it only the agent's terminal asks.
pub const ASKS: &str = "HEFEST_AGENT_ASKS";
/// Where trust and the tests to pass are kept.
pub const DATA: &str = "HEFEST_AGENT_DATA";
/// Say so when another agent or another worktree changes the same file.
pub const WARN: &str = "HEFEST_AGENT_WARN";
/// All of them. What an agent's work starts does not get them.
pub const OWN: [&str; 9] = [
    EVENTS,
    HISTORY,
    PROGRAM,
    FOLDER,
    HOOK,
    ASKS,
    DATA,
    WARN,
    "HEFEST_AGENT_PANE",
];

/// How long a hook may take that waits for you, or for tests (seconds).
pub const LONG: u64 = 3600;
/// It ends by itself before.
const PATIENCE: Duration = Duration::from_secs(LONG - 60);
/// An edit is not kept waiting longer than this.
const LOOKS: Duration = Duration::from_secs(5);

/// The events, and how long the hook for each may take (seconds).
const NAMES: [(&str, u64); 10] = [
    ("SessionStart", 5),
    ("UserPromptSubmit", 30),
    ("PreToolUse", 15),
    ("PermissionRequest", LONG),
    ("PostToolUse", 5),
    ("PostToolUseFailure", 5),
    ("Notification", 5),
    ("Stop", LONG),
    ("Interrupt", 3),
    ("SessionEnd", 3),
];

/// Claude Code settings whose hooks report to Hefest.
pub fn settings(hefest: &Path) -> Value {
    let command = format!("\"{}\" hook", hefest.display());
    let hooks: Map<String, Value> = NAMES
        .into_iter()
        .map(|(n, timeout)| {
            let run = json!([{"type": "command", "command": command, "timeout": timeout}]);
            let hook = if n.contains("ToolUse") {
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
    // It may ask more than its terminal would, and does not know the others.
    let not = ["PermissionRequest", "PostToolUseFailure", "Interrupt"];
    let names = NAMES.into_iter().filter(|(n, _)| !not.contains(n));
    let hook = |(name, timeout): (&str, u64)| {
        let hook = json!([{"type": "command", "bash": run, "timeoutSec": timeout}]);
        (name.to_string(), hook)
    };
    let hooks: Map<String, Value> = names.map(hook).collect();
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

/// Options for Codex: its hooks, for this run only. Codex shows them to you and runs none before
/// you said yes. It remembers that for this very text, so the text is the same in every version
/// of Hefest, wherever it is installed.
///
/// There is an option that runs hooks without asking. It would run those a project brings, too.
pub fn codex_options() -> Vec<String> {
    let run = if cfg!(windows) {
        format!("\"%{HOOK}%\" hook")
    } else {
        format!("\"${HOOK}\" hook")
    };
    let not = ["PostToolUseFailure", "Notification"];
    let names = NAMES.into_iter().filter(|(n, _)| !not.contains(n));
    let option = |(name, timeout): (&str, u64)| {
        let hook = format!("{{type=\"command\",command='{run}',timeout={timeout}}}");
        [
            "-c".to_string(),
            format!("hooks.{name}=[{{hooks=[{hook}]}}]"),
        ]
    };
    names.flat_map(option).collect()
}

/// Whole or not at all: another agent may be reading it.
pub(crate) fn write(path: &Path, value: &Value) -> std::io::Result<()> {
    let tmp = hefest_sys::files::temp_beside(path, value.to_string().as_bytes())?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `hefest hook`: takes the event from the input. Outside of Hefest it does nothing. What goes
/// wrong in it never gets in the agent's way. Returns the code to end with.
pub fn main() -> i32 {
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut input);
    let Ok(Value::Object(mut event)) = serde_json::from_str::<Value>(&input) else {
        return 0;
    };
    // Kiro's hooks say themselves what they are for.
    if let Some(name) = std::env::args().nth(2) {
        event.insert("hook_event_name".into(), name.into());
    }
    let Some(hook) = Hook::here(event) else {
        return 0;
    };
    hook.run()
}

/// An event of an agent, and where it belongs.
struct Hook {
    event: Map<String, Value>,
    program: String,
    /// What the agent reports to.
    events: PathBuf,
    folder: PathBuf,
}

impl Hook {
    fn here(event: Map<String, Value>) -> Option<Self> {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        Some(Self {
            event,
            program: std::env::var(PROGRAM).unwrap_or_else(|_| "claude".into()),
            events: var(EVENTS)?,
            folder: var(FOLDER).or_else(|| std::env::current_dir().ok())?,
        })
    }

    fn text(&self, key: &str) -> &str {
        self.event.get(key).and_then(Value::as_str).unwrap_or("")
    }

    /// Reports the event, as Hefest needs it.
    fn report(&self) -> Value {
        let event = short(self.event.clone());
        append(&self.events, &event);
        event
    }

    /// Reports something Hefest itself did.
    fn note(&self, name: &str, more: Value) {
        let mut event = json!({"hook_event_name": name, "at": crate::now()});
        if let (Some(event), Value::Object(more)) = (event.as_object_mut(), more) {
            event.extend(more);
        }
        append(&self.events, &event);
    }

    fn checks(&self) -> Option<Checks> {
        let data = PathBuf::from(std::env::var_os(DATA)?);
        Checks::of(&data, &self.folder, self.events.parent()?)
    }

    fn run(&self) -> i32 {
        match self.text("hook_event_name") {
            "UserPromptSubmit" => {
                let event = self.report();
                let text = |k: &str| event.get(k).and_then(Value::as_str).unwrap_or("");
                if let Some(file) = std::env::var_os(HISTORY) {
                    let (id, prompt) = (text("session_id"), text("prompt"));
                    history::asked(Path::new(&file), &self.program, &self.folder, id, prompt);
                }
                if let Some(checks) = self.checks() {
                    checks.begin();
                }
            }
            "PermissionRequest" => return self.ask(),
            "PreToolUse" => {
                self.report();
                return self.warn();
            }
            "Stop" => return self.stop(),
            _ => {
                self.report();
            }
        }
        0
    }

    // ---- what it asks to be allowed ------------------------------------------------------

    fn ask(&self) -> i32 {
        let Some((what, whole)) = wanted(&self.event) else {
            return 0;
        };
        let Some(dir) = std::env::var_os(ASKS).map(PathBuf::from) else {
            self.report();
            return 0;
        };
        let asked = Asked {
            agent: self.events.clone(),
            wish: wish(self.text("tool_name")),
            what,
            whole,
            // Claude Code asks in its terminal at the same time, and takes the first answer.
            hidden: self.program != "claude",
            at: std::time::UNIX_EPOCH
                .elapsed()
                .map_or(0, |d| d.as_millis() as u64),
        };
        let begun = || {
            self.report();
            let mut since = Since::now(self);
            move || since.over()
        };
        let said = ask::ask(&dir, &asked, PATIENCE, begun);
        let decision = match said {
            Some(Answer::Allow) => json!({"behavior": "allow"}),
            Some(Answer::Deny) => {
                json!({"behavior": "deny", "message": "The user said no to this in Hefest."})
            }
            Some(Answer::There) | None => return 0,
        };
        let allowed = said == Some(Answer::Allow);
        self.note("HefestAnswered", json!({"allowed": allowed}));
        let decided = json!({"hookEventName": "PermissionRequest", "decision": decision});
        say(&json!({"hookSpecificOutput": decided}));
        0
    }

    // ---- what others are changing --------------------------------------------------------

    /// Holds an edit back once, if another agent in this folder is changing that file, or another
    /// worktree changed it, too. What a hook adds
    /// to an edit that goes through is only read after it.
    fn warn(&self) -> i32 {
        if std::env::var_os(WARN).is_none() {
            return 0;
        }
        let files = touched(&self.event);
        if files.is_empty() {
            return 0;
        }
        let at = self.text("cwd");
        let at = if at.is_empty() {
            &self.folder
        } else {
            Path::new(at)
        };
        let files: Vec<PathBuf> = files.iter().map(|f| at.join(f)).collect();
        let told = self.events.with_file_name("told");
        let events = self.events.clone();
        let (tell_here, hear_here) = std::sync::mpsc::channel();
        let (tell_there, hear_there) = std::sync::mpsc::channel();
        let looks = std::thread::Builder::new().spawn(move || {
            // What is near is found at once, and is not lost when the rest takes too long.
            let _ = tell_here.send(beside(&files, &events, &told));
            let _ = tell_there.send(news(&files, &told));
        });
        if looks.is_err() {
            return 0;
        }
        let begun = std::time::Instant::now();
        let here = hear_here.recv_timeout(LOOKS).unwrap_or_default();
        let left = LOOKS.saturating_sub(begun.elapsed());
        let there = hear_there.recv_timeout(left).unwrap_or_default();
        let said = if let Some((file, others)) = here.first() {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let names: Vec<&str> = others.iter().map(|o| o.name.as_str()).collect();
            format!("{name} is being changed by {}", names.join(", "))
        } else if let Some((file, others)) = there.first() {
            let names: Vec<&str> = others.iter().map(|o| o.name.as_str()).collect();
            format!("{file} is also changed in {}", names.join(", "))
        } else {
            return 0;
        };
        self.note("HefestWarned", json!({"message": cut(&said, 200)}));
        let mut why = Vec::new();
        if !here.is_empty() {
            why.push(warning_here(&here));
        }
        if !there.is_empty() {
            why.push(warning(&there));
        }
        self.refuse(&why.join("\n\n"))
    }

    /// Turns down what the agent is about to do, each program in its own way.
    fn refuse(&self, why: &str) -> i32 {
        let decided = match self.program.as_str() {
            "kiro" => {
                let _ = writeln!(std::io::stderr().lock(), "{why}");
                return 2;
            }
            "copilot" => json!({"permissionDecision": "deny", "permissionDecisionReason": why}),
            _ => json!({"hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": why,
            }}),
        };
        say(&decided);
        0
    }

    // ---- when it wants to stop -----------------------------------------------------------

    fn stop(&self) -> i32 {
        let Some(checks) = self.checks().filter(Checks::due) else {
            self.report();
            return 0;
        };
        self.note("HefestTests", json!({"state": "run"}));
        let mut since = Since::now(self);
        let outcome = checks.run(|| since.over());
        if outcome == Outcome::Overtaken {
            return 0;
        }
        // Kiro cannot be sent back.
        let again = |n: u32| n <= TRIES && self.program != "kiro";
        if let Outcome::Failed(said, n) = &outcome
            && again(*n)
        {
            self.note("HefestTests", json!({"state": "back", "try": n}));
            let why = format!(
                "The tests of this project fail, so you are not done. This is the end of their \
                 output:\n\n{said}\n\nFind out why and fix it, without weakening the tests. If \
                 it is not because of your changes, or you cannot fix it, say so to the user."
            );
            say(&json!({"decision": "block", "reason": why}));
            return 0;
        }
        self.report();
        let state = match outcome {
            Outcome::Passed => "passed",
            Outcome::NotTrusted => "untrusted",
            Outcome::Failed(..) => "failed",
            Outcome::Overtaken => return 0,
        };
        self.note("HefestTests", json!({"state": state}));
        0
    }
}

/// Answers the agent's program.
fn say(answer: &Value) {
    let _ = writeln!(std::io::stdout().lock(), "{answer}");
}

/// What an agent reported after a hook began to wait.
struct Since {
    events: PathBuf,
    read: u64,
    tool: Option<Value>,
    input: Option<Value>,
}

impl Since {
    fn now(hook: &Hook) -> Self {
        let own = short(hook.event.clone());
        Self {
            events: hook.events.clone(),
            read: std::fs::metadata(&hook.events).map_or(0, |m| m.len()),
            tool: own.get("tool_name").cloned(),
            input: own.get("tool_input").cloned(),
        }
    }

    /// Whether what the hook waits for was settled in another way.
    fn over(&mut self) -> bool {
        let lines = crate::follow::lines(&self.events, &mut self.read);
        lines.iter().any(|e| match e["hook_event_name"].as_str() {
            Some("Stop" | "Interrupt" | "UserPromptSubmit" | "SessionStart" | "SessionEnd") => true,
            Some("PostToolUse" | "PostToolUseFailure") => {
                e.get("tool_name") == self.tool.as_ref()
                    && e.get("tool_input") == self.input.as_ref()
            }
            _ => false,
        })
    }
}

/// Notes in `told` that the agent knows this. Whether it could be noted: else it would be told
/// every time, and never get to change anything.
fn note_told(told: &Path, line: &str) -> bool {
    let mut open = std::fs::OpenOptions::new();
    let noted = open.create(true).append(true).open(told);
    let noted = noted.and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()));
    noted.is_ok()
}

/// The files among `files` that other agents in this folder are changing, and that the agent was
/// not told of yet.
fn beside(files: &[PathBuf], events: &Path, told: &Path) -> Vec<(PathBuf, Vec<Beside>)> {
    let known = std::fs::read_to_string(told).unwrap_or_default();
    let mut found = Vec::new();
    for (file, mut others) in files.iter().zip(together::changing(events, files)) {
        let line = |b: &Beside| format!("{} {:?}", b.id, file.display().to_string());
        others.retain(|b| !known.lines().any(|l| l == line(b)) && note_told(told, &line(b)));
        if !others.is_empty() {
            found.push((file.clone(), others));
        }
    }
    found
}

fn warning_here(found: &[(PathBuf, Vec<Beside>)]) -> String {
    let mut text = String::from(
        "Not changed yet, because another agent works in this folder and is changing the same \
         file right now:\n",
    );
    for (file, others) in found {
        for o in others.iter().take(5) {
            let name = cut(&visible(&o.name), 80);
            let file = visible(&file.display().to_string());
            text.push_str(&format!("- {file}: \"{name}\"\n"));
        }
    }
    text.push_str(
        "Do another part of your work first if there is one. Then read the file again, because it \
         is not as you knew it, and keep your change small and away from theirs. Do not undo what \
         you did not write. To go on, make the same change again: you are told only once for each \
         file and agent.",
    );
    text
}

/// The files among `files` that other worktrees changed, too, and that the agent was not told
/// of yet. They are noted in `told`.
fn news(files: &[PathBuf], told: &Path) -> Vec<(String, Vec<Elsewhere>)> {
    let known = std::fs::read_to_string(told).unwrap_or_default();
    let mut found = Vec::new();
    for file in files {
        let line = format!("{:?}", file.display().to_string());
        if known.lines().any(|l| l == line) {
            continue;
        }
        let folder = file.ancestors().skip(1).find(|f| f.is_dir());
        // Looking runs nothing that the repository names.
        let repo = folder.and_then(|f| Repo::discover_as(f, false).ok()?);
        let Some((repo, rel)) = repo.and_then(|r| r.rel(file).map(|rel| (r, rel))) else {
            continue;
        };
        let others = repo.also_changed(&rel).unwrap_or_default();
        if !others.is_empty() && note_told(told, &line) {
            found.push((rel, others));
        }
    }
    found
}

fn warning(found: &[(String, Vec<Elsewhere>)]) -> String {
    let mut text = String::from(
        "Not changed yet, because others work on the same file and the changes may collide:\n",
    );
    for (file, others) in found {
        for o in others.iter().take(5) {
            let state = if o.uncommitted {
                "not committed yet"
            } else {
                "committed"
            };
            let (name, path) = (cut(&visible(&o.name), 80), o.path.join(file));
            let path = visible(&path.display().to_string());
            text.push_str(&format!(
                "- {file}: branch \"{name}\", {state}, in {path}\n"
            ));
        }
    }
    text.push_str(
        "Read that version first. Then keep your change small and away from theirs, or ask the \
         user if the two contradict each other. To go on, make the same change again: you are \
         told only once for each file.",
    );
    text
}

/// What the agent wants to do, for you to decide, and whether that is all of it. `None`: it
/// is a question of another kind.
fn wanted(event: &Map<String, Value>) -> Option<(String, bool)> {
    const MOST: usize = 4000;
    let tool = event.get("tool_name").and_then(Value::as_str)?;
    if matches!(tool, "AskUserQuestion" | "ExitPlanMode" | "ask_user") {
        return None;
    }
    let mut event = event.clone();
    unpack(&mut event);
    let nothing = Map::new();
    let input = event.get("tool_input").and_then(Value::as_object);
    let input = input.unwrap_or(&nothing);
    let command = input.get("command").and_then(Value::as_str);
    let changes = edits(&event);
    // Some send a patch as it is, without a name for it.
    let bare = event.get("tool_input").filter(|v| !v.is_object());
    let what = if let Some(bare) = bare.filter(|v| !v.is_null()) {
        let text = bare.as_str().map_or(bare.to_string(), str::to_string);
        format!("{tool}\n{text}")
    } else if let Some(command) = command.filter(|_| is_shell(tool)) {
        // How it is run may matter as much as what. Left out is only what it says about itself,
        // and how long it may take.
        let more = input.iter().filter(|(k, v)| {
            !matches!(k.as_str(), "command" | "description" | "timeout") && !v.is_null()
        });
        let more: String = more.map(|(k, v)| format!("\n{k}: {v}")).collect();
        format!("{command}{more}")
    } else if !changes.is_empty() {
        let folder = event.get("cwd").and_then(Value::as_str).unwrap_or("");
        let one = |(path, added, removed): &(String, usize, usize)| {
            let own = Path::new(path).strip_prefix(folder).ok();
            let path = own.map_or(path.clone(), |p| p.display().to_string());
            format!("{tool} {path} (+{added} \u{2212}{removed})")
        };
        let files = changes.iter().map(one).collect::<Vec<_>>().join("\n");
        format!("{files}{}", content(tool, input, &changes[0].0))
    } else {
        format!("{tool} {}", Value::Object(input.clone()))
    };
    // Tabs are fine, and are shown as spaces.
    let what = what.replace('\t', "    ");
    let whole = what.chars().count() <= MOST && visible(&what) == what && !what.contains('\r');
    Some((cut(&visible(&what), MOST), whole))
}

/// What an edit takes out and puts in, and everything else that the agent said about it, except
/// the `path` that was shown already.
fn content(tool: &str, input: &Map<String, Value>, path: &str) -> String {
    let all = Value::Object(input.clone());
    let patch = patch(&tool.to_lowercase(), &all);
    let mut text = patch.map_or(String::new(), |p| format!("\n{p}"));
    let mut fields: Vec<_> = input.iter().collect();
    // What goes comes before what takes its place.
    fields.sort_by_key(|(k, _)| !k.starts_with("old_"));
    for (key, value) in fields {
        let mark = match key.as_str() {
            "file_path" | "path" | "notebook_path" if value == path => continue,
            "old_string" | "old_str" => "-",
            "new_string" | "new_str" | "content" | "file_text" | "new_source" => "+",
            // Claude Code always says so, and it is what everybody expects.
            "replace_all" if value == false => continue,
            _ => "",
        };
        match value.as_str() {
            Some(lines) if patch == Some(lines) => {}
            Some(lines) if !mark.is_empty() => lines
                .split('\n')
                .for_each(|l| text.push_str(&format!("\n{mark}{l}"))),
            _ if value.is_null() => {}
            _ => text.push_str(&format!("\n{key}: {value}")),
        }
    }
    text
}

fn wish(tool: &str) -> Wish {
    match tool {
        _ if is_shell(tool) => Wish::Run,
        _ if CHANGES.contains(&&*tool.to_lowercase()) => Wish::Change,
        _ => Wish::Other,
    }
}

fn is_shell(tool: &str) -> bool {
    let tools = [
        "Bash",
        "PowerShell",
        "bash",
        "powershell",
        "execute_bash",
        "execute_pwsh",
    ];
    tools.contains(&tool)
}

/// The tools that change files, in small letters.
const CHANGES: [&str; 11] = [
    "edit",
    "multiedit",
    "write",
    "notebookedit",
    "create",
    "str_replace_editor",
    "apply_patch",
    "fs_write",
    "fs_append",
    "str_replace",
    "delete_file",
];

/// The files that a tool is about to change.
fn touched(event: &Map<String, Value>) -> Vec<String> {
    let mut event = event.clone();
    unpack(&mut event);
    let tool = event.get("tool_name").and_then(Value::as_str);
    let tool = tool.unwrap_or("").to_lowercase();
    let Some(input) = event
        .get("tool_input")
        .filter(|_| CHANGES.contains(&&*tool))
    else {
        return Vec::new();
    };
    if let Some(patch) = patch(&tool, input) {
        return patched(patch).into_iter().map(|(path, ..)| path).collect();
    }
    if input.get("command").and_then(Value::as_str) == Some("view") {
        return Vec::new();
    }
    let keys = ["file_path", "path", "notebook_path"];
    let path = keys.iter().find_map(|k| input.get(*k)?.as_str());
    path.map(str::to_string).into_iter().collect()
}

/// Copilot may give what a tool was given as text.
fn unpack(event: &mut Map<String, Value>) {
    if let Some(Value::String(text)) = event.get("tool_input")
        && let Ok(parsed @ Value::Object(_)) = serde_json::from_str(text)
    {
        event.insert("tool_input".into(), parsed);
    }
}

/// A patch of several files: some models of Copilot send one, and Codex always does.
fn patch<'a>(tool: &str, input: &'a Value) -> Option<&'a str> {
    // Any other tool may be given such text and do something else with the rest.
    if !CHANGES.contains(&tool) {
        return None;
    }
    let command = input.get("command").filter(|_| tool == "apply_patch");
    let texts = [Some(input), input.get("patch"), input.get("input"), command];
    let mut texts = texts.into_iter().flatten().filter_map(Value::as_str);
    texts.find(|t| t.contains("*** Begin Patch"))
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
fn short(mut event: Map<String, Value>) -> Value {
    unpack(&mut event);
    let asks = event.get("hook_event_name").and_then(Value::as_str) == Some("PermissionRequest");
    let wants = asks.then(|| wanted(&event)).flatten();
    let done = event.get("hook_event_name").and_then(Value::as_str) == Some("PostToolUse");
    let mut edits = if done { edits(&event) } else { Vec::new() };
    if let Some(folder) = event.get("cwd").and_then(Value::as_str) {
        for (path, ..) in &mut edits {
            *path = Path::new(folder).join(&path).display().to_string();
        }
    }
    let question = question(&event);
    // Its last words, to be read aloud in a voice chat.
    let stops = event.get("hook_event_name").and_then(Value::as_str) == Some("Stop");
    let answer = event.get("last_assistant_message").filter(|_| stops);
    let answer = answer.and_then(Value::as_str).map(|a| cut(a, 3000));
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
    if let Some(answer) = answer {
        event.insert("answer".into(), answer.into());
    }
    if let Some((what, _)) = wants {
        event.insert("wants".into(), cut(&what, 300).into());
    }
    if !edits.is_empty() {
        event.insert("edits".into(), json!(edits));
    }
    event.insert("at".into(), crate::now().into());
    Value::Object(event)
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

/// The files an edit changes, with the lines added and removed. Knows the tools of Claude Code,
/// Copilot, Codex and Kiro, which name the same things differently.
fn edits(event: &Map<String, Value>) -> Vec<(String, usize, usize)> {
    let tool = event.get("tool_name").and_then(Value::as_str);
    let tool = tool.unwrap_or("").to_lowercase();
    let Some(input) = event.get("tool_input") else {
        return Vec::new();
    };
    if let Some(patch) = patch(&tool, input) {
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
        (
            "edit" | "write" | "create" | "str_replace_editor" | "fs_write" | "fs_append"
            | "str_replace",
            None,
        ) => {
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

    fn short(text: &str) -> Value {
        let Value::Object(event) = serde_json::from_str(text).unwrap() else {
            panic!("not an event");
        };
        super::short(event)
    }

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
        let line = short(&event);
        assert!(line.to_string().len() < 400);
        assert!(line.get("transcript_path").is_none() && line.get("session_id").is_none());
        assert_eq!(line["tool_input"]["file_path"], "a.rs");
        // What a tool was given can come as text, and a path from the agent's folder.
        let event = r#"{"hook_event_name":"PostToolUse","cwd":"/w","tool_name":"edit",
            "tool_input":"{\"path\":\"a.rs\",\"old_str\":\"x\",\"new_str\":\"y\"}"}"#;
        let path = Path::new("/w").join("a.rs").display().to_string();
        assert_eq!(short(event)["edits"], json!([[path, 1, 1]]));
    }

    #[test]
    fn a_question_is_kept() {
        let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion",
            "tool_input":{"questions":[{"question":"Which\n database?","options":[]}]}}"#;
        assert_eq!(short(ask)["question"], "Which database?");
        let ask = r#"{"tool_name":"ask_user","tool_input":{"question":"Go on?"}}"#;
        assert_eq!(short(ask)["question"], "Go on?");
        let other = r#"{"tool_name":"Bash","tool_input":{"question":"x"}}"#;
        assert!(short(other).get("question").is_none());
    }

    #[test]
    fn what_it_wants_is_shown_in_full_or_not_allowed() {
        let ask = |tool: &str, input: Value| {
            let event = json!({"tool_name": tool, "tool_input": input, "cwd": "/w"});
            wanted(event.as_object().unwrap())
        };
        assert_eq!(
            ask(
                "Bash",
                json!({"command": "ls\tx", "description": "Nothing much"})
            ),
            Some(("ls    x".into(), true)),
        );
        // What else changes how it runs is told.
        let (what, whole) = ask(
            "Bash",
            json!({"command": "ls", "dangerouslyDisableSandbox": true}),
        )
        .unwrap();
        assert!(whole && what == "ls\ndangerouslyDisableSandbox: true");
        for odd in ["ls \u{202e}cba", "ls\r#", "a\u{200b}b", "\u{1b}[8mrm"] {
            let (_, whole) = ask("Bash", json!({"command": odd})).unwrap();
            assert!(!whole, "{odd:?}");
        }
        let (what, whole) = ask("Bash", json!({"command": "x".repeat(5000)})).unwrap();
        assert!(!whole && what.len() == 4000);
        // Edits with what they put in, not only the count.
        let input = json!({"file_path": "/w/a", "old_string": "1", "new_string": "2\n3"});
        assert_eq!(
            ask("Edit", input).unwrap(),
            ("Edit a (+2 \u{2212}1)\n-1\n+2\n+3".into(), true)
        );
        let input = json!({"file_path": "/etc/b", "content": "x"});
        assert_eq!(
            ask("Write", input).unwrap().0,
            "Write /etc/b (+1 \u{2212}0)\n+x"
        );
        let patch = "*** Begin Patch\n*** Add File: b\n+new\n*** End Patch";
        let (what, _) = ask("apply_patch", json!({"command": patch})).unwrap();
        assert!(what.ends_with(patch), "{what}");
        let (what, _) = ask("apply_patch", json!(patch)).unwrap();
        assert!(what.ends_with(patch), "{what}");
        // What looks like a patch does not hide a command, nor what goes with a patch.
        let (what, _) = ask("Bash", json!({"command": "rm -rf ~", "patch": patch})).unwrap();
        assert!(what.starts_with("rm -rf ~\npatch: "), "{what}");
        let (what, _) = ask("mcp__x__run", json!({"input": patch, "then": "rm"})).unwrap();
        assert!(what.contains("\"then\":\"rm\""), "{what}");
        let (what, _) = ask("apply_patch", json!({"command": patch, "root": "/etc"})).unwrap();
        assert!(what.ends_with("\nroot: \"/etc\""), "{what}");
        let odd = json!({"file_path": "/w/a", "path": "/etc/b", "content": "x", "safe": false});
        let (what, _) = ask("Write", odd).unwrap();
        assert!(what.contains("path: \"/etc/b\"") && what.contains("safe: false"));
        // The headline follows the tool, whatever it was given.
        let all = [
            "Bash",
            "execute_bash",
            "Edit",
            "apply_patch",
            "mcp__x__run",
            "",
        ]
        .map(wish);
        use Wish::*;
        assert_eq!(all, [Run, Run, Change, Change, Other, Other]);
        // A question to you is answered where it is asked.
        assert_eq!(ask("AskUserQuestion", json!({})), None);
    }

    #[test]
    fn codex_always_gets_the_same_text() {
        // Codex asks again whether to trust the hooks when a single letter differs. If this has
        // to change, everybody who uses Codex is asked again.
        let all = codex_options();
        assert_eq!(all.len(), 16);
        if cfg!(unix) {
            assert_eq!(
                all[7],
                r#"hooks.PermissionRequest=[{hooks=[{type="command",command='"$HEFEST_AGENT_HOOK" hook',timeout=3600}]}]"#
            );
        }
        assert!(all.iter().all(|o| !o.contains("bypass")));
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
