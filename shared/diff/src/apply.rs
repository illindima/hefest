//! Applying a subset of a diff's changes: the core of staging, unstaging and discarding
//! single hunks or lines.
//!
//! - Stage lines: `apply_selected(index, &diff(index, worktree), selected)` is the new index.
//! - Unstage lines: `apply_selected(head, &diff(head, index), not selected)` is the new index.
//! - Discard lines: `apply_selected(index, &diff(index, worktree), not selected)` is the new
//!   worktree file.

use crate::{FileDiff, LineKind, split_lines};

/// Returns `old` with only the changes `apply(hunk, line)` accepts. `diff` must have been
/// computed from `old`. A removed line that is not applied stays; an added line that is not
/// applied is left out. Line endings come from the lines themselves.
pub fn apply_selected(
    old: &str,
    diff: &FileDiff,
    mut apply: impl FnMut(usize, usize) -> bool,
) -> String {
    let old_lines = split_lines(old);
    let mut out = Output::with_capacity(old.len());
    let mut next_old = 0usize;
    for (h, hunk) in diff.hunks.iter().enumerate() {
        let start = hunk.old_start as usize;
        for line in &old_lines[next_old.min(old_lines.len())..start.min(old_lines.len())] {
            out.push(line);
        }
        next_old = start;
        for (i, line) in hunk.lines.iter().enumerate() {
            match line.kind {
                LineKind::Context => {
                    out.push(&line.raw);
                    next_old += 1;
                }
                LineKind::Removed => {
                    if !apply(h, i) {
                        out.push(&line.raw);
                    }
                    next_old += 1;
                }
                LineKind::Added => {
                    if apply(h, i) {
                        out.push(&line.raw);
                    }
                }
            }
        }
    }
    for line in old_lines.iter().skip(next_old) {
        out.push(line);
    }
    out.finish()
}

/// Joins lines; if a line without a terminator is followed by another, it gets one (in the
/// style the text uses), so mixing old and new lines never glues two lines together.
struct Output {
    text: String,
    eol: Option<&'static str>,
}

impl Output {
    fn with_capacity(n: usize) -> Self {
        Self {
            text: String::with_capacity(n),
            eol: None,
        }
    }

    fn push(&mut self, line: &str) {
        if self.eol.is_none() && line.ends_with('\n') {
            self.eol = Some(if line.ends_with("\r\n") { "\r\n" } else { "\n" });
        }
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push_str(self.eol.unwrap_or("\n"));
        }
        self.text.push_str(line);
    }

    fn finish(self) -> String {
        self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff;

    #[test]
    fn all_or_nothing_reproduce_inputs() {
        let cases = [
            ("a\nb\nc\n", "a\nB\nc\nd\n"),
            ("", "x\ny"),
            ("x\ny", ""),
            ("one\r\ntwo\r\n", "one\r\n2\r\nthree\r\n"),
            ("no newline", "no newline\nmore\n"),
        ];
        for (old, new) in cases {
            let d = diff(old, new, 3);
            assert_eq!(
                apply_selected(old, &d, |_, _| true),
                new,
                "{old:?} -> {new:?}"
            );
            assert_eq!(
                apply_selected(old, &d, |_, _| false),
                old,
                "{old:?} -> {new:?}"
            );
        }
    }

    #[test]
    fn single_lines_and_hunks() {
        let old: String = (1..=20).map(|i| format!("{i}\n")).collect();
        let new = old
            .replace("\n2\n", "\ntwo\n")
            .replace("\n18\n", "\neighteen\n");
        let d = diff(&old, &new, 3);
        assert_eq!(d.hunks.len(), 2);
        // Stage only the second hunk.
        let staged = apply_selected(&old, &d, |h, _| h == 1);
        assert_eq!(staged, old.replace("\n18\n", "\neighteen\n"));
        // Stage only the added line of the first hunk: "two" is inserted, "2" stays.
        let add_idx = d.hunks[0]
            .lines
            .iter()
            .position(|l| l.kind == LineKind::Added)
            .unwrap();
        let partial = apply_selected(&old, &d, |h, i| h == 0 && i == add_idx);
        assert!(partial.starts_with("1\n2\ntwo\n3\n"), "{partial:?}");
    }

    #[test]
    fn unterminated_last_line_gets_a_newline_when_followed() {
        let old = "a";
        let new = "a\nb\n";
        let d = diff(old, new, 3);
        // Only add "b": the old "a" stays, and must not glue onto "b".
        let b = d.hunks[0]
            .lines
            .iter()
            .position(|l| l.text() == "b")
            .unwrap();
        let out = apply_selected(old, &d, |_, i| i == b);
        assert_eq!(out, "a\nb\n");
    }
}
