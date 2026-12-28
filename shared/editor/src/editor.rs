//! The editor command layer: one view (cursors, scroll, prompts) onto a [`Document`], and
//! the default (non-modal) key bindings. Vim bindings live in [`crate::vim`].

use hefest_core::{FindRequest, FindScope, Key, KeyCode};
use ropey::Rope;

use crate::change::{Change, ChangeSet};
use crate::document::Document;
use crate::graphemes::{
    self, line_len_without_break, next_grapheme_boundary, prev_grapheme_boundary,
};
use crate::search::{Search, SearchOptions, replacement_text};
use crate::selection::{Range, Selection};
use crate::vim::VimState;

/// Text on the clipboard. `linewise` text was copied as whole lines and pastes as lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Yank {
    pub text: String,
    pub linewise: bool,
}

pub trait Clipboard {
    fn set(&mut self, yank: Yank);
    fn get(&mut self) -> Option<Yank>;
}

/// In-process clipboard (tests, and fallback when the system clipboard is unavailable).
#[derive(Debug, Default)]
pub struct MemoryClipboard(pub Option<Yank>);

impl Clipboard for MemoryClipboard {
    fn set(&mut self, yank: Yank) {
        self.0 = Some(yank);
    }
    fn get(&mut self) -> Option<Yank> {
        self.0.clone()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Consumed,
    Ignored,
    /// Save the document (the app performs the I/O).
    Save,
    /// Save, then close the pane (vim `:wq`).
    SaveAndClose,
    /// Close the pane.
    Close,
    /// Tell the user something; `warn` if it is about what could not be done.
    Say {
        text: String,
        warn: bool,
    },
    /// Search the folder.
    Find(FindRequest),
    /// Show what the name at the cursor is.
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Find,
    Replace,
    GotoLine,
    /// Vim `:` command line.
    Command,
}

#[derive(Debug, Clone)]
pub struct Prompt {
    pub kind: PromptKind,
    pub query: String,
    pub replacement: String,
    /// In a replace prompt: editing the replacement field.
    pub in_replacement: bool,
    pub opts: SearchOptions,
    pub error: Option<String>,
    /// Vim-style `/` search: Enter keeps the match and closes.
    pub vim_style: bool,
    /// It has fields of its own beside the text (in the app): keys go to the text, and what is
    /// typed there comes through [`Editor::look_for`].
    pub aside: bool,
    /// Cursor position when the prompt opened; incremental search starts here.
    pub origin: usize,
}

impl Prompt {
    fn new(kind: PromptKind) -> Self {
        Self {
            kind,
            query: String::new(),
            replacement: String::new(),
            in_replacement: false,
            opts: SearchOptions::default(),
            error: None,
            vim_style: false,
            aside: false,
            origin: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Editor {
    pub selection: Selection,
    /// First visible line.
    pub scroll_line: usize,
    /// First visible visual column.
    pub scroll_col: usize,
    /// Text area size from the last render (for paging and scrolling).
    pub view_height: usize,
    pub view_width: usize,
    /// Sticky column for vertical movement of the primary cursor.
    pub(crate) goal_col: Option<usize>,
    /// Document version after the last typed char, to group typing into one undo step.
    pub(crate) typing_streak: Option<u64>,
    pub prompt: Option<Prompt>,
    /// Last search, kept after the prompt closes (for highlights and `n`/`N`).
    pub last_search: Option<(String, SearchOptions)>,
    pub vim: Option<VimState>,
    pub scrolloff: usize,
    /// Typing an opening bracket or quote adds the closing one.
    pub auto_close: bool,
    /// Document version this view last synchronized with.
    seen_version: u64,
    /// While a mouse button is held: the unit first clicked (from, to) and its granularity
    /// (1 char, 2 word, 3 line).
    pub(crate) mouse_anchor: Option<(usize, usize, u8)>,
}

impl Editor {
    pub fn new(vim: bool) -> Self {
        Self {
            selection: Selection::point(0),
            scroll_line: 0,
            scroll_col: 0,
            view_height: 20,
            view_width: 80,
            goal_col: None,
            typing_streak: None,
            prompt: None,
            last_search: None,
            vim: vim.then(VimState::default),
            scrolloff: 3,
            auto_close: true,
            seen_version: 0,
            mouse_anchor: None,
        }
    }

    // ---- helpers -------------------------------------------------------------------

    pub fn primary(&self) -> Range {
        self.selection.primary()
    }

    /// Follows edits made through another view: the cursors and the first visible line stay
    /// with their text. After a reload they are only kept inside the document.
    pub fn sync(&mut self, doc: &Document) {
        if doc.version() != self.seen_version {
            if let Some((before, edits)) = doc.since(self.seen_version) {
                let mut top = before.line_to_char(self.scroll_line.min(before.len_lines()));
                for cs in edits {
                    self.selection = self.selection.map(cs);
                    top = cs.map_pos(top, false);
                }
                let rope = doc.text();
                self.scroll_line = rope.char_to_line(top.min(rope.len_chars()));
            }
            let len = doc.text().len_chars();
            self.selection = self
                .selection
                .transform(|r| Range::new(r.anchor.min(len), r.head.min(len)));
            self.seen_version = doc.version();
        }
    }

    pub(crate) fn set_selection(&mut self, doc: &Document, sel: Selection) {
        self.selection = sel;
        self.seen_version = doc.version();
    }

    /// The active search (prompt query or last search), compiled.
    pub fn active_search(&self) -> Option<Search> {
        let (query, opts) = match &self.prompt {
            Some(p)
                if matches!(p.kind, PromptKind::Find | PromptKind::Replace)
                    && !p.query.is_empty() =>
            {
                (p.query.as_str(), p.opts)
            }
            _ => {
                let (q, o) = self.last_search.as_ref()?;
                (q.as_str(), *o)
            }
        };
        Search::new(query, opts).ok()
    }

    /// Line and column (0-based, columns in chars) of the primary cursor.
    pub fn cursor_line_col(&self, doc: &Document) -> (usize, usize) {
        let rope = doc.text();
        let head = self.primary().head.min(rope.len_chars());
        let line = rope.char_to_line(head);
        (line, head - rope.line_to_char(line))
    }

    /// Scrolls so the primary cursor is visible, keeping `scrolloff` lines of context.
    pub fn ensure_cursor_visible(&mut self, doc: &Document) {
        let rope = doc.text();
        let (line, _) = self.cursor_line_col(doc);
        let h = self.view_height.max(1);
        let off = self.scrolloff.min(h.saturating_sub(1) / 2);
        if line < self.scroll_line + off {
            self.scroll_line = line.saturating_sub(off);
        } else if line + off >= self.scroll_line + h {
            self.scroll_line = (line + off + 1).saturating_sub(h);
        }
        // Never scroll past the point where the last line sits at the bottom.
        let max_scroll = rope.len_lines().saturating_sub(h);
        self.scroll_line = self.scroll_line.min(max_scroll);

        let head = self.primary().head.min(rope.len_chars());
        let col = graphemes::visual_col(
            rope.line(line),
            head - rope.line_to_char(line),
            doc.tab_width,
        );
        let w = self.view_width.max(1);
        if col < self.scroll_col {
            self.scroll_col = col.saturating_sub(4);
        } else if col >= self.scroll_col + w {
            self.scroll_col = col + 1 - w + 4.min(w.saturating_sub(1));
        }
    }

    fn line_start(rope: &Rope, line: usize) -> usize {
        rope.line_to_char(line.min(rope.len_lines().saturating_sub(1)))
    }

    fn line_end(rope: &Rope, line: usize) -> usize {
        let line = line.min(rope.len_lines().saturating_sub(1));
        rope.line_to_char(line) + line_len_without_break(rope.line(line))
    }

    fn first_non_blank(rope: &Rope, line: usize) -> usize {
        let start = Self::line_start(rope, line);
        let end = Self::line_end(rope, line);
        (start..end)
            .find(|i| !matches!(rope.char(*i), ' ' | '\t'))
            .unwrap_or(end)
    }

    // ---- movement --------------------------------------------------------------------

    pub fn move_horizontal(&mut self, doc: &Document, forward: bool, extend: bool) {
        let rope = doc.text();
        let s = rope.slice(..);
        self.goal_col = None;
        self.typing_streak = None;
        let sel = self.selection.transform(|r| {
            if !extend && !r.is_empty() {
                return Range::point(if forward { r.to() } else { r.from() });
            }
            let head = if forward {
                next_grapheme_boundary(s, r.head)
            } else {
                prev_grapheme_boundary(s, r.head)
            };
            r.put(head, extend)
        });
        self.set_selection(doc, sel);
    }

    pub fn move_vertical(&mut self, doc: &Document, delta: isize, extend: bool) {
        let rope = doc.text();
        let single = self.selection.len() == 1;
        let goal = self.goal_col;
        let mut new_goal = None;
        let tab = doc.tab_width;
        let sel = self.selection.transform(|r| {
            let line = rope.char_to_line(r.head);
            let col = match (single, goal) {
                (true, Some(g)) => g,
                _ => graphemes::visual_col(rope.line(line), r.head - rope.line_to_char(line), tab),
            };
            if single {
                new_goal = Some(col);
            }
            let last = rope.len_lines().saturating_sub(1) as isize;
            let target = (line as isize + delta).clamp(0, last) as usize;
            let head = if target == line && delta != 0 {
                // At the first/last line: move to the start/end like most editors.
                if delta < 0 {
                    Self::line_start(rope, line)
                } else {
                    Self::line_end(rope, line)
                }
            } else {
                rope.line_to_char(target)
                    + graphemes::char_at_visual_col(rope.line(target), col, tab)
            };
            r.put(head, extend)
        });
        self.typing_streak = None;
        self.set_selection(doc, sel);
        self.goal_col = new_goal;
    }

    pub fn move_to(&mut self, doc: &Document, extend: bool, f: impl Fn(&Rope, Range) -> usize) {
        let rope = doc.text();
        self.goal_col = None;
        self.typing_streak = None;
        let sel = self
            .selection
            .transform(|r| r.put(f(rope, r).min(rope.len_chars()), extend));
        self.set_selection(doc, sel);
    }

    /// Home: first non-blank char, or column 0 if already there.
    pub fn smart_home(&mut self, doc: &Document, extend: bool) {
        self.move_to(doc, extend, |rope, r| {
            let line = rope.char_to_line(r.head);
            let fnb = Self::first_non_blank(rope, line);
            if r.head == fnb {
                Self::line_start(rope, line)
            } else {
                fnb
            }
        });
    }

    pub fn line_end_motion(&mut self, doc: &Document, extend: bool) {
        self.move_to(doc, extend, |rope, r| {
            Self::line_end(rope, rope.char_to_line(r.head))
        });
    }

    pub fn goto_line(&mut self, doc: &Document, line: usize, col: usize) {
        let rope = doc.text();
        let line = line.min(rope.len_lines().saturating_sub(1));
        let start = rope.line_to_char(line);
        let pos = (start + col).min(Self::line_end(rope, line));
        self.goal_col = None;
        self.set_selection(doc, Selection::point(pos));
        // Center the target line.
        self.scroll_line = line.saturating_sub(self.view_height / 2);
    }

    pub fn page(&mut self, doc: &Document, down: bool, extend: bool) {
        let n = self.view_height.saturating_sub(2).max(1) as isize;
        self.move_vertical(doc, if down { n } else { -n }, extend);
        if down {
            self.scroll_line += n as usize;
        } else {
            self.scroll_line = self.scroll_line.saturating_sub(n as usize);
        }
    }

    // ---- editing ---------------------------------------------------------------------

    /// Replaces each range with `text(range)`; cursors end after the inserted text.
    fn edit(
        &mut self,
        doc: &mut Document,
        merge: bool,
        mut text: impl FnMut(&Rope, Range) -> (usize, usize, String),
    ) {
        let before = self.selection.clone();
        let rope = doc.text();
        let changes: Vec<Change> = before
            .ranges()
            .iter()
            .map(|r| {
                let (from, to, t) = text(rope, *r);
                Change { from, to, text: t }
            })
            .collect();
        let cs = ChangeSet::new(changes);
        let after = Selection::new(
            before
                .ranges()
                .iter()
                .map(|r| Range::point(cs.map_pos(r.head.max(r.anchor), true)))
                .collect(),
            before.primary_index(),
        );
        doc.apply(cs, before, after.clone(), merge);
        self.set_selection(doc, after);
        self.goal_col = None;
    }

    pub fn insert_text(&mut self, doc: &mut Document, text: &str) {
        let merge = self.typing_streak == Some(doc.version())
            && text.chars().count() == 1
            && !text.starts_with(char::is_whitespace);
        self.edit(doc, merge, |_, r| (r.from(), r.to(), text.to_string()));
        self.typing_streak = Some(doc.version());
    }

    /// Inserts a line break plus the current line's indentation (one level more after an
    /// opening bracket or a colon).
    pub fn newline(&mut self, doc: &mut Document) {
        if self.open_block(doc) {
            return;
        }
        let le = doc.line_ending.as_str();
        let unit = doc.indent.unit();
        self.typing_streak = None;
        self.edit(doc, false, |rope, r| {
            let line = rope.char_to_line(r.from());
            let start = rope.line_to_char(line);
            let indent: String = rope
                .slice(start..r.from())
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            let prev = (r.from() > start).then(|| rope.char(r.from() - 1));
            let extra = if matches!(prev, Some('{' | '[' | '(' | ':')) {
                unit.as_str()
            } else {
                ""
            };
            (r.from(), r.to(), format!("{le}{indent}{extra}"))
        });
    }

    pub fn delete_backward(&mut self, doc: &mut Document) {
        let unit = doc.indent;
        let (auto_close, lang) = (self.auto_close, doc.lang);
        self.typing_streak = None;
        self.edit(doc, false, |rope, r| {
            if !r.is_empty() {
                return (r.from(), r.to(), String::new());
            }
            // An empty pair goes as one, the way it was typed.
            if auto_close && crate::pairs::inside_pair(rope, r.head, lang) {
                return (r.head - 1, r.head + 1, String::new());
            }
            let line = rope.char_to_line(r.head);
            let start = rope.line_to_char(line);
            // Soft tabs: in leading spaces, delete back to the previous indent stop.
            if let crate::document::Indent::Spaces(w) = unit {
                let w = usize::from(w);
                let before = rope.slice(start..r.head);
                if r.head > start && before.chars().all(|c| c == ' ') {
                    let n = r.head - start;
                    let back = if n % w == 0 { w } else { n % w };
                    return (r.head - back, r.head, String::new());
                }
            }
            (
                prev_grapheme_boundary(rope.slice(..), r.head),
                r.head,
                String::new(),
            )
        });
    }

    pub fn delete_forward(&mut self, doc: &mut Document) {
        self.typing_streak = None;
        self.edit(doc, false, |rope, r| {
            if r.is_empty() {
                (
                    r.head,
                    next_grapheme_boundary(rope.slice(..), r.head),
                    String::new(),
                )
            } else {
                (r.from(), r.to(), String::new())
            }
        });
    }

    pub fn delete_word_backward(&mut self, doc: &mut Document) {
        self.typing_streak = None;
        self.edit(doc, false, |rope, r| {
            if r.is_empty() {
                (
                    graphemes::prev_word_start(rope, r.head),
                    r.head,
                    String::new(),
                )
            } else {
                (r.from(), r.to(), String::new())
            }
        });
    }

    /// Tab: indent selected lines, or insert spaces/tab up to the next stop.
    pub fn indent(&mut self, doc: &mut Document) {
        if self.selection.ranges().iter().any(|r| {
            let rope = doc.text();
            !r.is_empty() && rope.char_to_line(r.from()) != rope.char_to_line(r.to())
        }) {
            return self.shift_lines(doc, true);
        }
        let indent = doc.indent;
        let tab = doc.tab_width;
        self.typing_streak = None;
        self.edit(doc, false, |rope, r| {
            let text = match indent {
                crate::document::Indent::Tabs => "\t".to_string(),
                crate::document::Indent::Spaces(w) => {
                    let line = rope.char_to_line(r.from());
                    let col = graphemes::visual_col(
                        rope.line(line),
                        r.from() - rope.line_to_char(line),
                        tab,
                    );
                    " ".repeat(usize::from(w) - col % usize::from(w))
                }
            };
            (r.from(), r.to(), text)
        });
    }

    /// Indents (`right`) or outdents every line touched by the selection.
    pub fn shift_lines(&mut self, doc: &mut Document, right: bool) {
        let rope = doc.text();
        let unit = doc.indent.unit();
        let unit_len = unit.chars().count();
        let mut lines: Vec<usize> = Vec::new();
        for r in self.selection.ranges() {
            let first = rope.char_to_line(r.from());
            let mut last = rope.char_to_line(r.to());
            if last > first && r.to() == rope.line_to_char(last) {
                last -= 1;
            }
            lines.extend(first..=last);
        }
        lines.sort_unstable();
        lines.dedup();
        let changes: Vec<Change> = lines
            .into_iter()
            .filter_map(|l| {
                let start = rope.line_to_char(l);
                if right {
                    (line_len_without_break(rope.line(l)) > 0).then(|| Change {
                        from: start,
                        to: start,
                        text: unit.clone(),
                    })
                } else {
                    let n = rope
                        .line(l)
                        .chars()
                        .take(unit_len)
                        .take_while(|c| *c == ' ' || *c == '\t')
                        .count();
                    let n = if rope.line(l).chars().next() == Some('\t') {
                        1
                    } else {
                        n
                    };
                    (n > 0).then(|| Change {
                        from: start,
                        to: start + n,
                        text: String::new(),
                    })
                }
            })
            .collect();
        let cs = ChangeSet::new(changes);
        let before = self.selection.clone();
        let after =
            before.transform(|r| Range::new(cs.map_pos(r.anchor, false), cs.map_pos(r.head, true)));
        doc.apply(cs, before, after.clone(), false);
        self.typing_streak = None;
        self.set_selection(doc, after);
    }

    pub fn select_all(&mut self, doc: &Document) {
        let len = doc.text().len_chars();
        self.set_selection(doc, Selection::single(Range::new(0, len)));
    }

    /// Ctrl+D: select the word under the cursor, then add the next occurrence each time.
    pub fn select_next_occurrence(&mut self, doc: &Document) -> Option<String> {
        let rope = doc.text();
        let primary = self.primary();
        if primary.is_empty() {
            let (from, to) = word_at(rope, primary.head)?;
            self.set_selection(doc, Selection::single(Range::new(from, to)));
            return None;
        }
        let needle = rope.slice(primary.from()..primary.to()).to_string();
        let search = Search::new(
            &needle,
            SearchOptions {
                case_sensitive: Some(true),
                ..Default::default()
            },
        )
        .ok()?;
        let last = self
            .selection
            .ranges()
            .iter()
            .map(Range::to)
            .max()
            .unwrap_or(0);
        let mut from_byte = rope.char_to_byte(last);
        for _ in 0..2 {
            let m = search.next(rope, from_byte)?;
            let (s, e) = (rope.byte_to_char(m.start), rope.byte_to_char(m.end));
            if !self.selection.ranges().iter().any(|r| r.from() == s) {
                self.set_selection(doc, self.selection.push(Range::new(s, e)));
                return None;
            }
            from_byte = m.end;
        }
        Some("All occurrences selected".to_string())
    }

    /// Where else the selected word or text stands, or without a selection the name under the
    /// cursor. In bytes; empty if this is the only place.
    pub fn occurrences(
        &self,
        doc: &Document,
        inside: std::ops::Range<usize>,
    ) -> Vec<std::ops::Range<usize>> {
        let Some((text, whole_word)) = self.sought(doc) else {
            return Vec::new();
        };
        let options = crate::search::SearchOptions {
            regex: false,
            case_sensitive: Some(true),
            whole_word,
        };
        let found = crate::search::Search::new(&text, options);
        found.map_or(vec![], |s| s.find_in(doc.text(), inside))
    }

    /// The text whose [`Editor::occurrences`] are shown, and whether it is a whole word.
    pub fn sought(&self, doc: &Document) -> Option<(String, bool)> {
        let ranges = self.selection.ranges();
        if ranges.iter().all(Range::is_empty) {
            let word = self.word_under_cursor(doc)?;
            let name = word.chars().any(|c| !c.is_ascii_digit());
            return name.then_some((word, true));
        }
        let [r] = ranges else {
            return None;
        };
        let rope = doc.text();
        let part = |c: char| c.is_alphanumeric() || c == '_';
        let (from, to) = (r.from(), r.to().min(rope.len_chars()));
        let one_line = rope.char_to_line(from) == rope.char_to_line(to);
        if !one_line || to - from > 200 {
            return None;
        }
        let text = rope.slice(from..to).to_string();
        let edge = |at: Option<usize>| at.and_then(|i| rope.get_char(i)).is_none_or(|c| !part(c));
        let word = text.chars().all(part) && edge(from.checked_sub(1)) && edge(Some(to));
        // A letter or a sign alone says little.
        (word || text.trim().chars().count() > 1).then_some((text, word))
    }

    /// Adds a cursor on the line above/below the primary one, at the same column.
    pub fn add_cursor_vertical(&mut self, doc: &Document, down: bool) {
        let rope = doc.text();
        let p = self.primary();
        let line = rope.char_to_line(p.head);
        let target = if down {
            if line + 1 >= rope.len_lines() {
                return;
            }
            line + 1
        } else {
            let Some(l) = line.checked_sub(1) else { return };
            l
        };
        let col = graphemes::visual_col(
            rope.line(line),
            p.head - rope.line_to_char(line),
            doc.tab_width,
        );
        let pos = rope.line_to_char(target)
            + graphemes::char_at_visual_col(rope.line(target), col, doc.tab_width);
        self.set_selection(doc, self.selection.push(Range::point(pos)));
    }

    pub fn collapse(&mut self, doc: &Document) {
        let p = self.primary();
        self.set_selection(doc, Selection::point(p.head));
    }

    // ---- clipboard -------------------------------------------------------------------

    /// The text to copy. Empty selections copy their whole lines (linewise).
    pub fn yank_text(&self, doc: &Document) -> Yank {
        let rope = doc.text();
        if self.selection.ranges().iter().all(Range::is_empty) {
            let mut lines: Vec<usize> = self
                .selection
                .ranges()
                .iter()
                .map(|r| rope.char_to_line(r.head))
                .collect();
            lines.dedup();
            let mut text = String::new();
            for l in lines {
                let line = rope.line(l).to_string();
                text.push_str(&line);
                if !line.ends_with('\n') {
                    text.push_str(doc.line_ending.as_str());
                }
            }
            return Yank {
                text,
                linewise: true,
            };
        }
        let parts: Vec<String> = self
            .selection
            .ranges()
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| rope.slice(r.from()..r.to()).to_string())
            .collect();
        Yank {
            text: parts.join(doc.line_ending.as_str()),
            linewise: false,
        }
    }

    pub fn copy(&mut self, doc: &Document, clipboard: &mut dyn Clipboard) {
        clipboard.set(self.yank_text(doc));
    }

    pub fn cut(&mut self, doc: &mut Document, clipboard: &mut dyn Clipboard) {
        let yank = self.yank_text(doc);
        let linewise = yank.linewise;
        clipboard.set(yank);
        if linewise {
            self.delete_lines(doc);
        } else {
            self.edit(doc, false, |_, r| (r.from(), r.to(), String::new()));
        }
    }

    /// Deletes every line that has a cursor.
    pub fn delete_lines(&mut self, doc: &mut Document) {
        self.typing_streak = None;
        self.edit(doc, false, |rope, r| {
            let first = rope.char_to_line(r.from());
            let last = rope.char_to_line(r.to());
            if last + 1 < rope.len_lines() {
                (
                    rope.line_to_char(first),
                    rope.line_to_char(last + 1),
                    String::new(),
                )
            } else if first > 0 {
                // Deleting through the end of the file also removes the preceding break.
                (
                    Self::line_end(rope, first - 1),
                    rope.len_chars(),
                    String::new(),
                )
            } else {
                (0, rope.len_chars(), String::new())
            }
        });
    }

    /// Pastes. Linewise text goes on its own line (below the cursor line if `after`).
    pub fn paste(&mut self, doc: &mut Document, yank: &Yank, after: bool) {
        self.typing_streak = None;
        if yank.linewise {
            let le = doc.line_ending.as_str().to_string();
            let mut text = yank.text.clone();
            if !text.ends_with('\n') {
                text.push_str(&le);
            }
            self.edit(doc, false, |rope, r| {
                let line = rope.char_to_line(r.head);
                if after {
                    let next = line + 1;
                    if next < rope.len_lines() {
                        let pos = rope.line_to_char(next);
                        (pos, pos, text.clone())
                    } else {
                        let end = rope.len_chars();
                        let trimmed = text.trim_end_matches(['\r', '\n']).to_string();
                        (end, end, format!("{le}{trimmed}"))
                    }
                } else {
                    let pos = rope.line_to_char(line);
                    (pos, pos, text.clone())
                }
            });
        } else {
            let pos_after = after;
            self.edit(doc, false, |rope, r| {
                if r.is_empty() && pos_after {
                    let p = next_grapheme_boundary(rope.slice(..), r.head)
                        .min(Self::line_end(rope, rope.char_to_line(r.head)).max(r.head));
                    (p, p, yank.text.clone())
                } else {
                    (r.from(), r.to(), yank.text.clone())
                }
            });
        }
    }

    pub fn undo(&mut self, doc: &mut Document) -> bool {
        self.typing_streak = None;
        match doc.undo() {
            Some(sel) => {
                let len = doc.text().len_chars();
                self.set_selection(
                    doc,
                    sel.transform(|r| Range::new(r.anchor.min(len), r.head.min(len))),
                );
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self, doc: &mut Document) -> bool {
        self.typing_streak = None;
        match doc.redo() {
            Some(sel) => {
                let len = doc.text().len_chars();
                self.set_selection(
                    doc,
                    sel.transform(|r| Range::new(r.anchor.min(len), r.head.min(len))),
                );
                true
            }
            None => false,
        }
    }

    // ---- search ----------------------------------------------------------------------

    pub fn open_prompt(&mut self, doc: &Document, kind: PromptKind) {
        let mut prompt = Prompt::new(kind);
        if let Some(before) = self.prompt.take().filter(|p| p.aside) {
            prompt.replacement = before.replacement;
        }
        prompt.origin = self.primary().from();
        if matches!(kind, PromptKind::Find | PromptKind::Replace) {
            let p = self.primary();
            let rope = doc.text();
            if !p.is_empty() && rope.char_to_line(p.from()) == rope.char_to_line(p.to()) {
                prompt.query = rope.slice(p.from()..p.to()).to_string();
            } else if let Some((q, o)) = &self.last_search {
                prompt.query = q.clone();
                prompt.opts = *o;
            }
        }
        self.prompt = Some(prompt);
    }

    /// Whether keys belong to a prompt, not to the text.
    pub fn asks(&self) -> bool {
        self.prompt.as_ref().is_some_and(|p| !p.aside)
    }

    /// The keys go to the text again. A search stays beside it, all else is put away.
    pub fn leave_prompt(&mut self) {
        let Some(p) = self.prompt.as_mut() else {
            return;
        };
        let search = matches!(p.kind, PromptKind::Find | PromptKind::Replace) && !p.vim_style;
        if search && !p.query.is_empty() {
            p.aside = true;
            self.last_search = Some((p.query.clone(), p.opts));
        } else {
            self.prompt = None;
        }
    }

    /// Opens the search beside the text, or begins it anew with what is selected.
    pub fn open_find(&mut self, doc: &Document, replace: bool) {
        let before = self.prompt.take().filter(|p| p.aside);
        let kind = if replace {
            PromptKind::Replace
        } else {
            PromptKind::Find
        };
        self.open_prompt(doc, kind);
        let Some(p) = self.prompt.as_mut() else {
            return;
        };
        p.aside = true;
        if let Some(before) = before {
            if p.query.is_empty() {
                p.query = before.query;
            }
            (p.replacement, p.opts) = (before.replacement, before.opts);
        }
        self.look_again(doc, false);
    }

    /// The search beside the text looks for something else now.
    pub fn look_for(&mut self, doc: &Document, query: &str) {
        if let Some(p) = self.prompt.as_mut() {
            p.query = query.to_string();
            self.look_again(doc, true);
        }
    }

    /// The query or its options changed. `go`: to the first match, too.
    fn look_again(&mut self, doc: &Document, go: bool) {
        let Some(p) = self.prompt.as_mut() else {
            return;
        };
        p.error = match Search::new(&p.query, p.opts) {
            Err(e) if !p.query.is_empty() => Some(e),
            _ => None,
        };
        self.last_search = Some((p.query.clone(), p.opts)).filter(|s| !s.0.is_empty());
        if go {
            self.incremental_search(doc);
        }
    }

    /// Changes how the search beside the text looks: `c`ase, `w`hole words, `r`egular
    /// expression.
    pub fn turn_find(&mut self, doc: &Document, option: char) {
        let Some(p) = self.prompt.as_mut() else {
            return;
        };
        match option {
            'c' => p.opts.case_sensitive = (p.opts.case_sensitive != Some(true)).then_some(true),
            'w' => p.opts.whole_word = !p.opts.whole_word,
            _ => p.opts.regex = !p.opts.regex,
        }
        self.look_again(doc, true);
    }

    /// The search beside the text, for a list of all its matches.
    pub fn find_request(&self, doc: &Document) -> Option<FindRequest> {
        let p = self.prompt.as_ref().filter(|p| !p.query.is_empty())?;
        Some(find_request(p, FindScope::File(doc.path.clone()?)))
    }

    /// Goes on to the next match, or back, also from where the cursor was moved to.
    pub fn find_step(&mut self, doc: &Document, forward: bool) -> bool {
        self.sync(doc);
        let found = self.search_step(doc, forward);
        let at = self.primary().from();
        if let Some(p) = self.prompt.as_mut() {
            p.origin = at;
        }
        found
    }

    /// Vim normal mode: the cursor sits on a char and search moves a point, not a range.
    fn vim_point_cursor(&self) -> bool {
        self.vim.as_ref().is_some_and(|v| !v.is_visual())
    }

    fn select_match(&mut self, doc: &Document, m: std::ops::Range<usize>) {
        let rope = doc.text();
        let (s, e) = (rope.byte_to_char(m.start), rope.byte_to_char(m.end));
        let range = if self.vim_point_cursor() {
            Range::point(s)
        } else {
            Range::new(s, e)
        };
        self.set_selection(doc, Selection::single(range));
        self.goal_col = None;
    }

    /// Selects the next (or previous) match of the active search, strictly after (before)
    /// the cursor, wrapping around.
    pub fn search_step(&mut self, doc: &Document, forward: bool) -> bool {
        let Some(search) = self.active_search() else {
            return false;
        };
        let rope = doc.text();
        let p = self.primary();
        let m = if forward {
            let from = if self.vim_point_cursor() {
                next_grapheme_boundary(rope.slice(..), p.head)
            } else {
                p.to()
            };
            search.next(rope, rope.char_to_byte(from))
        } else {
            search.prev(rope, rope.char_to_byte(p.from()))
        };
        match m {
            Some(m) => {
                self.select_match(doc, m);
                true
            }
            None => false,
        }
    }

    /// While typing a query: select the first match from where the prompt was opened
    /// (vim: strictly after it). Returns whether there is a match.
    fn incremental_search(&mut self, doc: &Document) -> bool {
        let Some(search) = self.active_search() else {
            return false;
        };
        let rope = doc.text();
        let origin = self
            .prompt
            .as_ref()
            .map_or(self.primary().from(), |p| p.origin);
        let origin = origin.min(rope.len_chars());
        let from = if self.vim_point_cursor() {
            next_grapheme_boundary(rope.slice(..), origin)
        } else {
            origin
        };
        match search.next(rope, rope.char_to_byte(from)) {
            Some(m) => {
                self.select_match(doc, m);
                true
            }
            None => false,
        }
    }

    fn incremental_search_from(&mut self, doc: &Document, origin: usize) -> bool {
        let Some(search) = self.active_search() else {
            return false;
        };
        let rope = doc.text();
        let from = next_grapheme_boundary(rope.slice(..), origin.min(rope.len_chars()));
        match search.next(rope, rope.char_to_byte(from)) {
            Some(m) => {
                self.select_match(doc, m);
                true
            }
            None => false,
        }
    }

    /// Replaces the current match (if the selection is one) and moves to the next.
    pub fn replace_one(&mut self, doc: &mut Document) {
        let Some(prompt) = self.prompt.clone() else {
            return;
        };
        let Some(search) = self.active_search() else {
            return;
        };
        let p = self.primary();
        let rope = doc.text();
        let (from_b, to_b) = (rope.char_to_byte(p.from()), rope.char_to_byte(p.to()));
        let is_match = search.find_in(rope, from_b..to_b).first() == Some(&(from_b..to_b));
        if is_match {
            let text = replacement_text(
                rope,
                from_b..to_b,
                &prompt.query,
                &prompt.replacement,
                prompt.opts,
            );
            let cs = ChangeSet::single(p.from(), p.to(), text.clone());
            let end = p.from() + text.chars().count();
            let before = self.selection.clone();
            let after = Selection::point(end);
            doc.apply(cs, before, after.clone(), false);
            self.set_selection(doc, after);
        }
        self.search_step(doc, true);
    }

    /// Replaces every match in one undo step. Returns the count.
    pub fn replace_all(&mut self, doc: &mut Document) -> usize {
        let Some(prompt) = self.prompt.clone() else {
            return 0;
        };
        let Some(search) = self.active_search() else {
            return 0;
        };
        let rope = doc.text();
        let matches = search.find_in(rope, 0..rope.len_bytes());
        let changes: Vec<Change> = matches
            .iter()
            .map(|m| Change {
                from: rope.byte_to_char(m.start),
                to: rope.byte_to_char(m.end),
                text: replacement_text(
                    rope,
                    m.clone(),
                    &prompt.query,
                    &prompt.replacement,
                    prompt.opts,
                ),
            })
            .collect();
        let n = changes.len();
        if n > 0 {
            let cs = ChangeSet::new(changes);
            let before = self.selection.clone();
            let after = before.map(&cs);
            doc.apply(cs, before, after.clone(), false);
            self.set_selection(doc, after);
        }
        n
    }

    /// Keys while a prompt is open.
    fn prompt_key(&mut self, doc: &mut Document, key: Key) -> Outcome {
        let Some(prompt) = self.prompt.as_mut() else {
            return Outcome::Ignored;
        };
        let alt = key.mods.alt;
        let ctrl = key.mods.ctrl;
        let kind = prompt.kind;
        let field = if prompt.in_replacement {
            &mut prompt.replacement
        } else {
            &mut prompt.query
        };
        let mut query_changed = false;
        match key.code {
            KeyCode::Esc => {
                if matches!(kind, PromptKind::Find | PromptKind::Replace)
                    && !prompt.query.is_empty()
                {
                    self.last_search = Some((prompt.query.clone(), prompt.opts));
                }
                self.prompt = None;
                return Outcome::Consumed;
            }
            KeyCode::Char('r') if alt => {
                prompt.opts.regex = !prompt.opts.regex;
                query_changed = true;
            }
            KeyCode::Char('c') if alt => {
                prompt.opts.case_sensitive = match prompt.opts.case_sensitive {
                    None => Some(true),
                    Some(true) => Some(false),
                    Some(false) => None,
                };
                query_changed = true;
            }
            KeyCode::Char('w') if alt => {
                prompt.opts.whole_word = !prompt.opts.whole_word;
                query_changed = true;
            }
            KeyCode::Tab | KeyCode::BackTab if kind == PromptKind::Replace => {
                prompt.in_replacement = !prompt.in_replacement;
            }
            KeyCode::Char('a') if ctrl && kind == PromptKind::Replace => {
                let n = self.replace_all(doc);
                return status(format!(
                    "Replaced {n} occurrence{}",
                    if n == 1 { "" } else { "s" }
                ));
            }
            // Find again widens to the whole project (the same as ctrl+shift+f, which
            // terminals without the kitty keyboard protocol cannot tell from ctrl+f).
            KeyCode::Char('f' | 'F') if ctrl && kind == PromptKind::Find => {
                if !prompt.query.is_empty() {
                    self.last_search = Some((prompt.query.clone(), prompt.opts));
                }
                let req = find_request(prompt, FindScope::Project);
                self.prompt = None;
                return Outcome::Find(req);
            }
            // Every occurrence in this file, as a list with a preview.
            KeyCode::Enter if alt && matches!(kind, PromptKind::Find | PromptKind::Replace) => {
                let Some(path) = doc.path.clone() else {
                    return status("Save the file first to list its matches".into());
                };
                if prompt.query.is_empty() {
                    return Outcome::Consumed;
                }
                self.last_search = Some((prompt.query.clone(), prompt.opts));
                return Outcome::Find(find_request(prompt, FindScope::File(path)));
            }
            KeyCode::Enter
                if key.mods.shift && matches!(kind, PromptKind::Find | PromptKind::Replace) =>
            {
                self.search_step(doc, false);
            }
            KeyCode::F(3) if matches!(kind, PromptKind::Find | PromptKind::Replace) => {
                self.search_step(doc, !key.mods.shift);
            }
            KeyCode::Char('u') if ctrl => {
                field.clear();
                query_changed = !prompt.in_replacement;
            }
            KeyCode::Backspace => {
                field.pop();
                query_changed = !prompt.in_replacement;
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                if kind == PromptKind::GotoLine && !(c.is_ascii_digit() || c == ':') {
                    return Outcome::Consumed;
                }
                field.push(c);
                query_changed = !prompt.in_replacement;
            }
            KeyCode::Up if matches!(kind, PromptKind::Find | PromptKind::Replace) => {
                self.search_step(doc, false);
            }
            KeyCode::Down if matches!(kind, PromptKind::Find | PromptKind::Replace) => {
                self.search_step(doc, true);
            }
            KeyCode::Enter => return self.prompt_enter(doc),
            _ => {}
        }
        if query_changed && matches!(kind, PromptKind::Find | PromptKind::Replace) {
            if let Some(p) = self.prompt.as_mut() {
                p.error = match Search::new(&p.query, p.opts) {
                    Err(e) if !p.query.is_empty() => Some(e),
                    _ => None,
                };
            }
            self.incremental_search(doc);
        }
        Outcome::Consumed
    }

    fn prompt_enter(&mut self, doc: &mut Document) -> Outcome {
        let Some(prompt) = self.prompt.clone() else {
            return Outcome::Ignored;
        };
        match prompt.kind {
            PromptKind::Find => {
                self.last_search = Some((prompt.query.clone(), prompt.opts));
                if prompt.vim_style {
                    self.prompt = None;
                    // The match was already selected while typing; just confirm it.
                    if !prompt.query.is_empty() && !self.incremental_search_from(doc, prompt.origin)
                    {
                        return warn(format!("Pattern not found: {}", prompt.query));
                    }
                } else {
                    self.search_step(doc, true);
                }
                Outcome::Consumed
            }
            PromptKind::Replace => {
                self.last_search = Some((prompt.query.clone(), prompt.opts));
                if prompt.in_replacement {
                    self.replace_one(doc);
                } else {
                    self.search_step(doc, true);
                }
                Outcome::Consumed
            }
            PromptKind::GotoLine => {
                self.prompt = None;
                let mut parts = prompt.query.split(':');
                let line = parts.next().and_then(|s| s.parse::<usize>().ok());
                let col = parts
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1);
                if let Some(line) = line {
                    self.goto_line(doc, line.saturating_sub(1), col.saturating_sub(1));
                }
                Outcome::Consumed
            }
            PromptKind::Command => {
                self.prompt = None;
                crate::vim::run_command(self, doc, prompt.query.trim())
            }
        }
    }

    // ---- key handling ----------------------------------------------------------------

    pub fn handle_key(
        &mut self,
        doc: &mut Document,
        key: Key,
        clipboard: &mut dyn Clipboard,
    ) -> Outcome {
        self.sync(doc);
        let beside = self.prompt.as_ref().is_some_and(|p| p.aside);
        let nothing = self.vim.is_none()
            && self.selection.ranges().len() == 1
            && key == Key::plain(KeyCode::Esc);
        let out = if beside && nothing {
            self.prompt = None;
            Outcome::Consumed
        } else if key.code == KeyCode::F(3) && !self.asks() && self.active_search().is_some() {
            self.find_step(doc, !key.mods.shift);
            Outcome::Consumed
        } else if key.mods.cmd {
            self.cmd_key(doc, key, clipboard)
        } else if self.asks() {
            self.prompt_key(doc, key)
        } else if self.vim.is_some() {
            crate::vim::handle_key(self, doc, key, clipboard)
        } else {
            self.default_key(doc, key, clipboard)
        };
        // Whatever it edited, the cursors are already where they belong.
        self.seen_version = doc.version();
        out
    }

    /// macOS Command shortcuts. Letters act like their `ctrl` versions (also in vim mode,
    /// like a GUI editor's menu shortcuts); arrows jump to line or document edges and
    /// `cmd+backspace` deletes to the start of the line.
    fn cmd_key(&mut self, doc: &mut Document, key: Key, clipboard: &mut dyn Clipboard) -> Outcome {
        let shift = key.mods.shift;
        let out = match key.code {
            KeyCode::Left => {
                self.smart_home(doc, shift);
                Outcome::Consumed
            }
            KeyCode::Right => {
                self.line_end_motion(doc, shift);
                Outcome::Consumed
            }
            KeyCode::Up => {
                self.move_to(doc, shift, |_, _| 0);
                Outcome::Consumed
            }
            KeyCode::Down => {
                self.move_to(doc, shift, |rope, _| rope.len_chars());
                Outcome::Consumed
            }
            KeyCode::Backspace => {
                self.move_to(doc, true, |rope, r| {
                    let line = rope.char_to_line(r.head.min(rope.len_chars()));
                    let start = rope.line_to_char(line);
                    if r.head == start { r.head } else { start }
                });
                // Deletes the selection to the line start; at a line start, joins with the
                // previous line like backspace.
                self.delete_backward(doc);
                Outcome::Consumed
            }
            KeyCode::Char(_) => {
                let as_ctrl = Key::new(
                    key.code,
                    hefest_core::Mods {
                        cmd: false,
                        ctrl: true,
                        ..key.mods
                    },
                );
                if self.asks() {
                    return self.prompt_key(doc, as_ctrl);
                }
                self.default_key(doc, as_ctrl, clipboard)
            }
            _ => Outcome::Ignored,
        };
        if self
            .vim
            .as_ref()
            .is_some_and(|v| v.mode == crate::vim::Mode::Normal)
        {
            crate::vim::clamp_normal(self, doc);
        }
        out
    }

    pub fn handle_paste(&mut self, doc: &mut Document, text: &str) {
        self.sync(doc);
        if let Some(p) = self.prompt.as_mut().filter(|p| !p.aside) {
            let line = text.lines().next().unwrap_or("");
            if p.in_replacement {
                p.replacement.push_str(line);
            } else {
                p.query.push_str(line);
                self.incremental_search(doc);
            }
            return;
        }
        // Normalize pasted line endings to the document's.
        let normalized = text.replace("\r\n", "\n");
        let normalized = if doc.line_ending == crate::text::LineEnding::CrLf {
            normalized.replace('\n', "\r\n")
        } else {
            normalized
        };
        self.typing_streak = None;
        self.edit(doc, false, |_, r| (r.from(), r.to(), normalized.clone()));
        if let Some(v) = self.vim.as_mut() {
            v.after_external_edit();
        }
    }

    pub(crate) fn default_key_pub(
        &mut self,
        doc: &mut Document,
        key: Key,
        clipboard: &mut dyn Clipboard,
    ) -> Outcome {
        self.default_key(doc, key, clipboard)
    }

    fn default_key(
        &mut self,
        doc: &mut Document,
        key: Key,
        clipboard: &mut dyn Clipboard,
    ) -> Outcome {
        let (ctrl, alt, shift) = (key.mods.ctrl, key.mods.alt, key.mods.shift);
        match key.code {
            KeyCode::Left if ctrl || alt => self.move_to(doc, shift, |rope, r| {
                graphemes::prev_word_start(rope, r.head)
            }),
            KeyCode::Right if ctrl || alt => self.move_to(doc, shift, |rope, r| {
                graphemes::next_word_start(rope, r.head)
            }),
            KeyCode::Left => self.move_horizontal(doc, false, shift),
            KeyCode::Right => self.move_horizontal(doc, true, shift),
            KeyCode::Up if alt => self.add_cursor_vertical(doc, false),
            KeyCode::Down if alt => self.add_cursor_vertical(doc, true),
            KeyCode::Up => self.move_vertical(doc, -1, shift),
            KeyCode::Down => self.move_vertical(doc, 1, shift),
            KeyCode::Home if ctrl => self.move_to(doc, shift, |_, _| 0),
            KeyCode::End if ctrl => self.move_to(doc, shift, |rope, _| rope.len_chars()),
            KeyCode::Home => self.smart_home(doc, shift),
            KeyCode::End => self.line_end_motion(doc, shift),
            KeyCode::PageUp => self.page(doc, false, shift),
            KeyCode::PageDown => self.page(doc, true, shift),
            KeyCode::Enter => self.newline(doc),
            KeyCode::Backspace if alt || ctrl => self.delete_word_backward(doc),
            KeyCode::Backspace => self.delete_backward(doc),
            KeyCode::Delete => self.delete_forward(doc),
            KeyCode::Tab => self.indent(doc),
            KeyCode::BackTab => self.shift_lines(doc, false),
            KeyCode::Esc => {
                if self.selection.len() > 1 || !self.primary().is_empty() {
                    self.collapse(doc);
                } else {
                    return Outcome::Ignored;
                }
            }
            KeyCode::Char(c) if ctrl => match c {
                's' => return Outcome::Save,
                'z' => {
                    if !self.undo(doc) {
                        return status("Nothing to undo".into());
                    }
                }
                'y' | 'Z' => {
                    if !self.redo(doc) {
                        return status("Nothing to redo".into());
                    }
                }
                'f' => self.open_prompt(doc, PromptKind::Find),
                'r' => self.open_prompt(doc, PromptKind::Replace),
                'l' => self.open_prompt(doc, PromptKind::GotoLine),
                'a' => self.select_all(doc),
                'c' => self.copy(doc, clipboard),
                'x' => self.cut(doc, clipboard),
                'v' => {
                    if let Some(y) = clipboard.get() {
                        self.paste(doc, &y, false);
                    }
                }
                'd' => {
                    if let Some(msg) = self.select_next_occurrence(doc) {
                        return status(msg);
                    }
                }
                'k' => self.delete_lines(doc),
                _ => return Outcome::Ignored,
            },
            KeyCode::Char(c) if !alt => self.type_char(doc, c),
            _ => return Outcome::Ignored,
        }
        Outcome::Consumed
    }
}

pub(crate) fn status(text: String) -> Outcome {
    Outcome::Say { text, warn: false }
}

pub(crate) fn warn(text: String) -> Outcome {
    Outcome::Say { text, warn: true }
}

/// A find request carrying a find bar's query and options.
fn find_request(prompt: &Prompt, scope: FindScope) -> FindRequest {
    FindRequest {
        query: prompt.query.clone(),
        regex: prompt.opts.regex,
        case_sensitive: prompt.opts.case_sensitive,
        whole_word: prompt.opts.whole_word,
        scope,
        title: None,
    }
}

impl Editor {
    /// What a search started here should look for: the selection when it is on one line,
    /// else the word under the cursor.
    pub fn search_seed(&self, doc: &Document) -> Option<String> {
        let rope = doc.text();
        let p = self.primary();
        if !p.is_empty() {
            if rope.char_to_line(p.from()) == rope.char_to_line(p.to()) {
                return Some(rope.slice(p.from()..p.to()).to_string());
            }
            return None;
        }
        self.word_under_cursor(doc)
    }

    /// The primary selection's text and its first and last line (0-based), if not empty.
    pub fn selection_lines(&self, doc: &Document) -> Option<(String, usize, usize)> {
        let rope = doc.text();
        let p = self.primary();
        if p.is_empty() {
            return None;
        }
        let text = rope.slice(p.from()..p.to()).to_string();
        // A selection ending at a line start does not include that line.
        let last = rope.char_to_line(p.to().saturating_sub(usize::from(text.ends_with('\n'))));
        Some((text, rope.char_to_line(p.from()), last))
    }

    /// The identifier (letters, digits, `_`) under or just before the cursor.
    pub fn word_under_cursor(&self, doc: &Document) -> Option<String> {
        let rope = doc.text();
        let pos = self.primary().head;
        let (s, e) = word_at(rope, pos)?;
        Some(rope.slice(s..e).to_string())
    }
}

/// The word (letters, digits, `_`) around `pos`, as a char range.
pub fn word_at(rope: &Rope, pos: usize) -> Option<(usize, usize)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let len = rope.len_chars();
    let at = if pos < len && is_word(rope.char(pos)) {
        pos
    } else if pos > 0 && is_word(rope.char(pos - 1)) {
        pos - 1
    } else {
        return None;
    };
    let mut from = at;
    while from > 0 && is_word(rope.char(from - 1)) {
        from -= 1;
    }
    let mut to = at + 1;
    while to < len && is_word(rope.char(to)) {
        to += 1;
    }
    Some((from, to))
}

#[cfg(test)]
mod cmd_tests {
    use super::*;
    use crate::document::DocId;

    fn run(text: &str, vim: bool, seq: &str) -> (String, usize, Outcome) {
        let mut doc = Document::from_bytes(DocId(1), None, text.as_bytes()).unwrap();
        let mut ed = Editor::new(vim);
        let mut cb = MemoryClipboard::default();
        let mut out = Outcome::Ignored;
        for k in Key::parse_seq(seq).unwrap() {
            out = ed.handle_key(&mut doc, k, &mut cb);
        }
        (doc.text().to_string(), ed.primary().head, out)
    }

    #[test]
    fn cmd_letters_act_like_ctrl_and_arrows_jump() {
        assert_eq!(run("ab", false, "cmd+s").2, Outcome::Save);
        assert_eq!(
            run("ab", true, "cmd+s").2,
            Outcome::Save,
            "also in vim mode"
        );
        assert_eq!(run("ab\ncd", false, "x cmd+z").0, "ab\ncd");
        assert_eq!(run("  ab\ncd", false, "cmd+right").1, 4);
        assert_eq!(
            run("  ab\ncd", false, "cmd+right cmd+left").1,
            2,
            "smart home"
        );
        assert_eq!(run("ab\ncd", false, "cmd+down").1, 5);
        assert_eq!(run("ab\ncd", false, "cmd+down cmd+up").1, 0);
        assert_eq!(
            run("hello world\nx", false, "cmd+right cmd+backspace").0,
            "\nx"
        );
        assert_eq!(
            run("one two", false, "end alt+left").1,
            4,
            "option+left: word left"
        );
        let (text, _, _) = run("ab", false, "cmd+a backspace");
        assert_eq!(text, "");
        assert_eq!(
            run("ab", false, "ctrl+f a ctrl+f").2,
            Outcome::Find(FindRequest {
                query: "a".into(),
                ..FindRequest::default()
            })
        );
        assert_eq!(
            run("ab", false, "cmd+f cmd+f").2,
            Outcome::Find(FindRequest::default())
        );
    }
}

/// What one points at with character `at`: the characters of a name, or else of a problem, and
/// which of the `problems` is there.
pub fn thing_at(
    rope: &Rope,
    at: usize,
    problems: &[hefest_core::model::diagnostic::Diagnostic],
) -> Option<(std::ops::Range<usize>, Option<usize>)> {
    let at = at.min(rope.len_chars());
    let line = rope.char_to_line(at);
    let here = (line, at - rope.line_to_char(line));
    let over = |d: &hefest_core::model::diagnostic::Diagnostic| {
        d.start <= here && (here < d.end || here == d.start)
    };
    let problem = problems.iter().position(over);
    let word = word_at(rope, at).map(|(from, to)| from..to);
    let chars = word.or_else(|| problem.map(|_| at..at + 1))?;
    Some((chars, problem))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::DocId;
    use hefest_core::Mods;

    #[test]
    fn the_search_beside_the_text_leaves_the_keys_to_it() {
        let mut d = doc("one two\nOne two\none\n");
        let mut ed = Editor::new(false);
        ed.open_find(&d, false);
        ed.look_for(&d, "one");
        assert_eq!((ed.primary().from(), ed.primary().to()), (0, 3));
        assert!(ed.find_step(&d, true));
        assert_eq!(ed.primary().from(), 8);
        // From here on, not from where it was opened.
        ed.look_for(&d, "two");
        assert_eq!(ed.primary().from(), 12);
        // The text is typed in, while the search stays.
        keys(&mut ed, &mut d, "right x");
        assert_eq!(d.text().to_string(), "one two\nOne twox\none\n");
        assert!(ed.prompt.is_some());
        // Opened again with what is selected, and as it was set.
        ed.turn_find(&d, 'c');
        ed.selection = Selection::single(Range::new(8, 11));
        ed.open_find(&d, true);
        let p = ed.prompt.as_ref().unwrap();
        assert_eq!(
            (p.query.as_str(), p.opts.case_sensitive),
            ("One", Some(true))
        );
        ed.look_for(&d, "[");
        ed.turn_find(&d, 'r');
        assert!(ed.prompt.as_ref().unwrap().error.is_some());
    }

    #[test]
    fn a_click_in_the_text_takes_the_keys_from_the_search() {
        let mut d = doc("one two\none two\n");
        let mut ed = Editor::new(false);
        keys(&mut ed, &mut d, "ctrl+f t w o");
        ed.leave_prompt();
        keys(&mut ed, &mut d, "right x");
        assert_eq!(d.text().to_string(), "one twox\none two\n");
        keys(&mut ed, &mut d, "f3");
        assert_eq!(ed.primary().from(), 13);
        // Back to it, with what was looked for; then away for good.
        keys(&mut ed, &mut d, "ctrl+f");
        assert!(ed.asks());
        assert_eq!(ed.prompt.as_ref().unwrap().query, "two");
        ed.leave_prompt();
        keys(&mut ed, &mut d, "esc");
        assert!(ed.prompt.is_none());
        // It is known still.
        keys(&mut ed, &mut d, "shift+f3");
        assert_eq!(ed.primary().from(), 4);
        keys(&mut ed, &mut d, "ctrl+l");
        ed.leave_prompt();
        assert!(ed.prompt.is_none());
    }

    #[test]
    fn a_selected_word_is_found_everywhere() {
        let d = doc("item items item\nItem = 12 12 item()\n");
        let mut ed = Editor::new(false);
        let all = |ed: &Editor| ed.occurrences(&d, 0..d.text().len_bytes());
        // On the name, and with it selected by a double click.
        assert_eq!(all(&ed), [0..4, 11..15, 29..33]);
        for (pos, clicks) in [(12, 1), (12, 2)] {
            let press = crate::MouseAction::Press {
                pos,
                clicks,
                extend: false,
                add: false,
            };
            ed.mouse(&d, press);
            ed.mouse(&d, crate::MouseAction::Release);
            assert_eq!(all(&ed), [0..4, 11..15, 29..33]);
        }
        // A part of a word is found in words; a number only when it is selected.
        ed.selection = Selection::single(Range::new(0, 3));
        assert_eq!(all(&ed), [0..3, 5..8, 11..14, 29..32]);
        ed.selection = Selection::point(24);
        assert!(all(&ed).is_empty());
        ed.selection = Selection::single(Range::new(0, 1));
        assert!(all(&ed).is_empty(), "one letter");
        ed.selection = Selection::single(Range::new(0, 20));
        assert!(all(&ed).is_empty(), "two lines");
    }

    #[test]
    fn a_second_view_stays_with_its_text_while_the_first_edits() {
        let text: String = (0..50).map(|i| format!("line {i}\n")).collect();
        let mut d = doc(&text);
        let (mut a, mut b) = (Editor::new(false), Editor::new(false));
        b.goto_line(&d, 30, 5);
        b.scroll_line = 25;
        typ(&mut a, &mut d, "x");
        keys(&mut a, &mut d, "enter enter");
        b.sync(&d);
        assert_eq!(b.cursor_line_col(&d), (32, 5));
        assert_eq!(b.scroll_line, 27);
        // Back again, and nothing moves twice.
        keys(&mut a, &mut d, "ctrl+z ctrl+z ctrl+z");
        assert_eq!(d.text().to_string(), text);
        b.sync(&d);
        b.sync(&d);
        assert_eq!(b.cursor_line_col(&d), (30, 5));
        // The view that edits is where its edit left it.
        let at = a.primary();
        a.sync(&d);
        assert_eq!(a.primary(), at);
        // After a reload, only kept inside.
        d.on_disk_change(b"short\n");
        b.sync(&d);
        assert!(b.primary().head <= 6);
    }

    #[test]
    fn a_vim_view_does_not_follow_its_own_edits() {
        let mut d = doc("one two\nthree\n");
        let mut ed = Editor::new(true);
        keys(&mut ed, &mut d, "w x");
        let at = ed.primary();
        ed.sync(&d);
        assert_eq!(
            (d.text().to_string().as_str(), ed.primary()),
            ("one wo\nthree\n", at)
        );
    }

    fn doc(text: &str) -> Document {
        Document::from_bytes(DocId(1), Some("t.rs".into()), text.as_bytes()).unwrap()
    }

    fn keys(ed: &mut Editor, d: &mut Document, seq: &str) {
        let mut clip = MemoryClipboard::default();
        for k in Key::parse_seq(seq).unwrap() {
            ed.handle_key(d, k, &mut clip);
        }
    }

    fn typ(ed: &mut Editor, d: &mut Document, s: &str) {
        let mut clip = MemoryClipboard::default();
        for c in s.chars() {
            ed.handle_key(d, Key::char(c), &mut clip);
        }
    }

    #[test]
    fn typing_groups_into_one_undo_per_word() {
        let mut d = doc("");
        let mut ed = Editor::new(false);
        typ(&mut ed, &mut d, "hello world");
        assert_eq!(d.text().to_string(), "hello world");
        // Undo goes word by word: " world" (space starts a new group), then "hello".
        keys(&mut ed, &mut d, "ctrl+z");
        assert_eq!(d.text().to_string(), "hello");
        keys(&mut ed, &mut d, "ctrl+z");
        assert_eq!(d.text().to_string(), "");
        keys(&mut ed, &mut d, "ctrl+z");
        assert_eq!(d.text().to_string(), "");
        keys(&mut ed, &mut d, "ctrl+y");
        assert_eq!(d.text().to_string(), "hello");
    }

    #[test]
    fn newline_keeps_indent_and_line_ending() {
        let mut d = Document::from_bytes(DocId(1), None, b"fn a() {\r\n}\r\n").unwrap();
        let mut ed = Editor::new(false);
        keys(&mut ed, &mut d, "end enter");
        typ(&mut ed, &mut d, "x");
        assert_eq!(d.text().to_string(), "fn a() {\r\n    x\r\n}\r\n");
        keys(&mut ed, &mut d, "enter");
        typ(&mut ed, &mut d, "y");
        assert_eq!(d.text().to_string(), "fn a() {\r\n    x\r\n    y\r\n}\r\n");
    }

    #[test]
    fn soft_tab_backspace() {
        let mut d = doc("");
        let mut ed = Editor::new(false);
        keys(&mut ed, &mut d, "tab tab");
        assert_eq!(d.text().to_string(), "        ");
        keys(&mut ed, &mut d, "backspace");
        assert_eq!(d.text().to_string(), "    ");
    }

    #[test]
    fn vertical_movement_keeps_goal_column() {
        let mut d = doc("abcdef\nab\nabcdef\n");
        let mut ed = Editor::new(false);
        keys(&mut ed, &mut d, "end down down");
        assert_eq!(ed.cursor_line_col(&d), (2, 6));
        keys(&mut ed, &mut d, "up");
        assert_eq!(ed.cursor_line_col(&d), (1, 2));
    }

    #[test]
    fn multi_cursor_typing_and_ctrl_d() {
        let mut d = doc("foo bar foo baz foo");
        let mut ed = Editor::new(false);
        keys(&mut ed, &mut d, "ctrl+d ctrl+d ctrl+d");
        assert_eq!(ed.selection.len(), 3);
        typ(&mut ed, &mut d, "qux");
        assert_eq!(d.text().to_string(), "qux bar qux baz qux");
        keys(&mut ed, &mut d, "ctrl+z");
        assert_eq!(d.text().to_string(), "foo bar foo baz foo");
    }

    #[test]
    fn alt_down_adds_cursor() {
        let mut d = doc("ab\ncd\nef");
        let mut ed = Editor::new(false);
        let alt_down = Key::new(KeyCode::Down, Mods::ALT);
        let mut clip = MemoryClipboard::default();
        ed.handle_key(&mut d, alt_down, &mut clip);
        ed.handle_key(&mut d, alt_down, &mut clip);
        typ(&mut ed, &mut d, "-");
        assert_eq!(d.text().to_string(), "-ab\n-cd\n-ef");
    }

    #[test]
    fn copy_paste_linewise_and_cut() {
        let mut d = doc("one\ntwo\n");
        let mut ed = Editor::new(false);
        let mut clip = MemoryClipboard::default();
        ed.copy(&d, &mut clip);
        assert_eq!(clip.0.as_ref().unwrap().text, "one\n");
        ed.handle_key(&mut d, Key::ctrl('v'), &mut clip);
        assert_eq!(d.text().to_string(), "one\none\ntwo\n");
        ed.handle_key(&mut d, Key::ctrl('x'), &mut clip);
        assert_eq!(d.text().to_string(), "one\ntwo\n");
    }

    #[test]
    fn find_replace_and_goto() {
        let mut d = doc("a1 a2 a3\nline2\nline3");
        let mut ed = Editor::new(false);
        keys(&mut ed, &mut d, "ctrl+f");
        typ(&mut ed, &mut d, "a");
        assert_eq!(ed.primary(), Range::new(0, 1));
        keys(&mut ed, &mut d, "enter");
        assert_eq!(ed.primary(), Range::new(3, 4));
        keys(&mut ed, &mut d, "esc");
        assert!(ed.prompt.is_none());
        assert_eq!(ed.last_search.as_ref().unwrap().0, "a");

        keys(&mut ed, &mut d, "ctrl+r tab");
        typ(&mut ed, &mut d, "b");
        keys(&mut ed, &mut d, "ctrl+a");
        assert_eq!(d.text().to_string(), "b1 b2 b3\nline2\nline3");
        keys(&mut ed, &mut d, "esc ctrl+z");
        assert_eq!(d.text().to_string(), "a1 a2 a3\nline2\nline3");

        keys(&mut ed, &mut d, "ctrl+l");
        typ(&mut ed, &mut d, "3:2x");
        keys(&mut ed, &mut d, "enter");
        assert_eq!(ed.cursor_line_col(&d), (2, 1));
    }

    #[test]
    fn indent_and_outdent_selection() {
        let mut d = doc("a\nb\nc");
        let mut ed = Editor::new(false);
        // A selection ending at the start of a line does not include that line.
        keys(&mut ed, &mut d, "shift+down shift+down tab");
        assert_eq!(d.text().to_string(), "    a\n    b\nc");
        keys(&mut ed, &mut d, "backtab shift+end tab");
        assert_eq!(d.text().to_string(), "    a\n    b\n    c");
        keys(&mut ed, &mut d, "backtab");
        assert_eq!(d.text().to_string(), "a\nb\nc");
    }

    #[test]
    fn scroll_follows_cursor() {
        let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let mut d = doc(&text);
        let mut ed = Editor::new(false);
        ed.view_height = 10;
        keys(&mut ed, &mut d, "ctrl+end");
        ed.ensure_cursor_visible(&d);
        // 101 lines (the last is empty): the last line sits at the bottom of the view.
        assert_eq!(ed.scroll_line, 91);
        keys(&mut ed, &mut d, "ctrl+home");
        ed.ensure_cursor_visible(&d);
        assert_eq!(ed.scroll_line, 0);
    }

    #[test]
    fn word_at_works() {
        let r = Rope::from_str("let foo_bar = 1;");
        assert_eq!(word_at(&r, 6), Some((4, 11)));
        assert_eq!(word_at(&r, 11), Some((4, 11)));
        assert_eq!(word_at(&r, 12), None);
    }
}
