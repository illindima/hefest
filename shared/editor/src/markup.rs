//! What a place in a page is about: a component's tag, one of its inputs, a pipe, a CSS class,
//! a name in an expression, a file. And the other side: the components a script declares, the
//! members of their classes, and the rules of a style sheet.
//!
//! It reads the text, not a syntax tree: half-typed pages still have to be followed, and
//! templates also live in strings of scripts. It knows Angular, Vue, Svelte, Astro, Razor and
//! custom elements as far as names go; the language servers know the rest.

use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

/// Longer texts are not read here: this happens while the pointer moves.
const LONGEST: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Thing {
    /// `<shop-price>`.
    Tag(String),
    /// `[amount]`, `(picked)` or `shopTip` on a tag with these other attributes.
    Attribute {
        tag: String,
        name: String,
        others: Vec<String>,
    },
    /// `| money`.
    Pipe(String),
    /// `class="card"`.
    Class(String),
    /// A relative path in quotes.
    File(String),
    /// A name in an expression. `inner`: of something else, as in `price.amount`.
    Name { name: String, inner: bool },
}

/// A thing, and where its name stands, in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub thing: Thing,
    pub bytes: Range<usize>,
}

impl Spot {
    /// What it is called.
    pub fn name(&self) -> &str {
        match &self.thing {
            Thing::Tag(n) | Thing::Pipe(n) | Thing::Class(n) | Thing::File(n) => n,
            Thing::Attribute { name, .. } | Thing::Name { name, .. } => name,
        }
    }

    /// Whether it is HTML's own: a `<div>`, or a `class` or `(click)` on one. Nothing in the
    /// project defines those.
    pub fn is_native(&self) -> bool {
        let plain = |n: &str| {
            n.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        };
        match &self.thing {
            Thing::Tag(n) => plain(n),
            Thing::Attribute { tag, name, .. } => plain(tag) && plain(name),
            _ => false,
        }
    }
}

fn ext(path: &Path) -> String {
    let ext = path.extension().unwrap_or_default();
    ext.to_string_lossy().to_ascii_lowercase()
}

/// A whole file of markup, scripts and styles aside.
pub fn is_page(path: &Path) -> bool {
    let all = [
        "html", "htm", "xhtml", "cshtml", "razor", "vue", "svelte", "astro",
    ];
    all.contains(&ext(path).as_str())
}

/// Scripts may declare components, and hold templates.
pub fn is_script(path: &Path) -> bool {
    let all = ["ts", "tsx", "mts", "js", "jsx", "mjs"];
    all.contains(&ext(path).as_str())
}

pub fn is_style(path: &Path) -> bool {
    ["css", "scss", "sass", "less"].contains(&ext(path).as_str())
}

/// The thing at a byte of a file, if there is more to it than a plain name.
pub fn spot(path: &Path, text: &str, at: usize) -> Option<Spot> {
    if text.len() > LONGEST || !text.is_char_boundary(at) {
        return None;
    }
    let page = is_page(path);
    let inside = if page {
        Some(0..text.len())
    } else if is_script(path) {
        templates(text).find(|r| r.contains(&at) || r.end == at)
    } else {
        None
    };
    let found = inside.and_then(|r| in_markup(text, r, at));
    found.or_else(|| file_at(text, at))
}

/// The templates in a script: ``template: `…` `` of Angular, and ``html`…` `` of Lit.
fn templates(text: &str) -> impl Iterator<Item = Range<usize>> {
    static START: OnceLock<Option<Regex>> = OnceLock::new();
    let start = START.get_or_init(|| Regex::new(r"(?:\btemplate\s*:\s*|\bhtml)`").ok());
    let found = start.iter().flat_map(|r| r.find_iter(text));
    found.map(|m| {
        m.end()
            ..after_quote(text, m.end() - 1)
                .saturating_sub(1)
                .max(m.end())
    })
}

/// The path in quotes around a byte, if it is a relative one.
fn file_at(text: &str, at: usize) -> Option<Spot> {
    let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let quote = |c| matches!(c, '"' | '\'' | '`');
    let from = text[line..at].rfind(quote).map(|i| line + i + 1)?;
    let to = text[at..end].find(quote).map(|i| at + i)?;
    let path = &text[from..to];
    let relative = path.starts_with("./") || path.starts_with("../");
    (relative && !path.contains(char::is_whitespace)).then(|| Spot {
        thing: Thing::File(path.to_string()),
        bytes: from..to,
    })
}

/// A piece of markup that is more than text.
enum Piece {
    /// A comment, or a script or style.
    Other,
    /// Between `{{` and `}}`, or after an `@if`.
    Expression(Range<usize>),
    Tag(Tag),
}

/// Goes through markup, piece by piece: each with its end.
struct Pieces<'a> {
    text: &'a str,
    at: usize,
    end: usize,
    /// A script or style began: its text comes next.
    raw: bool,
}

impl<'a> Pieces<'a> {
    fn of(text: &'a str, inside: Range<usize>) -> Self {
        Self {
            text,
            at: inside.start,
            end: inside.end,
            raw: false,
        }
    }

    fn seek(&self, from: usize, what: &str) -> usize {
        let from = from.min(self.end);
        self.text[from..self.end]
            .find(what)
            .map_or(self.end, |i| from + i)
    }
}

impl Iterator for Pieces<'_> {
    type Item = (usize, Piece);

    fn next(&mut self) -> Option<Self::Item> {
        let (text, end) = (self.text, self.end);
        let b = text.as_bytes();
        if std::mem::take(&mut self.raw) {
            self.at = self.seek(self.at, "</");
            return Some((self.at, Piece::Other));
        }
        loop {
            // Bytes of a longer character are none of these.
            let rest = b[self.at..end].iter();
            self.at += rest.take_while(|c| !b"<{@".contains(c)).count();
            let i = self.at;
            if i >= end {
                return None;
            }
            let rest = &text[i..end];
            if rest.starts_with("<!--") {
                self.at = (self.seek(i, "-->") + 3).min(end);
                return Some((self.at, Piece::Other));
            }
            if rest.starts_with("{{") {
                let to = self.seek(i, "}}").max(i + 2);
                self.at = (to + 2).min(end);
                return Some((to + 1, Piece::Expression(i + 2..to)));
            }
            if b[i] == b'@' && b.get(i + 1).is_some_and(u8::is_ascii_alphabetic) {
                let word = ident_end(b, i + 1).min(end);
                let after = &text[word..end];
                let open = end - after.trim_start().len();
                if &text[i + 1..word] == "let" {
                    self.at = self.seek(word, ";");
                } else if text[open..end].starts_with('(') {
                    self.at = balanced(text, open).min(end);
                } else {
                    self.at = word;
                    continue;
                }
                return Some((self.at + 1, Piece::Expression(word..self.at)));
            }
            if b[i] == b'<' && opens_tag(b, i + 1) {
                let tag = Tag::read(text, i, end);
                self.at = tag.end;
                let name = &text[tag.name.clone()];
                self.raw = matches!(name, "script" | "style") && b[i + 1] != b'/' && tag.closed;
                let to = tag.end + usize::from(!tag.closed);
                return Some((to, Piece::Tag(tag)));
            }
            self.at += 1;
        }
    }
}

/// Reads markup from its start to the byte.
fn in_markup(text: &str, inside: Range<usize>, at: usize) -> Option<Spot> {
    let (_, piece) = Pieces::of(text, inside).find(|(end, _)| at < *end)?;
    match piece {
        Piece::Expression(r) if (r.start..=r.end).contains(&at) => {
            in_expression(text, r, at, false)
        }
        Piece::Tag(tag) => tag.at(text, at),
        Piece::Expression(_) | Piece::Other => None,
    }
}

/// The code in a page: between `{{` and `}}`, after `@if`, and in attributes that bind.
pub fn expressions(text: &str) -> Vec<Range<usize>> {
    if text.len() > LONGEST {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (_, piece) in Pieces::of(text, 0..text.len()) {
        match piece {
            Piece::Expression(r) => out.push(r),
            Piece::Tag(tag) => {
                for (written, value) in &tag.attributes {
                    let Some(value) = value.clone() else {
                        continue;
                    };
                    let bound = !matches!(bare(text, written.clone()).1, Kind::Plain | Kind::Local);
                    if bound || text[value.clone()].starts_with('{') {
                        out.push(value);
                        continue;
                    }
                    let mut from = value.start;
                    while let Some(i) = text[from..value.end].find("{{") {
                        let to = text[from + i..value.end].find("}}");
                        let to = to.map_or(value.end, |n| from + i + n);
                        out.push(from + i + 2..to.max(from + i + 2));
                        from = to.max(from + i + 2);
                    }
                }
            }
            Piece::Other => {}
        }
    }
    out.retain(|r| !text[r.clone()].trim().is_empty());
    out
}

/// The words that steer an Angular template: `@if`, `@for`, `@defer` and the rest.
pub fn steering(text: &str) -> Vec<Range<usize>> {
    static WORDS: OnceLock<Option<Regex>> = OnceLock::new();
    let words = WORDS.get_or_init(|| {
        Regex::new(
            r"(@(?:if|else if|else|for|empty|switch|case|default|defer|placeholder|loading|error)\b)\s*[({]|(@let)\s",
        )
        .ok()
    });
    let found = words.iter().flat_map(|w| w.captures_iter(text));
    let word = found.filter_map(|c| c.get(1).or(c.get(2)));
    word.map(|m| m.range()).collect()
}

/// What is filled in later in a file of settings: `${{ … }}` of GitHub, `{{ … }}` of Helm and
/// Ansible, `${NAME}` of Compose.
pub fn filled_in(text: &str) -> Vec<Range<usize>> {
    static PARTS: OnceLock<Option<Regex>> = OnceLock::new();
    let parts = PARTS.get_or_init(|| Regex::new(r"\$?\{\{[^\n]*?\}\}|\$\{[^{}\n]+\}").ok());
    let found = parts.iter().flat_map(|p| p.find_iter(text));
    found.map(|m| m.range()).collect()
}

fn opens_tag(b: &[u8], i: usize) -> bool {
    let name = if b.get(i) == Some(&b'/') { i + 1 } else { i };
    b.get(name).is_some_and(u8::is_ascii_alphabetic)
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

fn ident_end(b: &[u8], from: usize) -> usize {
    let more = b[from..].iter().take_while(|c| is_ident(**c));
    from + more.count()
}

/// The name around a byte, `dash`es included if wanted.
fn word_at(text: &str, inside: &Range<usize>, at: usize, dash: bool) -> Option<Range<usize>> {
    let b = text.as_bytes();
    let part = |c: u8| is_ident(c) || dash && c == b'-';
    let mut from = at.clamp(inside.start, inside.end);
    while from > inside.start && part(b[from - 1]) {
        from -= 1;
    }
    let mut to = at.clamp(inside.start, inside.end);
    while to < inside.end && part(b[to]) {
        to += 1;
    }
    (from < to).then_some(from..to)
}

/// The end of a string whose opening quote is at `from`, after the closing one.
fn after_quote(text: &str, from: usize) -> usize {
    let b = text.as_bytes();
    let quote = b[from];
    let mut i = from + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            // Only template strings go on over lines.
            b'\n' if quote != b'`' => return i,
            c if c == quote => return i + 1,
            _ => {}
        }
        i += 1;
    }
    text.len()
}

/// The end of what the bracket at `from` opens, after the closing one.
fn balanced(text: &str, from: usize) -> usize {
    let b = text.as_bytes();
    let (mut i, mut depth) = (from, 0usize);
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            b'"' | b'\'' | b'`' => {
                i = after_quote(text, i);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i += b[i..].iter().take_while(|c| **c != b'\n').count();
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = text[i..].find("*/").map_or(b.len(), |n| i + n + 2);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    text.len()
}

/// A name in an expression. `classes`: its strings and keys are CSS classes.
fn in_expression(text: &str, inside: Range<usize>, at: usize, classes: bool) -> Option<Spot> {
    let b = text.as_bytes();
    let mut quote = None;
    for c in &b[inside.start..at.max(inside.start)] {
        match quote {
            Some(q) if q == *c => quote = None,
            None if matches!(c, b'"' | b'\'' | b'`') => quote = Some(*c),
            _ => {}
        }
    }
    let bytes = word_at(text, &inside, at, quote.is_some())?;
    let name = text[bytes.clone()].to_string();
    let after = text[bytes.end..inside.end].trim_start_matches(['\'', '"', ' ']);
    if quote.is_some() || classes && after.starts_with(':') {
        return classes.then_some(Spot {
            thing: Thing::Class(name),
            bytes,
        });
    }
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let before = text[inside.start..bytes.start].trim_end();
    let thing = if before.ends_with('|') && !before.ends_with("||") {
        Thing::Pipe(name)
    } else {
        let inner = before.ends_with('.') && !before.ends_with("this.");
        Thing::Name { name, inner }
    };
    Some(Spot { thing, bytes })
}

/// A tag as it is written.
struct Tag {
    name: Range<usize>,
    /// The names as written, and the values without their quotes.
    attributes: Vec<(Range<usize>, Option<Range<usize>>)>,
    end: usize,
    /// `false` while it is still being typed.
    closed: bool,
}

impl Tag {
    fn read(text: &str, from: usize, end: usize) -> Self {
        let b = &text.as_bytes()[..end];
        let until = |from: usize, stop: &[u8]| {
            let rest = b[from.min(end)..].iter();
            from + rest
                .take_while(|c| !c.is_ascii_whitespace() && !stop.contains(c))
                .count()
        };
        let start = from + 1 + usize::from(b.get(from + 1) == Some(&b'/'));
        let name = start..until(start, b"/>");
        let mut attributes = Vec::new();
        let (mut i, mut closed) = (name.end, false);
        while i < end {
            match b[i] {
                b'>' => {
                    i += 1;
                    closed = true;
                    break;
                }
                // The next tag: this one is still being typed.
                b'<' => break,
                b'/' => i += 1,
                c if c.is_ascii_whitespace() => i += 1,
                b'{' => i = balanced(text, i).min(end),
                _ => {
                    let called = i..until(i, b"=/>").max(i + 1);
                    i = called.end;
                    let spaces = b[i..].iter().take_while(|c| c.is_ascii_whitespace());
                    let sign = i + spaces.count();
                    if b.get(sign) != Some(&b'=') {
                        attributes.push((called, None));
                        continue;
                    }
                    i = sign + 1;
                    let spaces = b[i..].iter().take_while(|c| c.is_ascii_whitespace());
                    i += spaces.count();
                    let value = match b.get(i) {
                        Some(q @ (b'"' | b'\'')) => {
                            let rest = b[i + 1..].iter();
                            let to = i + 1 + rest.take_while(|c| *c != q).count();
                            let value = i + 1..to;
                            i = (to + 1).min(end);
                            value
                        }
                        Some(b'{') => {
                            let value = i..balanced(text, i).min(end);
                            i = value.end;
                            value
                        }
                        _ => {
                            let value = i..until(i, b">");
                            i = value.end;
                            value
                        }
                    };
                    attributes.push((called, Some(value)));
                }
            }
        }
        Self {
            name,
            attributes,
            end: i.max(from + 1),
            closed,
        }
    }

    fn at(&self, text: &str, at: usize) -> Option<Spot> {
        let tag = &text[self.name.clone()];
        if at <= self.name.end {
            let on = at >= self.name.start;
            return on.then(|| Spot {
                thing: Thing::Tag(tag.to_string()),
                bytes: self.name.clone(),
            });
        }
        for (written, value) in &self.attributes {
            let (bytes, kind) = bare(text, written.clone());
            let name = &text[bytes.clone()];
            if (written.start..=written.end).contains(&at) {
                let thing = match kind {
                    Kind::Class => Thing::Class(name.to_string()),
                    Kind::Local => Thing::Name {
                        name: name.to_string(),
                        inner: false,
                    },
                    Kind::Nothing => return None,
                    Kind::Plain | Kind::Bound => {
                        let others = self.attributes.iter().map(|(o, _)| o);
                        let others = others.filter(|o| *o != written);
                        let bare = |o: &Range<usize>| text[bare(text, o.clone()).0].to_string();
                        Thing::Attribute {
                            tag: tag.to_string(),
                            name: name.to_string(),
                            others: others.map(bare).collect(),
                        }
                    }
                };
                return (!name.is_empty()).then_some(Spot { thing, bytes });
            }
            let Some(value) = value.clone().filter(|v| (v.start..=v.end).contains(&at)) else {
                continue;
            };
            // What is between `{{` and `}}`, if the place is.
            let before = text[value.start..at]
                .rfind("{{")
                .map(|i| value.start + i + 2);
            if let Some(from) = before.filter(|f| !text[*f..at].contains("}}")) {
                let to = text[at..value.end].find("}}").map_or(value.end, |i| at + i);
                return in_expression(text, from..to, at, false);
            }
            let classes = matches!(name, "class" | "ngClass" | "className");
            let braces = text[value.clone()].starts_with('{');
            if matches!(kind, Kind::Bound | Kind::Class | Kind::Nothing) || braces {
                return in_expression(text, value, at, classes);
            }
            if classes {
                let bytes = word_at(text, &value, at, true)?;
                let thing = Thing::Class(text[bytes.clone()].to_string());
                return Some(Spot { thing, bytes });
            }
            let path = &text[value.clone()];
            let local = !path.is_empty()
                && !path.contains(':')
                && !path.starts_with(['#', '/', '~'])
                && !path.contains(char::is_whitespace);
            let points = matches!(name, "src" | "href" | "poster");
            return (points && local).then(|| Spot {
                thing: Thing::File(path.to_string()),
                bytes: value,
            });
        }
        None
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    /// Its value is an expression.
    Bound,
    /// `[class.on]`: the name is a CSS class.
    Class,
    /// `#field`: a name of the page's own.
    Local,
    /// `[style.width]`: neither, but its value is an expression.
    Nothing,
}

/// An attribute's name without what binds it: `amount` of `[(amount)]`.
fn bare(text: &str, written: Range<usize>) -> (Range<usize>, Kind) {
    let all = &text[written.clone()];
    let inner = all.trim_start_matches(['[', '(', '*', '#', '@', ':', ']', ')']);
    let mut from = written.end - inner.len();
    let mut name = inner.trim_end_matches([')', ']']);
    let mut kind = match all.as_bytes().first() {
        Some(b'#') => Kind::Local,
        Some(b'[' | b'(' | b'*' | b'@' | b':') => Kind::Bound,
        _ => Kind::Plain,
    };
    for prefix in [
        "v-bind:", "v-on:", "v-model:", "bind:", "on:", "bind-", "on-",
    ] {
        if let Some(rest) = name.strip_prefix(prefix) {
            from += prefix.len();
            (name, kind) = (rest, Kind::Bound);
        }
    }
    if name.starts_with("v-") {
        kind = Kind::Nothing;
    }
    if kind == Kind::Bound
        && let Some((of, rest)) = name.split_once('.')
    {
        match of {
            "class" => {
                from += of.len() + 1;
                (name, kind) = (rest, Kind::Class);
            }
            "style" | "attr" => kind = Kind::Nothing,
            // `(keyup.enter)`, `@click.prevent`.
            _ => name = of,
        }
    }
    (from..from + name.len(), kind)
}

/// Where a page itself gives a name its meaning, nearest above the byte first: `@let`, `#field`,
/// `let item of`, `@for (item of`, `as user`, `v-for`.
pub fn local(text: &str, name: &str, at: usize) -> Option<Range<usize>> {
    let n = regex::escape(name);
    let forms = [
        format!(r"\blet[\s-]\s*({n})(?:[^\w$]|$)"),
        format!(r"[\s<]#({n})(?:[^\w$]|$)"),
        format!(r"@for\s*\(\s*({n})\s+of\b"),
        format!(r"\bas\s+({n})(?:[^\w$]|$)"),
        format!(r#"v-for\s*=\s*"\(?[^"]*?\b({n})\b[^"]*?\b(?:in|of)\b"#),
    ];
    let mut all: Vec<Range<usize>> = Vec::new();
    for form in forms.iter().filter_map(|f| Regex::new(f).ok()) {
        let found = form.captures_iter(text).filter_map(|c| c.get(1));
        all.extend(found.map(|m| m.range()));
    }
    all.sort_by_key(|r| r.start);
    let above = all.iter().rev().find(|r| r.start <= at);
    above.or(all.first()).cloned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    Component,
    Directive,
    Pipe,
}

/// A component, directive or pipe that a script declares.
#[derive(Debug, Clone)]
pub struct Part {
    pub kind: PartKind,
    /// The class's name, where it stands.
    pub class: Range<usize>,
    /// What it applies to: a tag's name, and attributes the tag must have.
    selectors: Vec<(Option<String>, Vec<String>)>,
    /// What the pipe is called in templates.
    pub pipe: Option<String>,
    /// Its template's and styles' files, as written.
    pub template: Option<String>,
    pub styles: Vec<String>,
    /// From the decorator to the end of the class.
    pub whole: Range<usize>,
    body: Range<usize>,
}

impl Part {
    /// `<name>`.
    pub fn is_tag(&self, name: &str) -> bool {
        let mut all = self.selectors.iter();
        all.any(|(tag, with)| tag.as_deref() == Some(name) && with.is_empty())
    }

    /// Whether it is on a tag that has these attributes.
    pub fn is_on(&self, tag: &str, attributes: &[String]) -> bool {
        self.selectors.iter().any(|(of, with)| {
            of.as_deref().is_none_or(|of| of == tag)
                && (of.is_some() || !with.is_empty())
                && with.iter().all(|w| attributes.contains(w))
        })
    }

    /// Whether an attribute is what puts it on a tag.
    pub fn is_attribute(&self, name: &str) -> bool {
        let mut all = self.selectors.iter();
        all.any(|(_, with)| with.iter().any(|w| w == name))
    }

    /// Where a member is declared, by its own name or the one templates use.
    pub fn members(&self, text: &str, name: &str) -> Vec<Range<usize>> {
        let n = regex::escape(name);
        let words = "public|private|protected|readonly|static|override|async|get|set|declare\
                     |abstract|accessor";
        let forms = [
            format!(
                r"(?m)(?:^|[;{{}}])\s*(?:@\w+\s*(?:\([^()]*(?:\([^()]*\)[^()]*)*\))?\s*)*(?:(?:{words})\s+)*(#?{n})\s*[?!]?\s*(?:[=:;(<]|$)"
            ),
            // In the constructor.
            format!(r"\b(?:public|private|protected|readonly)\s+({n})\s*[?:]"),
            // `@Input('amount')`, `input(0, {{alias: 'amount'}})`.
            format!(r#"@(?:Input|Output)\s*\(\s*(?:\{{[^}}]*?alias\s*:\s*)?['"]({n})['"]"#),
            format!(r#"\b(?:input|output|model)\b[^;]*?\balias\s*:\s*['"]({n})['"]"#),
        ];
        let body = &text[self.body.clone()];
        let mut out: Vec<Range<usize>> = Vec::new();
        for form in forms.iter().filter_map(|f| Regex::new(f).ok()) {
            for m in form.captures_iter(body).filter_map(|c| c.get(1)) {
                // A member of the class, or what its decorators and constructor say.
                if depth_at(body, m.start()) <= 3 {
                    out.push(self.body.start + m.start()..self.body.start + m.end());
                }
            }
            if !out.is_empty() {
                break;
            }
        }
        out.dedup();
        // A local of a method looks the same: those of the class itself go first.
        let own = |r: &Range<usize>| depth_at(body, r.start - self.body.start) == 1;
        if out.iter().any(own) {
            out.retain(own);
        }
        out
    }
}

/// How many brackets are open there.
fn depth_at(text: &str, at: usize) -> usize {
    let b = text.as_bytes();
    let (mut i, mut depth) = (0, 0usize);
    while i < at.min(b.len()) {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'"' | b'\'' | b'`' => {
                i = after_quote(text, i);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i += b[i..].iter().take_while(|c| **c != b'\n').count();
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = text[i..].find("*/").map_or(b.len(), |n| i + n + 2);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    depth
}

/// The strings in a piece of code.
fn strings(code: &str) -> Vec<String> {
    let b = code.as_bytes();
    let (mut i, mut out) = (0, Vec::new());
    while i < b.len() {
        if matches!(b[i], b'"' | b'\'' | b'`') {
            let to = after_quote(code, i);
            out.push(code[i + 1..to.saturating_sub(1).max(i + 1)].to_string());
            i = to;
        } else {
            i += 1;
        }
    }
    out
}

/// What a decorator says of `key`: the strings up to the next comma, or in the list.
fn said(head: &str, key: &str) -> Vec<String> {
    let Ok(form) = Regex::new(&format!(r"\b{key}\s*:\s*")) else {
        return Vec::new();
    };
    let Some(from) = form.find(head).map(|m| m.end()) else {
        return Vec::new();
    };
    let to = match head.as_bytes().get(from) {
        Some(b'[') => balanced(head, from),
        Some(b'"' | b'\'' | b'`') => after_quote(head, from),
        _ => return Vec::new(),
    };
    strings(&head[from..to])
}

fn selectors(text: &str) -> Vec<(Option<String>, Vec<String>)> {
    static NOT: OnceLock<Option<Regex>> = OnceLock::new();
    static PARTS: OnceLock<Option<Regex>> = OnceLock::new();
    let not = NOT.get_or_init(|| Regex::new(r":not\([^)]*\)").ok());
    let parts = PARTS.get_or_init(|| Regex::new(r"^([\w-]+)|\[\s*([\w.-]+)").ok());
    let (Some(not), Some(parts)) = (not, parts) else {
        return Vec::new();
    };
    let text = not.replace_all(text, "");
    let one = |one: &str| {
        let (mut tag, mut with) = (None, Vec::new());
        for c in parts.captures_iter(one.trim()) {
            tag = tag.or(c.get(1).map(|m| m.as_str().to_string()));
            with.extend(c.get(2).map(|m| m.as_str().to_string()));
        }
        (tag, with)
    };
    text.split(',').map(one).collect()
}

/// The components, directives and pipes of a script.
pub fn parts(text: &str) -> Vec<Part> {
    static HEAD: OnceLock<Option<Regex>> = OnceLock::new();
    static CLASS: OnceLock<Option<Regex>> = OnceLock::new();
    static DEFINE: OnceLock<Option<Regex>> = OnceLock::new();
    let head =
        HEAD.get_or_init(|| Regex::new(r"@(Component|Directive|Pipe|customElement)\s*\(").ok());
    let class = CLASS.get_or_init(|| Regex::new(r"\bclass\s+([\w$]+)").ok());
    let define = DEFINE.get_or_init(|| {
        Regex::new(r#"customElements\s*\.\s*define\(\s*['"]([\w-]+)['"]\s*,\s*([\w$]+)"#).ok()
    });
    let (Some(head), Some(class), Some(define)) = (head, class, define) else {
        return Vec::new();
    };
    let body = |from: usize| {
        let open = text[from..].find('{').map_or(text.len(), |i| from + i);
        open..balanced(text, open)
    };
    let mut out = Vec::new();
    for c in head.captures_iter(text) {
        let (Some(whole), Some(what)) = (c.get(0), c.get(1)) else {
            continue;
        };
        let to = balanced(text, whole.end() - 1);
        let Some(name) = class.captures_at(text, to).and_then(|c| c.get(1)) else {
            continue;
        };
        let says = &text[whole.end()..to];
        let first = |key: &str| said(says, key).into_iter().next();
        let kind = match what.as_str() {
            "Directive" => PartKind::Directive,
            "Pipe" => PartKind::Pipe,
            _ => PartKind::Component,
        };
        let selector = match what.as_str() {
            "customElement" => strings(says).into_iter().next(),
            "Pipe" => None,
            // Stencil calls it a tag.
            _ => first("selector").or_else(|| first("tag")),
        };
        let mut styles = said(says, "styleUrls?");
        styles.dedup();
        let body = body(name.end());
        out.push(Part {
            kind,
            class: name.range(),
            selectors: selector.map_or(vec![], |s| selectors(&s)),
            pipe: (kind == PartKind::Pipe).then(|| first("name")).flatten(),
            template: first("templateUrl"),
            styles,
            whole: whole.start()..body.end,
            body,
        });
    }
    for c in define.captures_iter(text) {
        let (Some(tag), Some(by)) = (c.get(1), c.get(2)) else {
            continue;
        };
        let of = |c: &regex::Captures<'_>| c.get(1).is_some_and(|m| m.as_str() == by.as_str());
        let of = class.captures_iter(text).find(of).and_then(|c| c.get(1));
        let class = of.map_or(by.range(), |m| m.range());
        let body = body(class.end);
        out.push(Part {
            kind: PartKind::Component,
            whole: class.start..body.end,
            class,
            selectors: vec![(Some(tag.as_str().to_string()), Vec::new())],
            pipe: None,
            template: None,
            styles: Vec::new(),
            body,
        });
    }
    out
}

/// Where the rules of a style sheet, or of the styles in a page, name a class.
pub fn rules(text: &str, class: &str) -> Vec<Range<usize>> {
    let Ok(form) = Regex::new(&format!(r"\.({})(?:[^\w-]|$)", regex::escape(class))) else {
        return Vec::new();
    };
    let found = form.captures_iter(text).filter_map(|c| c.get(1));
    // A selector goes on to a `{`; anything else ends before.
    let selects = |m: &regex::Match<'_>| {
        let next = text[m.end()..].find(['{', ';', '}']);
        next.is_some_and(|i| text.as_bytes()[m.end() + i] == b'{')
    };
    found.filter(selects).map(|m| m.range()).collect()
}

/// `shop-price` is `ShopPrice` where components are named after their files.
pub fn pascal(tag: &str) -> String {
    let word = |w: &str| {
        let mut c = w.chars();
        let first = c.next().map(|c| c.to_uppercase().to_string());
        first.unwrap_or_default() + c.as_str()
    };
    tag.split('-').map(word).collect()
}

/// What a place in a text is about, and its range in characters: the word to ask about, and to
/// show as a link. More than letters and digits in pages (`shop-price`) and in paths.
pub fn name_at(path: &Path, text: &str, at: usize) -> Option<(String, Range<usize>)> {
    let byte = text.char_indices().nth(at).map_or(text.len(), |(i, _)| i);
    let spot = spot(path, text, byte)?;
    let from = text[..spot.bytes.start].chars().count();
    let long = text[spot.bytes.clone()].chars().count();
    Some((spot.name().to_string(), from..from + long))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// The thing at `|` in a text of that file.
    fn at(path: &str, text: &str) -> Option<Thing> {
        let at = text.find('¦').unwrap();
        let found = spot(Path::new(path), &text.replace('¦', ""), at);
        if let Some(s) = &found {
            assert_eq!(s.name(), &text.replace('¦', "")[s.bytes.clone()], "{text}");
        }
        found.map(|s| s.thing)
    }

    fn name(name: &str) -> Option<Thing> {
        let name = name.to_string();
        Some(Thing::Name { name, inner: false })
    }

    #[test]
    fn templates_are_read() {
        let html = |text: &str| at("a.html", text);
        let tag = |n: &str| Some(Thing::Tag(n.into()));
        let class = |n: &str| Some(Thing::Class(n.into()));
        assert_eq!(html("<p>a</p><shop-pr¦ice />"), tag("shop-price"));
        assert_eq!(html("<b></shop-price¦>"), tag("shop-price"));
        let attribute = |name: &str, others: &[&str]| {
            Some(Thing::Attribute {
                tag: "shop-price".into(),
                name: name.into(),
                others: others.iter().map(|s| s.to_string()).collect(),
            })
        };
        let on = "<shop-price [am¦ount]=\"p\" (picked)=\"choose($event)\" big>";
        assert_eq!(html(on), attribute("amount", &["picked", "big"]));
        assert_eq!(
            html("<shop-price [(val¦ue)]=\"a\">"),
            attribute("value", &[])
        );
        assert_eq!(
            html("<shop-price *shop¦If=\"a\">"),
            attribute("shopIf", &[])
        );
        assert_eq!(
            html("<shop-price (keyup¦.enter)=\"a\">"),
            attribute("keyup", &[])
        );
        assert_eq!(html("<p (click)=\"cho¦ose(1)\">"), name("choose"));
        assert_eq!(html("a > b {{ amo¦unt() | money }}"), name("amount"));
        let pipe = Some(Thing::Pipe("money".into()));
        assert_eq!(html("{{ amount() | mon¦ey: 'x' }}"), pipe);
        assert_eq!(html("{{ a || mon¦ey }}"), name("money"));
        assert_eq!(
            html("@if (co¦unt > 1 && a < 3) { <b>x</b> }"),
            name("count")
        );
        assert_eq!(html("@let a = pri¦ces().length;"), name("prices"));
        let inner = Some(Thing::Name {
            name: "price".into(),
            inner: true,
        });
        assert_eq!(html("{{ p.pri¦ce }}"), inner);
        assert_eq!(html("{{ this.pri¦ce }}"), name("price"));
        assert_eq!(html("<input #fie¦ld>"), name("field"));
        // Classes, in all the ways to set them.
        assert_eq!(html("<p class=\"big ca¦rd-top\">"), class("card-top"));
        assert_eq!(html("<p [class.o¦n]=\"x\">"), class("on"));
        assert_eq!(html("<p [ngClass]=\"{'is-o¦n': x}\">"), class("is-on"));
        assert_eq!(html("<p [ngClass]=\"{on¦: x}\">"), class("on"));
        assert_eq!(html("<p [ngClass]=\"{on: x¦}\">"), name("x"));
        assert_eq!(html("<p [style.width.%]=\"wi¦de\">"), name("wide"));
        // Files.
        let file = |n: &str| Some(Thing::File(n.into()));
        assert_eq!(html("<img src=\"img/a¦.png\">"), file("img/a.png"));
        assert_eq!(html("<a href=\"https://a¦.b\">"), None);
        // Neither text nor comments nor strings nor scripts are about anything.
        for none in [
            "<p>so¦me text</p>",
            "<!-- <shop-pr¦ice> -->",
            "{{ 'so¦me' }}",
            "<script>if (a < b¦) {}</script>",
        ] {
            assert_eq!(html(none), None, "{none}");
        }
        assert_eq!(html("<script>a<b</script><shop¦-x>"), tag("shop-x"));
        // Half-typed, and at the very end.
        assert_eq!(html("<shop-price [a]=\"x <b¦"), name("b"));
        assert_eq!(html("<shop-price [a] <b¦"), tag("b"));
        assert_eq!(html("<shop¦"), tag("shop"));
        assert_eq!(html("ж {{ ж¦"), name("ж"));
    }

    #[test]
    fn templates_in_scripts_and_other_frameworks_are_read() {
        let inline = "@Component({template: `<p>{{ na¦me }}</p>`}) class A {}";
        assert_eq!(at("a.ts", inline), name("name"));
        let lit = "render() { return html`<my-ta¦g></my-tag>`; }";
        assert_eq!(at("a.js", lit), Some(Thing::Tag("my-tag".into())));
        assert_eq!(at("a.ts", "const a¦ = 1;"), None);
        let file = Some(Thing::File("./a.html".into()));
        assert_eq!(at("a.ts", "templateUrl: './a.h¦tml',"), file);
        assert_eq!(at("a.ts", "from '@angular/co¦re'"), None);
        assert_eq!(at("a.vue", "<p :title=\"na¦me\">"), name("name"));
        assert_eq!(at("a.vue", "<p @click.prevent=\"sa¦ve\">"), name("save"));
        assert_eq!(at("a.svelte", "<p on:click={sa¦ve}>"), name("save"));
        assert_eq!(
            at("a.razor", "<Coun¦ter />"),
            Some(Thing::Tag("Counter".into()))
        );
    }

    #[test]
    fn the_code_in_a_page_is_found() {
        let page = "@if (a > 1) { <p [b]=\"c\" d=\"e {{ f }} g\" (h)=\"i()\">j{{ k }}</p> }\n\
                    @else { x@y.z } @let l = m;<script>@if (n)</script><!-- {{ o }} -->";
        let code: Vec<_> = expressions(page)
            .into_iter()
            .map(|r| page[r].trim())
            .collect();
        assert_eq!(code, ["(a > 1)", "c", "f", "i()", "k", "l = m"]);
        let words: Vec<_> = steering(page).into_iter().map(|r| &page[r]).collect();
        assert_eq!(words, ["@if", "@else", "@let", "@if"]);
    }

    #[test]
    fn a_pages_own_names_are_found() {
        let page = "@let n = 1;\n@for (p of all; let i = $index) {<b #n>{{ p }}}\n\
                    <i *ngFor=\"let q of all\"><p v-for=\"(a, b) in all\"> @if (x; as user) {";
        let of = |name: &str| local(page, name, page.len()).map(|r| page[..r.start].len());
        assert_eq!(of("n"), page.find("#n").map(|i| i + 1));
        assert_eq!(local(page, "n", 20).unwrap().start, 5);
        assert_eq!(of("p"), page.find("p of"));
        assert_eq!(of("i"), page.find("i = $"));
        assert_eq!(of("q"), page.find("q of"));
        assert_eq!(of("b"), page.find("b) in"));
        assert_eq!(of("user"), page.find("user"));
        assert_eq!(of("all"), None);
    }

    const SCRIPT: &str = r#"
@Pipe({ name: 'money' })
export class MoneyPipe { transform(v: number) { return `$${v}`; } }

@Directive({ selector: 'button[shopTip], [shopTip]:not(a)' })
export class Tip { @Input('shopTip') text = ''; }

// A brace in a comment: }
@Component({
  selector: "shop-price",
  templateUrl: './price.html',
  styleUrls: ['./price.css', "./more.css"],
})
export class Price extends Base {
  private readonly store = inject(Store);
  amount = input.required<number>();
  size = input(0, { alias: 'big' });
  @Output() picked = new EventEmitter<number>();
  constructor(public cart: Cart) {}
  get total(): number { const amount = 1; let other = 2; return amount; }
  save() { this.other = 1; }
}
class Plain extends HTMLElement {}
customElements.define('my-plain', Plain);
"#;

    #[test]
    fn components_and_their_members_are_found() {
        let all = parts(SCRIPT);
        let names: Vec<_> = all.iter().map(|p| &SCRIPT[p.class.clone()]).collect();
        assert_eq!(names, ["MoneyPipe", "Tip", "Price", "Plain"]);
        assert_eq!(all[0].pipe.as_deref(), Some("money"));
        let (tip, price) = (&all[1], &all[2]);
        assert!(tip.is_attribute("shopTip") && !tip.is_tag("button"));
        assert!(tip.is_on("a", &["shopTip".into()]) && !tip.is_on("button", &[]));
        assert!(price.is_tag("shop-price") && price.is_on("shop-price", &[]));
        assert!(all[3].is_tag("my-plain"));
        assert_eq!(price.template.as_deref(), Some("./price.html"));
        assert_eq!(price.styles, ["./price.css", "./more.css"]);
        let line = |part: &Part, name: &str| -> Vec<&str> {
            let found = part.members(SCRIPT, name).into_iter();
            let line = |r: Range<usize>| SCRIPT[..r.start].matches('\n').count();
            found
                .map(|r| SCRIPT.lines().nth(line(r)).unwrap().trim())
                .collect()
        };
        assert_eq!(
            line(price, "store"),
            ["private readonly store = inject(Store);"]
        );
        // Not the one inside a method.
        assert_eq!(
            line(price, "amount"),
            ["amount = input.required<number>();"]
        );
        assert_eq!(line(price, "big"), ["size = input(0, { alias: 'big' });"]);
        assert_eq!(line(price, "cart"), ["constructor(public cart: Cart) {}"]);
        assert_eq!(line(price, "picked").len(), 1);
        assert_eq!(line(price, "total").len(), 1);
        assert_eq!(line(price, "save"), ["save() { this.other = 1; }"]);
        assert_eq!(line(tip, "shopTip").len(), 1);
        assert!(line(price, "nothing").is_empty());
    }

    #[test]
    fn rules_of_a_class_are_found() {
        let css = ".card { color: red }\n.card-top {}\na.card:hover, .b {}\n\
                   p { background: url(a.card); }\n";
        assert_eq!(rules(css, "card").len(), 2);
        assert_eq!(rules(css, "card-top").len(), 1);
        assert_eq!(pascal("shop-price"), "ShopPrice");
    }

    #[test]
    fn nothing_typed_can_break_it() {
        let texts = [
            SCRIPT,
            "<a [b]=\"c\" {{ '`${ @if (( <x y='{' ж=\"{{ж}}\" /> @let q = ` <!--",
        ];
        for text in texts {
            for end in (0..=text.len()).filter(|i| text.is_char_boundary(*i)) {
                for path in ["a.html", "a.ts", "a.vue"] {
                    let _ = spot(Path::new(path), &text[..end], end);
                    let _ = spot(Path::new(path), &text[..end], end / 2);
                }
                // It is slower, and cares less about where the text ends.
                for p in parts(&text[..end]).iter().filter(|_| end % 23 == 0) {
                    let _ = p.members(&text[..end], "a");
                }
            }
        }
    }
}
