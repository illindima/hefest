//! Where names are defined: tree-sitter "tags" queries (the `@definition.*` patterns most
//! grammars ship, plus our own for the rest). Used for go to definition without a language
//! server: a text search narrows the files, then each candidate is parsed and its
//! definitions read.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use ropey::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Query, QueryCursor, Tree};

use crate::syntax::{Lang, RopeProvider, parse_now};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Function,
    Method,
    Class,
    Interface,
    Type,
    Module,
    Constant,
    Macro,
    Other,
}

impl SymbolKind {
    fn from_capture(name: &str) -> SymbolKind {
        match name.strip_prefix("definition.").unwrap_or(name) {
            "function" => SymbolKind::Function,
            "method" => SymbolKind::Method,
            "class" | "struct" | "enum" | "union" | "object" => SymbolKind::Class,
            "interface" | "trait" | "protocol" => SymbolKind::Interface,
            "type" | "typedef" => SymbolKind::Type,
            "module" | "namespace" | "package" => SymbolKind::Module,
            "constant" | "variable" | "field" | "property" => SymbolKind::Constant,
            "macro" => SymbolKind::Macro,
            _ => SymbolKind::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SymbolKind::Function => "function",
            SymbolKind::Method => "method",
            SymbolKind::Class => "class",
            SymbolKind::Interface => "interface",
            SymbolKind::Type => "type",
            SymbolKind::Module => "module",
            SymbolKind::Constant => "value",
            SymbolKind::Macro => "macro",
            SymbolKind::Other => "definition",
        }
    }
}

/// A definition: its name, kind and where the name is (0-based line, char column, bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub line: usize,
    pub col: usize,
    pub bytes: std::ops::Range<usize>,
}

#[derive(Debug)]
pub struct TagsConfig {
    query: Query,
    name: Option<u32>,
    /// Per capture index: the kind, for `definition.*` captures.
    kinds: Vec<Option<SymbolKind>>,
}

impl Lang {
    fn tags_sources(self) -> Vec<&'static str> {
        match self {
            Lang::Rust => vec![tree_sitter_rust::TAGS_QUERY],
            Lang::JavaScript => vec![tree_sitter_javascript::TAGS_QUERY],
            Lang::TypeScript | Lang::Tsx => vec![
                tree_sitter_javascript::TAGS_QUERY,
                tree_sitter_typescript::TAGS_QUERY,
            ],
            Lang::Python => vec![tree_sitter_python::TAGS_QUERY],
            Lang::Go => vec![tree_sitter_go::TAGS_QUERY],
            Lang::C => vec![tree_sitter_c::TAGS_QUERY],
            Lang::Cpp => vec![tree_sitter_cpp::TAGS_QUERY, tree_sitter_c::TAGS_QUERY],
            Lang::CSharp => vec![tree_sitter_c_sharp::TAGS_QUERY],
            Lang::Java => vec![tree_sitter_java::TAGS_QUERY],
            Lang::Kotlin => vec![include_str!("../queries/kotlin_tags.scm")],
            Lang::Swift => vec![tree_sitter_swift::TAGS_QUERY],
            Lang::Scala => vec![include_str!("../queries/scala_tags.scm")],
            Lang::Ruby => vec![tree_sitter_ruby::TAGS_QUERY],
            Lang::Php => vec![tree_sitter_php::TAGS_QUERY],
            Lang::Lua => vec![tree_sitter_lua::TAGS_QUERY],
            Lang::Bash => vec![include_str!("../queries/bash_tags.scm")],
            Lang::PowerShell => vec![include_str!("../queries/powershell_tags.scm")],
            Lang::Sql => vec![include_str!("../queries/sql_tags.scm")],
            Lang::Elixir => vec![tree_sitter_elixir::TAGS_QUERY],
            Lang::Erlang => vec![include_str!("../queries/erlang_tags.scm")],
            Lang::Haskell => vec![include_str!("../queries/haskell_tags.scm")],
            Lang::Zig => vec![include_str!("../queries/zig_tags.scm")],
            Lang::Dart => vec![tree_sitter_dart::TAGS_QUERY],
            Lang::R => vec![tree_sitter_r::TAGS_QUERY],
            Lang::Julia => vec![include_str!("../queries/julia_tags.scm")],
            Lang::Nix => vec![include_str!("../queries/nix_tags.scm")],
            Lang::Proto => vec![tree_sitter_proto::TAGS_QUERY],
            Lang::Make => vec![include_str!("../queries/make_tags.scm")],
            Lang::Json
            | Lang::Toml
            | Lang::Yaml
            | Lang::Markdown
            | Lang::Html
            | Lang::Css
            | Lang::Xml
            | Lang::Hcl
            | Lang::Vue => Vec::new(),
        }
    }

    /// Whether definitions can be found in this language.
    pub fn has_definitions(self) -> bool {
        !self.tags_sources().is_empty()
    }

    /// Languages whose names refer to each other (a TypeScript file uses JavaScript ones).
    pub fn family(self) -> u8 {
        match self {
            Lang::JavaScript | Lang::TypeScript | Lang::Tsx => 1,
            Lang::C | Lang::Cpp => 2,
            Lang::Java | Lang::Kotlin | Lang::Scala => 3,
            other => 10 + other as u8,
        }
    }

    pub fn tags(self) -> Option<Arc<TagsConfig>> {
        static TAGS: OnceLock<Mutex<HashMap<Lang, Option<Arc<TagsConfig>>>>> = OnceLock::new();
        let map = TAGS.get_or_init(Default::default);
        let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(self)
            .or_insert_with(|| TagsConfig::build(self).map(Arc::new))
            .clone()
    }
}

impl TagsConfig {
    fn build(lang: Lang) -> Option<TagsConfig> {
        let sources = lang.tags_sources();
        if sources.is_empty() {
            return None;
        }
        let language = lang.language();
        let query = match Query::new(&language, &sources.join("\n")) {
            Ok(q) => q,
            Err(e) => {
                tracing::warn!(
                    "{} tags query failed ({e}); dropping invalid parts",
                    lang.name()
                );
                let valid: Vec<&str> = sources
                    .into_iter()
                    .filter(|s| Query::new(&language, s).is_ok())
                    .collect();
                if valid.is_empty() {
                    return None;
                }
                Query::new(&language, &valid.join("\n")).ok()?
            }
        };
        let names = query.capture_names();
        let name = names.iter().position(|n| *n == "name").map(|i| i as u32);
        let kinds = names
            .iter()
            .map(|n| {
                n.starts_with("definition.")
                    .then(|| SymbolKind::from_capture(n))
            })
            .collect();
        Some(TagsConfig { query, name, kinds })
    }
}

/// The definitions in a parsed document, in order.
pub fn definitions(rope: &Rope, tree: &Tree, tags: &TagsConfig) -> Vec<Symbol> {
    let Some(name_idx) = tags.name else {
        return Vec::new();
    };
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&tags.query, tree.root_node(), RopeProvider(rope));
    let mut out = Vec::new();
    while let Some(m) = matches.next() {
        let kind = m
            .captures()
            .iter()
            .find_map(|c| tags.kinds.get(c.index as usize).copied().flatten());
        let (Some(kind), Some(name)) = (kind, m.captures().iter().find(|c| c.index == name_idx))
        else {
            continue;
        };
        let (s, e) = (name.node.start_byte(), name.node.end_byte());
        if s >= e || e > rope.len_bytes() {
            continue;
        }
        let line = rope.byte_to_line(s);
        out.push(Symbol {
            name: rope.byte_slice(s..e).to_string(),
            kind,
            line,
            col: rope.byte_to_char(s) - rope.line_to_char(line),
            bytes: s..e,
        });
    }
    out.sort_by_key(|s| s.bytes.start);
    // A method also matches the function pattern: keep the first (more specific) per name.
    out.dedup_by(|b, a| a.bytes == b.bytes);
    out
}

/// Definitions in a file's text (parsed now: call off the UI thread).
pub fn definitions_in_text(path: &Path, text: &str) -> Vec<Symbol> {
    let Some(lang) = Lang::detect(path).filter(|l| l.has_definitions()) else {
        return Vec::new();
    };
    let Some(tags) = lang.tags() else {
        return Vec::new();
    };
    let rope = Rope::from_str(text);
    match parse_now(lang, &rope) {
        Some((_, tree)) => definitions(&rope, &tree, &tags),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn every_definitions_query_compiles_whole() {
        let broken: Vec<String> = Lang::ALL
            .iter()
            .filter(|l| l.has_definitions())
            .filter_map(|l| {
                Query::new(&l.language(), &l.tags_sources().join("\n"))
                    .err()
                    .map(|e| format!("{l:?}: {e}"))
            })
            .collect();
        assert!(broken.is_empty(), "{broken:#?}");
    }

    /// A file name, its text, and a name that must be found as a definition.
    const SAMPLES: &[(&str, &str, &str)] = &[
        (
            "a.rs",
            "struct Point;\nimpl Point { fn norm(&self) {} }\nfn main() {}\n",
            "norm",
        ),
        (
            "a.js",
            "class Shape {}\nfunction area(s) { return 1 }\n",
            "area",
        ),
        (
            "a.ts",
            "interface Named { name: string }\nfunction greet() {}\n",
            "Named",
        ),
        ("a.tsx", "function App() { return <div/> }\n", "App"),
        (
            "a.py",
            "class A:\n    def run(self):\n        pass\n",
            "run",
        ),
        (
            "a.go",
            "package m\nfunc Serve() {}\ntype Server struct{}\n",
            "Server",
        ),
        ("a.c", "int add(int a, int b) { return a + b; }\n", "add"),
        ("a.cpp", "class Box { };\nint area() { return 0; }\n", "Box"),
        ("a.cs", "class Repo { void Save() {} }\n", "Save"),
        ("A.java", "class Repo { void save() {} }\n", "save"),
        (
            "a.kt",
            "class Repo { fun save() {} }\nval limit = 3\n",
            "save",
        ),
        ("a.swift", "class Repo { func save() {} }\n", "save"),
        ("a.scala", "object Main { def run(): Unit = () }\n", "run"),
        ("a.rb", "class Repo\n  def save\n  end\nend\n", "save"),
        (
            "a.php",
            "<?php\nfunction save() {}\nclass Repo {}\n",
            "save",
        ),
        ("a.lua", "function save() end\n", "save"),
        ("a.sh", "deploy() {\n  echo hi\n}\n", "deploy"),
        ("a.ps1", "function Get-Thing { }\n", "Get-Thing"),
        ("a.sql", "CREATE TABLE users (id INT);\n", "users"),
        (
            "a.ex",
            "defmodule Repo do\n  def save(x), do: x\nend\n",
            "save",
        ),
        ("a.erl", "-module(a).\nsave(X) -> X.\n", "save"),
        (
            "a.hs",
            "module M where\nsave :: Int -> Int\nsave x = x\n",
            "save",
        ),
        ("a.zig", "pub fn save() void {}\nconst limit = 3;\n", "save"),
        ("a.dart", "void save() {}\nclass Repo {}\n", "Repo"),
        ("a.r", "save <- function(x) { x }\n", "save"),
        (
            "a.jl",
            "function save(x)\n  x\nend\nstruct Repo end\n",
            "save",
        ),
        ("a.nix", "{ save = x: x; }\n", "save"),
        ("a.proto", "syntax = \"proto3\";\nmessage User {}\n", "User"),
        ("Makefile", "build:\n\techo hi\n", "build"),
    ];

    #[test]
    fn every_language_finds_definitions() {
        let mut failures = Vec::new();
        for (file, text, want) in SAMPLES {
            let defs = definitions_in_text(Path::new(file), text);
            if !defs.iter().any(|d| d.name == *want) {
                let got: Vec<_> = defs.iter().map(|d| d.name.as_str()).collect();
                failures.push(format!("{file}: {want} not in {got:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
        let covered: std::collections::HashSet<Lang> = SAMPLES
            .iter()
            .filter_map(|s| Lang::detect(Path::new(s.0)))
            .collect();
        for lang in Lang::ALL.iter().filter(|l| l.has_definitions()) {
            assert!(covered.contains(lang), "{lang:?} has no sample");
        }
    }

    #[test]
    fn positions_and_kinds() {
        let defs = definitions_in_text(
            Path::new("a.rs"),
            "struct Point;\nimpl Point {\n    fn norm(&self) {}\n}\n",
        );
        let norm = defs.iter().find(|d| d.name == "norm").unwrap();
        assert_eq!((norm.line, norm.col, norm.kind), (2, 7, SymbolKind::Method));
        let point = defs.iter().find(|d| d.name == "Point").unwrap();
        assert_eq!((point.line, point.kind), (0, SymbolKind::Class));
    }
}
