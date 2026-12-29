//! Go to definition and back / forward navigation.
//!
//! Running language servers (`lsp.rs`) and the files (`hefest-nav`) are asked at the same time: a
//! server knows more, but nobody waits for one that is busy starting. A search never opens by
//! itself.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hefest_core::model::find::Hit;
use hefest_editor::Lang;
use hefest_nav::Question;
use hefest_tui_state::{Action, StatusLevel};
use hefest_tui_view::FindPopup;

use super::App;
use crate::services::AppMsg;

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
    /// The definition is only to be shown, not gone to.
    peek: bool,
    waiting: Option<Waiting>,
}

/// A name being looked up.
#[derive(Debug)]
struct Waiting {
    word: String,
    here: Option<Location>,
    /// How many servers are still thinking.
    servers: usize,
    /// What the files say, once they were read.
    found: Option<Vec<Definition>>,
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

    /// `peek`: shows it here instead.
    pub(super) fn goto_definition(&mut self, peek: bool) {
        let pane = self.panes.get(self.state.focused());
        let word = pane.and_then(|p| p.name_here());
        let (Some(word), here) = (word, self.here()) else {
            self.set_status(
                "Put the cursor on a name to go to its definition",
                StatusLevel::Info,
            );
            return;
        };
        self.stop_lookup();
        self.nav.peek = peek;
        let servers = here.as_ref().map_or(0, |h| self.ask_definition(h));
        self.set_status(
            format!("Looking for {word}{}", self.glyphs.ellipsis),
            StatusLevel::Info,
        );
        self.look_up(word, here, servers, hefest_nav::definitions);
    }

    /// From a template to its component, or from the component to its template.
    pub(super) fn goto_other_side(&mut self) {
        if let Some(here) = self.here() {
            self.stop_lookup();
            self.nav.peek = false;
            self.look_up(String::new(), Some(here), 0, hefest_nav::other_side);
        }
    }

    /// Whatever is being looked up is not wanted any more.
    pub(super) fn stop_lookup(&mut self) {
        if let Some(c) = self.nav.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.nav.generation += 1;
        self.nav.waiting = None;
    }

    pub(super) fn current_lookup(&self) -> u64 {
        self.nav.generation
    }

    /// A server knows where it is: what the files say is not needed. What was asked, if it is
    /// still wanted.
    pub(super) fn server_knows(&mut self, lookup: u64) -> Option<(String, Option<Location>)> {
        let wanted = lookup == self.nav.generation;
        let w = self.nav.waiting.take_if(|_| wanted)?;
        self.stop_lookup();
        Some((w.word, w.here))
    }

    /// A server does not know, or takes too long.
    pub(super) fn server_gave_up(&mut self, lookup: u64) {
        let wanted = lookup == self.nav.generation;
        if let Some(w) = self.nav.waiting.as_mut().filter(|_| wanted) {
            w.servers = w.servers.saturating_sub(1);
            if w.servers == 0 && w.found.is_some() {
                self.go_by_files(lookup);
            }
        }
    }

    /// What the files say, and how long it waits for the servers.
    pub(super) fn on_files_read(
        &mut self,
        lookup: u64,
        patience: impl Fn(usize) -> Option<Duration>,
        defs: Vec<Definition>,
    ) {
        let wanted = lookup == self.nav.generation;
        let Some(w) = self.nav.waiting.as_mut().filter(|_| wanted) else {
            return;
        };
        w.found = Some(defs);
        match patience(w.servers) {
            Some(Duration::ZERO) => self.go_by_files(lookup),
            Some(time) => {
                let tx = self.msg_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(time).await;
                    let _ = tx.send(AppMsg::GoByFiles(lookup));
                });
            }
            None => {}
        }
    }

    pub(super) fn go_by_files(&mut self, lookup: u64) {
        let wanted = lookup == self.nav.generation;
        if let Some(w) = self.nav.waiting.take_if(|_| wanted) {
            self.on_definitions(lookup, w.word, w.here, w.found.unwrap_or_default());
        }
    }

    fn look_up(
        &mut self,
        word: String,
        here: Option<Location>,
        servers: usize,
        how: fn(&Question, &AtomicBool) -> Vec<hefest_nav::Definition>,
    ) {
        let generation = self.nav.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.nav.waiting = Some(Waiting {
            word: word.clone(),
            here: here.clone(),
            servers,
            found: None,
        });
        self.nav.cancel = Some(cancel.clone());
        // Text as edited wins over the file on disk.
        let docs = self.docs.all();
        let open: HashMap<PathBuf, String> = docs
            .filter_map(|d| {
                let d = d.borrow();
                Some((d.path.clone()?, d.text().to_string()))
            })
            .collect();
        let at = here;
        let question = Question {
            places: self.index.places().clone(),
            files: self.index.files().to_vec(),
            open,
            line: at.as_ref().map_or(0, |h| h.line),
            col: at.as_ref().map_or(0, |h| h.col),
            here: at.map(|h| h.path).unwrap_or_default(),
            word,
        };
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let found = how(&question, &cancel);
            let patience = [0, 1].map(|servers| hefest_nav::patience(&found, servers));
            // The kind first, as in a list of definitions.
            let defs = found.into_iter().map(|d| {
                let kind = format!("{:<9} ", d.kind);
                let name = d.hit.ranges.first().cloned().unwrap_or_default();
                Definition {
                    at: Location {
                        path: d.path,
                        line: d.hit.line.saturating_sub(1),
                        col: d.hit.col,
                    },
                    rel: d.hit.rel,
                    name: name.start + kind.len()..name.end + kind.len(),
                    text: format!("{kind}{}", d.hit.text),
                }
            });
            let defs = defs.collect();
            if !cancel.load(Ordering::Relaxed) {
                let _ = tx.send(AppMsg::FilesRead {
                    generation,
                    patience,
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
        let on_definition = from.as_ref().is_some_and(|f| {
            defs.iter().any(|d| {
                d.at.path == f.path
                    && d.at.line == f.line
                    && (d.at.col..=d.at.col + word.chars().count()).contains(&f.col)
            })
        });
        if on_definition && !self.nav.peek {
            self.set_status(
                format!("This is where {word} is defined; shift+f12 shows its uses"),
                StatusLevel::Info,
            );
            return;
        }
        // Nearest first: this file, then by path.
        defs.sort_by_key(|d| {
            let other_file = from.as_ref().is_none_or(|f| f.path != d.at.path);
            (other_file, d.rel.clone(), d.at.line)
        });
        match defs.len() {
            0 if word.is_empty() => self.set_status(
                "No component has this file as its template, and it has none itself",
                StatusLevel::Info,
            ),
            // A path or a tag: its uses are no answer.
            0 if word.contains(['/', '.', '-']) => {
                self.set_status(format!("Nothing here defines {word}"), StatusLevel::Info);
            }
            0 => {
                let starts = from.as_ref().is_some_and(|f| self.lsp.starts(&f.path));
                let why = match starts {
                    true => ": the language server is still starting",
                    false => "; shift+f12 shows its uses",
                };
                self.set_status(
                    format!("No definition of {word} found{why}"),
                    StatusLevel::Info,
                );
            }
            1 if !self.nav.peek => {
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
                let title = match n {
                    1 => format!("Definition of {word}"),
                    n => format!("Definitions of {word} ({n})"),
                };
                let popup = FindPopup::with_results(title, self.index.places().clone(), word, hits);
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
