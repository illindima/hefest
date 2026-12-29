//! What an agent may do with Hefest's window: open a file or a search, begin a session, start
//! another agent.
//!
//! The agent's program runs `hefest do --mcp`, which gives it these as tools. One that knows no
//! such tools, and any script, runs `hefest do <what>`. Both write the request into the agent's own
//! folder, where only the window that shows this agent looks, and wait for the answer there.
//! Nothing listens on a port, and an agent reaches no window but its own.
//!
//! What is not here cannot be done: nothing answers what an agent asks to be allowed, types into
//! another one or into a shell, trusts a folder, changes a setting, closes or deletes. A task for a
//! new agent is typed there for the user, who reads and sends it.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hefest_core::model::layout::Arrange;
use hefest_core::model::ticket::{one_line, visible};
use hefest_sys::{files, local};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::hooks;

/// What the server is called: agents know its tools by this, too.
pub const SERVER: &str = "hefest-window";
/// Those that only show something. The others start a program, so the agent's own program asks
/// the user about them as it does about any tool.
pub const HARMLESS: [&str; 7] = [
    "look",
    "open_file",
    "open_changes",
    "search",
    "show_panel",
    "arrange",
    "go_to_session",
];
/// So many sessions in a window, and agents in a session, are enough for an agent to add to.
pub const MOST: usize = 12;

const FOLDER: &str = "do";
/// A window that is there takes a request well before.
const TAKEN: Duration = Duration::from_secs(5);
/// Making a worktree of a large repository takes a while. Agents' programs wait a minute.
const DONE: Duration = Duration::from_secs(50);
const EACH: Duration = Duration::from_millis(40);

const TASK: usize = 20_000;
const SHORT: usize = 1_000;
const NAME: usize = 80;

/// The parts of the side panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Panel {
    Files,
    Changes,
    Worktrees,
    Agents,
    Tasks,
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    Columns,
    Rows,
    Grid,
    Main,
}

impl From<How> for Arrange {
    fn from(how: How) -> Self {
        match how {
            How::Columns => Arrange::Columns,
            How::Rows => Arrange::Rows,
            How::Grid => Arrange::Grid,
            How::Main => Arrange::Main,
        }
    }
}

/// Something to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Request {
    /// Says what is open.
    Look,
    OpenFile {
        path: String,
        /// Counted from 1.
        line: Option<usize>,
    },
    /// Of a file, or a list of all of them.
    OpenChanges {
        path: Option<String>,
    },
    Search {
        text: String,
        /// Only in files that fit, such as `*.ts`.
        #[serde(default)]
        files: String,
        #[serde(default)]
        regex: bool,
        #[serde(default)]
        words: bool,
    },
    NewSession {
        name: String,
        task: Option<String>,
        /// The agent's program. Without one, the same as the one that asks.
        agent: Option<String>,
    },
    NewAgent {
        task: Option<String>,
        agent: Option<String>,
    },
    OpenTerminal,
    ShowPanel {
        panel: Panel,
    },
    Arrange {
        how: How,
    },
    GoToSession {
        name: String,
    },
}

/// The tools, as agents are told of them.
pub fn tools() -> Value {
    let text = |about: &str| json!({"type": "string", "description": about});
    let agent = || {
        text(
            "Its program: claude, copilot, codex, kiro or one the user has set up. Default: the same as you",
        )
    };
    let task = || {
        text(
            "What it is to do, with all it has to know: it has not read this conversation. It is typed into its prompt; the user reads it and presses return",
        )
    };
    let tool = |name: &str, about: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": about,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            }
        })
    };
    json!([
        tool(
            "look",
            "What is open in Hefest now: folders, sessions, tabs, and the agents with what each is doing.",
            json!({}),
            &[]
        ),
        tool(
            "open_file",
            "Show the user a file in Hefest's editor, at a line if you like. Use it when they ask to see or open something.",
            json!({
                "path": text("Relative to your folder, or absolute. It has to be in a folder that is open"),
                "line": {"type": "integer", "minimum": 1}
            }),
            &["path"],
        ),
        tool(
            "open_changes",
            "Show the user what has changed since the last commit: one file side by side, or the list of all changed files.",
            json!({"path": text("The file; leave it out for the list")}),
            &[],
        ),
        tool(
            "search",
            "Open a search over all open folders with its results, for the user to look through. It does not return the results to you.",
            json!({
                "text": text("What to search for"),
                "files": text("Only in files that fit, such as *.ts"),
                "regex": {"type": "boolean"},
                "words": {"type": "boolean", "description": "Whole words only"}
            }),
            &["text"],
        ),
        tool(
            "new_session",
            "Begin a piece of work beside this one: a new branch in a worktree of its own, with an agent in it. The user stays where they are.",
            json!({
                "name": text("What it is for, in a few words. The branch is named after it"),
                "task": task(),
                "agent": agent()
            }),
            &["name"],
        ),
        tool(
            "new_agent",
            "Start another agent beside you, in the same folder.",
            json!({"task": task(), "agent": agent()}),
            &[],
        ),
        tool(
            "open_terminal",
            "Open a terminal for the user. You cannot type into it.",
            json!({}),
            &[]
        ),
        tool(
            "show_panel",
            "Show a part of Hefest's side panel.",
            json!({"panel": {"type": "string", "enum": ["files", "changes", "worktrees", "agents", "tasks", "notes"]}}),
            &["panel"],
        ),
        tool(
            "arrange",
            "Put the open panes in order: side by side, one above the other, in a grid, or a large one with the others beside it.",
            json!({"how": {"type": "string", "enum": ["columns", "rows", "grid", "main"]}}),
            &["how"],
        ),
        tool(
            "go_to_session",
            "Go to another session in Hefest's window.",
            json!({"name": text("Its name, as look says it")}),
            &["name"],
        ),
    ])
}

const ABOUT: &str = "Controls the window of Hefest, the app you run in and the user is looking at. Use it when the user asks to see, open, find or arrange something, or to begin work beside this. Do not use it for what you can do yourself, such as reading files or searching for your own work.";

impl Request {
    /// Of a tool with its arguments. What is wrong is said so that the agent can do it better.
    pub fn of(name: &str, args: &Value) -> Result<Self, String> {
        let mut all = match args {
            Value::Null => Map::new(),
            Value::Object(all) => all.clone(),
            _ => return Err("The arguments have to be an object".into()),
        };
        let known = tools();
        let known = known.as_array().into_iter().flatten();
        let Some(tool) = known.into_iter().find(|t| t["name"] == name) else {
            return Err(format!("There is no {name:?}. There are: {}", names()));
        };
        let has = &tool["inputSchema"]["properties"];
        if let Some(odd) = all.keys().find(|k| has.get(k).is_none()) {
            return Err(format!("{name} does not take {odd:?}"));
        }
        all.insert("do".into(), name.into());
        let request: Self =
            serde_json::from_value(Value::Object(all)).map_err(|e| format!("{name}: {e}"))?;
        request.checked()
    }

    /// Without what nobody would see, and with nothing missing.
    fn checked(mut self) -> Result<Self, String> {
        let fits = |what: &str, text: &str, most: usize| match text.chars().count() {
            0 => Err(format!("The {what} is empty")),
            n if n > most => Err(format!("The {what} is longer than {most} characters")),
            _ => Ok(()),
        };
        let line = |what: &str, text: &mut String, most: usize| {
            *text = one_line(text);
            fits(what, text, most)
        };
        match &mut self {
            Self::Look | Self::OpenTerminal | Self::ShowPanel { .. } | Self::Arrange { .. } => {}
            Self::OpenFile { path, .. } => fits("path", path, SHORT)?,
            Self::OpenChanges { path } => {
                if let Some(path) = path {
                    fits("path", path, SHORT)?;
                }
            }
            Self::Search { text, files, .. } => {
                *text = visible(text);
                fits("text", text, SHORT)?;
                *files = one_line(files);
                if !files.is_empty() {
                    fits("pattern for files", files, SHORT)?;
                }
            }
            Self::GoToSession { name } => line("name", name, SHORT)?,
            Self::NewSession { name, task, agent } => {
                line("name", name, NAME)?;
                Self::ask(task, agent)?;
            }
            Self::NewAgent { task, agent } => Self::ask(task, agent)?,
        }
        Ok(self)
    }

    fn ask(task: &mut Option<String>, agent: &mut Option<String>) -> Result<(), String> {
        *task = task.take().map(|t| visible(t.trim()));
        task.take_if(|t| t.is_empty());
        if task.as_ref().is_some_and(|t| t.chars().count() > TASK) {
            return Err(format!("The task is longer than {TASK} characters"));
        }
        *agent = agent.take().map(|a| one_line(&a));
        agent.take_if(|a| a.is_empty());
        Ok(())
    }
}

fn names() -> String {
    let all = tools();
    let all = all.as_array().into_iter().flatten();
    let all: Vec<&str> = all.filter_map(|t| t["name"].as_str()).collect();
    all.join(", ")
}

/// The program a new agent runs: the one that was named, if there is such a one.
pub fn program(
    named: Option<&str>,
    asks: &str,
    all: impl Iterator<Item = String>,
) -> Result<String, String> {
    let named = named.unwrap_or(asks);
    let all: Vec<String> = all.collect();
    match all.iter().any(|a| a == named) {
        true => Ok(named.to_string()),
        false => Err(format!(
            "There is no agent {named:?}. There are: {}",
            all.join(", ")
        )),
    }
}

/// The file an agent means, if it is in one of the open folders. `own`: where the agent works.
pub fn file_in(path: &str, own: &Path, folders: &[PathBuf]) -> Result<PathBuf, String> {
    // On Windows, only looking at such a one signs in to the computer it names. Either slash will
    // do there, also one of each.
    let slashes = path.replace('\\', "/");
    let elsewhere = slashes.starts_with("//") || slashes.starts_with("/??/");
    if elsewhere || path.contains('\0') {
        return Err("Only files in the open folders can be shown".into());
    }
    let real = |p: &Path| dunce::canonicalize(p);
    let there = real(&own.join(path)).map_err(|e| format!("{path}: {e}"))?;
    let mut open = folders.iter().map(PathBuf::as_path).chain([own]);
    if !open.any(|f| real(f).is_ok_and(|f| there.starts_with(f))) {
        return Err(format!(
            "{path} is in none of the open folders. The user can open its folder"
        ));
    }
    match there.is_file() {
        true => Ok(there),
        false => Err(format!("{path} is not a file")),
    }
}

// ---- in the agent's process ------------------------------------------------------------

/// Asks the window that shows the agent which reports to `events`, and waits for its answer.
pub fn ask(events: &Path, request: &Request) -> Result<String, String> {
    ask_for(events, request, TAKEN, DONE)
}

fn ask_for(
    events: &Path,
    request: &Request,
    taken: Duration,
    done: Duration,
) -> Result<String, String> {
    let dir = events.parent().ok_or("Hefest is not there")?.join(FOLDER);
    let cannot = |e: io::Error| format!("Hefest cannot be asked: {e}");
    files::private_dir(&dir).map_err(cannot)?;
    let id = local::random(12).map_err(cannot)?;
    let [question, answer] = ["json", "answer"].map(|kind| dir.join(format!("{id}.{kind}")));
    let text = serde_json::to_vec(request).map_err(|e| e.to_string())?;
    files::write_whole(&question, &text).map_err(cannot)?;
    let start = Instant::now();
    loop {
        if let Ok(text) = files::read(&answer, 1 << 20) {
            let _ = std::fs::remove_file(&answer);
            let said: Result<Result<String, String>, _> = serde_json::from_slice(&text);
            return said.map_err(|e| format!("Hefest's answer cannot be read: {e}"))?;
        }
        if start.elapsed() > taken && std::fs::remove_file(&question).is_ok() {
            return Err(
                "No window of Hefest shows this agent now, so nothing was done".to_string(),
            );
        }
        if start.elapsed() > done {
            return Err("Hefest is still at it. Use look to see what came of it".into());
        }
        std::thread::sleep(EACH);
    }
}

/// Where this process's agent reports to.
fn here() -> Result<PathBuf, String> {
    let events = std::env::var_os(hooks::EVENTS).filter(|e| !e.is_empty());
    let events = events.map(PathBuf::from);
    events.ok_or_else(|| "This works for agents that Hefest has started".into())
}

/// `hefest do …`, for the app as for the terminal version, with the words after it. Returns the exit
/// code.
pub fn main(words: &[String]) -> i32 {
    if words == ["--mcp"] {
        // stdout carries the protocol: nothing else may be printed.
        let served = serve(io::stdin().lock(), io::stdout().lock());
        return i32::from(served.is_err());
    }
    match command(words) {
        Ok(said) => i32::from(writeln!(io::stdout(), "{}", said.trim_end()).is_err()),
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `hefest do --mcp`: the tools, until the agent ends.
fn serve(input: impl io::BufRead, output: impl io::Write) -> io::Result<()> {
    let tools = tools();
    let about = hefest_brain::mcp::About {
        name: SERVER,
        instructions: ABOUT,
        tools: &tools,
    };
    hefest_brain::mcp::serve(about, input, output, |name, args| {
        ask(&here()?, &Request::of(name, args)?)
    })
}

/// `hefest do <what> [name=value …]`: the same as a command.
fn command(words: &[String]) -> Result<String, String> {
    match words.split_first() {
        None => Ok(help()),
        Some((what, _)) if matches!(what.as_str(), "help" | "-h" | "--help") => Ok(help()),
        Some((what, rest)) => ask(&here()?, &spoken(what, rest)?),
    }
}

/// A request in words. The first value needs no name: `open_file src/main.rs line=3`.
fn spoken(what: &str, words: &[String]) -> Result<Request, String> {
    let what = what.replace('-', "_");
    let known = tools();
    let known = known.as_array().into_iter().flatten();
    let Some(tool) = known.into_iter().find(|t| t["name"] == *what) else {
        return Err(format!("There is no {what:?}. There are: {}", names()));
    };
    let has = tool["inputSchema"]["properties"].as_object();
    let first = tool["inputSchema"]["required"][0].as_str();
    // What there is one of only is what is meant.
    let only = has.filter(|h| h.len() == 1).and_then(|h| h.keys().next());
    let first = first.or(only.map(String::as_str));
    let mut args = Map::new();
    for (i, word) in words.iter().enumerate() {
        let named = word.split_once('=');
        let named = named.filter(|(k, _)| has.is_some_and(|h| h.contains_key(*k)));
        let (key, value) = match (named, first) {
            (Some((key, value)), _) => (key, value),
            (None, Some(first)) if i == 0 => (first, word.as_str()),
            _ => return Err(format!("What is {word:?}? Values are given as name=value")),
        };
        let kind = has.and_then(|h| h[key]["type"].as_str());
        let value = match kind {
            Some("integer" | "boolean") => {
                serde_json::from_str(value).map_err(|_| format!("{key} cannot be {value:?}"))?
            }
            _ => Value::from(value),
        };
        args.insert(key.into(), value);
    }
    Request::of(&what, &Value::Object(args))
}

fn help() -> String {
    let mut all = String::from(
        "hefest do WHAT [NAME=VALUE …]: controls the window of Hefest this agent runs in.\n",
    );
    for tool in tools().as_array().into_iter().flatten() {
        let word = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let (name, about) = (word(&tool["name"]), word(&tool["description"]));
        let must = tool["inputSchema"]["required"].as_array();
        let must: Vec<&str> = must
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let has = tool["inputSchema"]["properties"].as_object();
        let args = has.into_iter().flatten().map(|(k, v)| {
            let of = v["enum"].as_array().map(|all| {
                let all: Vec<&str> = all.iter().filter_map(Value::as_str).collect();
                all.join("|")
            });
            let arg = format!("{k}={}", of.unwrap_or("…".into()));
            match must.contains(&k.as_str()) {
                true => arg,
                false => format!("[{arg}]"),
            }
        });
        let mut args: Vec<String> = args.collect();
        // What it must have goes first.
        args.sort_by_key(|a| (a.starts_with('['), a.clone()));
        all.push_str(&format!("\n  {name} {}\n      {about}\n", args.join(" ")));
    }
    all
}

// ---- in the window ---------------------------------------------------------------------

/// A request that this window has taken, and no other will. Dropped without a word, it says that
/// it did not work.
#[derive(Debug)]
pub struct Taken {
    pub request: Request,
    to: Option<PathBuf>,
}

impl Taken {
    pub fn answer(mut self, said: Result<String, String>) {
        self.tell(&said);
    }

    fn tell(&mut self, said: &Result<String, String>) {
        let Some(to) = self.to.take() else { return };
        let text = serde_json::to_vec(said).unwrap_or_default();
        if let Err(e) = files::write_whole(&to, &text) {
            tracing::warn!("agents: cannot answer a request: {e}");
        }
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        self.tell(&Err(
            "It did not work. Hefest has told the user why in its window".into(),
        ));
    }
}

/// What the agent that reports to `events` wants done, the oldest first.
pub fn take(events: &Path) -> Vec<Taken> {
    let Some(dir) = events.parent().map(|d| d.join(FOLDER)) else {
        return Vec::new();
    };
    let Ok(all) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in all.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        let since = entry.metadata().and_then(|m| m.modified()).ok();
        let text = files::read(&entry.path(), 1 << 20);
        // Whoever removes it does it: another window may show this agent, too.
        if std::fs::remove_file(entry.path()).is_err() {
            continue;
        }
        // Nobody waits for it any more.
        let old = since.and_then(|t| t.elapsed().ok());
        if old.is_some_and(|t| t > TAKEN * 2) {
            continue;
        }
        let to = Some(dir.join(format!("{id}.answer")));
        let request = text.map_err(|e| e.to_string());
        let request = request.and_then(|t| {
            serde_json::from_slice::<Request>(&t)
                .map_err(|e| e.to_string())?
                .checked()
        });
        match request {
            Ok(request) => found.push((since, Taken { request, to })),
            Err(e) => {
                let mut none = Taken {
                    request: Request::Look,
                    to,
                };
                none.tell(&Err(e));
            }
        }
    }
    found.sort_by_key(|(since, _)| *since);
    found.into_iter().map(|(_, t)| t).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn events(dir: &Path) -> PathBuf {
        dir.join("events.jsonl")
    }

    #[test]
    fn what_is_asked_is_checked_first() {
        let of = |name: &str, args: Value| Request::of(name, &args);
        assert_eq!(of("look", Value::Null), Ok(Request::Look));
        let task = "Fix it\nand test it \u{200b}\u{1b}[2J";
        assert_eq!(
            of(
                "new_session",
                json!({"name": " Guest\norders ", "task": task})
            ),
            Ok(Request::NewSession {
                name: "Guest orders".into(),
                task: Some("Fix it\nand test it [2J".into()),
                agent: None,
            })
        );
        let wrong = [
            ("trust", json!({})),
            ("open_file", json!({})),
            ("open_file", json!({"path": ""})),
            ("open_file", json!({"path": "a", "line": -1})),
            ("open_file", json!({"path": "a", "run": true})),
            ("show_panel", json!({"panel": "settings"})),
            ("new_session", json!({"name": "x".repeat(200)})),
            ("new_agent", json!({"task": "x".repeat(TASK + 1)})),
            ("look", json!(["a"])),
        ];
        for (name, args) in wrong {
            assert!(of(name, args.clone()).is_err(), "{name} {args}");
        }
    }

    #[test]
    fn every_tool_can_be_asked_for_and_the_harmless_ones_are_there() {
        let tools = tools();
        let tools = tools.as_array().unwrap();
        for tool in tools {
            let mut args = Map::new();
            for must in tool["inputSchema"]["required"].as_array().unwrap() {
                let of = &tool["inputSchema"]["properties"][must.as_str().unwrap()];
                let value = of["enum"].get(0).cloned().unwrap_or("a".into());
                args.insert(must.as_str().unwrap().into(), value);
            }
            Request::of(tool["name"].as_str().unwrap(), &Value::Object(args)).unwrap();
        }
        let there = |n: &str| tools.iter().any(|t| t["name"] == n);
        assert!(HARMLESS.iter().all(|n| there(n)));
        assert!(!HARMLESS.iter().any(|n| n.starts_with("new_")));
    }

    #[test]
    fn it_can_be_said_in_words() {
        let say = |what: &str, words: &[&str]| {
            let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
            spoken(what, &words)
        };
        assert_eq!(
            say("open-file", &["src/a=b.rs", "line=3"]),
            Ok(Request::OpenFile {
                path: "src/a=b.rs".into(),
                line: Some(3)
            })
        );
        let changes = Request::OpenChanges {
            path: Some("a.rs".into()),
        };
        assert_eq!(say("open_changes", &["a.rs"]), Ok(changes));
        assert!(say("open_file", &["a", "b"]).is_err());
        assert!(say("open_file", &["a", "line=x"]).is_err());
        assert!(say("quit", &[]).is_err());
        assert!(help().contains("new_session name=… [agent=…] [task=…]"));
    }

    #[test]
    fn a_window_takes_a_request_once_and_answers() {
        let dir = tempfile::tempdir().unwrap();
        let events = events(dir.path());
        let long = Duration::from_secs(20);
        let asks = |request: Request| {
            let events = events.clone();
            std::thread::spawn(move || ask_for(&events, &request, long, long))
        };
        let taken = || loop {
            if let Some(one) = take(&events).pop() {
                return one;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let asked = asks(Request::OpenTerminal);
        let one = taken();
        assert_eq!(one.request, Request::OpenTerminal);
        assert!(take(&events).is_empty());
        one.answer(Ok("Opened".into()));
        assert_eq!(asked.join().unwrap(), Ok("Opened".into()));
        // One that comes to nothing says so.
        let asked = asks(Request::Look);
        drop(taken());
        assert!(asked.join().unwrap().is_err());
        let left = std::fs::read_dir(dir.path().join(FOLDER)).unwrap().count();
        assert_eq!(left, 0);
    }

    #[test]
    fn without_a_window_nothing_is_left_to_be_done_later() {
        let dir = tempfile::tempdir().unwrap();
        let events = events(dir.path());
        let soon = Duration::from_millis(50);
        let said = ask_for(&events, &Request::OpenTerminal, soon, soon * 4);
        assert!(said.unwrap_err().contains("nothing was done"));
        assert!(take(&events).is_empty());
        // Written by hand, it is checked all the same.
        let odd = dir.path().join(FOLDER).join("abc.json");
        std::fs::write(&odd, r#"{"do":"go_to_session","name":""}"#).unwrap();
        assert!(take(&events).is_empty());
        assert!(odd.with_extension("answer").exists());
    }

    #[test]
    fn only_files_in_open_folders_are_shown() {
        let dir = tempfile::tempdir().unwrap();
        let at = |rel: &str| dir.path().join(rel);
        for folder in ["web/src", "api", "other"] {
            std::fs::create_dir_all(at(folder)).unwrap();
        }
        for file in ["web/src/a.ts", "api/b.rs", "other/key"] {
            std::fs::write(at(file), "").unwrap();
        }
        let open = [at("web"), at("api")];
        let shown = |path: &str| file_in(path, &at("web"), &open);
        assert!(shown("src/a.ts").unwrap().ends_with("web/src/a.ts"));
        assert!(shown("../api/b.rs").is_ok());
        assert!(shown(at("api/b.rs").to_str().unwrap()).is_ok());
        for no in ["../other/key", "src", "none", "\\\\host\\a", "//host/a"] {
            assert!(shown(no).is_err(), "{no}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(at("other/key"), at("web/link")).unwrap();
            assert!(shown("link").is_err());
        }
        // Another computer, however it is written: refused before anything looks at it.
        for far in [
            r"\\host\a",
            "//host/a",
            r"/\host\a",
            r"\/host/a",
            r"\\?\UNC\host\a",
            r"\\.\pipe\a",
            r"\??\UNC\host\a",
        ] {
            let said = shown(far).unwrap_err();
            assert!(said.starts_with("Only files"), "{far}: {said}");
        }
    }

    #[test]
    fn agents_are_given_the_tools() {
        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"quit"}}"#,
        ];
        let mut out = Vec::new();
        serve(input.join("\n").as_bytes(), &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        let all: Vec<Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(all[0]["result"]["serverInfo"]["name"], SERVER);
        assert_eq!(all[1]["result"]["tools"].as_array().unwrap().len(), 10);
        assert_eq!(all[2]["result"]["isError"], true);
    }
}
