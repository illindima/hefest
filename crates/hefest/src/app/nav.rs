//! Go to definition and back / forward navigation.
//!
//! A running language server is asked first (`lsp.rs`). Without one, or when it has no
//! answer, definitions come from tree-sitter: a whole-word text search
//! finds the files that mention the name, then each one (in a language that has a
//! definitions query) is parsed and its definitions read. On a definition already, the
//! command shows the usages instead, as JetBrains IDEs do.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use hefest_core::model::find::{Hit, SearchQuery};
use hefest_core::{Action, StatusLevel};
use hefest_editor::Lang;
use hefest_editor::symbols::definitions_in_text;
use hefest_ui::FindPopup;

use super::App;
use crate::services::AppMsg;

/// Files parsed per lookup, at most (the ones mentioning the name, nearest first).
const MAX_CANDIDATES: usize = 2000;
/// Places remembered for back / forward.
const NAV_DEPTH: usize = 100;

/// A place in a file: 0-based line and char column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Location {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
}

/// A definition found for a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Definition {
    pub at: Location,
    pub rel: String,
    /// The kind and the trimmed line, and the name's byte range in that text.
    pub text: String,
    pub name: std::ops::Range<usize>,
}

/// Back and forward stacks, and the lookup in flight.
#[derive(Debug, Default)]
pub(crate) struct Nav {
    back: Vec<Location>,
    forward: Vec<Location>,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
}

impl App {
    fn here(&self) -> Option<Location> {
        let (path, line, col) = self.panes.get(self.state.focused())?.location()?;
        Some(Location { path, line, col })
    }

    /// Remembers where the cursor is before a jump.
    pub(super) fn push_nav(&mut self) {
        if let Some(here) = self.here() {
            if self.nav.back.last() != Some(&here) {
                self.nav.back.push(here);
            }
            if self.nav.back.len() > NAV_DEPTH {
                self.nav.back.remove(0);
            }
            self.nav.forward.clear();
        }
    }

    /// Opens `path` with the cursor at `line`, `col`.
    pub(super) fn open_at(&mut self, path: PathBuf, line: usize, col: usize) {
        self.pending_col = Some((path.clone(), line, col));
        self.dispatch(Action::OpenFile {
            path,
            line: Some(line),
        });
    }

    pub(super) fn navigate(&mut self, back: bool) {
        let target = if back {
            self.nav.back.pop()
        } else {
            self.nav.forward.pop()
        };
        let Some(target) = target else {
            let msg = if back {
                "Nothing to go back to"
            } else {
                "Nothing to go forward to"
            };
            self.set_status(msg, StatusLevel::Info);
            return;
        };
        if let Some(here) = self.here() {
            let other = if back {
                &mut self.nav.forward
            } else {
                &mut self.nav.back
            };
            other.push(here);
        }
        self.open_at(target.path, target.line, target.col);
    }

    pub(super) fn goto_definition(&mut self) {
        let pane = self.panes.get(self.state.focused());
        let word = pane.and_then(|p| p.search_seed(true));
        let here = self.here();
        let Some(word) = word else {
            self.set_status(
                "Put the cursor on a name to go to its definition",
                StatusLevel::Info,
            );
            return;
        };
        self.stop_lookup();
        if !here.as_ref().is_some_and(|h| self.ask_definition(&word, h)) {
            self.search_definition(word, here);
        }
    }

    /// Whatever is being looked up is not wanted any more. The number of the next lookup.
    pub(super) fn stop_lookup(&mut self) -> u64 {
        if let Some(c) = self.nav.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.nav.generation += 1;
        self.nav.generation
    }

    pub(super) fn current_lookup(&self) -> u64 {
        self.nav.generation
    }

    /// Looks for a definition in the text of the files, without a language server.
    pub(super) fn search_definition(&mut self, word: String, here: Option<Location>) {
        let generation = self.stop_lookup();
        let cancel = Arc::new(AtomicBool::new(false));
        self.nav.cancel = Some(cancel.clone());

        let root = self.index.root().to_path_buf();
        let files: Vec<String> = self
            .index
            .files()
            .iter()
            .filter(|f| Lang::detect(Path::new(f)).is_some_and(Lang::has_definitions))
            .cloned()
            .collect();
        // Edited text wins over the file on disk (positions must match the editor).
        let open: HashMap<PathBuf, String> = self
            .docs
            .all()
            .filter_map(|d| {
                let d = d.borrow();
                let keep = d.is_dirty()
                    || here
                        .as_ref()
                        .is_some_and(|h| Some(&h.path) == d.path.as_ref());
                keep.then(|| Some((d.path.clone()?, d.text().to_string())))
                    .flatten()
            })
            .collect();
        self.set_status(
            format!("Looking for {word}{}", self.glyphs.ellipsis),
            StatusLevel::Info,
        );
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let defs = find_definitions(&root, &files, &open, here.as_ref(), &word, &cancel);
            if !cancel.load(Ordering::Relaxed) {
                let _ = tx.send(AppMsg::Definitions {
                    generation,
                    word,
                    from: here,
                    defs,
                });
            }
        });
    }

    pub(super) fn on_definitions(
        &mut self,
        generation: u64,
        word: String,
        from: Option<Location>,
        mut defs: Vec<Definition>,
    ) {
        if generation != self.nav.generation {
            return;
        }
        self.nav.cancel = None;
        self.state.status = None;
        // Prefer the language of the file the name was used in.
        let family = from
            .as_ref()
            .and_then(|f| Lang::detect(&f.path))
            .map(Lang::family);
        if let Some(family) = family {
            let same = |d: &Definition| Lang::detect(&d.at.path).map(Lang::family) == Some(family);
            if defs.iter().any(same) {
                defs.retain(same);
            }
        }
        // Already on a definition: show where it is used instead.
        let on_definition = from.as_ref().is_some_and(|f| {
            defs.iter().any(|d| {
                d.at.path == f.path
                    && d.at.line == f.line
                    && (d.at.col..=d.at.col + word.chars().count()).contains(&f.col)
            })
        });
        if on_definition {
            self.find_usages_of(word);
            return;
        }
        // Nearest first: this file, then by path.
        defs.sort_by_key(|d| {
            let other_file = from.as_ref().is_none_or(|f| f.path != d.at.path);
            (other_file, d.rel.clone(), d.at.line)
        });
        match defs.len() {
            0 => {
                self.set_status(
                    format!("No definition of {word} found; showing its uses"),
                    StatusLevel::Info,
                );
                self.find_usages_of(word);
            }
            1 => {
                let d = defs.remove(0);
                self.push_nav();
                self.open_at(d.at.path, d.at.line, d.at.col);
            }
            n => {
                let hits = defs
                    .iter()
                    .map(|d| Hit {
                        rel: d.rel.clone(),
                        line: d.at.line + 1,
                        col: d.at.col,
                        text: d.text.clone(),
                        ranges: vec![d.name.clone()],
                    })
                    .collect();
                let title = format!("Definitions of {word} ({n})");
                let popup =
                    FindPopup::with_results(title, self.index.root().to_path_buf(), word, hits);
                self.find = Some(popup);
                self.dispatch(Action::ShowFindPopup);
                let wanted = self.find.as_mut().and_then(FindPopup::wants_preview);
                if let Some(path) = wanted {
                    self.load_find_preview(path);
                }
            }
        }
    }
}

/// Definitions named `word` in the files that mention it (blocking).
fn find_definitions(
    root: &Path,
    files: &[String],
    open: &HashMap<PathBuf, String>,
    here: Option<&Location>,
    word: &str,
    cancel: &AtomicBool,
) -> Vec<Definition> {
    let query = SearchQuery {
        pattern: word.to_string(),
        whole_word: true,
        case_sensitive: Some(true),
        ..SearchQuery::default()
    };
    let mut candidates: BTreeSet<PathBuf> = BTreeSet::new();
    if let Some(h) = here {
        candidates.insert(h.path.clone());
    }
    let _ = hefest_fs::search::search(root, files, &query, 50_000, cancel, |hits| {
        for h in hits {
            candidates.insert(h.rel.split('/').fold(root.to_path_buf(), |p, c| p.join(c)));
        }
    });
    let mut out = Vec::new();
    for path in candidates.into_iter().take(MAX_CANDIDATES) {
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
        let defs = definitions_in_text(&path, &text);
        if !defs.iter().any(|d| d.name == word) {
            continue;
        }
        let lines: Vec<&str> = text.lines().collect();
        let rel = hefest_ui::find::rel_for(root, &path);
        for d in defs.into_iter().filter(|d| d.name == word) {
            let line = lines.get(d.line).copied().unwrap_or_default();
            let indent = line.len() - line.trim_start().len();
            let name_byte = line
                .char_indices()
                .nth(d.col)
                .map_or(line.len(), |(i, _)| i);
            // "fn  pub fn parse(…)": the kind first, as IDEs list definitions.
            let prefix = format!("{:<9} ", d.kind.label());
            let start = prefix.len() + name_byte.saturating_sub(indent);
            out.push(Definition {
                at: Location {
                    path: path.clone(),
                    line: d.line,
                    col: d.col,
                },
                rel: rel.clone(),
                text: format!("{prefix}{}", line.trim()),
                name: start..start + word.len(),
            });
        }
    }
    out
}
