//! Finding where things are defined without a language server, for both versions of Hefest.
//!
//! A whole-word search finds the files that mention a name, and each is parsed for what it
//! defines. Pages have more to them (`hefest_editor::markup`): a tag leads to its component,
//! an attribute to an input or a directive, a CSS class to its rules, a name in a template to
//! the component's class, and a path to the file.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use hefest_core::model::files::Places;
use hefest_core::model::find::{Hit, SearchQuery};
use hefest_editor::Lang;
use hefest_editor::markup::{self, Part, PartKind, Thing};
use hefest_editor::symbols::definitions_in_text;

/// Files read for one name, at most.
const MAX_FILES: usize = 2000;
const MAX_HITS: usize = 50_000;

/// Something to look for, and where it was seen.
#[derive(Debug)]
pub struct Question {
    pub places: Places,
    /// Every file there is, as `places` calls them.
    pub files: Vec<String>,
    /// Files as they are being edited: these texts win over the disk.
    pub open: HashMap<PathBuf, String>,
    pub here: PathBuf,
    /// 0-based, in characters.
    pub line: usize,
    pub col: usize,
    /// The name under the cursor.
    pub word: String,
}

/// A place where it is defined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub path: PathBuf,
    /// Its line, with the name marked.
    pub hit: Hit,
    /// `component`, `fn`: what it is, in a word.
    pub kind: &'static str,
}

impl Question {
    fn text(&self, path: &Path) -> Option<String> {
        if let Some(text) = self.open.get(path) {
            return Some(text.clone());
        }
        let bytes = hefest_sys::files::read(path, hefest_sys::files::LARGE).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The files that say a word, among those that `suit`.
    fn mention(
        &self,
        word: &str,
        suit: impl Fn(&Path) -> bool,
        cancel: &AtomicBool,
    ) -> Vec<(PathBuf, String)> {
        let query = SearchQuery {
            pattern: word.to_string(),
            whole_word: true,
            case_sensitive: Some(true),
            ..SearchQuery::default()
        };
        let files = self.files.iter().filter(|f| suit(Path::new(f)));
        let files: Vec<String> = files.cloned().collect();
        // What is not saved yet is not on disk, and what is on disk may be gone.
        let open = self.open.keys().filter(|p| suit(p));
        let mut found: BTreeSet<PathBuf> = open.cloned().collect();
        let _ = hefest_fs::search::search(&self.places, &files, &query, MAX_HITS, cancel, |hits| {
            found.extend(hits.iter().map(|h| self.places.abs(&h.rel)));
        });
        let read = found.into_iter().take(MAX_FILES).filter_map(|p| {
            let text = (!cancel.load(Ordering::Relaxed)).then(|| self.text(&p))??;
            text.contains(word).then_some((p, text))
        });
        read.collect()
    }

    /// A range of bytes in a file as a place to show.
    fn found(&self, path: &Path, text: &str, r: Range<usize>, kind: &'static str) -> Definition {
        let from = text[..r.start].rfind('\n').map_or(0, |i| i + 1);
        let to = text[from..].find('\n').map_or(text.len(), |i| from + i);
        let line = &text[from..to];
        let indent = line.len() - line.trim_start().len();
        let shown = line.trim().to_string();
        let at = |byte: usize| byte.saturating_sub(from + indent).min(shown.len());
        let name = at(r.start)..at(r.end);
        Definition {
            path: path.to_path_buf(),
            kind,
            hit: Hit {
                rel: self.places.show(path),
                line: text[..from].matches('\n').count() + 1,
                col: text[from..r.start].chars().count(),
                ranges: (!name.is_empty()).then_some(name).into_iter().collect(),
                text: shown,
            },
        }
    }

    fn file(&self, path: &Path, kind: &'static str) -> Definition {
        let text = self.text(path).unwrap_or_default();
        self.found(path, &text, 0..0, kind)
    }

    /// The parts that scripts mentioning a word declare, if they are `wanted`.
    fn parts(
        &self,
        word: &str,
        cancel: &AtomicBool,
        wanted: impl Fn(&Path, &Part) -> bool,
    ) -> Vec<(PathBuf, String, Part)> {
        let mut out = Vec::new();
        for (path, text) in self.mention(word, markup::is_script, cancel) {
            for part in markup::parts(&text) {
                if wanted(&path, &part) {
                    out.push((path.clone(), text.clone(), part));
                }
            }
        }
        out
    }

    /// The components a page is the template of.
    fn components_of(&self, page: &Path, cancel: &AtomicBool) -> Vec<(PathBuf, String, Part)> {
        let Some(name) = page.file_name().and_then(|n| n.to_str()) else {
            return Vec::new();
        };
        self.parts(name, cancel, |script, part| {
            let template = part.template.as_deref();
            template.is_some_and(|t| beside(script, t).as_deref() == Some(page))
        })
    }
}

/// The file a relative path in another one means.
fn beside(file: &Path, path: &str) -> Option<PathBuf> {
    let mut out = file.parent()?.to_path_buf();
    // `?raw` and `#icon` are not part of the name.
    let path = path.split(['?', '#']).next()?;
    for part in Path::new(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(name) => out.push(name),
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// The file a path in quotes means: scripts leave the ending out.
fn named_file(here: &Path, path: &str) -> Option<PathBuf> {
    let whole = beside(here, path)?;
    if whole.is_file() {
        return Some(whole);
    }
    let name = whole.file_name()?.to_str()?;
    let endings = [
        "ts", "tsx", "js", "jsx", "mts", "mjs", "vue", "svelte", "d.ts", "json", "scss", "css",
        "sass", "less",
    ];
    let with = |e: &&str| whole.with_file_name(format!("{name}.{e}"));
    // TypeScript is imported by the name it gets as JavaScript.
    let source = name.strip_suffix(".js").map(|n| format!("{n}.ts"));
    let source = source.map(|n| whole.with_file_name(n));
    let partial = |e: &&str| whole.with_file_name(format!("_{name}.{e}"));
    let index = |e: &&str| whole.join(format!("index.{e}"));
    let mut all = source
        .into_iter()
        .chain(endings.iter().map(with))
        .chain(["scss", "sass"].iter().map(partial))
        .chain(["ts", "tsx", "js", "jsx", "vue"].iter().map(index));
    all.find(|p| p.is_file())
}

fn kind(part: &Part) -> &'static str {
    match part.kind {
        PartKind::Component => "component",
        PartKind::Directive => "directive",
        PartKind::Pipe => "pipe",
    }
}

/// Where the thing at a place is defined. Reads files: not for the thread that draws.
pub fn definitions(q: &Question, cancel: &AtomicBool) -> Vec<Definition> {
    let text = q.text(&q.here).unwrap_or_default();
    let at = byte_of(&text, q.line, q.col);
    let found = markup::spot(&q.here, &text, at);
    let mut out = match found.map(|s| s.thing) {
        Some(Thing::File(path)) => {
            let file = named_file(&q.here, &path);
            return file.map(|f| q.file(&f, "file")).into_iter().collect();
        }
        Some(Thing::Tag(tag)) => tags(q, &tag, cancel),
        Some(Thing::Attribute { tag, name, others }) => {
            return attributes(q, &tag, &name, &others, cancel);
        }
        Some(Thing::Pipe(name)) => {
            let all = q.parts(&name, cancel, |_, p| p.pipe.as_deref() == Some(&name));
            let one = |(path, text, p): &(PathBuf, String, Part)| {
                q.found(path, text, p.class.clone(), "pipe")
            };
            return all.iter().map(one).collect();
        }
        Some(Thing::Class(class)) => return classes(q, &text, &class, at, cancel),
        Some(Thing::Name { name, inner }) => names(q, &text, &name, inner, at, cancel),
        None => Vec::new(),
    };
    if out.is_empty() {
        out = symbols(q, cancel);
    }
    out
}

fn byte_of(text: &str, line: usize, col: usize) -> usize {
    let mut from = 0;
    for l in text.split_inclusive('\n').take(line) {
        from += l.len();
    }
    let rest = &text[from..];
    let mut chars = rest.char_indices();
    from + chars.nth(col).map_or(rest.len(), |(i, _)| i)
}

/// The components a tag stands for.
fn tags(q: &Question, tag: &str, cancel: &AtomicBool) -> Vec<Definition> {
    let all = q.parts(tag, cancel, |_, p| p.is_tag(tag));
    let mut out: Vec<_> = all
        .iter()
        .map(|(path, text, p)| q.found(path, text, p.class.clone(), kind(p)))
        .collect();
    if out.is_empty() {
        // Vue, Svelte, Astro and Blazor name them after their files.
        let pascal = markup::pascal(tag);
        let files = q.files.iter().filter(|f| {
            let p = Path::new(f.as_str());
            let own = markup::is_page(p) && !p.extension().is_some_and(|e| e == "html");
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            own && (stem == tag || stem == pascal)
        });
        out = files
            .map(|f| q.file(&q.places.abs(f), "component"))
            .collect();
    }
    out
}

/// The inputs and outputs an attribute sets, or the directive it brings.
fn attributes(
    q: &Question,
    tag: &str,
    name: &str,
    others: &[String],
    cancel: &AtomicBool,
) -> Vec<Definition> {
    let mut on: Vec<String> = others.to_vec();
    on.push(name.to_string());
    // Whoever is on the tag is mentioned by the tag's name, or by an attribute's.
    let mut seen = BTreeSet::new();
    let mut all = Vec::new();
    for word in std::iter::once(tag).chain(on.iter().map(String::as_str)) {
        for (path, text, part) in q.parts(word, cancel, |_, p| p.is_on(tag, &on)) {
            if seen.insert((path.clone(), part.class.start)) {
                all.push((path, text, part));
            }
        }
    }
    let mut out = Vec::new();
    // `[(value)]` sets `value` and hears `valueChange`; a model has one name for both.
    let model = name.strip_suffix("Change");
    for name in std::iter::once(name).chain(model) {
        for (path, text, part) in &all {
            let found = part.members(text, name).into_iter();
            out.extend(found.map(|r| q.found(path, text, r, "input")));
        }
        if !out.is_empty() {
            return out;
        }
    }
    let brought = all.iter().filter(|(_, _, p)| p.is_attribute(name));
    brought
        .map(|(path, text, p)| q.found(path, text, p.class.clone(), kind(p)))
        .collect()
}

/// The rules of a CSS class: in the page itself, its component's styles, or anywhere.
fn classes(
    q: &Question,
    text: &str,
    class: &str,
    at: usize,
    cancel: &AtomicBool,
) -> Vec<Definition> {
    let rules = |path: &Path, text: &str| -> Vec<Definition> {
        let found = markup::rules(text, class).into_iter();
        found.map(|r| q.found(path, text, r, "class")).collect()
    };
    let mut out = rules(&q.here, text);
    if !out.is_empty() {
        return out;
    }
    let mut components = Vec::new();
    if markup::is_script(&q.here) {
        let own = markup::parts(text).into_iter();
        let own = own.filter(|p| p.whole.contains(&at));
        components.extend(own.map(|p| (q.here.clone(), p)));
    } else {
        let all = q.components_of(&q.here, cancel).into_iter();
        components.extend(all.map(|(path, _, p)| (path, p)));
    }
    for (path, part) in &components {
        for style in part.styles.iter().filter_map(|s| named_file(path, s)) {
            if let Some(text) = q.text(&style) {
                out.extend(rules(&style, &text));
            }
        }
    }
    if out.is_empty() {
        for (path, text) in q.mention(class, markup::is_style, cancel) {
            out.extend(rules(&path, &text));
        }
    }
    out
}

/// A name in a template: the page's own, or the component's.
fn names(
    q: &Question,
    text: &str,
    name: &str,
    inner: bool,
    at: usize,
    cancel: &AtomicBool,
) -> Vec<Definition> {
    if inner {
        return Vec::new();
    }
    let script = markup::is_script(&q.here);
    let mut components = Vec::new();
    let mut own = 0..text.len();
    if script {
        let all = markup::parts(text).into_iter();
        for p in all.filter(|p| p.whole.contains(&at)) {
            own = p.whole.start..p.class.start;
            components.push((q.here.clone(), text.to_string(), p));
        }
    }
    let page = &text[own.clone()];
    if let Some(r) = markup::local(page, name, at.saturating_sub(own.start)) {
        let r = own.start + r.start..own.start + r.end;
        return vec![q.found(&q.here, text, r, "local")];
    }
    if !script {
        components = q.components_of(&q.here, cancel);
    }
    let mut out = Vec::new();
    for (path, text, part) in &components {
        let found = part.members(text, name).into_iter();
        out.extend(found.map(|r| q.found(path, text, r, "member")));
    }
    if out.is_empty() && !script {
        // The script of a Vue or Svelte file.
        let forms = ["const ", "let ", "var ", "function ", "class "];
        for form in forms {
            for (i, _) in text.match_indices(&format!("{form}{name}")) {
                let from = i + form.len();
                let after = text[from + name.len()..].chars().next();
                if after.is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '$') {
                    out.push(q.found(&q.here, text, from..from + name.len(), "local"));
                }
            }
        }
    }
    out
}

/// What code defines under a name, in any language.
fn symbols(q: &Question, cancel: &AtomicBool) -> Vec<Definition> {
    let suit = |p: &Path| Lang::detect(p).is_some_and(Lang::has_definitions);
    let mut out = Vec::new();
    for (path, text) in q.mention(&q.word, suit, cancel) {
        let found = definitions_in_text(&path, &text).into_iter();
        let named = found.filter(|d| d.name == q.word);
        out.extend(named.map(|d| q.found(&path, &text, d.bytes, d.kind.label())));
    }
    out
}

/// From a component to its template, and from a template to its component.
pub fn other_side(q: &Question, cancel: &AtomicBool) -> Vec<Definition> {
    let Some(text) = q.text(&q.here) else {
        return Vec::new();
    };
    if !markup::is_script(&q.here) {
        let all = q.components_of(&q.here, cancel);
        let one = |(path, text, p): &(PathBuf, String, Part)| {
            q.found(path, text, p.class.clone(), "component")
        };
        return all.iter().map(one).collect();
    }
    let at = byte_of(&text, q.line, q.col);
    let mut parts = markup::parts(&text);
    parts.retain(|p| p.template.is_some());
    if parts.iter().any(|p| p.whole.contains(&at)) {
        parts.retain(|p| p.whole.contains(&at));
    }
    let files = parts.iter().filter_map(|p| p.template.as_deref());
    let files = files.filter_map(|t| named_file(&q.here, t));
    files.map(|f| q.file(&f, "template")).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const FILES: &[(&str, &str)] = &[
        (
            "src/app.ts",
            "@Component({ selector: 'shop-root', templateUrl: './app.html', styleUrl: './app.scss' })\n\
             export class App {\n  prices = signal([1]);\n  choose(n: number) {}\n}\n",
        ),
        (
            "src/app.html",
            "@let count = prices().length;\n<shop-price [amount]=\"count\" (pickedChange)=\"choose(1)\" \
             shopTip=\"x\" class=\"card wide\" />\n{{ count | money }} {{ thing.save }}\n",
        ),
        ("src/app.scss", ".card { a: b }\n"),
        ("src/other.scss", ".card { a: b }\n.wide {}\n"),
        (
            "src/price/price.ts",
            "import { x } from '../app';\n@Component({ selector: 'shop-price', template: `<b (click)=\"go()\">{{ amount() }}</b>` })\n\
             export class Price { amount = input(0); picked = model(0); go() {} }\n\
             @Directive({ selector: '[shopTip]' })\nexport class Tip {}\n\
             @Pipe({ name: 'money' })\nexport class MoneyPipe {}\n",
        ),
        ("src/save.ts", "export function save() {}\n"),
        (
            "web/Card.vue",
            "<template><my-row :a=\"title\" /></template>\n<script setup>\nconst title = 1\n</script>\n",
        ),
        ("web/MyRow.vue", "<template></template>\n"),
    ];

    /// The places for `find` in a file: the file, the line, and what is marked there.
    fn ask(file: &str, find: &str) -> Vec<(String, usize, String)> {
        asked(file, find, definitions)
    }

    fn asked(
        file: &str,
        find: &str,
        how: fn(&Question, &AtomicBool) -> Vec<Definition>,
    ) -> Vec<(String, usize, String)> {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for (name, text) in FILES {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let text = FILES.iter().find(|f| f.0 == file).unwrap().1;
        let at = text.find(find).unwrap() + 1;
        let line = text[..at].matches('\n').count();
        let col = at - text[..at].rfind('\n').map_or(0, |i| i + 1);
        let here = root.join(file);
        let word = markup::name_at(&here, text, at).map_or(find.to_string(), |n| n.0);
        let q = Question {
            places: Places::one(root.clone()),
            files: FILES.iter().map(|f| f.0.to_string()).collect(),
            // As edited: a line further down than on disk.
            open: HashMap::from([(root.join("src/save.ts"), format!("\n{}", FILES[5].1))]),
            here,
            line,
            col,
            word,
        };
        let found = how(&q, &AtomicBool::new(false)).into_iter();
        let one = |d: Definition| {
            let marked = d.hit.ranges.first().map(|r| d.hit.text[r.clone()].into());
            (d.hit.rel, d.hit.line, marked.unwrap_or_default())
        };
        found.map(one).collect()
    }

    fn at(file: &str, line: usize, name: &str) -> Vec<(String, usize, String)> {
        vec![(file.to_string(), line, name.to_string())]
    }

    #[test]
    fn templates_lead_to_their_components() {
        let page = "src/app.html";
        let price = "src/price/price.ts";
        assert_eq!(ask(page, "shop-price"), at(price, 3, "Price"));
        assert_eq!(ask(page, "amount"), at(price, 3, "amount"));
        assert_eq!(ask(page, "pickedChange"), at(price, 3, "picked"));
        assert_eq!(ask(page, "shopTip"), at(price, 5, "Tip"));
        assert_eq!(ask(page, "money"), at(price, 7, "MoneyPipe"));
        assert_eq!(ask(page, "prices()"), at("src/app.ts", 3, "prices"));
        assert_eq!(ask(page, "choose"), at("src/app.ts", 4, "choose"));
        assert_eq!(ask(page, "count | money"), at(page, 1, "count"));
        // Of something unknown: whatever has that name, as it is being edited.
        assert_eq!(ask(page, "save }}"), at("src/save.ts", 2, "save"));
    }

    #[test]
    fn classes_lead_to_the_components_own_styles_first() {
        assert_eq!(ask("src/app.html", "card"), at("src/app.scss", 1, "card"));
        assert_eq!(ask("src/app.html", "wide"), at("src/other.scss", 2, "wide"));
    }

    #[test]
    fn scripts_lead_to_files_and_from_their_own_templates() {
        assert_eq!(ask("src/app.ts", "./app.html"), at("src/app.html", 1, ""));
        assert_eq!(ask("src/app.ts", "./app.scss"), at("src/app.scss", 1, ""));
        let price = "src/price/price.ts";
        assert_eq!(ask(price, "../app"), at("src/app.ts", 1, ""));
        assert_eq!(ask(price, "amount()"), at(price, 3, "amount"));
        assert_eq!(ask(price, "go()"), at(price, 3, "go"));
    }

    #[test]
    fn components_named_after_their_files_are_found() {
        assert_eq!(ask("web/Card.vue", "my-row"), at("web/MyRow.vue", 1, ""));
        assert_eq!(ask("web/Card.vue", "title"), at("web/Card.vue", 3, "title"));
    }

    #[test]
    fn one_side_leads_to_the_other() {
        let to = |file, find| asked(file, find, other_side);
        assert_eq!(to("src/app.ts", "choose"), at("src/app.html", 1, ""));
        assert_eq!(to("src/app.html", "count"), at("src/app.ts", 2, "App"));
        assert!(to("src/save.ts", "save").is_empty());
    }
}
