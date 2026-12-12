//! One running language server: a writer thread sends what the client queues, a reader
//! thread answers the server's requests and turns its notifications into [`Event`]s.
//!
//! Notifications about documents wait until the server has answered `initialize`
//! (then `initialized` goes first), so callers can open files right away.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use hefest_core::model::diagnostic::Severity;
use hefest_sys::process::ProcessTree;
use serde_json::{Value, json};

use crate::position::{Encoding, Pos};
use crate::transport::{read_message, write_message};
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

/// What a server reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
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

#[derive(Debug, Default)]
struct Shared {
    ready: bool,
    /// Document notifications sent before `initialize` was answered.
    queue: Vec<Value>,
    encoding: Encoding,
    /// The URIs this client sent, by URI: diagnostics name files by the same URI.
    paths: HashMap<String, PathBuf>,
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

impl Client {
    /// Starts `program` with `args` in `root` and initializes it for that workspace.
    pub fn spawn(
        program: &Path,
        args: &[String],
        root: &Path,
        on_event: OnEvent,
    ) -> io::Result<Client> {
        let mut cmd = hefest_sys::process::background_command(program);
        cmd.args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, tree) = ProcessTree::spawn(&mut cmd)?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(io::Error::other("no pipes to the server"));
        };
        let mut client = Client::connect(stdout, stdin, root, on_event);
        client.process = Some((child, tree));
        // Servers log to stderr: it is drained (a full pipe would stall the server) and
        // its last line kept, to say why a server stopped.
        let shared = client.shared.clone();
        lock(&shared).stderr_open = true;
        std::thread::Builder::new()
            .name("lsp-stderr".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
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
        root: &Path,
        on_event: OnEvent,
    ) -> Client {
        let (tx, rx) = mpsc::channel::<Value>();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let root_uri = uri::from_path(root);
        let name = root.file_name().map_or_else(
            || "workspace".to_string(),
            |n| n.to_string_lossy().to_string(),
        );
        let _ = tx.send(json!({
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
                        "publishDiagnostics": {"relatedInformation": false, "versionSupport": true}
                    },
                    "workspace": {"configuration": true, "workspaceFolders": true},
                    "window": {"workDoneProgress": false}
                }
            }
        }));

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
        let folders = json!([{"uri": root_uri, "name": name}]);
        std::thread::Builder::new()
            .name("lsp-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                let why = loop {
                    match read_message(&mut reader) {
                        Ok(Some(msg)) => {
                            if let Some(why) =
                                handle(&msg, &reader_tx, &reader_shared, &folders, &on_event)
                            {
                                break why;
                            }
                        }
                        Ok(None) => break stopped(&reader_shared, None),
                        Err(e) => break stopped(&reader_shared, Some(e.to_string())),
                    }
                };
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
        let mut s = lock(&self.shared);
        if s.ready {
            let _ = self.tx.send(msg);
        } else {
            s.queue.push(msg);
        }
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
    }

    pub fn save(&self, path: &Path) {
        self.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": uri::from_path(path)}}),
        );
    }

    pub fn close(&self, path: &Path) {
        let uri = uri::from_path(path);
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

/// Handles one message from the server; `Some(why)` ends the connection.
fn handle(
    msg: &Value,
    tx: &Sender<Value>,
    shared: &Mutex<Shared>,
    folders: &Value,
    on_event: &OnEvent,
) -> Option<String> {
    let method = msg.get("method").and_then(Value::as_str);
    let id = msg.get("id");
    match (method, id) {
        // A request from the server: every one gets an answer.
        (Some(method), Some(id)) => {
            let result = match method {
                "workspace/configuration" => {
                    let n = msg["params"]["items"].as_array().map_or(0, Vec::len);
                    Ok(Value::Array(vec![Value::Null; n]))
                }
                "workspace/workspaceFolders" => Ok(folders.clone()),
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
            let items = params["diagnostics"]
                .as_array()
                .map(|list| list.iter().filter_map(parse_diagnostic).collect())
                .unwrap_or_default();
            on_event(Event::Diagnostics {
                path,
                version: params["version"].as_i64(),
                encoding,
                items,
            });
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
            None
        }
        _ => None,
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

fn pos(v: &Value) -> Option<Pos> {
    Some(Pos {
        line: u32::try_from(v["line"].as_u64()?).ok()?,
        character: u32::try_from(v["character"].as_u64()?).ok()?,
    })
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
    fn a_server_that_exits_says_why() {
        if std::env::consts::OS == "windows" {
            return;
        }
        let (tx, events) = mpsc::channel();
        let _client = Client::spawn(
            Path::new("sh"),
            &[
                "-c".into(),
                "echo 'warming up' >&2; echo 'error: component not installed' >&2".into(),
            ],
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
            &clangd,
            &[],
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
            Path::new("/no/such/language-server"),
            &[],
            Path::new("/"),
            Box::new(|_| {}),
        );
        assert!(err.is_err());
    }
}
