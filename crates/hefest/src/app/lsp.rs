//! Language servers for the open files: one per server program in the workspace, started
//! when the first file it checks opens. Documents are kept in step after every update
//! (full text), saves are announced (rust-analyzer runs `cargo check` then), and the
//! problems servers publish go to the editors showing those files.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use hefest_core::config::lsp::{ServerSpec, language_id, language_key};
use hefest_core::model::diagnostic::Diagnostic;
use hefest_core::{PaneId, StatusLevel};
use hefest_lsp::client::OnEvent;
use hefest_lsp::position::char_col;
use hefest_lsp::{Client, Encoding, Event, RawDiagnostic};
use hefest_ui::PaneMsg;

use super::App;
use crate::services::AppMsg;

/// Larger documents are not sent to servers.
const MAX_BYTES: usize = 8 * 1024 * 1024;

/// Starts a server: the real one runs a program; tests connect a fake.
pub type Connect = Box<dyn Fn(&ServerSpec, &Path, OnEvent) -> io::Result<Client>>;

struct Server {
    client: Client,
    /// The program's name, for messages.
    name: String,
}

#[derive(Default)]
pub struct Lsp {
    /// Running servers by program and arguments (several languages may share one).
    servers: HashMap<String, Server>,
    /// Language keys with no server to run (told once), and servers that failed.
    skipped: HashSet<String>,
    /// Open documents: the server they went to and the version it has.
    open: HashMap<PathBuf, (String, u64)>,
    /// The latest problems per file, as the server sent them, and when they changed.
    problems: HashMap<PathBuf, (Encoding, Vec<RawDiagnostic>, u64)>,
    generation: u64,
    /// What each editor pane was last sent: its file and that file's generation.
    sent: HashMap<PaneId, (PathBuf, u64)>,
    connect: Option<Connect>,
}

impl std::fmt::Debug for Lsp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lsp")
            .field("servers", &self.servers.keys().collect::<Vec<_>>())
            .field("open", &self.open.len())
            .finish_non_exhaustive()
    }
}

impl Lsp {
    /// Tests start servers through `connect` (without it, tests start none).
    #[cfg(test)]
    pub fn with_connect(connect: Connect) -> Self {
        Lsp {
            connect: Some(connect),
            ..Lsp::default()
        }
    }

    /// Forgets everything (a new workspace); servers stop as their clients drop.
    pub fn reset(&mut self) {
        let connect = self.connect.take();
        *self = Lsp {
            connect,
            ..Lsp::default()
        };
    }
}

/// Converts a server's problems to char positions in `text`.
fn convert(text: &ropey::Rope, enc: Encoding, raw: &[RawDiagnostic]) -> Vec<Diagnostic> {
    let last = text.len_lines().saturating_sub(1);
    let at = |line: u32, character: u32| {
        let line = (line as usize).min(last);
        let s = text.line(line).to_string();
        (line, char_col(&s, character, enc))
    };
    let mut out: Vec<Diagnostic> = raw
        .iter()
        .map(|r| Diagnostic {
            start: at(r.start.line, r.start.character),
            end: at(r.end.line, r.end.character).max(at(r.start.line, r.start.character)),
            severity: r.severity,
            message: r.message.clone(),
            source: r.source.clone(),
            code: r.code.clone(),
        })
        .collect();
    out.sort_by_key(|d| (d.start, d.severity));
    out
}

impl App {
    /// Keeps servers in step with the open documents. Runs after every update.
    pub(super) fn sync_lsp(&mut self) {
        if !self.state.config.lsp.enabled || (cfg!(test) && self.lsp.connect.is_none()) {
            return;
        }
        let root = self.index.root().to_path_buf();
        let mut seen = HashSet::new();
        let docs: Vec<_> = self.docs.all().cloned().collect();
        for doc in docs {
            let d = doc.borrow();
            let (Some(path), Some(lang)) = (d.path.clone(), d.lang) else {
                continue;
            };
            if !path.starts_with(&root) || d.text().len_bytes() > MAX_BYTES {
                continue;
            }
            seen.insert(path.clone());
            let version = d.version();
            let lsp_version = i64::try_from(version).unwrap_or(i64::MAX);
            match self.lsp.open.get(&path) {
                Some((server, sent)) if *sent != version => {
                    if let Some(s) = self.lsp.servers.get(server) {
                        s.client.change(&path, lsp_version, &d.text().to_string());
                    }
                    let server = server.clone();
                    self.lsp.open.insert(path, (server, version));
                }
                Some(_) => {}
                None => {
                    let key = language_key(lang.name());
                    let text = d.text().to_string();
                    drop(d);
                    if let Some(server) = self.lsp_server_for(&key, &root) {
                        if let Some(s) = self.lsp.servers.get(&server) {
                            s.client.open(&path, language_id(&key), lsp_version, &text);
                        }
                        self.lsp.open.insert(path, (server, version));
                    }
                }
            }
        }
        // Closed documents.
        let closed: Vec<PathBuf> = self
            .lsp
            .open
            .keys()
            .filter(|p| !seen.contains(*p))
            .cloned()
            .collect();
        for path in closed {
            if let Some((server, _)) = self.lsp.open.remove(&path)
                && let Some(s) = self.lsp.servers.get(&server)
            {
                s.client.close(&path);
            }
            self.lsp.problems.remove(&path);
        }
        self.push_problems();
    }

    /// The running server for a language, started if needed. `None` when there is none
    /// to run (said once per language).
    fn lsp_server_for(&mut self, key: &str, root: &Path) -> Option<String> {
        if self.lsp.skipped.contains(key) {
            return None;
        }
        let candidates = self.state.config.lsp.candidates(key);
        let testing = self.lsp.connect.is_some();
        let found = candidates.iter().find_map(|spec| {
            if testing {
                return Some((spec.clone(), PathBuf::from(&spec.command)));
            }
            hefest_sys::shells::which(&spec.command).map(|p| (spec.clone(), p))
        });
        let Some((spec, program)) = found else {
            self.lsp.skipped.insert(key.to_string());
            if let Some(first) = candidates.first() {
                let how = if first.install.is_empty() {
                    String::new()
                } else {
                    format!(" (install: {})", first.install)
                };
                self.set_status(
                    format!(
                        "No language server for {key}: {} not found{how}",
                        first.command
                    ),
                    StatusLevel::Info,
                );
            }
            return None;
        };
        let id = format!("{} {}", program.display(), spec.args.join(" "));
        if self.lsp.servers.contains_key(&id) {
            return Some(id);
        }
        if self.lsp.skipped.contains(&id) {
            return None;
        }
        let tx = self.msg_tx.clone();
        let server_id = id.clone();
        let on_event: OnEvent = Box::new(move |event| {
            let _ = tx.send(AppMsg::Lsp {
                server: server_id.clone(),
                event,
            });
        });
        let started = match &self.lsp.connect {
            Some(connect) => connect(&spec, root, on_event),
            None => Client::spawn(&program, &spec.args, root, on_event),
        };
        match started {
            Ok(client) => {
                self.lsp.servers.insert(
                    id.clone(),
                    Server {
                        client,
                        name: spec.command.clone(),
                    },
                );
                Some(id)
            }
            Err(e) => {
                self.lsp.skipped.insert(id);
                self.set_status(
                    format!("Could not start {}: {e}", spec.command),
                    StatusLevel::Warn,
                );
                None
            }
        }
    }

    /// A save reached the disk: servers that check on save (rust-analyzer) do it now.
    pub(super) fn lsp_saved(&mut self, path: &Path) {
        if let Some((server, _)) = self.lsp.open.get(path)
            && let Some(s) = self.lsp.servers.get(server)
        {
            s.client.save(path);
        }
    }

    pub(super) fn on_lsp(&mut self, server: String, event: Event) {
        match event {
            Event::Diagnostics {
                path,
                encoding,
                items,
                ..
            } => {
                self.lsp.generation += 1;
                let generation = self.lsp.generation;
                // An empty list is kept too: editors showing the file clear it.
                self.lsp
                    .problems
                    .insert(path, (encoding, items, generation));
                self.push_problems();
            }
            Event::Exited(why) => {
                let Some(s) = self.lsp.servers.remove(&server) else {
                    return;
                };
                self.lsp.skipped.insert(server.clone());
                let files: Vec<PathBuf> = self
                    .lsp
                    .open
                    .iter()
                    .filter(|(_, (srv, _))| *srv == server)
                    .map(|(p, _)| p.clone())
                    .collect();
                for path in files {
                    self.lsp.generation += 1;
                    let generation = self.lsp.generation;
                    self.lsp
                        .problems
                        .insert(path, (Encoding::default(), Vec::new(), generation));
                }
                self.set_status(format!("{}: {why}", s.name), StatusLevel::Warn);
                self.push_problems();
            }
        }
    }

    /// Sends each editor the problems of its file, when they changed.
    fn push_problems(&mut self) {
        let panes: Vec<(PaneId, PathBuf)> = self
            .state
            .paths
            .iter()
            .map(|(id, p)| (*id, p.clone()))
            .collect();
        self.lsp
            .sent
            .retain(|id, _| self.state.paths.contains_key(id));
        for (pane, path) in panes {
            let generation = self.lsp.problems.get(&path).map_or(0, |(_, _, g)| *g);
            if self.lsp.sent.get(&pane) == Some(&(path.clone(), generation)) {
                continue;
            }
            // The pane must show the document before positions can be converted.
            let Some(doc) = self.docs.get(&path) else {
                continue;
            };
            if !self
                .panes
                .get(pane)
                .and_then(|p| p.doc())
                .is_some_and(|d| Rc::ptr_eq(d, &doc))
            {
                continue;
            }
            let diags = match self.lsp.problems.get(&path) {
                Some((enc, raw, _)) => convert(doc.borrow().text(), *enc, raw),
                None => Vec::new(),
            };
            self.send_to(pane, PaneMsg::Diagnostics(Arc::new(diags)));
            self.lsp.sent.insert(pane, (path, generation));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_core::model::diagnostic::Severity;
    use hefest_lsp::Pos;

    #[test]
    fn converts_positions_and_sorts() {
        let text = ropey::Rope::from_str("aé😀b\nsecond\n");
        let raw = |line, start, end, sev| RawDiagnostic {
            start: Pos {
                line,
                character: start,
            },
            end: Pos {
                line,
                character: end,
            },
            severity: sev,
            message: "m".into(),
            source: None,
            code: None,
        };
        let out = convert(
            &text,
            Encoding::Utf16,
            &[
                raw(1, 0, 6, Severity::Warning),
                raw(0, 2, 4, Severity::Error),
                raw(9, 0, 1, Severity::Hint),
            ],
        );
        assert_eq!(out[0].start, (0, 2));
        assert_eq!(
            out[0].end,
            (0, 3),
            "the emoji is two UTF-16 units, one char"
        );
        assert_eq!(out[1].start, (1, 0));
        // Past the last line: clamped to it (the empty line after the final newline).
        assert_eq!(out[2].start, (2, 0));
    }
}
