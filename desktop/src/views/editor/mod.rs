//! An open file: Hefest's editor engine (cursors, undo, search, tree-sitter), drawn with GPUI.

mod draw;
mod find;
mod mouse;
mod typing;

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementInputHandler,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, Hsla, KeyDownEvent,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollEvent, ShapedLine, SharedString, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, canvas, div, fill, font, point, prelude::*, px, size,
};
use hefest_core::FindRequest;
use hefest_core::model::agent::ago;
use hefest_core::model::diagnostic::Diagnostic;
use hefest_core::model::git::BlameLine;
use hefest_core::{Key, KeyCode, Mods};
use hefest_diff::Mark;
use hefest_editor::complete::{Accepted, Ask};
use hefest_editor::syntax::Parsed;
use hefest_editor::{
    Clipboard, DiskChange, Document, Editor, Hl, MouseAction, Outcome, PromptKind, SyntaxWorker,
    Yank,
};

use crate::base::actions::*;
use crate::base::files;
use crate::base::keys::to_key;
use crate::base::theme::Theme;
use crate::base::wheel::Turns;
use crate::views::assist::Assist;
use crate::views::blame::Told;

/// Longer lines are cut on screen (the file keeps them whole).
const MAX_LINE_CHARS: usize = 4000;
const BAR: f32 = 12.;
/// In larger texts only plain names are links, and nothing is marked beside the scroll bar.
const NAMED: usize = 1024 * 1024;
/// Characters of the column that says who wrote the lines, and when.
const WHO: usize = 20;

pub enum EditorEvent {
    Changed,
    /// `:w`: the window saves, since it may format first.
    Save,
    Saved,
    Message(String),
    /// `:q`.
    Close,
    /// Search the folder.
    Find(FindRequest),
    /// ⌘-click on a name.
    Definition,
    /// More about the commit that wrote a line.
    Story(BlameLine),
    /// Show a commit, by its id.
    Commit(String),
    /// Show who wrote each line, or stop.
    WhoWrote,
    Menu(Point<Pixels>),
    /// What could be typed here?
    Ask(Ask),
    /// More about the selected suggestion.
    Tell(usize),
    /// A suggestion is in, but its server may have more to change.
    Accepted(Accepted),
    /// What the name at a char is, and whether a key asked.
    Info(usize, bool),
}

/// A line as drawn: where each of its characters starts in the shown text, whose tabs are
/// spaces.
struct Line {
    index: usize,
    first_char: usize,
    starts: Vec<usize>,
    shaped: ShapedLine,
}

impl Line {
    fn x(&self, char_in_line: usize) -> Pixels {
        let i = char_in_line.min(self.starts.len() - 1);
        self.shaped.x_for_index(self.starts[i])
    }

    pub fn char_at(&self, x: Pixels) -> usize {
        let byte = self.shaped.closest_index_for_x(x);
        self.first_char
            + self
                .starts
                .partition_point(|s| *s < byte)
                .min(self.starts.len() - 1)
    }
}

struct Frame {
    /// All but the scroll bar below.
    bounds: Bounds<Pixels>,
    text: Bounds<Pixels>,
    pub behind: Vec<(Bounds<Pixels>, Hsla)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    numbers: Vec<(Point<Pixels>, ShapedLine)>,
    carets: Vec<Bounds<Pixels>>,
    /// Changed lines, and squiggles under problems.
    bars: Vec<(Bounds<Pixels>, Hsla)>,
    waves: Vec<(Point<Pixels>, Pixels, Hsla)>,
    /// What a click would go to.
    links: Vec<(Point<Pixels>, Pixels)>,
    /// Marks beside the scroll bar.
    ruler: Vec<Pixels>,
    pub thumb: Option<Bounds<Pixels>>,
    across: Option<Bounds<Pixels>>,
}

pub struct EditorView {
    /// Shared by every view of the file.
    pub file: Rc<RefCell<Document>>,
    path: Option<PathBuf>,
    pub ed: Editor,
    focus: FocusHandle,
    worker: SyntaxWorker,
    pub theme: Theme,
    /// How far the first visible line is scrolled out, in pixels.
    part: f32,
    scroll_x: f32,
    /// How many cells the longest line takes, in this version of the text.
    widest: Option<(u64, usize)>,
    turns: Turns,
    /// Where the wheel zooms, below the top edge: the line there stays there.
    zoom_at: Option<f32>,
    lines: Vec<Line>,
    text: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    cell: f32,
    /// Dragging the scroll bar: where on the thumb it was grabbed.
    grabbed: Option<f32>,
    /// The same for the one below.
    grabbed_across: Option<f32>,
    saving: Rc<Cell<bool>>,
    /// Lines changed since the last commit or staging.
    pub marks: Arc<Vec<(Range<u32>, Mark)>>,
    pub problems: Arc<Vec<Diagnostic>>,
    pub blame: Option<Arc<Vec<BlameLine>>>,
    /// It is shown for every line, and beside the cursor's.
    pub who: bool,
    pub inline: bool,
    /// Where notes of who wrote a line are, by line; the one under the pointer, and what is
    /// said about it.
    pub notes: Vec<(Bounds<Pixels>, usize)>,
    pub over_note: Option<(Bounds<Pixels>, usize)>,
    pub told: Option<Told>,
    /// The search in the file, while it is open. `wants_bar`: a key asked for it.
    pub bar: Option<find::FindBar>,
    wants_bar: Option<bool>,
    /// The name under the pointer while ⌘ is held, which a click goes to.
    link: Option<Range<usize>>,
    same: Option<Same>,
    pub assist: Assist,
    /// Text an input method is still composing, in chars.
    composing: Option<Range<usize>>,
    /// Put the cursor's line a third down at the next drawing.
    center: bool,
}

/// The lines that have the selected word, for the marks beside the scroll bar.
struct Same {
    version: u64,
    text: String,
    lines: Vec<usize>,
}

impl EventEmitter<EditorEvent> for EditorView {}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The macOS clipboard, remembering whether whole lines were copied.
struct Pasteboard<'a>(&'a App);

impl Clipboard for Pasteboard<'_> {
    fn set(&mut self, yank: Yank) {
        let kind = if yank.linewise { "lines" } else { "text" };
        self.0
            .write_to_clipboard(ClipboardItem::new_string_with_metadata(
                yank.text,
                kind.into(),
            ));
    }

    fn get(&mut self) -> Option<Yank> {
        let item = self.0.read_from_clipboard()?;
        Some(Yank {
            linewise: item.metadata().is_some_and(|m| m == "lines"),
            text: item.text()?,
        })
    }
}

impl EditorView {
    pub fn new(
        doc: Document,
        worker: SyntaxWorker,
        vim: bool,
        auto_close: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut ed = Editor::new(vim);
        ed.auto_close = auto_close;
        // At the top, also when unsaved work was just put back into the document.
        ed.sync(&doc);
        ed.goto_line(&doc, 0, 0);
        let mut view = Self {
            path: doc.path.clone(),
            file: Rc::new(RefCell::new(doc)),
            ed,
            focus: cx.focus_handle(),
            worker,
            theme,
            part: 0.,
            scroll_x: 0.,
            widest: None,
            turns: Turns::default(),
            zoom_at: None,
            lines: Vec::new(),
            text: Bounds::default(),
            bounds: Bounds::default(),
            cell: 8.,
            grabbed: None,
            grabbed_across: None,
            saving: Rc::default(),
            marks: Arc::default(),
            problems: Arc::default(),
            blame: None,
            who: false,
            inline: false,
            notes: Vec::new(),
            over_note: None,
            told: None,
            bar: None,
            wants_bar: None,
            link: None,
            same: None,
            assist: Assist::default(),
            composing: None,
            center: false,
        };
        view.parse();
        view
    }

    /// Another view of the same file, at the same place.
    pub fn twin(&self, focus: FocusHandle) -> Self {
        let mut ed = Editor::new(self.ed.vim.is_some());
        ed.auto_close = self.ed.auto_close;
        ed.scroll_line = self.ed.scroll_line;
        ed.sync(&self.doc());
        let (line, col) = self.place();
        ed.goto_line(&self.doc(), line, col);
        Self {
            file: self.file.clone(),
            path: self.path.clone(),
            ed,
            focus,
            worker: self.worker.clone(),
            theme: self.theme,
            part: self.part,
            scroll_x: self.scroll_x,
            widest: None,
            turns: Turns::default(),
            zoom_at: None,
            lines: Vec::new(),
            text: Bounds::default(),
            bounds: Bounds::default(),
            cell: self.cell,
            grabbed: None,
            grabbed_across: None,
            saving: self.saving.clone(),
            marks: self.marks.clone(),
            problems: self.problems.clone(),
            blame: self.blame.clone(),
            who: self.who,
            inline: self.inline,
            notes: Vec::new(),
            over_note: None,
            told: None,
            bar: None,
            wants_bar: None,
            link: None,
            same: None,
            assist: Assist::default(),
            composing: None,
            center: false,
        }
    }

    /// The text now; ropes share it, so this copies nothing.
    pub fn rope(&self) -> ropey::Rope {
        self.doc().text().clone()
    }

    pub fn doc(&self) -> Ref<'_, Document> {
        self.file.borrow()
    }

    pub fn doc_mut(&self) -> RefMut<'_, Document> {
        self.file.borrow_mut()
    }

    /// Another view of the file edited it, saved it or reloaded it.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        self.ed.sync(&self.file.borrow());
        cx.notify();
    }

    pub fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }

    /// The file was moved.
    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.doc_mut().path = Some(path.clone());
        self.path = Some(path);
        cx.notify();
    }

    #[cfg(test)]
    pub fn size(&self) -> crate::base::sizes::Sizes {
        self.theme.size
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        let (old, new) = (self.theme.size, theme.size);
        self.theme = theme;
        if let Some(bar) = &self.bar {
            for input in [&bar.query, &bar.with] {
                input.update(cx, |i, _| i.theme = theme);
            }
        }
        let at = self.zoom_at.take();
        if old.code_row != new.code_row {
            let height = f32::from(self.text.size.height);
            // The line at the pointer keeps its place, or else the cursor's, if it is seen.
            let cursor = self.place().0 as f32 * old.code_row
                - (self.ed.scroll_line as f32 * old.code_row + self.part);
            let at = at.unwrap_or(cursor);
            let at = if (0. ..height).contains(&at) { at } else { 0. };
            let row = self.ed.scroll_line as f32 + (self.part + at) / old.code_row;
            self.scroll_to(row * new.code_row - at);
            self.scroll_x *= new.code / old.code;
        }
        cx.notify();
    }

    /// Puts the cursor there (0-based) and shows it.
    pub fn go(&mut self, line: usize, col: usize, cx: &mut Context<Self>) {
        self.ed.goto_line(&self.file.borrow(), line, col);
        self.center = true;
        self.touched(cx);
    }

    pub fn place(&self) -> (usize, usize) {
        self.ed.cursor_line_col(&self.file.borrow())
    }

    pub fn selected_text(&self) -> Option<String> {
        let r = self.ed.primary();
        let (from, to) = (r.anchor.min(r.head), r.anchor.max(r.head));
        (from < to).then(|| self.doc().text().slice(from..to).to_string())
    }

    /// The first and last selected line, else the cursor's.
    pub fn selected_lines(&self) -> (usize, usize) {
        let r = self.ed.primary();
        let (from, to) = (r.anchor.min(r.head), r.anchor.max(r.head));
        let text = self.rope();
        // A selection that ends at the start of a line does not include it.
        let last = if to > from { to - 1 } else { to };
        (text.char_to_line(from), text.char_to_line(last))
    }

    pub fn next_problem(&mut self, forward: bool, cx: &mut Context<Self>) {
        let here = self.place();
        let found = if forward {
            let after = self.problems.iter().find(|d| d.start > here);
            after.or(self.problems.first())
        } else {
            let before = self.problems.iter().rev().find(|d| d.start < here);
            before.or(self.problems.last())
        };
        match found.map(|d| d.start) {
            Some((line, col)) => self.go(line, col, cx),
            None => cx.emit(EditorEvent::Message("No problems in this file".into())),
        }
    }

    /// The worst problem on the cursor's line.
    pub fn problem_here(&self) -> Option<&Diagnostic> {
        let line = self.place().0;
        let here = self.problems.iter().filter(|d| d.on_line(line));
        here.min_by_key(|d| d.severity)
    }

    fn parse(&mut self) {
        let job = self.doc_mut().syntax_job();
        if let Some(job) = job {
            self.worker.submit(job);
        }
    }

    pub fn parsed(&mut self, p: Parsed, cx: &mut Context<Self>) {
        if self.doc_mut().install_tree(p.version, p.tree, p.injections) {
            cx.notify();
        }
    }

    pub fn on_disk(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let change = self.doc_mut().on_disk_change(bytes);
        match change {
            DiskChange::Unchanged => return,
            DiskChange::Reloaded => {
                self.ed.sync(&self.file.borrow());
                self.parse();
            }
            DiskChange::Conflict => cx.emit(EditorEvent::Message(format!(
                "{} changed on disk while you have unsaved edits",
                self.doc().display_name()
            ))),
        }
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    /// A formatter's or linter's edits: one step to undo, back to this selection.
    pub fn rewrite(
        &mut self,
        edits: Vec<(std::ops::Range<usize>, String)>,
        cx: &mut Context<Self>,
    ) {
        let at = self.ed.selection.clone();
        self.doc_mut().rewrite(edits, at);
        self.ed.sync(&self.file.borrow());
        self.touched(cx);
    }

    /// Writes the file off the main thread. The task ends with whether it worked.
    pub fn save(&mut self, cx: &mut Context<Self>) -> gpui::Task<bool> {
        let Some(path) = self.path.clone() else {
            return gpui::Task::ready(false);
        };
        if self.saving.get() {
            return gpui::Task::ready(false);
        }
        self.saving.set(true);
        let (rope, encoding, node) = self.doc().save_snapshot();
        let write = cx
            .background_executor()
            .spawn(async move { files::save(&path, &rope, encoding) });
        cx.spawn(async move |this, cx| {
            let result = write.await;
            this.update(cx, |this, cx| {
                this.saving.set(false);
                let ok = result.is_ok();
                match result {
                    Ok(hash) => {
                        this.doc_mut().mark_saved(node, hash);
                        cx.emit(EditorEvent::Changed);
                        cx.emit(EditorEvent::Saved);
                    }
                    Err(e) => cx.emit(EditorEvent::Message(format!("Could not save: {e}"))),
                }
                cx.notify();
                ok
            })
            .unwrap_or(false)
        })
    }

    /// After anything that may have edited the text or moved the cursor.
    pub fn touched(&mut self, cx: &mut Context<Self>) {
        self.assist.info = None;
        self.told = None;
        let before = self.ed.scroll_line;
        self.ed.ensure_cursor_visible(&self.file.borrow());
        let (line, col) = self.ed.cursor_line_col(&self.file.borrow());
        if self.ed.scroll_line != before || line <= self.ed.scroll_line {
            self.part = 0.;
        }
        // Close enough for sideways scrolling; drawing uses the shaped text.
        let col = hefest_editor::graphemes::visual_col(
            self.doc().text().line(line),
            col,
            self.doc().tab_width,
        );
        let x = col as f32 * self.cell;
        let width = f32::from(self.text.size.width);
        if width > 0. {
            if x < self.scroll_x {
                self.scroll_x = (x - 4. * self.cell).max(0.);
            } else if x + 3. * self.cell > self.scroll_x + width {
                self.scroll_x = x + 6. * self.cell - width;
            }
        }
        self.parse();
        cx.emit(EditorEvent::Changed);
        self.follow_typing(cx);
    }

    /// Runs a key the way the terminal app would. `false` if the editor has no use for it.
    fn press(&mut self, key: Key, cx: &mut Context<Self>) -> bool {
        if self.told.take().is_some() && key.code == KeyCode::Esc {
            cx.notify();
            return true;
        }
        // Esc puts away what is said about a name, and does nothing else then.
        if self.assist.info.take().is_some() {
            cx.notify();
            if key.code == KeyCode::Esc && self.ed.vim.is_none() {
                return true;
            }
        }
        let typing = &mut self.assist.typing;
        let done = typing.press(key, &mut self.file.borrow_mut(), &mut self.ed);
        if self.accepted(done, cx) {
            return true;
        }
        let (types, version) = (self.types(), self.doc().version());
        let outcome = self
            .ed
            .handle_key(&mut self.file.borrow_mut(), key, &mut Pasteboard(cx));
        // The search has a bar here.
        let find = |p: &hefest_editor::editor::Prompt| {
            let kind = matches!(p.kind, PromptKind::Find | PromptKind::Replace);
            kind && !p.vim_style && !p.aside
        };
        if let Some(p) = self.ed.prompt.take_if(|p| find(p)) {
            self.wants_bar = Some(p.kind == PromptKind::Replace);
        }
        match outcome {
            Outcome::Ignored => return false,
            Outcome::Save | Outcome::SaveAndClose => cx.emit(EditorEvent::Save),
            Outcome::Say { text, .. } => {
                self.touched(cx);
                cx.emit(EditorEvent::Message(text));
                return true;
            }
            Outcome::Close => cx.emit(EditorEvent::Close),
            Outcome::Find(request) => cx.emit(EditorEvent::Find(request)),
            Outcome::Info => self.show_info(cx),
            Outcome::Consumed => {}
        }
        self.assist.letter = match key.code {
            KeyCode::Char(c) if types && self.doc().version() != version => Some(c),
            _ => None,
        };
        self.touched(cx);
        true
    }

    pub fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // What a field of the search has no use for is not for the text either.
        if self.composing.is_some() || !self.focus.is_focused(window) {
            return;
        }
        let nothing = self.told.is_none()
            && self.assist.info.is_none()
            && self.assist.typing.list.is_none()
            && self.ed.selection.ranges().len() == 1;
        if e.keystroke.key == "escape" && self.bar.is_some() && self.types() && nothing {
            self.close_find(window, cx);
            return cx.stop_propagation();
        }
        let Some(key) = to_key(&e.keystroke) else {
            return;
        };
        // Letters come back through macOS, which knows about dead keys and input methods.
        let letter = matches!(key.code, KeyCode::Char(_)) && key.mods == Mods::NONE;
        if letter && self.types() {
            return;
        }
        if self.press(key, cx) {
            cx.stop_propagation();
        }
    }

    /// Whether letters are text here, not vim commands.
    pub fn types(&self) -> bool {
        self.ed.asks()
            || self
                .ed
                .vim
                .as_ref()
                .is_none_or(|v| v.mode == hefest_editor::vim::Mode::Insert)
    }

    /// The menu's version of a `ctrl` shortcut.
    fn ctrl(&mut self, c: char, cx: &mut Context<Self>) {
        self.press(Key::new(KeyCode::Char(c), Mods::CTRL), cx);
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.ed.undo(&mut self.file.borrow_mut());
        self.touched(cx);
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.ed.redo(&mut self.file.borrow_mut());
        self.touched(cx);
    }

    /// The name at the cursor, whole: `shop-price` in a page, a path in quotes.
    pub fn name_here(&self) -> Option<String> {
        self.name_at(self.ed.primary().head).map(|n| n.0)
    }

    /// What a click goes to there, and its range.
    fn name_at(&self, at: usize) -> Option<(String, Range<usize>)> {
        let rope = self.rope();
        if let Some(path) = &self.path
            && rope.len_bytes() <= NAMED
            && let Some(found) = hefest_editor::markup::name_at(path, &rope.to_string(), at)
        {
            return Some(found);
        }
        let (range, _) = hefest_editor::editor::thing_at(&rope, at, &[])?;
        Some((rope.slice(range.clone()).to_string(), range))
    }

    /// Whether a name leads somewhere: words in comments, and the language's own, do not.
    fn leads(&self, name: &Range<usize>) -> bool {
        let rope = self.rope();
        if let Some(path) = self.path.as_ref().filter(|_| rope.len_bytes() <= NAMED) {
            let byte = rope.char_to_byte(name.start.min(rope.len_chars()));
            let spot = hefest_editor::markup::spot(path, &rope.to_string(), byte);
            if spot.is_some_and(|s| s.is_native()) {
                return false;
            }
        }
        let Some(syntax) = &self.doc().syntax else {
            return true;
        };
        let end = rope.len_chars();
        let bytes = rope.char_to_byte(name.start.min(end))..rope.char_to_byte(name.end.min(end));
        let spans = syntax.highlight(&rope, bytes.clone());
        let over = |s: &&hefest_editor::syntax::Span| s.start <= bytes.start && s.end >= bytes.end;
        let hl = spans.iter().rfind(over).map(|s| s.hl);
        !matches!(hl, Some(Hl::Comment | Hl::Keyword | Hl::Number))
    }

    #[cfg(test)]
    pub fn link(&self) -> Option<Range<usize>> {
        self.link.clone()
    }

    /// The lines marked beside the scroll bar.
    #[cfg(test)]
    pub fn marked_lines(&self) -> Vec<usize> {
        self.same.as_ref().map_or(vec![], |s| s.lines.clone())
    }

    /// The pointer is there, with ⌘ held or not.
    pub fn point_link(&mut self, at: Option<usize>, held: bool, cx: &mut Context<Self>) {
        let at = at.filter(|_| held);
        if let (Some(at), Some(link)) = (at, &self.link)
            && link.contains(&at)
        {
            return;
        }
        let link = at.and_then(|at| self.name_at(at)).map(|n| n.1);
        let link = link.filter(|r| self.leads(r));
        if link != self.link {
            self.link = link;
            cx.notify();
        }
    }

    fn go_to_line(&mut self, _: &GoToLine, _: &mut Window, cx: &mut Context<Self>) {
        self.ed
            .open_prompt(&self.file.borrow(), PromptKind::GotoLine);
        cx.notify();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.ed.asks() {
            if let Some(yank) = Pasteboard(cx).get() {
                self.ed
                    .handle_paste(&mut self.file.borrow_mut(), &yank.text);
            }
            self.touched(cx);
        } else {
            self.ctrl('v', cx);
        }
    }
}

/// For code and diffs, a step.
pub fn zoom_action(up: bool) -> Box<dyn gpui::Action> {
    if up {
        Box::new(ZoomIn)
    } else {
        Box::new(ZoomOut)
    }
}

impl EditorView {
    /// Takes out what the input method wants replaced: `range` (UTF-16), else its own
    /// unfinished text.
    fn drop_composed(&mut self, range: Option<Range<usize>>) {
        if self.ed.asks() {
            return;
        }
        let rope = self.rope();
        let end = rope.len_utf16_cu();
        let range = range
            .map(|r| rope.utf16_cu_to_char(r.start.min(end))..rope.utf16_cu_to_char(r.end.min(end)))
            .or(self.composing.take());
        self.composing = None;
        if let Some(r) = range.filter(|r| !r.is_empty()) {
            self.ed.selection = hefest_editor::Selection::point(r.end);
            self.ed.move_to(&self.file.borrow(), true, |_, _| r.start);
            self.ed.delete_backward(&mut self.file.borrow_mut());
        }
    }
}
