//! Change sets: non-overlapping replacements applied atomically, with inverses for undo
//! and tree-sitter edits for incremental parsing.

use ropey::Rope;
use tree_sitter::{InputEdit, Point};

/// Replace chars `from..to` with `text`. Coordinates are char indices in the document
/// *before* the change set is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub from: usize,
    pub to: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeSet {
    /// Sorted by `from`, non-overlapping.
    changes: Vec<Change>,
}

impl ChangeSet {
    /// Builds a change set. Overlapping changes are merged into the first one's range, so
    /// callers working from multiple cursors cannot corrupt the document.
    pub fn new(mut changes: Vec<Change>) -> Self {
        changes.sort_by_key(|c| (c.from, c.to));
        let mut out: Vec<Change> = Vec::with_capacity(changes.len());
        for c in changes {
            match out.last_mut() {
                // Overlap, or two insertions at the same point (e.g. two cursors in one spot).
                Some(prev)
                    if c.from < prev.to
                        || (c.from == c.to && prev.from == prev.to && c.from == prev.from) =>
                {
                    prev.to = prev.to.max(c.to);
                    prev.text.push_str(&c.text);
                }
                _ => out.push(c),
            }
        }
        Self { changes: out }
    }

    pub fn single(from: usize, to: usize, text: impl Into<String>) -> Self {
        Self::new(vec![Change {
            from,
            to,
            text: text.into(),
        }])
    }

    pub fn is_empty(&self) -> bool {
        self.changes
            .iter()
            .all(|c| c.from == c.to && c.text.is_empty())
    }

    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    /// Applies to `rope`. Returns the inverse change set (in post-apply coordinates) and the
    /// tree-sitter edits, in application order.
    pub fn apply(&self, rope: &mut Rope) -> (ChangeSet, Vec<InputEdit>) {
        let mut inverse = Vec::with_capacity(self.changes.len());
        let mut edits = Vec::with_capacity(self.changes.len());
        // Post-apply position of each change start: shift by the size deltas of earlier changes.
        let mut delta: isize = 0;
        let mut new_starts = Vec::with_capacity(self.changes.len());
        for c in &self.changes {
            new_starts.push((c.from as isize + delta) as usize);
            delta += c.text.chars().count() as isize - (c.to - c.from) as isize;
        }
        // Apply back to front so earlier coordinates stay valid.
        for (c, new_from) in self.changes.iter().zip(new_starts).rev() {
            let len = rope.len_chars();
            let from = c.from.min(len);
            let to = c.to.min(len).max(from);
            let removed = rope.slice(from..to).to_string();

            let start_byte = rope.char_to_byte(from);
            let old_end_byte = rope.char_to_byte(to);
            let start_position = point_at(rope, start_byte);
            let old_end_position = point_at(rope, old_end_byte);

            rope.remove(from..to);
            rope.insert(from, &c.text);

            let new_end_byte = start_byte + c.text.len();
            edits.push(InputEdit {
                start_byte,
                old_end_byte,
                new_end_byte,
                start_position,
                old_end_position,
                new_end_position: point_at(rope, new_end_byte),
            });
            inverse.push(Change {
                from: new_from,
                to: new_from + c.text.chars().count(),
                text: removed,
            });
        }
        inverse.reverse();
        (ChangeSet { changes: inverse }, edits)
    }

    /// Maps a pre-change position to its post-change position. A position inside a
    /// replaced range moves to the end of the inserted text (`assoc_after`) or its start.
    pub fn map_pos(&self, pos: usize, assoc_after: bool) -> usize {
        let mut delta: isize = 0;
        for c in &self.changes {
            if pos < c.from {
                break;
            }
            let inserted = c.text.chars().count() as isize;
            // At the start of, or inside, the replaced range (a pure insertion at `pos`
            // counts as "at the start").
            if pos == c.from || pos < c.to {
                let start = c.from as isize + delta;
                return if assoc_after {
                    (start + inserted) as usize
                } else {
                    start as usize
                };
            }
            delta += inserted - (c.to - c.from) as isize;
        }
        (pos as isize + delta).max(0) as usize
    }
}

fn point_at(rope: &Rope, byte: usize) -> Point {
    let line = rope.byte_to_line(byte);
    Point {
        row: line,
        column: byte - rope.line_to_byte(line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(from: usize, to: usize, text: &str) -> Change {
        Change {
            from,
            to,
            text: text.into(),
        }
    }

    #[test]
    fn multi_change_apply_and_invert() {
        let mut rope = Rope::from_str("hello world");
        let cs = ChangeSet::new(vec![ch(6, 11, "there"), ch(0, 0, ">> "), ch(5, 5, ",")]);
        let (inv, edits) = cs.apply(&mut rope);
        assert_eq!(rope.to_string(), ">> hello, there");
        assert_eq!(edits.len(), 3);
        inv.apply(&mut rope);
        assert_eq!(rope.to_string(), "hello world");
    }

    #[test]
    fn edits_have_byte_and_point_positions() {
        let mut rope = Rope::from_str("aé\nbc");
        let (_, edits) = ChangeSet::single(4, 5, "XY").apply(&mut rope);
        assert_eq!(rope.to_string(), "aé\nbXY");
        let e = edits[0];
        assert_eq!((e.start_byte, e.old_end_byte, e.new_end_byte), (5, 6, 7));
        assert_eq!(e.start_position, Point { row: 1, column: 1 });
        assert_eq!(e.new_end_position, Point { row: 1, column: 3 });
    }

    #[test]
    fn map_positions() {
        // "abcdef": replace "cd" with "XYZ", insert "!" at 0.
        let cs = ChangeSet::new(vec![ch(2, 4, "XYZ"), ch(0, 0, "!")]);
        assert_eq!(cs.map_pos(0, true), 1);
        assert_eq!(cs.map_pos(0, false), 0);
        assert_eq!(cs.map_pos(1, true), 2);
        assert_eq!(cs.map_pos(3, true), 6);
        assert_eq!(cs.map_pos(3, false), 3);
        assert_eq!(cs.map_pos(4, true), 6);
        assert_eq!(cs.map_pos(5, true), 7);
    }

    #[test]
    fn overlapping_changes_merge() {
        let cs = ChangeSet::new(vec![ch(0, 3, "a"), ch(2, 5, "b")]);
        assert_eq!(cs.changes().len(), 1);
        let mut rope = Rope::from_str("0123456");
        cs.apply(&mut rope);
        assert_eq!(rope.to_string(), "ab56");
    }

    #[test]
    fn clamps_out_of_range() {
        let mut rope = Rope::from_str("abc");
        ChangeSet::single(2, 99, "Z").apply(&mut rope);
        assert_eq!(rope.to_string(), "abZ");
    }
}
