//! Vim bindings (a practical subset): normal/insert/visual/visual-line modes, counts,
//! operators (`d` `c` `y` `>` `<`) with motions, text editing commands, `/` search and
//! `:` commands. Window commands (`ctrl+w …`) are handled globally by Hefest's keymap.

use hefest_core::{Action, Key, KeyCode, PaneCommand};
use ropey::Rope;

use crate::change::ChangeSet;
use crate::document::Document;
use crate::editor::{Clipboard, Editor, Outcome, PromptKind, Yank, status, warn};
use crate::graphemes::{
    self, line_len_without_break, next_grapheme_boundary, prev_grapheme_boundary,
};
use crate::selection::{Range, Selection};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
}

#[derive(Debug, Clone, Default)]
pub struct VimState {
    pub mode: Mode,
    count: Option<usize>,
    op: Option<(Op, usize)>,
    /// A prefix key waiting for its second key (`g` in `gg`, `r` in `rx`).
    pending: Option<char>,
}

impl VimState {
    pub fn mode_label(&self) -> &'static str {
        match self.mode {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
        }
    }

    pub fn is_visual(&self) -> bool {
        matches!(self.mode, Mode::Visual | Mode::VisualLine)
    }

    /// Text typed so far in a pending command (shown in the status bar), e.g. `2d`.
    pub fn pending_keys(&self) -> String {
        let mut s = String::new();
        if let Some((op, n)) = self.op {
            if n > 1 {
                s.push_str(&n.to_string());
            }
            s.push(match op {
                Op::Delete => 'd',
                Op::Change => 'c',
                Op::Yank => 'y',
                Op::Indent => '>',
                Op::Outdent => '<',
            });
        }
        if let Some(c) = self.count {
            s.push_str(&c.to_string());
        }
        if let Some(p) = self.pending {
            s.push(p);
        }
        s
    }

    pub(crate) fn after_external_edit(&mut self) {
        self.count = None;
        self.op = None;
        self.pending = None;
    }

    fn reset(&mut self) {
        self.after_external_edit();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Exclusive,
    Inclusive,
    Linewise,
}

fn line_start(rope: &Rope, line: usize) -> usize {
    rope.line_to_char(line.min(rope.len_lines().saturating_sub(1)))
}

fn line_end(rope: &Rope, line: usize) -> usize {
    let line = line.min(rope.len_lines().saturating_sub(1));
    rope.line_to_char(line) + line_len_without_break(rope.line(line))
}

/// The last char position of a line in normal mode (the cursor sits *on* a char).
fn last_char(rope: &Rope, line: usize) -> usize {
    let (s, e) = (line_start(rope, line), line_end(rope, line));
    if e > s {
        prev_grapheme_boundary(rope.slice(..), e)
    } else {
        s
    }
}

fn first_non_blank(rope: &Rope, line: usize) -> usize {
    let (s, e) = (line_start(rope, line), line_end(rope, line));
    (s..e)
        .find(|i| !matches!(rope.char(*i), ' ' | '\t'))
        .unwrap_or(e)
}

/// Clamps the cursor onto a char (normal mode cannot sit after the last char).
pub(crate) fn clamp_normal(ed: &mut Editor, doc: &Document) {
    let rope = doc.text();
    let sel = ed.selection.transform(|r| {
        let line = rope.char_to_line(r.head.min(rope.len_chars()));
        Range::point(r.head.min(last_char(rope, line)))
    });
    ed.selection = sel;
}

/// Effective selected char ranges in visual modes (inclusive of the char under the cursor).
pub fn visual_ranges(ed: &Editor, doc: &Document) -> Vec<(usize, usize)> {
    let rope = doc.text();
    let mode = ed.vim.as_ref().map(|v| v.mode).unwrap_or_default();
    ed.selection
        .ranges()
        .iter()
        .map(|r| match mode {
            Mode::VisualLine => {
                let a = rope.char_to_line(r.from());
                let b = rope.char_to_line(r.to());
                (line_start(rope, a), line_end(rope, b))
            }
            Mode::Visual => (r.from(), next_grapheme_boundary(rope.slice(..), r.to())),
            _ => (r.from(), r.to()),
        })
        .collect()
}

fn motion(
    rope: &Rope,
    key: Key,
    head: usize,
    count: usize,
    pending_g: bool,
    tab: usize,
) -> Option<(usize, Kind)> {
    let line = rope.char_to_line(head);
    let s = rope.slice(..);
    let last_line = rope.len_lines().saturating_sub(1);
    let vertical = |delta: isize| {
        let target = (line as isize + delta).clamp(0, last_line as isize) as usize;
        let col = graphemes::visual_col(rope.line(line), head - rope.line_to_char(line), tab);
        rope.line_to_char(target) + graphemes::char_at_visual_col(rope.line(target), col, tab)
    };
    Some(match key.code {
        // `gg` / `{n}gg`: first line, or line n.
        KeyCode::Char('g') if pending_g => (
            first_non_blank(rope, count.saturating_sub(1).min(last_line)),
            Kind::Linewise,
        ),
        KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => {
            let mut p = head;
            for _ in 0..count {
                if p > line_start(rope, line) {
                    p = prev_grapheme_boundary(s, p);
                }
            }
            (p, Kind::Exclusive)
        }
        KeyCode::Char('l') | KeyCode::Right | KeyCode::Char(' ') => {
            let mut p = head;
            for _ in 0..count {
                if p < line_end(rope, line) {
                    p = next_grapheme_boundary(s, p);
                }
            }
            (p, Kind::Exclusive)
        }
        KeyCode::Char('j') | KeyCode::Down => (vertical(count as isize), Kind::Linewise),
        KeyCode::Char('k') | KeyCode::Up => (vertical(-(count as isize)), Kind::Linewise),
        KeyCode::Char('w') => {
            let mut p = head;
            for _ in 0..count {
                p = graphemes::next_word_start(rope, p);
            }
            (p, Kind::Exclusive)
        }
        KeyCode::Char('b') => {
            let mut p = head;
            for _ in 0..count {
                p = graphemes::prev_word_start(rope, p);
            }
            (p, Kind::Exclusive)
        }
        KeyCode::Char('e') => {
            let mut p = head;
            for _ in 0..count {
                p = graphemes::next_word_end(rope, p);
            }
            (p, Kind::Inclusive)
        }
        KeyCode::Char('0') | KeyCode::Home => (line_start(rope, line), Kind::Exclusive),
        KeyCode::Char('^') => (first_non_blank(rope, line), Kind::Exclusive),
        KeyCode::Char('$') | KeyCode::End => {
            let target = (line + count - 1).min(last_line);
            (line_end(rope, target), Kind::Exclusive)
        }
        KeyCode::Char('G') => {
            let target = if count == 0 {
                last_line
            } else {
                (count - 1).min(last_line)
            };
            (first_non_blank(rope, target), Kind::Linewise)
        }
        _ => return None,
    })
}

fn yank_range(doc: &Document, from: usize, to: usize, linewise: bool) -> Yank {
    let rope = doc.text();
    let mut text = rope.slice(from..to).to_string();
    if linewise && !text.ends_with('\n') {
        text.push_str(doc.line_ending.as_str());
    }
    Yank { text, linewise }
}

/// Char range of whole lines `a..=b`, for deletion (consumes the preceding break when
/// deleting through the end of the file).
fn line_span(rope: &Rope, a: usize, b: usize, for_delete: bool) -> (usize, usize) {
    let start = line_start(rope, a);
    if b + 1 < rope.len_lines() {
        (start, rope.line_to_char(b + 1))
    } else if for_delete && a > 0 {
        (line_end(rope, a - 1), rope.len_chars())
    } else {
        (start, rope.len_chars())
    }
}

fn apply_op(
    ed: &mut Editor,
    doc: &mut Document,
    op: Op,
    from: usize,
    to: usize,
    kind: Kind,
    clipboard: &mut dyn Clipboard,
) -> Outcome {
    let rope = doc.text();
    let linewise = kind == Kind::Linewise;
    let (a, b) = (
        rope.char_to_line(from),
        rope.char_to_line(
            to.saturating_sub(usize::from(to > from && !linewise))
                .max(from),
        ),
    );
    match op {
        Op::Indent | Op::Outdent => {
            ed.selection = Selection::single(Range::new(line_start(rope, a), line_start(rope, b)));
            ed.shift_lines(doc, op == Op::Indent);
            let rope = doc.text();
            ed.selection = Selection::point(first_non_blank(rope, a));
            return Outcome::Consumed;
        }
        Op::Yank => {
            let (s, e) = if linewise {
                line_span(rope, a, b, false)
            } else {
                (from, to)
            };
            clipboard.set(yank_range(doc, s, e, linewise));
            ed.selection = Selection::point(from.min(to));
            return Outcome::Consumed;
        }
        Op::Delete | Op::Change => {}
    }
    let (s, e) = if linewise {
        if op == Op::Change {
            // `cc`: replace the lines' content but keep one (indented) line.
            let indent_end = first_non_blank(rope, a);
            (indent_end, line_end(rope, b))
        } else {
            line_span(rope, a, b, true)
        }
    } else {
        (from, to)
    };
    let yank_span = if linewise {
        line_span(rope, a, b, false)
    } else {
        (s, e)
    };
    clipboard.set(yank_range(doc, yank_span.0, yank_span.1, linewise));
    let before = ed.selection.clone();
    let cs = ChangeSet::single(s, e, "");
    let after = Selection::point(s);
    doc.apply(cs, before, after.clone(), false);
    ed.selection = after;
    let rope = doc.text();
    if op == Op::Change {
        set_mode(ed, Mode::Insert);
    } else if linewise {
        let line = rope.char_to_line(s.min(rope.len_chars()));
        ed.selection = Selection::point(first_non_blank(rope, line));
    }
    Outcome::Consumed
}

fn set_mode(ed: &mut Editor, mode: Mode) {
    if let Some(v) = ed.vim.as_mut() {
        v.mode = mode;
        v.reset();
    }
}

fn mode(ed: &Editor) -> Mode {
    ed.vim.as_ref().map(|v| v.mode).unwrap_or_default()
}

pub fn handle_key(
    ed: &mut Editor,
    doc: &mut Document,
    key: Key,
    clipboard: &mut dyn Clipboard,
) -> Outcome {
    match mode(ed) {
        Mode::Insert => insert_key(ed, doc, key, clipboard),
        Mode::Normal => {
            let out = normal_key(ed, doc, key, clipboard);
            if mode(ed) == Mode::Normal {
                clamp_normal(ed, doc);
            }
            out
        }
        Mode::Visual | Mode::VisualLine => visual_key(ed, doc, key, clipboard),
    }
}

fn insert_key(
    ed: &mut Editor,
    doc: &mut Document,
    key: Key,
    clipboard: &mut dyn Clipboard,
) -> Outcome {
    if key.code == KeyCode::Esc || (key.mods.ctrl && key.code == KeyCode::Char('[')) {
        set_mode(ed, Mode::Normal);
        // Like vim, leaving insert mode moves the cursor back onto the last typed char.
        let rope = doc.text();
        let sel = ed.selection.transform(|r| {
            let start = line_start(rope, rope.char_to_line(r.head));
            Range::point(if r.head > start {
                prev_grapheme_boundary(rope.slice(..), r.head)
            } else {
                r.head
            })
        });
        ed.selection = sel;
        return Outcome::Consumed;
    }
    // Everything else behaves like the default (non-modal) editor.
    let saved = ed.vim.take();
    let out = ed.default_key_pub(doc, key, clipboard);
    ed.vim = saved;
    out
}

fn normal_key(
    ed: &mut Editor,
    doc: &mut Document,
    key: Key,
    clipboard: &mut dyn Clipboard,
) -> Outcome {
    let Some(mut st) = ed.vim.clone() else {
        return Outcome::Ignored;
    };
    let ctrl = key.mods.ctrl;
    let tab = doc.tab_width;

    // Second key of `r{char}`.
    if st.pending == Some('r') {
        st.pending = None;
        ed.vim = Some(st);
        if let KeyCode::Char(c) = key.code {
            let rope = doc.text();
            let head = ed.primary().head;
            if head < line_end(rope, rope.char_to_line(head)) {
                let next = next_grapheme_boundary(rope.slice(..), head);
                let before = ed.selection.clone();
                doc.apply(
                    ChangeSet::single(head, next, c.to_string()),
                    before.clone(),
                    before,
                    false,
                );
            }
        }
        return Outcome::Consumed;
    }

    // Counts.
    if let KeyCode::Char(c @ '0'..='9') = key.code {
        if !ctrl && st.pending.is_none() && (c != '0' || st.count.is_some()) {
            let d = c as usize - '0' as usize;
            st.count = Some(
                st.count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(d)
                    .min(100_000),
            );
            ed.vim = Some(st);
            return Outcome::Consumed;
        }
    }

    let pending_g = st.pending == Some('g');
    st.pending = None;
    let count = st.count.take();
    let n = count.unwrap_or(1).max(1);

    if key.code == KeyCode::Esc {
        st.reset();
        ed.vim = Some(st);
        ed.collapse(doc);
        return Outcome::Ignored;
    }

    // Operator pending: `dd`/`cc`/`yy`/`>>`/`<<` or operator + motion.
    if let Some((op, op_count)) = st.op.take() {
        ed.vim = Some(st);
        let total = n * op_count;
        let rope = doc.text();
        let head = ed.primary().head;
        let doubled = matches!(
            (op, key.code),
            (Op::Delete, KeyCode::Char('d'))
                | (Op::Change, KeyCode::Char('c'))
                | (Op::Yank, KeyCode::Char('y'))
                | (Op::Indent, KeyCode::Char('>'))
                | (Op::Outdent, KeyCode::Char('<'))
        );
        if doubled {
            let line = rope.char_to_line(head);
            let last = (line + total - 1).min(rope.len_lines().saturating_sub(1));
            return apply_op(
                ed,
                doc,
                op,
                line_start(rope, line),
                line_start(rope, last),
                Kind::Linewise,
                clipboard,
            );
        }
        if key.code == KeyCode::Char('g') && !pending_g {
            if let Some(v) = ed.vim.as_mut() {
                v.op = Some((op, op_count));
                v.pending = Some('g');
                v.count = count;
            }
            return Outcome::Consumed;
        }
        // `cw` behaves like `ce` (vim compatibility).
        let key = if op == Op::Change && key.code == KeyCode::Char('w') {
            Key::char('e')
        } else {
            key
        };
        let count_for_motion = if pending_g || key.code == KeyCode::Char('G') {
            count.unwrap_or(0) * op_count
        } else {
            total
        };
        let Some((target, kind)) = motion(rope, key, head, count_for_motion, pending_g, tab) else {
            return Outcome::Consumed;
        };
        // `dw` on the last word of a line stops at the line end instead of joining lines.
        let target = if key.code == KeyCode::Char('w')
            && rope.char_to_line(target) != rope.char_to_line(head)
            && target > head
        {
            line_end(rope, rope.char_to_line(head)).max(head)
        } else {
            target
        };
        let (from, to) = (head.min(target), head.max(target));
        let to = if kind == Kind::Inclusive {
            next_grapheme_boundary(rope.slice(..), to)
        } else {
            to
        };
        return apply_op(ed, doc, op, from, to, kind, clipboard);
    }

    let rope = doc.text();
    let head = ed.primary().head;
    let line = rope.char_to_line(head);

    // Motions.
    let motion_count = if pending_g || key.code == KeyCode::Char('G') {
        count.unwrap_or(0)
    } else {
        n
    };
    if !ctrl && (pending_g && key.code == KeyCode::Char('g') || key.code != KeyCode::Char('g')) {
        if let Some((target, kind)) = motion(rope, key, head, motion_count, pending_g, tab) {
            ed.vim = Some(st);
            if kind == Kind::Linewise
                && matches!(
                    key.code,
                    KeyCode::Char('j' | 'k') | KeyCode::Up | KeyCode::Down
                )
            {
                ed.move_vertical(
                    doc,
                    if matches!(key.code, KeyCode::Char('j') | KeyCode::Down) {
                        n as isize
                    } else {
                        -(n as isize)
                    },
                    false,
                );
            } else {
                ed.move_to(doc, false, |_, _| target);
            }
            return Outcome::Consumed;
        }
    }

    let mut st_out = st.clone();
    let out = match key.code {
        KeyCode::Char('g') if !ctrl => {
            st_out.pending = Some('g');
            st_out.count = count;
            Outcome::Consumed
        }
        KeyCode::Char('r') if ctrl => {
            ed.vim = Some(st_out.clone());
            for _ in 0..n {
                ed.redo(doc);
            }
            return Outcome::Consumed;
        }
        KeyCode::Char('d') if ctrl => {
            ed.vim = Some(st_out.clone());
            ed.move_vertical(doc, (ed.view_height / 2).max(1) as isize, false);
            return Outcome::Consumed;
        }
        KeyCode::Char('u') if ctrl => {
            ed.vim = Some(st_out.clone());
            ed.move_vertical(doc, -((ed.view_height / 2).max(1) as isize), false);
            return Outcome::Consumed;
        }
        KeyCode::Char('s') if ctrl => Outcome::Save,
        _ if ctrl => Outcome::Ignored,
        KeyCode::Char(c @ ('d' | 'c' | 'y' | '>' | '<')) => {
            let op = match c {
                'd' => Op::Delete,
                'c' => Op::Change,
                'y' => Op::Yank,
                '>' => Op::Indent,
                _ => Op::Outdent,
            };
            st_out.op = Some((op, n));
            Outcome::Consumed
        }
        KeyCode::Char('r') => {
            st_out.pending = Some('r');
            Outcome::Consumed
        }
        KeyCode::Char('i') => {
            ed.vim = Some(st_out.clone());
            set_mode(ed, Mode::Insert);
            return Outcome::Consumed;
        }
        KeyCode::Char('a') => {
            ed.vim = Some(st_out.clone());
            let p = if head < line_end(rope, line) {
                next_grapheme_boundary(rope.slice(..), head)
            } else {
                head
            };
            ed.move_to(doc, false, |_, _| p);
            set_mode(ed, Mode::Insert);
            return Outcome::Consumed;
        }
        KeyCode::Char('I') => {
            ed.vim = Some(st_out.clone());
            let p = first_non_blank(rope, line);
            ed.move_to(doc, false, |_, _| p);
            set_mode(ed, Mode::Insert);
            return Outcome::Consumed;
        }
        KeyCode::Char('A') => {
            ed.vim = Some(st_out.clone());
            let p = line_end(rope, line);
            ed.move_to(doc, false, |_, _| p);
            set_mode(ed, Mode::Insert);
            return Outcome::Consumed;
        }
        KeyCode::Char('o') | KeyCode::Char('O') => {
            ed.vim = Some(st_out.clone());
            let below = key.code == KeyCode::Char('o');
            let indent: String = rope
                .line(line)
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            let le = doc.line_ending.as_str();
            let (pos, text, cursor) = if below {
                let end = line_end(rope, line);
                (
                    end,
                    format!("{le}{indent}"),
                    end + le.chars().count() + indent.chars().count(),
                )
            } else {
                let start = line_start(rope, line);
                (
                    start,
                    format!("{indent}{le}"),
                    start + indent.chars().count(),
                )
            };
            let before = ed.selection.clone();
            let after = Selection::point(cursor);
            doc.apply(
                ChangeSet::single(pos, pos, text),
                before,
                after.clone(),
                false,
            );
            ed.selection = after;
            set_mode(ed, Mode::Insert);
            return Outcome::Consumed;
        }
        KeyCode::Char('v') => {
            ed.vim = Some(st_out.clone());
            set_mode(ed, Mode::Visual);
            return Outcome::Consumed;
        }
        KeyCode::Char('V') => {
            ed.vim = Some(st_out.clone());
            set_mode(ed, Mode::VisualLine);
            return Outcome::Consumed;
        }
        KeyCode::Char('x') | KeyCode::Delete => {
            ed.vim = Some(st_out.clone());
            let end = line_end(rope, line);
            if head < end {
                let mut to = head;
                for _ in 0..n {
                    if to < end {
                        to = next_grapheme_boundary(rope.slice(..), to);
                    }
                }
                return apply_op(ed, doc, Op::Delete, head, to, Kind::Exclusive, clipboard);
            }
            return Outcome::Consumed;
        }
        KeyCode::Char('D') | KeyCode::Char('C') => {
            ed.vim = Some(st_out.clone());
            let op = if key.code == KeyCode::Char('D') {
                Op::Delete
            } else {
                Op::Change
            };
            let end = line_end(rope, (line + n - 1).min(rope.len_lines().saturating_sub(1)));
            return apply_op(ed, doc, op, head, end, Kind::Exclusive, clipboard);
        }
        KeyCode::Char('p') | KeyCode::Char('P') => {
            ed.vim = Some(st_out.clone());
            if let Some(y) = clipboard.get() {
                let after = key.code == KeyCode::Char('p');
                for _ in 0..n {
                    ed.paste(doc, &y, after);
                }
                if y.linewise {
                    let rope = doc.text();
                    let target = if after { line + 1 } else { line };
                    ed.selection = Selection::point(first_non_blank(rope, target));
                } else {
                    let rope = doc.text();
                    let h = ed.primary().head;
                    ed.selection = Selection::point(prev_grapheme_boundary(rope.slice(..), h));
                }
            }
            return Outcome::Consumed;
        }
        KeyCode::Char('u') => {
            ed.vim = Some(st_out.clone());
            let mut any = false;
            for _ in 0..n {
                any |= ed.undo(doc);
            }
            return if any {
                Outcome::Consumed
            } else {
                Outcome::Action(status("Already at oldest change".into()))
            };
        }
        KeyCode::Char('K') => {
            ed.vim = Some(st_out);
            return Outcome::Action(Action::PaneCommand(PaneCommand::Info));
        }
        KeyCode::Char('J') => {
            ed.vim = Some(st_out.clone());
            for _ in 0..n {
                let rope = doc.text();
                let l = rope.char_to_line(ed.primary().head);
                if l + 1 >= rope.len_lines() || rope.line_to_char(l + 1) == rope.len_chars() {
                    break;
                }
                let end = line_end(rope, l);
                let next_fnb = first_non_blank(rope, l + 1);
                let before = ed.selection.clone();
                let after = Selection::point(end);
                doc.apply(
                    ChangeSet::single(end, next_fnb, " "),
                    before,
                    after.clone(),
                    false,
                );
                ed.selection = after;
            }
            return Outcome::Consumed;
        }
        KeyCode::Char('/') | KeyCode::Char('?') => {
            ed.vim = Some(st_out.clone());
            ed.open_prompt(doc, PromptKind::Find);
            if let Some(p) = ed.prompt.as_mut() {
                p.vim_style = true;
                p.query.clear();
            }
            return Outcome::Consumed;
        }
        KeyCode::Char('n') | KeyCode::Char('N') => {
            ed.vim = Some(st_out.clone());
            let fwd = key.code == KeyCode::Char('n');
            for _ in 0..n {
                if !ed.search_step(doc, fwd) {
                    return Outcome::Action(warn("No previous search".into()));
                }
            }
            return Outcome::Consumed;
        }
        KeyCode::Char(':') => {
            ed.vim = Some(st_out.clone());
            ed.open_prompt(doc, PromptKind::Command);
            return Outcome::Consumed;
        }
        KeyCode::Enter => {
            ed.vim = Some(st_out.clone());
            ed.move_vertical(doc, n as isize, false);
            let rope = doc.text();
            let l = rope.char_to_line(ed.primary().head);
            ed.selection = Selection::point(first_non_blank(rope, l));
            return Outcome::Consumed;
        }
        KeyCode::PageDown => {
            ed.vim = Some(st_out.clone());
            ed.page(doc, true, false);
            return Outcome::Consumed;
        }
        KeyCode::PageUp => {
            ed.vim = Some(st_out.clone());
            ed.page(doc, false, false);
            return Outcome::Consumed;
        }
        _ => Outcome::Ignored,
    };
    ed.vim = Some(st_out);
    out
}

fn visual_key(
    ed: &mut Editor,
    doc: &mut Document,
    key: Key,
    clipboard: &mut dyn Clipboard,
) -> Outcome {
    let m = mode(ed);
    let rope = doc.text();
    let tab = doc.tab_width;
    let exit = |ed: &mut Editor, doc: &Document| {
        set_mode(ed, Mode::Normal);
        let r = ed.primary();
        ed.selection = Selection::point(r.from());
        clamp_normal(ed, doc);
    };
    let ranges = visual_ranges(ed, doc);
    let (from, to) = ranges.first().copied().unwrap_or((0, 0));
    let kind = if m == Mode::VisualLine {
        Kind::Linewise
    } else {
        Kind::Exclusive
    };
    match key.code {
        KeyCode::Esc => {
            exit(ed, doc);
            return Outcome::Consumed;
        }
        KeyCode::Char('v') if m == Mode::Visual => {
            exit(ed, doc);
            return Outcome::Consumed;
        }
        KeyCode::Char('V') if m == Mode::VisualLine => {
            exit(ed, doc);
            return Outcome::Consumed;
        }
        KeyCode::Char('v') => set_mode(ed, Mode::Visual),
        KeyCode::Char('V') => set_mode(ed, Mode::VisualLine),
        KeyCode::Char('o') => {
            let r = ed.primary();
            ed.selection = Selection::single(Range::new(r.head, r.anchor));
        }
        KeyCode::Char(c @ ('d' | 'x' | 'c' | 'y' | '>' | '<')) => {
            let op = match c {
                'd' | 'x' => Op::Delete,
                'c' => Op::Change,
                'y' => Op::Yank,
                '>' => Op::Indent,
                _ => Op::Outdent,
            };
            set_mode(ed, Mode::Normal);
            let (f, t) = if kind == Kind::Linewise {
                (
                    line_start(rope, rope.char_to_line(from)),
                    line_start(rope, rope.char_to_line(to)),
                )
            } else {
                (from, to)
            };
            let out = apply_op(ed, doc, op, f, t, kind, clipboard);
            if mode(ed) == Mode::Normal {
                clamp_normal(ed, doc);
            }
            return out;
        }
        KeyCode::Char('s') if key.mods.ctrl => return Outcome::Save,
        _ => {
            let head = ed.primary().head;
            let pending_g = ed.vim.as_ref().is_some_and(|v| v.pending == Some('g'));
            if key.code == KeyCode::Char('g') && !pending_g {
                if let Some(v) = ed.vim.as_mut() {
                    v.pending = Some('g');
                }
                return Outcome::Consumed;
            }
            if let Some(v) = ed.vim.as_mut() {
                v.pending = None;
            }
            let count = if pending_g || key.code == KeyCode::Char('G') {
                0
            } else {
                1
            };
            if let Some((target, _)) = motion(rope, key, head, count, pending_g, tab) {
                if matches!(
                    key.code,
                    KeyCode::Char('j' | 'k') | KeyCode::Up | KeyCode::Down
                ) {
                    let d = if matches!(key.code, KeyCode::Char('j') | KeyCode::Down) {
                        1
                    } else {
                        -1
                    };
                    ed.move_vertical(doc, d, true);
                } else {
                    ed.move_to(doc, true, |_, _| target);
                }
            } else {
                return Outcome::Ignored;
            }
        }
    }
    Outcome::Consumed
}

/// Runs a `:` command.
pub fn run_command(ed: &mut Editor, doc: &mut Document, cmd: &str) -> Outcome {
    match cmd {
        "w" | "write" => Outcome::Save,
        "q" | "q!" | "quit" | "close" => Outcome::Action(Action::ClosePane),
        "wq" | "x" | "x!" | "wq!" => Outcome::SaveAndClose,
        "noh" | "nohlsearch" => {
            ed.last_search = None;
            Outcome::Consumed
        }
        "" => Outcome::Consumed,
        _ => {
            if let Ok(line) = cmd.parse::<usize>() {
                ed.goto_line(doc, line.saturating_sub(1), 0);
                let rope = doc.text();
                let l = rope.char_to_line(ed.primary().head);
                ed.selection = Selection::point(first_non_blank(rope, l));
                Outcome::Consumed
            } else {
                Outcome::Action(warn(format!("Not an editor command: {cmd}")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::DocId;
    use crate::editor::MemoryClipboard;

    struct T {
        ed: Editor,
        doc: Document,
        clip: MemoryClipboard,
    }

    impl T {
        fn new(text: &str) -> Self {
            let mut doc = Document::from_bytes(DocId(1), None, text.as_bytes()).unwrap();
            // A text of one line has the system's line ending.
            doc.line_ending = crate::text::LineEnding::Lf;
            Self {
                ed: Editor::new(true),
                doc,
                clip: MemoryClipboard::default(),
            }
        }
        /// Types vim keys; `<esc>` and `<cr>` are spelled out.
        fn keys(&mut self, s: &str) -> &mut Self {
            let mut rest = s;
            while !rest.is_empty() {
                let (key, n) = if let Some(r) = rest.strip_prefix("<esc>") {
                    let _ = r;
                    (Key::plain(KeyCode::Esc), 5)
                } else if rest.starts_with("<cr>") {
                    (Key::plain(KeyCode::Enter), 4)
                } else if rest.starts_with("<c-r>") {
                    (Key::ctrl('r'), 5)
                } else {
                    let c = rest.chars().next().unwrap();
                    (Key::char(c), c.len_utf8())
                };
                self.ed.handle_key(&mut self.doc, key, &mut self.clip);
                rest = &rest[n..];
            }
            self
        }
        fn text(&self) -> String {
            self.doc.text().to_string()
        }
        fn pos(&self) -> (usize, usize) {
            self.ed.cursor_line_col(&self.doc)
        }
        fn mode(&self) -> Mode {
            self.ed.vim.as_ref().unwrap().mode
        }
    }

    #[test]
    fn motions_and_counts() {
        let mut t = T::new("one two three\nfour five\nsix");
        t.keys("w");
        assert_eq!(t.pos(), (0, 4));
        t.keys("2w");
        assert_eq!(t.pos(), (1, 0));
        t.keys("$");
        assert_eq!(t.pos(), (1, 8), "normal mode sits on the last char");
        t.keys("gg");
        assert_eq!(t.pos(), (0, 0));
        t.keys("G");
        assert_eq!(t.pos(), (2, 0));
        t.keys("2G");
        assert_eq!(t.pos(), (1, 0));
        t.keys("e");
        assert_eq!(t.pos(), (1, 3));
        t.keys("b");
        assert_eq!(t.pos(), (1, 0));
    }

    #[test]
    fn insert_and_escape() {
        let mut t = T::new("ac");
        t.keys("ab<esc>");
        assert_eq!(t.text(), "abc");
        assert_eq!(t.mode(), Mode::Normal);
        assert_eq!(t.pos(), (0, 1));
        t.keys("Ad<esc>Ix<esc>");
        assert_eq!(t.text(), "xabcd");
        t.keys("oy<esc>Oz<esc>");
        assert_eq!(t.text(), "xabcd\nz\ny");
    }

    #[test]
    fn delete_change_yank_paste() {
        let mut t = T::new("one two three\nfour\nfive");
        t.keys("dw");
        assert_eq!(t.text(), "two three\nfour\nfive");
        t.keys("cwTWO<esc>");
        assert_eq!(t.text(), "TWO three\nfour\nfive");
        t.keys("jdd");
        assert_eq!(t.text(), "TWO three\nfive");
        t.keys("P");
        assert_eq!(t.text(), "TWO three\nfour\nfive");
        t.keys("yyjp");
        assert_eq!(t.text(), "TWO three\nfour\nfive\nfour");
        t.keys("ggx");
        assert_eq!(t.text(), "WO three\nfour\nfive\nfour");
        t.keys("u");
        assert_eq!(t.text(), "TWO three\nfour\nfive\nfour");
        t.keys("<c-r>");
        assert_eq!(t.text(), "WO three\nfour\nfive\nfour");
        t.keys("D");
        assert_eq!(t.text(), "\nfour\nfive\nfour");
    }

    #[test]
    fn delete_last_line_and_counts() {
        let mut t = T::new("a\nb\nc\nd");
        t.keys("G2k2dd");
        assert_eq!(t.text(), "a\nd");
        t.keys("Gdd");
        assert_eq!(t.text(), "a");
        assert_eq!(t.pos(), (0, 0));
    }

    #[test]
    fn visual_modes() {
        let mut t = T::new("hello world\nsecond\nthird");
        t.keys("vey");
        assert_eq!(t.clip.0.as_ref().unwrap().text, "hello");
        assert_eq!(t.mode(), Mode::Normal);
        t.keys("wvld");
        assert_eq!(t.text(), "hello rld\nsecond\nthird");
        t.keys("jVjd");
        assert_eq!(t.text(), "hello rld");
        t.keys("V>");
        assert_eq!(t.text(), "    hello rld");
    }

    #[test]
    fn search_and_commands() {
        let mut t = T::new("alpha beta\ngamma beta\n");
        t.keys("/beta<cr>");
        assert_eq!(t.pos(), (0, 6));
        t.keys("n");
        assert_eq!(t.pos(), (1, 6));
        t.keys("N");
        assert_eq!(t.pos(), (0, 6));
        t.keys(":2<cr>");
        assert_eq!(t.pos(), (1, 0));
        let mut clip = MemoryClipboard::default();
        t.ed.open_prompt(&t.doc, PromptKind::Command);
        for c in "wq".chars() {
            t.ed.handle_key(&mut t.doc, Key::char(c), &mut clip);
        }
        assert_eq!(
            t.ed.handle_key(&mut t.doc, Key::plain(KeyCode::Enter), &mut clip),
            Outcome::SaveAndClose
        );
    }

    #[test]
    fn replace_char_join_and_indent() {
        let mut t = T::new("abc\n  def");
        t.keys("rx");
        assert_eq!(t.text(), "xbc\n  def");
        t.keys("J");
        assert_eq!(t.text(), "xbc def");
        // The file is detected as 2-space indented.
        t.keys(">>");
        assert_eq!(t.text(), "  xbc def");
        t.keys("<<");
        assert_eq!(t.text(), "xbc def");
    }
}
