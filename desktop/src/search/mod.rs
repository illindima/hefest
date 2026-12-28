//! Searching the folder: text, regular expressions, file masks, and the uses of a name.
//!
//! `popup.rs` draws it as a popup with a preview, for a quick look, and `tab.rs` in tabs of
//! their own, for longer work. Here is the search itself, and its place in the side panel.

pub mod popup;
pub mod tab;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Div, Entity, Focusable, HighlightStyle, KeyDownEvent, ScrollStrategy,
    Stateful, StyledText, Subscription, UniformListScrollHandle, Window, combine_highlights, div,
    prelude::*, px, uniform_list,
};
use hefest_core::model::files::Places;
use hefest_core::model::find::{Hit, SearchQuery};
use hefest_core::{FindRequest, FindScope};
use hefest_editor::{Hl, Lang};

use crate::base::actions::SEARCH_TAB;
use crate::base::input::{Input, InputEvent, field};
use crate::base::theme::Theme;
use crate::base::ui::{icon, tip, tool_button};
use crate::workspace::{Msg, Workspace};

const MAX_HITS: usize = 10_000;
/// Enough to choose the few from that are shown beside files and commands.
const MAX_PEEK: usize = 500;
/// So much of a line is shown before what was found: in the search, and in narrow lists.
pub const FAR: usize = 39;
const NEAR: usize = 15;
/// Longer lines are shown without colors.
const MAX_COLORED: usize = 1000;
const SEARCHING: &str = "Searching…";

#[derive(Clone, Copy)]
pub enum Row {
    /// One of several folders, above its files.
    Folder(usize),
    File(usize),
    Hit(usize, usize),
}

#[derive(Clone, Copy)]
pub enum Toggle {
    Case,
    Words,
    Regex,
}

impl Toggle {
    /// `⌥C`, `⌥W` and `⌥R`.
    pub fn of(key: &str) -> Option<Self> {
        match key {
            "c" => Some(Self::Case),
            "w" => Some(Self::Words),
            "r" => Some(Self::Regex),
            _ => None,
        }
    }
}

pub struct Search {
    pub input: Entity<Input>,
    pub mask: Entity<Input>,
    pub exact_case: bool,
    pub words: bool,
    pub regex: bool,
    /// Only this file.
    pub file: Option<PathBuf>,
    /// The folders that are open together, by name; none if there is only one.
    pub folders: Vec<String>,
    /// Only in these of them. None: in all.
    pub only: Vec<String>,
    /// Hits by file, in the order they were found.
    pub found: Vec<(String, Vec<Hit>)>,
    /// Files, and folders, whose lines are not shown.
    pub closed: HashSet<String>,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
    /// Stops the search that goes on beside files and commands.
    peek: Arc<AtomicBool>,
    pub note: String,
    /// Results came with a heading (`Definitions of x`); typing starts a new search.
    pub title: Option<String>,
    pub scroll: UniformListScrollHandle,
    events: Vec<Subscription>,
    /// The popup, while it is open. Its rows are hits alone, without their files.
    pub popup: Option<crate::search::popup::Popup>,
}

impl Search {
    pub fn new<V: 'static>(t: Theme, cx: &mut Context<V>) -> Self {
        let input = cx.new(|cx| Input::new("Search in files", false, t, cx));
        let mask = cx.new(|cx| Input::new("Files: *.rs, src/**, !*.lock", false, t, cx));
        Self {
            events: Vec::new(),
            input,
            mask,
            exact_case: false,
            words: false,
            regex: false,
            file: None,
            folders: Vec::new(),
            only: Vec::new(),
            found: Vec::new(),
            closed: HashSet::new(),
            rows: Vec::new(),
            selected: 0,
            generation: 0,
            cancel: Arc::default(),
            peek: Arc::default(),
            note: String::new(),
            title: None,
            scroll: UniformListScrollHandle::new(),
            popup: None,
        }
    }

    pub fn set_theme(&self, t: Theme, cx: &mut App) {
        for i in [&self.input, &self.mask] {
            i.update(cx, |i, _| i.theme = t);
        }
    }

    pub fn lay_out(&mut self) {
        self.rows.clear();
        let flat = self.popup.is_some();
        // What belongs to one folder is together, however it came in.
        let groups = (0..self.folders.len()).map(Some).chain([None]);
        for group in groups {
            let mut head = group.map(Row::Folder).filter(|_| !flat);
            let closed = |name: &String| !flat && self.closed.contains(name);
            for (f, (rel, hits)) in self.found.iter().enumerate() {
                if self.folder_of(rel) != group {
                    continue;
                }
                self.rows.extend(head.take());
                if group.is_some_and(|g| closed(&self.folders[g])) {
                    break;
                }
                if !flat {
                    self.rows.push(Row::File(f));
                }
                if !closed(rel) {
                    self.rows.extend((0..hits.len()).map(|h| Row::Hit(f, h)));
                }
            }
        }
    }

    /// Which of several folders a file is in.
    fn folder_of(&self, rel: &str) -> Option<usize> {
        let (name, _) = rel.split_once('/')?;
        self.folders.iter().position(|f| f == name)
    }

    /// The files found in one of the folders, and how many lines.
    fn in_folder(&self, folder: usize) -> impl Iterator<Item = &(String, Vec<Hit>)> {
        let all = self.found.iter();
        all.filter(move |(rel, _)| self.folder_of(rel) == Some(folder))
    }

    /// Other folders are open now.
    pub fn know(&mut self, places: &Places) {
        let names = places.names();
        if self.folders != names {
            self.folders = names;
            self.only.retain(|n| self.folders.contains(n));
            self.lay_out();
        }
    }

    /// Looks in one folder alone, or in all. `more`: in this one, too, or not in it any more.
    pub fn look_in(&mut self, folder: Option<String>, more: bool) {
        self.file = None;
        match folder {
            None => self.only.clear(),
            Some(name) if !more => self.only = vec![name],
            Some(name) if self.only.contains(&name) => self.only.retain(|n| *n != name),
            Some(name) => self.only.push(name),
        }
        if self.only.len() == self.folders.len() {
            self.only.clear();
        }
    }

    /// The folder to look in next: all of them, then each alone. From a file, back to where it was.
    pub fn next_folder(&self) -> Option<String> {
        let now = self.only.first();
        if self.file.is_some() {
            return now.cloned();
        }
        let at = now.and_then(|n| self.folders.iter().position(|f| f == n));
        self.folders.get(at.map_or(0, |i| i + 1)).cloned()
    }

    /// Hides or shows what is below a folder or a file.
    pub fn fold(&mut self, row: usize) {
        let name = match self.rows.get(row) {
            Some(Row::Folder(p)) => self.folders.get(*p),
            Some(Row::File(f)) => self.found.get(*f).map(|f| &f.0),
            _ => None,
        };
        // What was drawn may be gone: a new search has begun.
        let Some(name) = name.cloned() else { return };
        if !self.closed.remove(&name) {
            self.closed.insert(name);
        }
        self.lay_out();
    }

    pub fn put(&mut self, hits: Vec<Hit>) {
        for h in hits {
            match self.found.iter_mut().rev().find(|(rel, _)| *rel == h.rel) {
                Some((_, all)) => all.push(h),
                None => self.found.push((h.rel.clone(), vec![h])),
            }
        }
        self.lay_out();
    }

    /// The selected hit.
    pub fn hit(&self) -> Option<&Hit> {
        match self.rows.get(self.selected)? {
            Row::Hit(f, h) => Some(&self.found[*f].1[*h]),
            Row::File(_) | Row::Folder(_) => None,
        }
    }

    pub fn turn(&mut self, which: Toggle) {
        let flag = match which {
            Toggle::Case => &mut self.exact_case,
            Toggle::Words => &mut self.words,
            Toggle::Regex => &mut self.regex,
        };
        *flag = !*flag;
    }

    /// The selected hit, or the first one of a selected file or folder.
    pub fn near(&self) -> Option<&Hit> {
        match self.rows.get(self.selected)? {
            Row::Folder(p) => self.in_folder(*p).next()?.1.first(),
            Row::File(f) => self.found[*f].1.first(),
            Row::Hit(..) => self.hit(),
        }
    }

    /// Takes a folder, a file or one line off the list, when it is dealt with.
    pub fn take_off(&mut self, row: usize) {
        match self.rows.get(row).copied() {
            Some(Row::Folder(p)) => {
                let mut found = std::mem::take(&mut self.found);
                found.retain(|(rel, _)| self.folder_of(rel) != Some(p));
                self.found = found;
            }
            Some(Row::File(f)) => {
                self.found.remove(f);
            }
            Some(Row::Hit(f, h)) => {
                self.found[f].1.remove(h);
                if self.found[f].1.is_empty() {
                    self.found.remove(f);
                }
            }
            None => return,
        }
        self.lay_out();
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
    }

    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.generation += 1;
    }

    /// Forgets what was found. `None`: there is nothing to look for.
    pub fn begin(&mut self, cx: &App) -> Option<SearchQuery> {
        let query = SearchQuery {
            pattern: self.input.read(cx).text().to_string(),
            regex: self.regex,
            case_sensitive: self.exact_case.then_some(true),
            whole_word: self.words,
            mask: self.mask.read(cx).text().to_string(),
            folders: self.only.clone(),
        };
        self.found.clear();
        self.closed.clear();
        self.rows.clear();
        self.selected = 0;
        self.title = None;
        self.note.clear();
        if query.pattern.is_empty() {
            return None;
        }
        self.note = SEARCHING.into();
        Some(query)
    }

    /// What there is to say once it ended.
    pub fn ended(&mut self, result: Result<bool, String>) {
        self.note = match result {
            Ok(true) => format!("Stopped at {MAX_HITS} matches"),
            Ok(false) => String::new(),
            Err(e) => e,
        };
    }

    /// The first row with a hit.
    pub fn first(&self) -> usize {
        let hit = self.rows.iter().position(|r| matches!(r, Row::Hit(..)));
        hit.unwrap_or(0)
    }

    /// `12 matches in 3 files`, or what else there is to say.
    pub fn summary(&self, cx: &App) -> String {
        let hits: usize = self.found.iter().map(|f| f.1.len()).sum();
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let count = match (&self.title, hits) {
            (Some(title), _) => title.clone(),
            (None, 0) if self.note.is_empty() && !self.input.read(cx).text().is_empty() => {
                match self.only.as_slice() {
                    [] => "Nothing found".into(),
                    only => format!("Nothing found in {}", only.join(", ")),
                }
            }
            (None, 0) => String::new(),
            (None, n) => format!(
                "{} in {}",
                plural(n, "match", "matches"),
                plural(self.found.len(), "file", "files")
            ),
        };
        [count, self.note.clone()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(". ")
    }
}

impl Workspace {
    pub fn listen_to_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search.events.is_empty() {
            return;
        }
        for input in [self.search.input.clone(), self.search.mask.clone()] {
            let events = cx.subscribe_in(&input, window, |this, _, e, window, cx| match e {
                InputEvent::Changed => this.search_soon(cx),
                InputEvent::Enter => this.open_hit(this.search.selected, window, cx),
                InputEvent::Escape => {
                    this.close_find(cx);
                    this.focus_pane(this.focused, window, cx);
                }
            });
            self.search.events.push(events);
        }
    }

    /// The last results in the side panel, or a new search if there are none.
    pub fn show_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.found.is_empty() {
            self.open_find(window, cx);
        } else {
            self.close_find(cx);
            self.show_section(crate::frame::side::Section::Search, window, cx);
        }
    }

    /// The selection, ready to search for.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.listen_to_search(window, cx);
        self.search.know(self.index.places());
        let selected = self.editor().and_then(|e| {
            let e = e.read(cx);
            (!e.ed.primary().is_empty())
                .then(|| e.ed.search_seed(&e.doc()))
                .flatten()
        });
        let seed = selected.filter(|_| !self.search.input.focus_handle(cx).is_focused(window));
        if let Some(seed) = seed {
            self.search.regex = false;
            self.search.input.update(cx, |i, cx| i.set(seed, cx));
        }
        self.search
            .input
            .update(cx, |i, _| i.select(0..i.text().len()));
        window.focus(&self.search.input.focus_handle(cx), cx);
    }

    pub fn find_in_files(&mut self, r: FindRequest, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(window, cx);
        self.search.regex = r.regex;
        self.search.words = r.whole_word;
        self.search.exact_case = r.case_sensitive == Some(true);
        self.search.file = match r.scope {
            FindScope::Project => None,
            FindScope::File(p) => Some(p),
        };
        self.search.only.clear();
        self.search.input.update(cx, |i, cx| i.set(r.query, cx));
    }

    /// Whole-word uses of the name at the cursor.
    pub fn find_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let word = self
            .editor()
            .and_then(|e| e.read(cx).ed.word_under_cursor(&e.read(cx).doc()));
        match word {
            Some(word) => self.usages_of(word, window, cx),
            None => self.say("Put the cursor on a name to find its uses".into(), cx),
        }
    }

    pub fn usages_of(&mut self, word: String, window: &mut Window, cx: &mut Context<Self>) {
        self.find_in_files(
            FindRequest {
                query: word,
                whole_word: true,
                case_sensitive: Some(true),
                ..FindRequest::default()
            },
            window,
            cx,
        );
    }

    pub fn stop_search(&mut self) {
        self.search.stop();
    }

    /// Looks for a text in files while names are being looked for, and shows the first lines
    /// with it. An empty text stops it.
    pub fn peek(&mut self, text: String, cx: &mut Context<Self>) {
        self.search.peek.store(true, Ordering::Relaxed);
        self.search.peek = Arc::default();
        if text.is_empty() {
            return;
        }
        let stop = self.search.peek.clone();
        let timer = cx.background_executor().timer(Duration::from_millis(90));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                if !stop.load(Ordering::Relaxed) {
                    this.start_peek(text, stop, cx);
                }
            });
        })
        .detach();
    }

    fn start_peek(&mut self, text: String, stop: Arc<AtomicBool>, cx: &mut Context<Self>) {
        let query = SearchQuery {
            pattern: text,
            ..SearchQuery::default()
        };
        let places = self.index.places().clone();
        // Open files first, as with their names.
        let open = self.editors().filter_map(|e| e.read(cx).path().cloned());
        let open: Vec<String> = open.filter_map(|p| self.index.rel(&p)).collect();
        let files = self.index.files().to_vec();
        let ended = stop.clone();
        self.job(
            move || {
                let mut hits = Vec::new();
                let give = |more| hits.extend(more);
                let stats =
                    hefest_fs::search::search(&places, &files, &query, MAX_PEEK, &stop, give);
                // They come from several threads in any order.
                hits.sort_by_cached_key(|h| {
                    let at = open.iter().position(|o| *o == h.rel);
                    (at.unwrap_or(usize::MAX), h.rel.clone(), h.line)
                });
                let n = hits.len();
                let more = stats.is_ok_and(|s| s.truncated);
                hits.truncate(crate::workspace::picker::TEXTS);
                let total = match n {
                    0 => "nothing found".to_string(),
                    1 => "1 match".to_string(),
                    n if more => format!("more than {} matches", n.min(MAX_PEEK)),
                    n => format!("{n} matches"),
                };
                (hits, total)
            },
            move |this, (hits, total), _, cx| {
                if !ended.load(Ordering::Relaxed)
                    && let Some((picker, ..)) = &this.picker
                {
                    let places = this.index.places().clone();
                    picker.update(cx, |p, cx| p.show_texts(hits, total, places, cx));
                }
            },
            cx,
        );
    }

    pub fn search_soon(&mut self, cx: &mut Context<Self>) {
        self.stop_search();
        let generation = self.search.generation;
        let timer = cx.background_executor().timer(Duration::from_millis(90));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                if this.search.generation == generation {
                    this.start_search(cx);
                }
            });
        })
        .detach();
    }

    fn start_search(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.search.know(self.index.places());
        let Some(query) = self.search.begin(cx) else {
            return;
        };
        let (generation, send) = (self.search.generation, self.send.clone());
        let give = move |hits| {
            let _ = send.unbounded_send(Msg::Hits(generation, hits));
        };
        let (only, cancel) = (self.search.file.clone(), self.search.cancel.clone());
        self.job(
            self.looking(query, only, cancel, give, cx),
            move |this, result, _, cx| {
                // The last hits are still in the inbox: count once they are in.
                if this.search.generation == generation {
                    this.search.ended(result);
                    cx.notify();
                }
            },
            cx,
        );
    }

    /// The work of a search, to be done in the background. Whether it stopped at the most.
    pub fn looking<G: FnMut(Vec<Hit>) + Send + 'static>(
        &self,
        query: SearchQuery,
        only: Option<PathBuf>,
        cancel: Arc<AtomicBool>,
        mut give: G,
        cx: &App,
    ) -> impl FnOnce() -> Result<bool, String> + Send + use<G> {
        let places = self.index.places().clone();
        // An open file is searched as edited.
        let open = only.as_ref().and_then(|p| self.open_text_of(p, cx));
        let files = match &only {
            Some(path) => {
                let rel = self.index.rel(path);
                vec![rel.unwrap_or(path.display().to_string())]
            }
            None => self.index.files().to_vec(),
        };
        move || {
            if let Some(text) = open {
                let hits = hefest_fs::search::search_text(&files[0], &text, &query, MAX_HITS)?;
                give(hits);
                return Ok(false);
            }
            hefest_fs::search::search(&places, &files, &query, MAX_HITS, &cancel, give)
                .map(|stats| stats.truncated)
        }
    }

    /// What is in a file that is open, with its edits.
    pub fn open_text_of(&self, path: &std::path::Path, cx: &App) -> Option<String> {
        let mut editors = self.editors().map(|e| e.read(cx));
        let open = editors.find(|e| e.path().is_some_and(|p| p == path));
        open.map(|e| e.doc().text().to_string())
    }

    pub fn on_hits(
        &mut self,
        generation: u64,
        hits: Vec<Hit>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation == self.search.generation {
            self.search.put(hits);
            if self.search.selected == 0 {
                self.search.selected = self.search.first();
            }
            self.preview_hit(cx);
            cx.notify();
        }
    }

    /// The file of a hit. A single file that is searched may be outside the folder.
    pub fn path_of(&self, hit: &Hit) -> PathBuf {
        let only = self.search.file.clone();
        only.unwrap_or_else(|| self.index.abs(&hit.rel))
    }

    pub fn open_hit(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.search.selected = row;
        match self.search.rows.get(row).copied() {
            Some(Row::File(_) | Row::Folder(_)) => self.search.fold(row),
            Some(Row::Hit(f, h)) => {
                let hit = &self.search.found[f].1[h];
                let (path, line, col) = (self.path_of(hit), hit.line.saturating_sub(1), hit.col);
                self.close_find(cx);
                self.push_nav(cx);
                self.open_at(&path, line, col, window, cx);
            }
            None => {}
        }
        cx.notify();
    }

    pub fn search_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.search.rows.len().saturating_sub(1);
        let to = match e.keystroke.key.as_str() {
            "up" => self.search.selected.saturating_sub(1),
            "down" => (self.search.selected + 1).min(last),
            "pageup" => self.search.selected.saturating_sub(10),
            "pagedown" => (self.search.selected + 10).min(last),
            _ => return,
        };
        self.search.selected = to;
        self.search
            .scroll
            .scroll_to_item(to, ScrollStrategy::Nearest);
        self.preview_hit(cx);
        cx.stop_propagation();
        cx.notify();
    }

    pub fn search_in(&mut self, folder: Option<String>, more: bool, cx: &mut Context<Self>) {
        self.search.look_in(folder, more);
        self.search_soon(cx);
    }

    pub fn turn_search(&mut self, which: Toggle, cx: &mut Context<Self>) {
        self.search.turn(which);
        self.search_soon(cx);
    }

    fn hit_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let line = row(&self.search, i, self.theme)
            .on_click(cx.listener(move |this, _, window, cx| this.open_hit(i, window, cx)));
        div().w_full().px_2().child(line).into_any_element()
    }

    pub fn draw_search(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let s = &self.search;
        let note = s.summary(cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_key_down(cx.listener(Self::search_key))
            .child(
                crate::base::ui::panel_head("Search", t)
                    .child(
                        tool_button("in-tab", "layout", t)
                            .tooltip(tip("Open in a tab", SEARCH_TAB, t))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.search_to_tab(window, cx);
                            })),
                    )
                    .child(
                        tool_button("popup", "zoom", t)
                            .tooltip(tip("Search with a preview", "⇧⌘F", t))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_find(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_1p5()
                    .px_2()
                    .pb_2()
                    .child(field(&s.input, window, t, cx).children(toggles(
                        s,
                        t,
                        Self::turn_search,
                        cx,
                    )))
                    .child(field(&s.mask, window, t, cx))
                    .children(folders(s, t, Self::search_in, cx))
                    .children(s.file.as_ref().map(|p| {
                        let name = p.file_name().unwrap_or_default().to_string_lossy();
                        div()
                            .flex()
                            .items_center()
                            .pl_1()
                            .text_color(t.dim)
                            .child(div().flex_1().child(format!("Only in {name}")))
                            .child(
                                tool_button("everywhere", "close", t)
                                    .tooltip(tip("Search every file", "", t))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.search.file = None;
                                        this.search_soon(cx);
                                    })),
                            )
                    }))
                    .when(!note.is_empty(), |d| {
                        d.child(
                            div()
                                .px_1()
                                .text_size(px(t.size.small))
                                .text_color(t.dim)
                                .child(note),
                        )
                    }),
            )
            .child(
                uniform_list(
                    "hits",
                    s.rows.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range.map(|i| this.hit_row(i, cx)).collect()
                    }),
                )
                .track_scroll(&s.scroll)
                .flex_1()
                .pb_2(),
            )
    }
}

/// Match case, whole words, regular expression. `turn` turns one over.
pub fn toggles<V: 'static>(
    s: &Search,
    t: Theme,
    turn: fn(&mut V, Toggle, &mut Context<V>),
    cx: &mut Context<V>,
) -> Vec<AnyElement> {
    let all = [
        (Toggle::Case, "Aa", "Match case", "⌥C", s.exact_case),
        (Toggle::Words, "ab", "Whole words", "⌥W", s.words),
        (Toggle::Regex, ".*", "Regular expression", "⌥R", s.regex),
    ];
    all.map(|(which, text, what, keys, on)| {
        div()
            .id(what)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(24.))
            .h(px(20.))
            .rounded(px(4.))
            .text_size(px(t.size.small))
            .text_color(if on { t.on_accent } else { t.dim })
            .when(on, |d| d.bg(t.accent))
            .when(!on, |d| d.hover(|d| d.bg(t.active)))
            .tooltip(tip(what, keys, t))
            .child(text)
            .on_click(cx.listener(move |this, _, _, cx| turn(this, which, cx)))
            .into_any_element()
    })
    .into()
}

/// Which of several folders to look in. A click looks in one alone, with ⌘ in one more.
pub fn folders<V: 'static>(
    s: &Search,
    t: Theme,
    look: fn(&mut V, Option<String>, bool, &mut Context<V>),
    cx: &mut Context<V>,
) -> Option<Div> {
    if s.folders.is_empty() || s.file.is_some() {
        return None;
    }
    let all = std::iter::once(None).chain(s.folders.iter().cloned().map(Some));
    let chips = all.map(|folder| {
        let on = match &folder {
            None => s.only.is_empty(),
            Some(name) => s.only.contains(name),
        };
        let name = folder.clone().unwrap_or("All folders".into());
        let about = match &folder {
            None => "Search every open folder".to_string(),
            Some(name) => format!("Only in {name}. With ⌘, in this one, too"),
        };
        let called = format!("look-in-{}", folder.as_deref().unwrap_or("all"));
        div()
            .id(gpui::SharedString::from(called.clone()))
            .debug_selector(move || called)
            .flex()
            .flex_none()
            .items_center()
            .h(px(t.size.button))
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(if on { t.accent } else { t.line })
            .text_size(px(t.size.small))
            .text_color(if on { t.text } else { t.dim })
            .when(on, |d| d.bg(t.accent.opacity(0.16)))
            .when(!on, |d| d.hover(|d| d.bg(t.hover)))
            .tooltip(tip(crate::base::platform::keys(&about), "⌥P", t))
            .child(name)
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                let more = e.modifiers().secondary(cx);
                look(this, folder.clone(), more, cx);
            }))
    });
    Some(div().flex().flex_wrap().gap_1().children(chips))
}

/// A row of the list by files: a folder, a file in it, or a line in that.
pub fn row(s: &Search, i: usize, t: Theme) -> Stateful<Div> {
    let line = div()
        .id(i)
        .flex()
        .items_center()
        .gap_1p5()
        .h(px(t.size.row))
        .w_full()
        .pl_1()
        .pr_2()
        .rounded_md()
        .hover(|d| d.bg(t.hover))
        .when(i == s.selected, |d| d.bg(t.active));
    let deep = if s.folders.is_empty() { 0. } else { 18. };
    match s.rows[i] {
        Row::Folder(p) => {
            let (name, lines) = (&s.folders[p], s.in_folder(p).map(|f| f.1.len()));
            let arrow = if s.closed.contains(name) {
                "right"
            } else {
                "down"
            };
            line.child(icon(arrow, t.dim))
                .child(icon("folder", t.dim))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(name.clone()),
                )
                .child(
                    div()
                        .text_size(px(t.size.small))
                        .text_color(t.dim)
                        .child(lines.sum::<usize>().to_string()),
                )
        }
        Row::File(f) => {
            let (rel, hits) = &s.found[f];
            let inner = s.folder_of(rel).and_then(|_| rel.split_once('/'));
            let inner = inner.map_or(rel.as_str(), |r| r.1);
            let (dir, name) = inner.rsplit_once('/').unwrap_or(("", inner));
            let line = line.pl(px(4. + deep));
            let arrow = if s.closed.contains(rel) {
                "right"
            } else {
                "down"
            };
            let (image, tint) = t.file(name);
            line.child(icon(arrow, t.dim))
                .child(icon(image, tint))
                .child(div().flex_none().child(name.to_string()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(t.size.small))
                        .text_color(t.dim)
                        .child(dir.to_string()),
                )
                .child(
                    div()
                        .text_size(px(t.size.small))
                        .text_color(t.dim)
                        .child(hits.len().to_string()),
                )
        }
        Row::Hit(f, h) => {
            let hit = &s.found[f].1[h];
            line.pl(px(28. + deep))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_end()
                        .min_w(px(26.))
                        .text_size(px(t.size.small))
                        .text_color(t.faint)
                        .child(hit.line.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.dim)
                        .child(hit_text(hit, t, NEAR)),
                )
        }
    }
}

/// Pieces of a line, in bytes, and what each is.
type Colors = Rc<[(Range<usize>, Hl)]>;

thread_local! {
    /// The colors of lines found lately. Lists are drawn many times over.
    static COLORS: RefCell<HashMap<(Option<Lang>, String), Colors>> =
        RefCell::default();
}

/// The syntax colors of a line on its own: what a line is part of, it does not say.
fn colors(hit: &Hit) -> Colors {
    let path = Path::new(&hit.rel);
    let lang = Lang::detect(path);
    if lang.is_none() || hit.text.len() > MAX_COLORED {
        return Rc::new([]);
    }
    COLORS.with_borrow_mut(|known| {
        // Enough for every list at once.
        if known.len() > 4000 {
            known.clear();
        }
        let key = (lang, hit.text.clone());
        let new = || hefest_editor::syntax::color_line(path, &hit.text).into();
        known.entry(key).or_insert_with(new).clone()
    })
}

/// The line of a hit with its matches marked. It starts at most `lead` letters before the first
/// one, which may be far along the line.
pub fn hit_text(hit: &Hit, t: Theme, lead: usize) -> StyledText {
    let first = hit.ranges.first().map_or(0, |r| r.start);
    let mut before = hit.text[..first].char_indices().rev();
    let cut = before.nth(lead).map_or(0, |(i, _)| i);
    let dots = if cut > 0 { "…" } else { "" };
    let text = format!("{dots}{}", hit.text[cut..].replace('\t', " "));
    let moved = |r: &Range<usize>| r.start - cut + dots.len()..r.end - cut + dots.len();
    let code = colors(hit);
    let code = code.iter().filter(|(r, _)| r.end > cut).map(|(r, hl)| {
        let r = r.start.max(cut)..r.end;
        (moved(&r), HighlightStyle::color(t.syntax(*hl)))
    });
    let found = HighlightStyle {
        background_color: Some(t.found),
        ..Default::default()
    };
    let near = hit.ranges.iter().filter(|r| r.start >= cut);
    let marks = near.map(|r| (moved(r), found));
    let styles: Vec<_> = combine_highlights(code, marks).collect();
    StyledText::new(text).with_highlights(styles)
}
