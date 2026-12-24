//! The second brain in the app: loads and indexes the notes (the project's
//! `.hefest/brain/` and the global `~/.hefest/brain/`) in the background, serves the brain
//! pane, makes a project brain on request, and gives Claude Code the brain's MCP tools.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use hefest_brain::store::{self, Dirs};
use hefest_brain::{Brain, Embedder, Query};
use hefest_core::model::note::{Kind, Note, Scope, slug};
use hefest_core::{Action, PaneId, PaneKind, StatusLevel};
use hefest_ui::{BrainRequest, PaneMsg};

use super::App;
use crate::services::AppMsg;

#[derive(Debug, Default)]
pub(crate) struct BrainState {
    /// The global brain folder (none: the brain is off).
    pub global: Option<PathBuf>,
    /// Where models are cached (the `fastembed` feature).
    pub data_dir: PathBuf,
    pub brain: Option<Arc<Brain>>,
    pub embedder: Arc<OnceLock<Arc<dyn Embedder>>>,
    pub stale: HashMap<String, Vec<String>>,
    pub error: Option<String>,
    /// Open and changed files (repo-relative), to rank notes about them first.
    pub open: Vec<String>,
    pub changed: Vec<String>,
    loading: bool,
    again: bool,
}

impl App {
    /// Turns the brain on: global notes in `global`, models cached in `data_dir`.
    pub fn set_brain_dir(&mut self, global: PathBuf, data_dir: PathBuf) {
        self.brain.global = Some(global);
        self.brain.data_dir = data_dir;
    }

    pub(super) fn brain_dirs(&self) -> Option<Dirs> {
        self.brain_dirs_of(self.index.root())
    }

    /// For work in `root`, which may be another worktree or repository.
    pub(super) fn brain_dirs_of(&self, root: &Path) -> Option<Dirs> {
        let global = self.brain.global.as_ref()?;
        Some(Dirs::new(Some(root), global))
    }

    /// For Claude Code: an `--mcp-config` file that starts `hefest mcp` for `root`.
    pub(super) fn mcp_config(&self, root: &Path) -> Option<PathBuf> {
        if !self.state.config.brain.mcp || self.brain.global.is_none() {
            return None;
        }
        let dir = self.agents.dir.as_ref()?;
        let exe = std::env::current_exe().ok()?;
        let path = dir.join(format!("mcp-{}.json", store::project_key(root)));
        let json = hefest_brain::mcp::client_config(&exe, root).to_string();
        std::fs::create_dir_all(dir)
            .and_then(|()| std::fs::write(&path, json))
            .map_err(|e| tracing::warn!("brain: cannot write the MCP config: {e}"))
            .ok()?;
        Some(path)
    }

    /// Reads and indexes the notes again (in the background).
    pub(super) fn load_brain(&mut self) {
        let Some(dirs) = self.brain_dirs() else {
            return;
        };
        if self.brain.loading {
            self.brain.again = true;
            return;
        }
        self.brain.loading = true;
        let data = self.brain.data_dir.clone();
        let embedder = self.brain.embedder.clone();
        let root = self.index.root().to_path_buf();
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let e = embedder
                .get_or_init(|| hefest_brain::default_embedder(&data))
                .clone();
            let result = hefest_brain::load(&dirs, e).map(Arc::new);
            let stale = result
                .as_ref()
                .map(|b| b.staleness(&root))
                .unwrap_or_default();
            let _ = tx.send(AppMsg::BrainLoaded {
                root,
                result,
                stale,
            });
        });
    }

    pub(super) fn brain_loaded(
        &mut self,
        root: PathBuf,
        result: Result<Arc<Brain>, String>,
        stale: HashMap<String, Vec<String>>,
    ) {
        self.brain.loading = false;
        if root != self.index.root() {
            // Loaded for a folder no longer open.
            self.load_brain();
            return;
        }
        match result {
            Ok(b) => {
                self.brain.brain = Some(b);
                self.brain.error = None;
            }
            Err(e) => {
                tracing::warn!("brain: {e}");
                self.brain.error = Some(format!("The notes could not be indexed: {e}"));
            }
        }
        self.brain.stale = stale;
        if std::mem::take(&mut self.brain.again) {
            self.load_brain();
        }
        for p in self.brain_panes() {
            self.send_brain(p);
        }
    }

    fn brain_panes(&self) -> Vec<PaneId> {
        self.state
            .panes
            .iter()
            .filter(|(_, k)| **k == PaneKind::Brain)
            .map(|(id, _)| *id)
            .collect()
    }

    fn send_brain(&mut self, pane: PaneId) {
        let notes = self
            .brain
            .brain
            .as_ref()
            .map(|b| b.notes.clone())
            .unwrap_or_default();
        // No project brain yet: say how to make one.
        let error = self.brain.error.clone().or_else(|| {
            self.brain_dirs()
                .filter(|d| d.project().is_none())
                .map(|_| {
                    "This folder has no brain yet; notes go to the global brain. Run \"Brain: create a brain for this folder\" to keep notes with the code.".to_string()
                })
        });
        let msg = PaneMsg::Brain {
            notes,
            stale: self.brain.stale.clone(),
            error,
        };
        self.send_to(pane, msg);
    }

    /// Open files, for retrieval (cheap: called after every update).
    pub(super) fn track_open_files(&mut self) {
        let mut open: Vec<String> = self
            .docs
            .paths()
            .iter()
            .filter_map(|p| self.index.rel(p))
            .collect();
        open.sort();
        if self.brain.open != open {
            self.brain.open = open;
        }
    }

    /// Changed files, for retrieval (from git status).
    pub(super) fn track_changed_files(&mut self, changed: Vec<String>) {
        self.brain.changed = changed;
    }

    /// Whether `rel` (a changed path) holds notes: they are re-read.
    pub(super) fn brain_path_changed(&mut self, rel: &str) {
        let r = rel.replace('\\', "/");
        if r.starts_with(".hefest/brain/") && r.ends_with(".md") {
            self.load_brain();
        }
    }

    fn query(&self, text: &str, limit: usize) -> Query {
        Query {
            text: text.to_string(),
            open_files: self.brain.open.clone(),
            changed_files: self.brain.changed.clone(),
            limit,
            ..Query::default()
        }
    }

    pub(super) fn brain_request(&mut self, pane: PaneId, req: BrainRequest) {
        match req {
            BrainRequest::Refresh => {
                self.send_brain(pane);
                self.load_brain();
            }
            BrainRequest::Search(query) => {
                let hits = self
                    .brain
                    .brain
                    .clone()
                    .map(|b| {
                        b.retrieve(&self.query(&query, 30))
                            .into_iter()
                            .map(|h| (b.notes[h.ix].id.clone(), h.why))
                            .collect()
                    })
                    .unwrap_or_default();
                self.send_to(pane, PaneMsg::BrainHits { query, hits });
            }
            BrainRequest::Open(path) => self.dispatch(Action::OpenFile { path, line: None }),
            BrainRequest::New(text) => {
                let (kind, title) = hefest_ui::panes::parse_new(&text);
                self.new_note(kind, &title, "", Vec::new());
            }
            BrainRequest::Move { id, to } => {
                let (Some(dirs), Some(b)) = (self.brain_dirs(), self.brain.brain.clone()) else {
                    return;
                };
                let Some(note) = b.get(&id).cloned() else {
                    return;
                };
                match store::move_to(&dirs, &note, to) {
                    Ok(n) => {
                        let where_ = if to == Scope::Global {
                            "global"
                        } else {
                            "this project's"
                        };
                        self.set_status(
                            format!("Moved to {where_} notes: {}", n.title()),
                            StatusLevel::Info,
                        );
                        self.load_brain();
                    }
                    Err(e) => self.set_status(format!("Brain: {e}"), StatusLevel::Error),
                }
            }
            BrainRequest::Delete { id } => {
                let Some(note) = self.brain.brain.as_ref().and_then(|b| b.get(&id).cloned()) else {
                    return;
                };
                match store::delete(&note) {
                    Ok(()) => {
                        self.set_status(format!("Deleted: {}", note.title()), StatusLevel::Info);
                        self.load_brain();
                    }
                    Err(e) => self.set_status(format!("Brain: {e}"), StatusLevel::Error),
                }
            }
            BrainRequest::CopyPack(query) => self.copy_pack(&query),
        }
    }

    /// `Brain: create a brain for this folder`: `.hefest/brain/`, plus `.mcp.json` and a
    /// `CLAUDE.md` section so every Claude Code in this folder uses it.
    pub(super) fn create_brain(&mut self) {
        let root = self.index.root().to_path_buf();
        // `hefest` when that is this program on PATH (the file is shared with the team),
        // else the full path.
        let exe = std::env::current_exe().ok();
        let on_path = hefest_sys::shells::which("hefest")
            .zip(exe.as_ref())
            .is_some_and(|(a, b)| std::fs::canonicalize(a).ok() == std::fs::canonicalize(b).ok());
        let command = match (&exe, on_path) {
            (Some(e), false) => e.display().to_string(),
            _ => "hefest".to_string(),
        };
        match store::create_project_brain(&root, &command) {
            Ok(c) if c.changed.is_empty() => {
                self.set_status("This folder already has a brain", StatusLevel::Info);
            }
            Ok(c) => {
                self.set_status(
                    format!(
                        "Brain created in .hefest/brain/ (changed: {}). Claude Code started here now uses it.",
                        c.changed.join(", ")
                    ),
                    StatusLevel::Info,
                );
                self.load_brain();
                self.refresh_folder();
            }
            Err(e) => self.set_status(format!("Brain: {e}"), StatusLevel::Error),
        }
    }

    /// Writes a new note (in the project's brain, else the global one) and opens it.
    fn new_note(&mut self, kind: Kind, title: &str, body: &str, links: Vec<String>) {
        let Some(dirs) = self.brain_dirs() else {
            self.set_status("The brain is off", StatusLevel::Warn);
            return;
        };
        let scope = if dirs.project().is_some() {
            Scope::Repo
        } else {
            Scope::Global
        };
        let mut note = Note::new(&slug(title), kind, scope, title, body);
        note.created = Some(hefest_brain::clock::today());
        note.links = links;
        note.author = Some("you".into());
        match store::save(&dirs, &mut note) {
            Ok(()) => {
                let path = note.path.clone();
                self.dispatch(Action::OpenFile { path, line: None });
                let where_ = if scope == Scope::Global {
                    "the global brain (this folder has none)"
                } else {
                    "this project's brain"
                };
                self.set_status(format!("New note in {where_}"), StatusLevel::Info);
                self.load_brain();
            }
            Err(e) => self.set_status(format!("Brain: {e}"), StatusLevel::Error),
        }
    }

    fn copy_pack(&mut self, query: &str) {
        let Some(b) = self.brain.brain.clone() else {
            self.set_status("The brain is still loading", StatusLevel::Info);
            return;
        };
        let pack = b.pack(
            &self.query(query, 8),
            self.state.config.brain.budget_tokens.max(200),
        );
        if pack.notes.is_empty() {
            self.set_status("No notes are relevant here", StatusLevel::Info);
            return;
        }
        self.clipboard.0.borrow_mut().set(hefest_editor::Yank {
            text: pack.text,
            linewise: false,
        });
        self.set_status(
            format!(
                "Copied {} notes ({} tokens): paste them into the agent",
                pack.notes.len(),
                pack.tokens
            ),
            StatusLevel::Info,
        );
    }

    /// The notes relevant to the focused file or selection, to the clipboard.
    pub(super) fn copy_brain_context(&mut self) {
        let from = self.state.focused();
        let att = self.panes.get(from).and_then(|p| p.attachment());
        let mut query = String::new();
        if let Some(a) = att {
            if let Some(p) = a.path.as_ref().and_then(|p| self.index.rel(p)) {
                query.push_str(&p.replace(['/', '.', '_', '-'], " "));
                query.push(' ');
            }
            if let Some(t) = a.text {
                query.push_str(&t.chars().take(2000).collect::<String>());
            }
        }
        if query.trim().is_empty() {
            query = self.brain.changed.join(" ");
        }
        self.copy_pack(&query);
    }

    /// A note from the selection (or the file and line), opened to finish writing.
    pub(super) fn note_from_selection(&mut self) {
        let from = self.state.focused();
        let att = self.panes.get(from).and_then(|p| p.attachment());
        let Some(a) = att else {
            self.new_note(Kind::Note, "New note", "", Vec::new());
            return;
        };
        let rel = a.path.as_ref().and_then(|p| self.index.rel(p));
        let mut links = Vec::new();
        if let Some(r) = &rel {
            links.push(match a.lines {
                Some((s, _)) => format!("{r}:{}", s + 1),
                None => r.clone(),
            });
        }
        let name = rel
            .as_deref()
            .and_then(|r| r.rsplit('/').next())
            .unwrap_or("this code")
            .to_string();
        let body = match a.text {
            Some(t) => {
                let lang = a
                    .path
                    .as_ref()
                    .and_then(|p| p.extension())
                    .map(|e| e.to_string_lossy().into_owned())
                    .unwrap_or_default();
                format!(
                    "What to know, and why:\n\n```{lang}\n{}\n```\n",
                    t.trim_end_matches('\n')
                )
            }
            None => "What to know, and why:\n".to_string(),
        };
        self.new_note(Kind::Note, &format!("About {name}"), &body, links);
    }
}
