//! Descriptions come as HTML from Jira and Azure DevOps. They are shown, and told to agents, as
//! Markdown. This reads what such editors write; it need not understand all of HTML, because
//! nothing of it is ever run or loaded.

/// Text that is not HTML is left as it is: newer Azure DevOps has Markdown, too.
pub fn to_markdown(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let tags = ["</", "<br", "<p>", "<img", "<li"];
    if !tags.iter().any(|t| lower.contains(t)) {
        return entities(html).trim().into();
    }
    let mut w = Writer::default();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        w.text(&rest[..at]);
        let tag = &rest[at..];
        if let Some(after) = tag.strip_prefix("<!--") {
            rest = after.split_once("-->").map_or("", |(_, r)| r);
            continue;
        }
        let begins = |c: char| c.is_ascii_alphabetic() || c == '/' || c == '!';
        if !tag[1..].starts_with(begins) {
            w.text("<");
            rest = &tag[1..];
            continue;
        }
        let Some(end) = tag_end(tag) else {
            // Cut off within a tag.
            rest = "";
            break;
        };
        let inside = tag[1..end].trim_end_matches('/').trim();
        rest = &tag[end + 1..];
        let (name, attributes) = inside
            .split_once(char::is_whitespace)
            .unwrap_or((inside, ""));
        let name = name.to_ascii_lowercase();
        if ["script", "style", "head"].contains(&name.as_str()) {
            let close = format!("</{name}");
            let found = rest.to_ascii_lowercase().find(&close);
            rest = found.map_or("", |i| &rest[i..]);
            continue;
        }
        w.tag(&name, attributes);
    }
    w.text(rest);
    w.done()
}

/// Where a tag ends: `>` within quotes does not.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in tag.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

#[derive(Default)]
struct Writer {
    out: String,
    /// The number of the next item in each list that is open; none in a list without numbers.
    lists: Vec<Option<usize>>,
    pre: bool,
    links: Vec<(usize, String)>,
    cells: usize,
    /// Nothing is behind the mark of a list's item yet.
    fresh: bool,
}

impl Writer {
    fn text(&mut self, text: &str) {
        let text = entities(text);
        if self.pre {
            self.out.push_str(&text);
            return;
        }
        for (i, word) in text.split(char::is_whitespace).enumerate() {
            let spaced = self.out.is_empty() || self.out.ends_with([' ', '\n']);
            if i > 0 && !spaced {
                self.out.push(' ');
            }
            self.out.push_str(word);
            self.fresh &= word.is_empty();
        }
    }

    fn lines(&mut self, n: usize) {
        if self.fresh {
            return;
        }
        let kept = self.out.trim_end_matches(' ').len();
        self.out.truncate(kept);
        if self.out.is_empty() {
            return;
        }
        let there = self.out.len() - self.out.trim_end_matches('\n').len();
        for _ in there..n {
            self.out.push('\n');
        }
    }

    /// A mark around words. Spaces belong outside it.
    fn mark(&mut self, mark: &str, open: bool) {
        if self.pre {
            return;
        }
        if open {
            self.out.push_str(mark);
            return;
        }
        // Nothing was in it.
        if self.out.ends_with(mark) {
            let kept = self.out.len() - mark.len();
            self.out.truncate(kept);
            return;
        }
        let kept = self.out.trim_end_matches(' ').len();
        let space = kept < self.out.len();
        self.out.truncate(kept);
        self.out.push_str(mark);
        if space {
            self.out.push(' ');
        }
    }

    fn tag(&mut self, tag: &str, attributes: &str) {
        let (name, open) = tag.strip_prefix('/').map_or((tag, true), |n| (n, false));
        // Within a list, paragraphs are only lines.
        let apart = if self.lists.is_empty() { 2 } else { 1 };
        match name {
            "br" => self.out.push('\n'),
            "p" | "blockquote" | "table" => self.lines(apart),
            "div" | "tr" => {
                self.lines(1);
                self.cells = 0;
            }
            "td" | "th" if open => {
                if self.cells > 0 {
                    self.out.push_str(" | ");
                }
                self.cells += 1;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.lines(2);
                if open {
                    let level = name[1..].parse().unwrap_or(1);
                    self.out.push_str(&"#".repeat(level));
                    self.out.push(' ');
                }
            }
            "ul" | "ol" => {
                self.fresh = false;
                if open {
                    self.lines(apart);
                    self.lists.push((name == "ol").then_some(1));
                } else {
                    self.lists.pop();
                    self.lines(if self.lists.is_empty() { 2 } else { 1 });
                }
            }
            "li" if open => {
                self.fresh = false;
                self.lines(1);
                let deep = self.lists.len().saturating_sub(1);
                self.out.push_str(&"  ".repeat(deep));
                match self.lists.last_mut() {
                    Some(Some(n)) => {
                        self.out.push_str(&format!("{n}. "));
                        *n += 1;
                    }
                    _ => self.out.push_str("- "),
                }
                self.fresh = true;
            }
            "b" | "strong" => self.mark("**", open),
            "i" | "em" => self.mark("*", open),
            "code" | "tt" => self.mark("`", open),
            "pre" => {
                if open {
                    self.lines(2);
                    self.out.push_str("```\n");
                } else {
                    self.lines(1);
                    self.out.push_str("```\n\n");
                }
                self.pre = open;
            }
            "a" if open => {
                let to = attribute(attributes, "href").unwrap_or_default();
                self.links.push((self.out.len(), to));
            }
            "a" => {
                if let Some((from, to)) = self.links.pop()
                    && hefest_core::model::ticket::on_the_web(&to)
                    && let Some(words) = self.out.get(from..).map(str::to_string)
                    && !words.trim().is_empty()
                    && words.trim() != to
                {
                    self.out.truncate(from);
                    self.out.push_str(&format!("[{}]({to})", words.trim()));
                }
            }
            "img" => {
                let about = attribute(attributes, "alt").filter(|a| !a.is_empty());
                self.text(&format!("[{}]", about.as_deref().unwrap_or("picture")));
            }
            _ => {}
        }
    }

    fn done(mut self) -> String {
        if self.pre {
            self.lines(1);
            self.out.push_str("```");
        }
        let mut out = String::new();
        for line in self.out.lines() {
            // At most one empty line, and none at the start.
            if line.trim().is_empty() && (out.is_empty() || out.ends_with("\n\n")) {
                continue;
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out.trim_end().into()
    }
}

fn attribute(all: &str, name: &str) -> Option<String> {
    let mut rest = all;
    while let Some((key, value)) = rest.split_once('=') {
        let value = value.trim_start();
        let (value, after) = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split_once(q).unwrap_or((&value[1..], "")),
            _ => value.split_once(char::is_whitespace).unwrap_or((value, "")),
        };
        let key = key.split_whitespace().last().unwrap_or_default();
        if key.eq_ignore_ascii_case(name) {
            return Some(entities(value));
        }
        rest = after;
    }
    None
}

fn entities(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let from = &rest[at + 1..];
        let known = from.split_once(';').and_then(|(name, after)| {
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                "ndash" => '–',
                "mdash" => '—',
                "hellip" => '…',
                "bull" => '•',
                "rsquo" => '’',
                "lsquo" => '‘',
                "rdquo" => '”',
                "ldquo" => '“',
                _ => {
                    let n = name.strip_prefix('#')?;
                    let n = match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(if n == 160 { 32 } else { n })?
                }
            };
            Some((c, after))
        });
        match known {
            Some((c, after)) => {
                out.push(c);
                rest = after;
            }
            None => {
                out.push('&');
                rest = from;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text of a field that is HTML, if it is nothing but lines: then it can be changed and written
/// again with `from_text`, and nothing is lost.
pub fn plain(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        let tag = &rest[at..];
        let end = tag.find('>')?;
        let name = tag[1..end].trim_matches(['/', ' ']).to_ascii_lowercase();
        if !["p", "div", "br", "span"].contains(&name.as_str()) {
            return None;
        }
        rest = &tag[end + 1..];
    }
    // Without a tag it may as well be Markdown, whose signs would be taken for letters.
    let signs = |c: char| "*#`[_|>".contains(c) || c == '\n';
    if !html.contains('<') && html.contains(signs) {
        return None;
    }
    Some(to_markdown(html))
}

/// What the user typed, for a field that is HTML.
pub fn from_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace("\r\n", "\n")
        .replace('\n', "<br>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_editors_write_can_be_read() {
        let html = "<div>The <b>cart </b>is empty &amp; sad.</div><p>Steps:</p>\
            <ol><li>Sign in<ul><li>as <i>anyone</i></li></ul></li><li><p>Look</p></li></ol>\
            <pre><code>let a = 1 &lt; 2;\n  b</code></pre>\
            <p>See <a title=\"a>b\" href='https://a.example/x?a=1&amp;b=2'>the log</a><br/>\
            <a href=\"javascript:alert(1)\">bad</a> <img src=x alt=\"Screen\"></p>\
            <script>alert(1)</script><table><tr><td>a</td><td>b</td></tr></table>";
        let expected = "The **cart** is empty & sad.\n\nSteps:\n\n1. Sign in\n  - as *anyone*\n\
            2. Look\n\n```\nlet a = 1 < 2;\n  b\n```\n\n\
            See [the log](https://a.example/x?a=1&b=2)\nbad [Screen]\n\na | b";
        assert_eq!(to_markdown(html), expected);
    }

    #[test]
    fn only_what_is_nothing_but_lines_can_be_changed() {
        let html = "<div>It is empty &amp; sad.<br>Since 5 &lt; 6</div>";
        let text = plain(html).unwrap_or_default();
        assert_eq!(text, "It is empty & sad.\nSince 5 < 6");
        assert_eq!(plain(&from_text(&text)).as_ref(), Some(&text));
        assert_eq!(plain("").as_deref(), Some(""));
        for lost in [
            "<div><b>bold</b></div>",
            "<span style=\"color:red\">x</span>",
            "<ol><li>a</li></ol>",
            "# A title\n",
            "a <",
        ] {
            assert_eq!(plain(lost), None, "{lost}");
        }
    }

    #[test]
    fn anything_else_stays_text() {
        assert_eq!(
            to_markdown("if a < b && c > d\nthen"),
            "if a < b && c > d\nthen"
        );
        for odd in [
            "<p>cut <b",
            "</",
            "<p>&#xffffffff; &;</p>",
            "<a href=",
            "</li></ul>é",
        ] {
            to_markdown(odd);
        }
        assert_eq!(from_text("a < b\nc"), "a &lt; b<br>c");
    }
}
