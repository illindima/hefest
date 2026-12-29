//! One running language server: a writer thread sends what the client queues, a reader
//! thread answers the server's requests and turns its notifications into [`Event`]s.
//!
//! Notifications about documents wait until the server has answered `initialize`
//! (then `initialized` goes first), so callers can open files right away.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use hefest_core::model::assist::Part;
use hefest_core::model::diagnostic::Severity;
use hefest_sys::process::ProcessTree;
use serde_json::{Value, json};

use crate::position::{Encoding, Pos};
use crate::servers::{Fix, Launch};
use crate::sources;
use crate::suggest::{self, RawSuggestion};
use crate::transport::{read_line, read_message, write_message};
use crate::uri;

/// A problem as the server reported it, positions in the server's encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawDiagnostic {
    pub start: Pos,
    pub end: Pos,
    pub severity: Severity,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
}

/// A replacement in a file, positions in the server's encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEdit {
    pub start: Pos,
    pub end: Pos,
    pub text: String,
}

/// What a server says to a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Edits(Encoding, Vec<RawEdit>),
    Places(Encoding, Vec<(PathBuf, Pos)>),
    /// What could be typed, and whether typing on needs a new list.
    Suggestions(Encoding, bool, Vec<RawSuggestion>),
    /// A suggestion again, with all there is to say about it (`suggest::more_of`).
    More(Encoding, Value),
    /// What the thing at a place is.
    Hover(Vec<Part>),
    /// It could not, or stopped: why.
    Failed(String),
}

/// What a server reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The answer to the request made with this token.
    Answered { token: u64, answer: Answer },
    /// The problems in one file (all of them: an empty list clears it).
    Diagnostics {
        path: PathBuf,
        version: Option<i64>,
        encoding: Encoding,
        items: Vec<RawDiagnostic>,
    },
    /// The server stopped (or never started): why.
    Exited(String),
}

/// Called on the reader thread for every event.
pub type OnEvent = Box<dyn Fn(Event) + Send>;

/// A request the server has not answered yet.
#[derive(Debug)]
enum Asked {
    Edits(u64),
    Places(u64),
    Suggestions(u64),
    More(u64),
    Hover(u64),
    /// The text of a place that is in no file (`sources.rs`).
    Source(u64, sources::Virtual),
    /// The problems of the document with this URI.
    Problems(String),
}

impl Asked {
    /// Who waits for the answer.
    fn token(&self) -> Option<u64> {
        match self {
            Asked::Edits(t)
            | Asked::Places(t)
            | Asked::Suggestions(t)
            | Asked::More(t)
            | Asked::Hover(t)
            | Asked::Source(t, _) => Some(*t),
            Asked::Problems(_) => None,
        }
    }
}

/// What the server said it can do.
#[derive(Debug, Default, Clone)]
struct Can {
    format: bool,
    define: bool,
    hover: bool,
    complete: bool,
    /// Signs after which it has something to suggest.
    triggers: String,
    /// It says more about a suggestion when asked.
    tells: bool,
    /// Problems have to be asked for.
    pull: bool,
}

#[derive(Debug, Default)]
struct Shared {
    can: Can,
    asked: HashMap<i64, Asked>,
    last_id: i64,
    /// Open documents, by URI. When problems are asked for: whether that is under way, and
    /// whether the texts changed since.
    docs: BTreeMap<String, (bool, bool)>,
    ready: bool,
    /// Document notifications sent before `initialize` was answered.
    queue: Vec<Value>,
    encoding: Encoding,
    /// The URIs this client sent, by URI: diagnostics name files by the same URI.
    paths: HashMap<String, PathBuf>,
    /// Where texts that are in no file are kept, and which ones are there, by URI.
    sources: Option<PathBuf>,
    virtuals: HashMap<PathBuf, String>,
    /// The server's last line on stderr (why it stopped, often), and whether stderr is
    /// still being read.
    last_stderr: Option<String>,
    stderr_open: bool,
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
pub struct Client {
    tx: Sender<Value>,
    shared: Arc<Mutex<Shared>>,
    process: Option<(Child, ProcessTree)>,
}

const INITIALIZE_ID: i64 = 1;

impl Shared {
    /// Sends now, or after initialization.
    fn send(&mut self, tx: &Sender<Value>, msg: Value) {
        if self.ready {
            let _ = tx.send(msg);
        } else {
            self.queue.push(msg);
        }
    }

    fn ask(&mut self, tx: &Sender<Value>, method: &str, params: Value, asked: Asked) {
        self.last_id = self.last_id.max(INITIALIZE_ID) + 1;
        let id = self.last_id;
        self.asked.insert(id, asked);
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send(tx, msg);
    }

    /// Asks for the problems of every open document: a change in one shows in others. One
    /// question per document at a time.
    fn pull(&mut self, tx: &Sender<Value>) {
        if !self.ready || !self.can.pull {
            return;
        }
        let mut now = Vec::new();
        for (uri, (busy, again)) in &mut self.docs {
            if *busy {
                *again = true;
            } else {
                *busy = true;
                now.push(uri.clone());
            }
        }
        for uri in now {
            self.pull_one(tx, uri);
        }
    }

    fn pull_one(&mut self, tx: &Sender<Value>, uri: String) {
        let params = json!({"textDocument": {"uri": uri}});
        self.ask(tx, "textDocument/diagnostic", params, Asked::Problems(uri));
    }
}

impl Client {
    /// Starts a server in `root` and initializes it for that workspace.
    pub fn spawn(server: &Launch, root: &Path, on_event: OnEvent) -> io::Result<Client> {
        let mut cmd = hefest_sys::process::background_command(&server.program);
        cmd.args(&server.args)
            .current_dir(match server.program.parent() {
                Some(own) if !server.inside => own,
                _ => root,
            })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, tree) = ProcessTree::spawn(&mut cmd)?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(io::Error::other("no pipes to the server"));
        };
        // Known before anybody can notice its end: one that stops at once has a reason, too.
        let shared = Shared {
            stderr_open: true,
            ..Shared::default()
        };
        let mut client = Client::talk(stdout, stdin, shared, server, root, on_event);
        client.process = Some((child, tree));
        // Servers log to stderr: it is drained (a full pipe would stall the server) and
        // its last line kept, to say why a server stopped.
        let shared = client.shared.clone();
        std::thread::Builder::new()
            .name("lsp-stderr".into())
            .spawn(move || {
                let mut stderr = BufReader::new(stderr);
                while let Ok(Some(line)) = read_line(&mut stderr) {
                    let line = line.trim();
                    if !line.is_empty() {
                        lock(&shared).last_stderr = Some(line.chars().take(200).collect());
                    }
                }
                lock(&shared).stderr_open = false;
            })
            .map_err(|e| tracing::warn!("lsp stderr thread: {e}"))
            .ok();
        Ok(client)
    }

    /// Talks to a server over `reader` / `writer` (a process's pipes, or a fake in tests).
    pub fn connect(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        server: &Launch,
        root: &Path,
        on_event: OnEvent,
    ) -> Client {
        Client::talk(reader, writer, Shared::default(), server, root, on_event)
    }

    fn talk(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        shared: Shared,
        server: &Launch,
        root: &Path,
        on_event: OnEvent,
    ) -> Client {
        let (tx, rx) = mpsc::channel::<Value>();
        let shared = Arc::new(Mutex::new(shared));
        let root_uri = uri::from_path(root);
        let name = root.file_name().map_or_else(
            || "workspace".to_string(),
            |n| n.to_string_lossy().to_string(),
        );
        let mut start = json!({
            "jsonrpc": "2.0",
            "id": INITIALIZE_ID,
            "method": "initialize",
            "params": {
                "processId": std::process::id(),
                "clientInfo": {"name": "hefest", "version": env!("CARGO_PKG_VERSION")},
                "rootUri": root_uri,
                "rootPath": root.to_string_lossy(),
                "workspaceFolders": [{"uri": root_uri, "name": name}],
                "capabilities": {
                    "general": {"positionEncodings": ["utf-8", "utf-16"]},
                    "textDocument": {
                        "synchronization": {"didSave": true, "dynamicRegistration": false},
                        "definition": {"linkSupport": true},
                        "hover": {"contentFormat": ["markdown", "plaintext"]},
                        "completion": {
                            "contextSupport": true,
                            "completionItem": {
                                "snippetSupport": false,
                                "documentationFormat": ["markdown", "plaintext"],
                                "deprecatedSupport": true,
                                "preselectSupport": true,
                                "labelDetailsSupport": true,
                                "tagSupport": {"valueSet": [1]},
                                "resolveSupport": {"properties": [
                                    "documentation", "detail", "additionalTextEdits"
                                ]}
                            }
                        },
                        "formatting": {"dynamicRegistration": false},
                        "codeAction": {"codeActionLiteralSupport": {
                            "codeActionKind": {"valueSet": ["source.fixAll"]}
                        }},
                        "publishDiagnostics": {"relatedInformation": false, "versionSupport": true}
                    },
                    "workspace": {
                        "configuration": true, "workspaceFolders": true,
                        "diagnostics": {"refreshSupport": true}
                    },
                    "window": {"workDoneProgress": false},
                    "experimental": {"csharp": {"metadataUris": true}}
                }
            }
        });
        if server.ask {
            start["params"]["capabilities"]["textDocument"]["diagnostic"] = json!({});
        }
        let _ = tx.send(start);

        std::thread::Builder::new()
            .name("lsp-writer".into())
            .spawn(move || {
                let mut writer = writer;
                while let Ok(msg) = rx.recv() {
                    if write_message(&mut writer, &msg).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| tracing::warn!("lsp writer thread: {e}"))
            .ok();

        let reader_tx = tx.clone();
        let reader_shared = shared.clone();
        let about = About {
            folders: json!([{"uri": root_uri, "name": name}]),
            settings: server.settings.clone(),
        };
        std::thread::Builder::new()
            .name("lsp-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                let why = loop {
                    match read_message(&mut reader) {
                        Ok(Some(msg)) => {
                            if let Some(why) =
                                handle(&msg, &reader_tx, &reader_shared, &about, &on_event)
                            {
                                break why;
                            }
                        }
                        Ok(None) => break stopped(&reader_shared, None),
                        Err(e) => break stopped(&reader_shared, Some(e.to_string())),
                    }
                };
                let asked = std::mem::take(&mut lock(&reader_shared).asked);
                for a in asked.into_values() {
                    if let Some(token) = a.token() {
                        let answer = Answer::Failed(why.clone());
                        on_event(Event::Answered { token, answer });
                    }
                }
                on_event(Event::Exited(why));
            })
            .map_err(|e| tracing::warn!("lsp reader thread: {e}"))
            .ok();

        Client {
            tx,
            shared,
            process: None,
        }
    }

    /// The column encoding agreed with the server (UTF-16 until it answers).
    pub fn encoding(&self) -> Encoding {
        lock(&self.shared).encoding
    }

    /// Sends now, or after initialization.
    fn notify(&self, method: &str, params: Value) {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
        lock(&self.shared).send(&self.tx, msg);
    }

    fn ask(&self, method: &str, params: Value, asked: Asked) {
        lock(&self.shared).ask(&self.tx, method, params, asked);
    }

    /// Whether the server formats files. `false` until it has started.
    pub fn can_format(&self) -> bool {
        lock(&self.shared).can.format
    }

    /// Whether the server has started, and said what it can do.
    pub fn is_ready(&self) -> bool {
        lock(&self.shared).ready
    }

    /// Whether the server finds definitions. `false` until it has started.
    pub fn can_define(&self) -> bool {
        lock(&self.shared).can.define
    }

    /// Whether the server says what a name is. `false` until it has started.
    pub fn can_hover(&self) -> bool {
        lock(&self.shared).can.hover
    }

    /// Whether the server suggests what to type. `false` until it has started.
    pub fn can_complete(&self) -> bool {
        lock(&self.shared).can.complete
    }

    /// The signs after which it has something to suggest.
    pub fn triggers(&self) -> String {
        lock(&self.shared).can.triggers.clone()
    }

    /// Whether it says more about a suggestion when asked (`tell`).
    pub fn can_tell(&self) -> bool {
        lock(&self.shared).can.tells
    }

    /// Where to keep the source a server has of things that are in no file, such as .NET's own
    /// classes. Without it, such definitions are not found.
    pub fn keep_sources(&self, dir: PathBuf) {
        lock(&self.shared).sources = Some(dir);
    }

    /// The server's name for a file.
    fn uri_of(&self, path: &Path) -> String {
        let known = lock(&self.shared).virtuals.get(path).cloned();
        known.unwrap_or_else(|| uri::from_path(path))
    }

    /// Asks for the edits that format an open file. The answer comes with `token`.
    pub fn format(&self, token: u64, path: &Path, tab_size: usize, spaces: bool) {
        let params = json!({
            "textDocument": {"uri": uri::from_path(path)},
            "options": {"tabSize": tab_size, "insertSpaces": spaces}
        });
        self.ask("textDocument/formatting", params, Asked::Edits(token));
    }

    /// Asks for a linter's fixes in an open file of so many lines.
    pub fn fix(&self, token: u64, path: &Path, how: &Fix, lines: usize) {
        let mut params = json!({"textDocument": {"uri": uri::from_path(path)}});
        let method = match how {
            Fix::Method(name) => name,
            Fix::Action(kind) => {
                params["range"] = json!({
                    "start": {"line": 0, "character": 0},
                    "end": {"line": lines, "character": 0}
                });
                params["context"] = json!({"diagnostics": [], "only": [kind]});
                "textDocument/codeAction"
            }
        };
        self.ask(method, params, Asked::Edits(token));
    }

    /// Asks where the name at a place in an open file is defined.
    pub fn define(&self, token: u64, path: &Path, at: Pos) {
        let params = json!({
            "textDocument": {"uri": self.uri_of(path)},
            "position": {"line": at.line, "character": at.character}
        });
        self.ask("textDocument/definition", params, Asked::Places(token));
    }

    /// Asks what could be typed at a place in an open file, `after` one of the server's signs
    /// or in the middle of a word.
    pub fn complete(&self, token: u64, path: &Path, at: Pos, after: Option<char>) {
        let context = match after {
            Some(sign) => json!({"triggerKind": 2, "triggerCharacter": sign.to_string()}),
            None => json!({"triggerKind": 1}),
        };
        let params = json!({
            "textDocument": {"uri": uri::from_path(path)},
            "position": {"line": at.line, "character": at.character},
            "context": context
        });
        self.ask("textDocument/completion", params, Asked::Suggestions(token));
    }

    /// Asks for all there is to say about a suggestion.
    pub fn tell(&self, token: u64, item: &Value) {
        self.ask("completionItem/resolve", item.clone(), Asked::More(token));
    }

    /// Asks what the name at a place in an open file is.
    pub fn hover(&self, token: u64, path: &Path, at: Pos) {
        let params = json!({
            "textDocument": {"uri": self.uri_of(path)},
            "position": {"line": at.line, "character": at.character}
        });
        self.ask("textDocument/hover", params, Asked::Hover(token));
    }

    fn uri(&self, path: &Path) -> String {
        let u = uri::from_path(path);
        lock(&self.shared)
            .paths
            .insert(u.clone(), path.to_path_buf());
        u
    }

    pub fn open(&self, path: &Path, language_id: &str, version: i64, text: &str) {
        let uri = self.uri(path);
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {
                "uri": uri, "languageId": language_id, "version": version, "text": text
            }}),
        );
        let mut s = lock(&self.shared);
        s.docs.insert(uri, (false, false));
        s.pull(&self.tx);
    }

    /// The document's whole new text (servers accept a full replacement whatever sync
    /// kind they prefer).
    pub fn change(&self, path: &Path, version: i64, text: &str) {
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": uri::from_path(path), "version": version},
                "contentChanges": [{"text": text}]
            }),
        );
        lock(&self.shared).pull(&self.tx);
    }

    pub fn save(&self, path: &Path) {
        self.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": uri::from_path(path)}}),
        );
        lock(&self.shared).pull(&self.tx);
    }

    pub fn close(&self, path: &Path) {
        let uri = uri::from_path(path);
        lock(&self.shared).docs.remove(&uri);
        self.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        );
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.tx.send(json!({"jsonrpc": "2.0", "method": "exit"}));
        if let Some((mut child, mut tree)) = self.process.take() {
            tree.kill();
            let _ = child.try_wait();
        }
    }
}

/// What a server may ask about.
struct About {
    folders: Value,
    settings: Value,
}

/// Handles one message from the server; `Some(why)` ends the connection.
fn handle(
    msg: &Value,
    tx: &Sender<Value>,
    shared: &Mutex<Shared>,
    about: &About,
    on_event: &OnEvent,
) -> Option<String> {
    let method = msg.get("method").and_then(Value::as_str);
    let id = msg.get("id");
    match (method, id) {
        // A request from the server: every one gets an answer.
        (Some(method), Some(id)) => {
            let result = match method {
                "workspace/configuration" => {
                    let items = msg["params"]["items"].as_array().into_iter().flatten();
                    let setting = |i: &Value| {
                        let section = i["section"].as_str().unwrap_or_default();
                        about.settings[section].clone()
                    };
                    Ok(Value::Array(items.map(setting).collect()))
                }
                "workspace/workspaceFolders" => Ok(about.folders.clone()),
                "workspace/diagnostic/refresh" => {
                    lock(shared).pull(tx);
                    Ok(Value::Null)
                }
                "client/registerCapability"
                | "client/unregisterCapability"
                | "window/workDoneProgress/create"
                | "window/showMessageRequest" => Ok(Value::Null),
                _ => Err(json!({"code": -32601, "message": format!("{method} is not supported")})),
            };
            let reply = match result {
                Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
                Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
            };
            let _ = tx.send(reply);
            None
        }
        (Some("textDocument/publishDiagnostics"), None) => {
            let params = &msg["params"];
            let uri = params["uri"].as_str()?;
            let (path, encoding) = {
                let s = lock(shared);
                (
                    s.paths.get(uri).cloned().or_else(|| uri::to_path(uri)),
                    s.encoding,
                )
            };
            let path = path?;
            let items = parse_diagnostics(&params["diagnostics"]);
            on_event(Event::Diagnostics {
                path,
                version: params["version"].as_i64(),
                encoding,
                items,
            });
            None
        }
        // Roslyn knows the projects now; what it said before was a guess.
        (Some("workspace/projectInitializationComplete"), None) => {
            lock(shared).pull(tx);
            None
        }
        (Some(_), None) => None,
        // The answer to `initialize`.
        (None, Some(id)) if id.as_i64() == Some(INITIALIZE_ID) => {
            if let Some(err) = msg.get("error") {
                let text = err["message"].as_str().unwrap_or("initialize failed");
                return Some(format!("the server refused to start: {text}"));
            }
            let caps = &msg["result"]["capabilities"];
            let mut s = lock(shared);
            s.encoding = Encoding::from_name(caps["positionEncoding"].as_str());
            let _ = tx.send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
            for queued in s.queue.drain(..) {
                let _ = tx.send(queued);
            }
            s.ready = true;
            let has = |name: &str| !matches!(caps[name], Value::Null | Value::Bool(false));
            s.can = Can {
                format: has("documentFormattingProvider"),
                define: has("definitionProvider"),
                hover: has("hoverProvider"),
                complete: has("completionProvider"),
                triggers: caps["completionProvider"]["triggerCharacters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect(),
                tells: caps["completionProvider"]["resolveProvider"] == true,
                // Hefest does not say it asks; the ones that still offer it only answer.
                pull: has("diagnosticProvider"),
            };
            s.pull(tx);
            None
        }
        (None, Some(id)) => {
            let event = answered(id.as_i64()?, msg, tx, &mut lock(shared));
            // Outside the lock: whoever is told may ask the client something.
            if let Some(event) = event {
                on_event(event);
            }
            None
        }
        _ => None,
    }
}

/// The answer to one of this client's requests.
fn answered(id: i64, msg: &Value, tx: &Sender<Value>, s: &mut Shared) -> Option<Event> {
    let asked = s.asked.remove(&id)?;
    let result = &msg["result"];
    let failed = msg.get("error").map(|e| {
        let why = e["message"].as_str().unwrap_or("the server could not");
        Answer::Failed(why.to_string())
    });
    let encoding = s.encoding;
    match asked {
        Asked::Edits(token) => {
            let answer = failed.unwrap_or_else(|| match parse_edits(result) {
                Some(edits) => Answer::Edits(encoding, edits),
                None => Answer::Failed("the server's answer makes no sense".into()),
            });
            Some(Event::Answered { token, answer })
        }
        Asked::Places(token) => {
            let one = result.is_object().then_some(result);
            let all = one
                .into_iter()
                .chain(result.as_array().into_iter().flatten());
            let places: Vec<_> = all.clone().filter_map(|p| parse_place(p, s)).collect();
            if failed.is_none()
                && places.is_empty()
                && s.sources.is_some()
                && let Some(v) = all.clone().find_map(sources::Virtual::parse)
            {
                // Only its text is missing.
                let (method, params) = v.question();
                s.ask(tx, method, params, Asked::Source(token, v));
                return None;
            }
            let answer = failed.unwrap_or(Answer::Places(encoding, places));
            Some(Event::Answered { token, answer })
        }
        Asked::Source(token, v) => {
            let kept = s.sources.as_deref().and_then(|dir| {
                let kept = v.keep(dir, result, encoding);
                kept.map_err(|e| tracing::warn!("a server's source: {e}"))
                    .ok()
            });
            let answer = failed.unwrap_or_else(|| {
                let places = kept.map(|(path, at)| {
                    s.virtuals.insert(path.clone(), v.uri);
                    (path, at)
                });
                Answer::Places(encoding, places.into_iter().collect())
            });
            Some(Event::Answered { token, answer })
        }
        Asked::Suggestions(token) => {
            let answer = failed.unwrap_or_else(|| {
                let (incomplete, items) = suggest::parse_list(result);
                Answer::Suggestions(encoding, incomplete, items)
            });
            Some(Event::Answered { token, answer })
        }
        Asked::More(token) => {
            let answer = failed.unwrap_or_else(|| Answer::More(encoding, result.clone()));
            Some(Event::Answered { token, answer })
        }
        Asked::Hover(token) => {
            let answer =
                failed.unwrap_or_else(|| Answer::Hover(suggest::parts(&result["contents"])));
            Some(Event::Answered { token, answer })
        }
        Asked::Problems(uri) => {
            let (busy, again) = s.docs.get_mut(&uri)?;
            *busy = *again;
            if std::mem::take(again) {
                s.pull_one(tx, uri.clone());
            }
            if failed.is_some() || !result["items"].is_array() {
                return None;
            }
            Some(Event::Diagnostics {
                path: s.paths.get(&uri).cloned()?,
                version: None,
                encoding,
                items: parse_diagnostics(&result["items"]),
            })
        }
    }
}

/// Why the server stopped: its last stderr line (waiting a moment for it to arrive),
/// else the read error.
fn stopped(shared: &Mutex<Shared>, error: Option<String>) -> String {
    for _ in 0..50 {
        if !lock(shared).stderr_open {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    match lock(shared).last_stderr.clone().or(error) {
        Some(why) => format!("the server stopped: {why}"),
        None => "the server stopped".to_string(),
    }
}

pub(crate) fn pos(v: &Value) -> Option<Pos> {
    Some(Pos {
        line: u32::try_from(v["line"].as_u64()?).ok()?,
        character: u32::try_from(v["character"].as_u64()?).ok()?,
    })
}

pub(crate) fn parse_edit(e: &Value) -> Option<RawEdit> {
    Some(RawEdit {
        start: pos(&e["range"]["start"])?,
        end: pos(&e["range"]["end"])?,
        text: e["newText"].as_str()?.to_string(),
    })
}

/// The edits in an answer: a list of them, or of code actions that hold some. Actions for
/// the whole file concern only that file.
fn parse_edits(result: &Value) -> Option<Vec<RawEdit>> {
    let list = result.as_array().map_or(&[][..], Vec::as_slice);
    let is_action = |v: &Value| v.get("range").is_none();
    if !list.first().is_some_and(is_action) {
        return list.iter().map(parse_edit).collect();
    }
    let edit = &list[0]["edit"];
    let by_file = edit["changes"]
        .as_object()
        .into_iter()
        .flat_map(|c| c.values());
    let documents = edit["documentChanges"].as_array().into_iter().flatten();
    let edits = by_file.chain(documents.map(|d| &d["edits"]));
    edits
        .filter_map(Value::as_array)
        .flatten()
        .map(parse_edit)
        .collect()
}

/// A `Location` or a `LocationLink`.
/// The URI and the range of a `Location` or a `LocationLink`.
pub(crate) fn place_parts(p: &Value) -> Option<(&str, &Value)> {
    let uri = p["uri"].as_str().or_else(|| p["targetUri"].as_str())?;
    Some((uri, p.get("range").unwrap_or(&p["targetSelectionRange"])))
}

fn parse_place(p: &Value, s: &Shared) -> Option<(PathBuf, Pos)> {
    let (uri, range) = place_parts(p)?;
    let path = s.paths.get(uri).cloned().or_else(|| uri::to_path(uri))?;
    Some((path, pos(&range["start"])?))
}

fn parse_diagnostics(list: &Value) -> Vec<RawDiagnostic> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(parse_diagnostic).collect()
}

fn parse_diagnostic(d: &Value) -> Option<RawDiagnostic> {
    let range = &d["range"];
    let code = match &d["code"] {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    Some(RawDiagnostic {
        start: pos(&range["start"])?,
        end: pos(&range["end"])?,
        severity: Severity::from_lsp(d["severity"].as_u64()),
        message: d["message"].as_str()?.to_string(),
        source: d["source"].as_str().map(str::to_string),
        code,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::fake;
    use std::time::Duration;

    #[test]
    fn opens_changes_and_reports_problems() {
        let (events_tx, events) = mpsc::channel();
        let server = fake::Server::start(|_, text| {
            text.find("bad")
                .map(|at| {
                    vec![json!({
                        "range": {"start": {"line": 0, "character": at},
                                  "end": {"line": 0, "character": at + 3}},
                        "severity": 1, "message": "bad word", "source": "fake", "code": 7
                    })]
                })
                .unwrap_or_default()
        });
        let client = server.connect(
            Path::new("/w"),
            Box::new(move |e| {
                let _ = events_tx.send(e);
            }),
        );
        let path = Path::new("/w/src/a b.rs");
        // Sent before the server answered initialize: queued, then delivered in order.
        client.open(path, "rust", 1, "fn bad() {}");
        let next = || events.recv_timeout(Duration::from_secs(5)).unwrap();
        match next() {
            Event::Diagnostics {
                path: p,
                version,
                encoding,
                items,
            } => {
                assert_eq!(p, path, "named by the URI the client sent");
                assert_eq!(version, Some(1));
                assert_eq!(encoding, Encoding::Utf8, "the fake agrees to UTF-8");
                assert_eq!(items.len(), 1);
                assert_eq!(
                    items[0].start,
                    Pos {
                        line: 0,
                        character: 3
                    }
                );
                assert_eq!(items[0].code.as_deref(), Some("7"));
                assert_eq!(items[0].severity, Severity::Error);
            }
            other => panic!("{other:?}"),
        }
        client.change(path, 2, "fn good() {}");
        match next() {
            Event::Diagnostics { items, version, .. } => {
                assert!(items.is_empty(), "fixed: the problem clears");
                assert_eq!(version, Some(2));
            }
            other => panic!("{other:?}"),
        }
        client.save(path);
        client.close(path);
        drop(client);
        assert!(matches!(next(), Event::Exited(_)));
        let seen = server.methods();
        assert_eq!(
            seen,
            [
                "initialize",
                "workspace/configuration:answered",
                "initialized",
                "textDocument/didOpen",
                "textDocument/didChange",
                "textDocument/didSave",
                "textDocument/didClose",
                "exit"
            ]
        );
    }

    #[test]
    fn asks_a_server_that_only_answers() {
        let (events_tx, events) = mpsc::channel();
        let place = |line| json!({"start": {"line": line, "character": 0}, "end": {"line": line, "character": 3}});
        let can = json!({
            "diagnosticProvider": {"interFileDependencies": true},
            "documentFormattingProvider": true, "definitionProvider": {}
        });
        let server = fake::Server::start(|_, _| Vec::new()).answering(can, move |method, params| {
            let uri = &params["textDocument"]["uri"];
            Some(match method {
                "textDocument/diagnostic" => json!({"kind": "full", "items": [
                    {"range": place(1), "severity": 2, "message": uri}
                ]}),
                "textDocument/formatting" => json!([{"range": place(0), "newText": "new"}]),
                "textDocument/codeAction" => json!([{"title": "Fix all", "edit": {
                    "documentChanges": [{"edits": [{"range": place(0), "newText": "fixed"}]}]
                }}]),
                "textDocument/definition" => json!([
                    {"targetUri": "file:///w/lib.ts", "targetRange": place(1), "targetSelectionRange": place(4)},
                    {"uri": uri, "range": place(2)}
                ]),
                _ => return None,
            })
        });
        let client = server.connect(
            Path::new("/w"),
            Box::new(move |e| {
                let _ = events_tx.send(e);
            }),
        );
        let next = || events.recv_timeout(Duration::from_secs(5)).unwrap();
        let problems_of = |e: Event| match e {
            Event::Diagnostics { path, items, .. } => (path, items.len()),
            other => panic!("{other:?}"),
        };
        let (a, b) = (Path::new("/w/a.ts"), Path::new("/w/b.ts"));
        client.open(a, "typescript", 1, "one");
        assert_eq!(problems_of(next()), (a.to_path_buf(), 1));
        assert!(client.can_format() && client.can_define());
        client.open(b, "typescript", 1, "two");
        // The other file may have changed meaning, so both are asked about.
        let mut both = [problems_of(next()).0, problems_of(next()).0];
        both.sort();
        assert_eq!(both, [a, b]);

        client.format(7, a, 2, true);
        let edit = RawEdit {
            start: Pos {
                line: 0,
                character: 0,
            },
            end: Pos {
                line: 0,
                character: 3,
            },
            text: "new".into(),
        };
        let answer = Answer::Edits(Encoding::Utf8, vec![edit]);
        assert_eq!(next(), Event::Answered { token: 7, answer });
        let at = |line| Pos { line, character: 0 };
        client.define(8, a, at(0));
        let places = vec![("/w/lib.ts".into(), at(4)), (a.to_path_buf(), at(2))];
        let answer = Answer::Places(Encoding::Utf8, places);
        assert_eq!(next(), Event::Answered { token: 8, answer });
        client.fix(9, a, &Fix::Method("hefest/fix".into()), 1);
        let answer = Answer::Failed("cannot".into());
        assert_eq!(next(), Event::Answered { token: 9, answer });
        // A linter's fixes come inside an action.
        client.fix(10, a, &Fix::Action("source.fixAll.ruff".into()), 1);
        match next() {
            Event::Answered {
                token: 10,
                answer: Answer::Edits(_, edits),
            } => assert_eq!(edits[0].text, "fixed"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn source_that_is_in_no_file_is_fetched_and_kept() {
        let (events_tx, events) = mpsc::channel();
        let uri = "csharp:/w/a.csproj/decompiled/System.Collections.List%601.cs";
        let (asked_tx, asked) = mpsc::channel();
        let can = json!({"definitionProvider": true});
        let server =
            fake::Server::start(|_, _| Vec::new()).answering(can, move |method, params| {
                let of = params["textDocument"]["uri"].as_str().unwrap_or_default();
                let zero = json!({"line": 0, "character": 0});
                Some(match method {
                    "textDocument/definition" => {
                        let _ = asked_tx.send(of.to_string());
                        json!([{"uri": uri, "range": {"start": zero, "end": zero}}])
                    }
                    "csharp/metadata" => {
                        assert_eq!(of, uri);
                        json!({"symbolName": "System.Collections.List`1",
                        "source": "// a class List\npublic class List<T>\n{\n}\n"})
                    }
                    _ => return None,
                })
            });
        let client = server.connect(
            Path::new("/w"),
            Box::new(move |e| {
                let _ = events_tx.send(e);
            }),
        );
        let next = || match events.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Answered {
                answer: Answer::Places(_, places),
                ..
            } => places,
            other => panic!("{other:?}"),
        };
        let at = Pos {
            line: 0,
            character: 0,
        };
        let a = Path::new("/w/a.cs");
        client.open(a, "csharp", 1, "List");
        events.recv_timeout(Duration::from_secs(5)).unwrap(); // its problems
        client.define(1, a, at);
        assert!(next().is_empty(), "nowhere to keep it");
        let dir = tempfile::tempdir().unwrap();
        client.keep_sources(dir.path().to_path_buf());
        client.define(2, a, at);
        let (path, at) = next().remove(0);
        assert!(path.starts_with(dir.path()));
        assert_eq!(path.file_name().unwrap(), "System.Collections.List_1.cs");
        assert!(std::fs::read_to_string(&path).unwrap().contains("List<T>"));
        assert_eq!((at.line, at.character), (1, 13), "where it is declared");
        // From there on, the server knows it by its own name.
        client.define(3, &path, at);
        next();
        assert_eq!(asked.iter().take(3).last().unwrap(), uri);
    }

    #[test]
    fn asks_what_could_be_typed_and_what_a_name_is() {
        let (events_tx, events) = mpsc::channel();
        let can = json!({
            "completionProvider": {"triggerCharacters": [".", ":"], "resolveProvider": true},
            "hoverProvider": true
        });
        let server = fake::Server::start(|_, _| Vec::new()).answering(can, |method, params| {
            Some(match method {
                "textDocument/completion" => {
                    json!([{"label": params["context"]["triggerCharacter"]}])
                }
                "completionItem/resolve" => json!({"label": params["label"], "detail": "more"}),
                "textDocument/hover" => json!({"contents": "a `name`"}),
                _ => return None,
            })
        });
        let client = server.connect(
            Path::new("/w"),
            Box::new(move |e| {
                let _ = events_tx.send(e);
            }),
        );
        let a = Path::new("/w/a.rs");
        client.open(a, "rust", 1, "x.");
        let next = || loop {
            match events.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Answered { token, answer } => return (token, answer),
                Event::Diagnostics { .. } => {}
                other => panic!("{other:?}"),
            }
        };
        let at = Pos {
            line: 0,
            character: 2,
        };
        client.complete(1, a, at, Some('.'));
        let (token, Answer::Suggestions(_, false, items)) = next() else {
            panic!("no suggestions");
        };
        assert_eq!((token, items[0].item["label"].as_str()), (1, Some(".")));
        assert!(client.can_complete() && client.can_hover() && client.can_tell());
        assert_eq!(client.triggers(), ".:");
        client.tell(2, &items[0].item);
        let more = json!({"label": ".", "detail": "more"});
        assert_eq!(next(), (2, Answer::More(Encoding::Utf8, more)));
        client.hover(3, a, at);
        let said = vec![Part::Text("a name".into())];
        assert_eq!(next(), (3, Answer::Hover(said)));
    }

    #[test]
    fn a_server_that_exits_says_why() {
        if std::env::consts::OS == "windows" {
            return;
        }
        let (tx, events) = mpsc::channel();
        let _client = Client::spawn(
            &Launch::new(
                "sh",
                "sh".into(),
                vec![
                    "-c".into(),
                    "echo 'warming up' >&2; echo 'error: component not installed' >&2".into(),
                ],
            ),
            &std::env::temp_dir(),
            Box::new(move |e| {
                let _ = tx.send(e);
            }),
        )
        .unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(10)).unwrap(),
            Event::Exited("the server stopped: error: component not installed".into())
        );
    }

    /// A real server: `cargo test -p hefest-lsp -- --ignored` with clangd on PATH.
    #[test]
    #[ignore = "needs clangd"]
    fn clangd_reports_a_real_error() {
        let clangd = hefest_sys::shells::which("clangd").expect("clangd on PATH");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.c");
        let text = "int main(void) {\n  return missing_name;\n}\n";
        std::fs::write(&file, text).unwrap();
        let (tx, events) = mpsc::channel();
        let client = Client::spawn(
            &Launch::new("clangd", clangd, Vec::new()),
            dir.path(),
            Box::new(move |e| {
                let _ = tx.send(e);
            }),
        )
        .unwrap();
        client.open(&file, "c", 1, text);
        let event = events.recv_timeout(Duration::from_secs(30)).unwrap();
        let Event::Diagnostics { path, items, .. } = event else {
            panic!("{event:?}");
        };
        assert_eq!(path, file);
        let d = items
            .iter()
            .find(|d| d.severity == Severity::Error)
            .unwrap();
        assert!(d.message.contains("missing_name"), "{d:?}");
        assert_eq!(d.start.line, 1);
        assert_eq!(d.start.character, 9);
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let err = Client::spawn(
            &Launch::new("no", "/no/such/language-server".into(), Vec::new()),
            Path::new("/"),
            Box::new(|_| {}),
        );
        assert!(err.is_err());
    }
}
