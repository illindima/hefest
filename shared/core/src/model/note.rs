//! A note: a Markdown file with a small YAML front-matter.
//!
//! ```markdown
//! ---
//! id: use-thiserror
//! type: convention
//! tags: [errors, rust]
//! confidence: high
//! created: 2026-12-03
//! links: [src/error.rs, note:error-codes]
//! review_by: 2027-06-01
//! ---
//! # Library crates use thiserror
//!
//! Binaries use anyhow; libraries define their errors with thiserror.
//! ```
//!
//! Only the front-matter keys below are understood. Values are scalars or lists
//! (`[a, b]` or one `- item` per line); anything else is kept as it is and ignored.

use std::path::{Path, PathBuf};

/// Where a note lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// `<workspace>/.hefest/brain/`: committed with the code.
    Repo,
    /// `<data>/brain/`: on this machine, for every project.
    Global,
    /// `<data>/brain/inbox/`: proposed (by agents, distillation); not used until approved.
    Inbox,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::Repo => "repo",
            Scope::Global => "global",
            Scope::Inbox => "inbox",
        }
    }
}

/// What a note is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Something decided, and why.
    Decision,
    /// How things are done here.
    Convention,
    /// A trap, and how to avoid it.
    Gotcha,
    /// Steps to do something.
    Howto,
    /// A fact worth knowing (where things are, what talks to what).
    Fact,
    Note,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Decision,
        Kind::Convention,
        Kind::Gotcha,
        Kind::Howto,
        Kind::Fact,
        Kind::Note,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Decision => "decision",
            Kind::Convention => "convention",
            Kind::Gotcha => "gotcha",
            Kind::Howto => "howto",
            Kind::Fact => "fact",
            Kind::Note => "note",
        }
    }

    pub fn parse(s: &str) -> Kind {
        let s = s.trim().to_lowercase();
        Kind::ALL
            .into_iter()
            .find(|k| k.label() == s || format!("{}s", k.label()) == s)
            .unwrap_or(Kind::Note)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: String,
    pub kind: Kind,
    pub scope: Scope,
    pub tags: Vec<String>,
    /// `low`, `medium` or `high`.
    pub confidence: String,
    pub author: Option<String>,
    /// `YYYY-MM-DD`.
    pub created: Option<String>,
    pub updated: Option<String>,
    /// Where it came from (a session, a workflow run, a URL).
    pub source: Option<String>,
    /// Files (`path`, `path:line`, `path:line@commit`, `path#symbol`) and other notes
    /// (`note:<id>`).
    pub links: Vec<String>,
    pub review_by: Option<String>,
    pub expires: Option<String>,
    /// The Markdown after the front-matter.
    pub body: String,
    /// The file (empty for notes not saved yet).
    pub path: PathBuf,
}

impl Note {
    pub fn new(id: &str, kind: Kind, scope: Scope, title: &str, body: &str) -> Note {
        let body = if body.trim_start().starts_with("# ") {
            body.to_string()
        } else {
            format!("# {}\n\n{}", title.trim(), body.trim())
        };
        Note {
            id: id.to_string(),
            kind,
            scope,
            tags: Vec::new(),
            confidence: "medium".into(),
            author: None,
            created: None,
            updated: None,
            source: None,
            links: Vec::new(),
            review_by: None,
            expires: None,
            body: ensure_newline(body),
            path: PathBuf::new(),
        }
    }

    /// The first `# heading`, else the id.
    pub fn title(&self) -> &str {
        self.body
            .lines()
            .find_map(|l| l.strip_prefix("# "))
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(&self.id)
    }

    /// The body without its title line.
    pub fn text(&self) -> &str {
        let b = self.body.trim_start();
        match b.strip_prefix("# ") {
            Some(rest) => rest.split_once('\n').map_or("", |(_, r)| r).trim(),
            None => b.trim(),
        }
    }

    /// Links to other notes.
    pub fn note_links(&self) -> impl Iterator<Item = &str> {
        let wiki = wiki_links(&self.body);
        self.links
            .iter()
            .filter_map(|l| l.strip_prefix("note:"))
            .chain(wiki)
    }

    /// Links to files: (path, line, commit).
    pub fn file_links(&self) -> Vec<FileLink> {
        self.links
            .iter()
            .filter(|l| !l.starts_with("note:") && !l.contains("://"))
            .map(|l| FileLink::parse(l))
            .collect()
    }

    pub fn parse(text: &str, scope: Scope, path: &Path) -> Note {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (front, body) = split_front_matter(text);
        let mut note = Note {
            id: stem,
            kind: Kind::Note,
            scope,
            tags: Vec::new(),
            confidence: "medium".into(),
            author: None,
            created: None,
            updated: None,
            source: None,
            links: Vec::new(),
            review_by: None,
            expires: None,
            body: body.to_string(),
            path: path.to_path_buf(),
        };
        // The folder names the type when the front-matter does not.
        if let Some(dir) = path.parent().and_then(|d| d.file_name()) {
            note.kind = Kind::parse(&dir.to_string_lossy());
        }
        for (key, value) in parse_yaml(front) {
            let one = || match &value {
                Value::One(s) => Some(s.clone()).filter(|s| !s.is_empty()),
                Value::Many(v) => v.first().cloned(),
            };
            let many = || match &value {
                Value::One(s) if s.is_empty() => Vec::new(),
                Value::One(s) => vec![s.clone()],
                Value::Many(v) => v.clone(),
            };
            match key.as_str() {
                "id" => {
                    if let Some(id) = one() {
                        note.id = id;
                    }
                }
                "type" | "kind" => note.kind = Kind::parse(&one().unwrap_or_default()),
                "tags" => note.tags = many(),
                "confidence" => note.confidence = one().unwrap_or_else(|| "medium".into()),
                "author" => note.author = one(),
                "created" => note.created = one(),
                "updated" => note.updated = one(),
                "source" => note.source = one(),
                "links" => note.links = many(),
                "review_by" => note.review_by = one(),
                "expires" => note.expires = one(),
                _ => {}
            }
        }
        note
    }

    pub fn to_markdown(&self) -> String {
        let mut out = String::from("---\n");
        let mut kv = |k: &str, v: &str| {
            out.push_str(k);
            out.push_str(": ");
            out.push_str(&yaml_scalar(v));
            out.push('\n');
        };
        kv("id", &self.id);
        kv("type", self.kind.label());
        if !self.tags.is_empty() {
            out.push_str(&format!("tags: {}\n", yaml_list(&self.tags)));
        }
        let mut kv = |k: &str, v: &Option<String>| {
            if let Some(v) = v {
                out.push_str(&format!("{k}: {}\n", yaml_scalar(v)));
            }
        };
        kv("confidence", &Some(self.confidence.clone()));
        kv("author", &self.author);
        kv("created", &self.created);
        kv("updated", &self.updated);
        kv("source", &self.source);
        if !self.links.is_empty() {
            out.push_str(&format!("links: {}\n", yaml_list(&self.links)));
        }
        let mut kv = |k: &str, v: &Option<String>| {
            if let Some(v) = v {
                out.push_str(&format!("{k}: {}\n", yaml_scalar(v)));
            }
        };
        kv("review_by", &self.review_by);
        kv("expires", &self.expires);
        out.push_str("---\n");
        out.push_str(&self.body);
        ensure_newline(out)
    }
}

/// `[[id]]` links in Markdown (ids: letters, digits, `-`, `_`).
fn wiki_links(body: &str) -> impl Iterator<Item = &str> {
    body.match_indices("[[").filter_map(move |(i, _)| {
        let rest = &body[i + 2..];
        let end = rest.find("]]")?;
        let id = &rest[..end];
        (!id.is_empty()
            && id
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_'))
        .then_some(id)
    })
}

/// A link to a file: `path`, `path:line`, `path:line@commit` or `path#symbol`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLink {
    pub path: String,
    pub line: Option<usize>,
    pub commit: Option<String>,
    pub symbol: Option<String>,
}

impl FileLink {
    pub fn parse(s: &str) -> FileLink {
        let (rest, commit) = match s.rsplit_once('@') {
            Some((r, c)) if !c.is_empty() && c.chars().all(|c| c.is_ascii_hexdigit()) => {
                (r, Some(c.to_string()))
            }
            _ => (s, None),
        };
        let (rest, symbol) = match rest.split_once('#') {
            Some((r, sym)) => (r, Some(sym.to_string())),
            None => (rest, None),
        };
        let (path, line) = match rest.rsplit_once(':') {
            Some((p, l)) if l.parse::<usize>().is_ok() => (p, l.parse().ok()),
            _ => (rest, None),
        };
        FileLink {
            path: path.trim().to_string(),
            line,
            commit,
            symbol,
        }
    }
}

pub(super) fn ensure_newline(mut s: String) -> String {
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

pub(super) fn split_front_matter(text: &str) -> (&str, &str) {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = t
        .strip_prefix("---\n")
        .or_else(|| t.strip_prefix("---\r\n"))
    else {
        return ("", t);
    };
    for marker in ["\n---\n", "\n---\r\n"] {
        if let Some(end) = rest.find(marker) {
            return (&rest[..end], &rest[end + marker.len()..]);
        }
    }
    if let Some(front) = rest.strip_suffix("\n---") {
        return (front, "");
    }
    ("", t)
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Value {
    One(String),
    Many(Vec<String>),
}

/// `key: value`, `key: [a, b]`, and `key:` followed by `- item` lines.
pub(super) fn parse_yaml(front: &str) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    for line in front.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| (trimmed == "-").then_some(""))
        {
            if let Some((_, v)) = out.last_mut() {
                let item = unquote(item.trim());
                match v {
                    Value::Many(list) => list.push(item),
                    Value::One(s) if s.is_empty() => *v = Value::Many(vec![item]),
                    Value::One(_) => {}
                }
            }
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let value = if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            Value::Many(
                split_list(inner)
                    .into_iter()
                    .map(|s| unquote(s.trim()))
                    .filter(|s| !s.is_empty())
                    .collect(),
            )
        } else {
            Value::One(unquote(value))
        };
        out.push((key.trim().to_string(), value));
    }
    out
}

/// Splits on commas outside quotes.
fn split_list(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut quote = None;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, ',') => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        let inner = &s[1..s.len() - 1];
        if s.starts_with('"') {
            return inner.replace("\\\"", "\"").replace("\\\\", "\\");
        }
        return inner.replace("''", "'");
    }
    s.to_string()
}

pub(super) fn yaml_scalar(s: &str) -> String {
    let plain = !s.is_empty()
        && !s.starts_with(|c: char| "[]{}#&*!|>'\"%@`-?:,".contains(c) || c.is_whitespace())
        && !s.ends_with(char::is_whitespace)
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.contains('\n');
    if plain {
        s.to_string()
    } else {
        format!(
            "\"{}\"",
            s.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', " ")
        )
    }
}

pub(super) fn yaml_list(items: &[String]) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|i| {
            let s = yaml_scalar(i);
            if s.contains(',') && !s.starts_with('"') {
                format!("\"{s}\"")
            } else {
                s
            }
        })
        .collect();
    format!("[{}]", parts.join(", "))
}

/// A file name for `title`: lowercase words joined by `-`.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 60 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "note".into() } else { out }
}

/// Days since 1970-01-01 to `YYYY-MM-DD` (proleptic Gregorian).
pub fn civil(days: i64) -> String {
    // Howard Hinnant's days_from_civil, inverted.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// `YYYY-MM-DD` to days since 1970-01-01.
pub fn days(date: &str) -> Option<i64> {
    let mut it = date.trim().get(..10)?.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// What a new note is called, and its kind if that is in front: `gotcha: the clock is late`.
pub fn parse_new(text: &str) -> (Kind, String) {
    if let Some((kind, title)) = text.split_once(':') {
        let kind = kind.trim().to_lowercase();
        if let Some(kind) = Kind::ALL.into_iter().find(|k| k.label() == kind) {
            return (kind, title.trim().to_string());
        }
    }
    (Kind::Note, text.trim().to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn round_trips_front_matter() {
        let text = "---\nid: use-thiserror\ntype: convention\ntags: [errors, \"rust, libs\"]\n\
                    confidence: high\nlinks:\n  - crates/core/src/error.rs:12@abc123\n  - note:error-codes\n\
                    review_by: 2027-06-01\nunknown: kept\n---\n# Library crates use thiserror\n\n\
                    Binaries use anyhow. See [[panics]].\n";
        let n = Note::parse(
            text,
            Scope::Repo,
            Path::new("/x/.hefest/brain/convention/use-thiserror.md"),
        );
        assert_eq!(n.id, "use-thiserror");
        assert_eq!(n.kind, Kind::Convention);
        assert_eq!(n.tags, ["errors", "rust, libs"]);
        assert_eq!(n.confidence, "high");
        assert_eq!(n.title(), "Library crates use thiserror");
        assert_eq!(n.text(), "Binaries use anyhow. See [[panics]].");
        assert_eq!(
            n.note_links().collect::<Vec<_>>(),
            ["error-codes", "panics"]
        );
        assert_eq!(
            n.file_links(),
            [FileLink {
                path: "crates/core/src/error.rs".into(),
                line: Some(12),
                commit: Some("abc123".into()),
                symbol: None
            }]
        );
        let again = Note::parse(&n.to_markdown(), Scope::Repo, &n.path);
        assert_eq!(again, n);
    }

    #[test]
    fn plain_markdown_is_a_note_named_after_its_file() {
        let n = Note::parse(
            "Just text.\n",
            Scope::Global,
            Path::new("/d/brain/gotchas/ci-cache.md"),
        );
        assert_eq!(n.id, "ci-cache");
        assert_eq!(n.kind, Kind::Gotcha, "the folder names the type");
        assert_eq!(n.title(), "ci-cache");
        assert_eq!(n.text(), "Just text.");
        let made = Note::new("x", Kind::Fact, Scope::Repo, "A title: with colon", "Body");
        let back = Note::parse(&made.to_markdown(), Scope::Repo, Path::new("x.md"));
        assert_eq!(back.title(), "A title: with colon");
        assert_eq!(back.created, made.created);
    }

    #[test]
    fn reads_windows_line_ends_and_a_bom() {
        let text =
            "\u{feff}---\r\nid: x\r\ntype: fact\r\ntags: [a, b]\r\n---\r\n# Title\r\n\r\nBody.\r\n";
        let n = Note::parse(text, Scope::Repo, Path::new("x.md"));
        assert_eq!(n.kind, Kind::Fact);
        assert_eq!(n.tags, ["a", "b"]);
        assert_eq!(n.title(), "Title");
        assert_eq!(n.text(), "Body.");
    }

    #[test]
    fn dates_and_slugs() {
        assert_eq!(civil(0), "1970-01-01");
        assert_eq!(days("2026-12-03"), Some(20_790));
        assert_eq!(civil(20_790), "2026-12-03");
        assert_eq!(days("2024-02-29").map(civil).as_deref(), Some("2024-02-29"));
        assert_eq!(days("nope"), None);
        assert_eq!(
            slug("Use thiserror, not anyhow!"),
            "use-thiserror-not-anyhow"
        );
        assert_eq!(slug("!!!"), "note");
        assert_eq!(
            FileLink::parse("src/a.rs#Parser").symbol.as_deref(),
            Some("Parser")
        );
        assert_eq!(FileLink::parse("C:/x/a.rs").path, "C:/x/a.rs");
    }

    #[test]
    fn a_new_note_may_name_its_kind() {
        assert_eq!(
            parse_new("Gotcha: No clock"),
            (Kind::Gotcha, "No clock".into())
        );
        assert_eq!(
            parse_new("API: how it works"),
            (Kind::Note, "API: how it works".into())
        );
        assert_eq!(parse_new(" plain "), (Kind::Note, "plain".into()));
    }
}
