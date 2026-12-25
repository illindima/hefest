//! Searching the folder: text, regular expressions, file masks, and the uses of a name.
//!
//! `find.rs` draws it as a popup with a preview; here is the search itself, and its place in
//! the side panel, where results stay while you work through them.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, Focusable, HighlightStyle, KeyDownEvent, ScrollStrategy,
    StyledText, Subscription, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use hefest_core::model::find::{Hit, SearchQuery};
use hefest_core::{FindRequest, FindScope};

use crate::input::{Input, InputEvent, field};
use crate::theme::Theme;
use crate::ui::{icon, icon_button, tip};
use crate::workspace::{Msg, Workspace};

const MAX_HITS: usize = 10_000;
/// Enough to choose the few from that are shown beside files and commands.
const MAX_PEEK: usize = 500;

#[derive(Clone, Copy)]
pub enum Row {
    File(usize),
    Hit(usize, usize),
}

pub struct Search {
    pub input: Entity<Input>,
    pub mask: Entity<Input>,
    pub exact_case: bool,
    pub words: bool,
    pub regex: bool,
    /// Only this file.
    pub file: Option<PathBuf>,
    /// Hits by file, in the order they were found.
    pub found: Vec<(String, Vec<Hit>)>,
    closed: HashSet<String>,
    pub rows: Vec<Row>,
    pub selected: usize,
    generation: u64,
    cancel: Arc<AtomicBool>,
    /// Stops the search that goes on beside files and commands.
    peek: Arc<AtomicBool>,
    pub note: String,
    /// Results came with a heading (`Definitions of x`); typing starts a new search.
    title: Option<String>,
    pub scroll: UniformListScrollHandle,
    events: Vec<Subscription>,
    /// The popup, while it is open. Its rows are hits alone, without their files.
    pub popup: Option<crate::find::Popup>,
}

impl Search {
    pub fn new(t: Theme, cx: &mut Context<Workspace>) -> Self {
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
        for (f, (rel, hits)) in self.found.iter().enumerate() {
            if !flat {
                self.rows.push(Row::File(f));
            }
            if flat || !self.closed.contains(rel) {
                self.rows.extend((0..hits.len()).map(|h| Row::Hit(f, h)));
            }
        }
    }

    fn put(&mut self, hits: Vec<Hit>) {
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
            Row::File(_) => None,
        }
    }

    /// The first row with a hit.
    fn first(&self) -> usize {
        usize::from(self.popup.is_none()).min(self.rows.len().saturating_sub(1))
    }

    /// `12 matches in 3 files`, or what else there is to say.
    pub fn summary(&self, cx: &App) -> String {
        let hits: usize = self.found.iter().map(|f| f.1.len()).sum();
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let count = match (&self.title, hits) {
            (Some(title), _) => title.clone(),
            (None, 0) if self.note.is_empty() && !self.input.read(cx).text().is_empty() => {
                "Nothing found".into()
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
            self.show_section(crate::side::Section::Search, window, cx);
        }
    }

    /// The selection, ready to search for.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.listen_to_search(window, cx);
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

    /// Shows ready results, such as several definitions of a name.
    pub fn show_hits(
        &mut self,
        title: String,
        hits: Vec<Hit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_find(window, cx);
        self.stop_search();
        self.search.title = Some(title);
        self.search.note.clear();
        self.search.found.clear();
        self.search.put(hits);
        self.search.selected = self.search.first();
        self.preview_hit(cx);
        cx.notify();
    }

    pub fn stop_search(&mut self) {
        self.search.cancel.store(true, Ordering::Relaxed);
        self.search.cancel = Arc::default();
        self.search.generation += 1;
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
                hits.truncate(crate::picker::TEXTS);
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
        let s = &mut self.search;
        let query = SearchQuery {
            pattern: s.input.read(cx).text().to_string(),
            regex: s.regex,
            case_sensitive: s.exact_case.then_some(true),
            whole_word: s.words,
            mask: s.mask.read(cx).text().to_string(),
        };
        s.found.clear();
        s.closed.clear();
        s.rows.clear();
        s.selected = 0;
        s.title = None;
        s.note.clear();
        cx.notify();
        if query.pattern.is_empty() {
            return;
        }
        s.note = "Searching…".into();
        let (generation, cancel) = (s.generation, s.cancel.clone());
        let send = self.send.clone();
        let places = self.index.places().clone();
        let only = s.file.clone();
        let (files, open) = match &only {
            Some(path) => {
                let editors = self.editors().map(|e| e.read(cx));
                let open = editors
                    .filter(|e| e.path() == Some(path))
                    .map(|e| e.doc().text().to_string())
                    .next();
                let rel = self.index.rel(path);
                (vec![rel.unwrap_or(path.display().to_string())], open)
            }
            None => (self.index.files().to_vec(), None),
        };
        self.job(
            move || {
                let give = |hits| {
                    let _ = send.unbounded_send(Msg::Hits(generation, hits));
                };
                // An open file is searched as edited.
                if let Some(text) = open {
                    return hefest_fs::search::search_text(&files[0], &text, &query, MAX_HITS).map(
                        |hits| {
                            give(hits);
                            false
                        },
                    );
                }
                hefest_fs::search::search(&places, &files, &query, MAX_HITS, &cancel, give)
                    .map(|stats| stats.truncated)
            },
            move |this, result, _, cx| {
                // The last hits are still in the inbox: count once they are in.
                if this.search.generation != generation {
                    return;
                }
                this.search.note = match result {
                    Ok(true) => format!("Stopped at {MAX_HITS} matches"),
                    Ok(false) => String::new(),
                    Err(e) => e,
                };
                cx.notify();
            },
            cx,
        );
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
            Some(Row::File(f)) => {
                let rel = self.search.found[f].0.clone();
                if !self.search.closed.remove(&rel) {
                    self.search.closed.insert(rel);
                }
                self.search.lay_out();
            }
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

    /// Match case, whole words, regular expression.
    pub fn search_toggles(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        type Flag = fn(&mut Search) -> &mut bool;
        let t = self.theme;
        let all: [(&'static str, &'static str, &'static str, Flag); 3] = [
            ("Aa", "Match case", "⌥C", |s| &mut s.exact_case),
            ("ab", "Whole words", "⌥W", |s| &mut s.words),
            (".*", "Regular expression", "⌥R", |s| &mut s.regex),
        ];
        let on = [self.search.exact_case, self.search.words, self.search.regex];
        let each = all.into_iter().zip(on);
        each.map(|((text, what, keys, flag), on)| {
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    let flag = flag(&mut this.search);
                    *flag = !*flag;
                    this.search_soon(cx);
                }))
                .into_any_element()
        })
        .collect()
    }

    fn hit_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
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
            .when(i == self.search.selected, |d| d.bg(t.active))
            .on_click(cx.listener(move |this, _, window, cx| this.open_hit(i, window, cx)));
        let line = match self.search.rows[i] {
            Row::File(f) => {
                let (rel, hits) = &self.search.found[f];
                let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
                let arrow = if self.search.closed.contains(rel) {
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
                let hit = &self.search.found[f].1[h];
                line.pl(px(28.))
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
                            .child(hit_text(hit, t)),
                    )
            }
        };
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
                crate::ui::panel_head("Search", t).child(
                    icon_button("popup", "zoom", t)
                        .tooltip(tip("Search with a preview", "⇧⌘F", t))
                        .on_click(cx.listener(|this, _, window, cx| this.open_find(window, cx))),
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
                    .child(field(&s.input, window, t, cx).children(self.search_toggles(cx)))
                    .child(field(&s.mask, window, t, cx))
                    .children(s.file.as_ref().map(|p| {
                        let name = p.file_name().unwrap_or_default().to_string_lossy();
                        div()
                            .flex()
                            .items_center()
                            .pl_1()
                            .text_color(t.dim)
                            .child(div().flex_1().child(format!("Only in {name}")))
                            .child(
                                icon_button("everywhere", "close", t)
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

/// The line of a hit with its matches marked. It starts near the first one, which may be far
/// along the line.
pub fn hit_text(hit: &Hit, t: Theme) -> StyledText {
    let first = hit.ranges.first().map_or(0, |r| r.start);
    let mut before = hit.text[..first].char_indices().rev();
    let cut = before.nth(39).map_or(0, |(i, _)| i);
    let lead = if cut > 0 { "…" } else { "" };
    let text = format!("{lead}{}", hit.text[cut..].replace('\t', " "));
    let found = HighlightStyle {
        background_color: Some(t.found),
        color: Some(t.text),
        ..Default::default()
    };
    let near = hit.ranges.iter().filter(|r| r.start >= cut);
    let marks: Vec<_> = near
        .map(|r| (r.start - cut + lead.len()..r.end - cut + lead.len(), found))
        .collect();
    StyledText::new(text).with_highlights(marks)
}
