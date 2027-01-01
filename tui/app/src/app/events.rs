//! What comes back: pane outcomes, worker messages, file system changes.

use hefest_sys::files::{LARGE, read};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hefest_core::{PaneId, PaneKind};
use hefest_editor::DiskChange;
use hefest_fs::{FsBatch, FsChange};
use hefest_sys::files::TMP_SUFFIX;
use hefest_tui_state::{Action, StatusLevel};
use hefest_tui_view::{PaneMsg, PaneOutcome, Request};

use crate::services::AppMsg;

use super::{App, RECENT_MAX};

const STATUS_TTL: Duration = Duration::from_secs(4);
const STATUS_TTL_ERROR: Duration = Duration::from_secs(10);

impl App {
    pub(super) fn on_pane_outcome(&mut self, pane: PaneId, outcome: PaneOutcome) {
        match outcome {
            PaneOutcome::Consumed | PaneOutcome::Ignored => {}
            PaneOutcome::Action(action) => self.dispatch(action),
            PaneOutcome::Request(Request::Save(doc)) => self.save(doc, None),
            PaneOutcome::Request(Request::SaveAndClose(doc)) => self.save(doc, Some(pane)),
            PaneOutcome::Request(Request::Search(query)) => self.start_search(pane, query),
            PaneOutcome::Request(Request::LookBeside(folders)) => {
                let (places, tx) = (self.index.places().clone(), self.msg_tx.clone());
                tokio::task::spawn_blocking(move || {
                    let all = hefest_fs::beside(&places, folders);
                    let _ = tx.send(AppMsg::Beside(pane, all));
                });
            }
            PaneOutcome::Request(Request::CancelSearch) => {
                if let Some((_, cancel)) = self.searches.get(&pane) {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            PaneOutcome::Request(Request::Git(req)) => self.git_request(pane, req),
            PaneOutcome::Request(Request::Close) => self.dispatch(Action::Dismiss(pane)),
            PaneOutcome::Request(Request::RestartTerminal) => {
                if self.state.kind_of(pane) == Some(PaneKind::Agent) {
                    self.restart_agent(pane);
                } else {
                    self.start_terminal(pane);
                }
            }
            PaneOutcome::Request(Request::Follow(link)) => self.follow_link(pane, &link),
            PaneOutcome::Request(Request::OpenOutside) => self.preview_outside(pane),
            PaneOutcome::Request(Request::Bell) => self.agent_bell(pane),
            PaneOutcome::Request(Request::Brain(req)) => self.brain_request(pane, req),
            PaneOutcome::Request(Request::Copy(text)) => {
                self.clipboard.0.borrow_mut().set(hefest_editor::Yank {
                    text,
                    linewise: false,
                });
                self.set_status("Copied", StatusLevel::Info);
            }
        }
    }

    /// Handles a background result. Returns whether the screen may have changed.
    pub fn on_msg(&mut self, msg: AppMsg) -> bool {
        match msg {
            AppMsg::Redraw => {}
            AppMsg::Preview(reply) => self.on_preview(reply),
            AppMsg::TerminalActivity(pane) => {
                self.send_to(pane, PaneMsg::TerminalActivity);
                self.agent_output(pane);
            }
            AppMsg::BrainLoaded {
                root,
                result,
                stale,
            } => self.brain_loaded(root, result, stale),
            AppMsg::Agents(look) => return self.on_look(look),
            AppMsg::AgentStopped { name, result } => self.agent_stopped(&name, result),
            AppMsg::Git(id, reply) => self.on_git(id, reply),
            AppMsg::Trees(reply) => return self.on_trees(reply),
            AppMsg::Tickets(reply) => return self.on_tickets(reply),
            AppMsg::NewRelease(version) => self.dispatch(Action::NewRelease(version)),
            AppMsg::Recent(list) => {
                // Keep what was remembered meanwhile in front.
                let mut recent = self.state.recent.clone();
                recent.extend(list.into_iter().filter(|p| !self.state.recent.contains(p)));
                recent.truncate(RECENT_MAX);
                self.dispatch(Action::SetRecent(recent));
            }
            // A scan of a folder left meanwhile.
            AppMsg::Indexed(index) if index.places() != self.index.places() => {}
            AppMsg::Indexed(index) => {
                let index_mut = Arc::make_mut(&mut self.index);
                if self.indexed {
                    index_mut.replace_all(index);
                } else {
                    *index_mut = index;
                }
                self.indexed = true;
                self.scan_ended();
            }
            AppMsg::WatcherStarted(places, _) if places != *self.index.places() => {}
            AppMsg::WatcherStarted(_, result) => match result {
                Ok(w) => {
                    // It scans again now.
                    self.scans.begin();
                    self._watcher = Some(w);
                    // Files opened before the watcher was up may have changed meanwhile.
                    for path in self.docs.paths() {
                        let tx = self.msg_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            if let Ok(bytes) = read(&path, LARGE) {
                                let _ = tx.send(AppMsg::DiskRead { path, bytes });
                            }
                        });
                    }
                }
                Err(e) => {
                    tracing::warn!("file watching unavailable: {e}");
                    self.set_status(format!("File watching unavailable: {e}"), StatusLevel::Warn);
                }
            },
            AppMsg::Fs(batch) => self.on_fs(batch),
            AppMsg::FileOp(result) => self.file_op_done(result),
            AppMsg::Lsp { run, server, event } => self.on_lsp(run, server, event),
            AppMsg::Made(made) => self.on_made(made),
            AppMsg::Beside(pane, all) => self.send_to(pane, PaneMsg::Beside(all)),
            AppMsg::LspLooked(run, looks, there) => self.on_looked(run, looks, &there),
            AppMsg::LspLate(token) => self.lsp_late(token),
            AppMsg::Tasks(what, tasks) => self.on_tasks(what, tasks),
            AppMsg::TypeInto(pane, keys) => {
                self.type_into(pane, keys.as_bytes());
            }
            AppMsg::DirScanned { places, .. } if places != *self.index.places() => {}
            AppMsg::DirScanned { rel, files, .. } => {
                Arc::make_mut(&mut self.index).replace_dir(&rel, files);
                self.scan_ended();
            }
            AppMsg::Loaded { path, result } => {
                let waiters = self.docs.loading.remove(&path).unwrap_or_default();
                // Only panes that still show this path get it (the user may have moved on).
                let waiting: Vec<_> = waiters
                    .into_iter()
                    .filter(|(p, _, _)| self.state.paths.get(p) == Some(&path))
                    .collect();
                match result {
                    Ok(doc) => {
                        let doc = Rc::new(RefCell::new(doc));
                        self.docs.insert(path.clone(), doc.clone());
                        self.track_doc(path.clone());
                        for (pane, line, col) in waiting {
                            self.send_to(
                                pane,
                                PaneMsg::Doc {
                                    doc: doc.clone(),
                                    line,
                                    col,
                                },
                            );
                        }
                    }
                    Err(error) => {
                        self.set_status(
                            format!("Cannot open {}: {error}", path.display()),
                            StatusLevel::Error,
                        );
                        for (pane, _, _) in waiting {
                            self.send_to(
                                pane,
                                PaneMsg::LoadFailed {
                                    path: path.clone(),
                                    error: error.clone(),
                                },
                            );
                        }
                    }
                }
            }
            AppMsg::Saved {
                doc,
                node,
                path,
                result,
            } => {
                self.saving.remove(&doc);
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().to_string(),
                );
                match result {
                    Ok((hash, bytes)) => {
                        if let Some(d) = self.docs.by_id(doc) {
                            d.borrow_mut().mark_saved(node, hash);
                        }
                        self.lsp_saved(&path);
                        self.set_status(format!("Saved {name} ({bytes} bytes)"), StatusLevel::Info);
                        self.send_draft(&path);
                    }
                    Err(e) => {
                        self.set_status(format!("Could not save {name}: {e}"), StatusLevel::Error)
                    }
                }
                self.run_saved();
            }
            AppMsg::DiskRead { path, bytes } => {
                if let Some(doc) = self.docs.get(&path) {
                    let id = doc.borrow().id;
                    if !self.saving.contains(&id) {
                        let name = doc.borrow().display_name();
                        match doc.borrow_mut().on_disk_change(&bytes) {
                            DiskChange::Unchanged => {}
                            DiskChange::Reloaded => {
                                self.set_status(format!("Reloaded {name}: it changed on disk"), StatusLevel::Info);
                            }
                            DiskChange::Conflict => self.set_status(
                                format!("{name} changed on disk, but you have unsaved changes. Saving overwrites the file."),
                                StatusLevel::Warn,
                            ),
                        }
                    }
                }
            }
            AppMsg::Parsed(parsed) => {
                if let Some(doc) = self.docs.by_id(parsed.doc) {
                    doc.borrow_mut()
                        .install_tree(parsed.version, parsed.tree, parsed.injections);
                }
            }
            msg @ (AppMsg::FindHits { .. }
            | AppMsg::FindDone { .. }
            | AppMsg::FindPreview { .. }) => self.on_find_msg(msg),
            AppMsg::FilesRead {
                generation,
                patience,
                defs,
            } => self.on_files_read(generation, |servers| patience[servers.min(1)], defs),
            AppMsg::GoByFiles(generation) => self.go_by_files(generation),
            AppMsg::Definitions {
                generation,
                word,
                from,
                defs,
            } => self.on_definitions(generation, word, from, defs),
            AppMsg::SearchHits {
                pane,
                generation,
                hits,
            } => {
                self.send_to(pane, PaneMsg::SearchHits(generation, hits));
            }
            AppMsg::SearchDone {
                pane,
                generation,
                result,
            } => {
                if self
                    .searches
                    .get(&pane)
                    .is_some_and(|(g, _)| *g == generation)
                {
                    self.searches.remove(&pane);
                }
                self.send_to(pane, PaneMsg::SearchDone(generation, result));
            }
        }
        self.after_update();
        true
    }

    /// The result of a scan is in the index.
    fn scan_ended(&mut self) {
        for rel in self.scans.end(Arc::make_mut(&mut self.index)) {
            self.scan_dir(rel);
        }
        self.broadcast_index();
    }

    fn scan_dir(&mut self, rel: String) {
        self.scans.begin();
        let places = self.index.places().clone();
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let files = hefest_fs::scan_again(&places, &rel);
            let _ = tx.send(AppMsg::DirScanned { places, rel, files });
        });
    }

    pub(super) fn on_fs(&mut self, batch: FsBatch) {
        self.refresh_folder();
        match batch {
            FsBatch::Rescan => {
                self.previews_changed(None);
                self.git_unsure();
                self.scans.begin();
                let places = self.index.places().clone();
                let tx = self.msg_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = tx.send(AppMsg::Indexed(hefest_fs::scan(&places)));
                });
            }
            FsBatch::Error(e) => {
                self.set_status(format!("File watcher: {e}"), StatusLevel::Warn);
            }
            FsBatch::Changes(mut changes) => {
                changes.retain(|c| !matches!(c, FsChange::File(rel) if rel.ends_with(TMP_SUFFIX)));
                self.scans.changed(&changes);
                let mut changed = false;
                // Any change can change the status; refreshes coalesce.
                let of_git = |c: &FsChange| match c {
                    FsChange::File(rel) | FsChange::Dir(rel) | FsChange::Removed(rel) => {
                        Some(self.index.abs(rel))
                    }
                    FsChange::GitMeta => None,
                };
                let of_git: Vec<_> = changes.iter().map(of_git).collect();
                self.git_changed(&of_git);
                for change in changes {
                    match change {
                        FsChange::GitMeta => {}
                        FsChange::File(rel) => {
                            self.brain_path_changed(&rel);
                            let abs = self.index.abs(&rel);
                            self.previews_changed(Some(&abs));
                            self.lsp.makers.saved(&abs);
                            if self.docs.get(&abs).is_some() {
                                let tx = self.msg_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    if let Ok(bytes) = read(&abs, LARGE) {
                                        let _ = tx.send(AppMsg::DiskRead { path: abs, bytes });
                                    }
                                });
                            }
                            if !self.index.contains(&rel) {
                                Arc::make_mut(&mut self.index).insert(rel);
                                changed = true;
                            }
                        }
                        FsChange::Dir(rel) => self.scan_dir(rel),
                        FsChange::Removed(rel) => {
                            self.brain_path_changed(&rel);
                            if Arc::make_mut(&mut self.index).remove(&rel) > 0 {
                                changed = true;
                            }
                            let abs = self.index.abs(&rel);
                            if let Some(doc) = self.docs.get(&abs) {
                                let name = doc.borrow().display_name();
                                self.set_status(
                                    format!("{name} was deleted on disk; saving recreates it"),
                                    StatusLevel::Warn,
                                );
                            }
                        }
                    }
                }
                if changed {
                    self.broadcast_index();
                }
            }
        }
    }

    /// Starts (or restarts) the clear-timer when a new status message appears.
    pub(super) fn track_status(&mut self) {
        match &self.state.status {
            Some(s) if self.status_deadline.map(|(_, seq)| seq) != Some(s.seq) => {
                let ttl = if s.level == StatusLevel::Error {
                    STATUS_TTL_ERROR
                } else {
                    STATUS_TTL
                };
                self.status_deadline = Some((Instant::now() + ttl, s.seq));
            }
            Some(_) => {}
            None => self.status_deadline = None,
        }
    }
}
