//! Changes a server asks for, applied to a text.

use crate::client::RawEdit;
use crate::position::{Encoding, Pos};

/// The byte in `text` at a server's position. Past a line's end it is that end, past the
/// text's end that one.
fn byte_at(text: &str, lines: &[usize], pos: Pos, enc: Encoding) -> usize {
    let Some(&start) = lines.get(pos.line as usize) else {
        return text.len();
    };
    let end = lines.get(pos.line as usize + 1).copied();
    let line = &text[start..end.unwrap_or(text.len())];
    let line = line.trim_end_matches(['\n', '\r']);
    let mut units = 0;
    for (i, c) in line.char_indices() {
        if units >= pos.character as usize {
            return start + i;
        }
        units += match enc {
            Encoding::Utf8 => c.len_utf8(),
            Encoding::Utf16 => c.len_utf16(),
        };
    }
    start + line.len()
}

/// `text` with the edits made, or nothing if they overlap.
pub fn apply(text: &str, edits: &[RawEdit], enc: Encoding) -> Option<String> {
    let mut lines = vec![0];
    lines.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let mut places: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|e| {
            let from = byte_at(text, &lines, e.start, enc);
            let to = byte_at(text, &lines, e.end, enc);
            (from, to.max(from), e.text.as_str())
        })
        .collect();
    // Stable: insertions at one place keep the order they came in.
    places.sort_by_key(|(from, to, _)| (*from, *to));
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (from, to, new) in places {
        if from < done {
            return None;
        }
        out.push_str(&text[done..from]);
        out.push_str(new);
        done = to;
    }
    out.push_str(&text[done..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(from: (u32, u32), to: (u32, u32), text: &str) -> RawEdit {
        let pos = |(line, character)| Pos { line, character };
        RawEdit {
            start: pos(from),
            end: pos(to),
            text: text.into(),
        }
    }

    #[test]
    fn edits_land_where_the_server_means() {
        let text = "let 😀 = 'a'\r\nend";
        // The emoji is two UTF-16 units and four bytes.
        let quote = |a, b| [edit((0, a), (0, b), "\"b\""), edit((1, 0), (1, 0), "// ")];
        let want = Some("let 😀 = \"b\"\r\n// end".to_string());
        assert_eq!(apply(text, &quote(9, 12), Encoding::Utf16), want);
        assert_eq!(apply(text, &quote(11, 14), Encoding::Utf8), want);
        // The whole text, as formatters send it, however far past the end they point.
        let all = [edit((0, 0), (99, 0), "new\n")];
        assert_eq!(apply(text, &all, Encoding::Utf16).as_deref(), Some("new\n"));
        // Two that overlap would garble the file.
        let clash = [edit((0, 0), (0, 5), "x"), edit((0, 3), (0, 6), "y")];
        assert_eq!(apply(text, &clash, Encoding::Utf16), None);
    }
}
