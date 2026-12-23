//! Text diffing for Hefest: line diffs grouped into hunks with context, intra-line word
//! diffs, side-by-side rows, applying a chosen subset of changes (how partial staging,
//! unstaging and discarding work), gutter change marks and merge-conflict markers.
//!
//! Everything here is pure and works on `&str`. Lines keep their terminators (`\n` or
//! `\r\n`), so applying changes preserves line endings and a missing final newline.

mod apply;
mod conflict;
mod patch;
mod word;

pub use apply::apply_selected;
pub use conflict::{Conflict, Resolution, Segment, parse_conflicts, resolve};
pub use patch::{FilePatch, FileStatus, parse_patch, unquote};
pub use word::word_diff;

use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};

/// Lines of context around each change, as in `git diff`.
pub const DEFAULT_CONTEXT: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    Removed,
    Added,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// 1-based line number in the old text (context and removed lines).
    pub old: Option<u32>,
    /// 1-based line number in the new text (context and added lines).
    pub new: Option<u32>,
    /// The line including its terminator, if it had one.
    pub raw: String,
}

impl DiffLine {
    /// The line without its terminator.
    pub fn text(&self) -> &str {
        strip_eol(&self.raw)
    }

    /// The last line of a file without a final newline.
    pub fn missing_newline(&self) -> bool {
        !self.raw.ends_with('\n')
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// 0-based index of the first old line shown (context included), and how many.
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    /// The `@@ -a,b +c,d @@` header, 1-based as in unified diffs.
    pub fn header(&self) -> String {
        let fmt = |start: u32, len: u32| {
            let start = if len == 0 { start } else { start + 1 };
            if len == 1 {
                format!("{start}")
            } else {
                format!("{start},{len}")
            }
        };
        format!(
            "@@ -{} +{} @@",
            fmt(self.old_start, self.old_len),
            fmt(self.new_start, self.new_len)
        )
    }

    /// Rows for a side-by-side view: indices into `lines` for the left (old) and right
    /// (new) column. A removed run followed by an added run is paired line by line.
    pub fn side_by_side(&self) -> Vec<(Option<usize>, Option<usize>)> {
        let mut rows = Vec::with_capacity(self.lines.len());
        let mut i = 0;
        while i < self.lines.len() {
            if self.lines[i].kind == LineKind::Context {
                rows.push((Some(i), Some(i)));
                i += 1;
                continue;
            }
            let removed_start = i;
            while i < self.lines.len() && self.lines[i].kind == LineKind::Removed {
                i += 1;
            }
            let added_start = i;
            while i < self.lines.len() && self.lines[i].kind == LineKind::Added {
                i += 1;
            }
            let (r, a) = (added_start - removed_start, i - added_start);
            for k in 0..r.max(a) {
                rows.push((
                    (k < r).then_some(removed_start + k),
                    (k < a).then_some(added_start + k),
                ));
            }
        }
        rows
    }

    /// For each changed line, the line it pairs with for a word diff (same position in the
    /// neighbouring removed/added run), if any.
    pub fn partner(&self, idx: usize) -> Option<usize> {
        self.side_by_side()
            .into_iter()
            .find_map(|(l, r)| match (l, r) {
                (Some(l), Some(r)) if l != r && l == idx => Some(r),
                (Some(l), Some(r)) if l != r && r == idx => Some(l),
                _ => None,
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileDiff {
    pub hunks: Vec<Hunk>,
    pub added: u32,
    pub removed: u32,
}

impl FileDiff {
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty()
    }
}

/// Line ranges that changed, without context: the raw edit script.
fn changes<'a>(old: &'a str, new: &'a str) -> (InternedInput<&'a str>, Vec<imara_diff::Hunk>) {
    let input = InternedInput::new(old, new);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    let hunks = diff.hunks().collect();
    (input, hunks)
}

/// The lines to replace to turn `old` into `new`: chars of `old`, and what goes there.
/// Everything that stays is left alone, so cursors and marks in it can stay as well.
pub fn edits(old: &str, new: &str) -> Vec<(Range<usize>, String)> {
    let starts = |text: &str| {
        let mut at = 0;
        let mut out = vec![0];
        out.extend(split_lines(text).iter().map(|l| {
            at += l.chars().count();
            at
        }));
        out
    };
    let (from, new_lines) = (starts(old), split_lines(new));
    let (_input, raw) = changes(old, new);
    raw.into_iter()
        .map(|h| {
            let chars = from[h.before.start as usize]..from[h.before.end as usize];
            let lines = &new_lines[h.after.start as usize..h.after.end as usize];
            (chars, lines.concat())
        })
        .collect()
}

/// A line diff of `old` → `new` grouped into hunks with `context` lines around changes.
pub fn diff(old: &str, new: &str, context: u32) -> FileDiff {
    let old_lines: Vec<&str> = split_lines(old);
    let new_lines: Vec<&str> = split_lines(new);
    let (_input, raw) = changes(old, new);
    let mut out = FileDiff::default();
    let old_len = old_lines.len() as u32;

    // Group changes whose gap is small enough for the context to touch.
    let mut groups: Vec<Vec<&imara_diff::Hunk>> = Vec::new();
    for h in &raw {
        match groups.last_mut() {
            Some(g)
                if g.last()
                    .is_some_and(|p| h.before.start - p.before.end <= 2 * context) =>
            {
                g.push(h)
            }
            _ => groups.push(vec![h]),
        }
    }

    for group in groups {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let lead = first.before.start.min(context);
        let old_start = first.before.start - lead;
        let new_start = first.after.start - lead;
        let mut lines = Vec::new();
        let (mut o, mut n) = (old_start, new_start);
        let context_to = |lines: &mut Vec<DiffLine>, o: &mut u32, n: &mut u32, end: u32| {
            while *o < end {
                lines.push(DiffLine {
                    kind: LineKind::Context,
                    old: Some(*o + 1),
                    new: Some(*n + 1),
                    raw: old_lines[*o as usize].to_string(),
                });
                *o += 1;
                *n += 1;
            }
        };
        for h in &group {
            context_to(&mut lines, &mut o, &mut n, h.before.start);
            for i in h.before.clone() {
                lines.push(DiffLine {
                    kind: LineKind::Removed,
                    old: Some(i + 1),
                    new: None,
                    raw: old_lines[i as usize].to_string(),
                });
            }
            for i in h.after.clone() {
                lines.push(DiffLine {
                    kind: LineKind::Added,
                    old: None,
                    new: Some(i + 1),
                    raw: new_lines[i as usize].to_string(),
                });
            }
            out.removed += h.before.len() as u32;
            out.added += h.after.len() as u32;
            o = h.before.end;
            n = h.after.end;
        }
        let trail_end = (last.before.end + context).min(old_len);
        context_to(&mut lines, &mut o, &mut n, trail_end);
        out.hunks.push(Hunk {
            old_start,
            old_len: o - old_start,
            new_start,
            new_len: n - new_start,
            lines,
        });
    }
    out
}

/// How a line in the new text differs from the old text, for editor gutter marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Added,
    Modified,
    /// Lines were deleted just above this line (or at the end, on the last line).
    Deleted,
}

/// Gutter marks: 0-based new-line ranges with their kind.
pub fn line_marks(old: &str, new: &str) -> Vec<(Range<u32>, Mark)> {
    let (_input, raw) = changes(old, new);
    let new_count = split_lines(new).len() as u32;
    raw.into_iter()
        .map(|h| {
            if h.before.is_empty() {
                (h.after, Mark::Added)
            } else if h.after.is_empty() {
                let at = h.after.start.min(new_count.saturating_sub(1));
                (at..at + 1, Mark::Deleted)
            } else {
                (h.after, Mark::Modified)
            }
        })
        .collect()
}

/// Whether bytes look binary (a NUL in the first 8000 bytes, as git decides).
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|&b| b == 0)
}

/// Lines with their terminators. A trailing piece without a newline is a line too.
pub fn split_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn strip_eol(line: &str) -> &str {
    line.strip_suffix('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_replace_only_the_lines_that_differ() {
        let cases = [
            ("ї = 1\nb\nc\n", "ї = 1;\nb\nc;\nd\n"),
            ("a\nb", "a\nb\n"),
            ("", "a\n"),
            ("a\nb\nc\n", "a\nc\n"),
            ("same\n", "same\n"),
        ];
        for (old, new) in cases {
            let mut out: Vec<char> = old.chars().collect();
            let edits = edits(old, new);
            for (at, text) in edits.iter().rev() {
                out.splice(at.clone(), text.chars());
            }
            assert_eq!(out.into_iter().collect::<String>(), new);
            assert!(old != new || edits.is_empty());
        }
        let edits = edits("a\nb\nc\n", "a\nB\nc\n");
        assert_eq!(edits, [(2..4, "B\n".to_string())]);
    }

    fn kinds(h: &Hunk) -> String {
        h.lines
            .iter()
            .map(|l| match l.kind {
                LineKind::Context => ' ',
                LineKind::Removed => '-',
                LineKind::Added => '+',
            })
            .collect()
    }

    #[test]
    fn hunks_have_context_and_numbers() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let new = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n10\n";
        let d = diff(old, new, 3);
        assert_eq!((d.added, d.removed), (1, 1));
        assert_eq!(d.hunks.len(), 1);
        let h = &d.hunks[0];
        assert_eq!(kinds(h), "   -+   ");
        assert_eq!(h.header(), "@@ -2,7 +2,7 @@");
        assert_eq!(h.lines[3].old, Some(5));
        assert_eq!(h.lines[4].new, Some(5));
        assert_eq!(h.lines[4].text(), "five");
    }

    #[test]
    fn distant_changes_split_close_ones_merge() {
        let old: String = (1..=30).map(|i| format!("{i}\n")).collect();
        let new = old.replace("\n2\n", "\ntwo\n").replace("\n25\n", "\nX\n");
        assert_eq!(diff(&old, &new, 3).hunks.len(), 2);
        let near = old
            .replace("\n5\n", "\nfive\n")
            .replace("\n9\n", "\nnine\n");
        assert_eq!(diff(&old, &near, 3).hunks.len(), 1);
    }

    #[test]
    fn whole_file_add_and_delete_and_crlf() {
        let d = diff("", "a\r\nb", 3);
        assert_eq!(d.hunks[0].header(), "@@ -0,0 +1,2 @@");
        assert!(d.hunks[0].lines[1].missing_newline());
        assert_eq!(d.hunks[0].lines[0].text(), "a");
        let d = diff("a\n", "", 3);
        assert_eq!(d.hunks[0].header(), "@@ -1 +0,0 @@");
        assert!(diff("same\n", "same\n", 3).is_empty());
    }

    #[test]
    fn side_by_side_pairs_runs() {
        let d = diff("a\nb\nc\nz\n", "a\nB\nz\nnew\n", 3);
        let h = &d.hunks[0];
        let rows = h.side_by_side();
        let text = |i: Option<usize>| i.map(|i| h.lines[i].text().to_string());
        let shown: Vec<_> = rows.iter().map(|(l, r)| (text(*l), text(*r))).collect();
        let s = |x: &str| Some(x.to_string());
        assert_eq!(
            shown,
            vec![
                (s("a"), s("a")),
                (s("b"), s("B")),
                (s("c"), None),
                (s("z"), s("z")),
                (None, s("new")),
            ]
        );
        assert_eq!(h.partner(1), Some(3));
    }

    #[test]
    fn marks_classify_changes() {
        let marks = line_marks("a\nb\nc\nd\n", "a\nB\nc\nnew\nd\n");
        assert_eq!(marks, vec![(1..2, Mark::Modified), (3..4, Mark::Added)]);
        assert_eq!(
            line_marks("a\nb\nc\n", "a\nc\n"),
            vec![(1..2, Mark::Deleted)]
        );
        assert_eq!(line_marks("a\nb\n", "a\n"), vec![(0..1, Mark::Deleted)]);
    }

    #[test]
    fn binary_detection() {
        assert!(is_binary(b"PNG\0\x01"));
        assert!(!is_binary("héllo".as_bytes()));
    }
}
