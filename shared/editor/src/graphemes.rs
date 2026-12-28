//! Grapheme-cluster navigation and display widths on a rope.
//!
//! Cursor positions are char indices. Movement steps over whole grapheme clusters, so
//! `"\r\n"`, combining marks and emoji sequences behave as one unit.

use ropey::{Rope, RopeSlice};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
use unicode_width::UnicodeWidthStr;

/// Lines longer than this are treated as one cell per char for column math. This keeps
/// cursor and render costs O(1) on minified files with multi-megabyte lines.
pub const LONG_LINE: usize = 10_000;

pub fn next_grapheme_boundary(slice: RopeSlice<'_>, char_idx: usize) -> usize {
    nth_boundary(slice, char_idx, true)
}

pub fn prev_grapheme_boundary(slice: RopeSlice<'_>, char_idx: usize) -> usize {
    nth_boundary(slice, char_idx, false)
}

fn nth_boundary(slice: RopeSlice<'_>, char_idx: usize, forward: bool) -> usize {
    let len = slice.len_chars();
    if (forward && char_idx >= len) || (!forward && char_idx == 0) {
        return char_idx.min(len);
    }
    let byte_idx = slice.char_to_byte(char_idx);
    let (mut chunk, mut chunk_byte, _, _) = slice.chunk_at_byte(byte_idx);
    let mut cursor = GraphemeCursor::new(byte_idx, slice.len_bytes(), true);
    loop {
        let result = if forward {
            cursor.next_boundary(chunk, chunk_byte)
        } else {
            cursor.prev_boundary(chunk, chunk_byte)
        };
        match result {
            Ok(None) => return if forward { len } else { 0 },
            Ok(Some(b)) => return slice.byte_to_char(b),
            Err(GraphemeIncomplete::NextChunk) => {
                chunk_byte += chunk.len();
                let (c, _, _, _) = slice.chunk_at_byte(chunk_byte);
                chunk = c;
            }
            Err(GraphemeIncomplete::PrevChunk) => {
                let (c, b, _, _) = slice.chunk_at_byte(chunk_byte - 1);
                chunk = c;
                chunk_byte = b;
            }
            Err(GraphemeIncomplete::PreContext(n)) => {
                let ctx = slice.chunk_at_byte(n - 1).0;
                cursor.provide_context(ctx, n - ctx.len());
            }
            Err(GraphemeIncomplete::InvalidOffset) => return char_idx,
        }
    }
}

/// Display width of one grapheme at visual column `col` (tabs advance to the next stop).
pub fn grapheme_width(g: &str, col: usize, tab_width: usize) -> usize {
    if g == "\t" {
        tab_width - (col % tab_width)
    } else if g.starts_with(|c: char| c.is_control()) {
        // Control characters are drawn as a single replacement cell.
        1
    } else {
        g.width().max(1)
    }
}

/// Char length of `line` without its trailing line break (`\n`, `\r\n` or `\r`).
pub fn line_len_without_break(line: RopeSlice<'_>) -> usize {
    let len = line.len_chars();
    if len == 0 {
        return 0;
    }
    match line.char(len - 1) {
        '\n' if len >= 2 && line.char(len - 2) == '\r' => len - 2,
        '\n' | '\r' | '\u{2028}' | '\u{2029}' | '\u{0B}' | '\u{0C}' | '\u{85}' => len - 1,
        _ => len,
    }
}

/// How many cells the widest line takes, nearly: for a scroll bar. It looks at every byte once and
/// shapes nothing, so that it is quick for large files, too.
pub fn widest<'a>(chunks: impl Iterator<Item = &'a str>, tab_width: usize) -> usize {
    let tab = tab_width.max(1);
    let (mut most, mut col) = (0, 0);
    for b in chunks.flat_map(str::bytes) {
        match b {
            b'\n' => {
                most = most.max(col);
                col = 0;
            }
            b'\r' => {}
            b'\t' => col += tab - col % tab,
            // The rest of a letter that has begun.
            0x80..=0xbf => {}
            // Chinese, Japanese and Korean, and pictures.
            0xe3..=0xed | 0xf0.. => col += 2,
            _ => col += 1,
        }
    }
    most.max(col)
}

/// Visual column of `char_in_line` (a char offset inside the line).
pub fn visual_col(line: RopeSlice<'_>, char_in_line: usize, tab_width: usize) -> usize {
    let end = char_in_line.min(line_len_without_break(line));
    if line.len_chars() > LONG_LINE {
        return end;
    }
    let mut col = 0;
    let mut pos = 0;
    while pos < end {
        let next = next_grapheme_boundary(line, pos);
        let g = line.slice(pos..next).to_string();
        col += grapheme_width(&g, col, tab_width);
        pos = next;
    }
    col
}

/// The char offset in `line` whose visual column is closest to (not past) `target_col`.
pub fn char_at_visual_col(line: RopeSlice<'_>, target_col: usize, tab_width: usize) -> usize {
    let end = line_len_without_break(line);
    if line.len_chars() > LONG_LINE {
        return target_col.min(end);
    }
    let mut col = 0;
    let mut pos = 0;
    while pos < end {
        let next = next_grapheme_boundary(line, pos);
        let g = line.slice(pos..next).to_string();
        let w = grapheme_width(&g, col, tab_width);
        if col + w > target_col {
            break;
        }
        col += w;
        pos = next;
    }
    pos
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharClass {
    Whitespace,
    Word,
    Punctuation,
    Eol,
}

pub fn char_class(c: char) -> CharClass {
    if c == '\n' || c == '\r' {
        CharClass::Eol
    } else if c.is_whitespace() {
        CharClass::Whitespace
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punctuation
    }
}

/// Start of the next word (vim `w`). Crosses line breaks but stops on empty lines.
pub fn next_word_start(rope: &Rope, pos: usize) -> usize {
    let len = rope.len_chars();
    if pos >= len {
        return len;
    }
    let mut i = pos;
    let start_class = char_class(rope.char(i));
    if start_class != CharClass::Eol {
        while i < len && char_class(rope.char(i)) == start_class {
            i += 1;
        }
    }
    while i < len {
        match rope.char(i) {
            '\n' => {
                i += 1;
                // An empty line is a word of its own.
                if i < len && matches!(rope.char(i), '\n' | '\r') {
                    return i;
                }
            }
            c if c.is_whitespace() => i += 1,
            _ => break,
        }
    }
    i.min(len)
}

/// Start of the previous word (vim `b`).
pub fn prev_word_start(rope: &Rope, pos: usize) -> usize {
    if pos == 0 {
        return 0;
    }
    let mut i = pos;
    while i > 0
        && matches!(
            char_class(rope.char(i - 1)),
            CharClass::Whitespace | CharClass::Eol
        )
    {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }
    let class = char_class(rope.char(i - 1));
    while i > 0 && char_class(rope.char(i - 1)) == class {
        i -= 1;
    }
    i
}

/// End of the current/next word (vim `e`): the index of its last char.
pub fn next_word_end(rope: &Rope, pos: usize) -> usize {
    let len = rope.len_chars();
    if len == 0 {
        return 0;
    }
    let mut i = (pos + 1).min(len);
    while i < len
        && matches!(
            char_class(rope.char(i)),
            CharClass::Whitespace | CharClass::Eol
        )
    {
        i += 1;
    }
    if i >= len {
        return len.saturating_sub(1);
    }
    let class = char_class(rope.char(i));
    while i + 1 < len && char_class(rope.char(i + 1)) == class {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_widest_line_is_found() {
        let of = |t: &str| widest(std::iter::once(t), 4);
        assert_eq!(of(""), 0);
        assert_eq!(of("ab\n\tabc\r\nx"), 7);
        assert_eq!(of("a\tb"), 5);
        assert_eq!(of("Привіт\n日本"), 6);
        // A line may be spread over several pieces.
        assert_eq!(widest(["ab", "cd\ne"].into_iter(), 4), 4);
    }

    #[test]
    fn crlf_and_combining_are_single_graphemes() {
        let r = Rope::from_str("a\r\ne\u{301}x");
        let s = r.slice(..);
        assert_eq!(next_grapheme_boundary(s, 0), 1);
        assert_eq!(next_grapheme_boundary(s, 1), 3);
        assert_eq!(next_grapheme_boundary(s, 3), 5);
        assert_eq!(prev_grapheme_boundary(s, 5), 3);
        assert_eq!(prev_grapheme_boundary(s, 3), 1);
        assert_eq!(next_grapheme_boundary(s, 6), 6);
        assert_eq!(prev_grapheme_boundary(s, 0), 0);
    }

    #[test]
    fn boundaries_across_chunks() {
        // Large enough for ropey to split into several chunks.
        let text = "é".repeat(5000);
        let r = Rope::from_str(&text);
        let s = r.slice(..);
        let mut pos = 0;
        let mut n = 0;
        while pos < r.len_chars() {
            pos = next_grapheme_boundary(s, pos);
            n += 1;
        }
        assert_eq!(n, 5000);
        assert_eq!(prev_grapheme_boundary(s, r.len_chars()), r.len_chars() - 1);
    }

    #[test]
    fn columns_with_tabs_and_wide_chars() {
        let r = Rope::from_str("\tab日本\n");
        let line = r.line(0);
        assert_eq!(visual_col(line, 1, 4), 4);
        assert_eq!(visual_col(line, 3, 4), 6);
        assert_eq!(visual_col(line, 4, 4), 8);
        assert_eq!(visual_col(line, 99, 4), 10);
        assert_eq!(char_at_visual_col(line, 7, 4), 3);
        assert_eq!(char_at_visual_col(line, 8, 4), 4);
        assert_eq!(char_at_visual_col(line, 100, 4), 5);
    }

    #[test]
    fn line_breaks_are_excluded() {
        let r = Rope::from_str("ab\r\ncd\nef");
        assert_eq!(line_len_without_break(r.line(0)), 2);
        assert_eq!(line_len_without_break(r.line(1)), 2);
        assert_eq!(line_len_without_break(r.line(2)), 2);
    }

    #[test]
    fn word_motions() {
        let r = Rope::from_str("foo.bar  baz\nqux");
        assert_eq!(next_word_start(&r, 0), 3);
        assert_eq!(next_word_start(&r, 3), 4);
        assert_eq!(next_word_start(&r, 4), 9);
        assert_eq!(next_word_start(&r, 9), 13);
        assert_eq!(next_word_start(&r, 12), 13);
        assert_eq!(prev_word_start(&r, 13), 9);
        assert_eq!(prev_word_start(&r, 9), 4);
        assert_eq!(prev_word_start(&r, 4), 3);
        assert_eq!(next_word_end(&r, 0), 2);
        assert_eq!(next_word_end(&r, 2), 3);
        assert_eq!(next_word_end(&r, 9), 11);
    }
}
