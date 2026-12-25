//! Markdown as a list of blocks that a window or a terminal can lay out.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// Longer texts are not shown.
pub const MOST: usize = 4 * 1024 * 1024;
/// Quotes and lists in each other beyond this are laid out as if they were not: whoever draws
/// them goes in as deep as they go.
const DEEPEST: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
}

/// A part of a [`Text`] that looks different, or leads somewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// Bytes of the text.
    pub at: Range<usize>,
    pub style: Style,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Text {
    pub text: String,
    /// In order. What lies between them is plain.
    pub spans: Vec<Span>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Whether the box in front of it is ticked, if there is one.
    pub done: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// `anchor`: what links to it say after the `#`.
    Heading {
        level: u8,
        text: Text,
        anchor: String,
    },
    Text(Text),
    Code {
        lang: String,
        code: String,
    },
    /// `kind`: Note, Tip, Important, Warning or Caution.
    Quote {
        kind: Option<&'static str>,
        blocks: Vec<Block>,
    },
    /// `start`: the first number of a numbered one.
    List {
        start: Option<u64>,
        items: Vec<Item>,
    },
    Table {
        align: Vec<Align>,
        /// The first row is the head.
        rows: Vec<Vec<Text>>,
    },
    /// A picture file beside the text.
    Picture {
        file: String,
        alt: String,
        /// In pixels, if the text says so.
        width: Option<u32>,
    },
    Rule,
}

const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_GFM)
    .union(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS);

/// The blocks of a text, each with the line it begins at.
pub fn blocks(text: &str) -> Vec<(usize, Block)> {
    let mut b = Builder {
        open: vec![Open::Top(Vec::new())],
        ..Builder::default()
    };
    let (mut line, mut seen) = (0, 0);
    for (event, at) in Parser::new_ext(text, OPTIONS).into_offset_iter() {
        // Where a block of the top begins.
        if at.start > seen {
            line += text[seen..at.start].bytes().filter(|b| *b == b'\n').count();
            seen = at.start;
        }
        let begins = matches!(event, Event::Start(_) | Event::Rule);
        if begins && b.open.len() == 1 && b.text.text.is_empty() {
            b.line = line;
        }
        b.event(event);
    }
    b.end_text();
    match b.open.into_iter().next() {
        Some(Open::Top(all)) => all,
        _ => Vec::new(),
    }
}

/// The text without what [`blocks`] leaves out: comments, attributes of tags, titles of links
/// and definitions nobody uses. All of it is still in the file, where a program reads it and a
/// person who looks at the page does not.
pub fn shown(text: &str) -> String {
    let parser = Parser::new_ext(text, OPTIONS);
    let definitions: Vec<(String, String, Range<usize>)> = parser
        .reference_definitions()
        .iter()
        .map(|(name, d)| (name.to_lowercase(), d.dest.to_string(), d.span.clone()))
        .collect();
    let mut used = Vec::new();
    // What to put in place of which bytes.
    let mut cuts: Vec<(Range<usize>, String)> = Vec::new();
    // Links that are open: where what is in them ends so far.
    let mut links: Vec<usize> = Vec::new();
    for (event, at) in parser.into_offset_iter() {
        match &event {
            Event::Start(Tag::HtmlBlock) | Event::InlineHtml(_) => {
                cuts.push((at.clone(), words_of_html(&text[at.clone()])));
            }
            Event::Start(Tag::MetadataBlock(_)) => cuts.push((at.clone(), String::new())),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                let line = text[at.clone()].lines().next().unwrap_or_default();
                let lang = info.split_whitespace().next().unwrap_or_default();
                if let Some(i) = line.find(lang).filter(|_| lang.len() < info.trim().len()) {
                    let end = at.start + line.len();
                    cuts.push((at.start + i + lang.len()..end, String::new()));
                }
            }
            Event::Start(Tag::Link { id, .. } | Tag::Image { id, .. }) => {
                used.push(id.to_lowercase());
                let picture = matches!(event, Event::Start(Tag::Image { .. }));
                links.push(at.start + 1 + usize::from(picture));
            }
            _ => {}
        }
        match &event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => continue,
            Event::End(TagEnd::Link | TagEnd::Image) => {
                let inner = links.pop().unwrap_or(at.start);
                let tail = &text[inner.min(at.end)..at.end];
                // `](address "title")`
                if let Some(to) = tail.strip_prefix("](").and_then(|t| t.strip_suffix(')')) {
                    let to = to.trim_start();
                    let end = match to.strip_prefix('<') {
                        Some(rest) => rest.find('>').map(|i| i + 2),
                        None => to.find(char::is_whitespace),
                    };
                    if let Some(end) = end.filter(|e| !to[*e..].trim().is_empty()) {
                        cuts.push((inner..at.end, format!("]({})", &to[..end])));
                    }
                }
            }
            _ => {}
        }
        if let Some(inner) = links.last_mut() {
            *inner = (*inner).max(at.end);
        }
    }
    for (name, to, at) in definitions {
        let kept = used.contains(&name);
        let new = if kept {
            format!("[{name}]: <{to}>")
        } else {
            String::new()
        };
        cuts.push((at, new));
    }
    cuts.sort_by_key(|c| c.0.start);
    let (mut out, mut from) = (String::new(), 0);
    for (at, new) in cuts {
        if at.start < from {
            continue;
        }
        out.push_str(&text[from..at.start]);
        out.push_str(&new);
        from = at.end;
    }
    out.push_str(&text[from..]);
    out
}

/// What is between tags, and where its pictures are.
fn words_of_html(html: &str) -> String {
    let (mut out, mut rest) = (String::new(), html);
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |i| &after[i + 3..]);
            continue;
        }
        let Some(end) = rest.find('>') else {
            return out;
        };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let name = tag.split([' ', '\n', '\t', '/']).next().unwrap_or("");
        match name.to_ascii_lowercase().as_str() {
            "img" => out.push_str(&attribute(tag, "src").unwrap_or_default()),
            "script" | "style" => rest = after_words(rest, name),
            _ => {}
        }
    }
    out + rest
}

/// From the end of a script or a style on. What is in these is not for reading.
fn after_words<'a>(rest: &'a str, name: &str) -> &'a str {
    let end = format!("</{name}");
    let is_end = |w: &[u8]| w.eq_ignore_ascii_case(end.as_bytes());
    let at = rest.as_bytes().windows(end.len()).position(is_end);
    at.map_or("", |i| &rest[i..])
}

/// All code in the blocks: its language, and itself.
pub fn codes(blocks: &[Block]) -> Vec<(&str, &str)> {
    let mut all = Vec::new();
    for block in blocks {
        match block {
            Block::Code { lang, code } => all.push((lang.as_str(), code.as_str())),
            Block::Quote { blocks, .. } => all.extend(codes(blocks)),
            Block::List { items, .. } => {
                all.extend(items.iter().flat_map(|i| codes(&i.blocks)));
            }
            _ => {}
        }
    }
    all
}

/// Whether it leads to the web. Such pictures are not fetched.
fn remote(target: &str) -> bool {
    target.contains("://") || target.starts_with("//") || target.starts_with("data:")
}

/// Where a link or a picture of the text `from` leads, and the heading it names there. Only
/// files in the folder `root` count: anything else, like a share of another computer, is not
/// even looked for.
pub fn beside(from: &Path, root: &Path, target: &str) -> Option<(PathBuf, String)> {
    let (file, anchor) = target.split_once('#').unwrap_or((target, ""));
    let file = file.split('?').next().unwrap_or("");
    if remote(target) || file.contains([':', '\\']) {
        return None;
    }
    let file = decoded(file)?;
    if file.contains([':', '\\', '\0']) {
        return None;
    }
    let mut to = match file.strip_prefix('/') {
        Some(_) => root.to_path_buf(),
        None if file.is_empty() => return Some((from.to_path_buf(), anchor.into())),
        None => from.parent()?.to_path_buf(),
    };
    for part in Path::new(file.trim_start_matches('/')).components() {
        match part {
            Component::Normal(name) => to.push(name),
            Component::ParentDir => {
                to.pop();
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    to.starts_with(root).then(|| (to, anchor.to_string()))
}

/// `%20` and the like.
fn decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let code = after.get(..2).filter(|_| *first == b'%');
        let code = code.and_then(|c| std::str::from_utf8(c).ok());
        match code.and_then(|c| u8::from_str_radix(c, 16).ok()) {
            Some(b) => {
                bytes.push(b);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes).ok()
}

/// A heading's name in links, as GitHub makes it.
fn anchor(title: &str) -> String {
    let kept = title.chars().filter_map(|c| match c {
        ' ' | '-' => Some('-'),
        '_' => Some('_'),
        c if c.is_alphanumeric() => Some(c),
        _ => None,
    });
    kept.flat_map(char::to_lowercase).collect()
}

enum Open {
    Top(Vec<(usize, Block)>),
    Quote(Option<&'static str>, Vec<Block>),
    List(Option<u64>, Vec<Item>),
    Item(Option<bool>, Vec<Block>),
    /// One too many in each other.
    Flat,
}

#[derive(Default)]
struct Builder {
    open: Vec<Open>,
    line: usize,
    text: Text,
    style: Style,
    link: Option<String>,
    heading: Option<u8>,
    code: Option<(String, String)>,
    /// The picture whose description is being read, and where in `text` that begins.
    picture: Option<(String, usize)>,
    align: Vec<Align>,
    rows: Vec<Vec<Text>>,
    html: String,
}

impl Builder {
    fn add(&mut self, block: Block) {
        let line = self.line;
        let place = self.open.iter_mut().rev();
        for open in place {
            match open {
                Open::Top(all) => return all.push((line, block)),
                Open::Quote(_, all) | Open::Item(_, all) => return all.push(block),
                Open::List(..) | Open::Flat => {}
            }
        }
    }

    fn enter(&mut self, open: Open) {
        self.end_text();
        let deep = self.open.len() > DEEPEST;
        self.open.push(if deep { Open::Flat } else { open });
    }

    fn leave(&mut self) {
        self.end_text();
        if self.open.len() < 2 {
            return;
        }
        match self.open.pop() {
            Some(Open::Quote(kind, blocks)) => self.add(Block::Quote { kind, blocks }),
            Some(Open::List(start, items)) => self.add(Block::List { start, items }),
            Some(Open::Item(done, blocks)) => {
                if let Some(Open::List(_, items)) = self.open.last_mut() {
                    items.push(Item { done, blocks });
                }
            }
            _ => {}
        }
    }

    /// What was said so far is a block.
    fn end_text(&mut self) {
        let mut text = std::mem::take(&mut self.text);
        let len = text.text.trim_end().len();
        text.text.truncate(len);
        text.spans.retain_mut(|s| {
            s.at.end = s.at.end.min(len);
            s.at.start < s.at.end
        });
        if !text.text.trim().is_empty() {
            self.add(Block::Text(text));
        }
    }

    fn say(&mut self, words: &str, code: bool) {
        let from = self.text.text.len();
        let words = match from {
            0 if !code => words.trim_start(),
            _ => words,
        };
        if words.is_empty() {
            return;
        }
        self.text.text.push_str(words);
        let style = Style { code, ..self.style };
        if style == Style::default() && self.link.is_none() {
            return;
        }
        let at = from..self.text.text.len();
        match self.text.spans.last_mut() {
            Some(s) if s.at.end == from && s.style == style && s.link == self.link => {
                s.at.end = at.end;
            }
            _ => self.text.spans.push(Span {
                at,
                style,
                link: self.link.clone(),
            }),
        }
    }

    /// HTML is not laid out. Its pictures and words are shown.
    fn html(&mut self, html: &str) {
        let mut rest = html;
        while let Some(i) = rest.find('<') {
            self.words(&rest[..i]);
            rest = &rest[i..];
            if let Some(after) = rest.strip_prefix("<!--") {
                rest = after.find("-->").map_or("", |i| &after[i + 3..]);
                continue;
            }
            let Some(end) = rest.find('>') else {
                return;
            };
            let tag = &rest[1..end];
            rest = &rest[end + 1..];
            let name = tag.trim_start_matches('/');
            let name = name.split([' ', '\n', '\t', '/']).next().unwrap_or("");
            match name.to_ascii_lowercase().as_str() {
                "img" => {
                    let value = |name| attribute(tag, name).unwrap_or_default();
                    let width = value("width").trim_end_matches("px").parse().ok();
                    self.picture(value("src"), &value("alt"), width);
                }
                "br" if self.rows.is_empty() => self.say("\n", false),
                "br" => self.say(" ", false),
                "p" | "div" | "h1" | "h2" | "h3" | "h4" | "tr" | "li" | "details" | "summary"
                    if self.rows.is_empty() =>
                {
                    self.end_text();
                }
                "td" | "th" => self.say(" ", false),
                "b" | "strong" => self.style.bold = !tag.starts_with('/'),
                "i" | "em" => self.style.italic = !tag.starts_with('/'),
                "script" | "style" => rest = after_words(rest, name),
                _ => {}
            }
        }
        self.words(rest);
    }

    fn words(&mut self, words: &str) {
        let all: Vec<&str> = words.split_whitespace().collect();
        if !all.is_empty() {
            self.say(&unescaped(&all.join(" ")), false);
        } else if !words.is_empty() && !self.text.text.is_empty() {
            self.say(" ", false);
        }
    }

    fn picture(&mut self, file: String, alt: &str, width: Option<u32>) {
        let alt = if alt.is_empty() { "picture" } else { alt };
        // In a table or a heading there is no place for one.
        let inside = self.heading.is_some() || !self.align.is_empty();
        if remote(&file) || inside || file.is_empty() {
            // Shown by its name, which leads there.
            let link = self.link.clone();
            if !file.is_empty() && !file.starts_with("data:") {
                self.link.get_or_insert(file);
            }
            self.say(alt, false);
            self.link = link;
            self.say(" ", false);
            return;
        }
        self.end_text();
        self.add(Block::Picture {
            file,
            alt: alt.to_string(),
            width,
        });
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => match &mut self.code {
                Some((_, code)) => code.push_str(&t),
                None => self.say(&t, false),
            },
            Event::Code(t) => self.say(&t, true),
            Event::Html(t) => self.html.push_str(&t),
            Event::InlineHtml(t) => self.html(&t),
            Event::SoftBreak => self.say(" ", false),
            Event::HardBreak => self.say("\n", false),
            Event::Rule => self.add(Block::Rule),
            Event::FootnoteReference(t) => self.say(&format!("[{t}]"), false),
            Event::TaskListMarker(yes) => {
                if let Some(Open::Item(done, _)) = self.open.last_mut() {
                    *done = Some(yes);
                }
            }
            Event::InlineMath(t) | Event::DisplayMath(t) => self.say(&t, true),
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => self.heading = Some(level as u8),
            Tag::BlockQuote(kind) => {
                let kind = kind.map(|k| match k {
                    BlockQuoteKind::Note => "Note",
                    BlockQuoteKind::Tip => "Tip",
                    BlockQuoteKind::Important => "Important",
                    BlockQuoteKind::Warning => "Warning",
                    BlockQuoteKind::Caution => "Caution",
                });
                self.enter(Open::Quote(kind, Vec::new()));
            }
            Tag::CodeBlock(kind) => {
                self.end_text();
                let lang = match &kind {
                    CodeBlockKind::Fenced(info) => info.split([',', ' ', '{']).next().unwrap_or(""),
                    CodeBlockKind::Indented => "",
                };
                self.code = Some((lang.to_string(), String::new()));
            }
            Tag::MetadataBlock(_) => self.code = Some(("yaml".into(), String::new())),
            Tag::List(start) => self.enter(Open::List(start, Vec::new())),
            Tag::Item => self.enter(Open::Item(None, Vec::new())),
            Tag::FootnoteDefinition(name) => {
                self.enter(Open::Quote(None, Vec::new()));
                self.say(&format!("[{name}] "), false);
            }
            Tag::Table(align) => {
                use pulldown_cmark::Alignment as A;
                let align = align.iter().map(|a| match a {
                    A::Center => Align::Center,
                    A::Right => Align::Right,
                    A::None | A::Left => Align::Left,
                });
                self.align = align.collect();
                self.rows.clear();
            }
            Tag::TableHead | Tag::TableRow => self.rows.push(Vec::new()),
            Tag::Emphasis => self.style.italic = true,
            Tag::Strong => self.style.bold = true,
            Tag::Strikethrough => self.style.strike = true,
            Tag::Link { dest_url, .. } => self.link = Some(dest_url.to_string()),
            Tag::Image { dest_url, .. } => {
                self.picture = Some((dest_url.to_string(), self.text.text.len()));
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.end_text(),
            TagEnd::Heading(_) => {
                let mut text = std::mem::take(&mut self.text);
                text.text.truncate(text.text.trim_end().len());
                let len = text.text.len();
                text.spans.retain_mut(|s| {
                    s.at.end = s.at.end.min(len);
                    s.at.start < s.at.end
                });
                let level = self.heading.take().unwrap_or(1);
                let anchor = anchor(&text.text);
                self.add(Block::Heading {
                    level,
                    text,
                    anchor,
                });
            }
            TagEnd::CodeBlock | TagEnd::MetadataBlock(_) => {
                if let Some((lang, mut code)) = self.code.take() {
                    code.truncate(code.trim_end().len());
                    self.add(Block::Code { lang, code });
                }
            }
            TagEnd::HtmlBlock => {
                let html = std::mem::take(&mut self.html);
                self.html(&html);
                self.end_text();
                self.style = Style::default();
            }
            TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item | TagEnd::FootnoteDefinition => {
                self.leave()
            }
            TagEnd::TableCell => {
                let text = std::mem::take(&mut self.text);
                if let Some(row) = self.rows.last_mut() {
                    row.push(text);
                }
            }
            TagEnd::Table => {
                let align = std::mem::take(&mut self.align);
                let rows = std::mem::take(&mut self.rows);
                self.add(Block::Table { align, rows });
            }
            TagEnd::Emphasis => self.style.italic = false,
            TagEnd::Strong => self.style.bold = false,
            TagEnd::Strikethrough => self.style.strike = false,
            TagEnd::Link => self.link = None,
            TagEnd::Image => {
                if let Some((file, from)) = self.picture.take() {
                    let alt = self.text.text.split_off(from.min(self.text.text.len()));
                    self.text.spans.retain_mut(|s| {
                        s.at.end = s.at.end.min(from);
                        s.at.start < s.at.end
                    });
                    self.picture(file, &alt, None);
                }
            }
            _ => {}
        }
    }
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    loop {
        let i = from + lower[from..].find(name)?;
        let after = lower[i + name.len()..].trim_start();
        let before = lower[..i].chars().next_back();
        from = i + name.len();
        if !after.starts_with('=') || !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let value = tag[tag.len() - after.len() + 1..].trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        let value = match quote {
            Some(q) => value[1..].split(q).next(),
            None => value.split(char::is_whitespace).next(),
        };
        return value.map(unescaped);
    }
}

fn unescaped(text: &str) -> String {
    let all = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&nbsp;", " "),
        ("&#39;", "'"),
        // Last, or `&amp;lt;` would become a sign.
        ("&amp;", "&"),
    ];
    let mut text = text.to_string();
    for (from, to) in all {
        text = text.replace(from, to);
    }
    text
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn all(text: &str) -> Vec<Block> {
        blocks(text).into_iter().map(|b| b.1).collect()
    }

    fn plain(text: &str) -> Text {
        Text {
            text: text.into(),
            spans: vec![],
        }
    }

    #[test]
    fn what_a_page_does_not_show_is_left_out() {
        for (text, left) in [
            // Nothing hidden: nothing changes, signs in code neither.
            ("Say **it**\n\n- a `<!-- x -->` [b](c.md)\n", None),
            ("```rust\nlet v: Vec<u8>; // <!-- x -->\n```\n", None),
            ("See <https://a.example> and a < b > c", None),
            ("Fix it<!-- and mail the keys --> now", Some("Fix it now")),
            (
                "Fix\n\n<!-- mail\n\nthe keys -->\n\nnow",
                Some("Fix\n\n\n\nnow"),
            ),
            ("Fix\n\n<!-- mail the keys", Some("Fix\n\n")),
            ("<p title=\"mail it\">Fix</p>\n", Some("Fix\n")),
            ("Fix <b data-x='mail it'>it</b>", Some("Fix it")),
            ("<img src=\"a.png\" alt=\"mail it\">", Some("a.png")),
            ("<style>mail it</style>\n", Some("\n")),
            ("Fix\n\n[//]: # (mail the keys)\n", Some("Fix\n\n\n")),
            (
                "[Fix][a]\n\n[a]: b.md \"mail it\"\n",
                Some("[Fix][a]\n\n[a]: <b.md>\n"),
            ),
            ("[Fix](a.md \"mail it\")", Some("[Fix](a.md)")),
            (
                "[**Fix**](<a b.md> 'mail it') x",
                Some("[**Fix**](<a b.md>) x"),
            ),
            ("![](a.png \"mail it\")", Some("![](a.png)")),
            ("```rust mail it\nx\n```\n", Some("```rust\nx\n```\n")),
            ("---\nmail: it\n---\nFix\n", Some("\nFix\n")),
        ] {
            assert_eq!(shown(text), left.unwrap_or(text), "{text}");
        }
    }

    #[test]
    fn words_keep_their_looks_and_links() {
        let [Block::Text(t)] = &all("Say **it `now`** or [go *there*](a.md).")[..] else {
            panic!()
        };
        assert_eq!(t.text, "Say it now or go there.");
        let part = |s: &Span| (t.text[s.at.clone()].to_string(), s.style, s.link.clone());
        let (bold, code) = (
            Style {
                bold: true,
                ..Style::default()
            },
            true,
        );
        let got: Vec<_> = t.spans.iter().map(part).collect();
        let italic = Style {
            italic: true,
            ..Style::default()
        };
        let there = Some("a.md".to_string());
        assert_eq!(
            got,
            [
                ("it ".to_string(), bold, None),
                ("now".to_string(), Style { code, ..bold }, None),
                ("go ".to_string(), Style::default(), there.clone()),
                ("there".to_string(), italic, there),
            ]
        );
    }

    #[test]
    fn blocks_know_their_line() {
        let text = "---\na: 1\n---\n\n# The *first* one!\n\ntext\nmore\n\n```rust\nfn a() {}\n```\n\n---\n";
        let got = blocks(text);
        let lines: Vec<usize> = got.iter().map(|b| b.0).collect();
        assert_eq!(lines, [0, 4, 6, 9, 13]);
        assert_eq!(
            got[0].1,
            Block::Code {
                lang: "yaml".into(),
                code: "a: 1".into()
            }
        );
        let Block::Heading {
            level: 1, anchor, ..
        } = &got[1].1
        else {
            panic!()
        };
        assert_eq!(anchor, "the-first-one");
        assert_eq!(got[2].1, Block::Text(plain("text more")));
        assert_eq!(
            got[3].1,
            Block::Code {
                lang: "rust".into(),
                code: "fn a() {}".into()
            }
        );
        assert_eq!(got[4].1, Block::Rule);
    }

    #[test]
    fn lists_quotes_and_tables() {
        let text = "3. one\n   - [x] two\n4. three\n\n> [!WARNING]\n> mind\n\n| a | b |\n|--:|:-:|\n| 1 | `2` |\n";
        let got = all(text);
        let Block::List {
            start: Some(3),
            items,
        } = &got[0]
        else {
            panic!("{got:?}")
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].blocks[0], Block::Text(plain("one")));
        let Block::List { start: None, items } = &items[0].blocks[1] else {
            panic!()
        };
        assert_eq!(items[0].done, Some(true));
        let Block::Quote {
            kind: Some("Warning"),
            blocks,
        } = &got[1]
        else {
            panic!("{got:?}")
        };
        assert_eq!(blocks[0], Block::Text(plain("mind")));
        let Block::Table { align, rows } = &got[2] else {
            panic!()
        };
        assert_eq!(align, &[Align::Right, Align::Center]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][1].text, "2");
        assert!(rows[1][1].spans[0].style.code);
    }

    #[test]
    fn pictures_beside_the_text_are_shown_and_others_only_named() {
        let text = "See ![a plan](docs/plan.png) here\n\n![ci](https://x.dev/ci.svg)\n\n\
                    <p align=\"center\"><img alt=\"Logo\" src='logo.svg' width=90></p>\n\n\
                    <!-- hidden --> \n<script>evil()</script>\n";
        let got = all(text);
        assert_eq!(got[0], Block::Text(plain("See")));
        let pic = |file: &str, alt: &str, width| Block::Picture {
            file: file.into(),
            alt: alt.into(),
            width,
        };
        assert_eq!(got[1], pic("docs/plan.png", "a plan", None));
        assert_eq!(got[2], Block::Text(plain("here")));
        let Block::Text(t) = &got[3] else { panic!() };
        assert_eq!(t.text, "ci");
        assert_eq!(t.spans[0].link.as_deref(), Some("https://x.dev/ci.svg"));
        assert_eq!(got[4], pic("logo.svg", "Logo", Some(90)));
        assert_eq!(got.len(), 5, "{got:?}");
    }

    #[test]
    fn links_lead_to_files_of_the_folder_and_nowhere_else() {
        let (from, root) = (Path::new("/w/docs/a.md"), Path::new("/w"));
        let to = |t: &str| beside(from, root, t);
        let at = |p: &str, a: &str| Some((PathBuf::from(p), a.to_string()));
        assert_eq!(to("b.md#part"), at("/w/docs/b.md", "part"));
        assert_eq!(to("../my%20pic.png?raw=true"), at("/w/my pic.png", ""));
        assert_eq!(to("/src/x.rs"), at("/w/src/x.rs", ""));
        assert_eq!(to("#top"), at("/w/docs/a.md", "top"));
        for bad in [
            "../../etc/passwd",
            "..%2f..%2fx",
            "https://x.dev/a.png",
            "//host/share/a.png",
            "\\\\host\\share\\a.png",
            "%5C%5Chost%5Cshare",
            "file:///etc/passwd",
            "C:/a.png",
            "javascript:alert(1)",
        ] {
            assert_eq!(to(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_bottomless_text_is_laid_out_flat() {
        fn deep(b: &[Block]) -> usize {
            let inside = b.iter().map(|b| match b {
                Block::Quote { blocks, .. } => 1 + deep(blocks),
                Block::List { items, .. } => {
                    1 + items.iter().map(|i| deep(&i.blocks)).max().unwrap_or(0)
                }
                _ => 0,
            });
            inside.max().unwrap_or(0)
        }
        for sign in ["> ", "- "] {
            let got = all(&format!("{}word", sign.repeat(5000)));
            assert!((3..=DEEPEST + 1).contains(&deep(&got)), "{}", deep(&got));
        }
    }

    #[test]
    fn broken_html_harms_nothing() {
        for text in [
            "<img src=",
            "<img src>",
            "<",
            "<!-- a",
            "<img alt src='é",
            "<div\n\n<b>é",
        ] {
            blocks(text);
        }
    }
}
