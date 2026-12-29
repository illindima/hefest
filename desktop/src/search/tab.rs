//! A search in a tab, for longer work: what was found by file on one side, the file around it on
//! the other. Each has its own question and stays until it is closed, also over a restart; the
//! popup (`find.rs`) is for a quick look.

use std::cell::Cell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt as _;
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, ListHorizontalSizingBehavior, MouseButton, MouseMoveEvent, Pixels,
    ScrollStrategy, Subscription, Window, canvas, div, prelude::*, px, uniform_list,
};
use hefest_core::Axis;
use hefest_core::model::find::{Hit, SearchQuery};
use serde::{Deserialize, Serialize};

use crate::base::input::{InputEvent, field};
use crate::base::platform::keys;
use crate::base::sizes::ROUND;
use crate::base::theme::Theme;
use crate::base::ui::{button, icon, icon_label, tip, tool_button};
use crate::panes::{Item, is_main};
use crate::search::popup::{Preview, preview_row};
use crate::search::{Row, Search, Toggle, folders, row, toggles};
use crate::workspace::Workspace;

/// From here on the file is beside the list, not below it.
const WIDE: f32 = 760.;
/// Of the room, for the list.
const SHARE: Range<f32> = 0.2..0.8;
/// So many files are named to an agent, and so many lines of each.
const FILES: usize = 40;
const LINES: usize = 12;
/// How much of the file's width its line numbers take.
const NUMBERS: f32 = 60.;

/// What a tab looks for, as it is kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Asked {
    pub text: String,
    #[serde(default)]
    pub mask: String,
    #[serde(default)]
    pub exact_case: bool,
    #[serde(default)]
    pub words: bool,
    #[serde(default)]
    pub regex: bool,
    /// Only this file.
    #[serde(default)]
    pub file: Option<PathBuf>,
    /// Only in these of several folders.
    #[serde(default)]
    pub folders: Vec<String>,
}

impl Asked {
    pub fn of(s: &Search, cx: &App) -> Self {
        Self {
            text: s.input.read(cx).text().to_string(),
            mask: s.mask.read(cx).text().to_string(),
            exact_case: s.exact_case,
            words: s.words,
            regex: s.regex,
            file: s.file.clone(),
            folders: s.only.clone(),
        }
    }
}

pub enum SearchEvent {
    Run(SearchQuery),
    /// Show the file around the selected line.
    Look(Hit),
    Open {
        hit: Hit,
        beside: bool,
    },
    /// Give what was found to an agent.
    Tell,
    /// Its name is another one.
    Named,
}

pub struct SearchTab {
    pub search: Search,
    preview: Preview,
    /// Selected once it is found.
    seek: Option<(String, usize)>,
    /// The files were not known yet.
    pub waits: bool,
    share: f32,
    drags: bool,
    /// Where the list and the file are.
    area: Rc<Cell<Bounds<Pixels>>>,
    theme: Theme,
    _events: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for SearchTab {}

impl Focusable for SearchTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.input.focus_handle(cx)
    }
}

impl SearchTab {
    pub fn new(asked: Asked, theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut search = Search::new(theme, cx);
        search.exact_case = asked.exact_case;
        search.words = asked.words;
        search.regex = asked.regex;
        search.file = asked.file;
        search.only = asked.folders;
        search.input.update(cx, |i, cx| {
            i.larger = 2.;
            // An empty one would look again, for nothing.
            if !asked.text.is_empty() {
                i.set(asked.text, cx);
            }
        });
        if !asked.mask.is_empty() {
            search.mask.update(cx, |i, cx| i.set(asked.mask, cx));
        }
        let events = [search.input.clone(), search.mask.clone()].map(|input| {
            cx.subscribe(&input, |this, _, e, cx| match e {
                InputEvent::Changed => this.soon(cx),
                InputEvent::Enter => this.open(this.search.selected, false, cx),
                InputEvent::Escape => {}
            })
        });
        let mut tab = Self {
            search,
            preview: Preview::default(),
            seek: None,
            waits: false,
            share: 0.42,
            drags: false,
            area: Rc::default(),
            theme,
            _events: events.into(),
        };
        // Nobody listened yet when the text was put in.
        if !tab.search.input.read(cx).text().is_empty() {
            tab.soon(cx);
        }
        tab
    }

    pub fn set_theme(&mut self, t: Theme, cx: &mut Context<Self>) {
        self.theme = t;
        self.search.set_theme(t, cx);
        cx.notify();
    }

    /// `Search`, or what it looks for.
    pub fn name(&self, cx: &App) -> String {
        let text = self.search.input.read(cx).text().trim();
        match (&self.search.title, text) {
            (Some(title), _) => title.clone(),
            (None, "") => "Search".into(),
            (None, text) => text.chars().filter(|c| !c.is_control()).take(40).collect(),
        }
    }

    // ---- searching ---------------------------------------------------------------------

    pub fn soon(&mut self, cx: &mut Context<Self>) {
        self.search.stop();
        cx.emit(SearchEvent::Named);
        let generation = self.search.generation;
        let timer = cx.background_executor().timer(Duration::from_millis(90));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                if this.search.generation == generation {
                    this.run(cx);
                }
            });
        })
        .detach();
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        self.preview = Preview::default();
        if let Some(query) = self.search.begin(cx) {
            cx.emit(SearchEvent::Run(query));
        }
        cx.notify();
    }

    fn found(&mut self, hits: Vec<Hit>, cx: &mut Context<Self>) {
        // Files come in any order: what is selected stays selected.
        let chosen = self.seek.clone().or_else(|| {
            let moved = self.search.selected > self.search.first();
            let hit = self.search.hit().filter(|_| moved)?;
            Some((hit.rel.clone(), hit.line))
        });
        self.search.put(hits);
        let at = chosen.and_then(|(rel, line)| {
            let s = &self.search;
            s.rows.iter().position(|r| match *r {
                Row::Hit(f, h) => s.found[f].0 == rel && s.found[f].1[h].line == line,
                Row::File(_) | Row::Folder(_) => false,
            })
        });
        if let Some(at) = at {
            self.seek = None;
            self.select(at, cx);
        } else if self.search.selected == 0 {
            self.search.selected = self.search.first();
            self.look(cx);
        }
        cx.notify();
    }

    /// Results that are there already, such as several definitions of a name.
    fn take(&mut self, title: String, found: Vec<(String, Vec<Hit>)>, cx: &mut Context<Self>) {
        self.search.stop();
        self.search.found = found;
        self.search.title = Some(title);
        self.search.lay_out();
        self.search.selected = self.search.first();
        self.look(cx);
        cx.notify();
    }

    // ---- going through it --------------------------------------------------------------

    fn select(&mut self, row: usize, cx: &mut Context<Self>) {
        self.search.selected = row.min(self.search.rows.len().saturating_sub(1));
        let to = self.search.selected;
        self.search
            .scroll
            .scroll_to_item(to, ScrollStrategy::Nearest);
        self.look(cx);
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        if let Some(hit) = self.search.near().cloned() {
            cx.emit(SearchEvent::Look(hit));
        }
    }

    /// Brings the match into view if its line is long.
    fn aside(&self) {
        let all = f32::from(self.area.get().size.width);
        let wide = match all >= WIDE {
            true => all * (1. - self.share),
            false => all,
        };
        // A letter of the code's font is about so wide. Before the text are the numbers.
        let letter = self.theme.size.code * 0.602;
        let room = ((wide - NUMBERS) / letter).max(10.) as usize;
        if let Some(hit) = self.search.near() {
            self.preview.aside(hit, room, letter);
        }
    }

    fn open(&mut self, row: usize, beside: bool, cx: &mut Context<Self>) {
        self.search.selected = row;
        if let Some(hit) = self.search.near().cloned() {
            cx.emit(SearchEvent::Open { hit, beside });
        }
        cx.notify();
    }

    fn all_folded(&self) -> bool {
        let s = &self.search;
        !s.found.is_empty() && s.found.iter().all(|f| s.closed.contains(&f.0))
    }

    fn fold_all(&mut self, cx: &mut Context<Self>) {
        let fold = !self.all_folded();
        let s = &mut self.search;
        s.closed.clear();
        if fold {
            s.closed.extend(s.found.iter().map(|f| f.0.clone()));
        }
        s.lay_out();
        s.selected = if fold { 0 } else { s.first() };
        self.look(cx);
        cx.notify();
    }

    fn take_off(&mut self, row: usize, cx: &mut Context<Self>) {
        self.search.take_off(row);
        self.look(cx);
        cx.notify();
    }

    /// What was found, as a request to an agent: where, not what, since it reads the files.
    pub fn told(&self, mention: impl Fn(&str) -> String, cx: &App) -> String {
        let s = &self.search;
        let files = s.found.iter().take(FILES).map(|(rel, hits)| {
            let mut lines: Vec<usize> = hits.iter().map(|h| h.line).collect();
            lines.dedup();
            let more = lines.len() > LINES;
            let lines: Vec<String> = lines.iter().take(LINES).map(|l| l.to_string()).collect();
            let more = if more { ", …" } else { "" };
            let word = if lines.len() == 1 { "line" } else { "lines" };
            format!("@{} ({word} {}{more})", mention(rel), lines.join(", "))
        });
        let files: Vec<String> = files.collect();
        let rest = s.found.len().saturating_sub(FILES);
        let rest = match rest {
            0 => String::new(),
            n => format!(" and {n} more files"),
        };
        let text = format!(
            "Look at the places where “{}” is found: {}{rest}. ",
            self.name(cx),
            files.join("; ")
        );
        // On one line, so that nothing in a file's name sends it.
        text.chars().filter(|c| !c.is_control()).collect()
    }

    // ---- keys --------------------------------------------------------------------------

    /// Those its fields must not see.
    fn capture(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let alt = m.alt && !m.platform && !m.control;
        let (input, mask) = (&self.search.input, &self.search.mask);
        let (input, mask) = (input.focus_handle(cx), mask.focus_handle(cx));
        match e.keystroke.key.as_str() {
            "enter" if m.secondary(cx) => self.open(self.search.selected, true, cx),
            "tab" if !m.control && !m.platform => {
                let to = if mask.is_focused(window) { input } else { mask };
                window.focus(&to, cx);
            }
            "m" if alt => window.focus(&mask, cx),
            "p" if alt => {
                let next = self.search.next_folder();
                self.look_in(next, false, cx);
            }
            key if alt && Toggle::of(key).is_some() => {
                if let Some(which) = Toggle::of(key) {
                    self.turn(which, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        let at = self.search.selected;
        let to = match e.keystroke.key.as_str() {
            "up" => at.saturating_sub(1),
            "down" => at + 1,
            "pageup" => at.saturating_sub(10),
            "pagedown" => at + 10,
            _ => return,
        };
        self.select(to, cx);
        cx.stop_propagation();
    }

    fn look_in(&mut self, folder: Option<String>, more: bool, cx: &mut Context<Self>) {
        self.search.look_in(folder, more);
        self.soon(cx);
    }

    fn turn(&mut self, which: Toggle, cx: &mut Context<Self>) {
        self.search.turn(which);
        self.soon(cx);
    }

    // ---- drawing -----------------------------------------------------------------------

    fn draw_head(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let s = &self.search;
        let any = !s.found.is_empty();
        let folded = self.all_folded();
        let query = field(&s.input, window, t, cx)
            .debug_selector(|| "search-tab-field".into())
            .flex_1()
            .min_w(px(200.))
            .pl(px(10.))
            .children(toggles(s, t, Self::turn, cx));
        let mask = field(&s.mask, window, t, cx)
            .flex_1()
            .flex_basis(px(0.))
            .min_w(px(160.))
            .max_w(px(300.));
        let fields = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(query.flex_grow(3.))
            .when(s.file.is_none(), |d| d.child(mask))
            .children(s.file.as_ref().map(|p| {
                let name = p.file_name().unwrap_or_default().to_string_lossy();
                button("everywhere", format!("Only in {name}"), false, t)
                    .h(px(t.size.control))
                    .child(icon("close", t.dim))
                    .tooltip(tip("Search every file", "", t))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.search.file = None;
                        this.soon(cx);
                    }))
            }));
        let about = s.summary(cx);
        let says = !about.is_empty();
        let line = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(t.size.button))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.dim)
                    .child(about),
            )
            .when(any, |d| {
                let (image, about) = match folded {
                    true => ("unfold", "Show the lines of every file"),
                    false => ("fold", "Show only the files"),
                };
                d.child(
                    tool_button("fold-all", image, t)
                        .tooltip(tip(about, "", t))
                        .on_click(cx.listener(|this, _, _, cx| this.fold_all(cx))),
                )
                .child(
                    tool_button("again", "refresh", t)
                        .tooltip(tip("Search again", "", t))
                        .on_click(cx.listener(|this, _, _, cx| this.soon(cx))),
                )
                .child(
                    icon_label("tell", "agent", "Give to an agent", t)
                        .ml_1()
                        .debug_selector(|| "search-tell".into())
                        .tooltip(tip(
                            "Names these files and lines in its prompt. You write the rest",
                            "",
                            t,
                        ))
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SearchEvent::Tell);
                        })),
                )
            });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .px(px(12.))
            .pt(px(12.))
            .pb(px(8.))
            .child(fields)
            .children(folders(s, t, Self::look_in, cx))
            .when(says || any, |d| d.child(line))
    }

    fn draw_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let folds = match self.search.rows.get(i) {
            Some(Row::File(_) | Row::Folder(_)) => true,
            Some(Row::Hit(..)) => false,
            None => return div().into_any_element(),
        };
        let off = div()
            .id("off")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.))
            .rounded(px(4.))
            .invisible()
            .group_hover("hit", |d| d.visible())
            .hover(|d| d.bg(t.active))
            .tooltip(tip("Done with it: take it off the list", "", t))
            .child(icon("close-small", t.dim))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.take_off(i, cx);
            }));
        let line = row(&self.search, i, t)
            .debug_selector(move || format!("found-{i}"))
            .group("hit")
            .child(off)
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                match (folds, e.click_count()) {
                    (true, 1) => {
                        this.search.selected = i;
                        this.look(cx);
                        this.search.fold(i);
                        cx.notify();
                    }
                    (true, _) => {}
                    (false, 1) => this.select(i, cx),
                    (false, _) => this.open(i, false, cx),
                }
            }));
        div().w_full().px_2().child(line).into_any_element()
    }

    /// The file around the selected line, with its name and ways to open it.
    fn draw_file(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let head = self.search.near().map(|hit| {
            let (dir, name) = hit.rel.rsplit_once('/').unwrap_or(("", &hit.rel));
            let (image, tint) = t.file(name);
            let at = format!("{dir}  line {}", hit.line);
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .h(px(t.size.head))
                .pl(px(12.))
                .pr(px(12.))
                .border_b_1()
                .border_color(t.line)
                .child(icon(image, tint))
                .child(div().flex_none().child(name.to_string()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(t.size.small))
                        .text_color(t.dim)
                        .child(at),
                )
                .child(
                    button("open-hit", "Open", false, t)
                        .tooltip(tip("Open it at this line", "↩", t))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open(this.search.selected, false, cx);
                        })),
                )
                .child(
                    icon_label("open-beside", "split", "Open beside", t)
                        .debug_selector(|| "open-beside".into())
                        .tooltip(tip("Open it beside this search", "⌘↩", t))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open(this.search.selected, true, cx);
                        })),
                )
        });
        let lines = uniform_list(
            "around",
            self.preview.lines.len(),
            cx.processor(|this, range: Range<usize>, _, _| {
                let lines = range.map(|i| {
                    preview_row(
                        &this.search,
                        &this.preview,
                        i,
                        this.theme.size.code,
                        this.theme,
                    )
                });
                lines.collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.preview.scroll)
        .with_width_from_item(self.preview.longest())
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .flex_1()
        .font_family(t.size.mono)
        .text_size(px(t.size.code));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(head)
            .child(lines)
    }

    /// Before anything is looked for, or when nothing was found.
    fn draw_blank(&self, cx: &App) -> Div {
        let t = self.theme;
        let asked = !self.search.input.read(cx).text().is_empty();
        let some = !self.search.only.is_empty();
        let (title, about) = match asked {
            true if some => (
                "Nothing in this folder",
                "The others were not searched. ⌥P goes on to the next, and then to all of them.",
            ),
            true => (
                "Nothing here",
                "Try fewer letters, another file mask, or turn off “Match case” and “Whole words”.",
            ),
            false => (
                "Search every file",
                "The results stay in this tab, by file, with the file beside them. Take off what you \
                 are done with, or give the list to an agent.",
            ),
        };
        let hint = |k: &str, what: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(crate::base::ui::key_cap(k, t))
                .child(div().text_color(t.dim).child(what))
        };
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .max_w(px(440.))
                    .gap_2()
                    .child(icon("search-big", t.faint))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                    .child(div().text_color(t.dim).child(keys(about)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .pt_2()
                            .child(hint("⌥M", "Which files: *.rs, src/**, !*.lock"))
                            .child(hint("↩", "Open the selected line"))
                            .child(hint("⌘↩", "Open it beside the search")),
                    ),
            )
    }
}

impl Render for SearchTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let blank = self.search.rows.is_empty();
        let wide = f32::from(self.area.get().size.width) >= WIDE;
        let area = self.area.clone();
        let seen = cx.entity().downgrade();
        // How wide it is decides how it is laid out: known once it was drawn.
        let measure = canvas(
            move |bounds, _, cx| {
                let before = area.replace(bounds).size.width;
                if (f32::from(before) >= WIDE) != (f32::from(bounds.size.width) >= WIDE) {
                    cx.defer(move |cx| {
                        let _ = seen.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        let list = uniform_list(
            "found-in-tab",
            self.search.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range.map(|i| this.draw_row(i, cx)).collect()
            }),
        )
        .track_scroll(&self.search.scroll)
        .size_full()
        .py_1();
        let share = gpui::relative(self.share);
        let list = div().flex_none().min_w_0().min_h_0().child(list);
        let list = if wide {
            list.h_full().w(share)
        } else {
            list.w_full().h(share)
        };
        // Wider than it looks, to be easy to take.
        let edge = div()
            .id("search-edge")
            .debug_selector(|| "search-edge".into())
            .flex()
            .flex_none()
            .justify_center()
            .items_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drags = true;
                    cx.stop_propagation();
                }),
            );
        let line = div().bg(if self.drags { t.accent } else { t.line });
        let edge = match wide {
            true => edge
                .w(px(7.))
                .h_full()
                .cursor_col_resize()
                .child(line.w(px(1.)).h_full()),
            false => edge
                .h(px(7.))
                .w_full()
                .cursor_row_resize()
                .child(line.h(px(1.)).w_full()),
        };
        let body = div()
            .relative()
            .flex()
            .when(!wide, |d| d.flex_col())
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(t.line)
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if !this.drags {
                    return;
                }
                if e.pressed_button != Some(MouseButton::Left) {
                    this.drags = false;
                    return cx.notify();
                }
                let (at, all) = (e.position - this.area.get().origin, this.area.get().size);
                let share = match wide {
                    true => at.x / all.width,
                    false => at.y / all.height,
                };
                this.share = share.clamp(SHARE.start, SHARE.end);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drags = false;
                    cx.notify();
                }),
            )
            .child(measure);
        let body = match blank {
            true => body.child(self.draw_blank(cx)),
            false => body.child(list).child(edge).child(self.draw_file(cx)),
        };
        div()
            .key_context("SearchTab")
            .flex()
            .flex_col()
            .size_full()
            .bg(t.plate)
            .rounded_b(px(ROUND))
            .capture_key_down(cx.listener(Self::capture))
            .on_key_down(cx.listener(Self::on_key))
            .child(self.draw_head(window, cx))
            .child(body)
    }
}

impl Workspace {
    pub fn search_tabs(&self) -> Vec<Entity<SearchTab>> {
        let tabs = self.items().filter_map(|i| match i {
            Item::Search(v) => Some(v.clone()),
            _ => None,
        });
        tabs.collect()
    }

    /// Goes to the search that is open, or opens one. With text selected, or from a search, it is
    /// always a new one.
    pub fn open_search_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = match self.current() {
            Some(Item::Editor(e)) => {
                let e = e.read(cx);
                let any = !e.ed.primary().is_empty();
                any.then(|| e.ed.search_seed(&e.doc())).flatten()
            }
            _ => None,
        };
        let in_one = matches!(self.current(), Some(Item::Search(_)));
        if from.is_none()
            && !in_one
            && let Some(open) = self.search_tabs().pop()
        {
            return self.show(&Item::Search(open), window, cx);
        }
        let asked = Asked {
            text: from.unwrap_or_default(),
            ..Asked::default()
        };
        let pane = self.main_pane();
        self.add_search_tab(asked, pane, window, cx);
    }

    pub fn add_search_tab(
        &mut self,
        asked: Asked,
        pane: hefest_core::PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SearchTab> {
        let theme = self.theme;
        let places = self.index.places().clone();
        let view = cx.new(|cx| {
            let mut tab = SearchTab::new(asked, theme, cx);
            tab.search.folders = places.names();
            tab
        });
        let events = cx.subscribe_in(&view, window, Self::on_search_tab);
        self.subscriptions.push(events);
        self.add(Item::Search(view.clone()), pane, window, cx);
        view
    }

    /// What the popup or the side panel found goes on in a tab.
    pub fn search_to_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = Asked::of(&self.search, cx);
        let ready = self.search.title.clone();
        let ready = ready.map(|title| (title, self.search.found.clone()));
        let hit = self.search.near().map(|h| (h.rel.clone(), h.line));
        self.close_find(cx);
        let pane = self.main_pane();
        let asked = match ready {
            // These were not looked for by a text.
            Some(_) => Asked {
                file: asked.file,
                ..Asked::default()
            },
            None => asked,
        };
        let view = self.add_search_tab(asked, pane, window, cx);
        view.update(cx, |v, cx| {
            v.seek = hit;
            if let Some((title, found)) = ready {
                v.take(title, found, cx);
            }
        });
    }

    fn on_search_tab(
        &mut self,
        view: &Entity<SearchTab>,
        e: &SearchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            SearchEvent::Named => cx.notify(),
            SearchEvent::Run(query) => self.run_search_tab(view, query.clone(), cx),
            SearchEvent::Look(hit) => self.look_around(view, hit, cx),
            SearchEvent::Open { hit, beside } => {
                let path = self.path_in(view, hit, cx);
                if *beside {
                    self.go_beside(window, cx);
                }
                self.push_nav(cx);
                self.open_at(&path, hit.line.saturating_sub(1), hit.col, window, cx);
            }
            SearchEvent::Tell => {
                let places = self.index.places();
                let v = view.read(cx);
                let mention = |rel: &str| match &v.search.file {
                    Some(only) => places.mention(only),
                    None => places.mention(&self.index.abs(rel)),
                };
                let text = v.told(mention, cx);
                self.send_text(text, window, cx);
            }
        }
    }

    /// The file of a hit. A single file that is searched may be outside the folder.
    fn path_in(&self, view: &Entity<SearchTab>, hit: &Hit, cx: &App) -> PathBuf {
        let only = view.read(cx).search.file.clone();
        only.unwrap_or_else(|| self.index.abs(&hit.rel))
    }

    fn run_search_tab(
        &mut self,
        view: &Entity<SearchTab>,
        query: SearchQuery,
        cx: &mut Context<Self>,
    ) {
        let s = &view.read(cx).search;
        let (generation, only) = (s.generation, s.file.clone());
        let waits = only.is_none() && self.index.files().is_empty();
        let (send, mut hits) = futures::channel::mpsc::unbounded();
        let give = move |more| {
            let _ = send.unbounded_send(more);
        };
        let work = self.looking(query, only, s.cancel.clone(), give, cx);
        let work = cx.background_executor().spawn(async move { work() });
        view.update(cx, |v, cx| {
            v.waits = waits;
            cx.spawn(async move |this, cx| {
                while let Some(more) = hits.next().await {
                    let goes_on = this.update(cx, |v, cx| {
                        let same = v.search.generation == generation;
                        if same {
                            v.found(more, cx);
                        }
                        same
                    });
                    if !matches!(goes_on, Ok(true)) {
                        return;
                    }
                }
                let result = work.await;
                let _ = this.update(cx, |v, cx| {
                    if v.search.generation == generation {
                        v.search.ended(result);
                        cx.notify();
                    }
                });
            })
            .detach();
        });
    }

    /// The files are known now, or have other names: tabs that depend on it look again.
    pub fn search_tabs_again(&mut self, all: bool, cx: &mut Context<Self>) {
        for view in self.search_tabs() {
            view.update(cx, |v, cx| {
                v.search.know(self.index.places());
                if (all || v.waits) && v.search.title.is_none() {
                    v.soon(cx);
                }
            });
        }
    }

    fn look_around(&mut self, view: &Entity<SearchTab>, hit: &Hit, cx: &mut Context<Self>) {
        let (path, line) = (self.path_in(view, hit, cx), hit.line);
        let there = view.update(cx, |v, _| {
            let there = v.preview.at(&path, line);
            v.aside();
            there
        });
        if there {
            return;
        }
        let open = self.open_text_of(&path, cx);
        let (of, weak) = (path.clone(), view.downgrade());
        self.job(
            move || Preview::read(&of, open),
            move |_, lines, _, cx| {
                let _ = weak.update(cx, |v, cx| {
                    if v.preview.asked.as_ref() == Some(&path) {
                        v.preview.lines = lines;
                        v.preview.go(v.search.near().map_or(1, |h| h.line));
                        v.aside();
                        cx.notify();
                    }
                });
            },
            cx,
        );
    }

    /// Another pane for files, next to the one in front: one that is there, or a new one.
    pub fn go_beside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.focused;
        let mut others = self.tree.leaves();
        others.retain(|id| is_main(*id) && *id != from && !self.only_agents(*id));
        let to = others.first().copied().unwrap_or_else(|| {
            let id = self.new_pane();
            self.tree.split(from, Axis::Horizontal, id);
            id
        });
        self.zoomed = false;
        self.focus_pane(to, window, cx);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use gpui::TestAppContext;

    fn hit(rel: &str, line: usize) -> Hit {
        let text = format!("use {rel}");
        let hits = hefest_fs::search::search_text(
            rel,
            &text,
            &SearchQuery {
                pattern: "use".into(),
                ..SearchQuery::default()
            },
            1,
        );
        Hit {
            line,
            ..hits.unwrap().remove(0)
        }
    }

    #[gpui::test]
    fn what_is_done_goes_and_the_rest_can_be_told(cx: &mut TestAppContext) {
        let tab = cx.new(|cx| SearchTab::new(Asked::default(), Theme::dark(), cx));
        tab.update(cx, |v, cx| {
            v.found(vec![hit("a.rs", 1), hit("a.rs", 4), hit("b.rs", 2)], cx);
            // Files and lines: a, 1, 4, b, 2.
            assert_eq!((v.search.rows.len(), v.search.selected), (5, 1));
            v.take_off(1, cx);
            assert_eq!(v.search.near().unwrap().line, 4);
            // The last line of a file takes the file along.
            v.take_off(3, cx);
            assert_eq!(v.search.found.len(), 1);
            let told = v.told(|rel| format!("src/{rel}\n"), cx);
            assert!(
                told.contains("@src/a.rs (line 4)") && !told.contains('\n'),
                "{told}"
            );
            v.fold_all(cx);
            assert!(v.all_folded() && v.search.rows.len() == 1);
            assert_eq!(v.search.near().unwrap().line, 4);
        });
    }

    #[test]
    fn what_is_asked_is_kept() {
        let asked = Asked {
            text: "x".into(),
            regex: true,
            file: Some("/w/a.rs".into()),
            ..Asked::default()
        };
        let text = serde_json::to_string(&asked).unwrap();
        assert_eq!(serde_json::from_str::<Asked>(&text).unwrap(), asked);
        // What is new later may be missing.
        assert!(serde_json::from_str::<Asked>(r#"{"text":"x"}"#).is_ok());
    }
}
