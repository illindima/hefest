//! A look at definitions without leaving the file: each with the lines around it, right under
//! the name.

use std::ops::Range;
use std::path::PathBuf;

use gpui::{
    Anchor, AnyElement, Context, Entity, FocusHandle, KeyDownEvent, UniformListScrollHandle,
    Window, anchored, deferred, div, point, prelude::*, px, uniform_list,
};
use hefest_core::model::find::Hit;

use crate::base::ui::{button, icon, popup, tip, tool_button};
use crate::code::nav::Place;
use crate::search::hit_text;
use crate::search::popup::{Preview, preview_line};
use crate::views::editor::EditorView;
use crate::workspace::Workspace;

const WIDE: Range<f32> = 560. ..1100.;
const LIST: f32 = 300.;
/// Lines of code it shows.
const ROWS: f32 = 13.;

pub struct Peek {
    found: Vec<(PathBuf, Hit)>,
    selected: usize,
    preview: Preview,
    /// The name it hangs from: its editor and character.
    editor: Entity<EditorView>,
    at: usize,
    focus: FocusHandle,
    list: UniformListScrollHandle,
}

impl Workspace {
    pub fn open_peek(
        &mut self,
        here: &Place,
        found: Vec<(PathBuf, Hit)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        let at = editor.update(cx, |e, _| {
            e.assist.close();
            let rope = e.rope();
            let line = here.1.min(rope.len_lines().saturating_sub(1));
            (rope.line_to_char(line) + here.2).min(rope.len_chars())
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.peek = Some(Peek {
            found,
            selected: 0,
            preview: Preview::default(),
            editor,
            at,
            focus,
            list: UniformListScrollHandle::new(),
        });
        self.peek_at(0, cx);
    }

    /// The text has the keyboard again.
    pub fn close_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.peek.take() {
            if p.focus.is_focused(window) {
                self.focus_pane(self.focused, window, cx);
            }
            cx.notify();
        }
    }

    fn peek_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(p) = &mut self.peek else {
            return;
        };
        let Some((path, line)) = p.found.get(i).map(|(p, h)| (p.clone(), h.line)) else {
            return;
        };
        p.selected = i;
        p.list.scroll_to_item(i, gpui::ScrollStrategy::Nearest);
        cx.notify();
        if p.preview.at(&path, line) {
            return;
        }
        let open = self.open_text_of(&path, cx);
        let of = path.clone();
        self.job(
            move || Preview::read(&of, open),
            move |this, lines, _, cx| {
                if let Some(p) = &mut this.peek
                    && p.preview.asked.as_ref() == Some(&path)
                {
                    p.preview.lines = lines;
                    let line = p.found.get(p.selected).map_or(1, |(_, h)| h.line);
                    p.preview.go(line);
                    cx.notify();
                }
            },
            cx,
        );
    }

    /// Goes to the definition shown.
    pub fn open_peeked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.peek else {
            return;
        };
        let to = p.found.get(p.selected).cloned();
        self.close_peek(window, cx);
        if let Some((path, h)) = to {
            self.push_nav(cx);
            self.open_at(&path, h.line - 1, h.col, window, cx);
        }
    }

    fn peek_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.peek else {
            return;
        };
        let (at, all) = (p.selected, p.found.len());
        match e.keystroke.key.as_str() {
            "escape" => self.close_peek(window, cx),
            "enter" => self.open_peeked(window, cx),
            "down" => self.peek_at((at + 1) % all, cx),
            "up" => self.peek_at((at + all - 1) % all, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub fn draw_peek(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (t, p) = (self.theme, self.peek.as_ref()?);
        let view = p.editor.read(cx);
        let spot = view.box_of(p.at)?;
        let text = view.text_bounds();
        let (_, hit) = p.found.get(p.selected)?;
        let row = (t.size.quote * crate::base::sizes::CODE_LINE).round();
        let high = ROWS * row + t.size.control + 2.;
        let (dir, name) = hit.rel.rsplit_once('/').unwrap_or(("", &hit.rel));
        let (image, tint) = t.file(name);
        let many = p.found.len() > 1;
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(t.size.control + 2.))
            .pl_3()
            .pr_1()
            .border_b_1()
            .border_color(t.line)
            .child(icon(image, tint))
            .child(div().flex_none().child(name.to_string()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.dim)
                    .child(dir.to_string()),
            )
            .when(many, |d| {
                let of = format!("{} of {}", p.selected + 1, p.found.len());
                d.child(div().flex_none().text_color(t.dim).child(of))
            })
            .child(
                button("open-peeked", "Open", false, t)
                    .debug_selector(|| "open-peeked".into())
                    .h(px(t.size.button - 2.))
                    .tooltip(tip("Go there", "↩", t))
                    .on_click(cx.listener(|this, _, window, cx| this.open_peeked(window, cx))),
            )
            .child(
                tool_button("close-peek", "close", t)
                    .tooltip(tip("Close", "esc", t))
                    .on_click(cx.listener(|this, _, window, cx| this.close_peek(window, cx))),
            );
        let code = uniform_list(
            "peeked",
            p.preview.lines.len(),
            cx.processor(|this, range: Range<usize>, _, _| {
                let (t, Some(p)) = (this.theme, &this.peek) else {
                    return Vec::new();
                };
                let Some((path, now)) = p.found.get(p.selected) else {
                    return Vec::new();
                };
                let of = p.found.iter().filter(|(f, _)| f == path);
                let hits: Vec<&Hit> = of.map(|(_, h)| h).collect();
                let line = |i| {
                    let hits = hits.iter().copied();
                    preview_line(&p.preview, i, hits, now.line == i + 1, t.size.quote, t)
                };
                range.map(line).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&p.preview.scroll)
        .flex_1()
        .h_full()
        .bg(t.plate)
        .font_family(t.size.mono)
        .text_size(px(t.size.quote));
        let list = many.then(|| {
            uniform_list(
                "definitions",
                p.found.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.map(|i| this.peek_row(i, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&p.list)
            .flex_none()
            .w(px(LIST))
            .h_full()
            .p_1()
            .border_l_1()
            .border_color(t.line)
        });
        let wide = f32::from(text.size.width) - 24.;
        let what = popup(t)
            .id("peek")
            .debug_selector(|| "peek".into())
            .track_focus(&p.focus)
            .key_context("Peek")
            .on_key_down(cx.listener(Self::peek_key))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_peek(window, cx)))
            .cursor_default()
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_color(t.steel.opacity(0.7))
            .w(px(wide.clamp(WIDE.start, WIDE.end)))
            .h(px(high))
            .text_size(px(t.size.text))
            .child(head)
            .child(div().flex().flex_1().min_h_0().child(code).children(list));
        let window_high = f32::from(window.viewport_size().height);
        let below = f32::from(spot.bottom()) + high + 8. <= window_high
            || spot.bottom() < window.viewport_size().height / 2.;
        let (y, anchor) = if below {
            (spot.bottom() + px(2.), Anchor::TopLeft)
        } else {
            (spot.top() - px(2.), Anchor::BottomLeft)
        };
        let place = anchored()
            .position(point(text.left(), y))
            .anchor(anchor)
            .snap_to_window_with_margin(px(8.));
        Some(
            deferred(place.child(what))
                .with_priority(1)
                .into_any_element(),
        )
    }

    fn peek_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some((p, (_, hit))) = self.peek.as_ref().and_then(|p| Some((p, p.found.get(i)?)))
        else {
            return div().into_any_element();
        };
        let on = i == p.selected;
        let name = hit.rel.rsplit('/').next().unwrap_or_default().to_string();
        div()
            .id(i)
            .flex()
            .flex_col()
            .justify_center()
            .w_full()
            .h(px(t.size.tall_row))
            .px_2()
            .rounded_md()
            .when(on, |d| d.bg(t.accent.opacity(0.32)))
            .when(!on, |d| d.hover(|d| d.bg(t.hover)))
            .child(
                div()
                    .truncate()
                    .font_family(t.size.mono)
                    .text_size(px(t.size.small))
                    .child(hit_text(hit, t, 12)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(format!("{name}:{}", hit.line)),
            )
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                this.peek_at(i, cx);
                if e.click_count() > 1 {
                    this.open_peeked(window, cx);
                }
            }))
            .into_any_element()
    }

    #[cfg(test)]
    pub fn peeked(&self) -> Option<Vec<&Hit>> {
        let p = self.peek.as_ref()?;
        Some(p.found.iter().map(|f| &f.1).collect())
    }
}
