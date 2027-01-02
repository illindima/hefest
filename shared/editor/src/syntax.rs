//! Syntax highlighting with tree-sitter.
//!
//! - Parsing happens on a background worker thread, incrementally: the worker keeps one
//!   tree per document and applies the edits recorded since its last parse.
//! - The UI keeps a copy of the latest tree, applies the same edits to it immediately (so
//!   highlights stay aligned while a reparse is in flight) and runs the highlight query
//!   only over the visible byte range.
//! - Files above [`MAX_HIGHLIGHT_BYTES`] are not parsed, which keeps memory and latency
//!   bounded for very large files.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;

use ropey::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{
    InputEdit, Language, Node, Parser, Query, QueryCursor, Range, TextProvider, Tree,
};

use crate::document::DocId;

/// Files larger than this are shown without syntax highlighting.
pub const MAX_HIGHLIGHT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    JavaScript,
    TypeScript,
    Tsx,
    Python,
    Go,
    Json,
    Toml,
    Yaml,
    Markdown,
    C,
    Cpp,
    CSharp,
    Java,
    Kotlin,
    Swift,
    Scala,
    Ruby,
    Php,
    Lua,
    Bash,
    PowerShell,
    Html,
    Css,
    Xml,
    Sql,
    Elixir,
    Erlang,
    Haskell,
    Zig,
    Dart,
    R,
    Julia,
    Nix,
    Hcl,
    Proto,
    Make,
    /// Vue single-file components, with their script and style highlighted inside.
    Vue,
}

impl Lang {
    pub const ALL: [Lang; 38] = [
        Lang::Rust,
        Lang::JavaScript,
        Lang::TypeScript,
        Lang::Tsx,
        Lang::Python,
        Lang::Go,
        Lang::Json,
        Lang::Toml,
        Lang::Yaml,
        Lang::Markdown,
        Lang::C,
        Lang::Cpp,
        Lang::CSharp,
        Lang::Java,
        Lang::Kotlin,
        Lang::Swift,
        Lang::Scala,
        Lang::Ruby,
        Lang::Php,
        Lang::Lua,
        Lang::Bash,
        Lang::PowerShell,
        Lang::Html,
        Lang::Css,
        Lang::Xml,
        Lang::Sql,
        Lang::Elixir,
        Lang::Erlang,
        Lang::Haskell,
        Lang::Zig,
        Lang::Dart,
        Lang::R,
        Lang::Julia,
        Lang::Nix,
        Lang::Hcl,
        Lang::Proto,
        Lang::Make,
        Lang::Vue,
    ];

    pub fn detect(path: &Path) -> Option<Lang> {
        let name = path.file_name()?.to_str()?;
        match name {
            "Cargo.lock" | "Pipfile" | "uv.lock" | "poetry.lock" => return Some(Lang::Toml),
            ".prettierrc" | ".eslintrc" | "tsconfig.json" => return Some(Lang::Json),
            "Gemfile" => return Some(Lang::Ruby),
            "Rakefile" => return Some(Lang::Ruby),
            "Podfile" => return Some(Lang::Ruby),
            "Brewfile" => return Some(Lang::Ruby),
            "Vagrantfile" => return Some(Lang::Ruby),
            "Guardfile" => return Some(Lang::Ruby),
            ".bashrc" => return Some(Lang::Bash),
            ".bash_profile" => return Some(Lang::Bash),
            ".profile" => return Some(Lang::Bash),
            ".zshrc" => return Some(Lang::Bash),
            ".zshenv" => return Some(Lang::Bash),
            ".zprofile" => return Some(Lang::Bash),
            "PKGBUILD" => return Some(Lang::Bash),
            ".envrc" => return Some(Lang::Bash),
            "mix.lock" => return Some(Lang::Elixir),
            "rebar.config" => return Some(Lang::Erlang),
            ".Rprofile" => return Some(Lang::R),
            "Makefile" => return Some(Lang::Make),
            "makefile" => return Some(Lang::Make),
            "GNUmakefile" => return Some(Lang::Make),
            _ => {}
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "rs" => Lang::Rust,
            "js" | "mjs" | "cjs" | "jsx" => Lang::JavaScript,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "py" | "pyi" | "pyw" => Lang::Python,
            "go" => Lang::Go,
            "json" | "jsonc" | "json5" | "geojson" => Lang::Json,
            "toml" => Lang::Toml,
            "yaml" | "yml" => Lang::Yaml,
            "md" | "markdown" | "mdx" => Lang::Markdown,
            "c" | "h" => Lang::C,
            "cc" | "cpp" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "h++" | "ipp" | "tpp" | "cu"
            | "cuh" | "ino" => Lang::Cpp,
            "cs" | "csx" => Lang::CSharp,
            "java" => Lang::Java,
            "kt" | "kts" => Lang::Kotlin,
            "swift" => Lang::Swift,
            "scala" | "sc" | "sbt" => Lang::Scala,
            "rb" | "rake" | "gemspec" | "ru" => Lang::Ruby,
            "php" | "phtml" | "php8" => Lang::Php,
            "lua" | "luau" | "rockspec" => Lang::Lua,
            "sh" | "bash" | "zsh" | "ksh" | "bats" | "command" => Lang::Bash,
            "ps1" | "psm1" | "psd1" => Lang::PowerShell,
            "html" | "htm" | "xhtml" | "cshtml" | "razor" => Lang::Html,
            "css" | "pcss" | "postcss" => Lang::Css,
            "xml" | "svg" | "xsd" | "xsl" | "xslt" | "plist" | "csproj" | "fsproj" | "vbproj"
            | "slnx" | "props" | "targets" | "resx" | "xaml" | "pom" => Lang::Xml,
            "sql" | "psql" | "pgsql" | "mysql" => Lang::Sql,
            "ex" | "exs" => Lang::Elixir,
            "erl" | "hrl" | "escript" => Lang::Erlang,
            "hs" => Lang::Haskell,
            "zig" | "zon" => Lang::Zig,
            "dart" => Lang::Dart,
            "r" | "rprofile" => Lang::R,
            "jl" => Lang::Julia,
            "nix" => Lang::Nix,
            "hcl" | "tf" | "tfvars" | "nomad" => Lang::Hcl,
            "proto" => Lang::Proto,
            "mk" | "mak" | "make" => Lang::Make,
            "vue" => Lang::Vue,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Rust => "Rust",
            Lang::JavaScript => "JavaScript",
            Lang::TypeScript => "TypeScript",
            Lang::Tsx => "TSX",
            Lang::Python => "Python",
            Lang::Go => "Go",
            Lang::Json => "JSON",
            Lang::Toml => "TOML",
            Lang::Yaml => "YAML",
            Lang::Markdown => "Markdown",
            Lang::C => "C",
            Lang::Cpp => "C++",
            Lang::CSharp => "C#",
            Lang::Java => "Java",
            Lang::Kotlin => "Kotlin",
            Lang::Swift => "Swift",
            Lang::Scala => "Scala",
            Lang::Ruby => "Ruby",
            Lang::Php => "PHP",
            Lang::Lua => "Lua",
            Lang::Bash => "Shell",
            Lang::PowerShell => "PowerShell",
            Lang::Html => "HTML",
            Lang::Css => "CSS",
            Lang::Xml => "XML",
            Lang::Sql => "SQL",
            Lang::Elixir => "Elixir",
            Lang::Erlang => "Erlang",
            Lang::Haskell => "Haskell",
            Lang::Zig => "Zig",
            Lang::Dart => "Dart",
            Lang::R => "R",
            Lang::Julia => "Julia",
            Lang::Nix => "Nix",
            Lang::Hcl => "HCL",
            Lang::Proto => "Protocol Buffers",
            Lang::Make => "Makefile",
            Lang::Vue => "Vue",
        }
    }

    pub(crate) fn language(self) -> Language {
        match self {
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
            Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Lang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            Lang::Go => tree_sitter_go::LANGUAGE.into(),
            Lang::Json => tree_sitter_json::LANGUAGE.into(),
            Lang::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
            Lang::Yaml => tree_sitter_yaml::LANGUAGE.into(),
            Lang::Markdown => tree_sitter_md::LANGUAGE.into(),
            Lang::C => tree_sitter_c::LANGUAGE.into(),
            Lang::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Lang::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Lang::Java => tree_sitter_java::LANGUAGE.into(),
            Lang::Kotlin => tree_sitter_kotlin_ng::LANGUAGE.into(),
            Lang::Swift => tree_sitter_swift::LANGUAGE.into(),
            Lang::Scala => tree_sitter_scala::LANGUAGE.into(),
            Lang::Ruby => tree_sitter_ruby::LANGUAGE.into(),
            Lang::Php => tree_sitter_php::LANGUAGE_PHP.into(),
            Lang::Lua => tree_sitter_lua::LANGUAGE.into(),
            Lang::Bash => tree_sitter_bash::LANGUAGE.into(),
            Lang::PowerShell => tree_sitter_powershell::LANGUAGE.into(),
            Lang::Html => tree_sitter_html::LANGUAGE.into(),
            Lang::Css => tree_sitter_css::LANGUAGE.into(),
            Lang::Xml => tree_sitter_xml::LANGUAGE_XML.into(),
            Lang::Sql => tree_sitter_sequel::LANGUAGE.into(),
            Lang::Elixir => tree_sitter_elixir::LANGUAGE.into(),
            Lang::Erlang => tree_sitter_erlang::LANGUAGE.into(),
            Lang::Haskell => tree_sitter_haskell::LANGUAGE.into(),
            Lang::Zig => tree_sitter_zig::LANGUAGE.into(),
            Lang::Dart => tree_sitter_dart::LANGUAGE.into(),
            Lang::R => tree_sitter_r::LANGUAGE.into(),
            Lang::Julia => tree_sitter_julia::LANGUAGE.into(),
            Lang::Nix => tree_sitter_nix::LANGUAGE.into(),
            Lang::Hcl => tree_sitter_hcl::LANGUAGE.into(),
            Lang::Proto => tree_sitter_proto::LANGUAGE.into(),
            Lang::Make => tree_sitter_make::LANGUAGE.into(),
            Lang::Vue => tree_sitter_vue_next::LANGUAGE.into(),
        }
    }

    /// Highlight query sources, most specific first. TypeScript builds on the JavaScript
    /// query, like editors that support "inherits".
    fn query_sources(self) -> Vec<&'static str> {
        match self {
            Lang::Rust => vec![tree_sitter_rust::HIGHLIGHTS_QUERY],
            Lang::JavaScript => vec![
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            ],
            Lang::TypeScript => vec![
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY,
            ],
            Lang::Tsx => vec![
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            ],
            Lang::Python => vec![tree_sitter_python::HIGHLIGHTS_QUERY],
            Lang::Go => vec![tree_sitter_go::HIGHLIGHTS_QUERY],
            Lang::Json => vec![tree_sitter_json::HIGHLIGHTS_QUERY],
            Lang::Toml => vec![tree_sitter_toml_ng::HIGHLIGHTS_QUERY],
            Lang::Yaml => vec![include_str!("../queries/yaml.scm")],
            Lang::Markdown => vec![tree_sitter_md::HIGHLIGHT_QUERY_BLOCK],
            Lang::C => vec![tree_sitter_c::HIGHLIGHT_QUERY],
            Lang::Cpp => vec![
                tree_sitter_cpp::HIGHLIGHT_QUERY,
                tree_sitter_c::HIGHLIGHT_QUERY,
            ],
            Lang::CSharp => vec![tree_sitter_c_sharp::HIGHLIGHTS_QUERY],
            Lang::Java => vec![tree_sitter_java::HIGHLIGHTS_QUERY],
            Lang::Kotlin => vec![include_str!("../queries/kotlin.scm")],
            Lang::Swift => vec![tree_sitter_swift::HIGHLIGHTS_QUERY],
            Lang::Scala => vec![tree_sitter_scala::HIGHLIGHTS_QUERY],
            Lang::Ruby => vec![tree_sitter_ruby::HIGHLIGHTS_QUERY],
            Lang::Php => vec![tree_sitter_php::HIGHLIGHTS_QUERY],
            Lang::Lua => vec![tree_sitter_lua::HIGHLIGHTS_QUERY],
            Lang::Bash => vec![tree_sitter_bash::HIGHLIGHT_QUERY],
            Lang::PowerShell => vec![tree_sitter_powershell::HIGHLIGHTS_QUERY],
            Lang::Html => vec![tree_sitter_html::HIGHLIGHTS_QUERY],
            Lang::Css => vec![tree_sitter_css::HIGHLIGHTS_QUERY],
            Lang::Xml => vec![tree_sitter_xml::XML_HIGHLIGHT_QUERY],
            Lang::Sql => vec![tree_sitter_sequel::HIGHLIGHTS_QUERY],
            Lang::Elixir => vec![tree_sitter_elixir::HIGHLIGHTS_QUERY],
            Lang::Erlang => vec![tree_sitter_erlang::HIGHLIGHTS_QUERY],
            Lang::Haskell => vec![tree_sitter_haskell::HIGHLIGHTS_QUERY],
            Lang::Zig => vec![tree_sitter_zig::HIGHLIGHTS_QUERY],
            Lang::Dart => vec![tree_sitter_dart::HIGHLIGHTS_QUERY],
            Lang::R => vec![tree_sitter_r::HIGHLIGHTS_QUERY],
            Lang::Julia => vec![include_str!("../queries/julia.scm")],
            Lang::Nix => vec![tree_sitter_nix::HIGHLIGHTS_QUERY],
            Lang::Hcl => vec![include_str!("../queries/hcl.scm")],
            Lang::Proto => vec![tree_sitter_proto::HIGHLIGHTS_QUERY],
            Lang::Make => vec![tree_sitter_make::HIGHLIGHTS_QUERY],
            Lang::Vue => vec![include_str!("../queries/vue.scm")],
        }
    }

    /// The language an embedded block names (`lang="ts"`, `javascript`, …).
    pub fn from_name(name: &str) -> Option<Lang> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "js" | "javascript" | "jsx" | "mjs" => Lang::JavaScript,
            "ts" | "typescript" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "css" | "scss" | "less" | "postcss" | "sass" => Lang::Css,
            "html" => Lang::Html,
            "json" => Lang::Json,
            _ => return None,
        })
    }

    /// The query that finds code of other languages inside this one.
    fn injection_source(self) -> Option<&'static str> {
        match self {
            Lang::Vue | Lang::Html => Some(include_str!("../queries/vue_injections.scm")),
            _ => None,
        }
    }

    /// The compiled configuration, built once per process and shared.
    pub fn config(self) -> Option<Arc<LangConfig>> {
        static CONFIGS: OnceLock<std::sync::Mutex<HashMap<Lang, Option<Arc<LangConfig>>>>> =
            OnceLock::new();
        let map = CONFIGS.get_or_init(Default::default);
        let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(self)
            .or_insert_with(|| LangConfig::build(self).map(Arc::new))
            .clone()
    }
}

/// What a highlighted span is, independent of colors (the theme maps these).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hl {
    Keyword,
    Function,
    Type,
    Constructor,
    String,
    Escape,
    Number,
    Constant,
    Comment,
    VariableBuiltin,
    Property,
    Operator,
    Punctuation,
    Attribute,
    Tag,
    Label,
    Module,
    Heading,
    Literal,
    Link,
    Emphasis,
}

impl Hl {
    /// Of two that fit the same place, whether the first is the one that says less. Some
    /// grammars name what is special first, others last: a method is a property too, and a
    /// number in SQL any literal.
    fn yields_to(self, other: Hl) -> bool {
        match self {
            Hl::String => other != Hl::String,
            Hl::Property => other == Hl::Function,
            Hl::Function => other == Hl::Keyword,
            _ => false,
        }
    }

    /// Maps a capture name such as `function.method.builtin` to a highlight kind.
    pub fn from_capture(name: &str) -> Option<Hl> {
        const TABLE: &[(&str, Hl)] = &[
            ("keyword", Hl::Keyword),
            ("conditional", Hl::Keyword),
            ("repeat", Hl::Keyword),
            ("include", Hl::Keyword),
            ("exception", Hl::Keyword),
            ("storageclass", Hl::Keyword),
            ("function", Hl::Function),
            ("method", Hl::Function),
            ("type", Hl::Type),
            ("constructor", Hl::Constructor),
            ("string.escape", Hl::Escape),
            ("escape", Hl::Escape),
            ("string", Hl::String),
            ("character", Hl::String),
            ("number", Hl::Number),
            ("float", Hl::Number),
            ("boolean", Hl::Constant),
            ("constant", Hl::Constant),
            ("comment", Hl::Comment),
            ("variable.builtin", Hl::VariableBuiltin),
            ("property", Hl::Property),
            ("field", Hl::Property),
            ("operator", Hl::Operator),
            ("punctuation", Hl::Punctuation),
            ("attribute", Hl::Attribute),
            ("tag", Hl::Tag),
            ("label", Hl::Label),
            ("module", Hl::Module),
            ("namespace", Hl::Module),
            ("text.title", Hl::Heading),
            ("markup.heading", Hl::Heading),
            ("text.literal", Hl::Literal),
            ("markup.raw", Hl::Literal),
            ("text.uri", Hl::Link),
            ("text.reference", Hl::Link),
            ("markup.link", Hl::Link),
            ("text.emphasis", Hl::Emphasis),
            ("text.strong", Hl::Emphasis),
        ];
        TABLE
            .iter()
            .find(|(prefix, _)| {
                name == *prefix
                    || (name.starts_with(prefix)
                        && name.as_bytes().get(prefix.len()) == Some(&b'.'))
            })
            .map(|(_, hl)| *hl)
    }
}

#[derive(Debug)]
pub struct LangConfig {
    pub lang: Lang,
    language: Language,
    query: Query,
    /// Highlight kind per capture index.
    kinds: Vec<Option<Hl>>,
    /// Finds embedded code (`<script>` in Vue).
    injections: Option<Query>,
}

impl LangConfig {
    pub(crate) fn language(&self) -> &Language {
        &self.language
    }
}

impl LangConfig {
    fn build(lang: Lang) -> Option<LangConfig> {
        let language = lang.language();
        let sources = lang.query_sources();
        // Try the full inherited query first; fall back to the first source alone if a
        // grammar version mismatch makes a pattern invalid.
        let full = sources.join("\n");
        let query = match Query::new(&language, &full) {
            Ok(q) => q,
            Err(e) => {
                // Keep every part that is valid on its own (a base query written for another
                // grammar version may not be).
                tracing::warn!(
                    "{} highlight query failed ({e}); dropping invalid parts",
                    lang.name()
                );
                let valid: Vec<&str> = sources
                    .iter()
                    .copied()
                    .filter(|src| Query::new(&language, src).is_ok())
                    .collect();
                match Query::new(&language, &valid.join("\n")) {
                    Ok(q) if !valid.is_empty() => q,
                    _ => {
                        tracing::error!("{} highlight query invalid", lang.name());
                        return None;
                    }
                }
            }
        };
        let kinds = query
            .capture_names()
            .iter()
            .map(|n| Hl::from_capture(n))
            .collect();
        let injections = lang.injection_source().and_then(|src| {
            Query::new(&language, src)
                .map_err(|e| tracing::error!("{} injection query invalid: {e}", lang.name()))
                .ok()
        });
        Some(LangConfig {
            lang,
            language,
            query,
            kinds,
            injections,
        })
    }
}

/// Lets tree-sitter query predicates (`#match?`, `#eq?`) read node text from a rope.
pub(crate) struct RopeProvider<'a>(pub(crate) &'a Rope);

pub(crate) struct ChunksBytes<'a> {
    chunks: ropey::iter::Chunks<'a>,
}

impl<'a> Iterator for ChunksBytes<'a> {
    type Item = &'a [u8];
    fn next(&mut self) -> Option<Self::Item> {
        self.chunks.next().map(str::as_bytes)
    }
}

impl<'a> TextProvider<&'a [u8]> for RopeProvider<'a> {
    type I = ChunksBytes<'a>;
    fn text(&mut self, node: Node<'_>) -> Self::I {
        let len = self.0.len_bytes();
        let start = node.start_byte().min(len);
        let end = node.end_byte().min(len).max(start);
        ChunksBytes {
            chunks: self.0.byte_slice(start..end).chunks(),
        }
    }
}

/// A highlighted byte range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub hl: Hl,
}

/// Highlights `byte_range` of `rope` using `tree`. Spans are ordered so that painting them
/// in order gives the right result: outer spans first, more specific inner spans later.
/// For identical ranges only one is kept: the first pattern that fits, unless a later one says
/// more about it ([`Hl::yields_to`]).
pub fn highlight(
    rope: &Rope,
    tree: &Tree,
    config: &LangConfig,
    byte_range: std::ops::Range<usize>,
) -> Vec<Span> {
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(byte_range.clone());
    let mut raw: Vec<(usize, usize, usize, Hl)> = Vec::new();
    let mut captures = cursor.captures(&config.query, tree.root_node(), RopeProvider(rope));
    while let Some((m, idx)) = captures.next() {
        let cap = m.captures()[*idx];
        if let Some(hl) = config.kinds.get(cap.index as usize).copied().flatten() {
            let (s, e) = (cap.node.start_byte(), cap.node.end_byte());
            if e > byte_range.start && s < byte_range.end && s < e {
                raw.push((s, e, m.pattern_index, hl));
            }
        }
    }
    // Outer (longer) first, then pattern order.
    raw.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    raw.dedup_by(|b, a| {
        let same = a.0 == b.0 && a.1 == b.1;
        if same && a.3.yields_to(b.3) {
            a.3 = b.3;
        }
        same
    });
    raw.into_iter()
        .map(|(start, end, _, hl)| Span { start, end, hl })
        .collect()
}

/// Code of another language inside a document (`<script lang="ts">` in a Vue file),
/// parsed on its own: the tree covers only that code's byte ranges of the document.
#[derive(Debug, Clone)]
pub struct Injection {
    pub config: Arc<LangConfig>,
    pub tree: Tree,
}

/// The embedded code `tree` contains, by language: (language, byte ranges).
fn injected_ranges(config: &LangConfig, tree: &Tree, rope: &Rope) -> Vec<(Lang, Vec<Range>)> {
    let Some(query) = &config.injections else {
        return Vec::new();
    };
    let content = query.capture_index_for_name("injection.content");
    let named = query.capture_index_for_name("injection.language");
    // Per content node: its language, and whether the match named it explicitly.
    let mut found: Vec<(Range, Lang, bool)> = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), RopeProvider(rope));
    while let Some(m) = matches.next() {
        let Some(node) = m
            .captures()
            .iter()
            .find(|c| Some(c.index) == content)
            .map(|c| c.node)
        else {
            continue;
        };
        let explicit: Option<String> = m
            .captures()
            .iter()
            .find(|c| Some(c.index) == named)
            .map(|c| rope.byte_slice(c.node.byte_range()).to_string());
        let property = || -> Option<String> {
            query
                .property_settings(m.pattern_index)
                .iter()
                .find(|p| &*p.key == "injection.language")
                .and_then(|p| p.value.as_deref().map(str::to_string))
        };
        let Some(lang) = explicit
            .clone()
            .or_else(property)
            .and_then(|n: String| Lang::from_name(&n))
        else {
            continue;
        };
        let range = node.range();
        match found.iter_mut().find(|(r, _, _)| *r == range) {
            Some(slot) if explicit.is_some() && !slot.2 => *slot = (range, lang, true),
            Some(_) => {}
            None => found.push((range, lang, explicit.is_some())),
        }
    }
    let mut out: Vec<(Lang, Vec<Range>)> = Vec::new();
    for (range, lang, _) in found {
        if range.start_byte >= range.end_byte {
            continue;
        }
        match out.iter_mut().find(|(l, _)| *l == lang) {
            Some((_, ranges)) => ranges.push(range),
            None => out.push((lang, vec![range])),
        }
    }
    for (_, ranges) in &mut out {
        ranges.sort_by_key(|r| r.start_byte);
    }
    out
}

/// The expressions in a page, for the parser: Angular's, Vue's and those of others are close
/// enough to TypeScript. All else is blank, so that each stays where it is, and each is a
/// statement of its own: two of them are not one call.
fn expressions_alone(rope: &Rope) -> Option<Rope> {
    let text = rope.to_string();
    let found = crate::markup::expressions(&text);
    if found.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let blank = |out: &mut String, part: &str| {
        out.extend(part.bytes().map(|b| if b == b'\n' { '\n' } else { ' ' }));
    };
    let mut done = 0;
    for r in found {
        // One inside another is part of it.
        if r.start < done {
            continue;
        }
        blank(&mut out, &text[done..r.start]);
        out.push_str(&text[r.clone()]);
        done = r.end;
        if text
            .as_bytes()
            .get(done)
            .is_some_and(|b| b.is_ascii() && *b != b'\n')
        {
            out.push(';');
            done += 1;
        }
    }
    blank(&mut out, &text[done..]);
    Some(Rope::from_str(&out))
}

/// Parses the code embedded in `tree` (a Vue file's script and style), each language as
/// one tree over its ranges.
pub fn parse_injections(
    config: &LangConfig,
    tree: &Tree,
    rope: &Rope,
    parsers: &mut HashMap<Lang, Parser>,
) -> Vec<Injection> {
    let mut out = Vec::new();
    let inside = injected_ranges(config, tree, rope);
    let inside = inside.into_iter().filter(|(_, r)| !r.is_empty());
    let mut inside: Vec<_> = inside.map(|(l, r)| (l, r, None)).collect();
    if matches!(config.lang, Lang::Html | Lang::Vue)
        && let Some(alone) = expressions_alone(rope)
    {
        // Last, and apart from the scripts: it is a tree of its own.
        inside.push((Lang::TypeScript, Vec::new(), Some(alone)));
    }
    for (lang, ranges, alone) in inside {
        let Some(inner) = lang.config() else {
            continue;
        };
        let parser = match parsers.entry(lang) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => match new_parser(&inner) {
                Some(p) => e.insert(p),
                None => continue,
            },
        };
        if parser.set_included_ranges(&ranges).is_err() {
            continue;
        }
        let parsed = parse(parser, alone.as_ref().unwrap_or(rope), None);
        // The parser is shared: give it the whole text back for the next document.
        let _ = parser.set_included_ranges(&[]);
        if let Some(tree) = parsed {
            out.push(Injection {
                config: inner,
                tree,
            });
        }
    }
    out
}

/// Per-document syntax state, owned by the document on the UI thread.
#[derive(Debug)]
pub struct Syntax {
    pub config: Arc<LangConfig>,
    /// Latest tree from the worker, with local edits applied since.
    pub tree: Option<Tree>,
    /// Code of other languages inside it, with the same edits applied.
    pub injections: Vec<Injection>,
    /// Edits not yet sent to the worker.
    pending: Vec<InputEdit>,
    /// Send a full reparse instead of an incremental one (after reload).
    reset: bool,
    /// The document version the worker last saw.
    pub sent_version: u64,
}

impl Syntax {
    pub fn new(config: Arc<LangConfig>) -> Self {
        Self {
            config,
            tree: None,
            injections: Vec::new(),
            pending: Vec::new(),
            reset: true,
            sent_version: u64::MAX,
        }
    }

    pub fn on_edits(&mut self, edits: &[InputEdit]) {
        let trees = self
            .tree
            .iter_mut()
            .chain(self.injections.iter_mut().map(|i| &mut i.tree));
        for tree in trees {
            for e in edits {
                tree.edit(e);
            }
        }
        self.pending.extend_from_slice(edits);
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        self.reset = true;
    }

    /// Highlights `byte_range`: the document's own language, then the code embedded in it
    /// on top.
    pub fn highlight(&self, rope: &Rope, byte_range: std::ops::Range<usize>) -> Vec<Span> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let mut spans = highlight(rope, tree, &self.config, byte_range.clone());
        for inj in &self.injections {
            spans.extend(highlight(rope, &inj.tree, &inj.config, byte_range.clone()));
        }
        if self.config.lang == Lang::Yaml {
            let shown = rope.byte_slice(byte_range.clone()).to_string();
            for r in crate::markup::filled_in(&shown) {
                let (start, end) = (byte_range.start + r.start, byte_range.start + r.end);
                let about = |s: &Span| s.hl == Hl::Comment && s.start <= start && s.end >= end;
                if !spans.iter().any(about) {
                    let hl = Hl::VariableBuiltin;
                    spans.push(Span { start, end, hl });
                }
            }
        }
        if self.config.lang == Lang::Html {
            let shown = rope.byte_slice(byte_range.clone()).to_string();
            let words = crate::markup::steering(&shown).into_iter();
            spans.extend(words.map(|r| Span {
                start: byte_range.start + r.start,
                end: byte_range.start + r.end,
                hl: Hl::Keyword,
            }));
        }
        spans
    }

    /// Builds a job if the worker has not seen `version` yet.
    pub fn job(&mut self, doc: DocId, version: u64, rope: &Rope) -> Option<Job> {
        if self.sent_version == version {
            return None;
        }
        self.sent_version = version;
        Some(Job {
            doc,
            version,
            rope: rope.clone(),
            edits: std::mem::take(&mut self.pending),
            reset: std::mem::replace(&mut self.reset, false),
            lang: self.config.lang,
        })
    }
}

#[derive(Debug)]
pub struct Job {
    pub doc: DocId,
    pub version: u64,
    /// O(1) clone of the document text at `version`.
    pub rope: Rope,
    pub edits: Vec<InputEdit>,
    pub reset: bool,
    pub lang: Lang,
}

#[derive(Debug)]
pub struct Parsed {
    pub doc: DocId,
    pub version: u64,
    pub tree: Tree,
    pub injections: Vec<Injection>,
}

enum Msg {
    Job(Job),
    Forget(DocId),
}

/// Handle to the background parser thread. Dropping it stops the thread.
#[derive(Debug, Clone)]
pub struct SyntaxWorker {
    tx: Sender<Msg>,
}

impl std::fmt::Debug for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Msg::Job(j) => write!(f, "Job({:?}, v{})", j.doc, j.version),
            Msg::Forget(d) => write!(f, "Forget({d:?})"),
        }
    }
}

impl SyntaxWorker {
    /// Starts the worker. `on_parsed` is called on the worker thread for every result.
    pub fn spawn(on_parsed: impl Fn(Parsed) + Send + 'static) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("hefest-syntax".into())
            .spawn(move || worker_loop(rx, on_parsed))?;
        Ok(Self { tx })
    }

    pub fn submit(&self, job: Job) {
        let _ = self.tx.send(Msg::Job(job));
    }

    pub fn forget(&self, doc: DocId) {
        let _ = self.tx.send(Msg::Forget(doc));
    }
}

fn worker_loop(rx: Receiver<Msg>, on_parsed: impl Fn(Parsed)) {
    let mut trees: HashMap<DocId, Tree> = HashMap::new();
    let mut parsers: HashMap<Lang, Parser> = HashMap::new();
    while let Ok(first) = rx.recv() {
        // Coalesce queued jobs per document: concatenate edits, keep the latest text.
        let mut jobs: Vec<Job> = Vec::new();
        let handle = |msg: Msg, jobs: &mut Vec<Job>, trees: &mut HashMap<DocId, Tree>| match msg {
            Msg::Forget(doc) => {
                trees.remove(&doc);
                jobs.retain(|j| j.doc != doc);
            }
            Msg::Job(job) => match jobs.iter_mut().find(|j| j.doc == job.doc) {
                Some(existing) => {
                    existing.edits.extend(job.edits);
                    existing.reset |= job.reset;
                    existing.version = job.version;
                    existing.rope = job.rope;
                    existing.lang = job.lang;
                }
                None => jobs.push(job),
            },
        };
        handle(first, &mut jobs, &mut trees);
        while let Ok(msg) = rx.try_recv() {
            handle(msg, &mut jobs, &mut trees);
        }

        for job in jobs {
            let Some(config) = job.lang.config() else {
                continue;
            };
            let parser = parsers.entry(job.lang).or_insert_with(|| {
                let mut p = Parser::new();
                let _ = p.set_language(&config.language);
                p
            });
            let mut old = if job.reset {
                None
            } else {
                trees.remove(&job.doc)
            };
            if let Some(tree) = &mut old {
                for e in &job.edits {
                    tree.edit(e);
                }
            }
            if let Some(tree) = parse(parser, &job.rope, old.as_ref()) {
                trees.insert(job.doc, tree.clone());
                let injections = parse_injections(&config, &tree, &job.rope, &mut parsers);
                on_parsed(Parsed {
                    doc: job.doc,
                    version: job.version,
                    tree,
                    injections,
                });
            }
        }
    }
}

/// Parses `rope` by feeding tree-sitter rope chunks (no copy of the whole text).
pub fn parse(parser: &mut Parser, rope: &Rope, old: Option<&Tree>) -> Option<Tree> {
    let len = rope.len_bytes();
    let mut callback = |byte: usize, _pos: tree_sitter::Point| -> &[u8] {
        if byte >= len {
            return &[];
        }
        let (chunk, chunk_start, _, _) = rope.chunk_at_byte(byte);
        &chunk.as_bytes()[byte - chunk_start..]
    };
    parser.parse_with_options(&mut callback, old, None)
}

/// A parser set up for `config`'s language.
pub fn new_parser(config: &LangConfig) -> Option<Parser> {
    let mut parser = Parser::new();
    parser.set_language(&config.language).ok()?;
    Some(parser)
}

/// Highlights a whole text once (previews of files that are not open). Empty for unknown
/// languages. Parses synchronously: call it off the UI thread.
pub fn highlight_text(path: &std::path::Path, text: &str) -> Vec<Span> {
    let Some(lang) = Lang::detect(path).filter(|_| text.len() <= MAX_HIGHLIGHT_BYTES) else {
        return Vec::new();
    };
    let rope = Rope::from_str(text);
    let Some((config, tree)) = parse_now(lang, &rope) else {
        return Vec::new();
    };
    let mut syntax = Syntax::new(config.clone());
    syntax.injections = parse_injections(&config, &tree, &rope, &mut HashMap::new());
    syntax.tree = Some(tree);
    syntax.highlight(&rope, 0..rope.len_bytes())
}

/// Parses synchronously (used by tests and benchmarks).
pub fn parse_now(lang: Lang, rope: &Rope) -> Option<(Arc<LangConfig>, Tree)> {
    let config = lang.config()?;
    let mut parser = Parser::new();
    parser.set_language(&config.language).ok()?;
    let tree = parse(&mut parser, rope, None)?;
    Some((config, tree))
}

/// The spans of a piece of code in a language named the way Markdown does, else in that of
/// the file at `path`.
pub fn highlight_code(lang: &str, path: &std::path::Path, text: &str) -> Vec<Span> {
    let named = |l: &&Lang| l.name().eq_ignore_ascii_case(lang);
    let lang = match lang {
        "csharp" => Some(Lang::CSharp),
        "" => None,
        _ => Lang::from_name(lang)
            .or_else(|| Lang::ALL.iter().find(named).copied())
            .or_else(|| Lang::detect(std::path::Path::new(&format!("a.{lang}")))),
    };
    let lang = lang.or_else(|| Lang::detect(path));
    let rope = Rope::from_str(text);
    let Some((config, tree)) = lang.and_then(|l| parse_now(l, &rope)) else {
        return Vec::new();
    };
    highlight(&rope, &tree, &config, 0..rope.len_bytes())
}

/// Like [`highlight_code`], for all of the code at once: the ranges do not overlap.
pub fn color_code(lang: &str, text: &str) -> Vec<(std::ops::Range<usize>, Hl)> {
    flat(&highlight_code(lang, std::path::Path::new(""), text), text)
}

/// The colors of one line of the file at `path`, without the lines around it.
pub fn color_line(path: &std::path::Path, line: &str) -> Vec<(std::ops::Range<usize>, Hl)> {
    flat(&highlight_text(path, line), line)
}

/// One color for each piece: the innermost span's.
fn flat(spans: &[Span], text: &str) -> Vec<(std::ops::Range<usize>, Hl)> {
    let mut looks: Vec<Option<Hl>> = vec![None; text.len()];
    for s in spans {
        let end = s.end.min(looks.len());
        looks[s.start.min(end)..end].fill(Some(s.hl));
    }
    let mut at = 0;
    let runs = looks.chunk_by(|a, b| a == b).filter_map(|run| {
        let from = at;
        at += run.len();
        Some((from..at, run[0]?))
    });
    runs.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn templates_have_the_colors_of_their_code() {
        let text = "@if (count > 1) {\n  <p [a]=\"b.c(true)\" class=\"x\">{{ 'hi' }} if</p>\n}\n\
                    <script>const n = 1;</script>\n";
        let spans = highlight_text(std::path::Path::new("a.html"), text);
        let of = |what: &str| {
            let from = text.find(what).unwrap_or(usize::MAX);
            let over = |s: &&Span| s.start <= from && s.end >= from + what.len();
            spans.iter().rfind(over).map(|s| s.hl)
        };
        assert_eq!(of("@if"), Some(Hl::Keyword));
        assert_eq!(of("1"), Some(Hl::Number));
        assert_eq!(of("c"), of("count"));
        assert_eq!(of("'hi'"), Some(Hl::String));
        assert_eq!(of(" if<"), None);
        assert_eq!(of("const"), Some(Hl::Keyword));
        assert_eq!(of("true"), highlight_of("true"));
    }

    #[test]
    fn expressions_next_to_each_other_are_not_one() {
        let text = "<a [b]=\"sum\" c=\"EUR\" />\n<d (e)=\"pay()\" [f]=\"[1]\">{{ é }}</d>\n";
        let spans = highlight_text(std::path::Path::new("a.html"), text);
        let of = |what: &str| {
            let from = text.find(what).unwrap_or(usize::MAX);
            let over = |s: &&Span| s.start <= from && s.end >= from + what.len();
            spans.iter().rfind(over).map(|s| s.hl)
        };
        assert_eq!(of("EUR"), Some(Hl::String));
        assert_eq!(of("pay"), Some(Hl::Function));
        assert_ne!(of("sum"), of("pay"));
        assert_eq!(of("d "), of("a "), "a tag is a tag");
    }

    fn highlight_of(code: &str) -> Option<Hl> {
        highlight_code("typescript", std::path::Path::new(""), code)
            .last()
            .map(|s| s.hl)
    }

    #[test]
    fn code_gets_one_colour_at_each_place() {
        let code = "let a = \"x\\n\"; // é";
        let runs = color_code("rust", code);
        assert!(runs.windows(2).all(|w| w[0].0.end <= w[1].0.start));
        assert_eq!(&code[runs[0].0.clone()], "let");
        // The escape stands out in its string.
        let escape = runs.iter().find(|r| r.1 == Hl::Escape).unwrap();
        assert_eq!(&code[escape.0.clone()], "\\n");
        assert_eq!(runs.last().unwrap().0.end, code.len());
        assert!(color_code("no such language", code).is_empty());
    }

    #[test]
    fn yaml_tells_keys_from_values() {
        let text = "a-b: c d\n\"q\": 'r'\non: yes\n12: 34\nsince: 2026-12-31\nn: ~\n\
                    {k: [v, true]}: &anchor !tag x\nm:\n  <<: *anchor\n  url: http://${HOST}/p\n\
                    \x20 if: ${{ github.ref }} # not ${{ this }}\n  run: |\n    make all\n  esc: \"\\n\"\n";
        let spans = highlight_text(std::path::Path::new("a.yaml"), text);
        let of = |what: &str| {
            let from = text.find(what).unwrap();
            let over = |s: &&Span| s.start <= from && s.end >= from + what.len();
            spans.iter().rfind(over).map(|s| s.hl)
        };
        for key in ["a-b", "\"q\"", "on", "12", "since", "url", "run"] {
            assert_eq!(of(key), Some(Hl::Property), "{key}");
        }
        for value in ["c d", "'r'", "http://", "make all"] {
            assert_eq!(of(value), Some(Hl::String), "{value}");
        }
        assert_eq!(of("yes"), Some(Hl::Constant));
        assert_eq!(of("~"), Some(Hl::Constant));
        assert_eq!(of("34"), Some(Hl::Number));
        assert_eq!(of("2026-12-31"), Some(Hl::Number));
        assert_eq!(of("&"), Some(Hl::Label));
        assert_eq!(of("*"), Some(Hl::Label));
        assert_eq!(of("!tag"), Some(Hl::Type));
        assert_eq!(of("<<"), Some(Hl::Keyword));
        assert_eq!(of("${HOST}"), Some(Hl::VariableBuiltin));
        assert_eq!(of("${{ github.ref }}"), Some(Hl::VariableBuiltin));
        assert_eq!(of("${{ this }}"), Some(Hl::Comment));
        assert_eq!(of("\\n"), Some(Hl::Escape));
    }

    #[test]
    fn what_says_more_wins() {
        let of = |file: &str, text: &str, what: &str| {
            let spans = highlight_text(std::path::Path::new(file), text);
            let from = text.find(what).unwrap();
            let at = |s: &&Span| s.start == from && s.end == from + what.len();
            spans.iter().rfind(at).map(|s| s.hl)
        };
        let call = Some(Hl::Function);
        assert_eq!(of("a.rs", "fn f() { a.push(1); }", "push"), call);
        assert_eq!(of("a.js", "a.then(b);", "then"), call);
        assert_eq!(of("a.ts", "a.then(b);", "then"), call);
        assert_eq!(
            of("a.go", "package a\nfunc f() { a.Print(b) }", "Print"),
            call
        );
        assert_eq!(of("a.py", "a.then(b)", "then"), call);
        assert_eq!(of("a.sql", "SELECT 12 FROM a;", "12"), Some(Hl::Number));
        assert_eq!(
            of("a.ex", "defmodule A do\nend", "defmodule"),
            Some(Hl::Keyword)
        );
        let some = of("a.rs", "fn f() { Some(1); }", "Some");
        assert_eq!(some, Some(Hl::Constructor));
    }

    #[test]
    fn every_language_compiles_its_query() {
        for lang in Lang::ALL {
            let config = lang.config().unwrap_or_else(|| panic!("{lang:?} failed"));
            assert!(
                config.kinds.iter().any(Option::is_some),
                "{lang:?} has no mapped captures"
            );
        }
    }

    #[test]
    fn every_language_query_compiles_whole() {
        // Not just "something compiled": all inherited parts are valid together.
        let broken: Vec<String> = Lang::ALL
            .iter()
            .filter_map(|lang| {
                let src = lang.query_sources().join("\n");
                Query::new(&lang.language(), &src)
                    .err()
                    .map(|e| format!("{lang:?}: {e}"))
            })
            .collect();
        assert!(broken.is_empty(), "{broken:#?}");
    }

    /// A short program in each language and a word in it that must come out as a keyword
    /// (or, for data formats, the kind they are mostly made of).
    const SAMPLES: &[(Lang, &str, &str, Hl)] = &[
        (Lang::Rust, "fn main() { let x = 1; }", "let", Hl::Keyword),
        (
            Lang::JavaScript,
            "function f() { return 1 }",
            "return",
            Hl::Keyword,
        ),
        (
            Lang::TypeScript,
            "interface A { x: number }",
            "interface",
            Hl::Keyword,
        ),
        (Lang::Tsx, "const a = <div/>;", "const", Hl::Keyword),
        (Lang::Python, "def f():\n    return 1\n", "def", Hl::Keyword),
        (
            Lang::Go,
            "package main\nfunc main() {}\n",
            "func",
            Hl::Keyword,
        ),
        (Lang::Json, "{\"a\": \"b\"}", "\"b\"", Hl::String),
        (Lang::Toml, "a = \"b\"\n", "\"b\"", Hl::String),
        (Lang::Yaml, "a: \"b\"\n", "\"b\"", Hl::String),
        (
            Lang::C,
            "int main(void) { return 0; }",
            "return",
            Hl::Keyword,
        ),
        (
            Lang::Cpp,
            "class A { public: int x; };",
            "class",
            Hl::Keyword,
        ),
        (
            Lang::CSharp,
            "class A { void F() { return; } }",
            "return",
            Hl::Keyword,
        ),
        (
            Lang::Java,
            "class A { void f() { return; } }",
            "return",
            Hl::Keyword,
        ),
        (Lang::Kotlin, "fun main() { val x = 1 }", "val", Hl::Keyword),
        (Lang::Swift, "func f() { let x = 1 }", "let", Hl::Keyword),
        (Lang::Scala, "object A { def f = 1 }", "def", Hl::Keyword),
        (Lang::Ruby, "def f\n  return 1\nend\n", "def", Hl::Keyword),
        (
            Lang::Php,
            "<?php function f() { return 1; }",
            "function",
            Hl::Keyword,
        ),
        (
            Lang::Lua,
            "local function f() return 1 end",
            "local",
            Hl::Keyword,
        ),
        (Lang::Bash, "if true; then echo hi; fi", "if", Hl::Keyword),
        (
            Lang::PowerShell,
            "function F { return 1 }",
            "function",
            Hl::Keyword,
        ),
        (Lang::Html, "<div class=\"a\"></div>", "div", Hl::Tag),
        (Lang::Css, "a { color: red; }", "color", Hl::Property),
        (Lang::Xml, "<a b=\"c\"/>", "a", Hl::Tag),
        (Lang::Sql, "SELECT a FROM t;", "SELECT", Hl::Keyword),
        (Lang::Elixir, "defmodule A do\nend\n", "do", Hl::Keyword),
        (
            Lang::Erlang,
            "f() -> case x of _ -> ok end.",
            "case",
            Hl::Keyword,
        ),
        (
            Lang::Haskell,
            "main = do\n  let x = 1\n  print x\n",
            "let",
            Hl::Keyword,
        ),
        (
            Lang::Zig,
            "pub fn main() void { return; }",
            "return",
            Hl::Keyword,
        ),
        (Lang::Dart, "void f() { return; }", "return", Hl::Keyword),
        (
            Lang::R,
            "f <- function(x) { if (x) 1 }",
            "function",
            Hl::Keyword,
        ),
        (
            Lang::Julia,
            "function f(x)\n  return x\nend\n",
            "return",
            Hl::Keyword,
        ),
        (Lang::Nix, "let a = 1; in a", "let", Hl::Keyword),
        (
            Lang::Hcl,
            "resource \"a\" \"b\" {\n  x = true\n}\n",
            "true",
            Hl::Constant,
        ),
        (
            Lang::Proto,
            "syntax = \"proto3\";\nmessage A {}\n",
            "message",
            Hl::Keyword,
        ),
        (
            Lang::Make,
            "ifeq ($(A),b)\nX = 1\nendif\n",
            "ifeq",
            Hl::Keyword,
        ),
        (
            Lang::Vue,
            "<template>\n  <div class=\"a\">{{ msg }}</div>\n</template>\n",
            "div",
            Hl::Tag,
        ),
    ];

    #[test]
    fn every_language_highlights_a_sample() {
        let mut failures = Vec::new();
        for (lang, code, word, want) in SAMPLES {
            let rope = Rope::from_str(code);
            let Some((config, tree)) = parse_now(*lang, &rope) else {
                failures.push(format!("{lang:?}: no parser"));
                continue;
            };
            let start = code
                .find(word)
                .unwrap_or_else(|| panic!("{lang:?}: {word} not in sample"));
            let spans = highlight(&rope, &tree, &config, 0..code.len());
            // The innermost span covering the word decides its color.
            let got = spans
                .iter()
                .filter(|s| s.start <= start && start + word.len() <= s.end)
                .min_by_key(|s| s.end - s.start)
                .map(|s| s.hl);
            if got != Some(*want) {
                failures.push(format!("{lang:?}: {word:?} is {got:?}, want {want:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
        let covered: std::collections::HashSet<Lang> = SAMPLES.iter().map(|s| s.0).collect();
        for lang in Lang::ALL {
            assert!(
                covered.contains(&lang) || lang == Lang::Markdown,
                "{lang:?} has no sample"
            );
        }
    }

    #[test]
    fn vue_highlights_its_script_and_style_in_their_languages() {
        let text = "<template>\n  <div>{{ count }}</div>\n</template>\n\n<script setup lang=\"ts\">\nconst count: number = 1\n</script>\n\n<script>\nexport default {}\n</script>\n\n<style scoped>\n.a { color: red; }\n</style>\n";
        let spans = highlight_text(std::path::Path::new("App.vue"), text);
        let kind = |word: &str| {
            let start = text.find(word).unwrap();
            spans
                .iter()
                .filter(|s| s.start <= start && start + word.len() <= s.end)
                .min_by_key(|s| s.end - s.start)
                .map(|s| s.hl)
        };
        assert_eq!(kind("div"), Some(Hl::Tag), "the template");
        assert_eq!(kind("const"), Some(Hl::Keyword), "<script lang=\"ts\">");
        assert_eq!(kind("number"), Some(Hl::Type), "TypeScript, not JavaScript");
        assert_eq!(kind("export"), Some(Hl::Keyword), "<script> is JavaScript");
        assert_eq!(kind("color"), Some(Hl::Property), "<style> is CSS");
        assert_eq!(
            Lang::detect(std::path::Path::new("App.vue")),
            Some(Lang::Vue)
        );
    }

    #[test]
    fn highlights_a_whole_text() {
        let spans = highlight_text(std::path::Path::new("a.py"), "def f():\n    pass\n");
        assert!(
            spans
                .iter()
                .any(|s| s.start == 0 && s.end == 3 && s.hl == Hl::Keyword)
        );
        assert!(highlight_text(std::path::Path::new("a.unknown"), "x").is_empty());
    }

    #[test]
    fn detects_languages() {
        assert_eq!(Lang::detect(Path::new("src/main.rs")), Some(Lang::Rust));
        assert_eq!(Lang::detect(Path::new("a/B.TSX")), Some(Lang::Tsx));
        assert_eq!(Lang::detect(Path::new("Cargo.lock")), Some(Lang::Toml));
        assert_eq!(Lang::detect(Path::new("x.unknown")), None);
        assert_eq!(Lang::detect(Path::new("Makefile")), Some(Lang::Make));
        assert_eq!(Lang::detect(Path::new("x/Gemfile")), Some(Lang::Ruby));
        assert_eq!(Lang::detect(Path::new("Main.KT")), Some(Lang::Kotlin));
        assert_eq!(Lang::detect(Path::new("a/b.hpp")), Some(Lang::Cpp));
        assert_eq!(Lang::detect(Path::new("main.tf")), Some(Lang::Hcl));
        assert_eq!(Lang::detect(Path::new(".zshrc")), Some(Lang::Bash));
        assert_eq!(Lang::detect(Path::new("README")), None);
    }

    #[test]
    fn capture_mapping() {
        assert_eq!(
            Hl::from_capture("function.method.builtin"),
            Some(Hl::Function)
        );
        assert_eq!(Hl::from_capture("string.escape"), Some(Hl::Escape));
        assert_eq!(Hl::from_capture("variable"), None);
        assert_eq!(Hl::from_capture("typeface"), None);
    }

    #[test]
    fn highlights_rust() {
        let rope = Rope::from_str("fn main() {\n    let s = \"hi\"; // note\n}\n");
        let (config, tree) = parse_now(Lang::Rust, &rope).unwrap();
        let spans = highlight(&rope, &tree, &config, 0..rope.len_bytes());
        let text = rope.to_string();
        let find = |hl: Hl| {
            spans
                .iter()
                .filter(|s| s.hl == hl)
                .map(|s| &text[s.start..s.end])
                .collect::<Vec<_>>()
        };
        assert!(find(Hl::Keyword).contains(&"fn"));
        assert!(find(Hl::Function).contains(&"main"));
        assert!(find(Hl::String).iter().any(|s| s.contains("hi")));
        assert!(find(Hl::Comment).contains(&"// note"));
        // Viewport limiting: only line 2.
        let start = rope.line_to_byte(1);
        let end = rope.line_to_byte(2);
        let partial = highlight(&rope, &tree, &config, start..end);
        assert!(partial.iter().all(|s| s.end > start && s.start < end));
    }

    #[test]
    fn worker_parses_incrementally() {
        let (tx, rx) = mpsc::channel();
        let worker = SyntaxWorker::spawn(move |p| {
            let _ = tx.send(p);
        })
        .unwrap();
        let doc = DocId(7);
        let config = Lang::Json.config().unwrap();
        let mut syntax = Syntax::new(config);
        let mut rope = Rope::from_str("{\"a\": 1}");
        worker.submit(syntax.job(doc, 1, &rope).unwrap());
        let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first.version, 1);
        syntax.tree = Some(first.tree);

        let cs = crate::change::ChangeSet::single(6, 7, "[2]");
        let (_, edits) = cs.apply(&mut rope);
        syntax.on_edits(&edits);
        let job = syntax.job(doc, 2, &rope).unwrap();
        assert!(!job.reset);
        assert_eq!(job.edits.len(), 1);
        worker.submit(job);
        let second = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(second.version, 2);
        assert!(!second.tree.root_node().has_error());
        assert!(
            syntax.job(doc, 2, &rope).is_none(),
            "same version is not resent"
        );
    }
}
