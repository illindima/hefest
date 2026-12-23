//! A text document: rope, file metadata, undo history and syntax state.

use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use ropey::Rope;

use crate::change::{Change, ChangeSet};
use crate::history::History;
use crate::selection::Selection;
use crate::syntax::{Lang, MAX_HIGHLIGHT_BYTES, Syntax};
use crate::text::{self, DecodeError, Encoding, LineEnding};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DocId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indent {
    Tabs,
    Spaces(u8),
}

impl Indent {
    pub fn unit(self) -> String {
        match self {
            Indent::Tabs => "\t".to_string(),
            Indent::Spaces(n) => " ".repeat(usize::from(n)),
        }
    }

    pub fn label(self) -> String {
        match self {
            Indent::Tabs => "Tabs".to_string(),
            Indent::Spaces(n) => format!("Spaces: {n}"),
        }
    }
}

/// How many edits are remembered for other views. They follow at once or at their next
/// drawing, so few are enough.
const EDITS: usize = 64;

/// An edit: the version and text it was made on (ropes share their text), and what changed.
#[derive(Debug)]
struct Edit {
    version: u64,
    before: Rope,
    changes: ChangeSet,
}

#[derive(Debug)]
pub struct Document {
    pub id: DocId,
    pub path: Option<PathBuf>,
    rope: Rope,
    pub encoding: Encoding,
    pub line_ending: LineEnding,
    pub indent: Indent,
    pub tab_width: usize,
    history: History,
    /// Increments on every change (edit, undo, redo, reload).
    version: u64,
    /// The latest edits, for views that did not make them.
    edits: VecDeque<Edit>,
    /// History node that matches the file on disk.
    saved_node: Option<usize>,
    /// Hash of the bytes last read from or written to disk, to ignore our own writes.
    disk_hash: Option<u64>,
    pub syntax: Option<Syntax>,
    pub lang: Option<Lang>,
    /// Set when the file changed on disk while there were unsaved edits.
    pub conflict: bool,
}

pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

impl Document {
    pub fn empty(id: DocId) -> Self {
        Self::from_rope(id, None, Rope::new(), Encoding::Utf8, LineEnding::native())
    }

    /// Decodes file bytes into a document. Encoding and line endings are detected.
    pub fn from_bytes(id: DocId, path: Option<PathBuf>, bytes: &[u8]) -> Result<Self, DecodeError> {
        let decoded = text::decode(bytes)?;
        let mut doc = Self::from_rope(
            id,
            path,
            decoded.rope,
            decoded.encoding,
            decoded.line_ending,
        );
        doc.disk_hash = Some(hash_bytes(bytes));
        doc.saved_node = Some(0);
        Ok(doc)
    }

    fn from_rope(
        id: DocId,
        path: Option<PathBuf>,
        rope: Rope,
        encoding: Encoding,
        line_ending: LineEnding,
    ) -> Self {
        let lang = path.as_deref().and_then(Lang::detect);
        let indent = detect_indent(&rope);
        let mut doc = Self {
            id,
            path,
            rope,
            encoding,
            line_ending,
            indent,
            tab_width: 4,
            history: History::new(),
            version: 0,
            edits: VecDeque::new(),
            saved_node: None,
            disk_hash: None,
            syntax: None,
            lang,
            conflict: false,
        };
        doc.init_syntax();
        doc
    }

    fn init_syntax(&mut self) {
        self.syntax = match self.lang {
            Some(lang) if self.rope.len_bytes() <= MAX_HIGHLIGHT_BYTES => {
                lang.config().map(Syntax::new)
            }
            _ => None,
        };
    }

    /// A parse job for the syntax worker if the worker has not seen this version yet.
    pub fn syntax_job(&mut self) -> Option<crate::syntax::Job> {
        let (id, version) = (self.id, self.version);
        self.syntax.as_mut()?.job(id, version, &self.rope)
    }

    /// Installs a tree from the worker if it matches the current text. Stale trees are
    /// dropped: a newer job is already queued.
    pub fn install_tree(
        &mut self,
        version: u64,
        tree: tree_sitter::Tree,
        injections: Vec<crate::syntax::Injection>,
    ) -> bool {
        match &mut self.syntax {
            Some(s) if version == self.version => {
                s.tree = Some(tree);
                s.injections = injections;
                true
            }
            _ => false,
        }
    }

    pub fn text(&self) -> &Rope {
        &self.rope
    }

    /// The text at `version` and the edits made since, for a view that has to move its
    /// cursors through them. `None` if that is too long ago, or the file was reloaded.
    pub(crate) fn since(&self, version: u64) -> Option<(&Rope, impl Iterator<Item = &ChangeSet>)> {
        let first = self.edits.iter().position(|e| e.version == version)?;
        let later = self.edits.iter().skip(first);
        Some((&self.edits[first].before, later.map(|e| &e.changes)))
    }

    fn remember(&mut self, changes: ChangeSet) {
        if self.edits.len() == EDITS {
            self.edits.pop_front();
        }
        self.edits.push_back(Edit {
            version: self.version,
            before: self.rope.clone(),
            changes,
        });
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn display_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "untitled".to_string())
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_node != Some(self.history.current())
    }

    /// Whether the file is too large to highlight.
    pub fn highlighting_disabled(&self) -> bool {
        self.lang.is_some() && self.syntax.is_none()
    }

    /// Applies a change set and records it for undo. `merge` joins the previous undo group.
    pub fn apply(&mut self, cs: ChangeSet, before: Selection, after: Selection, merge: bool) {
        if cs.is_empty() {
            return;
        }
        self.remember(cs.clone());
        let (inverse, edits) = cs.apply(&mut self.rope);
        if let Some(syntax) = &mut self.syntax {
            syntax.on_edits(&edits);
        }
        self.history.commit(cs, inverse, before, after, merge);
        self.version += 1;
    }

    /// Replaces ranges of chars, as a formatter does. One undo step; `at` is the selection
    /// it goes back to. Views move their cursors along with the text.
    pub fn rewrite(&mut self, edits: Vec<(std::ops::Range<usize>, String)>, at: Selection) {
        let changes = edits.into_iter().map(|(chars, text)| Change {
            from: chars.start,
            to: chars.end,
            text,
        });
        self.apply(ChangeSet::new(changes.collect()), at.clone(), at, false);
    }

    /// Undoes the last group; returns the selection to restore.
    pub fn undo(&mut self) -> Option<Selection> {
        let steps = self.history.undo();
        self.replay(steps)
    }

    pub fn redo(&mut self) -> Option<Selection> {
        let steps = self.history.redo();
        self.replay(steps)
    }

    fn replay(&mut self, steps: Vec<crate::history::Step>) -> Option<Selection> {
        let mut selection = None;
        for step in steps {
            self.remember(step.changes.clone());
            let (_, edits) = step.changes.apply(&mut self.rope);
            if let Some(syntax) = &mut self.syntax {
                syntax.on_edits(&edits);
            }
            selection = Some(step.selection);
            self.version += 1;
        }
        selection
    }

    /// Bytes to write to disk, in the document's encoding.
    pub fn to_bytes(&self) -> Vec<u8> {
        text::encode(&self.rope, self.encoding)
    }

    /// A cheap snapshot for saving off the UI thread: (rope clone, encoding, history node).
    pub fn save_snapshot(&self) -> (Rope, Encoding, usize) {
        (self.rope.clone(), self.encoding, self.history.current())
    }

    /// Marks the state `node` as saved, with the hash of the bytes written.
    pub fn mark_saved(&mut self, node: usize, bytes_hash: u64) {
        self.saved_node = Some(node);
        self.disk_hash = Some(bytes_hash);
        self.conflict = false;
    }

    /// Called with new bytes from disk. Returns what happened.
    pub fn on_disk_change(&mut self, bytes: &[u8]) -> DiskChange {
        let hash = hash_bytes(bytes);
        if self.disk_hash == Some(hash) {
            return DiskChange::Unchanged;
        }
        if self.is_dirty() {
            self.conflict = true;
            return DiskChange::Conflict;
        }
        match text::decode(bytes) {
            Ok(decoded) => {
                // Record the reload as one undoable edit so it can be reverted.
                let old_len = self.rope.len_chars();
                let cs = ChangeSet::single(0, old_len, decoded.rope.to_string());
                let sel = Selection::point(0);
                self.apply(cs, sel.clone(), sel, false);
                // Positions in the old text say nothing about the new one.
                self.edits.clear();
                self.encoding = decoded.encoding;
                self.line_ending = decoded.line_ending;
                self.saved_node = Some(self.history.current());
                self.disk_hash = Some(hash);
                if let Some(syntax) = &mut self.syntax {
                    syntax.reset();
                }
                DiskChange::Reloaded
            }
            Err(_) => DiskChange::Conflict,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskChange {
    Unchanged,
    Reloaded,
    /// Unsaved edits exist (or the new content is binary): the user decides.
    Conflict,
}

fn detect_indent(rope: &Rope) -> Indent {
    let (mut tabs, mut spaces) = (0usize, 0usize);
    let mut widths = [0usize; 9];
    for line in rope.lines().take(2000) {
        match line.chars().next() {
            Some('\t') => tabs += 1,
            Some(' ') => {
                let n = line.chars().take_while(|c| *c == ' ').count();
                if line.chars().nth(n).is_some_and(|c| !c.is_whitespace()) {
                    spaces += 1;
                    for w in [2usize, 4, 8] {
                        if n % w == 0 {
                            widths[w] += 1;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if tabs > spaces {
        return Indent::Tabs;
    }
    if spaces == 0 {
        return Indent::Spaces(4);
    }
    // Prefer the largest width that explains (almost) every indented line.
    for w in [8u8, 4, 2] {
        if widths[usize::from(w)] * 10 >= spaces * 9 {
            return Indent::Spaces(w);
        }
    }
    Indent::Spaces(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_undo_dirty_tracking() {
        let mut d = Document::from_bytes(DocId(1), Some("a.txt".into()), b"abc").unwrap();
        assert!(!d.is_dirty());
        d.apply(
            ChangeSet::single(3, 3, "d"),
            Selection::point(3),
            Selection::point(4),
            false,
        );
        assert!(d.is_dirty());
        assert_eq!(d.text().to_string(), "abcd");
        assert_eq!(d.undo(), Some(Selection::point(3)));
        assert!(!d.is_dirty(), "undo back to the saved state is clean");
        d.redo();
        assert_eq!(d.text().to_string(), "abcd");
        assert_eq!(d.version(), 3);
    }

    #[test]
    fn crlf_file_round_trips_after_edit() {
        let mut d = Document::from_bytes(DocId(1), None, b"one\r\ntwo\r\n").unwrap();
        assert_eq!(d.line_ending, LineEnding::CrLf);
        d.apply(
            ChangeSet::single(5, 5, "2"),
            Selection::point(5),
            Selection::point(6),
            false,
        );
        assert_eq!(d.to_bytes(), b"one\r\n2two\r\n");
    }

    #[test]
    fn disk_changes() {
        let mut d = Document::from_bytes(DocId(1), None, b"v1").unwrap();
        assert_eq!(d.on_disk_change(b"v1"), DiskChange::Unchanged);
        assert_eq!(d.on_disk_change(b"v2"), DiskChange::Reloaded);
        assert_eq!(d.text().to_string(), "v2");
        assert!(!d.is_dirty());
        d.undo();
        assert_eq!(d.text().to_string(), "v1", "a reload can be undone");
        assert!(d.is_dirty());
        assert_eq!(d.on_disk_change(b"v3"), DiskChange::Conflict);
        assert!(d.conflict);
    }

    #[test]
    fn indent_detection() {
        let doc = |s: &str| {
            Document::from_bytes(DocId(1), None, s.as_bytes())
                .unwrap()
                .indent
        };
        assert_eq!(doc("a\n\tb\n\tc\n"), Indent::Tabs);
        assert_eq!(doc("a\n  b\n    c\n  d\n"), Indent::Spaces(2));
        assert_eq!(doc("a\n    b\n        c\n"), Indent::Spaces(4));
        assert_eq!(doc("plain"), Indent::Spaces(4));
    }

    #[test]
    fn language_and_size_limit() {
        let d = Document::from_bytes(DocId(1), Some("x.rs".into()), b"fn a(){}").unwrap();
        assert_eq!(d.lang, Some(Lang::Rust));
        assert!(d.syntax.is_some());
        let big = vec![b'1'; MAX_HIGHLIGHT_BYTES + 1];
        let d = Document::from_bytes(DocId(2), Some("big.json".into()), &big).unwrap();
        assert!(d.highlighting_disabled());
    }
}
