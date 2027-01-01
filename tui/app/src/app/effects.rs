//! Running the reducer's effects: spawning and dropping panes, files, searches, saves.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hefest_core::config::FilesShown;
use hefest_core::model::find::SearchQuery;
use hefest_core::model::offer::Offers;
use hefest_core::{PaneId, PaneKind};
use hefest_editor::DocId;
use hefest_tui_state::{Action, Effect, StatusLevel};
use hefest_tui_view::{Finder, PaneMsg, PaneOutcome};

use crate::services::{self, AppMsg};
use hefest_sys::files::change_settings;

use super::lsp::Then;
use super::{App, MAX_SEARCH_HITS, load_layout, save_layout, status};

/// A second quit within this window discards unsaved changes.
const QUIT_CONFIRM: Duration = Duration::from_secs(3);

impl App {
    pub(super) fn run_effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::SpawnPane { id, kind } => {
                    self.panes.spawn(id, kind);
                    if kind == PaneKind::Terminal {
                        self.start_terminal(id);
                    }
                    if kind == PaneKind::Agent {
                        self.start_agent(id);
                    }
                    if kind == PaneKind::Worktrees {
                        self.show_trees();
                        self.look_at_trees();
                    }
                    if kind == PaneKind::Tickets {
                        self.show_tickets();
                        self.look_at_tickets();
                    }
                    if kind == PaneKind::FileTree {
                        self.send_to(id, PaneMsg::Shown(self.state.config.files));
                    }
                    if self.indexed && matches!(kind, PaneKind::FileTree | PaneKind::Search) {
                        self.send_to(id, PaneMsg::Index(self.index.clone()));
                    }
                    if matches!(kind, PaneKind::Git | PaneKind::Log) && self.git.discovered {
                        let info = self.git_info();
                        if info.is_some() || self.git.repo.is_none() {
                            self.send_to(id, PaneMsg::GitStatus(info));
                        }
                        // Lines are only counted where they are shown.
                        if kind == PaneKind::Git {
                            self.git_unsure();
                        }
                    }
                }
                Effect::DropPane(id) | Effect::LeavePane(id) => {
                    if matches!(effect, Effect::DropPane(_)) {
                        self.panes.close_pane(id);
                    } else {
                        self.panes.drop_pane(id);
                    }
                    self.forget_agent(id);
                    self.forget_pane(id);
                    self.forget_preview(id);
                    self.tree_files.remove(&id);
                    self.lsp.forget_pane(id);
                    self.terminals_since.remove(&id);
                    if let Some((_, cancel)) = self.searches.remove(&id) {
                        cancel.store(true, Ordering::Relaxed);
                    }
                }
                Effect::OpenInPane { pane, path, line } => {
                    // The tree shows it again, even if it was in front already.
                    if let Some(tree) = self.file_tree() {
                        self.tree_files.remove(&tree);
                    }
                    self.open_in_pane(pane, path, line);
                }
                Effect::OpenFindInFiles(req) => self.open_find(req),
                Effect::FindUsages => self.find_usages(),
                Effect::GotoDefinition => self.goto_definition(false),
                Effect::PeekDefinition => self.goto_definition(true),
                Effect::GotoOtherSide => self.goto_other_side(),
                Effect::RestartServers => {
                    self.lsp.reset();
                    self.state.offers = Offers::default();
                    self.set_status("The language servers start again", StatusLevel::Info);
                }
                Effect::FilesShown(what) => self.keep_files_shown(what),
                Effect::AnswerOffer(answer) => self.answer_offer(answer),
                Effect::RewriteFile { fix } => self.rewrite_file(fix),
                Effect::Task(what) => self.find_tasks(what),
                Effect::StartTask(task) => self.start_task(task),
                Effect::RunAgain(pane) => self.run_again(pane),
                Effect::KeepAwake => self.keep_awake_setting(),
                Effect::Theme => self.keep_theme(),
                Effect::AttachToAgent => self.attach_to_agent(),
                Effect::AgentRenamed(pane) => self.agent_renamed(pane),
                Effect::StopAgent(id) => self.stop_agent(id),
                Effect::AnswerAgent(request, answer) => self.answer_agent(&request, answer),
                Effect::AnswerHere(request, answer) => self.answer_here(&request, answer),
                Effect::AskTests => self.ask_tests(),
                Effect::LetKiroReport => self.let_kiro_report(),
                Effect::RenamePast { session, name } => {
                    self.change_history(|f| hefest_agents::history::rename(f, &session, &name));
                }
                Effect::ForgetPast(session) => {
                    self.change_history(|f| hefest_agents::history::remove(f, &session));
                }
                Effect::Tree(command) => self.tree_command(command),
                Effect::Ticket(command) => self.ticket_command(command),
                Effect::CreateBrain => self.create_brain(),
                Effect::Notify { title, body } => self.notify(&title, &body),
                Effect::NoteFromSelection => self.note_from_selection(),
                Effect::CopyBrainContext => self.copy_brain_context(),
                Effect::Navigate { back } => self.navigate(back),
                Effect::OpenFinder => {
                    let tx = self.msg_tx.clone();
                    let notify = Arc::new(move || {
                        let _ = tx.send(AppMsg::Redraw);
                    });
                    self.finder = Some(Finder::new(self.index.clone(), notify));
                    if !self.indexed {
                        self.set_status("Still indexing the workspace…", StatusLevel::Info);
                    }
                }
                Effect::PaneCommand { pane, command } => {
                    let outcome = self
                        .panes
                        .get_mut(pane)
                        .map_or(PaneOutcome::Ignored, |p| p.command(command));
                    if outcome == PaneOutcome::Ignored {
                        self.set_status("The focused pane has no such command", StatusLevel::Info);
                    }
                    self.on_pane_outcome(pane, outcome);
                }
                Effect::Quit => self.guard_quit(),
                Effect::SaveLayout(snapshot) => {
                    let path = self.layout_file.clone();
                    let tx = self.tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let action = match save_layout(&path, &snapshot) {
                            Ok(()) => status(
                                format!("Layout saved to {}", path.display()),
                                StatusLevel::Info,
                            ),
                            Err(e) => {
                                tracing::warn!("saving layout failed: {e:#}");
                                status(format!("Could not save layout: {e}"), StatusLevel::Error)
                            }
                        };
                        let _ = tx.send(action);
                    });
                }
                Effect::Git(cmd) => self.git_command(cmd),
                Effect::ShowDiff { pane, target } => self.show_diff(pane, target, false),
                Effect::PromptSubmit { kind, text } => self.prompt_submit(kind, text),
                Effect::OpenWorkspace(path) => self.switch_workspace(path),
                Effect::CreateSetup => self.create_setup(),
                Effect::AnswerSetup(answer) => self.answer_setup(answer),
                Effect::AddFolder(path) => self.add_folder(path),
                Effect::RemoveFolder(path) => self.remove_folder(path),
                Effect::AskTrust => self.ask_trust(self.folder_here()),
                Effect::Trust(folder, yes) => self.set_trust(&folder, yes),
                Effect::OpenSetup => {
                    let root = self.index.root().to_path_buf();
                    if !self.open_setup(&root) {
                        self.set_status(
                            "No setup: add one to .hefest.yaml or config.yaml",
                            StatusLevel::Info,
                        );
                    }
                }
                Effect::LoadLayout => {
                    let path = self.layout_file.clone();
                    let tx = self.tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let _ = tx.send(load_layout(&path));
                    });
                }
            }
        }
    }

    /// Refuses the first quit while documents have unsaved changes.
    pub(super) fn guard_quit(&mut self) {
        let dirty = self.docs.dirty();
        if dirty.is_empty() || self.quit_armed.is_some_and(|t| t.elapsed() < QUIT_CONFIRM) {
            return;
        }
        self.state.quit = false;
        self.quit_armed = Some(Instant::now());
        let names = match dirty.len() {
            1 => dirty[0].clone(),
            n => format!("{} and {} more", dirty[0], n - 1),
        };
        let key = self
            .state
            .keymap
            .bindings_for("app.quit")
            .into_iter()
            .next()
            .unwrap_or_else(|| "quit".to_string());
        self.set_status(
            format!("Unsaved changes in {names}. Press {key} again to quit without saving."),
            StatusLevel::Warn,
        );
    }

    pub(super) fn send_to(&mut self, pane: PaneId, msg: PaneMsg) {
        if let Some(p) = self.panes.get_mut(pane) {
            let outcome = p.on_message(msg);
            if !matches!(outcome, PaneOutcome::Consumed | PaneOutcome::Ignored) {
                self.on_pane_outcome(pane, outcome);
            }
        }
    }

    pub(super) fn broadcast_index(&mut self) {
        let ids: Vec<PaneId> = self
            .state
            .panes
            .iter()
            .filter(|(_, k)| matches!(k, PaneKind::FileTree | PaneKind::Search | PaneKind::Agent))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.send_to(id, PaneMsg::Index(self.index.clone()));
        }
    }

    /// The setting has changed: the trees follow, and it is kept.
    fn keep_files_shown(&mut self, what: FilesShown) {
        let files = self.state.config.files;
        let all = self.state.panes.iter();
        let trees = all.filter(|(_, k)| **k == PaneKind::FileTree);
        for id in trees.map(|(id, _)| *id).collect::<Vec<_>>() {
            self.send_to(id, PaneMsg::Shown(files));
        }
        let name = match what {
            FilesShown::Hidden => "Hidden files and folders",
            FilesShown::Ignored => "Files and folders git ignores",
        };
        let now = if files.get(what) {
            "shown"
        } else {
            "not shown"
        };
        let said = format!("{name} are {now} in the file tree");
        let by_hand = format!("set files.{} in config.yaml by hand", what.key());
        let kept = self.config_file.as_ref();
        let kept = kept.map(|f| change_settings(f, |text| files.with(text, what), &by_hand));
        match kept {
            Some(Err(e)) => {
                let said = format!("{said}. Only until Hefest ends: {e}");
                self.set_status(said, StatusLevel::Warn);
            }
            _ => self.set_status(said, StatusLevel::Info),
        }
    }

    /// The file tree of this tab.
    fn file_tree(&self) -> Option<PaneId> {
        let mut panes = self.state.tab().root.leaves().into_iter();
        panes.find(|id| self.state.kind_of(*id) == Some(PaneKind::FileTree))
    }

    /// The file tree goes along when another file comes to the front.
    pub(super) fn follow_file(&mut self) {
        let Some(tree) = self.file_tree() else {
            return;
        };
        let tab = self.state.tab();
        let front = self.state.paths.get(&tab.focused);
        let main = || self.state.paths.get(&tab.last_main?);
        let Some(path) = front.or_else(main).cloned() else {
            return;
        };
        if self.tree_files.get(&tree) != Some(&path) {
            self.tree_files.insert(tree, path.clone());
            self.send_to(tree, PaneMsg::Front(path));
        }
    }

    pub(super) fn open_in_pane(&mut self, pane: PaneId, path: PathBuf, line: Option<usize>) {
        if self.state.kind_of(pane) == Some(PaneKind::Preview) {
            return self.open_preview(pane, path, line);
        }
        // A jump (go to definition) lands on the name, not the line start.
        let col = match self.pending_col.take() {
            Some((p, l, c)) if p == path && Some(l) == line => c,
            _ => 0,
        };
        if let Some(doc) = self.docs.get(&path) {
            self.send_to(pane, PaneMsg::Doc { doc, line, col });
            self.track_doc(path);
            return;
        }
        let waiters = self.docs.loading.entry(path.clone()).or_default();
        waiters.push((pane, line, col));
        if waiters.len() > 1 {
            return; // already loading
        }
        let id = self.docs.alloc_id();
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let result = services::load_document(id, &path);
            let _ = tx.send(AppMsg::Loaded { path, result });
        });
    }

    /// Saves a document, formatted if the settings say so, then closes `pane` if one is given.
    pub(super) fn save(&mut self, id: DocId, close: Option<PaneId>) {
        let format = self.state.config.editor.format_on_save;
        if !(format && self.ask_rewrite(id, false, Then::Save { close })) {
            self.save_now(id, close);
        }
    }

    pub(super) fn save_now(&mut self, id: DocId, close: Option<PaneId>) {
        self.write(id);
        if close == Some(self.state.focused()) {
            self.dispatch(Action::ClosePane);
        }
    }

    fn write(&mut self, id: DocId) {
        let Some(doc) = self.docs.by_id(id) else {
            return;
        };
        let doc = doc.borrow();
        let Some(path) = doc.path.clone() else {
            drop(doc);
            self.set_status("This document has no file to save to", StatusLevel::Warn);
            return;
        };
        let (rope, encoding, node) = doc.save_snapshot();
        drop(doc);
        self.saving.insert(id);
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let result = services::save_document(&path, &rope, encoding);
            let _ = tx.send(AppMsg::Saved {
                doc: id,
                node,
                path,
                result,
            });
        });
    }

    pub(super) fn start_search(&mut self, pane: PaneId, query: SearchQuery) {
        if let Some((_, cancel)) = self.searches.remove(&pane) {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Err(e) = hefest_fs::search::build_matcher(&query) {
            self.send_to(pane, PaneMsg::SearchStarted(self.search_generation + 1));
            self.search_generation += 1;
            self.send_to(pane, PaneMsg::SearchDone(self.search_generation, Err(e)));
            return;
        }
        self.search_generation += 1;
        let generation = self.search_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.searches.insert(pane, (generation, cancel.clone()));
        self.send_to(pane, PaneMsg::SearchStarted(generation));
        let index = self.index.clone();
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let hits_tx = tx.clone();
            let result = hefest_fs::search::search(
                index.places(),
                index.files(),
                &query,
                MAX_SEARCH_HITS,
                &cancel,
                |hits| {
                    let _ = hits_tx.send(AppMsg::SearchHits {
                        pane,
                        generation,
                        hits,
                    });
                },
            );
            let _ = tx.send(AppMsg::SearchDone {
                pane,
                generation,
                result,
            });
        });
    }
}
