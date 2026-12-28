//! Going to definitions, and back.
//!
//! A running language server is asked first (`lsp.rs`). Without one, or when it knows nothing,
//! `hefest-nav` looks for the definition in the files. One is gone to; several are shown under
//! the name (`peek.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Context, Window};
use hefest_core::model::find::Hit;
use hefest_editor::Lang;
use hefest_nav::{Definition, Question};

use crate::workspace::Workspace;

const DEPTH: usize = 100;

/// A file, and a 0-based line and column in it.
pub type Place = (PathBuf, usize, usize);

#[derive(Default)]
pub struct Nav {
    back: Vec<Place>,
    forward: Vec<Place>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    /// The definition is only to be shown, not gone to.
    peek: bool,
}

impl Workspace {
    pub fn here(&self, cx: &Context<Self>) -> Option<Place> {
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
        self.open_text(path, window, cx);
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

    /// `peek`: shows it here instead.
    pub fn go_to_definition(&mut self, peek: bool, cx: &mut Context<Self>) {
        let word = self.editor().and_then(|e| e.read(cx).name_here());
        let (Some(word), Some(here)) = (word, self.here(cx)) else {
            self.say(
                "Put the cursor on a name to go to its definition".into(),
                cx,
            );
            return;
        };
        self.stop_lookup();
        self.nav.peek = peek;
        if !self.ask_definition(&word, &here, cx) {
            self.search_definition(word, here, cx);
        }
    }

    fn stop_lookup(&mut self) {
        self.nav.cancel.store(true, Ordering::Relaxed);
        self.nav.generation += 1;
    }

    /// From a template to its component, or from the component to its template.
    pub fn go_to_other_side(&mut self, cx: &mut Context<Self>) {
        let Some(here) = self.here(cx) else {
            return;
        };
        self.stop_lookup();
        self.nav.peek = false;
        self.look_up(String::new(), here, hefest_nav::other_side, cx);
    }

    /// The number of the lookup under way; answers to earlier ones come too late.
    pub fn lookup(&self) -> u64 {
        self.nav.generation
    }

    /// Looks for a definition in the text of the files, without a language server.
    pub fn search_definition(&mut self, word: String, here: Place, cx: &mut Context<Self>) {
        self.look_up(word, here, hefest_nav::definitions, cx);
    }

    fn look_up(
        &mut self,
        word: String,
        here: Place,
        how: fn(&Question, &AtomicBool) -> Vec<Definition>,
        cx: &mut Context<Self>,
    ) {
        self.nav.cancel = Arc::default();
        self.nav.generation += 1;
        let (generation, cancel) = (self.nav.generation, self.nav.cancel.clone());
        // Text as edited wins over the file on disk.
        let open: HashMap<PathBuf, String> = self
            .editors()
            .filter_map(|e| {
                let doc = &e.read(cx).doc();
                Some((doc.path.clone()?, doc.text().to_string()))
            })
            .collect();
        let question = Question {
            places: self.index.places().clone(),
            files: self.index.files().to_vec(),
            open,
            here: here.0.clone(),
            line: here.1,
            col: here.2,
            word: word.clone(),
        };
        self.job(
            move || how(&question, &cancel),
            move |this, found, window, cx| {
                if this.nav.generation == generation {
                    let found = found.into_iter().map(|d| (d.path, d.hit)).collect();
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
        if on_it && !self.nav.peek {
            // Already there: show where it is used.
            self.usages_of(word, window, cx);
            return;
        }
        found.sort_by_key(|(p, h)| (*p != here.0, h.rel.clone(), h.line));
        match found.as_slice() {
            [] if word.is_empty() => {
                let text = "No component has this file as its template, and it has none itself";
                self.say(text.into(), cx);
            }
            // A path or a tag: its uses are no answer.
            [] if word.contains(['/', '.', '-']) => {
                self.say(format!("Nothing here defines {word}"), cx);
            }
            [] => {
                self.say(
                    format!("No definition of {word} here. These are its uses."),
                    cx,
                );
                self.usages_of(word, window, cx);
            }
            [(path, h)] if !self.nav.peek => {
                self.push_nav(cx);
                self.open_at(path, h.line - 1, h.col, window, cx);
            }
            _ => self.open_peek(&here, found, window, cx),
        }
    }
}
