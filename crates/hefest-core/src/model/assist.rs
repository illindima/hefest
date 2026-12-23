//! What a language server offers while you type (suggestions), and what it says about a name
//! (documentation, written in Markdown).

/// What a suggestion is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SuggestionKind {
    Function,
    Variable,
    Property,
    Type,
    Module,
    Keyword,
    Constant,
    Snippet,
    File,
    #[default]
    Other,
}

impl SuggestionKind {
    /// From an LSP `CompletionItemKind`.
    pub fn from_lsp(n: Option<u64>) -> Self {
        match n {
            Some(2..=4) => Self::Function,
            Some(6 | 18) => Self::Variable,
            Some(5 | 10 | 23) => Self::Property,
            Some(7 | 8 | 13 | 22 | 25) => Self::Type,
            Some(9) => Self::Module,
            Some(14) => Self::Keyword,
            Some(12 | 20 | 21) => Self::Constant,
            Some(15) => Self::Snippet,
            Some(17 | 19) => Self::File,
            _ => Self::Other,
        }
    }

    /// One letter for it.
    pub fn letter(self) -> &'static str {
        match self {
            Self::Function => "f",
            Self::Variable => "v",
            Self::Property => "p",
            Self::Type => "T",
            Self::Module => "m",
            Self::Keyword => "k",
            Self::Constant => "c",
            Self::Snippet => "s",
            Self::File => "/",
            Self::Other => " ",
        }
    }
}

/// A replacement in the document: 0-based lines and char columns, `end` exclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub text: String,
}

/// Something that could be typed here.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Suggestion {
    /// What its server knows it by (the app's number for it).
    pub id: usize,
    pub label: String,
    /// Its type or signature, when that came along.
    pub detail: String,
    pub kind: SuggestionKind,
    /// What typed letters are compared with.
    pub filter: String,
    /// Its place among those that fit equally well.
    pub sort: String,
    pub insert: String,
    /// The char column where the text it replaces begins (none: the word being typed), and
    /// how many chars after the cursor it replaces.
    pub from: Option<usize>,
    pub past: usize,
    pub deprecated: bool,
    /// The server's guess at what is wanted.
    pub likely: bool,
    pub more: More,
}

/// What a server may say about a suggestion only when asked for that one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct More {
    /// It was asked, or there is nothing to ask.
    pub known: bool,
    pub docs: Vec<Part>,
    /// Changes elsewhere that go with it, such as an import.
    pub edits: Vec<Edit>,
    /// Instead of the text itself (`override` in C#): it ends at the cursor. With where the
    /// cursor goes, in UTF-16 units of the whole text.
    pub instead: Option<(Edit, Option<usize>)>,
}

/// A piece of documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Code, and the language it is in (may be empty).
    Code {
        lang: String,
        text: String,
    },
    Text(String),
}

impl Part {
    pub fn code(lang: &str, text: &str) -> Option<Self> {
        let text = text.trim_matches(['\n', '\r']).trim_end();
        (!text.is_empty()).then(|| Part::Code {
            lang: lang.to_string(),
            text: text.to_string(),
        })
    }
}

/// Splits Markdown into code and plain text: signs that only style are left out, each
/// paragraph is one line.
pub fn markdown(source: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut text: Vec<String> = Vec::new();
    // Whether the next line goes on with the paragraph.
    let mut goes_on = false;
    let mut lines = source.lines();
    let end = |text: &mut Vec<String>, out: &mut Vec<Part>| {
        while text.last().is_some_and(String::is_empty) {
            text.pop();
        }
        if !text.is_empty() {
            out.push(Part::Text(std::mem::take(text).join("\n")));
        }
    };
    while let Some(line) = lines.next() {
        let bare = line.trim();
        let fence = ["```", "~~~"].into_iter().find(|f| bare.starts_with(f));
        if let Some(fence) = fence {
            end(&mut text, &mut out);
            goes_on = false;
            let lang = bare.trim_start_matches(['`', '~']).trim();
            let lang = lang.split([' ', ',', '{']).next().unwrap_or_default();
            let code: Vec<&str> = lines
                .by_ref()
                .take_while(|l| !l.trim_start().starts_with(fence))
                .collect();
            out.extend(Part::code(lang, &code.join("\n")));
            continue;
        }
        let rule = bare.len() >= 3
            && ["-", "*", "_"]
                .iter()
                .any(|r| bare.replace(r, "").is_empty());
        if bare.is_empty() || rule {
            // One empty line between paragraphs, none at the start.
            if text.last().is_some_and(|l| !l.is_empty()) {
                text.push(String::new());
            }
            goes_on = false;
            continue;
        }
        let head = bare.starts_with('#') && bare.trim_start_matches('#').starts_with(' ');
        let item = ["- ", "* ", "+ "].iter().find_map(|m| bare.strip_prefix(m));
        let clean = match item {
            Some(item) => format!("• {}", inline(item)),
            None if head => inline(bare.trim_start_matches('#').trim()),
            None => inline(bare),
        };
        let clean = clean.trim_end();
        match text.last_mut() {
            Some(last) if goes_on && item.is_none() && !head => {
                last.push(' ');
                last.push_str(clean);
            }
            // `&nbsp;` alone makes an empty line.
            _ if clean.trim().is_empty() => {}
            _ => text.push(clean.to_string()),
        }
        goes_on = !head && !line.ends_with("  ") && !line.ends_with('\\');
    }
    end(&mut text, &mut out);
    out
}

/// A line without the signs for bold, code and links.
fn inline(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let word = |i: Option<usize>| {
        i.and_then(|i| chars.get(i))
            .is_some_and(|c| c.is_alphanumeric())
    };
    while i < chars.len() {
        match chars[i] {
            '\\' if chars.get(i + 1).is_some_and(char::is_ascii_punctuation) => {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            '\\' if i + 1 == chars.len() => {}
            '`' => {
                let ticks = chars[i..].iter().take_while(|c| **c == '`').count();
                let from = i + ticks;
                let close = (from..chars.len())
                    .find(|&j| chars[j..].iter().take_while(|c| **c == '`').count() == ticks);
                if let Some(close) = close {
                    out.extend(&chars[from..close]);
                    i = close + ticks;
                    continue;
                }
                out.push('`');
            }
            // Emphasis touches a word on one side only; `a * b` and `snake_case` are text.
            c @ ('*' | '_') => {
                let run = chars[i..].iter().take_while(|x| **x == c).count();
                let (before, after) = (i.checked_sub(1), Some(i + run));
                let space = |i: Option<usize>| {
                    i.and_then(|i| chars.get(i))
                        .is_none_or(|c| c.is_whitespace())
                };
                let text =
                    (space(before) && space(after)) || (c == '_' && word(before) && word(after));
                if text {
                    out.extend(std::iter::repeat_n(c, run));
                }
                i += run;
                continue;
            }
            '!' if chars.get(i + 1) == Some(&'[') => {}
            '[' => {
                // `[text](address)`: the text.
                let close = (i + 1..chars.len()).find(|&j| chars[j] == ']' && chars[j - 1] != '\\');
                if let Some(close) = close
                    && chars.get(close + 1) == Some(&'(')
                    && let Some(end) = (close + 2..chars.len()).find(|&j| chars[j] == ')')
                {
                    out.push_str(&inline(&chars[i + 1..close].iter().collect::<String>()));
                    i = end + 1;
                    continue;
                }
                out.push('[');
            }
            '&' => {
                let names = [
                    ("&nbsp;", " "),
                    ("&lt;", "<"),
                    ("&gt;", ">"),
                    ("&amp;", "&"),
                    ("&quot;", "\""),
                    ("&#39;", "'"),
                ];
                let rest: String = chars[i..].iter().take(6).collect();
                if let Some((name, sign)) = names.iter().find(|(n, _)| rest.starts_with(n)) {
                    out.push_str(sign);
                    i += name.len();
                    continue;
                }
                out.push('&');
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documentation_becomes_code_and_plain_lines() {
        // As the C# server writes it.
        let text = "```csharp\nvoid Console.WriteLine(string? value) (+ 19 overloads)\n```\n  \nWrites \
                    the value\\.  \n  \nExceptions:  \n&nbsp;&nbsp;IOException  \n";
        let parts = markdown(text);
        assert_eq!(
            parts,
            [
                Part::Code {
                    lang: "csharp".into(),
                    text: "void Console.WriteLine(string? value) (+ 19 overloads)".into()
                },
                Part::Text("Writes the value.\n\nExceptions:\n  IOException".into()),
            ]
        );
        // As TypeScript's does.
        let text = "Calls **it**\nonce.\n\n---\n*@param* `a_b` — see [the *docs*](x/y).\n- one\n- two\n# Head\nsnake_case, 2 * 3";
        assert_eq!(
            markdown(text),
            [Part::Text(
                "Calls it once.\n\n@param a_b — see the docs.\n• one\n• two\nHead\nsnake_case, 2 * 3".into()
            )]
        );
        assert_eq!(markdown(" \n```\n\n```\n"), []);
        // Nothing is lost when a sign has no partner.
        assert_eq!(inline("a `b [c] & d"), "a `b [c] & d");
    }
}
