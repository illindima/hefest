//! App services: the messages background work sends back ([`AppMsg`]), open documents and
//! their file I/O, and the clipboard.
//! Everything blocking runs on tokio's blocking pool and reports back as an [`AppMsg`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use hefest_core::PaneId;
use hefest_core::model::files::{Beside, FileIndex, Places};
use hefest_core::model::find::{Hit, SearchStats};
use hefest_editor::document::hash_bytes;
use hefest_editor::syntax::Parsed;
use hefest_editor::text::DecodeError;
use hefest_editor::{Clipboard, DocId, Document, SyntaxWorker, Yank};
use hefest_fs::{FsBatch, Watcher};
use hefest_sys::files::temp_beside;

/// Files larger than this are refused: the editor keeps the whole file in memory.
pub const MAX_OPEN_BYTES: u64 = 512 * 1024 * 1024;

/// Results of background work, delivered to the UI thread.
#[derive(Debug)]
pub enum AppMsg {
    Preview(crate::app::PreviewReply),
    Indexed(FileIndex),
    /// Of a folder.
    WatcherStarted(Places, Result<Watcher, String>),
    Fs(FsBatch),
    DirScanned {
        places: Places,
        rel: String,
        files: Vec<String>,
    },
    /// A language server reported something.
    Lsp {
        /// Which run of the servers it is from.
        run: u64,
        server: String,
        event: hefest_lsp::Event,
    },
    /// Build settings for a server, or that there are none.
    Made(hefest_lsp::make::Made),
    /// What the projects of the open files have now, in which run of the servers, and which
    /// servers were installed since.
    LspLooked(u64, Vec<(PathBuf, u64)>, Vec<String>),
    /// What is in the folders a file tree asked about.
    Beside(PaneId, Beside),
    /// The request with this token has had its time.
    LspLate(u64),
    /// What of the folder's projects can be run, tested or built.
    Tasks(
        hefest_core::model::task::What,
        Vec<hefest_core::model::task::Task>,
    ),
    /// Keys for the program of a terminal pane.
    TypeInto(PaneId, String),
    /// A file operation (create, delete, move, copy) finished.
    FileOp(Result<hefest_fs::ops::Done, String>),
    Loaded {
        path: PathBuf,
        result: Result<Document, String>,
    },
    Saved {
        doc: DocId,
        node: usize,
        path: PathBuf,
        result: Result<(u64, usize), String>,
    },
    DiskRead {
        path: PathBuf,
        bytes: Vec<u8>,
    },
    Parsed(Parsed),
    SearchHits {
        pane: PaneId,
        generation: u64,
        hits: Vec<Hit>,
    },
    SearchDone {
        pane: PaneId,
        generation: u64,
        result: Result<SearchStats, String>,
    },
    /// Find in Files popup: results, end of search, and a file to preview.
    FindHits {
        generation: u64,
        hits: Vec<Hit>,
    },
    FindDone {
        generation: u64,
        result: Result<SearchStats, String>,
    },
    FindPreview {
        path: PathBuf,
        text: String,
        spans: Vec<hefest_editor::syntax::Span>,
    },
    /// Go to definition: what the files say, and how long it waits with no server still
    /// thinking, and with some.
    FilesRead {
        generation: u64,
        patience: [Option<std::time::Duration>; 2],
        defs: Vec<crate::app::nav::Definition>,
    },
    /// No server answered in that time.
    GoByFiles(u64),
    /// Go to definition: what servers named for `word`, looked up from `from`.
    Definitions {
        generation: u64,
        word: String,
        from: Option<crate::app::nav::Location>,
        defs: Vec<crate::app::nav::Definition>,
    },
    /// Something changed off-thread (e.g. finder results); just redraw.
    Redraw,
    /// A terminal pane has new output, a title, or its program exited.
    TerminalActivity(PaneId),
    /// The project's notes were indexed (for `root`), with why some may be stale.
    BrainLoaded {
        root: std::path::PathBuf,
        result: Result<std::sync::Arc<hefest_brain::Brain>, String>,
        stale: std::collections::HashMap<String, Vec<String>>,
    },
    /// The agents that run without a pane, and past conversations.
    Agents(hefest_agents::Look),
    AgentStopped {
        name: String,
        result: Result<(), String>,
    },
    /// For the repository with this number.
    Git(u64, crate::app::git::GitReply),
    Trees(crate::app::trees::TreesReply),
    Tickets(crate::app::tickets::TicketsReply),
    /// Recently opened workspaces were read from disk.
    Recent(Vec<PathBuf>),
    /// A newer Hefest release is out.
    NewRelease(String),
}

/// Open documents, shared by editor panes. A document stays open while a pane shows it
/// or while it has unsaved changes (closing the last editor keeps the edits).
#[derive(Debug, Default)]
pub struct DocStore {
    by_path: HashMap<PathBuf, Rc<RefCell<Document>>>,
    /// Loads in flight: which panes wait for them, and at which line.
    pub loading: HashMap<PathBuf, Vec<(PaneId, Option<usize>, usize)>>,
    next_id: u64,
}

impl DocStore {
    pub fn alloc_id(&mut self) -> DocId {
        self.next_id += 1;
        DocId(self.next_id)
    }

    pub fn get(&self, path: &Path) -> Option<Rc<RefCell<Document>>> {
        self.by_path.get(path).cloned()
    }

    pub fn by_id(&self, id: DocId) -> Option<Rc<RefCell<Document>>> {
        self.by_path.values().find(|d| d.borrow().id == id).cloned()
    }

    pub fn insert(&mut self, path: PathBuf, doc: Rc<RefCell<Document>>) {
        self.by_path.insert(path, doc);
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.by_path.keys().cloned().collect()
    }

    pub fn all(&self) -> impl Iterator<Item = &Rc<RefCell<Document>>> {
        self.by_path.values()
    }

    pub fn dirty(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .by_path
            .values()
            .filter(|d| d.borrow().is_dirty())
            .map(|d| d.borrow().display_name())
            .collect();
        names.sort();
        names
    }

    /// Closes clean documents no pane shows any more.
    pub fn gc(&mut self, worker: Option<&SyntaxWorker>) {
        self.by_path.retain(|_, d| {
            let keep = Rc::strong_count(d) > 1 || d.borrow().is_dirty();
            if !keep && let Some(w) = worker {
                w.forget(d.borrow().id);
            }
            keep
        });
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.by_path.len()
    }
}

pub fn load_document(id: DocId, path: &Path) -> Result<Document, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        return Err("it is a directory".to_string());
    }
    if !meta.is_file() {
        return Err("it is not a file".to_string());
    }
    if meta.len() > MAX_OPEN_BYTES {
        return Err(format!(
            "file is too large ({} MiB; the limit is {} MiB)",
            meta.len() / (1024 * 1024),
            MAX_OPEN_BYTES / (1024 * 1024)
        ));
    }
    let bytes = hefest_sys::files::read(path, MAX_OPEN_BYTES).map_err(|e| e.to_string())?;
    Document::from_bytes(id, Some(path.to_path_buf()), &bytes).map_err(|e| match e {
        DecodeError::Binary => "binary file".to_string(),
    })
}

/// Writes `bytes` to `path` safely: a temporary file in the same folder, then a rename,
/// so a crash never leaves a truncated file. Permissions are kept. Symlinks are written
/// through (the rename would replace the link itself), and if the rename fails (e.g. the
/// file is open elsewhere on Windows) the file is written in place.
pub fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    if is_link {
        return std::fs::write(path, bytes);
    }
    let tmp = temp_beside(path, bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            tracing::debug!(
                "rename over {} failed ({e}); writing in place",
                path.display()
            );
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(path, bytes)
        }
    }
}

/// Encodes and writes a document snapshot. Returns (hash of the bytes, byte count).
pub fn save_document(
    path: &Path,
    rope: &ropey::Rope,
    encoding: hefest_editor::Encoding,
) -> Result<(u64, usize), String> {
    let bytes = hefest_editor::text::encode(rope, encoding);
    write_file(path, &bytes).map_err(|e| e.to_string())?;
    Ok((hash_bytes(&bytes), bytes.len()))
}

/// The system clipboard (via arboard), created on first use. Falls back to an in-process
/// clipboard when there is none (headless Linux, SSH) or `HEFEST_CLIPBOARD=memory`.
/// Remembers whether the last yank was linewise, as long as the system text still matches.
#[derive(Default)]
pub struct SystemClipboard {
    sys: Option<arboard::Clipboard>,
    tried: bool,
    disabled: bool,
    last: Option<Yank>,
}

impl std::fmt::Debug for SystemClipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemClipboard")
            .field("available", &self.sys.is_some())
            .finish()
    }
}

impl SystemClipboard {
    pub fn new() -> Self {
        Self {
            disabled: std::env::var("HEFEST_CLIPBOARD").is_ok_and(|v| v == "memory"),
            ..Self::default()
        }
    }

    fn sys(&mut self) -> Option<&mut arboard::Clipboard> {
        if !self.tried && !self.disabled {
            self.tried = true;
            match arboard::Clipboard::new() {
                Ok(cb) => self.sys = Some(cb),
                Err(e) => tracing::info!("system clipboard unavailable: {e}"),
            }
        }
        self.sys.as_mut()
    }
}

impl Clipboard for SystemClipboard {
    fn set(&mut self, yank: Yank) {
        if let Some(cb) = self.sys()
            && let Err(e) = cb.set_text(yank.text.clone())
        {
            tracing::debug!("clipboard write failed: {e}");
        }
        self.last = Some(yank);
    }

    fn get(&mut self) -> Option<Yank> {
        let text = self.sys().and_then(|cb| cb.get_text().ok());
        match (text, &self.last) {
            (Some(t), Some(last)) if t == last.text => Some(last.clone()),
            (Some(t), _) => Some(Yank {
                text: t,
                linewise: false,
            }),
            (None, last) => last.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_file_replaces_content_and_keeps_no_temp() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "old").unwrap();
        write_file(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn write_file_keeps_permissions_and_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("run.sh");
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        write_file(&p, b"#!/bin/sh\necho hi\n").unwrap();
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o755
        );

        let link = dir.path().join("link.sh");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        write_file(&link, b"via link").unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&p).unwrap(), b"via link");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_planted_for_the_temporary_file_is_not_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let (p, victim) = (dir.path().join("a.txt"), dir.path().join("victim"));
        std::fs::write(&p, "old").unwrap();
        std::fs::write(&victim, "precious").unwrap();
        // The name used up to 0.3.0.
        std::os::unix::fs::symlink(&victim, dir.path().join(".a.txt.hefest-tmp")).unwrap();
        write_file(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
    }

    #[test]
    fn load_and_save_round_trip_preserves_crlf_and_bom() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("w.txt");
        let original = b"\xEF\xBB\xBFone\r\ntwo\r\n";
        std::fs::write(&p, original).unwrap();
        let doc = load_document(DocId(1), &p).unwrap();
        let (rope, enc, _) = doc.save_snapshot();
        save_document(&p, &rope, enc).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), original);
        std::fs::write(&p, b"\x00\x01\x02bin").unwrap();
        assert_eq!(load_document(DocId(2), &p).unwrap_err(), "binary file");
    }
}
