//! Intra-line word diff: which parts of a changed line actually changed.

use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};

/// Lines longer than this are highlighted as a whole (word diffs of minified files are
/// noise and cost time).
const MAX_LINE: usize = 1000;

/// Byte ranges that differ in `old` and `new`, at word granularity. Words are runs of
/// letters/digits/`_`, runs of whitespace, or single other characters. Adjacent changed
/// tokens are merged into one range.
pub fn word_diff(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    if old.len() > MAX_LINE || new.len() > MAX_LINE {
        return (vec![0..old.len()], vec![0..new.len()]);
    }
    let (a, b) = (tokens(old), tokens(new));
    let mut input: InternedInput<&str> = InternedInput::default();
    input.update_before(a.iter().map(|(_, t)| *t));
    input.update_after(b.iter().map(|(_, t)| *t));
    // Histogram falls back to Myers for small alphabets anyway; Myers is direct here.
    let diff = Diff::compute(Algorithm::Myers, &input);
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for h in diff.hunks() {
        if let Some(r) = span(&a, h.before) {
            left.push(r);
        }
        if let Some(r) = span(&b, h.after) {
            right.push(r);
        }
    }
    (left, right)
}

fn span(tokens: &[(usize, &str)], r: Range<u32>) -> Option<Range<usize>> {
    if r.is_empty() {
        return None;
    }
    let first = tokens.get(r.start as usize)?;
    let last = tokens.get(r.end as usize - 1)?;
    Some(first.0..last.0 + last.1.len())
}

/// Tokens with their byte offsets.
fn tokens(s: &str) -> Vec<(usize, &str)> {
    #[derive(PartialEq, Clone, Copy)]
    enum Class {
        Word,
        Space,
        Other,
    }
    let class = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            Class::Word
        } else if c.is_whitespace() {
            Class::Space
        } else {
            Class::Other
        }
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut prev: Option<Class> = None;
    for (i, c) in s.char_indices() {
        let k = class(c);
        if let Some(p) = prev
            && (p != k || k == Class::Other)
        {
            out.push((start, &s[start..i]));
            start = i;
        }
        prev = Some(k);
    }
    if start < s.len() {
        out.push((start, &s[start..]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_only_the_changed_word() {
        let (l, r) = word_diff("let total = a + b;", "let sum = a + b;");
        assert_eq!(l, vec![4..9]);
        assert_eq!(r, vec![4..7]);
    }

    #[test]
    fn insertions_and_unicode() {
        let (l, r) = word_diff("héllo world", "héllo big world");
        assert!(l.is_empty());
        assert_eq!(r.len(), 1);
        assert_eq!("héllo big world"[r[0].clone()].trim(), "big");
        let (l, r) = word_diff("f(x)", "f(x, y)");
        assert!(l.is_empty());
        assert_eq!(&"f(x, y)"[r[0].clone()], ", y");
    }

    #[test]
    fn long_lines_fall_back_to_whole_line() {
        let a = "x".repeat(2000);
        let (l, r) = word_diff(&a, "y");
        assert_eq!((l, r), (vec![0..2000], vec![0..1]));
    }
}
