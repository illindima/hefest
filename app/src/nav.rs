//! Going to definitions, and back.
//!
//! A running language server is asked first (`lsp.rs`). Without one: a whole-word search finds the files that mention the
//! name, and each is parsed for what it defines. The terminal app does the same.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Context, Window};
use hefest_core::model::find::{Hit, SearchQuery};
use hefest_editor::Lang;
use hefest_editor::symbols::definitions_in_text;

use crate::workspace::Workspace;

/// Files parsed for one name, at most.
const MAX_FILES: usize = 2000;
const DEPTH: usize = 100;

/// A file, and a 0-based line and column in it.
pub type Place = (PathBuf, usize, usize);

#[derive(Default)]
pub struct Nav {
    back: Vec<Place>,
    forward: Vec<Place>,
    generation: u64,
    cancel: Arc<AtomicBool>,
}

impl Workspace {
    fn here(&self, cx: &Context<Self>) -> Option<Place> {
        let e = self.editor()?.read(cx);
        let (line, col) = e.place();
        Some((e.path()?.clone(), line, col))
    }

    /// Remembers this place before going to another.
    pub fn push_nav(&mut self, cx: &mut Context<Self>) {
        if let Some(here) = self.here(cx) {
            if self.nav.back.last() != Some(&here) {
                self.nav.back.push(here);
            }
            if self.nav.back.len() > DEPTH {
                self.nav.back.remove(0);
            }
            self.nav.forward.clear();
        }
    }

    pub fn open_at(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file(path, window, cx);
        if let Some(e) = self.editor().cloned()
            && e.read(cx).path().is_some_and(|p| p == path)
        {
            e.update(cx, |e, cx| e.go(line, col, cx));
        }
    }

    pub fn navigate(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.here(cx);
        let (from, to) = if back {
            (&mut self.nav.back, &mut self.nav.forward)
        } else {
            (&mut self.nav.forward, &mut self.nav.back)
        };
        match from.pop() {
            Some((path, line, col)) => {
                to.extend(here);
                self.open_at(&path, line, col, window, cx);
            }
            None => {
                let way = if back { "back" } else { "forward" };
                self.say(format!("Nothing to go {way} to"), cx);
            }
        }
    }

    pub fn go_to_definition(&mut self, cx: &mut Context<Self>) {
        let word = self
            .editor()
            .and_then(|e| e.read(cx).ed.word_under_cursor(&e.read(cx).doc()));
        let (Some(word), Some(here)) = (word, self.here(cx)) else {
            self.say(
                "Put the cursor on a name to go to its definition".into(),
                cx,
            );
            return;
        };
        self.nav.cancel.store(true, Ordering::Relaxed);
        self.nav.generation += 1;
        if !self.ask_definition(&word, &here, cx) {
            self.search_definition(word, here, cx);
        }
    }

    /// The number of the lookup under way; answers to earlier ones come too late.
    pub fn lookup(&self) -> u64 {
        self.nav.generation
    }

    /// Looks for a definition in the text of the files, without a language server.
    pub fn search_definition(&mut self, word: String, here: Place, cx: &mut Context<Self>) {
        self.nav.cancel = Arc::default();
        self.nav.generation += 1;
        let (generation, cancel) = (self.nav.generation, self.nav.cancel.clone());
        let root = self.index.root().to_path_buf();
        let files: Vec<String> = self
            .index
            .files()
            .iter()
            .filter(|f| Lang::detect(Path::new(f)).is_some_and(Lang::has_definitions))
            .cloned()
            .collect();
        // Text as edited wins over the file on disk.
        let open: HashMap<PathBuf, String> = self
            .editors()
            .filter_map(|e| {
                let doc = &e.read(cx).doc();
                Some((doc.path.clone()?, doc.text().to_string()))
            })
            .collect();
        let (name, from) = (word.clone(), here.0.clone());
        self.job(
            move || definitions(&root, &files, &open, &from, &name, &cancel),
            move |this, found, window, cx| {
                if this.nav.generation == generation {
                    this.on_definitions(word, here, found, window, cx);
                }
            },
            cx,
        );
    }

    pub fn on_definitions(
        &mut self,
        word: String,
        here: Place,
        mut found: Vec<(PathBuf, Hit)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Prefer the language the name was used in.
        let family = |p: &Path| Lang::detect(p).map(Lang::family);
        let same = |d: &(PathBuf, Hit)| family(&d.0) == family(&here.0);
        if found.iter().any(same) {
            found.retain(same);
        }
        let on_it = found.iter().any(|(p, h)| {
            let name = h.col..=h.col + word.chars().count();
            *p == here.0 && h.line == here.1 + 1 && name.contains(&here.2)
        });
        if on_it {
            // Already there: show where it is used.
            self.usages_of(word, window, cx);
            return;
        }
        found.sort_by_key(|(p, h)| (*p != here.0, h.rel.clone(), h.line));
        match found.as_slice() {
            [] => {
                self.say(
                    format!("No definition of {word} here. These are its uses."),
                    cx,
                );
                self.usages_of(word, window, cx);
            }
            [(path, h)] => {
                self.push_nav(cx);
                self.open_at(path, h.line - 1, h.col, window, cx);
            }
            many => {
                let title = format!("{} definitions of {word}", many.len());
                let hits = found.into_iter().map(|(_, h)| h).collect();
                self.show_hits(title, hits, window, cx);
            }
        }
    }
}

fn definitions(
    root: &Path,
    files: &[String],
    open: &HashMap<PathBuf, String>,
    here: &Path,
    word: &str,
    cancel: &AtomicBool,
) -> Vec<(PathBuf, Hit)> {
    let query = SearchQuery {
        pattern: word.to_string(),
        whole_word: true,
        case_sensitive: Some(true),
        ..SearchQuery::default()
    };
    let mut mention = BTreeSet::from([here.to_path_buf()]);
    let _ = hefest_fs::search::search(root, files, &query, 50_000, cancel, |hits| {
        mention.extend(hits.iter().map(|h| root.join(&h.rel)));
    });
    let mut out = Vec::new();
    for path in mention.into_iter().take(MAX_FILES) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let text = match open.get(&path) {
            Some(t) => t.clone(),
            None => match hefest_sys::files::read(&path, hefest_sys::files::LARGE) {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(_) => continue,
            },
        };
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let rel = rel.to_string_lossy().into_owned();
        for d in definitions_in_text(&path, &text) {
            if d.name != word {
                continue;
            }
            let line = text.lines().nth(d.line).unwrap_or_default();
            let indent = line.len() - line.trim_start().len();
            let at = line
                .char_indices()
                .nth(d.col)
                .map_or(line.len(), |(i, _)| i)
                .saturating_sub(indent);
            let shown = line.trim().to_string();
            let end = (at + word.len()).min(shown.len());
            out.push((
                path.clone(),
                Hit {
                    rel: rel.clone(),
                    line: d.line + 1,
                    col: d.col,
                    ranges: (at < end).then_some(at..end).into_iter().collect(),
                    text: shown,
                },
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn finds_definitions_in_edited_text() {
        let root = std::env::temp_dir().join(format!("hefest-app-nav-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.rs"), "pub fn forge() {}\n").unwrap();
        std::fs::write(root.join("b.rs"), "fn main() { forge(); }\n").unwrap();
        let files = ["a.rs", "b.rs"].map(String::from);
        let open = HashMap::from([(root.join("a.rs"), "\n  pub fn forge() {}\n".to_string())]);
        let here = root.join("b.rs");
        let found = definitions(
            &root,
            &files,
            &open,
            &here,
            "forge",
            &AtomicBool::new(false),
        );
        assert_eq!(found.len(), 1);
        let hit = &found[0].1;
        assert_eq!((hit.rel.as_str(), hit.line, hit.col), ("a.rs", 2, 9));
        assert_eq!(&hit.text[hit.ranges[0].clone()], "forge");
        std::fs::remove_dir_all(root).unwrap();
    }
}
