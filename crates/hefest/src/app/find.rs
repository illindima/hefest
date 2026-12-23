//! Find in Files and Find usages: runs the popup's searches, loads its previews and keeps
//! results in the Find window on request.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use hefest_core::model::find::SearchStats;
use hefest_core::{Action, FindRequest, FindScope, Mode, PaneKind, StatusLevel};
use hefest_ui::{FindOutcome, FindPopup, FindSearch, PaneMsg};

use super::{App, MAX_SEARCH_HITS};
use crate::services::AppMsg;

/// Files bigger than this are not previewed.
const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024;

impl App {
    /// Opens the popup; an empty query is filled from the focused editor.
    pub(super) fn open_find(&mut self, mut req: FindRequest) {
        let focused = self.panes.get(self.state.focused());
        if req.query.is_empty()
            && let Some(seed) = focused.and_then(|p| p.search_seed(false))
        {
            req.query = seed;
        }
        let file = focused
            .and_then(|p| p.doc())
            .and_then(|d| d.borrow().path.clone());
        let mut popup = FindPopup::new(req, self.index.root().to_path_buf(), file);
        let outcome = popup.start();
        self.find = Some(popup);
        self.on_find_outcome(outcome);
    }

    /// Whole-word, case-sensitive uses of the identifier under the cursor.
    pub(super) fn find_usages(&mut self) {
        let word = self
            .panes
            .get(self.state.focused())
            .and_then(|p| p.search_seed(true));
        match word {
            Some(word) => self.find_usages_of(word),
            None => self.set_status(
                "Put the cursor on a name to find its usages",
                StatusLevel::Info,
            ),
        }
    }

    pub(super) fn find_usages_of(&mut self, word: String) {
        self.dispatch(Action::FindInFiles(FindRequest {
            title: Some(format!("Usages of {word}")),
            query: word,
            whole_word: true,
            case_sensitive: Some(true),
            ..FindRequest::default()
        }));
    }

    pub(super) fn on_find_outcome(&mut self, outcome: FindOutcome) {
        match outcome {
            FindOutcome::Continue => {}
            FindOutcome::Close => self.close_find(),
            FindOutcome::Open { path, line, col } => {
                self.close_find();
                self.push_nav();
                self.open_at(path, line, col);
            }
            FindOutcome::Search(search) => self.start_find_search(search),
            FindOutcome::Pin => self.pin_find(),
        }
        let wanted = self.find.as_mut().and_then(FindPopup::wants_preview);
        if let Some(path) = wanted {
            self.load_find_preview(path);
        }
    }

    pub(super) fn close_find(&mut self) {
        if let Some(cancel) = self.find_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.find = None;
        self.dispatch(Action::CloseFindInFiles);
    }

    fn start_find_search(&mut self, search: FindSearch) {
        if let Some(cancel) = self.find_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        let FindSearch {
            generation,
            query,
            scope,
        } = search;
        let tx = self.msg_tx.clone();
        match scope {
            FindScope::Project => {
                let cancel = Arc::new(AtomicBool::new(false));
                self.find_cancel = Some(cancel.clone());
                let root = self.index.root().to_path_buf();
                let files = self.index.files().to_vec();
                tokio::task::spawn_blocking(move || {
                    let hits_tx = tx.clone();
                    let result = hefest_fs::search::search(
                        &root,
                        &files,
                        &query,
                        MAX_SEARCH_HITS,
                        &cancel,
                        |hits| {
                            let _ = hits_tx.send(AppMsg::FindHits { generation, hits });
                        },
                    );
                    let _ = tx.send(AppMsg::FindDone { generation, result });
                });
            }
            FindScope::File(path) => {
                let rel = hefest_ui::find::rel_for(self.index.root(), &path);
                // An open document is searched as edited.
                let open = self.docs.get(&path).map(|d| d.borrow().text().to_string());
                tokio::task::spawn_blocking(move || {
                    let text = match open {
                        Some(t) => Ok(t),
                        None => hefest_sys::files::read(&path, hefest_sys::files::LARGE)
                            .map(|b| String::from_utf8_lossy(&b).into_owned())
                            .map_err(|e| format!("{}: {e}", path.display())),
                    };
                    let result = text.and_then(|text| {
                        hefest_fs::search::search_text(&rel, &text, &query, MAX_SEARCH_HITS)
                    });
                    let result = result.map(|hits| {
                        let stats = SearchStats {
                            files_searched: 1,
                            hits: hits.len(),
                            truncated: hits.len() >= MAX_SEARCH_HITS,
                            cancelled: false,
                        };
                        let _ = tx.send(AppMsg::FindHits { generation, hits });
                        stats
                    });
                    let _ = tx.send(AppMsg::FindDone { generation, result });
                });
            }
        }
    }

    pub(super) fn load_find_preview(&mut self, path: PathBuf) {
        let open = self.docs.get(&path).map(|d| d.borrow().text().to_string());
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let text = match open {
                Some(t) => t,
                None => {
                    let too_big =
                        std::fs::metadata(&path).map_or(true, |m| m.len() > MAX_PREVIEW_BYTES);
                    if too_big {
                        return;
                    }
                    match hefest_sys::files::read(&path, hefest_sys::files::LARGE) {
                        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                        Err(_) => return,
                    }
                }
            };
            let spans = hefest_editor::syntax::highlight_text(&path, &text);
            let _ = tx.send(AppMsg::FindPreview { path, text, spans });
        });
    }

    /// Moves the popup's results into the Find window.
    fn pin_find(&mut self) {
        let Some(popup) = self.find.as_ref() else {
            return;
        };
        let (query, hits) = (popup.query(), popup.hits().to_vec());
        self.close_find();
        self.dispatch(Action::OpenSearch);
        let pane = self
            .state
            .tab()
            .root
            .leaves()
            .into_iter()
            .find(|id| self.state.panes.get(id) == Some(&PaneKind::Search));
        if let Some(pane) = pane {
            self.send_to(pane, PaneMsg::ShowResults { query, hits });
        }
    }

    /// Background results for the popup.
    pub(super) fn on_find_msg(&mut self, msg: AppMsg) {
        let Some(popup) = self
            .find
            .as_mut()
            .filter(|_| self.state.mode == Mode::FindInFiles)
        else {
            return;
        };
        match msg {
            AppMsg::FindHits { generation, hits } => popup.on_hits(generation, hits),
            AppMsg::FindDone { generation, result } => popup.on_done(generation, result),
            AppMsg::FindPreview { path, text, spans } => popup.set_preview(path, text, spans),
            _ => {}
        }
        if let Some(path) = popup.wants_preview() {
            self.load_find_preview(path);
        }
    }
}
