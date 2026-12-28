//! Mouse selection and scrolling for an [`Editor`]. The view maps screen cells to char
//! positions; this module turns presses and drags into selections (and vim modes).

use ropey::Rope;

use crate::document::Document;
use crate::editor::{Editor, word_at};
use crate::graphemes::line_len_without_break;
use crate::selection::{Range, Selection};
use crate::vim::{Mode, clamp_normal};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    /// Left button pressed at `pos`. `clicks`: 1 = place cursor, 2 = word, 3 = line.
    /// `extend` (shift) extends the primary selection; `add` (alt) adds a cursor.
    Press {
        pos: usize,
        clicks: u8,
        extend: bool,
        add: bool,
    },
    /// Moved to `pos` with the button held.
    Drag {
        pos: usize,
    },
    Release,
}

/// The unit around `pos` for a granularity: the char position, the word, or the line
/// (including its line break).
fn unit(rope: &Rope, pos: usize, granularity: u8) -> (usize, usize) {
    match granularity {
        2 => word_at(rope, pos).unwrap_or((pos, pos)),
        3 => {
            let line = rope.char_to_line(pos);
            let start = rope.line_to_char(line);
            let end = if line + 1 < rope.len_lines() {
                rope.line_to_char(line + 1)
            } else {
                start + line_len_without_break(rope.line(line))
            };
            (start, end)
        }
        _ => (pos, pos),
    }
}

impl Editor {
    pub fn mouse(&mut self, doc: &Document, action: MouseAction) {
        self.sync(doc);
        let rope = doc.text();
        let len = rope.len_chars();
        self.goal_col = None;
        self.typing_streak = None;
        match action {
            MouseAction::Press {
                pos,
                clicks,
                extend,
                add,
            } => {
                let pos = pos.min(len);
                let g = clicks.clamp(1, 3);
                let (from, to) = unit(rope, pos, g);
                let sel = if add {
                    self.selection.push(Range::new(from, to))
                } else if extend {
                    let anchor = self.primary().anchor;
                    let head = if pos >= anchor { to } else { from };
                    Selection::single(Range::new(anchor, head))
                } else {
                    Selection::single(Range::new(from, to))
                };
                self.mouse_anchor = Some((from, to, g));
                self.set_selection(doc, sel);
            }
            MouseAction::Drag { pos } => {
                let Some((a0, a1, g)) = self.mouse_anchor else {
                    return;
                };
                let (from, to) = unit(rope, pos.min(len), g);
                let range = if from >= a0 {
                    Range::new(a0, to.max(a1))
                } else {
                    Range::new(a1, from)
                };
                let mut ranges = self.selection.ranges().to_vec();
                let i = self.selection.primary_index();
                ranges[i] = range;
                self.set_selection(doc, Selection::new(ranges, i));
            }
            MouseAction::Release => self.mouse_anchor = None,
        }
        self.after_mouse_vim(doc);
    }

    /// Vim: a selection made with the mouse is visual mode (inclusive end); a plain click
    /// in visual mode returns to normal mode. Insert mode keeps the mouse selection as is.
    fn after_mouse_vim(&mut self, doc: &Document) {
        let line_mode = self.mouse_anchor.is_some_and(|(_, _, g)| g == 3);
        let Some(vim) = self.vim.as_mut() else { return };
        if vim.mode == Mode::Insert {
            return;
        }
        let r = self.selection.primary();
        if r.is_empty() {
            vim.mode = Mode::Normal;
            clamp_normal(self, doc);
        } else {
            vim.mode = if line_mode {
                Mode::VisualLine
            } else {
                Mode::Visual
            };
            // Vim's visual head sits *on* the last selected char.
            let r = if r.anchor < r.head {
                Range::new(r.anchor, r.head - 1)
            } else {
                Range::new(r.anchor - 1, r.head)
            };
            self.set_selection(doc, Selection::single(r));
        }
    }

    /// Scrolls the view without moving the cursor (mouse wheel).
    pub fn scroll_by(&mut self, doc: &Document, lines: isize, cols: isize) {
        let max_line = doc
            .text()
            .len_lines()
            .saturating_sub(self.view_height.max(1));
        self.scroll_line = self.scroll_line.saturating_add_signed(lines).min(max_line);
        if cols != 0 {
            // A little room after the longest line, for the cursor.
            let all = crate::graphemes::widest(doc.text().chunks(), doc.tab_width) + 4;
            let most = all.saturating_sub(self.view_width);
            // The cursor may have led further than that.
            let most = most.max(self.scroll_col.min(all));
            self.scroll_col = self.scroll_col.saturating_add_signed(cols).min(most);
        }
    }

    /// Whether a mouse drag is in progress.
    pub fn is_dragging(&self) -> bool {
        self.mouse_anchor.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::DocId;

    fn doc(text: &str) -> Document {
        Document::from_bytes(DocId(1), None, text.as_bytes()).unwrap()
    }

    fn press(pos: usize, clicks: u8) -> MouseAction {
        MouseAction::Press {
            pos,
            clicks,
            extend: false,
            add: false,
        }
    }

    fn sel(ed: &Editor) -> (usize, usize) {
        let r = ed.primary();
        (r.anchor, r.head)
    }

    #[test]
    fn click_drag_word_line_shift_alt() {
        let d = doc("hello world\nsecond line\n");
        let mut ed = Editor::new(false);
        ed.mouse(&d, press(3, 1));
        assert_eq!(sel(&ed), (3, 3));
        ed.mouse(&d, MouseAction::Drag { pos: 8 });
        assert_eq!(sel(&ed), (3, 8));
        ed.mouse(&d, MouseAction::Drag { pos: 1 });
        assert_eq!(sel(&ed), (3, 1));
        ed.mouse(&d, MouseAction::Release);
        assert!(!ed.is_dragging());

        ed.mouse(&d, press(7, 2));
        assert_eq!(sel(&ed), (6, 11), "double click selects the word");
        ed.mouse(&d, MouseAction::Drag { pos: 1 });
        assert_eq!(
            sel(&ed),
            (11, 0),
            "word drag backwards keeps the whole first word"
        );

        ed.mouse(&d, press(14, 3));
        assert_eq!(sel(&ed), (12, 24), "triple click selects the last line");
        ed.mouse(&d, press(2, 1));
        ed.mouse(
            &d,
            MouseAction::Press {
                pos: 9,
                clicks: 1,
                extend: true,
                add: false,
            },
        );
        assert_eq!(sel(&ed), (2, 9));
        ed.mouse(
            &d,
            MouseAction::Press {
                pos: 14,
                clicks: 1,
                extend: false,
                add: true,
            },
        );
        assert_eq!(ed.selection.len(), 2);
    }

    #[test]
    fn vim_mouse_modes() {
        let d = doc("abc def\n\nxyz\n");
        let mut ed = Editor::new(true);
        ed.mouse(&d, press(7, 1)); // after "def": clamped onto the last char
        assert_eq!(sel(&ed), (6, 6));
        ed.mouse(&d, MouseAction::Drag { pos: 2 });
        assert_eq!(ed.vim.as_ref().unwrap().mode, Mode::Visual);
        assert_eq!(sel(&ed), (6, 2), "visual head is inclusive");
        ed.mouse(&d, MouseAction::Release);
        ed.mouse(&d, press(1, 1));
        assert_eq!(ed.vim.as_ref().unwrap().mode, Mode::Normal);
        ed.mouse(&d, press(9, 3));
        assert_eq!(ed.vim.as_ref().unwrap().mode, Mode::VisualLine);
    }

    #[test]
    fn wheel_scroll_clamps() {
        let d = doc(&"x\n".repeat(100));
        let mut ed = Editor::new(false);
        ed.view_height = 10;
        ed.scroll_by(&d, 3, 0);
        assert_eq!(ed.scroll_line, 3);
        ed.scroll_by(&d, -10, 0);
        assert_eq!(ed.scroll_line, 0);
        ed.view_width = 20;
        ed.scroll_by(&d, 0, 50);
        assert_eq!(ed.scroll_col, 0, "nothing is longer than the view");
        ed.scroll_by(&d, 1000, 0);
        assert_eq!(ed.scroll_line, 91);
        assert_eq!(ed.primary().head, 0, "the cursor does not move");
    }
}
