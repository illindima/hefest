//! An open file: Hefest's editor engine (cursors, undo, search, tree-sitter), drawn with GPUI.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementInputHandler,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, Hsla, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent,
    ShapedLine, SharedString, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, canvas,
    div, fill, font, point, prelude::*, px, size,
};
use hefest_core::model::agent::ago;
use hefest_core::model::diagnostic::Diagnostic;
use hefest_core::model::git::BlameLine;
use hefest_core::{Action, Key, KeyCode, Mods};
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

/// Longer lines are cut on screen (the file keeps them whole).
const MAX_LINE_CHARS: usize = 4000;
const BAR: f32 = 12.;
/// Characters of the column that says who wrote the lines, and when.
const WHO: usize = 20;

pub enum EditorEvent {
    Changed,
    /// `:w`: the window saves, since it may format first.
    Save,
    Saved,
    Message(String),
    /// Something the terminal app would do for the whole window (`:q`, find in files).
    Action(Action),
    /// ⌘-click on a name.
    Definition,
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

    fn char_at(&self, x: Pixels) -> usize {
        let byte = self.shaped.closest_index_for_x(x);
        self.first_char
            + self
                .starts
                .partition_point(|s| *s < byte)
                .min(self.starts.len() - 1)
    }
}

struct Frame {
    text: Bounds<Pixels>,
    behind: Vec<(Bounds<Pixels>, Hsla)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    numbers: Vec<(Point<Pixels>, ShapedLine)>,
    carets: Vec<Bounds<Pixels>>,
    /// Changed lines, and squiggles under problems.
    bars: Vec<(Bounds<Pixels>, Hsla)>,
    waves: Vec<(Point<Pixels>, Pixels, Hsla)>,
    thumb: Option<Bounds<Pixels>>,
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
    turns: Turns,
    /// Where the wheel zooms, below the top edge: the line there stays there.
    zoom_at: Option<f32>,
    lines: Vec<Line>,
    text: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    cell: f32,
    /// Dragging the scroll bar: where on the thumb it was grabbed.
    grabbed: Option<f32>,
    saving: Rc<Cell<bool>>,
    /// Lines changed since the last commit or staging.
    pub marks: Arc<Vec<(Range<u32>, Mark)>>,
    pub problems: Arc<Vec<Diagnostic>>,
    pub blame: Option<Arc<Vec<BlameLine>>>,
    pub assist: Assist,
    /// Text an input method is still composing, in chars.
    composing: Option<Range<usize>>,
    /// Put the cursor's line a third down at the next drawing.
    center: bool,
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
            turns: Turns::default(),
            zoom_at: None,
            lines: Vec::new(),
            text: Bounds::default(),
            bounds: Bounds::default(),
            cell: 8.,
            grabbed: None,
            saving: Rc::default(),
            marks: Arc::default(),
            problems: Arc::default(),
            blame: None,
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
            turns: Turns::default(),
            zoom_at: None,
            lines: Vec::new(),
            text: Bounds::default(),
            bounds: Bounds::default(),
            cell: self.cell,
            grabbed: None,
            saving: self.saving.clone(),
            marks: self.marks.clone(),
            problems: self.problems.clone(),
            blame: self.blame.clone(),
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
        match outcome {
            Outcome::Ignored => return false,
            Outcome::Save | Outcome::SaveAndClose => cx.emit(EditorEvent::Save),
            Outcome::Action(Action::SetStatus { text, .. }) => {
                self.touched(cx);
                cx.emit(EditorEvent::Message(text));
                return true;
            }
            Outcome::Action(a) => cx.emit(EditorEvent::Action(a)),
            Outcome::Consumed => {}
        }
        self.assist.letter = match key.code {
            KeyCode::Char(c) if types && self.doc().version() != version => Some(c),
            _ => None,
        };
        self.touched(cx);
        true
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.composing.is_some() {
            return;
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
        self.ed.prompt.is_some()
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

    fn find(&mut self, _: &Find, _: &mut Window, cx: &mut Context<Self>) {
        self.ed.open_prompt(&self.file.borrow(), PromptKind::Find);
        cx.notify();
    }

    fn replace(&mut self, _: &Replace, _: &mut Window, cx: &mut Context<Self>) {
        self.ed
            .open_prompt(&self.file.borrow(), PromptKind::Replace);
        cx.notify();
    }

    fn go_to_line(&mut self, _: &GoToLine, _: &mut Window, cx: &mut Context<Self>) {
        self.ed
            .open_prompt(&self.file.borrow(), PromptKind::GotoLine);
        cx.notify();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.ed.prompt.is_some() {
            if let Some(yank) = Pasteboard(cx).get() {
                self.ed
                    .handle_paste(&mut self.file.borrow_mut(), &yank.text);
            }
            self.touched(cx);
        } else {
            self.ctrl('v', cx);
        }
    }

    fn scroll_px(&self) -> f32 {
        self.ed.scroll_line as f32 * self.theme.size.code_row + self.part
    }

    fn max_scroll(&self) -> f32 {
        let all = self.doc().text().len_lines() as f32 * self.theme.size.code_row;
        (all - f32::from(self.bounds.size.height)).max(0.)
    }

    fn scroll_to(&mut self, y: f32) {
        let y = y.clamp(0., self.max_scroll());
        self.ed.scroll_line = (y / self.theme.size.code_row) as usize;
        self.part = y - self.ed.scroll_line as f32 * self.theme.size.code_row;
    }

    #[cfg(test)]
    pub fn middle(&self) -> Point<Pixels> {
        self.text.center()
    }

    /// The line drawn there.
    #[cfg(test)]
    pub fn line_at(&self, p: Point<Pixels>) -> usize {
        let y = f32::from(p.y - self.text.top()) + self.part;
        self.ed.scroll_line + (y / self.theme.size.code_row) as usize
    }

    fn on_wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.modifiers.secondary(cx) {
            cx.stop_propagation();
            if let Some(up) = self.turns.turn(e.delta) {
                self.assist.close();
                self.zoom_at = Some(f32::from(e.position.y - self.text.top()));
                window.dispatch_action(zoom_action(up), cx);
            }
            return;
        }
        let d = e.delta.pixel_delta(px(self.theme.size.code_row));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        self.assist.close();
        // A trackpad always drifts a little: follow the direction that was meant.
        if dy.abs() >= dx.abs() {
            self.scroll_to(self.scroll_px() - dy);
        } else {
            let widest = self
                .lines
                .iter()
                .map(|l| f32::from(l.shaped.width()))
                .fold(0., f32::max);
            let max = (widest + 4. * self.cell - f32::from(self.text.size.width)).max(0.);
            self.scroll_x = (self.scroll_x - dx).clamp(0., max.max(self.scroll_x.min(widest)));
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn char_at(&self, p: Point<Pixels>) -> usize {
        let row = (f32::from(p.y - self.text.top()) + self.part).max(0.) / self.theme.size.code_row;
        let wanted = self.ed.scroll_line + row as usize;
        let Some(line) = self
            .lines
            .iter()
            .find(|l| l.index == wanted)
            .or(self.lines.last())
        else {
            return 0;
        };
        line.char_at(p.x - self.text.left() + px(self.scroll_x))
    }

    fn thumb(&self) -> Option<Bounds<Pixels>> {
        let max = self.max_scroll();
        if max <= 0. {
            return None;
        }
        let h = f32::from(self.bounds.size.height);
        let len = (h * h / (h + max)).max(28.);
        let top = (h - len) * self.scroll_px() / max;
        Some(Bounds::new(
            point(
                self.bounds.right() - px(BAR - 3.),
                self.bounds.top() + px(top),
            ),
            size(px(6.), px(len)),
        ))
    }

    fn on_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if e.position.x > self.bounds.right() - px(BAR)
            && let Some(thumb) = self.thumb()
        {
            let at = f32::from(e.position.y - thumb.top());
            let inside = at >= 0. && at <= f32::from(thumb.size.height);
            self.grabbed = Some(if inside {
                at
            } else {
                f32::from(thumb.size.height) / 2.
            });
            self.drag_bar(e.position.y);
        } else {
            self.assist.close();
            let pos = self.char_at(e.position);
            let define = e.modifiers.secondary(cx);
            self.ed.mouse(
                &self.file.borrow(),
                MouseAction::Press {
                    pos,
                    clicks: ((e.click_count.max(1) - 1) % 3 + 1) as u8,
                    extend: e.modifiers.shift,
                    add: e.modifiers.alt,
                },
            );
            cx.emit(EditorEvent::Changed);
            if define {
                self.ed.mouse(&self.file.borrow(), MouseAction::Release);
                cx.emit(EditorEvent::Definition);
            }
        }
        cx.notify();
    }

    fn on_right(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.assist.close();
        let pos = self.char_at(e.position);
        let r = self.ed.primary();
        if !(r.anchor.min(r.head)..r.anchor.max(r.head)).contains(&pos) {
            let press = MouseAction::Press {
                pos,
                clicks: 1,
                extend: false,
                add: false,
            };
            self.ed.mouse(&self.file.borrow(), press);
            self.ed.mouse(&self.file.borrow(), MouseAction::Release);
        }
        cx.emit(EditorEvent::Menu(e.position));
        cx.notify();
    }

    /// Where something about the cursor's line is shown.
    pub fn below_caret(&self) -> Point<Pixels> {
        let index = self.doc().text().char_to_line(self.ed.primary().head);
        let row = (index as f32 - self.ed.scroll_line as f32).max(0.) + 1.;
        let y = self.text.top() + px(row * self.theme.size.code_row - self.part + 4.);
        point(self.text.left(), y.min(self.text.bottom()))
    }

    /// The character under the pointer, if there is text there.
    fn under(&self, p: Point<Pixels>) -> Option<usize> {
        if !self.text.contains(&p) {
            return None;
        }
        let row = (f32::from(p.y - self.text.top()) + self.part) / self.theme.size.code_row;
        let index = self.ed.scroll_line + row as usize;
        let line = self.lines.iter().find(|l| l.index == index)?;
        let x = p.x - self.text.left() + px(self.scroll_x);
        if x > line.shaped.width() {
            return None;
        }
        // The one it is on, not the gap it is nearest to.
        let byte = line.shaped.index_for_x(x)?;
        let after = line.starts.partition_point(|s| *s <= byte);
        Some(line.first_char + after.saturating_sub(1))
    }

    fn on_hover(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.pressed_button.is_none() {
            self.point_at(self.under(e.position), cx);
        }
    }

    /// The top left corner of a character, if its line is on screen.
    pub fn corner_of(&self, at: usize) -> Option<(Pixels, Pixels)> {
        let index = self.doc().text().char_to_line(at);
        let line = self.lines.iter().find(|l| l.index == index)?;
        let row = (index - self.ed.scroll_line.min(index)) as f32;
        Some((
            self.text.left() - px(self.scroll_x) + line.x(at - line.first_char),
            self.text.top() + px(row * self.theme.size.code_row - self.part),
        ))
    }

    fn drag_bar(&mut self, y: Pixels) {
        if let (Some(grabbed), Some(thumb)) = (self.grabbed, self.thumb()) {
            let room = f32::from(self.bounds.size.height - thumb.size.height).max(1.);
            let top = f32::from(y - self.bounds.top()) - grabbed;
            self.scroll_to(top / room * self.max_scroll());
        }
    }

    fn on_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.grabbed.is_some() {
            self.drag_bar(e.position.y);
        } else if self.ed.is_dragging() {
            // Past an edge, the text moves along.
            if e.position.y < self.bounds.top() {
                self.scroll_to(self.scroll_px() - self.theme.size.code_row);
            } else if e.position.y > self.bounds.bottom() {
                self.scroll_to(self.scroll_px() + self.theme.size.code_row);
            }
            let pos = self.char_at(e.position);
            self.ed
                .mouse(&self.file.borrow(), MouseAction::Drag { pos });
            cx.emit(EditorEvent::Changed);
        } else {
            return;
        }
        cx.notify();
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Frame {
        let t = self.theme;
        let mono = font(t.size.mono);
        let sys = window.text_system().clone();
        let id = sys.resolve_font(&mono);
        self.cell = f32::from(sys.layout_width(id, px(self.theme.size.code), 'm')).max(1.);
        let rope = self.rope();
        let total = rope.len_lines();
        let digits = total.to_string().len().max(3);
        let blame = self.blame.clone();
        let who = blame.as_ref().map_or(0, |_| WHO + 3);
        let gutter = (who + digits + 3) as f32 * self.cell;
        self.bounds = bounds;
        self.text = Bounds::from_corners(
            point(bounds.left() + px(gutter), bounds.top()),
            point(bounds.right() - px(BAR), bounds.bottom()),
        );
        self.ed.view_height = (f32::from(bounds.size.height) / self.theme.size.code_row) as usize;
        self.ed.view_width = usize::MAX / 4;
        self.ed.sync(&self.file.borrow());
        if std::mem::take(&mut self.center) {
            let line = self.ed.cursor_line_col(&self.file.borrow()).0;
            self.ed.scroll_line = line.saturating_sub(self.ed.view_height / 3);
            self.part = 0.;
        }
        // The window may have grown, or the file shrunk.
        self.scroll_to(self.scroll_px());

        let rope = self.rope();
        let first = self.ed.scroll_line.min(total - 1);
        let last = (first + self.ed.view_height + 2).min(total);
        let shown = rope.line_to_byte(first)..rope.line_to_byte(last);
        let spans = self
            .doc()
            .syntax
            .as_ref()
            .map(|s| s.highlight(&rope, shown.clone()))
            .unwrap_or_default();
        let found: Vec<Range<usize>> = self
            .ed
            .active_search()
            .map(|s| s.find_in(&rope, shown))
            .unwrap_or_default()
            .into_iter()
            .map(|r| rope.byte_to_char(r.start)..rope.byte_to_char(r.end))
            .collect();

        let mut frame = Frame {
            text: self.text,
            behind: Vec::new(),
            lines: Vec::new(),
            numbers: Vec::new(),
            carets: Vec::new(),
            bars: Vec::new(),
            waves: Vec::new(),
            thumb: None,
        };
        let (cursor_line, _) = self.ed.cursor_line_col(&self.file.borrow());
        let ranges = self.ed.selection.ranges();
        let plain = ranges.len() == 1 && ranges[0].is_empty();
        for (lines, mark) in self.marks.iter() {
            let (from, to) = (lines.start as usize, lines.end as usize);
            if to <= first || from >= last {
                continue;
            }
            let y = |line: usize| {
                bounds.top()
                    + px((line as f32 - first as f32) * self.theme.size.code_row - self.part)
            };
            let x = self.text.left() - px(self.cell);
            let (top, bottom, color) = match mark {
                Mark::Added => (y(from), y(to), t.added),
                Mark::Modified => (y(from), y(to), t.modified),
                Mark::Deleted => (y(from) - px(2.), y(from) + px(2.), t.removed),
            };
            frame.bars.push((
                Bounds::from_corners(point(x, top), point(x + px(3.), bottom)),
                color,
            ));
        }
        let mut lines = Vec::new();
        for index in first..last {
            let y =
                bounds.top() + px((index - first) as f32 * self.theme.size.code_row - self.part);
            let left = self.text.left() - px(self.scroll_x);
            let line = shape(&self.doc(), index, &spans, &mono, &t, window);
            let end = line.first_char + line.starts.len() - 1;
            if index == cursor_line && plain {
                frame.behind.push((
                    Bounds::new(
                        point(bounds.left(), y),
                        size(bounds.size.width, px(self.theme.size.code_row)),
                    ),
                    t.current_line,
                ));
            }
            let mut mark = |from: usize, to: usize, color: Hsla| {
                if from > end || to < line.first_char || from == to {
                    return;
                }
                let x0 = line.x(from.saturating_sub(line.first_char));
                let mut x1 = line.x(to - line.first_char);
                if to > end {
                    // The line break is part of the selection.
                    x1 += px(self.cell / 2.);
                }
                frame.behind.push((
                    Bounds::from_corners(
                        point(left + x0, y),
                        point(left + x1, y + px(self.theme.size.code_row)),
                    ),
                    color,
                ));
            };
            for r in &found {
                mark(r.start, r.end, t.found);
            }
            for r in ranges {
                mark(r.from(), r.to(), t.selection);
            }
            for r in ranges {
                let own_end = index + 1 == total || r.head <= end;
                if r.head >= line.first_char && r.head <= end && own_end {
                    frame.carets.push(Bounds::new(
                        point(left + line.x(r.head - line.first_char) - px(1.), y + px(1.)),
                        size(px(2.), px(self.theme.size.code_row - 2.)),
                    ));
                }
            }
            let mut worst = None;
            for d in self.problems.iter().filter(|d| d.on_line(index)) {
                worst = Some(
                    worst.map_or(d.severity, |w: hefest_core::model::diagnostic::Severity| {
                        w.min(d.severity)
                    }),
                );
                let from = if d.start.0 == index { d.start.1 } else { 0 };
                let to = if d.end.0 == index {
                    d.end.1
                } else {
                    line.starts.len() - 1
                };
                let (x0, x1) = (line.x(from), line.x(to.max(from)));
                frame.waves.push((
                    point(left + x0, y + px(self.theme.size.code_row - 4.)),
                    (x1 - x0).max(px(self.cell)),
                    t.severity(d.severity),
                ));
            }
            if index == cursor_line
                && let Some((note, color)) = self.note(index, &t)
            {
                let note = plain_line(note.into(), &mono, t.size.code, color, window);
                let x = left + line.shaped.width() + px(3. * self.cell);
                frame.lines.push((point(x, y), note));
            }
            let number: SharedString = (index + 1).to_string().into();
            let color = match worst {
                Some(s) => t.severity(s),
                None if index == cursor_line => t.dim,
                None => t.faint,
            };
            let number = plain_line(number, &mono, t.size.code, color, window);
            frame.numbers.push((
                point(self.text.left() - px(1.8 * self.cell) - number.width(), y),
                number,
            ));
            let by = blame.as_ref().and_then(|b| b.get(index));
            // Once for lines that came together.
            let above = blame.as_ref().and_then(|b| b.get(index.checked_sub(1)?));
            if let Some(b) = by
                && (index == first || above.is_none_or(|a| a.short != b.short))
            {
                let who = plain_line(who_and_when(b).into(), &mono, t.size.code, t.faint, window);
                let x = bounds.left() + px(1.5 * self.cell);
                frame.numbers.push((point(x, y), who));
            }
            frame.lines.push((point(left, y), line.shaped.clone()));
            lines.push(line);
        }
        self.lines = lines;
        frame.thumb = self.thumb();
        frame
    }

    /// Beside the cursor's line: what is wrong with it, or who wrote it.
    fn note(&self, line: usize, t: &Theme) -> Option<(String, Hsla)> {
        if let Some(d) = self.problem_here() {
            let text = hefest_brain::one_line(&d.full(), 160);
            return Some((text, t.severity(d.severity).opacity(0.8)));
        }
        let b = self.blame.as_ref()?.get(line)?;
        let text = if b.uncommitted {
            "Not committed yet".to_string()
        } else {
            let now = hefest_sys::now();
            let when = ago(u64::try_from(b.time).unwrap_or(0), now);
            format!("{}, {when} ago: {}", b.author, b.summary)
        };
        Some((hefest_brain::one_line(&text, 160), t.faint))
    }

    /// The find and go-to-line fields.
    fn prompt(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = self.ed.prompt.as_ref()?;
        let t = self.theme;
        let field = |text: &str, empty: &'static str, active: bool| {
            div()
                .flex()
                .items_center()
                .h(px(t.size.control))
                .flex_1()
                .min_w(px(120.))
                .max_w(px(230.))
                .px_2()
                .rounded_md()
                .bg(t.plate)
                .border_1()
                .border_color(if active { t.ember } else { t.line })
                .overflow_hidden()
                .map(|d| {
                    if text.is_empty() {
                        d.text_color(t.faint)
                            .when(active, |d| d.child(caret(t.ember)))
                            .child(empty)
                    } else {
                        d.child(SharedString::from(text.to_string()))
                            .when(active, |d| d.child(caret(t.ember)))
                    }
                })
        };
        let finding = matches!(p.kind, PromptKind::Find | PromptKind::Replace);
        let count = finding
            .then(|| self.ed.active_search())
            .flatten()
            .filter(|_| !p.query.is_empty())
            .map(|s| match s.count(&self.rope(), 1000) {
                Some(0) => "none".to_string(),
                Some(n) => format!("{n} found"),
                None => "1000+".to_string(),
            });
        let empty = match p.kind {
            PromptKind::Find | PromptKind::Replace => "Find",
            PromptKind::GotoLine => "Go to line",
            PromptKind::Command => ":",
        };
        Some(
            div()
                .absolute()
                .top_2()
                .right_5()
                .left_5()
                .flex()
                .justify_end()
                .child(
                    div()
                        .p_2()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .items_center()
                        .gap_3()
                        .rounded_lg()
                        .bg(t.popup)
                        .border_1()
                        .border_color(t.line)
                        .shadow_lg()
                        .text_size(px(t.size.small))
                        .occlude()
                        .child(field(&p.query, empty, !p.in_replacement))
                        .when(p.kind == PromptKind::Replace, |d| {
                            d.child(field(&p.replacement, "Replace with", p.in_replacement))
                        })
                        .when(finding, |d| {
                            let toggle =
                                |id: &'static str, text: &'static str, key: char, on, what| {
                                    div()
                                        .id(id)
                                        .px_1()
                                        .rounded(px(4.))
                                        .text_color(if on { t.steel } else { t.dim })
                                        .when(on, |d| d.bg(t.steel.opacity(0.16)))
                                        .hover(|d| d.bg(t.hover))
                                        .tooltip(crate::base::ui::tip(what, "", t))
                                        .child(text)
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            let alt = Mods {
                                                alt: true,
                                                ..Mods::NONE
                                            };
                                            v.press(Key::new(KeyCode::Char(key), alt), cx);
                                        }))
                                };
                            let o = p.opts;
                            d.child(toggle(
                                "case",
                                "Aa",
                                'c',
                                o.case_sensitive == Some(true),
                                "Match case",
                            ))
                            .child(toggle("word", "ab", 'w', o.whole_word, "Whole words"))
                            .child(toggle(
                                "regex",
                                ".*",
                                'r',
                                o.regex,
                                "Regular expression",
                            ))
                        })
                        .children(count.map(|c| div().text_color(t.dim).min_w(px(50.)).child(c)))
                        .when(p.kind == PromptKind::Replace, |d| {
                            d.child(
                                crate::base::ui::button("all", "Replace all", false, t)
                                    .on_click(cx.listener(|v, _, _, cx| v.ctrl('a', cx))),
                            )
                        })
                        .children(
                            p.error
                                .clone()
                                .map(|e| div().text_color(t.removed).child(e)),
                        )
                        .child(
                            crate::base::ui::tool_button("close-find", "close", t)
                                .tooltip(crate::base::ui::tip("Close", "esc", t))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.press(Key::new(KeyCode::Esc, Mods::NONE), cx);
                                })),
                        ),
                ),
        )
    }
}

pub fn caret(color: Hsla) -> impl IntoElement {
    div().w(px(2.)).h(px(14.)).flex_none().bg(color)
}

/// `Ada Lovelace     3 d`, as wide as its column.
fn who_and_when(b: &BlameLine) -> String {
    if b.uncommitted {
        return "Not committed yet".into();
    }
    let when = ago(u64::try_from(b.time).unwrap_or(0), hefest_sys::now());
    let room = WHO.saturating_sub(when.chars().count() + 1);
    let mut name: String = b.author.chars().take(room).collect();
    if b.author.chars().count() > room {
        name.pop();
        name.push('…');
    }
    format!("{name:<room$} {when}")
}

fn plain_line(
    text: SharedString,
    font: &Font,
    size: f32,
    color: Hsla,
    window: &Window,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, px(size), &[run], None)
}

fn shape(
    doc: &Document,
    index: usize,
    spans: &[hefest_editor::syntax::Span],
    font: &Font,
    t: &Theme,
    window: &Window,
) -> Line {
    let rope = doc.text();
    let line = rope.line(index);
    let from = rope.line_to_byte(index);
    let count = hefest_editor::graphemes::line_len_without_break(line).min(MAX_LINE_CHARS);

    let mut kinds: Vec<Option<Hl>> = vec![None; line.len_bytes()];
    for s in spans {
        let a = s.start.max(from) - from;
        let b = s.end.saturating_sub(from).min(kinds.len());
        if a < b {
            kinds[a..b].fill(Some(s.hl));
        }
    }

    let mut text = String::with_capacity(count + 8);
    let mut starts = Vec::with_capacity(count + 1);
    let mut runs: Vec<TextRun> = Vec::new();
    let mut byte = 0;
    let mut col = 0;
    for c in line.chars().take(count) {
        starts.push(text.len());
        let before = text.len();
        match c {
            '\t' => {
                let n = doc.tab_width - col % doc.tab_width;
                text.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            c if c.is_control() => {
                text.push('•');
                col += 1;
            }
            c => {
                text.push(c);
                col += 1;
            }
        }
        let color = kinds[byte].map_or(t.text, |hl| t.syntax(hl));
        let len = text.len() - before;
        match runs.last_mut() {
            Some(run) if run.color == color => run.len += len,
            _ => runs.push(TextRun {
                len,
                font: font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }),
        }
        byte += c.len_utf8();
    }
    starts.push(text.len());
    Line {
        index,
        first_char: rope.line_to_char(index),
        starts,
        shaped: window
            .text_system()
            .shape_line(text.into(), px(t.size.code), &runs, None),
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, that) = (cx.entity(), cx.entity());
        if !self.focus.is_focused(window) {
            self.assist.typing.close();
        }
        let t = self.theme;
        div()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(t.plate)
            .text_color(t.text)
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(|v, _: &Cut, _, cx| v.ctrl('x', cx)))
            .on_action(cx.listener(|v, _: &Copy, _, cx| v.ctrl('c', cx)))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|v, _: &SelectAll, _, cx| {
                v.ed.select_all(&v.file.borrow());
                cx.notify();
            }))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::replace))
            .on_action(cx.listener(|v, _: &NextProblem, _, cx| v.next_problem(true, cx)))
            .on_action(cx.listener(|v, _: &PreviousProblem, _, cx| v.next_problem(false, cx)))
            .on_action(cx.listener(Self::go_to_line))
            .on_action(cx.listener(|v, _: &Suggest, _, cx| v.suggest(cx)))
            .on_action(cx.listener(|v, _: &ShowInfo, _, cx| v.show_info(cx)))
            .on_action(cx.listener(|v, _: &MoveLinesUp, _, cx| {
                v.ed.move_lines(&mut v.file.borrow_mut(), true);
                v.touched(cx);
            }))
            .on_action(cx.listener(|v, _: &MoveLinesDown, _, cx| {
                v.ed.move_lines(&mut v.file.borrow_mut(), false);
                v.touched(cx);
            }))
            .on_action(cx.listener(|v, _: &DuplicateLines, _, cx| {
                v.ed.duplicate_lines(&mut v.file.borrow_mut());
                v.touched(cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleComment, _, cx| {
                if !v.ed.toggle_comment(&mut v.file.borrow_mut()) {
                    cx.emit(EditorEvent::Message(
                        "This kind of file has no comments".into(),
                    ));
                }
                v.touched(cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right))
            .on_mouse_move(cx.listener(Self::on_hover))
            .on_hover(cx.listener(|v, on: &bool, _, cx| {
                if !on {
                    v.point_at(None, cx);
                }
            }))
            .on_scroll(cx.listener(Self::on_wheel))
            .child(
                canvas(
                    move |bounds, window, cx| this.update(cx, |v, _| v.layout(bounds, window)),
                    move |bounds, frame, window, cx| {
                        that.read(cx).listen(&that, window);
                        let focus = that.read(cx).focus.clone();
                        let handler = ElementInputHandler::new(bounds, that.clone());
                        window.handle_input(&focus, handler, cx);
                        let focused = that.read(cx).focus.is_focused(window);
                        paint(bounds, frame, &t, focused, window, cx);
                    },
                )
                .size_full(),
            )
            .children(self.prompt(cx))
            .children(self.draw_assist(window, cx))
    }
}

impl EditorView {
    /// Drags go on outside the editor, so they are watched on the whole window.
    fn listen(&self, this: &gpui::Entity<Self>, window: &mut Window) {
        if self.grabbed.is_none() && !self.ed.is_dragging() {
            return;
        }
        let v = this.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase.bubble() {
                v.update(cx, |v, cx| v.on_drag(e, cx));
            }
        });
        let v = this.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() {
                v.update(cx, |v, cx| {
                    v.grabbed = None;
                    v.ed.mouse(&v.file.borrow(), MouseAction::Release);
                    cx.notify();
                });
            }
        });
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

fn paint(
    bounds: Bounds<Pixels>,
    frame: Frame,
    t: &Theme,
    focused: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let line_height = px(t.size.code_row);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for (at, line) in &frame.numbers {
            let _ = line.paint(*at, line_height, TextAlign::Left, None, window, cx);
        }
        for (b, color) in frame.behind.iter().filter(|b| b.1 == t.current_line) {
            window.paint_quad(fill(*b, *color));
        }
        for (b, color) in &frame.bars {
            window.paint_quad(fill(*b, *color).corner_radii(px(1.5)));
        }
        // A caret at column 0 sits a pixel left of the text.
        let text = Bounds::from_corners(
            point(frame.text.left() - px(1.), bounds.top()),
            bounds.bottom_right(),
        );
        window.with_content_mask(Some(ContentMask { bounds: text }), |window| {
            for (b, color) in frame.behind.iter().filter(|b| b.1 != t.current_line) {
                window.paint_quad(fill(*b, *color));
            }
            for (at, line) in &frame.lines {
                let _ = line.paint(*at, line_height, TextAlign::Left, None, window, cx);
            }
            for (at, width, color) in &frame.waves {
                let style = UnderlineStyle {
                    thickness: px(1.),
                    color: Some(*color),
                    wavy: true,
                };
                window.paint_underline(*at, *width, &style);
            }
            for b in &frame.carets {
                window.paint_quad(fill(*b, if focused { t.ember } else { t.faint }));
            }
        });
        if let Some(b) = frame.thumb {
            window.paint_quad(fill(b, t.thumb).corner_radii(px(3.)));
        }
    });
}

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let rope = self.rope();
        let end = rope.len_utf16_cu();
        let r = range.start.min(end)..range.end.min(end);
        let chars = rope.utf16_cu_to_char(r.start)..rope.utf16_cu_to_char(r.end);
        *actual = Some(r);
        Some(rope.slice(chars).to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (rope, p) = (self.rope(), self.ed.primary());
        let at = |c: usize| rope.char_to_utf16_cu(c.min(rope.len_chars()));
        Some(UTF16Selection {
            range: at(p.from())..at(p.to()),
            reversed: p.head < p.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let (rope, r) = (self.rope(), self.composing.as_ref()?);
        let at = |c: usize| rope.char_to_utf16_cu(c.min(rope.len_chars()));
        Some(at(r.start)..at(r.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.composing = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drop_composed(range);
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            // One letter goes the usual way: it may close a bracket, or end an indent.
            (Some(c), None) => {
                self.press(Key::new(KeyCode::Char(c), Mods::NONE), cx);
            }
            (Some(_), Some(_)) => {
                self.ed.handle_paste(&mut self.file.borrow_mut(), text);
                self.touched(cx);
            }
            _ => self.touched(cx),
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The find field takes only finished text.
        if self.ed.prompt.is_some() {
            return;
        }
        self.drop_composed(range);
        if !text.is_empty() {
            let from = self.ed.primary().from();
            self.ed.insert_text(&mut self.file.borrow_mut(), text);
            self.composing = Some(from..from + text.chars().count());
        }
        self.touched(cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let rope = self.rope();
        self.box_of(rope.utf16_cu_to_char(range.start.min(rope.len_utf16_cu())))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.char_at(p);
        Some(self.doc().text().char_to_utf16_cu(at))
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.types()
    }
}

impl EditorView {
    /// Takes out what the input method wants replaced: `range` (UTF-16), else its own
    /// unfinished text.
    fn drop_composed(&mut self, range: Option<Range<usize>>) {
        if self.ed.prompt.is_some() {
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
