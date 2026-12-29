//! Where a name comes into being: variables, parameters, fields, properties and constants, in any
//! language. `symbols` knows classes and functions, by each grammar's own list; this knows the
//! rest, by how grammars name the parts of a declaration.

use std::ops::Range;
use std::path::Path;

use ropey::Rope;
use tree_sitter::{Node, Tree};

use crate::symbols;
use crate::syntax::{Lang, parse_now};

/// A place that declares a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    /// The name itself, in bytes.
    pub name: Range<usize>,
    /// The code a variable can be used in. `None`: it belongs to a type or to the whole file.
    scope: Option<Range<usize>>,
    /// The whole of `let x = …`: in it, `x` still means an earlier one.
    whole: Range<usize>,
    /// Assigned rather than declared: the first one counts, not the last.
    assigned: bool,
    /// `[x for x in y]`: it is used before it is declared.
    early: bool,
}

/// What a name under the cursor means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Meaning {
    /// A variable or a parameter, declared there in the same file.
    Local(Range<usize>),
    /// After a dot, or a key: something of another type. Several may have one of that name.
    Member,
    /// Something of this file, or of others.
    Other,
}

/// How a node hangs on its parent.
fn hold<'t>(node: Node<'t>) -> Option<(Node<'t>, &'t str)> {
    let parent = node.parent()?;
    let at = (0..parent.child_count()).find(|i| {
        let child = parent.child(*i);
        child == Some(node)
    })?;
    let field = parent.field_name_for_child(at);
    Some((parent, field.unwrap_or_default()))
}

fn any(kind: &str, parts: &[&str]) -> bool {
    parts.iter().any(|p| kind.contains(p))
}

/// Patterns and lists between a name and its declaration.
fn is_wrapper(parent: Node, field: &str, node: Node) -> bool {
    match parent.kind() {
        "constant_pattern" | "as_pattern" => false,
        "pair_pattern" => field == "value",
        "field_pattern" => field == "pattern" || node.kind() == "shorthand_field_identifier",
        "init_declarator" => field == "declarator",
        "expression_list" => hold(parent).is_some_and(|(_, f)| f == "left"),
        "pattern" => field != "bound_identifier",
        "variable_list" | "pattern_list" | "as_pattern_target" | "variable_name" => true,
        "pointer_declarator" | "array_declarator" | "reference_declarator" => true,
        "declaration_pattern" => false,
        kind => kind.ends_with("_pattern") && field != "type",
    }
}

/// Whether the node is the name in a declaration: then the node that declares it.
fn declaration<'t>(name: Node<'t>, text: &str, lang: Lang) -> Option<Node<'t>> {
    let mut node = name;
    let (mut parent, mut field) = hold(node)?;
    let mut wrapped = false;
    while is_wrapper(parent, field, node) {
        wrapped |= parent.kind().ends_with("_pattern");
        node = parent;
        (parent, field) = hold(node)?;
    }
    // In a Rust pattern, a capital letter means a constant or a variant.
    let first = text[name.byte_range()].chars().next()?;
    if lang == Lang::Rust && first.is_uppercase() && (wrapped || field == "pattern") {
        return None;
    }
    let kind = parent.kind();
    let declares = match field {
        "name" => {
            let no = [
                "call",
                "invocation",
                "access",
                "argument",
                "scoped",
                "qualified",
                "nested_",
                "import",
                "using",
                "use_",
                "attribute",
                "jsx",
                "element",
            ];
            let yes = [
                "declar",
                "defin",
                "param",
                "_item",
                "_spec",
                "variant",
                "enum",
                "record",
                "class",
                "struct",
                "interface",
                "function",
                "method",
                "trait",
                "module",
                "const",
                "field",
                "property",
                "signature",
                "alias",
                "variable",
                "for_",
                "initialized",
                "tuple_pattern",
            ];
            kind == "property_element" || !any(kind, &no) && any(kind, &yes)
        }
        "pattern" => any(kind, &["parameter", "let_", "match_arm"]) || kind == "for_expression",
        "left" => match kind {
            "assignment_expression" => lang == Lang::Php,
            "assignment" | "short_var_declaration" | "range_clause" => true,
            _ => kind.starts_with("for"),
        },
        "parameter" | "parameters" => {
            any(kind, &["arrow", "lambda", "catch", "closure"]) && node.child_count() == 0
        }
        "declarator" => kind.ends_with("declaration"),
        "bound_identifier" => true,
        "variable" => kind == "for_statement",
        "" => match kind {
            "parameters" | "lambda_parameters" | "closure_parameters" | "formal_parameters"
            | "method_parameters" | "block_parameters" | "class_parameter" | "parameter"
            | "const_element" => true,
            "variable_declaration" => lang == Lang::Kotlin,
            "variable_declarator" => node.kind() == "tuple_pattern",
            "foreach_statement" => {
                let before = node.prev_sibling().map(|n| n.kind());
                matches!(before, Some("as" | "=>"))
            }
            _ => false,
        },
        "alias" => kind == "as_pattern",
        _ => false,
    };
    declares.then_some(parent)
}

/// `self.x = 1` and `this.x = 1` make a field where the language has no other way to.
fn field_of_self<'t>(name: Node<'t>, text: &str) -> Option<Node<'t>> {
    let (parent, field) = hold(name)?;
    if name.kind() == "instance_variable" {
        return (field == "left").then_some(parent);
    }
    if !matches!(field, "attribute" | "property") {
        return None;
    }
    let owner = parent.child_by_field_name("object")?;
    let (assigned, side) = hold(parent)?;
    let own = matches!(&text[owner.byte_range()], "self" | "this");
    (own && side == "left" && assigned.kind().starts_with("assignment")).then_some(assigned)
}

/// Something with a body of its own, in which variables live.
fn is_function(kind: &str) -> bool {
    let no = kind.contains("call") || kind.contains("type") || kind == "function_body";
    let names = [
        "function",
        "method",
        "lambda_expression",
        "lambda_literal",
        "closure",
        "arrow",
        "constructor_declaration",
        "destructor_declaration",
        "operator_declaration",
        "accessor",
        "func_literal",
        "local_function",
        "getter",
        "setter",
    ];
    let part = any(
        kind,
        &["param", "body", "declarator", "modifier", "signature"],
    );
    !no && !part && (any(kind, &names) || matches!(kind, "lambda" | "block" | "do_block"))
}

fn is_type(kind: &str) -> bool {
    let names = [
        "class_",
        "struct_",
        "interface_",
        "enum_",
        "record_",
        "trait_",
        "impl_",
        "object_declaration",
        "protocol_",
        "abstract_class",
        "mod_item",
        "companion_object",
    ];
    let whole = ["declaration", "definition", "specifier", "_item", "_type"];
    matches!(kind, "class" | "struct_type") || any(kind, &names) && any(kind, &whole)
}

/// The function around a node, if it is not in a type inside of it.
fn function_around<'t>(node: Node<'t>, lang: Lang) -> Option<Node<'t>> {
    let mut at = node.parent();
    while let Some(n) = at {
        let kind = n.kind();
        if is_type(kind) {
            return None;
        }
        // Only Ruby's blocks are functions.
        let block = matches!(kind, "block" | "do_block") && lang != Lang::Ruby;
        if !block && is_function(kind) {
            return Some(n);
        }
        at = n.parent();
    }
    None
}

/// The code that a variable declared there can be used in.
fn scope(name: Node, by: Node, function: Node, lang: Lang) -> Range<usize> {
    let whole = function.byte_range();
    let mut at = Some(by);
    while let Some(n) = at.filter(|n| *n != function) {
        let kind = n.kind();
        let comprehends = any(kind, &["comprehension", "generator_expression"]);
        // These have no scopes but functions.
        let loose = matches!(lang, Lang::Python | Lang::Php | Lang::Ruby | Lang::Bash);
        let block = kind == "block"
            || any(
                kind,
                &["_block", "compound_statement", "statements", "catch"],
            )
            || matches!(
                kind,
                "for_statement"
                    | "for_expression"
                    | "for_in_statement"
                    | "foreach_statement"
                    | "enhanced_for_statement"
                    | "match_arm"
                    | "switch_section"
            )
            || lang == Lang::Rust && matches!(kind, "if_expression" | "while_expression");
        if kind.contains("param") {
            return whole;
        }
        if n != name && (comprehends || !loose && block && !kind.contains("formal")) {
            return n.byte_range();
        }
        at = n.parent();
    }
    whole
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Every place in a parsed file that declares `name`, in order.
pub fn declared(text: &str, tree: &Tree, lang: Lang, name: &str) -> Vec<Declared> {
    let mut out = Vec::new();
    if name.is_empty() {
        return out;
    }
    for (start, _) in text.match_indices(name) {
        let end = start + name.len();
        let before = text[..start].chars().next_back();
        let after = text[end..].chars().next();
        if before.is_some_and(is_word) || after.is_some_and(is_word) {
            continue;
        }
        let Some(node) = leaf(tree, start, end) else {
            continue;
        };
        let own = field_of_self(node, text);
        let Some(by) = own.or_else(|| declaration(node, text, lang)) else {
            continue;
        };
        // A function's own name is known around it, not in it.
        let names_it = by.child_by_field_name("name") == Some(node) && is_function(by.kind());
        let function = function_around(if names_it { by } else { node }, lang);
        let scope = function.filter(|_| own.is_none());
        let kind = by.kind();
        let lets = [
            "let_declaration",
            "declarator",
            "short_var",
            "assignment",
            "_spec",
        ];
        let late = any(kind, &lets) || kind == "variable_declaration" || kind == "declaration";
        out.push(Declared {
            name: start..end,
            scope: scope.map(|f| scope_of(node, by, f, lang, names_it)),
            whole: if late { by.byte_range() } else { start..end },
            assigned: kind.starts_with("assignment") || kind == "variable_assignment",
            early: kind == "for_in_clause",
        });
    }
    out
}

fn scope_of(node: Node, by: Node, function: Node, lang: Lang, names_it: bool) -> Range<usize> {
    let from = if names_it { by.parent() } else { Some(by) };
    scope(node, from.unwrap_or(by), function, lang)
}

/// The name that lies there: a leaf, or a leaf with a sign before it (`$x`).
fn leaf(tree: &Tree, start: usize, end: usize) -> Option<Node<'_>> {
    let node = tree
        .root_node()
        .named_descendant_for_byte_range(start, end)?;
    let quoted = any(node.kind(), &["string", "comment", "template", "text"]);
    (!quoted && node.start_byte() <= start && node.end_byte() == end && node.child_count() <= 1)
        .then_some(node)
}

/// Declarations that belong to a type or a file: other files can use these.
pub fn members(text: &str, tree: &Tree, lang: Lang, name: &str) -> Vec<Range<usize>> {
    let all = declared(text, tree, lang, name).into_iter();
    let mut out: Vec<_> = all.filter(|d| d.scope.is_none()).collect();
    // `self.x = 1` in several places: the first makes it.
    let first = out.iter().position(|d| d.assigned);
    let mut i = 0;
    out.retain(|d| {
        i += 1;
        !d.assigned || first == Some(i - 1)
    });
    out.into_iter().map(|d| d.name).collect()
}

/// What `name` means at a byte in the file.
pub fn meaning(text: &str, tree: &Tree, lang: Lang, name: &str, at: usize) -> Meaning {
    let from = at.saturating_sub(name.len());
    let near = text.get(from..).unwrap_or_default().match_indices(name);
    let here = near
        .map(|(i, _)| from + i)
        .find(|s| (*s..=*s + name.len()).contains(&at));
    let Some(node) = here.and_then(|s| leaf(tree, s, s + name.len())) else {
        return Meaning::Other;
    };
    if let Some((parent, field)) = hold(node) {
        let kind = parent.kind();
        let part = matches!(
            field,
            "field" | "property" | "attribute" | "suffix" | "key" | "method"
        );
        let called = field == "name" && any(kind, &["access", "invocation", "argument"]);
        // Kotlin has no names for the sides of its dot.
        let dotted = kind == "navigation_expression" && node.prev_sibling().is_some();
        let own = ["object", "value", "expression", "argument"]
            .iter()
            .filter_map(|f| parent.child_by_field_name(f))
            .any(|o| matches!(&text[o.byte_range()], "self" | "this" | "$this"));
        if part || called || dotted {
            return if own { Meaning::Other } else { Meaning::Member };
        }
    }
    let at = node.start_byte();
    let inside = |r: &Range<usize>| r.contains(&at);
    let locals: Vec<Declared> = declared(text, tree, lang, name)
        .into_iter()
        .filter(|d| d.scope.as_ref().is_some_and(inside))
        .collect();
    let pick = |fits: &dyn Fn(&Declared) -> bool| {
        let narrow = |d: &&Declared| d.scope.as_ref().map_or(usize::MAX, ExactSizeIterator::len);
        let size = locals
            .iter()
            .filter(|d| fits(d))
            .map(|d| narrow(&d))
            .min()?;
        let mut same = locals.iter().filter(|d| fits(d) && narrow(d) == size);
        let first = same.next()?;
        // A later `let` hides an earlier one; a later assignment is the same variable.
        let last = same.next_back().filter(|d| !d.assigned);
        Some(last.unwrap_or(first).name.clone())
    };
    let known = |d: &Declared| {
        d.name.contains(&at) || d.early || d.name.start <= at && !d.whole.contains(&at)
    };
    match pick(&known).or_else(|| pick(&|_| true)) {
        Some(name) => Meaning::Local(name),
        None => Meaning::Other,
    }
}

fn parsed(path: &Path, text: &str) -> Option<(Lang, Rope, Tree)> {
    let lang = Lang::detect(path).filter(|l| l.has_definitions())?;
    let rope = Rope::from_str(text);
    let (_, tree) = parse_now(lang, &rope)?;
    Some((lang, rope, tree))
}

/// The same for a file's text. Parses it: not for the thread that draws.
pub fn meaning_in_text(path: &Path, text: &str, name: &str, at: usize) -> Meaning {
    match parsed(path, text) {
        Some((lang, _, tree)) => meaning(text, &tree, lang, name, at),
        None => Meaning::Other,
    }
}

/// What a file defines under a name for others to use, and what each is. Parses it, too.
pub fn defined_in_text(path: &Path, text: &str, name: &str) -> Vec<(Range<usize>, &'static str)> {
    let Some((lang, rope, tree)) = parsed(path, text) else {
        return Vec::new();
    };
    let listed = lang.tags().map(|t| symbols::definitions(&rope, &tree, &t));
    let mut out: Vec<_> = listed
        .into_iter()
        .flatten()
        .filter(|d| d.name == name)
        .map(|d| (d.bytes, d.kind.label()))
        .collect();
    for r in members(text, &tree, lang, name) {
        if !out.iter().any(|(o, _)| o.start < r.end && r.start < o.end) {
            out.push((r, "value"));
        }
    }
    out.sort_by_key(|(r, _)| r.start);
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// `«` is where the name is used, `»` where it is declared; both stand before it.
    fn check(file: &str, marked: &str) -> Result<(), String> {
        let (mut text, mut from, mut to) = (String::new(), None, None);
        for c in marked.chars() {
            match c {
                '«' => from = Some(text.len()),
                '»' => to = Some(text.len()),
                c => text.push(c),
            }
        }
        let from = from.unwrap();
        let name: String = text[from..]
            .chars()
            .take_while(|c| is_word(*c) || "$@".contains(*c))
            .collect();
        let lang = Lang::detect(Path::new(file)).unwrap();
        let (_, tree) = parse_now(lang, &Rope::from_str(&text)).unwrap();
        let got = match meaning(&text, &tree, lang, &name, from + 1.min(name.len())) {
            Meaning::Local(r) => Some(r.start),
            _ => {
                let all = members(&text, &tree, lang, &name);
                (all.len() == 1).then(|| all[0].start)
            }
        };
        match got == to {
            true => Ok(()),
            false => Err(format!("{file}: {marked}\n   {name}: {got:?}, not {to:?}")),
        }
    }

    #[test]
    fn names_lead_to_what_declares_them() {
        let samples = [
            // C#: the names of records, their parts, fields, properties, parameters, variables.
            ("a.cs", "record »Todo(int Id); class S { «Todo t; }"),
            (
                "a.cs",
                "record Todo(int »Id); class S { void M(Todo t) { f(t.«Id); } }",
            ),
            ("a.cs", "class S { int »_last; void M() { ++«_last; } }"),
            (
                "a.cs",
                "class S { int »Size { get; set; } void M() { f(«Size); } }",
            ),
            (
                "a.cs",
                "class S { void M(int »id) { f(«id); } void N(int id) {} }",
            ),
            (
                "a.cs",
                "class S { void M(int id) { } void N(int »id) { f(«id); } }",
            ),
            (
                "a.cs",
                "class S { void M() { var »x = 1; if (x > 0) { f(«x); } } }",
            ),
            (
                "a.cs",
                "class S { void M() { foreach (var »y in z) { f(«y); } } }",
            ),
            (
                "a.cs",
                "class S { void M() { var w = 1; z.Map(»w => «w + 1); } }",
            ),
            (
                "a.cs",
                "class S { void M(int w) { z.Map((int »w) => «w + 1); } }",
            ),
            ("a.cs", "class S { void M() { if (a is T »t) { f(«t); } } }"),
            (
                "a.cs",
                "class S { void M() { int.TryParse(s, out var »n); f(«n); } }",
            ),
            ("a.cs", "class S { void M() { var (d, »e) = p; f(«e); } }"),
            ("a.cs", "enum K { »One } class S { K k = K.«One; }"),
            // Rust.
            ("a.rs", "fn m(»id: u8) { f(«id) }"),
            ("a.rs", "fn m() { let x = 1; let »x = x + 1; f(«x) }"),
            ("a.rs", "fn m() { let »x = 1; let x = «x + 1; }"),
            ("a.rs", "fn m() { let »x = 1; { let x = 2; } f(«x) }"),
            ("a.rs", "fn m(x: u8) { if let Some(»x) = y { f(«x) } }"),
            ("a.rs", "fn m(»x: u8) { if let Some(x) = y { } f(«x) }"),
            ("a.rs", "fn m() { q.map(|»w| «w) }"),
            (
                "a.rs",
                "fn m(n: u8) { match r { E::One(»n) => «n, _ => 0 } }",
            ),
            ("a.rs", "fn m() { let P { »f, .. } = p; g(«f) }"),
            ("a.rs", "struct S { »f: u8 } fn m(s: S, f: u8) { s.«f }"),
            ("a.rs", "const »C: u8 = 1; fn m() { f(«C) }"),
            ("a.rs", "enum E { »Two } fn m() { E::«Two; }"),
            ("a.rs", "fn m(&(ref a, »b): &P) { «b; }"),
            // TypeScript and JavaScript.
            ("a.ts", "const »x = 1; function m() { f(«x) }"),
            ("a.ts", "function m({ a, b: »c }: P) { f(«c) }"),
            ("a.ts", "function m(...»rest) { f(«rest) }"),
            ("a.ts", "function m() { for (const »i of y) { f(«i) } }"),
            ("a.ts", "function m() { z.map(»w => «w) }"),
            ("a.ts", "function m() { try {} catch (»err) { f(«err) } }"),
            ("a.ts", "function m() { const [»d] = e; f(«d) }"),
            ("a.ts", "class A { »size = 1; m() { f(this.«size) } }"),
            (
                "a.ts",
                "interface I { »name: string } function m(i: I) { f(i.«name) }",
            ),
            (
                "a.tsx",
                "function A({ »open }: P) { return <B open={«open} /> }",
            ),
            (
                "a.js",
                "class A { constructor() { this.»z = 1 } m() { f(this.«z) } }",
            ),
            // Python.
            ("a.py", "def m(self, »id, k=1):\n    f(«id)\n"),
            ("a.py", "def m(self, »k=1):\n    f(«k)\n"),
            ("a.py", "def m():\n    »y = 1\n    y = 2\n    f(«y)\n"),
            (
                "a.py",
                "def m():\n    for i in x:\n        »y = i\n    f(«y)\n",
            ),
            ("a.py", "def m():\n    with o() as »h:\n        f(«h)\n"),
            ("a.py", "def m(e):\n    q = [«e for »e in y]\n"),
            (
                "a.py",
                "class A:\n    def i(self):\n        self.»z = 1\n    def m(self):\n        f(self.«z)\n",
            ),
            ("a.py", "»X = 1\ndef m():\n    f(«X)\n"),
            // Go.
            ("a.go", "package m\nfunc M() { x, »err := f(); g(«err) }"),
            (
                "a.go",
                "package m\nfunc M() { for _, »v := range x { g(«v) } }",
            ),
            ("a.go", "package m\nfunc (»r *S) M() { g(«r) }"),
            (
                "a.go",
                "package m\ntype S struct { »F int }\nfunc M(s S) { g(s.«F) }",
            ),
            // The rest.
            ("A.java", "class A { int »size; void m() { f(«size); } }"),
            ("A.java", "class A { void m(int »id) { f(«id); } }"),
            (
                "A.java",
                "class A { void m() { for (var »i : z) { f(«i); } } }",
            ),
            ("a.kt", "class A(val »api: B) { fun m() { f(«api) } }"),
            ("a.kt", "class A { fun m(»id: Int) { f(«id) } }"),
            ("a.kt", "class A { fun m() { val »x = 1; f(«x) } }"),
            ("a.swift", "class A { func m(»id: Int) { f(«id) } }"),
            ("a.swift", "class A { func m() { let »x = 1; f(«x) } }"),
            ("a.php", "<?php class A { function m($»id) { f($«id); } }"),
            (
                "a.php",
                "<?php function m() { foreach ($x as $»i) { f($«i); } }",
            ),
            ("a.rb", "class A\n  def m(»id)\n    f(«id)\n  end\nend"),
            ("a.rb", "def m\n  z.each { |»w| f(«w) }\nend"),
            ("a.c", "int m(int id, char *»p) { return f(«p); }"),
            ("a.c", "int m() { int *»y, z[3]; return f(«y); }"),
            (
                "a.c",
                "struct S { int »f; }; int m(struct S *s) { return s->«f; }",
            ),
            ("a.lua", "function m(»id) f(«id) end"),
            ("a.dart", "class A { void m(int »id) { f(«id); } }"),
        ];
        let wrong: Vec<String> = samples
            .iter()
            .filter_map(|(file, text)| check(file, text).err())
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn uses_are_not_declarations() {
        let samples = [
            ("a.cs", "class S { void M() { f(«q); } }"),
            ("a.cs", "class S { void M() { f(q: 1); f(«q); } }"),
            ("a.rs", "fn m() { match r { «None => 1, _ => 2 } }"),
            ("a.ts", "function m() { const h = { k: 1 }; f(«k) }"),
            ("a.ts", "function m() { a = 1; f(«a) }"),
            ("a.py", "f(name=1)\ng(«name)\n"),
            ("a.py", "# x = 1\ns = 'x'\nf(«x)\n"),
        ];
        for (file, text) in samples {
            assert_eq!(check(file, text), Ok(()));
        }
    }
}
