//! Brackets and quotes that close themselves while typing.

use ropey::Rope;

use crate::change::{Change, ChangeSet};
use crate::document::Document;
use crate::editor::Editor;
use crate::selection::{Range, Selection};
use crate::syntax::Lang;

/// The mark that closes `open`, if it pairs in this language.
fn closer(open: char, lang: Option<Lang>) -> Option<char> {
    Some(match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '"' => '"',
        // Lifetimes in Rust; apostrophes in prose.
        '\'' if !matches!(lang, None | Some(Lang::Rust | Lang::Markdown)) => '\'',
        '`' if matches!(
            lang,
            Some(
                Lang::JavaScript
                    | Lang::TypeScript
                    | Lang::Tsx
                    | Lang::Vue
                    | Lang::Go
                    | Lang::Markdown
                    | Lang::Bash
            )
        ) =>
        {
            '`'
        }
        _ => return None,
    })
}

fn char_at(rope: &Rope, pos: usize) -> Option<char> {
    (pos < rope.len_chars()).then(|| rope.char(pos))
}

fn char_before(rope: &Rope, pos: usize) -> Option<char> {
    pos.checked_sub(1).and_then(|p| char_at(rope, p))
}

/// Whether `pos` is between an opening mark and the one that closes it.
pub(crate) fn inside_pair(rope: &Rope, pos: usize, lang: Option<Lang>) -> bool {
    char_before(rope, pos)
        .and_then(|c| closer(c, lang))
        .is_some_and(|close| char_at(rope, pos) == Some(close))
}

/// What typing a char does at one cursor.
enum Typed {
    Plain,
    /// The closing mark is already there: go past it.
    StepOver,
    /// Put the closing mark after the cursor (or around the selection).
    Pair(char),
}

fn typed(rope: &Rope, r: Range, c: char, lang: Option<Lang>) -> Typed {
    let close = closer(c, lang);
    if !r.is_empty() {
        return close.map_or(Typed::Plain, Typed::Pair);
    }
    let next = char_at(rope, r.head);
    let quote = close == Some(c);
    if next == Some(c) && (quote || matches!(c, ')' | ']' | '}')) {
        return Typed::StepOver;
    }
    let Some(close) = close else {
        return Typed::Plain;
    };
    // Only where nothing follows that the closing mark would cut off.
    let room = next.is_none_or(|n| n.is_whitespace() || ")]}>,;:.".contains(n));
    // `don't`, and the third quote of `"""`.
    let word = quote
        && char_before(rope, r.head).is_some_and(|p| p.is_alphanumeric() || p == '_' || p == c);
    // Prefixed strings (`f"…"`, `r"…"`, `b"…"`) do pair.
    let prefix = c != '`' && quote && string_prefix(rope, r.head, lang);
    if room && (!word || prefix) {
        Typed::Pair(close)
    } else {
        Typed::Plain
    }
}

fn string_prefix(rope: &Rope, pos: usize, lang: Option<Lang>) -> bool {
    if !matches!(lang, Some(Lang::Python | Lang::Rust | Lang::Cpp | Lang::C)) {
        return false;
    }
    let mut start = pos;
    while char_before(rope, start).is_some_and(|c| c.is_alphanumeric() || c == '_') {
        start -= 1;
        if pos - start > 2 {
            return false;
        }
    }
    start < pos
        && rope
            .slice(start..pos)
            .chars()
            .all(|c| "fFrRbBuULc".contains(c))
}

impl Editor {
    /// One typed char, with its closing mark where that helps.
    pub fn type_char(&mut self, doc: &mut Document, c: char) {
        let rope = doc.text();
        let lang = doc.lang;
        let before = self.selection.clone();
        let typed: Vec<Typed> = before
            .ranges()
            .iter()
            .map(|r| typed(rope, *r, c, lang))
            .collect();
        if !self.auto_close || typed.iter().all(|t| matches!(t, Typed::Plain)) {
            let mut buf = [0u8; 4];
            return self.insert_text(doc, c.encode_utf8(&mut buf));
        }
        let mut changes = Vec::new();
        let mut after = Vec::new();
        // How far earlier changes pushed the text.
        let mut pushed = 0isize;
        for (r, t) in before.ranges().iter().zip(typed) {
            let start = (r.from() as isize + pushed) as usize;
            let len = r.to() - r.from();
            let mut insert = |at: usize, text: char| {
                changes.push(Change {
                    from: at,
                    to: at,
                    text: text.to_string(),
                });
            };
            match t {
                Typed::StepOver => after.push(Range::point(start + 1)),
                Typed::Pair(close) if len == 0 => {
                    changes.push(Change {
                        from: r.head,
                        to: r.head,
                        text: format!("{c}{close}"),
                    });
                    after.push(Range::point(start + 1));
                    pushed += 2;
                }
                Typed::Pair(close) => {
                    insert(r.from(), c);
                    insert(r.to(), close);
                    // The same text stays selected, so more marks can go around it.
                    after.push(Range::new(r.anchor, r.head).shifted(pushed + 1));
                    pushed += 2;
                }
                Typed::Plain => {
                    changes.push(Change {
                        from: r.from(),
                        to: r.to(),
                        text: c.to_string(),
                    });
                    after.push(Range::point(start + 1));
                    pushed += 1 - len as isize;
                }
            }
        }
        let after = Selection::new(after, before.primary_index());
        let merge = self.typing_streak == Some(doc.version());
        if !changes.is_empty() {
            doc.apply(ChangeSet::new(changes), before, after.clone(), merge);
            self.typing_streak = Some(doc.version());
        }
        self.goal_col = None;
        self.set_selection(doc, after);
    }

    /// Enter between brackets (`{|}`): the closing one goes on its own line and the
    /// cursor on an indented line between them. False when a cursor is elsewhere.
    pub(crate) fn open_block(&mut self, doc: &mut Document) -> bool {
        let rope = doc.text();
        let ready = |r: &Range| {
            r.is_empty()
                && matches!(char_before(rope, r.head), Some('{' | '[' | '('))
                && inside_pair(rope, r.head, doc.lang)
        };
        if !self.auto_close || !self.selection.ranges().iter().all(ready) {
            return false;
        }
        let le = doc.line_ending.as_str();
        let unit = doc.indent.unit();
        let before = self.selection.clone();
        let mut changes = Vec::new();
        let mut after = Vec::new();
        let mut pushed = 0;
        for r in before.ranges() {
            let line = rope.line(rope.char_to_line(r.head));
            let indent: String = line
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            let inner = format!("{le}{indent}{unit}");
            let text = format!("{inner}{le}{indent}");
            after.push(Range::point(r.head + pushed + inner.chars().count()));
            pushed += text.chars().count();
            changes.push(Change {
                from: r.head,
                to: r.head,
                text,
            });
        }
        let after = Selection::new(after, before.primary_index());
        doc.apply(ChangeSet::new(changes), before, after.clone(), false);
        self.typing_streak = None;
        self.goal_col = None;
        self.set_selection(doc, after);
        true
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::document::DocId;

    /// Types `keys` into `text` (`|` marks the cursor) and shows the result the same way.
    fn run(name: &str, text: &str, keys: &str) -> String {
        let at = text.find('|').unwrap();
        let src = text.replacen('|', "", 1);
        let mut d = Document::from_bytes(DocId(1), Some(name.into()), src.as_bytes()).unwrap();
        // A text of one line has the system's line ending.
        d.line_ending = crate::text::LineEnding::Lf;
        let mut ed = Editor::new(false);
        ed.selection = Selection::point(at);
        for c in keys.chars() {
            match c {
                '\n' => ed.newline(&mut d),
                '\x08' => ed.delete_backward(&mut d),
                c => ed.type_char(&mut d, c),
            }
        }
        let mut out = d.text().to_string();
        out.insert(ed.primary().head, '|');
        out
    }

    #[test]
    fn marks_close_themselves_and_are_typed_over() {
        for (name, text, keys, want) in [
            ("a.rs", "|", "f(", "f(|)"),
            ("a.rs", "|", "f(x)", "f(x)|"),
            ("a.rs", "|", "[\"a\"]", "[\"a\"]|"),
            // Nothing is added in front of a word.
            ("a.rs", "|x", "(", "(|x"),
            ("a.rs", "|", "(\x08", "|"),
            ("a.rs", "(|x)", "\x08", "|x)"),
            // Lifetimes, apostrophes, triple quotes and string prefixes.
            ("a.rs", "|", "&'a", "&'a|"),
            ("a.md", "|", "don't", "don't|"),
            ("a.js", "|", "'a'", "'a'|"),
            ("a.py", "|", "\"\"\"", "\"\"\"|"),
            ("a.py", "|", "f\"", "f\"|\""),
            ("a.py", "abc|", "\"", "abc\"|"),
            ("a.md", "|", "```", "```|"),
        ] {
            assert_eq!(run(name, text, keys), want, "{name} {text} + {keys:?}");
        }
    }

    #[test]
    fn enter_between_brackets_opens_a_block() {
        assert_eq!(
            run("a.rs", "    fn a() |", "{\nx"),
            "    fn a() {\n        x|\n    }"
        );
        assert_eq!(run("a.rs", "{|", "\n"), "{\n    |");
    }

    #[test]
    fn a_selection_is_wrapped_and_one_undo_reverts_a_word() {
        let mut d = Document::from_bytes(DocId(1), Some("a.rs".into()), b"ab cd").unwrap();
        let mut ed = Editor::new(false);
        ed.selection = Selection::new(vec![Range::new(0, 2), Range::new(5, 3)], 0);
        ed.type_char(&mut d, '(');
        ed.type_char(&mut d, '"');
        assert_eq!(d.text().to_string(), "(\"ab\") (\"cd\")");
        assert_eq!(ed.selection.ranges(), [Range::new(2, 4), Range::new(11, 9)]);
        while ed.undo(&mut d) {}
        assert_eq!(d.text().to_string(), "ab cd");

        ed.selection = Selection::point(5);
        for c in "(x)".chars() {
            ed.type_char(&mut d, c);
        }
        ed.undo(&mut d);
        assert_eq!(d.text().to_string(), "ab cd");

        ed.auto_close = false;
        ed.type_char(&mut d, '(');
        assert_eq!(d.text().to_string(), "ab cd(");
    }

    #[test]
    fn several_cursors_pair_together() {
        let mut d = Document::from_bytes(DocId(1), Some("a.rs".into()), b"a\nb\n").unwrap();
        let mut ed = Editor::new(false);
        ed.selection = Selection::new(vec![Range::point(1), Range::point(3)], 0);
        for c in "(1)".chars() {
            ed.type_char(&mut d, c);
        }
        assert_eq!(d.text().to_string(), "a(1)\nb(1)\n");
        assert_eq!(ed.selection.ranges(), [Range::point(4), Range::point(9)]);
    }
}
