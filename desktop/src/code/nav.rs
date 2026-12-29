//! Going to definitions, and back.
//!
//! Running language servers (`lsp.rs`) and the files (`hefest-nav`) are asked at the same time: a
//! server knows more, but nobody waits for one that is busy starting. One definition is gone to;
//! several are shown under the name (`peek.rs`). A search never opens by itself.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{Context, Window};
use hefest_core::model::find::Hit;
use hefest_editor::Lang;
use hefest_nav::{Definition, Question};

use crate::base::actions::FindUsages;
use crate::workspace::Workspace;
use crate::workspace::commands::keys_of;

const DEPTH: usize = 100;

/// After this long, it is said what one waits for.
const LOOKING: Duration = Duration::from_millis(500);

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
    waiting: Option<Waiting>,
}

/// A name being looked up.
struct Waiting {
    word: String,
    here: Place,
    /// How many servers are still thinking.
    servers: usize,
    /// What the files say, once they were read.
    found: Option<Vec<(PathBuf, Hit)>>,
}

fn looking_for(word: &str) -> String {
    format!("Looking for {word}…")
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
        let servers = self.ask_definition(&here, cx);
        self.search_definition(word, here, servers, cx);
    }

    fn stop_lookup(&mut self) {
        self.nav.cancel.store(true, Ordering::Relaxed);
        self.nav.generation += 1;
        if let Some(w) = self.nav.waiting.take() {
            let said = looking_for(&w.word);
            self.unsay(&said);
        }
    }

    /// From a template to its component, or from the component to its template.
    pub fn go_to_other_side(&mut self, cx: &mut Context<Self>) {
        let Some(here) = self.here(cx) else {
            return;
        };
        self.stop_lookup();
        self.nav.peek = false;
        self.look_up(String::new(), here, 0, hefest_nav::other_side, cx);
    }

    /// The number of the lookup under way; answers to earlier ones come too late.
    pub fn lookup(&self) -> u64 {
        self.nav.generation
    }

    /// Looks for a definition in the text of the files, while so many `servers` think about it.
    pub fn search_definition(
        &mut self,
        word: String,
        here: Place,
        servers: usize,
        cx: &mut Context<Self>,
    ) {
        if servers > 0 {
            let said = looking_for(&word);
            self.after(LOOKING, move |this, _, cx| this.say(said, cx), cx);
        }
        self.look_up(word, here, servers, hefest_nav::definitions, cx);
    }

    /// Does something later, if the same name is still being looked up.
    fn after(
        &self,
        time: Duration,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (window, lookup) = (self.window, self.nav.generation);
        let timer = cx.background_executor().timer(time);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    if this.nav.generation == lookup && this.nav.waiting.is_some() {
                        then(this, window, cx);
                    }
                })
            });
        })
        .detach();
    }

    /// A server knows where it is: what the files say is not needed. What was asked, if it is
    /// still wanted.
    pub fn server_knows(&mut self, lookup: u64) -> Option<(String, Place)> {
        if lookup != self.nav.generation {
            return None;
        }
        let w = self.nav.waiting.as_ref()?;
        let asked = (w.word.clone(), w.here.clone());
        self.stop_lookup();
        Some(asked)
    }

    /// A server does not know, or takes too long.
    pub fn server_gave_up(&mut self, lookup: u64, window: &mut Window, cx: &mut Context<Self>) {
        if lookup != self.nav.generation {
            return;
        }
        let Some(w) = &mut self.nav.waiting else {
            return;
        };
        w.servers = w.servers.saturating_sub(1);
        if w.servers == 0 && w.found.is_some() {
            self.go_by_files(window, cx);
        }
    }

    fn go_by_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.nav.waiting.take() else {
            return;
        };
        let said = looking_for(&w.word);
        self.unsay(&said);
        self.on_definitions(w.word, w.here, w.found.unwrap_or_default(), window, cx);
    }

    fn look_up(
        &mut self,
        word: String,
        here: Place,
        servers: usize,
        how: fn(&Question, &AtomicBool) -> Vec<Definition>,
        cx: &mut Context<Self>,
    ) {
        self.nav.cancel = Arc::default();
        self.nav.waiting = Some(Waiting {
            word: word.clone(),
            here: here.clone(),
            servers,
            found: None,
        });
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
            word,
        };
        self.job(
            move || how(&question, &cancel),
            move |this, found, window, cx| {
                if this.nav.generation != generation {
                    return;
                }
                let Some(w) = &mut this.nav.waiting else {
                    return;
                };
                let patience = hefest_nav::patience(&found, w.servers);
                w.found = Some(found.into_iter().map(|d| (d.path, d.hit)).collect());
                match patience {
                    Some(Duration::ZERO) => this.go_by_files(window, cx),
                    Some(time) => this.after(time, Self::go_by_files, cx),
                    None => {}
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
        let uses = || match keys_of(&FindUsages, window) {
            keys if keys.is_empty() => String::new(),
            keys => format!(" {keys} shows its uses."),
        };
        if on_it && !self.nav.peek {
            self.say(format!("This is where {word} is defined.{}", uses()), cx);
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
                let why = match self.lsp.starts(&here.0) {
                    true => " The language server is still starting: try again in a moment.",
                    false => "",
                };
                let text = format!("No definition of {word} found.{why}{}", uses());
                self.say(text, cx);
            }
            [(path, h)] if !self.nav.peek => {
                self.push_nav(cx);
                self.open_at(path, h.line - 1, h.col, window, cx);
            }
            _ => self.open_peek(&here, found, window, cx),
        }
    }
}
