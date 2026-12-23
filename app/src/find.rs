//! Find in Files: the search as a popup, with the lines found on top and the file around the
//! selected one below, as in the JetBrains IDEs and the terminal app.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, Focusable, HighlightStyle, Hsla, KeyDownEvent, ScrollStrategy,
    SharedString, StyledText, UniformListScrollHandle, Window, combine_highlights, div, prelude::*,
    px, uniform_list,
};
use hefest_editor::Hl;

use crate::input::field;
use crate::picker::{Tab, search_width, tab_strip};
use crate::platform::keys;
use crate::search::{Row, hit_text};
use crate::side::Section;
use crate::theme::Theme;
use crate::ui::{icon, icon_button, keys_hint, popup, tip};
use crate::workspace::Workspace;

/// Bigger files are not previewed.
const MAX_PREVIEW: u64 = 4 * 1024 * 1024;
/// Longer lines are cut: nobody reads them here.
const MAX_LINE: usize = 400;

pub struct Popup {
    /// The file in front when it was opened, for "This file".
    here: Option<PathBuf>,
    /// The file last asked for, and its lines once they are read.
    asked: Option<PathBuf>,
    lines: Vec<Line>,
    scroll: UniformListScrollHandle,
}

/// A line of the preview, tabs expanded, and its syntax colors.
struct Line {
    text: SharedString,
    colors: Vec<(Range<usize>, Hl)>,
    /// Where the text begins in the file's line, and how much each tab before it added.
    indent: (usize, usize),
}

/// Splits a text into lines with their colors.
fn lines(path: &Path, text: &str) -> Vec<Line> {
    let mut spans = hefest_editor::syntax::highlight_text(path, text);
    // Outer spans come before the ones inside them; sorting by start keeps that.
    spans.sort_by_key(|s| s.start);
    let mut next = 0;
    let mut open: Vec<hefest_editor::syntax::Span> = Vec::new();
    let mut at = 0;
    let mut out = Vec::new();
    for whole in text.split_inclusive('\n') {
        let from = at;
        at += whole.len();
        let line = whole.trim_end_matches(['\r', '\n']);
        let cut = line
            .char_indices()
            .nth(MAX_LINE)
            .map_or(line.len(), |c| c.0);
        let line = &line[..cut];
        while next < spans.len() && spans[next].start < at {
            open.push(spans[next]);
            next += 1;
        }
        open.retain(|s| s.end > from);
        // Tabs become four spaces, so what follows one moves by three.
        let moved = |i: usize| i + 3 * line[..i].matches('\t').count();
        let colors = open.iter().filter_map(|s| {
            let a = s.start.max(from) - from;
            let b = (s.end - from).min(line.len());
            (a < b && line.is_char_boundary(a) && line.is_char_boundary(b))
                .then(|| (moved(a)..moved(b), s.hl))
        });
        let indent = line.len() - line.trim_start().len();
        out.push(Line {
            colors: colors.collect(),
            text: line.replace('\t', "    ").into(),
            indent: (indent, moved(indent)),
        });
    }
    out
}

/// One color for each piece of a line: the innermost span's.
fn flat(line: &Line, t: Theme) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut cuts: Vec<usize> = line
        .colors
        .iter()
        .flat_map(|(r, _)| [r.start, r.end])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let pieces = cuts.windows(2).filter_map(|w| {
        let inner = line.colors.iter().rev();
        let (_, hl) = inner
            .clone()
            .find(|(r, _)| r.start <= w[0] && r.end >= w[1])?;
        Some((w[0]..w[1], HighlightStyle::color(t.syntax(*hl))))
    });
    pieces.collect()
}

impl Workspace {
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.help = false;
        if self.search.popup.is_none() {
            let here = self.editor().and_then(|e| e.read(cx).path().cloned());
            // Results kept from before are shown again, whole.
            self.search.popup = Some(Popup {
                here,
                asked: None,
                lines: Vec::new(),
                scroll: UniformListScrollHandle::new(),
            });
            self.search.lay_out();
            self.search.selected = 0;
            // As large as with the other tabs.
            self.search.input.update(cx, |i, _| i.larger = 2.);
        }
        self.focus_search(window, cx);
        self.preview_hit(cx);
        cx.notify();
    }

    pub fn close_find(&mut self, cx: &mut Context<Self>) {
        if self.search.popup.take().is_some() {
            self.search.input.update(cx, |i, _| i.larger = 0.);
            self.search.lay_out();
            self.search.selected = 0;
        }
    }

    /// Goes to another tab of the search with what is typed.
    fn find_tab(&mut self, to: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if to != Tab::Text {
            let text = self.search.input.read(cx).text().to_string();
            self.close_find(cx);
            self.focus_pane(self.focused, window, cx);
            self.search_everywhere(to, &text, window, cx);
        }
    }

    /// Moves the results to the side panel, to work through them.
    fn keep_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_find(cx);
        self.sidebar = true;
        self.section = Section::Search;
        self.focus_pane(self.focused, window, cx);
    }

    /// Shows the file around the selected hit.
    pub fn preview_hit(&mut self, cx: &mut Context<Self>) {
        let Some((path, line)) = self.search.hit().map(|h| (self.path_of(h), h.line)) else {
            return;
        };
        let Some(p) = &mut self.search.popup else {
            return;
        };
        if p.asked.as_ref() == Some(&path) {
            p.scroll
                .scroll_to_item(line.saturating_sub(1), ScrollStrategy::Center);
            return;
        }
        p.asked = Some(path.clone());
        p.lines.clear();
        // An open file is shown as edited.
        let mut editors = self.editors().map(|e| e.read(cx));
        let open = editors
            .find(|e| e.path() == Some(&path))
            .map(|e| e.doc().text().to_string());
        let of = path.clone();
        self.job(
            move || {
                let text = open.or_else(|| {
                    let small = std::fs::metadata(&of).is_ok_and(|m| m.len() <= MAX_PREVIEW);
                    let bytes = small.then(|| std::fs::read(&of).ok()).flatten()?;
                    Some(String::from_utf8_lossy(&bytes).into_owned())
                });
                text.map_or(vec![], |text| lines(&of, &text))
            },
            move |this, lines, _, cx| {
                let line = this.search.hit().map_or(1, |h| h.line);
                if let Some(p) = &mut this.search.popup
                    && p.asked.as_ref() == Some(&path)
                {
                    p.lines = lines;
                    p.scroll
                        .scroll_to_item(line.saturating_sub(1), ScrollStrategy::Center);
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn only_here(&mut self, only: bool, cx: &mut Context<Self>) {
        let here = self.search.popup.as_ref().and_then(|p| p.here.clone());
        let file = here.filter(|_| only);
        if file != self.search.file {
            self.search.file = file;
            self.search_soon(cx);
        }
        cx.notify();
    }

    /// Keys of the popup that its fields must not see.
    fn find_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let s = &mut self.search;
        match e.keystroke.key.as_str() {
            "enter" if m.secondary(cx) && !s.rows.is_empty() => self.keep_results(window, cx),
            "tab" => {
                let mask = s.mask.focus_handle(cx);
                if mask.is_focused(window) {
                    window.focus(&s.input.focus_handle(cx), cx);
                } else {
                    self.find_tab(Tab::Text.next(m.shift), window, cx);
                }
            }
            "m" if m.alt && !m.platform && !m.control => {
                window.focus(&s.mask.focus_handle(cx), cx);
            }
            key @ ("c" | "w" | "r") if m.alt && !m.platform && !m.control => {
                let flag = match key {
                    "c" => &mut s.exact_case,
                    "w" => &mut s.words,
                    _ => &mut s.regex,
                };
                *flag = !*flag;
                self.search_soon(cx);
            }
            "p" if m.alt && !m.platform && !m.control => self.only_here(false, cx),
            "f" if m.alt && !m.platform && !m.control => self.only_here(true, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn find_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(Row::Hit(f, h)) = self.search.rows.get(i).copied() else {
            return div().into_any_element();
        };
        let hit = &self.search.found[f].1[h];
        let name = hit.rel.rsplit('/').next().unwrap_or(&hit.rel);
        let on = i == self.search.selected;
        let line = div()
            .id(i)
            .flex()
            .items_center()
            .gap_4()
            .h(px(t.size.row))
            .w_full()
            .px_2()
            .rounded_md()
            .when(on, |d| d.bg(t.accent.opacity(0.32)))
            .when(!on, |d| d.hover(|d| d.bg(t.hover)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(t.size.mono)
                    .text_size(px(t.size.small))
                    .child(hit_text(hit, t)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_1()
                    .max_w(px(280.))
                    .text_color(t.dim)
                    .child(div().min_w_0().truncate().child(name.to_string()))
                    .child(div().text_color(t.faint).child(hit.line.to_string())),
            )
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                if e.click_count() > 1 {
                    this.open_hit(i, window, cx);
                } else {
                    this.search.selected = i;
                    this.preview_hit(cx);
                    cx.notify();
                }
            }));
        div().w_full().px_2().child(line).into_any_element()
    }

    /// The lines of the file, every match in it marked.
    fn preview_row(&self, i: usize) -> AnyElement {
        let t = self.theme;
        let s = &self.search;
        let line = s.popup.as_ref().and_then(|p| p.lines.get(i));
        let (Some(line), Some(Row::Hit(f, h))) = (line, s.rows.get(s.selected)) else {
            return div().h(px(t.size.code_row)).into_any_element();
        };
        let hits = &s.found[*f].1;
        let of_line = hits.iter().filter(|h| h.line == i + 1);
        // A hit's text begins after the indent.
        let marks = of_line.flat_map(|h| h.ranges.iter()).filter_map(|r| {
            let (from, to) = (r.start + line.indent.1, r.end + line.indent.1);
            let whole = line.text.is_char_boundary(from) && line.text.is_char_boundary(to);
            (to <= line.text.len() && whole).then_some((
                from..to,
                HighlightStyle {
                    background_color: Some(t.found),
                    ..Default::default()
                },
            ))
        });
        let here = hits[*h].line == i + 1;
        let styles: Vec<_> = combine_highlights(flat(line, t), marks).collect();
        div()
            .flex()
            .items_center()
            .h(px(t.size.code_row))
            .w_full()
            .when(here, |d| d.bg(t.accent.opacity(0.16)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(48.))
                    .pr_4()
                    .text_color(if here { t.text } else { t.faint })
                    .child((i + 1).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(StyledText::new(line.text.clone()).with_highlights(styles)),
            )
            .into_any_element()
    }

    pub fn draw_find(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let s = &self.search;
        let p = s.popup.as_ref()?;
        let all = window.viewport_size();
        let h = f32::from(all.height);
        let only = s.file.is_some();
        let tabs = tab_strip(Tab::Text, t, cx, Self::find_tab);
        let scope = |id: &'static str, text: &'static str, keys, on: bool, only: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(24.))
                .px_2()
                .rounded(px(5.))
                .text_color(if on { t.text } else { t.dim })
                .when(on, |d| d.bg(t.active))
                .when(!on, |d| d.hover(|d| d.bg(t.hover)))
                .tooltip(tip(text, keys, t))
                .child(text)
                .on_click(cx.listener(move |this, _, _, cx| this.only_here(only, cx)))
        };
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .h(px(t.size.head))
            .px_2()
            .child(tabs)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.dim)
                    .child(s.summary(cx)),
            )
            .when(p.here.is_some() || only, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(t.size.control))
                        .p(px(1.))
                        .rounded_md()
                        .border_1()
                        .border_color(t.line)
                        .child(scope("all", "Whole folder", "⌥P", !only, false))
                        .child(scope("here", "This file", "⌥F", only, true)),
                )
            })
            .child(
                icon_button("keep", "pin", t)
                    .tooltip(tip("Keep the results in the side panel", "⌘↩", t))
                    .on_click(cx.listener(|this, _, window, cx| this.keep_results(window, cx))),
            )
            .child(
                icon_button("close-found", "close", t)
                    .tooltip(tip("Close", "esc", t))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_find(cx);
                        this.focus_pane(this.focused, window, cx);
                    })),
            );
        let query = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(t.size.head + 2.))
            .pl_4()
            .pr_2()
            .border_t_1()
            .border_b_1()
            .border_color(t.line)
            .child(icon("search", t.dim))
            .child(div().flex_1().min_w_0().child(s.input.clone()))
            .children(self.search_toggles(cx))
            .child(
                div()
                    .w(px(220.))
                    .flex_shrink(1.)
                    .min_w(px(90.))
                    .ml_1()
                    .when(only, |d| d.opacity(0.4))
                    .child(field(&s.mask, window, t, cx)),
            );
        let blank = s.rows.is_empty();
        let room = ((h - 200.) * 0.4 / t.size.row).floor().max(3.);
        let hits = uniform_list(
            "found",
            s.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range.map(|i| this.find_row(i, cx)).collect()
            }),
        )
        .track_scroll(&s.scroll)
        .py_1()
        // Whole rows, so that the last one is not cut.
        .h(px(t.size.row * room.min(s.rows.len() as f32) + 8.));
        let shown = s.hit().map(|hit| {
            let (dir, name) = hit.rel.rsplit_once('/').unwrap_or(("", &hit.rel));
            let (image, tint): (_, Hsla) = t.file(name);
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .h(px(32.))
                .px_4()
                .border_t_1()
                .border_b_1()
                .border_color(t.line)
                .child(icon(image, tint))
                .child(div().flex_none().child(name.to_string()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(t.dim)
                        .child(dir.to_string()),
                )
        });
        let preview = uniform_list(
            "preview",
            p.lines.len(),
            cx.processor(|this, range: Range<usize>, _, _| {
                range.map(|i| this.preview_row(i)).collect()
            }),
        )
        .track_scroll(&p.scroll)
        .flex_1()
        .bg(t.plate)
        .font_family(t.size.mono)
        .text_size(px(t.size.small));
        let hints = [
            ("↩", "open"),
            ("⌘↩", "keep in the side panel"),
            ("↑↓", "choose"),
            ("⌥M", "file mask"),
            ("⇥", "next tab"),
        ];
        let panel = popup(t)
            .key_context("Find")
            .capture_key_down(cx.listener(Self::find_key))
            .on_key_down(cx.listener(Self::search_key))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.close_find(cx);
                this.focus_pane(this.focused, window, cx);
            }))
            .flex()
            .flex_col()
            .overflow_hidden()
            .w(px(search_width(window)))
            .when(!blank, |d| d.h(px((h - 120.).min(820.))))
            .child(head)
            .child(query)
            .when(!blank, |d| {
                d.child(hits)
                    .children(shown)
                    .child(preview)
                    .child(keys_hint(&hints, t))
            })
            .when(blank, |d| {
                d.child(div().px_4().py_3().text_color(t.dim).child(keys(
                    "Type to search the text of every file. The mask (⌥M) narrows it: *.rs, \
                         src/**, !*.lock",
                )))
            });
        Some(
            div()
                .absolute()
                .top(px(64.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_keeps_colors_in_place_past_tabs() {
        let all = lines(Path::new("a.py"), "def f():\n\tpass\n\nx = 1");
        assert_eq!(all.len(), 4);
        assert_eq!(all[1].text, "    pass");
        assert_eq!(all[1].indent, (1, 4));
        let pass = all[1].colors.iter().find(|c| c.0 == (4..8));
        assert!(matches!(pass, Some((_, Hl::Keyword))));
        // Every piece has one color, and they do not overlap.
        let styles = flat(&all[0], Theme::dark());
        assert!(styles.windows(2).all(|w| w[0].0.end <= w[1].0.start));
    }
}
