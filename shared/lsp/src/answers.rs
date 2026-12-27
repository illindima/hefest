//! What servers answer, in Hefest's own terms: characters instead of their units, lines of text
//! instead of positions, and changes instead of edits.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use hefest_core::model::diagnostic::Diagnostic;
use hefest_core::model::files::Places;
use hefest_core::model::find::Hit;
use hefest_sys::files::{SMALL, read_text};
use ropey::Rope;

use crate::client::{Answer, RawDiagnostic};
use crate::edits;
use crate::position::{Encoding, Pos, char_col};

/// A server's problems at their characters in `text`, in order.
pub fn problems(text: &Rope, encoding: Encoding, raw: &[RawDiagnostic]) -> Vec<Diagnostic> {
    let last = text.len_lines().saturating_sub(1);
    let at = |pos: Pos| {
        let line = (pos.line as usize).min(last);
        let col = char_col(&text.line(line).to_string(), pos.character, encoding);
        (line, col)
    };
    let one = |r: &RawDiagnostic| {
        let start = at(r.start);
        Diagnostic {
            start,
            end: at(r.end).max(start),
            severity: r.severity,
            message: r.message.clone(),
            source: r.source.clone(),
            code: r.code.clone(),
        }
    };
    let mut out: Vec<Diagnostic> = raw.iter().map(one).collect();
    out.sort_by_key(|d| (d.start, d.severity));
    out
}

/// Places a server named, as lines to show, with `word` marked where it is what is there. Files
/// in `open` are taken as they are in it; the rest is read, so this is not for the UI's thread.
pub fn places(
    found: Vec<(PathBuf, Pos)>,
    encoding: Encoding,
    word: &str,
    folders: &Places,
    open: &HashMap<PathBuf, String>,
) -> Vec<(PathBuf, Hit)> {
    let one = |(path, pos): (PathBuf, Pos)| {
        let text = open.get(&path).cloned();
        let text = text.or_else(|| read_text(&path, SMALL).ok());
        let text = text.unwrap_or_default();
        let line = text.lines().nth(pos.line as usize).unwrap_or_default();
        let col = char_col(line, pos.character, encoding);
        let byte = line.char_indices().nth(col).map_or(line.len(), |(i, _)| i);
        let indent = line.len() - line.trim_start().len();
        let shown = line.trim().to_string();
        let start = byte.saturating_sub(indent).min(shown.len());
        let named = shown[start..].starts_with(word);
        let end = if named { start + word.len() } else { start };
        let hit = Hit {
            rel: folders.show(&path),
            line: pos.line as usize + 1,
            col,
            text: shown,
            ranges: std::iter::once(start..end).collect(),
        };
        (path, hit)
    };
    found.into_iter().map(one).collect()
}

/// A file formatted or fixed by a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewrite {
    /// What to change, by characters. Nothing, if it was right already.
    pub changes: Vec<(Range<usize>, String)>,
    /// What to tell the user.
    pub said: String,
}

/// What comes of asking to format (or `fix`) the file `name`, whose text is `text`, if nobody
/// `edited` it since.
pub fn rewrite(
    name: &str,
    fix: bool,
    text: &str,
    edited: bool,
    answer: Answer,
) -> Result<Rewrite, String> {
    let verb = if fix { "fix" } else { "format" };
    let failed = |why: &str| Err(format!("Could not {verb} {name}: {why}"));
    let (encoding, edits) = match answer {
        Answer::Edits(encoding, edits) => (encoding, edits),
        Answer::Failed(why) => return failed(&why),
        _ => return failed("the server's answer makes no sense"),
    };
    if edited {
        return failed("it was edited meanwhile");
    }
    let Some(new) = edits::apply(text, &edits, encoding) else {
        return failed("the server's edits overlap");
    };
    let changes = hefest_diff::edits(text, &new);
    let said = match (changes.is_empty(), fix) {
        (true, true) => format!("Nothing to fix in {name}"),
        (true, false) => format!("{name} is formatted already"),
        (false, true) => format!("Fixed {name}"),
        (false, false) => format!("Formatted {name}"),
    };
    Ok(Rewrite { changes, said })
}

#[cfg(test)]
mod tests {
    use hefest_core::model::diagnostic::Severity;

    use super::*;
    use crate::client::RawEdit;

    fn pos(line: u32, character: u32) -> Pos {
        Pos { line, character }
    }

    #[test]
    fn problems_count_characters_and_stay_in_the_text() {
        let text = Rope::from_str("aé😀b\nsecond\n");
        let raw = |line, from, to, severity| RawDiagnostic {
            start: pos(line, from),
            end: pos(line, to),
            severity,
            message: "m".into(),
            source: None,
            code: None,
        };
        let raw = [
            raw(1, 0, 6, Severity::Warning),
            raw(0, 2, 4, Severity::Error),
            raw(9, 0, 1, Severity::Hint),
        ];
        let out = problems(&text, Encoding::Utf16, &raw);
        // The emoji is two UTF-16 units, and one character.
        assert_eq!((out[0].start, out[0].end), ((0, 2), (0, 3)));
        assert_eq!(out[1].start, (1, 0));
        // Past the last line: the empty one after the final newline.
        assert_eq!(out[2].start, (2, 0));
    }

    #[test]
    fn places_are_shown_as_lines_with_the_name_marked() {
        let (file, folders) = (PathBuf::from("/w/a.rs"), Places::one("/w".into()));
        let open = HashMap::from([(file.clone(), "x\n    fn né() {}\n".to_string())]);
        let at = |n| vec![(file.clone(), pos(1, n))];
        let one = |n, word| {
            places(at(n), Encoding::Utf16, word, &folders, &open)
                .remove(0)
                .1
        };
        let hit = one(7, "né");
        assert_eq!((hit.rel.as_str(), hit.line, hit.col), ("a.rs", 2, 7));
        assert_eq!(&hit.text[hit.ranges[0].clone()], "né");
        // Another name there: the place, with nothing marked.
        assert!(one(4, "né").ranges[0].is_empty());
        // A line that is no longer there.
        let gone = places(
            vec![(file.clone(), pos(9, 3))],
            Encoding::Utf8,
            "né",
            &folders,
            &open,
        );
        assert_eq!(gone[0].1.text, "");
    }

    #[test]
    fn a_rewrite_says_what_it_did() {
        let edit = |text: &str| {
            let (start, end, text) = (pos(0, 0), pos(0, 1), text.to_string());
            Answer::Edits(Encoding::Utf8, vec![RawEdit { start, end, text }])
        };
        let one = |fix, edited, answer| rewrite("a.ts", fix, "a\n", edited, answer);
        let done = one(false, false, edit("b"));
        assert_eq!(done.as_ref().map(|d| d.said.as_str()), Ok("Formatted a.ts"));
        assert_eq!(done.map(|d| d.changes.len()), Ok(1));
        let same = one(true, false, edit("a"));
        assert_eq!(
            same.as_ref().map(|d| d.said.as_str()),
            Ok("Nothing to fix in a.ts")
        );
        assert!(same.is_ok_and(|d| d.changes.is_empty()));
        let late = one(true, true, edit("b"));
        assert_eq!(
            late,
            Err("Could not fix a.ts: it was edited meanwhile".into())
        );
        let no = one(false, false, Answer::Failed("no".into()));
        assert_eq!(no, Err("Could not format a.ts: no".into()));
    }
}
