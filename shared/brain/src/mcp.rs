//! The brain as an MCP server over stdio (`hefest mcp`), so Claude Code, Copilot CLI or any
//! MCP client can search it, read notes, get a context pack, and propose notes (to the
//! inbox).
//!
//! MCP's stdio transport is newline-delimited JSON-RPC 2.0. Four methods matter:
//! `initialize`, `tools/list`, `tools/call` and `ping`; notifications get no answer.

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::brain::{Brain, Query};
use crate::embed::Embedder;
use crate::note::Scope;
use crate::store::{self, Dirs, Draft};

const PROTOCOL: &str = "2025-06-18";
/// Notes are re-read at most this often (files may change while the server runs).
const RELOAD: Duration = Duration::from_secs(3);

pub struct Server {
    dirs: Dirs,
    workspace: Option<std::path::PathBuf>,
    embedder: Arc<dyn Embedder>,
    brain: Option<Brain>,
    loaded: Option<Instant>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server").field("dirs", &self.dirs).finish()
    }
}

fn tools() -> Value {
    json!([
        {
            "name": "brain_search",
            "description": "Search this project's knowledge base (decisions, conventions, gotchas, how-tos, facts). Returns matching notes with ids and why they match.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "What you want to know"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 20}
                },
                "required": ["query"]
            }
        },
        {
            "name": "brain_get",
            "description": "Read one note of the knowledge base in full, by id.",
            "inputSchema": {
                "type": "object",
                "properties": {"id": {"type": "string"}},
                "required": ["id"]
            }
        },
        {
            "name": "brain_context",
            "description": "The notes most relevant to a task, cut to a token budget. Call it before starting work.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": {"type": "string"},
                    "files": {"type": "array", "items": {"type": "string"}, "description": "Files involved, relative to the project"},
                    "budget_tokens": {"type": "integer", "minimum": 100, "maximum": 8000}
                },
                "required": ["task"]
            }
        },
        {
            "name": "brain_capture",
            "description": "Save a note worth remembering for future work: a decision and why, a convention, a gotcha, a how-to, a fact. Short and specific; never include credentials. Saved in the project's brain (committed with the code) when it has one, else in the global brain; scope \"global\" saves it for every project.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type": {"type": "string", "enum": ["decision", "convention", "gotcha", "howto", "fact"]},
                    "title": {"type": "string"},
                    "body": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "links": {"type": "array", "items": {"type": "string"}, "description": "Related files (path, path:line)"},
                    "scope": {"type": "string", "enum": ["project", "global"]}
                },
                "required": ["title", "body"]
            }
        }
    ])
}

impl Server {
    pub fn new(
        workspace: Option<std::path::PathBuf>,
        dirs: Dirs,
        embedder: Arc<dyn Embedder>,
    ) -> Self {
        Self {
            dirs,
            workspace,
            embedder,
            brain: None,
            loaded: None,
        }
    }

    fn brain(&mut self) -> Result<&Brain, String> {
        let stale = self.loaded.is_none_or(|t| t.elapsed() >= RELOAD);
        if stale || self.brain.is_none() {
            self.brain = Some(crate::load(&self.dirs, self.embedder.clone())?);
            self.loaded = Some(Instant::now());
        }
        self.brain.as_ref().ok_or_else(|| "no brain".into())
    }

    /// Serves until `input` ends.
    pub fn serve(&mut self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(reply) = self.handle(&line) {
                writeln!(output, "{reply}")?;
                output.flush()?;
            }
        }
        Ok(())
    }

    /// The answer to one message (none for notifications).
    pub fn handle(&mut self, line: &str) -> Option<Value> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                return Some(json!({"jsonrpc": "2.0", "id": null,
                    "error": {"code": -32700, "message": format!("parse error: {e}")}}));
            }
        };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = id?;
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => {
                let version = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or(PROTOCOL);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "hefest-brain", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": "The project's and your global knowledge base (decisions, conventions, gotchas, how-tos). Call brain_context at the start of a task; save lasting lessons with brain_capture."
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let (text, is_error) = match self.call(name, &args) {
                    Ok(t) => (t, false),
                    Err(e) => (e, true),
                };
                Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
            }
            _ => Err((-32601, format!("unknown method {method}"))),
        };
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        })
    }

    fn call(&mut self, name: &str, args: &Value) -> Result<String, String> {
        let s = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let list = |k: &str| -> Vec<String> {
            args.get(k)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        match name {
            "brain_search" => {
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(8)
                    .min(20) as usize;
                let brain = self.brain()?;
                let hits = brain.retrieve(&Query {
                    text: s("query"),
                    limit,
                    ..Query::default()
                });
                if hits.is_empty() {
                    return Ok("No notes match.".into());
                }
                Ok(hits
                    .iter()
                    .map(|h| {
                        let n = &brain.notes[h.ix];
                        let first = n.text().lines().next().unwrap_or("");
                        format!(
                            "- {} [{}] {} ({}): {}",
                            n.id,
                            n.kind.label(),
                            n.title(),
                            h.why.join(", "),
                            crate::one_line(first, 160)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "brain_get" => {
                let id = s("id");
                let brain = self.brain()?;
                match brain.get(&id).filter(|n| n.scope != Scope::Inbox) {
                    Some(n) => Ok(n.to_markdown()),
                    None => Err(format!("no note {id}")),
                }
            }
            "brain_context" => {
                let budget = args
                    .get("budget_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(1500)
                    .clamp(100, 8000) as usize;
                let files = list("files");
                let brain = self.brain()?;
                let pack = brain.pack(
                    &Query {
                        text: s("task"),
                        open_files: files.clone(),
                        changed_files: files,
                        limit: 8,
                        ..Query::default()
                    },
                    budget,
                );
                Ok(if pack.notes.is_empty() {
                    "No notes are relevant.".into()
                } else {
                    pack.text
                })
            }
            "brain_capture" => {
                let draft = Draft {
                    kind: Some(s("type")).filter(|k| !k.is_empty()),
                    title: s("title"),
                    body: s("body"),
                    tags: list("tags"),
                    links: list("links"),
                    source: Some("mcp".into()),
                    author: Some("agent".into()),
                    scope: (s("scope") == "global").then_some(Scope::Global),
                };
                let dups: Vec<String> = self
                    .brain()
                    .map(|b| {
                        b.duplicates(&draft.title, &draft.body)
                            .into_iter()
                            .take(3)
                            .map(|(i, _)| b.notes[i].id.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                let c = store::capture(&self.dirs, draft)?;
                self.loaded = None;
                let mut msg = format!("Saved as {} in {}.", c.note.id, c.note.path.display());
                if !c.redacted.is_empty() {
                    msg.push_str(&format!(" Removed credentials: {}.", c.redacted.join(", ")));
                }
                if !dups.is_empty() {
                    msg.push_str(&format!(
                        " It looks like existing notes: {}.",
                        dups.join(", ")
                    ));
                }
                Ok(msg)
            }
            _ => Err(format!("unknown tool {name}")),
        }
    }

    pub fn workspace(&self) -> Option<&std::path::Path> {
        self.workspace.as_deref()
    }
}

/// An MCP client config (`--mcp-config`) that starts `hefest mcp` for `workspace`.
pub fn client_config(hefest: &std::path::Path, workspace: &std::path::Path) -> Value {
    json!({
        "mcpServers": {
            "hefest-brain": {
                "type": "stdio",
                "command": hefest.to_string_lossy(),
                "args": ["mcp", "--workspace", workspace.to_string_lossy()]
            }
        }
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::embed::HashEmbedder;
    use crate::note::{Kind, Note};

    #[test]
    fn speaks_mcp() {
        let ws = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(Some(ws.path()), data.path());
        store::create_project_brain(ws.path(), "hefest").unwrap();
        let mut n = Note::new(
            "ci-cache",
            Kind::Gotcha,
            Scope::Repo,
            "Clear the CI cache after a toolchain bump",
            "Otherwise builds fail with odd link errors.",
        );
        store::save(&dirs, &mut n).unwrap();
        let mut srv = Server::new(
            Some(ws.path().into()),
            dirs.clone(),
            Arc::new(HashEmbedder::default()),
        );
        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"brain_search","arguments":{"query":"CI cache toolchain"}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"brain_capture","arguments":{"type":"gotcha","title":"Flaky port","body":"Tests share port 8080; key sk-ant-abcdefghijklmnopqrstuvwxyz"}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"brain_get","arguments":{"id":"nope"}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"nope"}"#,
        ]
        .join("\n");
        let mut out = Vec::new();
        srv.serve(input.as_bytes(), &mut out).unwrap();
        let replies: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies.len(), 6, "no answer to the notification");
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 4);
        let found = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(found.starts_with("- ci-cache [gotcha]"), "{found}");
        let cap = replies[3]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(cap.contains("Saved as flaky-port in"), "{cap}");
        assert!(cap.contains("Anthropic API key"), "{cap}");
        assert_eq!(replies[4]["result"]["isError"], true);
        assert_eq!(replies[5]["error"]["code"], -32601);
        let saved = store::load_all(&dirs)
            .into_iter()
            .find(|n| n.id == "flaky-port")
            .unwrap();
        assert_eq!(saved.scope, Scope::Repo);
        assert!(!saved.body.contains("sk-ant-"));
        let cfg = client_config(std::path::Path::new("/bin/hefest"), ws.path());
        assert_eq!(cfg["mcpServers"]["hefest-brain"]["args"][0], "mcp");
    }
}
