//! A text field: one line, or several that wrap. Typing goes through macOS, so dead keys,
//! input methods and the emoji picker work.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementInputHandler,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollHandle, SharedString, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, WrappedLine, canvas, div, fill, font, point,
    prelude::*, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::base::actions::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use crate::base::platform::MAC;
use crate::base::theme::Theme;

const MAX_ROWS: usize = 8;

pub enum InputEvent {
    Changed,
    Enter,
    Escape,
}

pub struct Input {
    text: String,
    placeholder: SharedString,
    many: bool,
    /// The selection; `head` is the end that moves.
    anchor: usize,
    head: usize,
    marked: Option<Range<usize>>,
    past: Vec<String>,
    future: Vec<String>,
    lines: Vec<(usize, WrappedLine)>,
    rows: usize,
    bounds: Bounds<Pixels>,
    scroll: Pixels,
    focus: FocusHandle,
    pub theme: Theme,
    /// Shows dots, and is not copied.
    pub secret: bool,
    /// Points larger than other text.
    pub larger: f32,
    /// Return ends it, as in a field of one line. With shift it begins a new line.
    pub sends: bool,
    /// As high as its text, in something that scrolls to where the caret is.
    within: Option<ScrollHandle>,
    /// Where the caret was when that was looked after.
    followed: Option<usize>,
}

impl EventEmitter<InputEvent> for Input {}

impl Focusable for Input {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Input {
    pub fn new(
        placeholder: impl Into<SharedString>,
        many: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            text: String::new(),
            placeholder: placeholder.into(),
            many,
            anchor: 0,
            head: 0,
            marked: None,
            past: Vec::new(),
            future: Vec::new(),
            lines: Vec::new(),
            rows: 1,
            bounds: Bounds::default(),
            scroll: px(0.),
            focus: cx.focus_handle(),
            theme,
            secret: false,
            larger: 0.,
            sends: false,
            within: None,
            followed: None,
        }
    }

    pub fn larger(mut self, by: f32) -> Self {
        self.larger = by;
        self
    }

    /// Grows with its text instead of cutting it off.
    pub fn within(mut self, scroll: ScrollHandle) -> Self {
        self.within = Some(scroll);
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces everything and selects it, ready to be typed over.
    pub fn set(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.text = text.into();
        self.anchor = 0;
        self.head = self.text.len();
        self.marked = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    /// Selects part of the text (a file's name without its ending).
    pub fn select(&mut self, range: Range<usize>) {
        self.anchor = range.start;
        self.head = range.end;
    }

    fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn before(&self, at: usize, word: bool) -> usize {
        let text = &self.text[..at];
        if word {
            let word = text.split_word_bound_indices().rev();
            word.map(|(i, w)| (i, w.trim().is_empty()))
                .find(|(_, blank)| !blank)
                .map_or(0, |(i, _)| i)
        } else {
            text.grapheme_indices(true).next_back().map_or(0, |g| g.0)
        }
    }

    fn after(&self, at: usize, word: bool) -> usize {
        let text = &self.text[at..];
        if word {
            text.split_word_bound_indices()
                .find(|(_, w)| !w.trim().is_empty())
                .map_or(self.text.len(), |(i, w)| at + i + w.len())
        } else {
            text.graphemes(true).next().map_or(at, |g| at + g.len())
        }
    }

    fn line_start(&self) -> usize {
        self.text[..self.head].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.head..]
            .find('\n')
            .map_or(self.text.len(), |i| self.head + i)
    }

    fn go(&mut self, to: usize, extend: bool, cx: &mut Context<Self>) {
        self.head = to;
        if !extend {
            self.anchor = to;
        }
        cx.notify();
    }

    fn replace(&mut self, range: Range<usize>, new: &str, cx: &mut Context<Self>) {
        // Typing one more letter belongs to the same undo step.
        let typing = new.chars().count() == 1 && !new.trim().is_empty() && range.is_empty();
        if !typing || self.past.is_empty() {
            self.past.push(self.text.clone());
        }
        self.future.clear();
        let clean: String = if self.many {
            new.replace("\r\n", "\n")
        } else {
            new.replace(['\r', '\n'], " ")
        };
        self.text.replace_range(range.clone(), &clean);
        self.head = range.start + clean.len();
        self.anchor = self.head;
        self.marked = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    pub fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let (from, to) = if back {
            (&mut self.past, &mut self.future)
        } else {
            (&mut self.future, &mut self.past)
        };
        if let Some(text) = from.pop() {
            to.push(std::mem::replace(&mut self.text, text));
            self.go(self.text.len(), false, cx);
            cx.emit(InputEvent::Changed);
        }
    }

    /// The place a line above or below the caret.
    fn vertical(&self, down: bool) -> Option<usize> {
        let at = self.place(self.head)?;
        let y = at.y
            + px(if down {
                1.5 * self.theme.size.line
            } else {
                -0.5 * self.theme.size.line
            });
        let rows = self.rows as f32 * self.theme.size.line;
        (y >= px(0.) && y < px(rows)).then(|| self.index_at(point(at.x, y)))
    }

    /// Where a character is, relative to the text's top left.
    fn place(&self, index: usize) -> Option<Point<Pixels>> {
        let mut y = px(0.);
        for (start, line) in &self.lines {
            if index <= start + line.len() {
                let p =
                    line.position_for_index(index.checked_sub(*start)?, px(self.theme.size.line))?;
                return Some(point(p.x, y + p.y));
            }
            y += line.size(px(self.theme.size.line)).height;
        }
        None
    }

    fn index_at(&self, p: Point<Pixels>) -> usize {
        let mut y = px(0.);
        for (start, line) in &self.lines {
            let high = line.size(px(self.theme.size.line)).height;
            if p.y < y + high {
                let at = point(p.x.max(px(0.)), (p.y - y).max(px(0.)));
                let i = match line.closest_index_for_position(at, px(self.theme.size.line)) {
                    Ok(i) | Err(i) => i,
                };
                // The lines may be the placeholder's, or a drawing behind the text.
                let i = start + i;
                return if self.text.is_char_boundary(i) {
                    i
                } else {
                    self.text.len()
                };
            }
            y += high;
        }
        self.text.len()
    }

    pub fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            return;
        }
        let m = e.keystroke.modifiers;
        let word = if MAC { m.alt } else { m.control };
        let at = self.range();
        match e.keystroke.key.as_str() {
            "left" if m.platform => self.go(self.line_start(), m.shift, cx),
            "right" if m.platform => self.go(self.line_end(), m.shift, cx),
            "home" => self.go(self.line_start(), m.shift, cx),
            "end" => self.go(self.line_end(), m.shift, cx),
            "left" if !m.shift && !at.is_empty() => self.go(at.start, false, cx),
            "right" if !m.shift && !at.is_empty() => self.go(at.end, false, cx),
            "left" => self.go(self.before(self.head, word), m.shift, cx),
            "right" => self.go(self.after(self.head, word), m.shift, cx),
            key @ ("up" | "down") => match self.vertical(key == "down").filter(|_| self.many) {
                Some(i) => self.go(i, m.shift, cx),
                // A list next to the field moves instead.
                None => return,
            },
            "backspace" => {
                let from = match () {
                    () if !at.is_empty() => at.start,
                    () if m.platform => self.line_start(),
                    () => self.before(self.head, word),
                };
                self.replace(from..at.end, "", cx);
            }
            "delete" => {
                let to = if at.is_empty() {
                    self.after(self.head, word)
                } else {
                    at.end
                };
                self.replace(at.start..to, "", cx);
            }
            "enter" if self.many && !m.secondary(cx) && (m.shift || !self.sends) => {
                self.replace(at, "\n", cx)
            }
            "enter" => cx.emit(InputEvent::Enter),
            "escape" => cx.emit(InputEvent::Escape),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        let at = self.range();
        if !at.is_empty() && !self.secret {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[at.clone()].to_string()));
            if cut {
                self.replace(at, "", cx);
            }
        }
    }

    fn at_mouse(&self, p: Point<Pixels>) -> usize {
        self.index_at(point(
            p.x - self.bounds.left() + self.scroll,
            p.y - self.bounds.top(),
        ))
    }

    pub fn on_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let at = self.at_mouse(e.position);
        match e.click_count {
            1 => self.go(at, e.modifiers.shift, cx),
            2 => {
                self.anchor = self.before(self.after(at, false), true);
                self.head = self.after(self.anchor, true);
            }
            _ => {
                self.anchor = 0;
                self.head = self.text.len();
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.bounds = bounds;
        let t = self.theme;
        let empty = self.text.is_empty();
        let shown: SharedString = if empty {
            self.placeholder.clone()
        } else if self.secret {
            // One for each byte, so that places in the text stay the same.
            "*".repeat(self.text.len()).into()
        } else {
            self.text.clone().into()
        };
        let run = |len| TextRun {
            len,
            font: font(".SystemUIFont"),
            color: if empty { t.faint } else { t.text },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match &self.marked {
            Some(m) if !empty => vec![
                run(m.start),
                TextRun {
                    underline: Some(UnderlineStyle {
                        color: Some(t.steel),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run(m.len())
                },
                run(shown.len() - m.end),
            ],
            _ => vec![run(shown.len())],
        };
        let wrap = self.many.then_some(bounds.size.width);
        let lines = window
            .text_system()
            .shape_text(
                shown,
                px(self.theme.size.text + self.larger),
                &runs,
                wrap,
                None,
            )
            .unwrap_or_default();
        let mut start = 0;
        self.lines = lines
            .into_iter()
            .map(|l| {
                let at = start;
                start += l.len() + 1;
                (at, l)
            })
            .collect();
        let rows = self
            .lines
            .iter()
            .map(|(_, l)| {
                (f32::from(l.size(px(self.theme.size.line)).height) / self.theme.size.line).round()
                    as usize
            })
            .sum::<usize>()
            .max(1);
        if rows != self.rows {
            self.rows = rows;
            cx.notify();
        }
        self.follow_caret(cx);
        // Keep the caret in view.
        let x = self.place(self.head).map_or(px(0.), |p| p.x);
        let width = bounds.size.width;
        if self.many || empty {
            self.scroll = px(0.);
        } else if x < self.scroll {
            self.scroll = x;
        } else if x > self.scroll + width - px(2.) {
            self.scroll = x - width + px(2.);
        }
    }

    /// Scrolls what is around the field, if the caret moved out of sight.
    fn follow_caret(&mut self, cx: &mut Context<Self>) {
        let Some(scroll) = &self.within else { return };
        if self.followed == Some(self.head) {
            return;
        }
        let Some(at) = self.place(self.head) else {
            return;
        };
        let line = px(self.theme.size.line);
        let (top, room) = (self.bounds.top() + at.y, scroll.bounds());
        let by = if top - line < room.top() {
            room.top() - top + line
        } else if top + line * 2. > room.bottom() {
            room.bottom() - top - line * 2.
        } else {
            px(0.)
        };
        self.followed = Some(self.head);
        if by != px(0.) {
            let mut to = scroll.offset();
            to.y = (to.y + by).min(px(0.));
            scroll.set_offset(to);
            cx.notify();
        }
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let t = self.theme;
        let origin = point(bounds.left() - self.scroll, bounds.top());
        let focused = self.focus.is_focused(window);
        // A caret at the very start would be cut in half.
        let mask =
            Bounds::from_corners(bounds.origin - point(px(2.), px(0.)), bounds.bottom_right());
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            let at = self.range();
            if focused && !at.is_empty() {
                let mut y = origin.y;
                for (start, line) in &self.lines {
                    let high = line.size(px(self.theme.size.line)).height;
                    let (a, b) = (at.start.max(*start), at.end.min(start + line.len()));
                    if a <= b && at.end > *start && at.start <= start + line.len() {
                        let from = line.position_for_index(a - start, px(self.theme.size.line));
                        let to = line.position_for_index(b - start, px(self.theme.size.line));
                        if let (Some(from), Some(to)) = (from, to) {
                            let rows =
                                ((to.y - from.y) / px(self.theme.size.line)).round() as usize;
                            for r in 0..=rows {
                                let x0 = if r == 0 { from.x } else { px(0.) };
                                let x1 = if r == rows { to.x } else { bounds.size.width };
                                let top = y + from.y + px(r as f32 * self.theme.size.line);
                                window.paint_quad(fill(
                                    Bounds::from_corners(
                                        point(origin.x + x0, top),
                                        point(
                                            origin.x + x1.max(x0 + px(3.)),
                                            top + px(self.theme.size.line),
                                        ),
                                    ),
                                    t.selection,
                                ));
                            }
                        }
                    }
                    y += high;
                }
            }
            let mut y = origin.y;
            for (_, line) in &self.lines {
                // The caret stands before the placeholder, not in it.
                let after = if self.text.is_empty() { px(2.) } else { px(0.) };
                let at = point(origin.x + after, y);
                let _ = line.paint(
                    at,
                    px(self.theme.size.line),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                y += line.size(px(self.theme.size.line)).height;
            }
            if focused {
                let p = if self.text.is_empty() {
                    Some(point(px(0.), px(0.)))
                } else {
                    self.place(self.head)
                };
                if let Some(p) = p {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(
                                (origin.x + p.x).round() - px(if p.x > px(0.) { 1. } else { 2. }),
                                origin.y + p.y + px(1.),
                            ),
                            size(px(2.), px(self.theme.size.line - 2.)),
                        ),
                        t.ember,
                    ));
                }
            }
        });
    }

    fn bytes_of(&self, r: &Range<usize>) -> Range<usize> {
        utf8(&self.text, r.start)..utf8(&self.text, r.end)
    }

    fn to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let n = |i: usize| self.text[..i].encode_utf16().count();
        n(r.start)..n(r.end)
    }
}

/// The byte offset of a UTF-16 offset.
pub fn utf8(text: &str, utf16: usize) -> usize {
    let mut seen = 0;
    text.char_indices()
        .find(|(_, c)| {
            let here = seen >= utf16;
            seen += c.len_utf16();
            here
        })
        .map_or(text.len(), |(i, _)| i)
}

impl EntityInputHandler for Input {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.bytes_of(&range);
        *actual = Some(self.to_utf16(&r));
        Some(self.text[r].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.to_utf16(&self.range()),
            reversed: self.head < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|r| self.bytes_of(&r))
            .or(self.marked.clone())
            .unwrap_or(self.range());
        self.replace(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|r| self.bytes_of(&r))
            .or(self.marked.clone())
            .unwrap_or(self.range());
        self.text.replace_range(range.clone(), text);
        self.marked = (!text.is_empty()).then(|| range.start..range.start + text.len());
        let caret = selected.map_or(text.len(), |s| utf8(text, s.end));
        self.head = range.start + caret;
        self.anchor = self.head;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let p = self.place(self.bytes_of(&range).start)?;
        Some(Bounds::new(
            bounds.origin + point(p.x - self.scroll, p.y),
            size(px(1.), px(self.theme.size.line)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let i = self.at_mouse(p);
        Some(self.text[..i].encode_utf16().count())
    }
}

impl Render for Input {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, that) = (cx.entity(), cx.entity());
        let rows = if self.many {
            let most = if self.within.is_some() {
                self.rows.max(2)
            } else {
                MAX_ROWS
            };
            self.rows.clamp(2, most)
        } else {
            1
        };
        div()
            .key_context("Input")
            .track_focus(&self.focus)
            .flex_1()
            .min_w_0()
            .h(px(rows as f32 * self.theme.size.line))
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|i, _: &Copy, _, cx| i.copy(false, cx)))
            .on_action(cx.listener(|i, _: &Cut, _, cx| i.copy(true, cx)))
            .on_action(cx.listener(|i, _: &Paste, _, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    i.replace(i.range(), &text, cx);
                }
            }))
            .on_action(cx.listener(|i, _: &SelectAll, _, cx| {
                i.select(0..i.text.len());
                cx.notify();
            }))
            .on_action(cx.listener(|i, _: &Undo, _, cx| i.step(true, cx)))
            .on_action(cx.listener(|i, _: &Redo, _, cx| i.step(false, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_move(cx.listener(|i, e: &MouseMoveEvent, _, cx| {
                if e.dragging() && i.bounds.size.width > px(0.) {
                    i.go(i.at_mouse(e.position), true, cx);
                }
            }))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        this.update(cx, |i, cx| i.layout(bounds, window, cx));
                    },
                    move |bounds, (), window, cx| {
                        let focus = that.read(cx).focus.clone();
                        let handler = ElementInputHandler::new(bounds, that.clone());
                        window.handle_input(&focus, handler, cx);
                        // Painting needs `cx` too, so the view is taken out for it.
                        that.update(cx, |i, cx| i.paint(bounds, window, cx));
                    },
                )
                .size_full(),
            )
    }
}

/// The box around a field.
pub fn field(input: &gpui::Entity<Input>, window: &Window, t: Theme, cx: &App) -> gpui::Div {
    let on = input.focus_handle(cx).is_focused(window);
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .min_h(px(t.size.control))
        .px_2()
        .py(px(4.))
        .rounded_md()
        .bg(t.field)
        .border_1()
        .border_color(if on { t.steel } else { t.line })
        .child(input.clone())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn edits_by_letter_word_and_line(cx: &mut TestAppContext) {
        cx.update(crate::base::actions::bind);
        let (input, cx) = cx.add_window_view(|window, cx| {
            let i = Input::new("", false, Theme::dark(), cx);
            window.focus(&i.focus, cx);
            i
        });
        let text = |cx: &mut gpui::VisualTestContext| input.read_with(cx, |i, _| i.text.clone());
        cx.simulate_input("fix the їжак");
        assert_eq!(text(cx), "fix the їжак");
        cx.simulate_keystrokes("backspace alt-backspace");
        assert_eq!(text(cx), "fix the ");
        cx.simulate_keystrokes("alt-left shift-right");
        cx.simulate_input("a");
        assert_eq!(text(cx), "fix ahe ");
        cx.simulate_keystrokes("cmd-backspace");
        assert_eq!(text(cx), "he ");
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(text(cx), "fix ahe ");
        cx.simulate_keystrokes("cmd-a delete");
        assert_eq!(text(cx), "");
        // A token stays in its field.
        cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
        input.update(cx, |i, _| i.secret = true);
        cx.simulate_input("token-1");
        cx.simulate_keystrokes("cmd-a cmd-c cmd-x");
        assert_eq!(text(cx), "token-1");
        let kept = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(kept.as_deref(), Some("before"));
    }

    #[gpui::test]
    fn a_click_on_the_placeholder_stays_in_the_empty_text(cx: &mut TestAppContext) {
        let (input, cx) =
            cx.add_window_view(|_, cx| Input::new("What did you change?", true, Theme::dark(), cx));
        cx.simulate_click(point(px(60.), px(8.)), gpui::Modifiers::default());
        cx.simulate_input("ok");
        input.read_with(cx, |i, _| assert_eq!(i.text, "ok"));
    }

    #[test]
    fn utf16_offsets() {
        assert_eq!(utf8("a😀b", 3), 5);
        assert_eq!(utf8("a😀b", 9), 6);
    }
}
