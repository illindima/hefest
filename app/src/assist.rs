//! What language servers offer while you type, and what they say about a name: the list at
//! the caret, the popup over a name, and the questions behind both.

use std::cell::Cell;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Anchor, AnyElement, Bounds, Context, Entity, HighlightStyle, Hsla, MouseButton, Pixels, Point,
    ScrollHandle, ScrollStrategy, SharedString, StyledText, UniformListScrollHandle, Window,
    anchored, combine_highlights, deferred, div, point, prelude::*, px, uniform_list,
};
use hefest_core::model::assist::{More, Part, Suggestion, SuggestionKind};
use hefest_editor::complete::{Accepted, Ask, finish};
use hefest_editor::editor::word_at;
use hefest_editor::{Hl, Typing};
use hefest_lsp::position::unit_col;
use hefest_lsp::{Answer, Pos, suggest};

use crate::editor_view::{EditorEvent, EditorView};
use crate::lsp::{Asked, Of};
use crate::theme::Theme;
use crate::ui::popup;
use crate::workspace::Workspace;

/// How long the pointer rests on a name before it is asked about, and how long it may be
/// away on its way to the popup.
const REST: Duration = Duration::from_millis(350);
const AWAY: Duration = Duration::from_millis(250);
/// How long a server has. Its first answer may take a while: it reads the project then.
const TIME: Duration = Duration::from_secs(10);

/// Rows of the list, and how wide it and what is said beside it may get.
const ROWS: usize = 9;
const LIST: Range<f32> = 230. ..540.;
const DOCS: f32 = 400.;
const INFO: f32 = 600.;
const INFO_HIGH: f32 = 340.;

/// What is said about a name, over the text.
pub struct Info {
    /// The name.
    pub chars: Range<usize>,
    /// What is wrong with it, among the file's problems.
    problem: Option<usize>,
    said: Vec<Part>,
    /// Asked for with a key: the pointer has no part in it.
    by_key: bool,
    scroll: ScrollHandle,
}

/// What an editor has of all this.
#[derive(Default)]
pub struct Assist {
    pub typing: Typing,
    pub info: Option<Info>,
    /// The last letter typed.
    pub letter: Option<char>,
    /// What the pointer is on, and whether it is on the popup.
    over: Option<Range<usize>>,
    inside: bool,
    scroll: UniformListScrollHandle,
}

impl Assist {
    pub fn close(&mut self) {
        self.typing.close();
        self.info = None;
    }

    /// The problems changed: the one shown may be another one now.
    pub fn problems_changed(&mut self) {
        if self.info.as_ref().is_some_and(|i| i.problem.is_some()) {
            self.info = None;
        }
    }
}

impl EditorView {
    // ---- suggestions -------------------------------------------------------------------

    /// Opens the list by hand.
    pub fn suggest(&mut self, cx: &mut Context<Self>) {
        let ask = self.assist.typing.open(&self.file.borrow(), &self.ed);
        if let Some(ask) = ask.filter(|_| self.types()) {
            cx.emit(EditorEvent::Ask(ask));
        }
        cx.notify();
    }

    /// The text or the cursor changed: the list narrows, closes, or servers are asked.
    pub fn follow_typing(&mut self, cx: &mut Context<Self>) {
        let typed = self.assist.letter.take();
        let ask = self
            .assist
            .typing
            .after(typed, &self.file.borrow(), &self.ed);
        if let Some(ask) = ask {
            cx.emit(EditorEvent::Ask(ask));
        }
        self.look(cx);
    }

    /// Shows the selected suggestion, and asks about it once.
    pub fn look(&mut self, cx: &mut Context<Self>) {
        if let Some(list) = &self.assist.typing.list {
            self.assist
                .scroll
                .scroll_to_item(list.selected(), ScrollStrategy::Nearest);
            if let Some(s) = list.current().filter(|s| !s.more.known) {
                cx.emit(EditorEvent::Tell(s.id));
            }
        }
        cx.notify();
    }

    fn offer(
        &mut self,
        number: u64,
        items: Vec<Suggestion>,
        incomplete: bool,
        cx: &mut Context<Self>,
    ) {
        let typing = &mut self.assist.typing;
        let ask = typing.offer(number, items, incomplete, &self.file.borrow(), &self.ed);
        if let Some(ask) = ask {
            cx.emit(EditorEvent::Ask(ask));
        }
        self.look(cx);
    }

    fn accept(&mut self, row: usize, cx: &mut Context<Self>) {
        let typing = &mut self.assist.typing;
        if let Some(list) = &mut typing.list {
            list.select(row);
        }
        let done = typing.accept(&mut self.file.borrow_mut(), &mut self.ed);
        self.accepted(done, cx);
    }

    /// `false` when nothing was put in.
    pub fn accepted(
        &mut self,
        done: hefest_editor::complete::Press,
        cx: &mut Context<Self>,
    ) -> bool {
        use hefest_editor::complete::Press;
        match done {
            Press::Pass => return false,
            Press::Took => self.look(cx),
            Press::Accepted(done) => {
                self.touched(cx);
                if !done.whole {
                    cx.emit(EditorEvent::Accepted(done));
                }
            }
        }
        true
    }

    pub fn finish(&mut self, done: &Accepted, more: &More, cx: &mut Context<Self>) {
        if finish(done, more, &mut self.file.borrow_mut(), &mut self.ed) {
            self.touched(cx);
        }
    }

    // ---- what a name is ----------------------------------------------------------------

    /// What a place in the text is about: a problem's range, or a word.
    fn thing_at(&self, at: usize) -> Option<(Range<usize>, Option<usize>)> {
        let rope = self.rope();
        let line = rope.char_to_line(at.min(rope.len_chars()));
        let here = (line, at - rope.line_to_char(line));
        let over = |d: &hefest_core::model::diagnostic::Diagnostic| {
            d.start <= here && (here < d.end || here == d.start)
        };
        let problem = self.problems.iter().position(over);
        let word = word_at(&rope, at).map(|(from, to)| from..to);
        let chars = word.or_else(|| problem.map(|_| at..at + 1))?;
        Some((chars, problem))
    }

    /// The pointer moved: rests on a name, or leaves one.
    pub fn point_at(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        let thing = at.and_then(|at| self.thing_at(at));
        let over = thing.as_ref().map(|t| t.0.clone());
        if self.assist.over == over {
            return;
        }
        self.assist.over = over.clone();
        let shown = self.assist.info.as_ref();
        if shown.is_some_and(|i| i.by_key) {
            return;
        }
        let shown = shown.map(|i| i.chars.clone());
        // What is wrong is known already, and shown at once if nothing else is.
        if let (None, Some((chars, problem @ Some(_)))) = (&shown, &thing) {
            self.assist.info = Some(Info::new(chars.clone(), *problem, false));
            cx.notify();
        }
        let wait = if shown.is_some() && shown != over {
            AWAY
        } else {
            REST
        };
        let timer = cx.background_executor().timer(wait);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                if this.assist.over == over && !this.assist.inside {
                    this.rested(thing, cx);
                }
            });
        })
        .detach();
    }

    /// The pointer stayed where it is.
    fn rested(&mut self, thing: Option<(Range<usize>, Option<usize>)>, cx: &mut Context<Self>) {
        let shown = self.assist.info.as_ref();
        if shown.is_some_and(|i| {
            i.by_key || !i.said.is_empty() && self.assist.over.as_ref() == Some(&i.chars)
        }) {
            return;
        }
        self.assist.info = None;
        if let Some((chars, problem)) = thing
            && self.assist.typing.list.is_none()
            && !self.ed.is_dragging()
            && chars.end <= self.rope().len_chars()
        {
            cx.emit(EditorEvent::Info(chars.start, false));
            if problem.is_some() {
                self.assist.info = Some(Info::new(chars, problem, false));
            }
        }
        cx.notify();
    }

    /// What the name at the cursor is.
    pub fn show_info(&mut self, cx: &mut Context<Self>) {
        self.assist.close();
        match self.thing_at(self.ed.primary().head) {
            Some((chars, problem)) => {
                cx.emit(EditorEvent::Info(chars.start, true));
                if problem.is_some() {
                    self.assist.info = Some(Info::new(chars, problem, true));
                }
            }
            None => cx.emit(EditorEvent::Message(
                "Put the cursor on a name to see what it is".into(),
            )),
        }
        cx.notify();
    }

    /// A server's answer about the name at char `at`. Whether it is still wanted.
    fn tell(&mut self, at: usize, by_key: bool, said: Vec<Part>, cx: &mut Context<Self>) {
        let wanted = by_key || self.assist.over.as_ref().is_some_and(|o| o.start == at);
        if said.is_empty() || !wanted || self.assist.typing.list.is_some() {
            return;
        }
        let same = |i: &&mut Info| i.chars.start == at;
        if let Some(info) = self.assist.info.as_mut().filter(same) {
            info.said.extend(said);
        } else if let Some((chars, problem)) = self.thing_at(at) {
            let mut info = Info::new(chars, problem, by_key);
            info.said = said;
            self.assist.info = Some(info);
        }
        cx.notify();
    }

    // ---- drawing -----------------------------------------------------------------------

    /// A popup at a char: below its line, or above where there is more room.
    fn at_char(
        &self,
        at: usize,
        left: f32,
        high: f32,
        window: &Window,
        what: AnyElement,
    ) -> Option<AnyElement> {
        let spot = self.box_of(at)?;
        let below = f32::from(spot.bottom()) + high + 8.
            <= f32::from(window.viewport_size().height)
            || spot.bottom() < window.viewport_size().height / 2.;
        let (y, anchor) = if below {
            (spot.bottom(), Anchor::TopLeft)
        } else {
            (spot.top(), Anchor::BottomLeft)
        };
        let place = anchored()
            .position(point(spot.left() - px(left), y))
            .anchor(anchor)
            .snap_to_window_with_margin(px(8.));
        Some(
            deferred(place.child(what))
                .with_priority(1)
                .into_any_element(),
        )
    }

    pub fn draw_assist(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.draw_list(window, cx)
            .or_else(|| self.draw_info(window, cx))
    }

    fn draw_list(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let list = self.assist.typing.list.as_ref()?;
        let count = list.shown().len();
        let longest = |f: fn(&Suggestion) -> &str, most: usize| {
            let all = list.shown().take(200).map(|s| f(s).chars().count());
            all.max().unwrap_or(0).min(most) as f32
        };
        let cell = t.size.code * 0.61;
        let wide = longest(|s| &s.label, 48) * cell + longest(|s| &s.detail, 26) * cell + 64.;
        let wide = wide.clamp(LIST.start, LIST.end).round();
        let row = t.size.control;
        let high = count.min(ROWS) as f32 * row + 8.;
        // The letters stand under the ones typed.
        let sign = 28.;
        let rows = uniform_list(
            "suggestions",
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let Some(list) = &this.assist.typing.list else {
                    return Vec::new();
                };
                let all: Vec<_> = list
                    .shown()
                    .enumerate()
                    .skip(range.start)
                    .take(range.len())
                    .map(|(i, s)| {
                        let on = i == list.selected();
                        let marks = marked(&s.label, &list.marks(&s.label), t);
                        let label = StyledText::new(s.label.clone()).with_highlights(marks);
                        div()
                            .id(i)
                            .flex()
                            .items_center()
                            .h(px(row))
                            .w_full()
                            .pr_2()
                            .rounded(px(5.))
                            .when(on, |d| d.bg(t.selection))
                            .when(!on, |d| d.hover(|d| d.bg(t.hover)))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(sign - 5.))
                                    .text_center()
                                    .text_color(kind_color(s.kind, t))
                                    .child(s.kind.letter()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(px(wide - 60.))
                                    .truncate()
                                    .when(s.deprecated, |d| d.line_through().text_color(t.dim))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .pl_3()
                                    .truncate()
                                    .text_right()
                                    .text_color(t.faint)
                                    .child(SharedString::from(s.detail.clone())),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.accept(i, cx);
                                }),
                            )
                    })
                    .collect();
                all
            }),
        )
        .track_scroll(&self.assist.scroll)
        .h(px(high - 8.))
        .w_full();
        let docs = list
            .current()
            .map(|s| &s.more.docs)
            .filter(|d| !d.is_empty());
        let docs = docs.map(|docs| {
            popup(t)
                .id("suggestion-docs")
                .w(px(DOCS))
                .max_h(px(INFO_HIGH))
                .overflow_y_scroll()
                .px_3()
                .py_2()
                .children(self.parts(docs, t))
        });
        let list = popup(t)
            .debug_selector(|| "suggestions".into())
            .flex_none()
            .w(px(wide))
            .p(px(3.))
            .font_family(t.size.mono)
            .text_size(px(t.size.code))
            .child(rows);
        let both = div()
            .flex()
            .items_start()
            .gap_1()
            .text_size(px(t.size.text))
            .cursor_default()
            .child(list)
            .children(docs);
        let from = self.assist.typing.list.as_ref()?.from();
        self.at_char(from, sign, high, window, both.into_any_element())
    }

    fn draw_info(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let info = self.assist.info.as_ref()?;
        let problem = info.problem.and_then(|i| self.problems.get(i)).map(|d| {
            let source = d.source.clone().map(|s| {
                let code = d.code.clone().unwrap_or_default();
                div().text_color(t.dim).child(format!("{s} {code}"))
            });
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .w(px(3.))
                        .rounded_full()
                        .bg(t.severity(d.severity)),
                )
                .child(
                    div()
                        .min_w_0()
                        .child(SharedString::from(d.message.trim().to_string()))
                        .children(source),
                )
        });
        if problem.is_none() && info.said.is_empty() {
            return None;
        }
        let what = popup(t)
            .id("info")
            .debug_selector(|| "info".into())
            .max_w(px(INFO))
            .max_h(px(INFO_HIGH))
            .overflow_y_scroll()
            .track_scroll(&info.scroll)
            .cursor_default()
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(t.size.text))
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.assist.inside = *on;
                if !on {
                    // Not on the name either: the next move of the pointer says so.
                    this.assist.over = None;
                    this.point_away(cx);
                }
            }))
            .children(problem)
            .children(self.parts(&info.said, t));
        self.at_char(
            info.chars.start,
            12.,
            INFO_HIGH / 2.,
            window,
            what.into_any_element(),
        )
    }

    /// The pointer left the popup: it goes, unless the pointer comes back to the name.
    fn point_away(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(AWAY);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                let a = &mut this.assist;
                let back = |i: &Info| a.over.as_ref() == Some(&i.chars) || i.by_key;
                if !a.inside && !a.info.as_ref().is_some_and(back) {
                    a.info = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn parts(&self, parts: &[Part], t: Theme) -> Vec<AnyElement> {
        let none = Path::new("");
        let path = self.path().map_or(none, |p| p.as_path());
        let draw = |(i, part): (usize, &Part)| match part {
            Part::Text(text) => div()
                .when(i > 0, |d| d.pt_1())
                .text_color(t.text.opacity(0.86))
                .child(SharedString::from(text.trim().to_string()))
                .into_any_element(),
            Part::Code { lang, text } => {
                let mut colors: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
                for s in hefest_editor::syntax::highlight_code(lang, path, text) {
                    let end = s.end.min(text.len());
                    let style = HighlightStyle::color(t.syntax(s.hl));
                    let one = std::iter::once((s.start.min(end)..end, style));
                    colors = combine_highlights(colors, one).collect();
                }
                div()
                    .when(i > 0, |d| d.pt_1())
                    .font_family(t.size.mono)
                    .text_size(px(t.size.code))
                    .child(StyledText::new(text.clone()).with_highlights(colors))
                    .into_any_element()
            }
        };
        parts.iter().enumerate().map(draw).collect()
    }
}

impl Info {
    fn new(chars: Range<usize>, problem: Option<usize>, by_key: bool) -> Self {
        Self {
            chars,
            problem,
            said: Vec::new(),
            by_key,
            scroll: ScrollHandle::new(),
        }
    }
}

/// The typed letters of a label stand out.
fn marked(label: &str, marks: &[u32], t: Theme) -> Vec<(Range<usize>, HighlightStyle)> {
    let style = HighlightStyle {
        color: Some(t.steel),
        font_weight: Some(gpui::FontWeight::BOLD),
        ..Default::default()
    };
    let chars = label.char_indices().enumerate();
    let typed = chars.filter(|(i, _)| u32::try_from(*i).is_ok_and(|i| marks.contains(&i)));
    typed
        .map(|(_, (at, c))| (at..at + c.len_utf8(), style))
        .collect()
}

fn kind_color(kind: SuggestionKind, t: Theme) -> Hsla {
    match kind {
        SuggestionKind::Function => t.syntax(Hl::Function),
        SuggestionKind::Variable => t.syntax(Hl::VariableBuiltin),
        SuggestionKind::Property => t.syntax(Hl::Property),
        SuggestionKind::Type => t.syntax(Hl::Type),
        SuggestionKind::Module => t.syntax(Hl::Module),
        SuggestionKind::Keyword => t.syntax(Hl::Keyword),
        SuggestionKind::Constant => t.syntax(Hl::Constant),
        SuggestionKind::Snippet | SuggestionKind::File | SuggestionKind::Other => t.dim,
    }
}

impl EditorView {
    /// Where a character is on screen, if its line is.
    pub fn box_of(&self, at: usize) -> Option<Bounds<Pixels>> {
        let at = at.min(self.rope().len_chars());
        let (x, y) = self.corner_of(at)?;
        let size = gpui::size(px(1.), px(self.theme.size.code_row));
        Some(Bounds::new(Point { x, y }, size))
    }
}

// ---- the questions ---------------------------------------------------------------------

impl Workspace {
    /// Where a server is asked about: a line of the text and a char column in it.
    fn spot(text: &str, (line, col): (usize, usize), client: &hefest_lsp::Client) -> Pos {
        Pos {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            character: unit_col(text, col, client.encoding()),
        }
    }

    /// Lets an editor know what its file's servers can do.
    pub fn tune_typing(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let Some(path) = editor.read(cx).path().cloned() else {
            return;
        };
        let able = self.lsp.of(&path).filter(|(_, c)| c.can_complete());
        let signs: String = able.map(|(_, c)| c.triggers()).collect();
        let auto = self.config.editor.suggest;
        editor.update(cx, |e, _| {
            let typing = &mut e.assist.typing;
            typing.auto = auto;
            if typing.signs != signs {
                typing.signs = signs;
            }
        });
    }

    pub fn ask_suggestions(
        &mut self,
        editor: &Entity<EditorView>,
        ask: Ask,
        cx: &mut Context<Self>,
    ) {
        self.sync_lsp(cx);
        let (path, line) = {
            let e = editor.read(cx);
            let line = e.doc().text().get_line(ask.at.0).map(|l| l.to_string());
            (e.path().cloned(), line)
        };
        let (Some(path), Some(line)) = (path, line) else {
            return;
        };
        let suits = |c: &hefest_lsp::Client| {
            c.can_complete() && ask.sign.is_none_or(|s| c.triggers().contains(s))
        };
        let able = self.lsp.of(&path).filter(|(_, c)| suits(c));
        let ids: Vec<String> = able.map(|(id, _)| id.clone()).collect();
        if ids.is_empty() {
            editor.update(cx, |e, cx| e.offer(ask.number, Vec::new(), false, cx));
            return;
        }
        for id in ids {
            let asked = Asked::Suggestions {
                editor: editor.clone(),
                server: id.clone(),
                ask,
                line: line.clone(),
            };
            let token = self.asking(asked, TIME, cx);
            if let Some((_, client)) = self.lsp.servers.get(&id) {
                client.complete(token, &path, Self::spot(&line, ask.at, client), ask.sign);
            }
        }
    }

    pub fn on_suggestions(
        &mut self,
        editor: &Entity<EditorView>,
        server: String,
        ask: Ask,
        line: &str,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        if !editor.read(cx).assist.typing.waits_for(ask.number) {
            return;
        }
        let (encoding, incomplete, raw) = match answer {
            Answer::Suggestions(encoding, incomplete, raw) => (encoding, incomplete, raw),
            _ => (Default::default(), false, Vec::new()),
        };
        let tells = self
            .lsp
            .servers
            .get(&server)
            .is_some_and(|s| s.1.can_tell());
        let of = Some((editor.entity_id(), ask.number));
        if self.lsp.offered.of != of {
            self.lsp.offered.of = of;
            self.lsp.offered.items.clear();
        }
        let first = self.lsp.offered.items.len();
        let text = editor.read(cx).doc().text().clone();
        let lines = |n: usize| text.get_line(n).map_or(String::new(), |l| l.to_string());
        let items = raw.iter().enumerate();
        let items = items
            .map(|(i, r)| r.suggestion(first + i, encoding, (line, ask.at.1), tells, &lines))
            .collect();
        let known = raw.into_iter().map(|r| (server.clone(), r.item));
        self.lsp.offered.items.extend(known);
        editor.update(cx, |e, cx| e.offer(ask.number, items, incomplete, cx));
    }

    /// Asks the server of suggestion `id` for all there is to say about it; `done` when it is
    /// in the text already.
    pub fn ask_more(
        &mut self,
        editor: &Entity<EditorView>,
        id: usize,
        done: Option<Accepted>,
        cx: &mut Context<Self>,
    ) {
        // One at a time: whoever holds an arrow key passes many.
        if done.is_none() && self.lsp.offered.telling {
            return;
        }
        let Some(of) = self.lsp.offered.of.filter(|o| o.0 == editor.entity_id()) else {
            return;
        };
        let Some((server, item)) = self.lsp.offered.items.get(id).cloned() else {
            return;
        };
        self.lsp.offered.telling |= done.is_none();
        let editor = editor.clone();
        let asked = Asked::More {
            editor,
            of,
            id,
            done,
        };
        let token = self.asking(asked, TIME, cx);
        if let Some((_, client)) = self.lsp.servers.get(&server) {
            client.tell(token, &item);
        }
    }

    pub fn on_more(
        &mut self,
        editor: &Entity<EditorView>,
        of: Of,
        id: usize,
        done: Option<Accepted>,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        let text = editor.read(cx).doc().text().clone();
        let lines = |n: usize| text.get_line(n).map_or(String::new(), |l| l.to_string());
        let more = match answer {
            Answer::More(encoding, item) => suggest::more_of(&item, encoding, "", &lines),
            // Not asked again.
            _ => More {
                known: true,
                ..More::default()
            },
        };
        if let Some(done) = done {
            editor.update(cx, |e, cx| e.finish(&done, &more, cx));
            return;
        }
        self.lsp.offered.telling = false;
        let same = self.lsp.offered.of == Some(of);
        editor.update(cx, |e, cx| {
            if let Some(list) = e.assist.typing.list.as_mut().filter(|_| same) {
                list.learn(id, more);
            }
            // The selection may be elsewhere by now.
            e.look(cx);
        });
    }

    /// Asks what the name at a char is.
    pub fn ask_info(
        &mut self,
        editor: &Entity<EditorView>,
        at: usize,
        by_key: bool,
        cx: &mut Context<Self>,
    ) {
        self.sync_lsp(cx);
        let (path, line, col, text) = {
            let e = editor.read(cx);
            let doc = e.doc();
            let line = doc.text().char_to_line(at.min(doc.text().len_chars()));
            let col = at - doc.text().line_to_char(line);
            let Some(path) = e.path().cloned() else {
                return;
            };
            (path, line, col, doc.text().line(line).to_string())
        };
        let able = self.lsp.of(&path).filter(|(_, c)| c.can_hover());
        let ids: Vec<String> = able.map(|(id, _)| id.clone()).collect();
        if ids.is_empty() && by_key {
            self.say(
                "No language server here says what a name is, or it is still starting".into(),
                cx,
            );
        }
        let left = Rc::new(Cell::new(ids.len()));
        for id in ids {
            let asked = Asked::Info {
                editor: editor.clone(),
                at,
                by_key,
                left: left.clone(),
            };
            let token = self.asking(asked, TIME, cx);
            if let Some((_, client)) = self.lsp.servers.get(&id) {
                client.hover(token, &path, Self::spot(&text, (line, col), client));
            }
        }
    }

    pub fn on_info(
        &mut self,
        editor: &Entity<EditorView>,
        at: usize,
        by_key: bool,
        left: &Cell<usize>,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        left.set(left.get().saturating_sub(1));
        let said = match answer {
            Answer::Hover(said) => said,
            _ => Vec::new(),
        };
        editor.update(cx, |e, cx| e.tell(at, by_key, said, cx));
        if by_key && left.get() == 0 && editor.read(cx).assist.info.is_none() {
            self.say("Nothing is known about this name".into(), cx);
        }
    }
}
