//! Searching in the file: a bar over the text with fields of its own. The keyboard is where one
//! clicked last, in a field or in the text, and the bar stays until it is closed.

use gpui::{Entity, Subscription};
use hefest_editor::search::SearchOptions;

use super::*;
use crate::base::input::{Input, InputEvent};
use crate::base::ui::{button, popup, tip, tool_button};

/// In larger files matches are not counted.
const COUNTED: usize = 4 * 1024 * 1024;
const WIDE: f32 = 620.;

pub struct FindBar {
    pub query: Entity<Input>,
    pub with: Entity<Input>,
    tally: Option<Tally>,
    _events: Vec<Subscription>,
}

/// Where the matches begin, in bytes, for a version of the text and a query.
struct Tally {
    version: u64,
    query: String,
    opts: SearchOptions,
    starts: Vec<usize>,
}

impl EditorView {
    /// Opens the bar, or goes back to it, with what is selected.
    pub fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.assist.close();
        self.told = None;
        self.ed.open_find(&self.file.borrow(), replace);
        let Some(p) = &self.ed.prompt else {
            return;
        };
        let (query, with) = (p.query.clone(), p.replacement.clone());
        let t = self.theme;
        if self.bar.is_none() {
            let find = cx.new(|cx| Input::new("Find", false, t, cx));
            let put = cx.new(|cx| Input::new("Replace with", false, t, cx));
            let events = vec![
                cx.subscribe_in(&find, window, |v, input, e, window, cx| match e {
                    InputEvent::Changed => {
                        let text = input.read(cx).text().to_string();
                        if v.ed.prompt.as_ref().is_some_and(|p| p.query != text) {
                            v.ed.look_for(&v.file.borrow(), &text);
                            v.show_found(cx);
                        }
                    }
                    InputEvent::Enter => v.find_step(true, cx),
                    InputEvent::Escape => v.close_find(window, cx),
                }),
                cx.subscribe_in(&put, window, |v, input, e, window, cx| match e {
                    InputEvent::Changed => {
                        let text = input.read(cx).text().to_string();
                        if let Some(p) = &mut v.ed.prompt {
                            p.replacement = text;
                        }
                    }
                    InputEvent::Enter => v.replace_one(cx),
                    InputEvent::Escape => v.close_find(window, cx),
                }),
            ];
            put.update(cx, |i, cx| i.set(with, cx));
            self.bar = Some(FindBar {
                query: find,
                with: put,
                tally: None,
                _events: events,
            });
        }
        if let Some(bar) = &self.bar {
            bar.query.update(cx, |i, cx| i.set(query, cx));
            window.focus(&bar.query.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// The text has the keyboard again; the match stays selected.
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bar.take().is_some() {
            self.ed.prompt = None;
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// The next match, or the one before, also when the bar is closed.
    pub fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.ed.active_search().is_none() {
            let text = "Search for something first, with ⌘F";
            cx.emit(EditorEvent::Message(crate::base::platform::keys(text)));
        } else if self.ed.find_step(&self.file.borrow(), forward) {
            self.show_found(cx);
        } else {
            cx.notify();
        }
    }

    fn replace_one(&mut self, cx: &mut Context<Self>) {
        self.ed.replace_one(&mut self.file.borrow_mut());
        self.show_found(cx);
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        let n = self.ed.replace_all(&mut self.file.borrow_mut());
        self.touched(cx);
        let s = if n == 1 { "" } else { "s" };
        cx.emit(EditorEvent::Message(format!("Replaced {n} time{s}")));
    }

    pub fn turn_find(&mut self, option: char, cx: &mut Context<Self>) {
        self.ed.turn_find(&self.file.borrow(), option);
        self.show_found(cx);
    }

    /// Scrolls to the match, if it is out of sight or behind the bar.
    fn show_found(&mut self, cx: &mut Context<Self>) {
        self.touched(cx);
        let row = self.place().0.saturating_sub(self.ed.scroll_line) as f32;
        let covered = (self.bar_high() / self.theme.size.code_row).ceil() + 1.;
        if self.bar.is_some() && self.ed.scroll_line > 0 && row < covered {
            self.center = true;
        }
    }

    fn replacing(&self) -> bool {
        let p = self.ed.prompt.as_ref();
        p.is_some_and(|p| p.kind == PromptKind::Replace)
    }

    /// How much of the text's top it covers.
    pub fn bar_high(&self) -> f32 {
        if self.bar.is_none() {
            return 0.;
        }
        let row = self.theme.size.control + 6.;
        row * if self.replacing() { 2. } else { 1. } + 14.
    }

    /// Keys of the bar that its fields must not see.
    fn find_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = &self.bar else {
            return;
        };
        let (query, with) = (bar.query.focus_handle(cx), bar.with.focus_handle(cx));
        let m = e.keystroke.modifiers;
        let putting = with.is_focused(window);
        match e.keystroke.key.as_str() {
            "enter" if m.alt => {
                if let Some(ask) = self.ed.find_request(&self.file.borrow()) {
                    cx.emit(EditorEvent::Find(ask));
                }
            }
            "enter" if putting && m.secondary(cx) => self.replace_all(cx),
            "enter" if m.shift => self.find_step(false, cx),
            "up" => self.find_step(false, cx),
            "down" => self.find_step(true, cx),
            "tab" if self.replacing() => window.focus(if putting { &query } else { &with }, cx),
            // To the text, as the bar has no other field.
            "tab" => window.focus(&self.focus, cx),
            key @ ("c" | "w" | "r") if m.alt && !m.platform && !m.control => {
                let option = key.chars().next().unwrap_or('c');
                self.turn_find(option, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// How many matches there are, and which one is selected.
    fn tally(&mut self) -> Option<(String, bool)> {
        let p = self.ed.prompt.as_ref()?;
        if p.error.is_some() {
            return Some(("Not an expression".into(), true));
        }
        if p.query.is_empty() {
            return None;
        }
        let (query, opts) = (p.query.clone(), p.opts);
        let (rope, version) = (self.rope(), self.doc().version());
        if rope.len_bytes() > COUNTED {
            return None;
        }
        let bar = self.bar.as_mut()?;
        let known = bar.tally.as_ref();
        if !known.is_some_and(|k| k.version == version && k.query == query && k.opts == opts) {
            let found = self.ed.active_search();
            let found = found.map(|s| s.find_in(&rope, 0..rope.len_bytes()));
            bar.tally = Some(Tally {
                version,
                query,
                opts,
                starts: found.unwrap_or_default().iter().map(|r| r.start).collect(),
            });
        }
        let starts = &bar.tally.as_ref()?.starts;
        let here = rope.char_to_byte(self.ed.primary().from().min(rope.len_chars()));
        Some(match (starts.len(), starts.binary_search(&here)) {
            (0, _) => ("Nothing found".into(), true),
            (n, Ok(i)) => (format!("{} of {n}", i + 1), false),
            (n, Err(_)) => (format!("{n} found"), false),
        })
    }

    pub fn draw_bar(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let tally = self.tally();
        let (t, replacing) = (self.theme, self.replacing());
        let (bar, p) = (self.bar.as_ref()?, self.ed.prompt.as_ref()?);
        let field = |input: &Entity<Input>, bad: bool| {
            let on = input.focus_handle(cx).is_focused(window);
            div()
                .flex()
                .flex_1()
                .min_w(px(120.))
                .items_center()
                .gap(px(2.))
                .h(px(t.size.control))
                .pl_2()
                .pr(px(4.))
                .rounded_md()
                .bg(t.field)
                .border_1()
                .border_color(match (bad, on) {
                    (true, _) => t.removed,
                    (_, true) => t.steel,
                    _ => t.line,
                })
                .child(div().flex_1().min_w_0().child(input.clone()))
        };
        let toggle = |text: &'static str, what: &'static str, keys, key: char, on: bool| {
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
                .on_click(cx.listener(move |v, _, _, cx| v.turn_find(key, cx)))
        };
        let o = p.opts;
        let nothing = tally.as_ref().is_some_and(|c| c.1);
        // Always as wide, so that the buttons beside it stay where they are.
        let count = div()
            .flex_none()
            .w(px(96.))
            .text_size(px(t.size.small))
            .text_color(if nothing { t.removed } else { t.dim })
            .truncate()
            .children(tally.map(|c| c.0));
        let gap = t.size.button;
        let first = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(
                tool_button("replacing", if replacing { "down" } else { "right" }, t)
                    .tooltip(tip("Replace", "⌥⌘F", t))
                    .on_click(cx.listener(|v, _, window, cx| {
                        let on = !v.replacing();
                        v.open_find(on, window, cx);
                    })),
            )
            .child(
                field(&bar.query, nothing)
                    .debug_selector(|| "find-field".into())
                    .child(toggle(
                        "Aa",
                        "Match case",
                        "⌥C",
                        'c',
                        o.case_sensitive == Some(true),
                    ))
                    .child(toggle("ab", "Whole words", "⌥W", 'w', o.whole_word))
                    .child(toggle(".*", "Regular expression", "⌥R", 'r', o.regex)),
            )
            .child(count)
            .child(
                tool_button("find-up", "above", t)
                    .tooltip(tip("Previous match", "⇧↩", t))
                    .on_click(cx.listener(|v, _, _, cx| v.find_step(false, cx))),
            )
            .child(
                tool_button("find-down", "down", t)
                    .debug_selector(|| "find-down".into())
                    .tooltip(tip("Next match", "↩", t))
                    .on_click(cx.listener(|v, _, _, cx| v.find_step(true, cx))),
            )
            .child(
                tool_button("close-find", "close", t)
                    .tooltip(tip("Close", "esc", t))
                    .on_click(cx.listener(|v, _, window, cx| v.close_find(window, cx))),
            );
        let second = replacing.then(|| {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().flex_none().size(px(gap)))
                .child(field(&bar.with, false))
                .child(
                    button("replace", "Replace", false, t)
                        .tooltip(tip("Replace this one, and go to the next", "↩", t))
                        .on_click(cx.listener(|v, _, _, cx| v.replace_one(cx))),
                )
                .child(
                    button("replace-all", "Replace all", false, t)
                        .tooltip(tip("Every match in the file", "⌘↩", t))
                        .on_click(cx.listener(|v, _, _, cx| v.replace_all(cx))),
                )
        });
        let panel = popup(t)
            .key_context("FindBar")
            .capture_key_down(cx.listener(Self::find_key))
            .cursor_default()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(6.))
            .w_full()
            .max_w(px(WIDE))
            .text_size(px(t.size.text))
            .child(first)
            .children(second);
        let place = div().absolute().top_1p5().right_5().left_5().flex();
        Some(place.justify_end().child(panel))
    }
}
