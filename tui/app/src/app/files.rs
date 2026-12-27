//! File operations from the file tree and the palette: create, delete, move, copy.
//! They run off the UI thread; the result updates the index right away (the watcher
//! reports the same changes later, which is harmless).

use std::io;
use std::path::Path;

use hefest_core::model::files::Places;
use hefest_fs::FsBatch;
use hefest_fs::ops::{self, Done};
use hefest_tui_state::{Action, PromptKind, StatusLevel};

use super::App;
use crate::services::AppMsg;

/// An operation to run off the UI thread, given the open folders.
type Op = Box<dyn FnOnce(&Places) -> io::Result<Done> + Send>;

impl App {
    pub(super) fn file_op(&mut self, kind: PromptKind, text: String) {
        let places = self.index.places().clone();
        let op: Op = match kind {
            PromptKind::NewFile => Box::new(move |p| ops::create(p, &text)),
            PromptKind::DeletePath { rel } => {
                if !matches!(text.to_lowercase().as_str(), "y" | "yes") {
                    self.set_status(format!("Kept {rel}"), StatusLevel::Info);
                    return;
                }
                if self.refuse_unsaved(&places.abs(&rel), "deleting") {
                    return;
                }
                Box::new(move |p| ops::delete(p, &rel))
            }
            PromptKind::MovePath { from } => {
                if text.trim_end_matches('/') == from {
                    return;
                }
                if self.refuse_unsaved(&places.abs(&from), "moving") {
                    return;
                }
                Box::new(move |p| ops::rename(p, &from, &text))
            }
            PromptKind::CopyPath { from } => Box::new(move |p| ops::copy(p, &from, &text)),
            _ => return,
        };
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let result = op(&places).map_err(|e| e.to_string());
            let _ = tx.send(AppMsg::FileOp(result));
        });
    }

    /// Unsaved edits in a file at or under `path` stop a move or delete: they would be
    /// lost, or saved back to the old place.
    fn refuse_unsaved(&mut self, path: &Path, doing: &str) -> bool {
        let dirty = self.docs.all().find_map(|d| {
            let d = d.borrow();
            (d.is_dirty() && d.path.as_deref().is_some_and(|p| p.starts_with(path)))
                .then(|| d.display_name())
        });
        if let Some(name) = &dirty {
            self.set_status(
                format!("{name} has unsaved changes: save or undo them before {doing}"),
                StatusLevel::Warn,
            );
        }
        dirty.is_some()
    }

    pub(super) fn file_op_done(&mut self, result: Result<Done, String>) {
        match result {
            Ok(done) => {
                self.on_fs(FsBatch::Changes(done.changes));
                if let Some((from, to)) = done.moved {
                    self.dispatch(Action::FilesMoved { from, to });
                }
                if let Some(path) = done.open {
                    self.dispatch(Action::OpenFile { path, line: None });
                }
                self.set_status(done.message, StatusLevel::Info);
            }
            Err(e) => self.set_status(e, StatusLevel::Warn),
        }
    }
}
