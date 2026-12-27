//! Unsaved work is never lost: every few seconds, and at the end, it is written to the data
//! folder, and comes back when the file is next opened. macOS does not let an app ask before
//! it is quit from the Dock or at log out, and a crash asks nobody.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gpui::Context;
use hefest_editor::{ChangeSet, DocId, Document, Selection};
use serde::{Deserialize, Serialize};

use crate::workspace::Workspace;

const EVERY: Duration = Duration::from_secs(5);
/// Larger files are only kept at the end: writing them again and again would be felt.
const OFTEN: usize = 4 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Kept {
    path: PathBuf,
    /// The program that kept it. While that runs, the work is still open there.
    pid: u32,
    /// When the file itself was last changed.
    changed: Option<SystemTime>,
    text: String,
}

/// What this window has kept: the version of each document.
#[derive(Default)]
pub struct KeptWork {
    versions: HashMap<DocId, (PathBuf, u64)>,
    /// The user chose not to save these.
    given_up: Vec<DocId>,
}

fn changed(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// Where the unsaved work on `path` is kept.
fn place(folder: &Path, path: &Path) -> PathBuf {
    folder.join(hefest_brain::store::project_key(path) + ".json")
}

fn keep(folder: &Path, path: &Path, text: String) -> std::io::Result<()> {
    // Only for this user: the file itself may be a private one.
    let mut private = std::fs::DirBuilder::new();
    private.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
    private.create(folder)?;
    let kept = Kept {
        path: path.to_path_buf(),
        pid: std::process::id(),
        changed: changed(path),
        text,
    };
    crate::base::files::write(&place(folder, path), &serde_json::to_vec(&kept)?)
}

/// Puts kept work back into a document just read from disk. Returns what to say about it.
fn bring_back(folder: &Path, doc: &mut Document) -> Option<String> {
    let path = doc.path.clone()?;
    let bytes = std::fs::read(place(folder, &path)).ok()?;
    let kept: Kept = serde_json::from_slice(&bytes).ok()?;
    if kept.path != path || kept.pid == std::process::id() || *doc.text() == kept.text.as_str() {
        return None;
    }
    let all = ChangeSet::single(0, doc.text().len_chars(), kept.text);
    let start = Selection::point(0);
    doc.apply(all, start.clone(), start, false);
    let name = doc.display_name();
    Some(if kept.changed == changed(&path) {
        format!("Your unsaved changes to {name} are back. Undo shows the saved file.")
    } else {
        format!(
            "Your unsaved changes to {name} are back, but the file has changed since. Undo shows \
             it; saving replaces it."
        )
    })
}

impl Workspace {
    fn kept_folder(&self) -> Option<PathBuf> {
        Some(self.paths.as_ref()?.data_dir.join("mac").join("unsaved"))
    }

    pub fn bring_back(&mut self, doc: &mut Document, cx: &mut Context<Self>) {
        let Some(folder) = self.kept_folder() else {
            return;
        };
        if let Some(said) = bring_back(&folder, doc) {
            self.warn(said, cx);
            if let Some(path) = doc.path.clone() {
                // So that saving it, or giving it up, removes what was kept.
                self.kept.versions.insert(doc.id, (path, doc.version()));
            }
        }
    }

    /// Writes unsaved work that is not kept yet, and removes what is saved by now.
    pub fn keep_unsaved(&mut self, last: bool, cx: &mut Context<Self>) {
        let Some(folder) = self.kept_folder() else {
            return;
        };
        let mut open = Vec::new();
        for e in self.unsaved(cx) {
            let e = e.read(cx);
            let doc = e.doc();
            let id = doc.id;
            let Some(path) = doc
                .path
                .clone()
                .filter(|_| !self.kept.given_up.contains(&id))
            else {
                continue;
            };
            open.push(id);
            let now = (path, doc.version());
            let large = doc.text().len_bytes() > OFTEN;
            // Another window may have saved the file, and removed it.
            let known =
                self.kept.versions.get(&id) == Some(&now) && place(&folder, &now.0).exists();
            if known || (large && !last) {
                continue;
            }
            if keep(&folder, &now.0, doc.text().to_string()).is_ok() {
                self.kept.versions.insert(id, now);
            }
        }
        self.kept.versions.retain(|id, (path, _)| {
            let stays = open.contains(id);
            if !stays {
                let _ = std::fs::remove_file(place(&folder, path));
            }
            stays
        });
    }

    /// The user does not want to keep the changes to these.
    pub fn give_up(&mut self, docs: Vec<DocId>, cx: &mut Context<Self>) {
        self.kept.given_up.extend(docs);
        self.keep_unsaved(false, cx);
    }

    pub fn keep_keeping(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EVERY).await;
                if this
                    .update(cx, |this, cx| this.keep_unsaved(false, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn kept_work_comes_back_once_its_program_is_gone() {
        let dir = std::env::temp_dir().join(format!("hefest-app-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, folder) = (dir.join("a.txt"), dir.join("unsaved"));
        std::fs::write(&path, "one\n").unwrap();
        let open = || crate::base::files::open(DocId(1), &path).unwrap();
        keep(&folder, &path, "one and more\n".into()).unwrap();
        // Still open in this very program.
        assert_eq!(bring_back(&folder, &mut open()), None);
        let file = place(&folder, &path);
        let as_if_dead = |file: &Path| {
            let mut kept: Kept = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
            kept.pid = 0;
            std::fs::write(file, serde_json::to_vec(&kept).unwrap()).unwrap();
        };
        as_if_dead(&file);
        let mut doc = open();
        let said = bring_back(&folder, &mut doc).unwrap();
        assert!(said.contains("are back. Undo"), "{said}");
        assert!(doc.is_dirty());
        assert_eq!(doc.text().to_string(), "one and more\n");
        // A view opened on it starts at the top.
        let mut ed = hefest_editor::Editor::new(false);
        ed.sync(&doc);
        ed.goto_line(&doc, 0, 0);
        ed.sync(&doc);
        assert_eq!(ed.primary().head, 0);
        doc.undo();
        assert_eq!(doc.text().to_string(), "one\n");
        assert!(!doc.is_dirty());
        // Somebody changed the file meanwhile: said, and not lost either.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&path, "two\n").unwrap();
        let said = bring_back(&folder, &mut open()).unwrap();
        assert!(said.contains("has changed since"), "{said}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
