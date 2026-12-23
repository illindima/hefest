//! Whole-line editing: move and duplicate lines, and toggle comments.

use ropey::Rope;

use crate::change::{Change, ChangeSet};
use crate::document::Document;
use crate::editor::Editor;
use crate::graphemes::line_len_without_break;
use crate::selection::{Range, Selection};
use crate::syntax::Lang;

/// How a language marks a comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comment {
    /// To the end of the line.
    Line(&'static str),
    /// Between an opening and a closing mark.
    Block(&'static str, &'static str),
}

const HTML: Comment = Comment::Block("<!--", "-->");
const CSS: Comment = Comment::Block("/*", "*/");

impl Lang {
    fn comment(self) -> Comment {
        match self {
            Lang::Rust
            | Lang::JavaScript
            | Lang::TypeScript
            | Lang::Tsx
            | Lang::Go
            | Lang::Json
            | Lang::C
            | Lang::Cpp
            | Lang::CSharp
            | Lang::Java
            | Lang::Kotlin
            | Lang::Swift
            | Lang::Scala
            | Lang::Php
            | Lang::Zig
            | Lang::Dart
            | Lang::Proto => Comment::Line("//"),
            Lang::Python
            | Lang::Toml
            | Lang::Yaml
            | Lang::Ruby
            | Lang::Bash
            | Lang::PowerShell
            | Lang::Elixir
            | Lang::R
            | Lang::Julia
            | Lang::Nix
            | Lang::Hcl
            | Lang::Make => Comment::Line("#"),
            Lang::Lua | Lang::Sql | Lang::Haskell => Comment::Line("--"),
            Lang::Erlang => Comment::Line("%"),
            Lang::Css => CSS,
            Lang::Markdown | Lang::Html | Lang::Xml | Lang::Vue => HTML,
        }
    }
}

/// The comment marks for `line` of the document; `None` when the file type is unknown.
fn comment_at(doc: &Document, line: usize) -> Option<Comment> {
    match doc.lang {
        Some(Lang::Vue) => Some(vue_section(doc.text(), line)),
        Some(lang) => Some(lang.comment()),
        None => {
            let path = doc.path.as_ref()?;
            let name = path.file_name()?.to_str()?;
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            let hash = matches!(name, "Dockerfile" | "Containerfile" | "CODEOWNERS")
                || name.starts_with(".env")
                || (name.starts_with('.') && name.ends_with("ignore"))
                || matches!(ext, "conf" | "cfg" | "ini" | "properties" | "env");
            hash.then_some(Comment::Line("#"))
        }
    }
}

/// A Vue file mixes three languages: the last top-level tag above `line` decides.
fn vue_section(rope: &Rope, line: usize) -> Comment {
    for l in (0..line).rev() {
        let head: String = rope.line(l).chars().take(10).collect();
        if head.starts_with("<script") {
            return Comment::Line("//");
        } else if head.starts_with("<style") {
            return CSS;
        } else if head.starts_with("<template") || head.starts_with("</") {
            return HTML;
        }
    }
    HTML
}

/// The last line that has content: the empty one after a final line break is not a line
/// to move.
fn last_line(rope: &Rope) -> usize {
    let last = rope.len_lines().saturating_sub(1);
    if last > 0 && rope.line(last).len_chars() == 0 {
        last - 1
    } else {
        last
    }
}

impl Editor {
    /// Whether `r` stops at the very start of its last line, which it then leaves out.
    fn stops_before(&self, rope: &Rope, r: &Range) -> bool {
        // In vim's visual modes the char under the cursor is selected too.
        let inclusive = self.vim.as_ref().is_some_and(|v| v.is_visual());
        let last = rope.char_to_line(r.to());
        !inclusive && last > rope.char_to_line(r.from()) && r.to() == rope.line_to_char(last)
    }

    /// The lines the selection touches, as sorted blocks of adjacent lines (inclusive).
    pub(crate) fn line_blocks(&self, rope: &Rope) -> Vec<(usize, usize)> {
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        for r in self.selection.ranges() {
            let first = rope.char_to_line(r.from());
            let mut last = rope.char_to_line(r.to());
            if self.stops_before(rope, r) {
                last -= 1;
            }
            match blocks.last_mut() {
                Some(b) if first <= b.1 + 1 => b.1 = b.1.max(last),
                _ => blocks.push((first, last)),
            }
        }
        blocks
    }

    /// Swaps the selected lines with the line above (`up`) or below; the selection moves
    /// along. False when they are already at the edge.
    pub fn move_lines(&mut self, doc: &mut Document, up: bool) -> bool {
        let rope = doc.text();
        let end = last_line(rope);
        // The blocks with room to move.
        let blocks: Vec<(usize, usize)> = self
            .line_blocks(rope)
            .into_iter()
            .filter(|(a, _)| *a <= end)
            .map(|(a, b)| (a, b.min(end)))
            .filter(|(a, b)| if up { *a > 0 } else { *b < end })
            .collect();
        if blocks.is_empty() {
            return false;
        }
        let changes = blocks
            .iter()
            .map(|&(a, b)| {
                let (from, to) = if up { (a - 1, b) } else { (a, b + 1) };
                // Line breaks stay where they are and only the content moves, so a file
                // without a final line break stays that way.
                let split = |l: usize| {
                    let line = rope.line(l);
                    let n = line_len_without_break(line);
                    (line.slice(..n).to_string(), line.slice(n..).to_string())
                };
                let (mut content, breaks): (Vec<String>, Vec<String>) =
                    (from..=to).map(split).unzip();
                if up {
                    content.rotate_left(1);
                } else {
                    content.rotate_right(1);
                }
                let text = content
                    .into_iter()
                    .zip(breaks)
                    .map(|(c, b)| c + &b)
                    .collect();
                Change {
                    from: rope.line_to_char(from),
                    to: rope.line_to_char(to) + rope.line(to).len_chars(),
                    text,
                }
            })
            .collect();
        let cs = ChangeSet::new(changes);
        let before = self.selection.clone();
        let mut moved = rope.clone();
        cs.apply(&mut moved);
        let after = before.transform(|r| {
            let first = rope.char_to_line(r.from());
            if !blocks.iter().any(|(a, b)| (*a..=*b).contains(&first)) {
                return r;
            }
            let shift = |pos: usize| {
                let line = rope.char_to_line(pos);
                let col = pos - rope.line_to_char(line);
                let line = if up { line.saturating_sub(1) } else { line + 1 };
                if line >= moved.len_lines() {
                    return moved.len_chars();
                }
                (moved.line_to_char(line) + col).min(moved.len_chars())
            };
            Range::new(shift(r.anchor), shift(r.head))
        });
        self.apply_lines(doc, cs, before, after);
        true
    }

    /// Copies the selected lines below themselves; the selection ends up in the copy.
    pub fn duplicate_lines(&mut self, doc: &mut Document) {
        let rope = doc.text();
        let le = doc.line_ending.as_str();
        let changes = self
            .line_blocks(rope)
            .into_iter()
            .map(|(a, b)| {
                let from = rope.line_to_char(a);
                let last = rope.line(b);
                let mut text = rope
                    .slice(from..rope.line_to_char(b) + last.len_chars())
                    .to_string();
                if line_len_without_break(last) == last.len_chars() {
                    text.push_str(le);
                }
                Change {
                    from,
                    to: from,
                    text,
                }
            })
            .collect();
        let cs = ChangeSet::new(changes);
        let before = self.selection.clone();
        // The copy goes in above, which pushes the selection down onto the original text.
        let after =
            before.transform(|r| Range::new(cs.map_pos(r.anchor, true), cs.map_pos(r.head, true)));
        self.apply_lines(doc, cs, before, after);
    }

    /// Comments the selected lines out, or back in when all of them are comments. False
    /// when this kind of file has no known comment marks.
    pub fn toggle_comment(&mut self, doc: &mut Document) -> bool {
        let rope = doc.text();
        let lines: Vec<usize> = self
            .line_blocks(rope)
            .into_iter()
            .flat_map(|(a, b)| a..=b)
            .collect();
        let Some(comment) = lines.first().and_then(|l| comment_at(doc, *l)) else {
            return false;
        };
        let (open, close) = match comment {
            Comment::Line(open) => (open, ""),
            Comment::Block(open, close) => (open, close),
        };
        // (start, indentation, content) of each line; blank lines are left alone unless
        // there is nothing else.
        let all: Vec<(usize, usize, String)> = lines
            .into_iter()
            .map(|l| {
                let line = rope.line(l);
                let text = line.slice(..line_len_without_break(line)).to_string();
                let indent = text.chars().take_while(|c| c.is_whitespace()).count();
                let content = text.trim().to_string();
                (rope.line_to_char(l), indent, content)
            })
            .collect();
        let filled: Vec<_> = all.iter().filter(|(_, _, t)| !t.is_empty()).collect();
        let targets = if filled.is_empty() {
            all.iter().collect()
        } else {
            filled
        };
        let commented = |t: &str| {
            t.len() >= open.len() + close.len() && t.starts_with(open) && t.ends_with(close)
        };
        let mut changes = Vec::new();
        if targets.iter().all(|(_, _, t)| commented(t)) {
            for (start, indent, text) in targets {
                let from = start + indent;
                let inner = &text[open.len()..text.len() - close.len()];
                let lead = usize::from(inner.starts_with(' '));
                changes.push(Change {
                    from,
                    to: from + open.len() + lead,
                    text: String::new(),
                });
                if !close.is_empty() {
                    let trail = usize::from(inner.len() > lead && inner.ends_with(' '));
                    let end = from + text.chars().count();
                    changes.push(Change {
                        from: end - close.len() - trail,
                        to: end,
                        text: String::new(),
                    });
                }
            }
        } else {
            // Line up the marks at the smallest indentation.
            let col = targets.iter().map(|(_, i, _)| *i).min().unwrap_or(0);
            for (start, indent, text) in targets {
                let at = start + col;
                changes.push(Change {
                    from: at,
                    to: at,
                    text: format!("{open} "),
                });
                if !close.is_empty() {
                    let end = start + indent + text.chars().count();
                    // On a blank line both marks go in one place: keep them in order.
                    match changes.last_mut() {
                        Some(c) if c.from == end => c.text.push_str(&format!(" {close}")),
                        _ => changes.push(Change {
                            from: end,
                            to: end,
                            text: format!(" {close}"),
                        }),
                    }
                }
            }
        }
        let cs = ChangeSet::new(changes);
        let before = self.selection.clone();
        let after = before.map(&cs);
        self.apply_lines(doc, cs, before, after);
        true
    }

    fn apply_lines(
        &mut self,
        doc: &mut Document,
        cs: ChangeSet,
        before: Selection,
        after: Selection,
    ) {
        doc.apply(cs, before, after.clone(), false);
        self.typing_streak = None;
        self.goal_col = None;
        self.set_selection(doc, after);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::document::DocId;

    fn open(name: &str, text: &str) -> (Editor, Document) {
        let doc = Document::from_bytes(DocId(1), Some(name.into()), text.as_bytes()).unwrap();
        (Editor::new(false), doc)
    }

    fn select(ed: &mut Editor, anchor: usize, head: usize) {
        ed.selection = Selection::single(Range::new(anchor, head));
    }

    #[test]
    fn lines_move_with_the_selection_and_stop_at_the_edges() {
        let (mut ed, mut d) = open("a.txt", "one\ntwo\nthree");
        select(&mut ed, 1, 1);
        assert!(!ed.move_lines(&mut d, true));
        assert!(ed.move_lines(&mut d, false));
        assert_eq!(d.text().to_string(), "two\none\nthree");
        assert_eq!(ed.primary(), Range::point(5));
        assert!(ed.move_lines(&mut d, false));
        assert_eq!(
            d.text().to_string(),
            "two\nthree\none",
            "no final line break is added"
        );
        assert!(!ed.move_lines(&mut d, false));
        ed.undo(&mut d);
        assert_eq!(d.text().to_string(), "two\none\nthree");
    }

    #[test]
    fn a_block_moves_as_one_and_never_past_the_final_break() {
        let (mut ed, mut d) = open("a.txt", "a\r\nb\r\nc\r\nd\r\n");
        // "b" and "c", ending at the start of "d", which is not part of it.
        select(&mut ed, 3, 9);
        assert!(ed.move_lines(&mut d, false));
        assert_eq!(d.text().to_string(), "a\r\nd\r\nb\r\nc\r\n");
        assert_eq!((ed.primary().from(), ed.primary().to()), (6, 12));
        assert!(!ed.move_lines(&mut d, false));
        assert!(ed.move_lines(&mut d, true) && ed.move_lines(&mut d, true));
        assert_eq!(d.text().to_string(), "b\r\nc\r\na\r\nd\r\n");
        ed.select_all(&d);
        assert!(!ed.move_lines(&mut d, true));
        assert!(!ed.move_lines(&mut d, false));
    }

    #[test]
    fn several_cursors_move_and_duplicate_their_lines() {
        let (mut ed, mut d) = open("a.txt", "a\nb\nc\nd\n");
        ed.selection = Selection::new(vec![Range::point(2), Range::point(6)], 0);
        assert!(ed.move_lines(&mut d, true));
        assert_eq!(d.text().to_string(), "b\na\nd\nc\n");
        ed.duplicate_lines(&mut d);
        assert_eq!(d.text().to_string(), "b\nb\na\nd\nd\nc\n");
        assert_eq!(ed.selection.ranges(), [Range::point(2), Range::point(8)]);
    }

    #[test]
    fn duplicating_the_last_line_adds_a_break() {
        let (mut ed, mut d) = open("a.txt", "a\nbc");
        select(&mut ed, 3, 3);
        ed.duplicate_lines(&mut d);
        assert_eq!(d.text().to_string(), "a\nbc\nbc");
        assert_eq!(ed.primary(), Range::point(6));
    }

    #[test]
    fn comments_toggle_at_the_smallest_indentation() {
        let src = "fn a() {\n    if é {\n\n        b();\n    }\n}\n";
        let (mut ed, mut d) = open("a.rs", src);
        select(&mut ed, 10, 38);
        assert!(ed.toggle_comment(&mut d));
        assert_eq!(
            d.text().to_string(),
            "fn a() {\n    // if é {\n\n    //     b();\n    // }\n}\n"
        );
        assert!(ed.toggle_comment(&mut d));
        assert_eq!(d.text().to_string(), src);
        // One plain line among comments: all get commented, as in other editors.
        let (mut ed, mut d) = open("a.py", "# a\nb\n");
        ed.select_all(&d);
        ed.toggle_comment(&mut d);
        assert_eq!(d.text().to_string(), "# # a\n# b\n");
    }

    #[test]
    fn block_comments_and_unknown_files() {
        for (name, src, want) in [
            ("a.css", "  a: é;\n", "  /* a: é; */\n"),
            ("a.html", "<p>\n", "<!-- <p> -->\n"),
            ("a.html", "\n", "<!--  -->\n"),
            ("Dockerfile", "RUN x\n", "# RUN x\n"),
        ] {
            let (mut ed, mut d) = open(name, src);
            assert!(ed.toggle_comment(&mut d), "{name}");
            assert_eq!(d.text().to_string(), want, "{name}");
            assert!(ed.toggle_comment(&mut d), "{name}");
            assert_eq!(d.text().to_string(), src, "{name}");
        }
        let (mut ed, mut d) = open("notes.txt", "x\n");
        assert!(!ed.toggle_comment(&mut d));
        let (mut ed, mut d) = open(
            "a.vue",
            "<template>\n<p>\n</template>\n<script>\nx\n</script>\n",
        );
        for (line, want) in [(1, "<!-- <p> -->"), (4, "// x")] {
            let at = d.text().line_to_char(line);
            select(&mut ed, at, at);
            ed.toggle_comment(&mut d);
            assert_eq!(d.text().line(line).to_string().trim_end(), want);
        }
    }
}
