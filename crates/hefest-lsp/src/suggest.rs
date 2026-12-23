//! What servers answer about completion and hover, read into the shared model.

use hefest_core::model::assist::{Edit, More, Part, Suggestion, SuggestionKind, markdown};
use serde_json::Value;

use crate::client::{RawEdit, parse_edit};
use crate::position::{Encoding, Pos, char_col};

/// A suggestion as the server sent it, positions in the server's encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSuggestion {
    /// What the server wants back to say more about it.
    pub item: Value,
    edit: Option<RawEdit>,
}

/// The text of a line, by its number.
pub type LineText<'a> = &'a dyn Fn(usize) -> String;

/// The list in an answer, and whether typing on needs a new one.
pub(crate) fn parse_list(result: &Value) -> (bool, Vec<RawSuggestion>) {
    let items = result.as_array().or_else(|| result["items"].as_array());
    let items = items.into_iter().flatten();
    let known = items.filter(|i| i["label"].is_string());
    let all = known.map(|i| RawSuggestion {
        edit: parse_edit(&i["textEdit"]),
        item: i.clone(),
    });
    (result["isIncomplete"] == true, all.collect())
}

fn edits(list: &Value, enc: Encoding, line: LineText) -> Vec<Edit> {
    let list = list.as_array().into_iter().flatten().filter_map(parse_edit);
    list.map(|e| to_chars(e, enc, line)).collect()
}

fn to_chars(e: RawEdit, enc: Encoding, line: LineText) -> Edit {
    let at = |p: Pos| {
        (
            p.line as usize,
            char_col(&line(p.line as usize), p.character, enc),
        )
    };
    Edit {
        start: at(e.start),
        end: at(e.end),
        text: e.text,
    }
}

impl RawSuggestion {
    /// For the model: asked for at char `col` of a line with the text `line`, from a server
    /// that `tells` more about one when asked.
    pub fn suggestion(
        &self,
        id: usize,
        enc: Encoding,
        (line, col): (&str, usize),
        tells: bool,
        lines: LineText,
    ) -> Suggestion {
        let i = &self.item;
        let text = |name: &str| i[name].as_str().map(str::to_string);
        let label = text("label").unwrap_or_default();
        // Hefest asks for no snippets; one that comes anyway has signs nobody wants typed.
        let snippet = i["insertTextFormat"] == 2;
        let edit = self.edit.as_ref();
        let insert = edit
            .map(|e| e.text.clone())
            .or_else(|| text("insertText"))
            .filter(|_| !snippet)
            .unwrap_or_else(|| label.clone());
        let columns = edit.map(|e| {
            (
                char_col(line, e.start.character, enc),
                char_col(line, e.end.character, enc),
            )
        });
        let more = &i["labelDetails"];
        let beside = [&more["detail"], &more["description"]].map(|v| v.as_str().unwrap_or(""));
        let beside = beside.join(" ").trim().to_string();
        let mut out = Suggestion {
            id,
            detail: text("detail").unwrap_or(beside),
            kind: SuggestionKind::from_lsp(i["kind"].as_u64()),
            filter: text("filterText").unwrap_or_else(|| label.clone()),
            sort: text("sortText").unwrap_or_else(|| label.clone()),
            insert,
            from: columns.map(|c| c.0.min(col)),
            past: columns.map_or(0, |c| c.1.saturating_sub(col)),
            deprecated: i["deprecated"] == true
                || i["tags"].as_array().is_some_and(|t| t.contains(&1.into())),
            likely: i["preselect"] == true,
            more: More::default(),
            label,
        };
        if !tells {
            out.more = more_of(i, enc, "", lines);
        }
        out
    }
}

/// What the server says about one suggestion, in a file of the language `lang`.
pub fn more_of(item: &Value, enc: Encoding, lang: &str, lines: LineText) -> More {
    let mut docs = Vec::new();
    docs.extend(Part::code(lang, item["detail"].as_str().unwrap_or("")));
    let said = parts(&item["documentation"]);
    // Some repeat the signature on top of the documentation.
    if said.first().is_some_and(|p| matches!(p, Part::Code { .. })) {
        docs.clear();
    }
    docs.extend(said);
    // C#'s server names a placeholder first, and sends the real change with this command.
    let command = &item["command"];
    let complex = command["command"] == "roslyn.client.completionComplexEdit";
    let args = &command["arguments"];
    let instead = parse_edit(&args[1]).filter(|_| complex);
    More {
        known: true,
        docs,
        edits: edits(&item["additionalTextEdits"], enc, lines),
        instead: instead.map(|e| {
            let cursor = args[3].as_u64().and_then(|n| usize::try_from(n).ok());
            (to_chars(e, enc, lines), cursor)
        }),
    }
}

/// Documentation in any of the forms servers use: a string, `{language, value}`,
/// `{kind, value}`, or a list of those.
pub(crate) fn parts(said: &Value) -> Vec<Part> {
    match said {
        Value::String(text) => markdown(text),
        Value::Array(all) => all.iter().flat_map(parts).collect(),
        Value::Object(_) => {
            let text = said["value"].as_str().unwrap_or_default();
            if let Some(lang) = said["language"].as_str() {
                return Part::code(lang, text).into_iter().collect();
            }
            if said["kind"] == "plaintext" {
                let text = text.trim();
                let text = (!text.is_empty()).then(|| Part::Text(text.to_string()));
                return text.into_iter().collect();
            }
            markdown(text)
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn range(line: u32, from: u32, to: u32) -> Value {
        json!({"start": {"line": line, "character": from}, "end": {"line": line, "character": to}})
    }

    #[test]
    fn suggestions_say_what_they_replace() {
        let answer = json!({"isIncomplete": true, "items": [
            {"label": "naïve", "kind": 3, "textEdit": {"range": range(0, 3, 6), "newText": "naïve()"}},
            {"label": "map", "kind": 2, "insertText": "map(${1:f})", "insertTextFormat": 2,
             "labelDetails": {"detail": "(f)", "description": "Vec"}, "tags": [1]},
            {"nothing": 1}
        ]});
        let (incomplete, raw) = parse_list(&answer);
        assert!(incomplete);
        assert_eq!(raw.len(), 2, "one without a label is no suggestion");
        // The cursor is after `é.n`: in UTF-8 the range begins at byte 3, char 2.
        let line = "é.nab";
        let none = |_: usize| String::new();
        let s = raw[0].suggestion(7, Encoding::Utf8, (line, 3), false, &none);
        assert_eq!((s.id, s.from, s.past), (7, Some(2), 2));
        assert_eq!(
            (s.insert.as_str(), s.kind),
            ("naïve()", SuggestionKind::Function)
        );
        assert!(s.more.known, "there is nothing to ask this server");
        let s = raw[1].suggestion(8, Encoding::Utf8, (line, 3), true, &none);
        assert_eq!((s.insert.as_str(), s.detail.as_str()), ("map", "(f) Vec"));
        assert!(s.deprecated && !s.more.known && s.from.is_none());
        assert_eq!(parse_list(&Value::Null), (false, vec![]));
    }

    #[test]
    fn more_has_docs_imports_and_the_real_change() {
        let item = json!({
            "detail": "string ToString()",
            "documentation": {"kind": "markdown", "value": "A *text*."},
            "additionalTextEdits": [{"range": range(0, 0, 0), "newText": "using System;\n"}],
            "command": {"command": "roslyn.client.completionComplexEdit", "arguments": [
                {"uri": "file:///a.cs"},
                {"range": range(2, 4, 16), "newText": "public override string ToString()"}, false, 190
            ]}
        });
        let more = more_of(&item, Encoding::Utf16, "csharp", &|_| {
            "    override ToS".into()
        });
        let code = Part::Code {
            lang: "csharp".into(),
            text: "string ToString()".into(),
        };
        assert_eq!(more.docs, [code, Part::Text("A text.".into())]);
        assert_eq!(more.edits[0].text, "using System;\n");
        let (edit, cursor) = more.instead.unwrap();
        assert_eq!((edit.start, edit.end, cursor), ((2, 4), (2, 16), Some(190)));
        // Another command is none of Hefest's business.
        let other = json!({"command": {"command": "editor.x", "arguments": [1, {"range": range(0, 0, 0), "newText": "x"}]}});
        assert_eq!(
            more_of(&other, Encoding::Utf16, "", &|_| String::new()).instead,
            None
        );
    }

    #[test]
    fn hover_comes_in_many_forms() {
        let said = json!([{"language": "typescript", "value": "const a: number"}, "", "Plain `a`"]);
        let code = Part::Code {
            lang: "typescript".into(),
            text: "const a: number".into(),
        };
        assert_eq!(parts(&said), [code, Part::Text("Plain a".into())]);
        let said = json!({"kind": "plaintext", "value": "*kept* as is\n"});
        assert_eq!(parts(&said), [Part::Text("*kept* as is".into())]);
        assert_eq!(parts(&Value::Null), []);
    }
}
