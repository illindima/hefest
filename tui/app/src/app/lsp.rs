//! Language servers for the open files: one per server program in the workspace, started
//! when the first file it checks opens; a file may have several (`hefest_lsp::servers`). Documents are kept in step after every update
//! (full text), saves are announced (rust-analyzer runs `cargo check` then), and the
//! problems servers publish go to the editors showing those files.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use hefest_core::PaneId;
use hefest_core::config::lsp::{language_id, language_key};
use hefest_core::model::diagnostic::Diagnostic;
use hefest_editor::complete::{Accepted, Ask};
use hefest_editor::document::Indent;
use hefest_editor::{DocId, Selection};
use hefest_lsp::client::OnEvent;
use hefest_lsp::position::{char_col, unit_col};
use hefest_lsp::servers::{self, Fix, Launch};
use hefest_lsp::{Answer, Client, Encoding, Event, Pos, RawDiagnostic};
use hefest_sys::files::SMALL;
use hefest_tui_state::StatusLevel;
use hefest_tui_view::PaneMsg;

use super::App;
use super::assist::{Of, Offered};
use super::nav::{Definition, Location};
use crate::services::AppMsg;

/// Larger documents are not sent to servers.
const MAX_BYTES: usize = 8 * 1024 * 1024;

/// How long a server has to say where a name is defined before the files are searched.
const DEFINITION_TIME: Duration = Duration::from_secs(5);
/// How long formatting may hold up a save, and how long it may take when asked for.
const SAVE_TIME: Duration = Duration::from_secs(3);
const REWRITE_TIME: Duration = Duration::from_secs(20);

/// Starts a server: the real one runs a program; tests connect a fake.
pub type Connect = Box<dyn Fn(&Launch, &Path, OnEvent) -> io::Result<Client>>;

/// An open document.
struct Open {
    /// The servers it went to, and the version they have.
    servers: Vec<String>,
    version: u64,
    formatter: Option<String>,
    fixer: Option<(String, Fix)>,
}

#[derive(Default)]
struct Problems {
    /// As each server sent them.
    by_server: BTreeMap<String, (Encoding, Vec<RawDiagnostic>)>,
    /// When they changed.
    generation: u64,
}

/// What to do once a file is rewritten.
pub(super) enum Then {
    Tell,
    /// Save it, then close this pane.
    Save {
        close: Option<PaneId>,
    },
}

/// A request a server has not answered yet.
pub(super) enum Asked {
    Definition {
        word: String,
        here: Location,
        lookup: u64,
        /// How many servers are still thinking about it.
        left: Rc<Cell<usize>>,
    },
    Rewrite {
        id: DocId,
        version: u64,
        then: Then,
        fix: bool,
    },
    Suggestions {
        pane: PaneId,
        server: String,
        ask: Ask,
        /// The line it was asked in, as it was.
        line: String,
    },
    /// About a suggestion of a list, which may be in the text already.
    More {
        of: Of,
        id: usize,
        done: Option<Accepted>,
    },
    Info {
        pane: PaneId,
        at: usize,
        by_key: bool,
        left: Rc<Cell<usize>>,
    },
}

struct Server {
    client: Client,
    /// The program's name, for messages.
    name: String,
}

#[derive(Default)]
pub struct Lsp {
    /// Running servers by program and arguments (several languages may share one).
    servers: HashMap<String, Server>,
    /// What has no server to run (told once), and servers that failed.
    skipped: HashSet<String>,
    open: HashMap<PathBuf, Open>,
    problems: HashMap<PathBuf, Problems>,
    generation: u64,
    asked: HashMap<u64, Asked>,
    token: u64,
    /// What each editor pane was last sent: its file and that file's generation.
    sent: HashMap<PaneId, (PathBuf, u64)>,
    /// What each editor pane knows of its servers: whether to suggest, and their signs.
    tuned: HashMap<PaneId, (bool, String)>,
    pub(super) offered: Offered,
    /// The folders something was not started for because they are not trusted.
    pub(super) held: BTreeSet<PathBuf>,
    /// Counts the resets: what servers from before one still say is dropped.
    run: u64,
    connect: Option<Connect>,
    /// Where the source is kept that only a server has.
    pub(super) sources: Option<PathBuf>,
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

    /// The running servers of an open file.
    fn of(&self, path: &Path) -> impl Iterator<Item = &Server> {
        let ids = self.open.get(path).into_iter().flat_map(|o| &o.servers);
        ids.filter_map(|id| self.servers.get(id))
    }

    /// The ids of a file's servers that can do something.
    pub(super) fn ids(&self, path: &Path, can: impl Fn(&Client) -> bool) -> Vec<String> {
        let ids = self.open.get(path).into_iter().flat_map(|o| &o.servers);
        let able = ids.filter(|id| self.client(id).is_some_and(&can));
        able.cloned().collect()
    }

    /// A pane is gone; another one may get its id.
    pub(super) fn forget_pane(&mut self, pane: PaneId) {
        self.tuned.remove(&pane);
        self.sent.remove(&pane);
    }

    pub(super) fn client(&self, id: &str) -> Option<&Client> {
        self.servers.get(id).map(|s| &s.client)
    }

    /// Forgets everything (a new workspace); servers stop as their clients drop.
    pub fn reset(&mut self) {
        let connect = self.connect.take();
        let sources = self.sources.take();
        *self = Lsp {
            connect,
            sources,
            // Late answers must not be taken for new ones.
            token: self.token,
            run: self.run + 1,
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
        let mut seen = HashSet::new();
        let docs: Vec<_> = self.docs.all().cloned().collect();
        for doc in docs {
            let d = doc.borrow();
            let (Some(path), Some(lang)) = (d.path.clone(), d.lang) else {
                continue;
            };
            // Each folder has servers of its own.
            let root = match self.index.places().of(&path) {
                Some(place) if d.text().len_bytes() <= MAX_BYTES => place.path.clone(),
                _ => continue,
            };
            seen.insert(path.clone());
            let version = d.version();
            let lsp_version = i64::try_from(version).unwrap_or(i64::MAX);
            if let Some(open) = self.lsp.open.get_mut(&path) {
                if open.version != version {
                    open.version = version;
                    let text = d.text().to_string();
                    for s in open
                        .servers
                        .iter()
                        .filter_map(|id| self.lsp.servers.get(id))
                    {
                        s.client.change(&path, lsp_version, &text);
                    }
                }
                continue;
            }
            let key = language_key(lang.name());
            let text = d.text().to_string();
            drop(d);
            let testing = self.lsp.connect.is_some();
            let plan = servers::plan(
                &self.state.config.lsp,
                &self.state.plugins,
                &key,
                &path,
                &|program| {
                    if testing {
                        return Some(PathBuf::from(program));
                    }
                    hefest_sys::shells::which(program)
                },
                &root,
                self.trusts.yes(&root),
            );
            let plan = match root == self.index.root() {
                true => plan,
                false => plan.for_folder(&root),
            };
            if plan.held {
                self.lsp.held.insert(root.clone());
            }
            for m in plan.missing {
                if self.lsp.skipped.insert(m.what) {
                    self.set_status(m.text, StatusLevel::Info);
                }
            }
            let mut ids = Vec::new();
            for launch in plan.servers {
                if self.start_server(&launch, &root)
                    && let Some(s) = self.lsp.servers.get(&launch.id)
                {
                    s.client.open(&path, language_id(&key), lsp_version, &text);
                    ids.push(launch.id);
                }
            }
            let open = Open {
                servers: ids,
                version,
                formatter: plan.formatter,
                fixer: plan.fixer,
            };
            self.lsp.open.insert(path, open);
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
            if let Some(open) = self.lsp.open.remove(&path) {
                for s in open
                    .servers
                    .iter()
                    .filter_map(|id| self.lsp.servers.get(id))
                {
                    s.client.close(&path);
                }
            }
            self.lsp.problems.remove(&path);
        }
        self.push_problems();
        self.tune_typing();
        self.ask_trust_if_needed();
    }

    /// Lets editors know what their files' servers can do.
    fn tune_typing(&mut self) {
        let auto = self.state.config.editor.suggest;
        let panes: Vec<_> = self.state.paths.clone().into_iter().collect();
        self.lsp
            .tuned
            .retain(|id, _| self.state.paths.contains_key(id));
        for (pane, path) in panes {
            let able = self.lsp.of(&path).filter(|s| s.client.can_complete());
            let signs: String = able.map(|s| s.client.triggers()).collect();
            let now = (auto, signs);
            if self.lsp.tuned.get(&pane) != Some(&now) {
                self.lsp.tuned.insert(pane, now.clone());
                let (auto, signs) = now;
                self.send_to(pane, PaneMsg::Typing { auto, signs });
            }
        }
    }

    /// Whether the server runs, now if not before.
    fn start_server(&mut self, launch: &Launch, root: &Path) -> bool {
        if self.lsp.servers.contains_key(&launch.id) {
            return true;
        }
        if self.lsp.skipped.contains(&launch.id) {
            return false;
        }
        let tx = self.msg_tx.clone();
        let (server_id, run) = (launch.id.clone(), self.lsp.run);
        let on_event: OnEvent = Box::new(move |event| {
            let _ = tx.send(AppMsg::Lsp {
                run,
                server: server_id.clone(),
                event,
            });
        });
        let started = match &self.lsp.connect {
            Some(connect) => connect(launch, root, on_event),
            None => Client::spawn(launch, root, on_event),
        };
        match started {
            Ok(client) => {
                if let Some(dir) = &self.lsp.sources {
                    client.keep_sources(dir.clone());
                }
                let name = launch.name.clone();
                self.lsp
                    .servers
                    .insert(launch.id.clone(), Server { client, name });
                true
            }
            Err(e) => {
                self.lsp.skipped.insert(launch.id.clone());
                self.set_status(
                    format!("Could not start {}: {e}", launch.name),
                    StatusLevel::Warn,
                );
                false
            }
        }
    }

    /// A save reached the disk: servers that check on save (rust-analyzer) do it now.
    pub(super) fn lsp_saved(&mut self, path: &Path) {
        for s in self.lsp.of(path) {
            s.client.save(path);
        }
    }

    pub(super) fn on_lsp(&mut self, run: u64, server: String, event: Event) {
        if run != self.lsp.run {
            return;
        }
        match event {
            Event::Answered { token, answer } => self.on_answer(token, answer),
            Event::Diagnostics {
                path,
                encoding,
                items,
                ..
            } => {
                self.lsp.generation += 1;
                // An empty list is kept too: editors showing the file clear it.
                let problems = self.lsp.problems.entry(path).or_default();
                problems.generation = self.lsp.generation;
                problems.by_server.insert(server, (encoding, items));
                self.push_problems();
            }
            Event::Exited(why) => {
                let Some(s) = self.lsp.servers.remove(&server) else {
                    return;
                };
                for problems in self.lsp.problems.values_mut() {
                    if problems.by_server.remove(&server).is_some() {
                        self.lsp.generation += 1;
                        problems.generation = self.lsp.generation;
                    }
                }
                self.lsp.skipped.insert(server);
                self.set_status(format!("{}: {why}", s.name), StatusLevel::Warn);
                self.push_problems();
            }
        }
    }

    // ---- requests ----------------------------------------------------------------------

    /// Remembers a request; it counts as failed after `time`.
    pub(super) fn asking(&mut self, asked: Asked, time: Duration) -> u64 {
        self.lsp.token += 1;
        let token = self.lsp.token;
        self.lsp.asked.insert(token, asked);
        let tx = self.msg_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(time).await;
            let _ = tx.send(AppMsg::LspLate(token));
        });
        token
    }

    pub(super) fn lsp_late(&mut self, token: u64) {
        self.on_answer(token, Answer::Failed("it takes too long".into()));
    }

    /// Asks a server where `word` at `here` is defined. `false` when none can tell.
    pub(super) fn ask_definition(&mut self, word: &str, here: &Location) -> bool {
        self.sync_lsp();
        let Some(doc) = self.docs.get(&here.path) else {
            return false;
        };
        let line = {
            let doc = doc.borrow();
            let text = doc.text();
            (here.line < text.len_lines()).then(|| text.line(here.line).to_string())
        };
        let ids: Vec<String> = self.lsp.open.get(&here.path).map_or(Vec::new(), |o| {
            let can = |id: &&String| {
                self.lsp
                    .servers
                    .get(*id)
                    .is_some_and(|s| s.client.can_define())
            };
            o.servers.iter().filter(can).cloned().collect()
        });
        let (Some(line), false) = (line, ids.is_empty()) else {
            return false;
        };
        let lookup = self.current_lookup();
        // The first place anyone names is taken; the search is for when nobody does.
        let left = Rc::new(Cell::new(ids.len()));
        for id in ids {
            let asked = Asked::Definition {
                word: word.to_string(),
                here: here.clone(),
                lookup,
                left: left.clone(),
            };
            let token = self.asking(asked, DEFINITION_TIME);
            if let Some(s) = self.lsp.servers.get(&id) {
                let at = Pos {
                    line: u32::try_from(here.line).unwrap_or(u32::MAX),
                    character: unit_col(&line, here.col, s.client.encoding()),
                };
                s.client.define(token, &here.path, at);
            }
        }
        true
    }

    /// The command: format the focused file, or fix it.
    pub(super) fn rewrite_file(&mut self, fix: bool) {
        let pane = self.panes.get(self.state.focused());
        let doc = pane.and_then(|p| p.doc()).map(|d| d.borrow().id);
        let Some(id) = doc else {
            self.set_status("Open a file first", StatusLevel::Info);
            return;
        };
        if !self.ask_rewrite(id, fix, Then::Tell) {
            let text = if fix {
                "No linter here fixes this file (ESLint, Ruff)"
            } else {
                "Nothing here formats this file: no Prettier or Ruff in the project, and no \
                 language server that does (or it is still starting)"
            };
            self.set_status(text, StatusLevel::Info);
        }
    }

    /// Asks for the file formatted or fixed. `false` when nothing does that.
    pub(super) fn ask_rewrite(&mut self, id: DocId, fix: bool, then: Then) -> bool {
        self.sync_lsp();
        let Some(doc) = self.docs.by_id(id) else {
            return false;
        };
        let (path, version, indent, lines) = {
            let d = doc.borrow();
            let Some(path) = d.path.clone() else {
                return false;
            };
            (path, d.version(), d.indent, d.text().len_lines())
        };
        let Some(open) = self.lsp.open.get(&path) else {
            return false;
        };
        let how = open.fixer.as_ref().filter(|_| fix);
        let named = match how {
            Some((id, _)) => Some(id),
            None => open.formatter.as_ref().filter(|_| !fix),
        };
        let how = how.map(|(_, how)| how.clone());
        let server = named
            .filter(|id| self.lsp.servers.contains_key(*id))
            .or_else(|| {
                let can = |id: &&String| {
                    let server = self.lsp.servers.get(*id);
                    server.is_some_and(|s| s.client.can_format())
                };
                open.servers.iter().find(can).filter(|_| !fix)
            });
        let Some(server) = server.cloned() else {
            return false;
        };
        let time = match then {
            Then::Tell => REWRITE_TIME,
            Then::Save { .. } => SAVE_TIME,
        };
        let token = self.asking(
            Asked::Rewrite {
                id,
                version,
                then,
                fix,
            },
            time,
        );
        if let Some(s) = self.lsp.servers.get(&server) {
            if let Some(how) = &how {
                s.client.fix(token, &path, how, lines);
            } else {
                let (size, spaces) = match indent {
                    Indent::Tabs => (4, false),
                    Indent::Spaces(n) => (usize::from(n), true),
                };
                s.client.format(token, &path, size, spaces);
            }
        }
        true
    }

    fn on_answer(&mut self, token: u64, answer: Answer) {
        match self.lsp.asked.remove(&token) {
            Some(Asked::Definition {
                word,
                here,
                lookup,
                left,
            }) => {
                left.set(left.get().saturating_sub(1));
                if lookup != self.current_lookup() {
                    return;
                }
                match answer {
                    Answer::Places(encoding, places) if !places.is_empty() => {
                        self.show_places(word, here, encoding, places);
                    }
                    _ if left.get() == 0 => self.search_definition(word, Some(here)),
                    _ => {}
                }
            }
            Some(Asked::Rewrite {
                id,
                version,
                then,
                fix,
            }) => {
                let done = self.rewrite(id, version, answer, fix);
                match then {
                    Then::Tell => {
                        let (text, level) = match done {
                            Ok(text) => (text, StatusLevel::Info),
                            Err(text) => (text, StatusLevel::Warn),
                        };
                        self.set_status(text, level);
                    }
                    // What cannot be formatted (half-written code) is still saved.
                    Then::Save { close } => self.save_now(id, close),
                }
            }
            Some(Asked::Suggestions {
                pane,
                server,
                ask,
                line,
            }) => self.on_suggestions(pane, server, ask, &line, answer),
            Some(Asked::More { of, id, done }) => self.on_more(of, id, done, answer),
            Some(Asked::Info {
                pane,
                at,
                by_key,
                left,
            }) => self.on_info(pane, at, by_key, &left, answer),
            None => {}
        }
    }

    /// Puts a server's edits into the document. What to tell.
    fn rewrite(
        &mut self,
        id: DocId,
        version: u64,
        answer: Answer,
        fix: bool,
    ) -> Result<String, String> {
        let verb = if fix { "fix" } else { "format" };
        let gone = || format!("Could not {verb}: the file was closed");
        let doc = self.docs.by_id(id).ok_or_else(gone)?;
        let mut doc = doc.borrow_mut();
        let name = doc.display_name();
        let failed = |why: &str| Err(format!("Could not {verb} {name}: {why}"));
        let (encoding, edits) = match answer {
            Answer::Edits(encoding, edits) => (encoding, edits),
            Answer::Failed(why) => return failed(&why),
            _ => return failed("the server's answer makes no sense"),
        };
        if doc.version() != version {
            return failed("it was edited meanwhile");
        }
        let old = doc.text().to_string();
        let Some(new) = hefest_lsp::edits::apply(&old, &edits, encoding) else {
            return failed("the server's edits overlap");
        };
        let changes = hefest_diff::edits(&old, &new);
        let Some(first) = changes.first().map(|(chars, _)| chars.start) else {
            return Ok(if fix {
                format!("Nothing to fix in {name}")
            } else {
                format!("{name} is formatted already")
            });
        };
        doc.rewrite(changes, Selection::point(first));
        Ok(format!(
            "{} {name}",
            if fix { "Fixed" } else { "Formatted" }
        ))
    }

    /// Definitions a server named, with the lines they are on.
    fn show_places(
        &mut self,
        word: String,
        here: Location,
        encoding: Encoding,
        mut places: Vec<(PathBuf, Pos)>,
    ) {
        let folders = self.index.places().clone();
        let all = folders.all();
        places.retain(|(p, _)| all.iter().any(|f| !hefest_lsp::uri::elsewhere(p, &f.path)));
        // Open files as they are now; the rest from disk.
        let open: HashMap<PathBuf, String> = places
            .iter()
            .filter_map(|(p, _)| Some((p.clone(), self.docs.get(p)?.borrow().text().to_string())))
            .collect();
        let (tx, generation) = (self.msg_tx.clone(), self.current_lookup());
        tokio::task::spawn_blocking(move || {
            let defs = places
                .into_iter()
                .map(|(path, pos)| {
                    let text = open.get(&path).cloned();
                    let text = text.or_else(|| hefest_sys::files::read_text(&path, SMALL).ok());
                    let text = text.unwrap_or_default();
                    let line = text.lines().nth(pos.line as usize).unwrap_or_default();
                    let col = char_col(line, pos.character, encoding);
                    let byte = line.char_indices().nth(col).map_or(line.len(), |(i, _)| i);
                    let indent = line.len() - line.trim_start().len();
                    let shown = line.trim().to_string();
                    let start = byte.saturating_sub(indent).min(shown.len());
                    let name = shown[start..].starts_with(&word);
                    Definition {
                        rel: folders.show(&path),
                        at: Location {
                            path,
                            line: pos.line as usize,
                            col,
                        },
                        name: start..if name { start + word.len() } else { start },
                        text: shown,
                    }
                })
                .collect();
            let _ = tx.send(AppMsg::Definitions {
                generation,
                word,
                from: Some(here),
                defs,
            });
        });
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
            let generation = self.lsp.problems.get(&path).map_or(0, |p| p.generation);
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
            let diags = self.lsp.problems.get(&path).map_or(Vec::new(), |p| {
                let doc = doc.borrow();
                let each = p.by_server.values();
                let mut all: Vec<Diagnostic> = each
                    .flat_map(|(enc, raw)| convert(doc.text(), *enc, raw))
                    .collect();
                all.sort_by_key(|d| (d.start, d.severity));
                all
            });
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
