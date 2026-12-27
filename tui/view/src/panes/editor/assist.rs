//! What language servers offer at the cursor and say about a name: the list and the box over
//! the text, and what the editor asks for them.

use std::ops::Range;
use std::path::Path;

use hefest_core::model::assist::{More, Part, SuggestionKind};
use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind};
use hefest_editor::complete::{Accepted, Press, finish};
use hefest_editor::editor::word_at;
use hefest_editor::graphemes::visual_col;
use hefest_editor::syntax::highlight_code;
use hefest_editor::{Document, Hl, Typing};
use hefest_tui_state::{Action, StatusLevel};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{EditorPane, severity_color};
use crate::pane::{PaneOutcome, RenderCtx, Wish};
use crate::theme::Theme;

/// Rows of the list; how wide the boxes get, and how high what is said about a name.
const ROWS: u16 = 8;
const LIST_W: u16 = 60;
const DOCS_W: u16 = 56;
const INFO_W: u16 = 78;
const INFO_H: u16 = 14;

/// A character and how it looks.
type Cell = (char, Style);

/// What is said about a name.
#[derive(Debug)]
struct Info {
    chars: Range<usize>,
    /// What is wrong with it, among the file's problems.
    problem: Option<usize>,
    said: Vec<Part>,
    /// Asked for with a key: the pointer has no part in it.
    by_key: bool,
    scroll: u16,
}

#[derive(Debug, Default)]
pub(super) struct Assist {
    pub typing: Typing,
    info: Option<Info>,
    /// What the pointer rests on.
    over: Option<Range<usize>>,
    pub wishes: Vec<Wish>,
    /// Where the rows of the list and the info box were drawn, and what was shown first and
    /// how far the box can scroll.
    list_area: Rect,
    first: usize,
    info_area: Rect,
    most: u16,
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

impl EditorPane {
    /// Whether keys type text (always, but in vim).
    fn types(&self) -> bool {
        let insert = hefest_editor::vim::Mode::Insert;
        self.ed.vim.as_ref().is_none_or(|v| v.mode == insert)
    }

    /// A key, before the editor gets it.
    pub(super) fn assist_key(&mut self, key: Key, doc: &mut Document) -> bool {
        if let Some(info) = &mut self.assist.info {
            // A long text can be read on; any other key puts it away.
            let page = self.assist.info_area.height.saturating_sub(1).max(1);
            let to = match key.code {
                KeyCode::PageDown => (info.scroll + page).min(self.assist.most),
                KeyCode::PageUp => info.scroll.saturating_sub(page),
                _ => info.scroll,
            };
            if to != info.scroll {
                info.scroll = to;
                return true;
            }
            self.assist.info = None;
            if key.code == KeyCode::Esc && self.ed.vim.is_none() {
                return true;
            }
        }
        let done = self.assist.typing.press(key, doc, &mut self.ed);
        self.accepted(done)
    }

    fn accepted(&mut self, done: Press) -> bool {
        match done {
            Press::Pass => return false,
            Press::Took => self.look(),
            Press::Accepted(done) => {
                self.reveal = true;
                if !done.whole {
                    self.assist.wishes.push(Wish::Accepted(done));
                }
            }
        }
        true
    }

    /// The editor had its key; `was` is the text's version before it.
    pub(super) fn assist_after(&mut self, key: Key, typed: bool, was: u64, doc: &Document) {
        let letter = match key.code {
            KeyCode::Char(c) if typed && doc.version() != was => Some(c),
            _ => None,
        };
        let ask = self.assist.typing.after(letter, doc, &self.ed);
        self.assist.wishes.extend(ask.map(Wish::Suggest));
        self.look();
    }

    pub(super) fn assist_types(&self) -> bool {
        self.types()
    }

    /// Asks about the selected suggestion, once.
    pub(super) fn look(&mut self) {
        let list = self.assist.typing.list.as_ref();
        if let Some(s) = list.and_then(|l| l.current()).filter(|s| !s.more.known) {
            self.assist.wishes.push(Wish::Tell(s.id));
        }
    }

    pub(super) fn suggest(&mut self, doc: &Document) {
        self.assist.info = None;
        let ask = self.assist.typing.open(doc, &self.ed);
        let ask = ask.filter(|_| self.types());
        self.assist.wishes.extend(ask.map(Wish::Suggest));
    }

    pub(super) fn offered(
        &mut self,
        number: u64,
        items: Vec<hefest_core::model::assist::Suggestion>,
        incomplete: bool,
        doc: &Document,
    ) {
        let typing = &mut self.assist.typing;
        let ask = typing.offer(number, items, incomplete, doc, &self.ed);
        self.assist.wishes.extend(ask.map(Wish::Suggest));
        if self.assist.typing.list.is_some() {
            self.assist.info = None;
        }
        self.look();
    }

    pub(super) fn learned(&mut self, id: usize, more: More) {
        if let Some(list) = &mut self.assist.typing.list {
            list.learn(id, more);
        }
        // The selection may be elsewhere by now.
        self.look();
    }

    pub(super) fn finished(&mut self, done: &Accepted, more: &More, doc: &mut Document) {
        self.reveal |= finish(done, more, doc, &mut self.ed);
    }

    // ---- what a name is ----------------------------------------------------------------

    /// What a place is about: a word, and what is wrong there.
    fn thing_at(&self, at: usize, doc: &Document) -> Option<(Range<usize>, Option<usize>)> {
        let rope = doc.text();
        let at = at.min(rope.len_chars());
        let line = rope.char_to_line(at);
        let here = (line, at - rope.line_to_char(line));
        let problem = self
            .diags
            .iter()
            .position(|d| d.start <= here && (here < d.end || here == d.start));
        let word = word_at(rope, at).map(|(from, to)| from..to);
        let chars = word.or_else(|| problem.map(|_| at..at + 1))?;
        Some((chars, problem))
    }

    fn show(&mut self, chars: Range<usize>, problem: Option<usize>, by_key: bool, said: Vec<Part>) {
        self.assist.info = Some(Info {
            chars,
            problem,
            said,
            by_key,
            scroll: 0,
        });
    }

    /// What the name at the cursor is.
    pub(super) fn ask_info(&mut self, doc: &Document) -> PaneOutcome {
        self.assist.close();
        let Some((chars, problem)) = self.thing_at(self.ed.primary().head, doc) else {
            return PaneOutcome::Action(Action::SetStatus {
                text: "Put the cursor on a name to see what it is".into(),
                level: StatusLevel::Info,
            });
        };
        let (at, by_key) = (chars.start, true);
        self.assist.wishes.push(Wish::Info { at, by_key });
        if problem.is_some() {
            self.show(chars, problem, true, Vec::new());
        }
        PaneOutcome::Consumed
    }

    /// A server's answer about the name at char `at`.
    pub(super) fn told(&mut self, at: usize, by_key: bool, said: Vec<Part>, doc: &Document) {
        let wanted = by_key || self.assist.over.as_ref().is_some_and(|o| o.start == at);
        if said.is_empty() || !wanted || self.assist.typing.list.is_some() {
            return;
        }
        let same = |i: &&mut Info| i.chars.start == at;
        if let Some(info) = self.assist.info.as_mut().filter(same) {
            info.said.extend(said);
        } else if let Some((chars, problem)) = self.thing_at(at, doc) {
            self.show(chars, problem, by_key, said);
        }
    }

    pub(super) fn has_info(&self) -> bool {
        self.assist.info.is_some()
    }

    /// The pointer is at a cell: just now, or resting there. Whether the screen changes.
    pub(super) fn point(&mut self, x: u16, y: u16, rests: bool, doc: &Document) -> bool {
        let a = &self.assist;
        let boxed = a.info.is_some() && a.info_area.contains((x, y).into());
        if boxed || a.info.as_ref().is_some_and(|i| i.by_key) {
            return false;
        }
        let t = self.text_area;
        let at = t.contains((x, y).into()).then(|| {
            let (at, rope) = (self.pos_at(doc, x, y), doc.text());
            let line = rope.line(rope.char_to_line(at));
            let end = hefest_editor::graphemes::line_len_without_break(line);
            let end = visual_col(line, end, doc.tab_width.max(1));
            // Not in the empty space after a line, or below the last one.
            let row = usize::from(y - t.y) + self.ed.scroll_line;
            let text = row < rope.len_lines();
            (text && self.ed.scroll_col + usize::from(x - t.x) < end).then_some(at)
        });
        let thing = at.flatten().and_then(|at| self.thing_at(at, doc));
        let over = thing.as_ref().map(|t| t.0.clone());
        if !rests {
            let left = self.assist.info.as_ref().map(|i| &i.chars) != over.as_ref();
            self.assist.over = over;
            return left && self.assist.info.take().is_some();
        }
        self.assist.over = over;
        if self.assist.info.is_some() || self.assist.typing.list.is_some() {
            return false;
        }
        let Some((chars, problem)) = thing else {
            return false;
        };
        let (at, by_key) = (chars.start, false);
        self.assist.wishes.push(Wish::Info { at, by_key });
        if problem.is_some() {
            self.show(chars, problem, false, Vec::new());
        }
        problem.is_some()
    }

    /// The mouse on the list or the box; `None` when it is not there.
    pub(super) fn assist_mouse(&mut self, mouse: Mouse, doc: &mut Document) -> Option<PaneOutcome> {
        let at = (mouse.x, mouse.y).into();
        let by = match mouse.kind {
            MouseKind::ScrollUp => -1,
            MouseKind::ScrollDown => 1,
            _ => 0,
        };
        let a = &mut self.assist;
        if let Some(info) = a.info.as_mut().filter(|_| a.info_area.contains(at)) {
            info.scroll = info.scroll.saturating_add_signed(by).min(a.most);
            return Some(PaneOutcome::Consumed);
        }
        if let Some(list) = a.typing.list.as_mut().filter(|_| a.list_area.contains(at)) {
            let count = list.shown().len();
            if by != 0 {
                let to = list.selected().saturating_add_signed(isize::from(by));
                list.select(to.min(count.saturating_sub(1)));
                self.look();
            } else if mouse.kind == MouseKind::Down(MouseButton::Left) {
                list.select(a.first + usize::from(mouse.y - a.list_area.y));
                let done = a.typing.accept(doc, &mut self.ed);
                self.accepted(done);
            }
            return Some(PaneOutcome::Consumed);
        }
        // Elsewhere: they go, and the click or the wheel does its job.
        if by != 0 || matches!(mouse.kind, MouseKind::Down(_)) {
            a.close();
        }
        None
    }

    // ---- drawing -----------------------------------------------------------------------

    pub(super) fn draw_assist(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        ctx: &RenderCtx<'_>,
        doc: &Document,
    ) {
        if !ctx.focused {
            self.assist.typing.close();
            if self.assist.info.as_ref().is_some_and(|i| i.by_key) {
                self.assist.info = None;
            }
        }
        self.assist.list_area = Rect::default();
        self.assist.info_area = Rect::default();
        if self.assist.typing.list.is_some() {
            self.draw_list(area, buf, ctx, doc);
        } else if self.assist.info.is_some() {
            self.draw_info(area, buf, ctx, doc);
        }
    }

    /// The cell of a character, if it is on screen.
    fn cell_of(&self, at: usize, doc: &Document) -> Option<(u16, u16)> {
        let rope = doc.text();
        let at = at.min(rope.len_chars());
        let line = rope.char_to_line(at);
        let col = visual_col(
            rope.line(line),
            at - rope.line_to_char(line),
            doc.tab_width.max(1),
        );
        let row = u16::try_from(line.checked_sub(self.ed.scroll_line)?).ok()?;
        let col = u16::try_from(col.saturating_sub(self.ed.scroll_col)).ok()?;
        let t = self.text_area;
        (row < t.height).then(|| (t.x + col.min(t.width), t.y + row))
    }

    fn draw_list(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>, doc: &Document) {
        let t = ctx.theme;
        let Some(list) = &self.assist.typing.list else {
            return;
        };
        let Some((x, y)) = self.cell_of(list.from(), doc) else {
            return;
        };
        let count = list.shown().len();
        let widest = |f: fn(&hefest_core::model::assist::Suggestion) -> &str, most: usize| {
            let all = list.shown().take(200).map(|s| f(s).width());
            all.max().unwrap_or(0).min(most) as u16
        };
        let (label, detail) = (widest(|s| &s.label, 40), widest(|s| &s.detail, 24));
        // A letter for its kind, the label, its type.
        let wide = 3 + label + if detail > 0 { detail + 2 } else { 0 } + 1;
        let wide = wide.clamp(16, LIST_W);
        let high = ROWS.min(u16::try_from(count).unwrap_or(ROWS));
        // The labels stand under the letters typed.
        let Some(place) = beside(area, (x.saturating_sub(4), y), (wide + 2, high + 2)) else {
            return;
        };
        let inner = frame(place, buf, ctx);
        let rows = usize::from(inner.height);
        let first = list.selected().saturating_sub(rows.saturating_sub(1));
        for (row, (i, s)) in (inner.y..).zip(list.shown().enumerate().skip(first).take(rows)) {
            let mut base = Style::new().bg(t.popup_bg).fg(t.fg);
            if i == list.selected() {
                base = base.bg(t.selection_bg).add_modifier(Modifier::BOLD);
            }
            let line = Rect::new(inner.x, row, inner.width, 1);
            buf.set_style(line, base);
            let marks = list.marks(&s.label);
            let mut spans = vec![Span::styled(
                format!(" {} ", s.kind.letter()),
                base.patch(kind_style(s.kind, t)),
            )];
            for (n, c) in s.label.chars().enumerate() {
                let mut style = base;
                if s.deprecated {
                    style = style.fg(t.dim).add_modifier(Modifier::CROSSED_OUT);
                }
                if u32::try_from(n).is_ok_and(|n| marks.contains(&n)) {
                    style = style.fg(t.matched).add_modifier(Modifier::UNDERLINED);
                }
                spans.push(Span::styled(c.to_string(), style));
            }
            let used = 3 + s.label.width();
            let room = usize::from(inner.width).saturating_sub(used + 3);
            Line::from(spans).render(line, buf);
            if room > 3 && !s.detail.is_empty() {
                let detail = crate::view::fit(&s.detail, room, ctx.glyphs.ellipsis);
                Line::styled(format!("{detail} "), base.fg(t.dim))
                    .right_aligned()
                    .render(line, buf);
            }
        }
        self.assist.list_area = inner;
        self.assist.first = first;

        // What is known about the selected one: beside the list, where there is more room.
        let Some(docs) = list
            .current()
            .map(|s| &s.more.docs)
            .filter(|d| !d.is_empty())
        else {
            return;
        };
        let right = area.right().saturating_sub(place.right());
        let left = place.x - area.x;
        let wide = right.max(left).min(DOCS_W);
        if wide < 24 {
            return;
        }
        let cells = parts(docs, usize::from(wide) - 4, t);
        let x = if right >= left {
            place.right()
        } else {
            place.x - wide
        };
        // Level with the list, and on the same side of the line.
        let tall = cells.len() as u16 + 2;
        let (y, tall) = if place.y > y {
            (place.y, tall.min(area.bottom() - place.y))
        } else {
            let tall = tall.min(place.bottom() - area.y);
            (place.bottom() - tall, tall)
        };
        let docs = frame(Rect::new(x, y, wide, tall), buf, ctx);
        draw_cells(&cells, 0, docs, buf);
    }

    fn draw_info(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>, doc: &Document) {
        let t = ctx.theme;
        let Some(info) = &self.assist.info else {
            return;
        };
        let wide = area.width.min(INFO_W);
        if wide < 20 {
            return;
        }
        let room = usize::from(wide) - 4;
        let mut cells = Vec::new();
        if let Some(d) = info.problem.and_then(|i| self.diags.get(i)) {
            let color = Style::new().fg(severity_color(t, d.severity));
            let text = d.full();
            cells = wrapped(text.lines(), color, room);
        }
        let said = parts(&info.said, room, t);
        if !cells.is_empty() && !said.is_empty() {
            cells.push(Vec::new());
        }
        cells.extend(said);
        let Some(at) = self
            .cell_of(info.chars.start, doc)
            .filter(|_| !cells.is_empty())
        else {
            return;
        };
        let used = cells.iter().map(|l| width(l)).max().unwrap_or(0) as u16;
        let high = (cells.len() as u16).min(INFO_H);
        let Some(place) = beside(area, (at.0.saturating_sub(1), at.1), (used + 4, high + 2)) else {
            return;
        };
        let inner = frame(place, buf, ctx);
        let most = (cells.len() as u16).saturating_sub(inner.height);
        let scroll = info.scroll.min(most);
        draw_cells(&cells, usize::from(scroll), inner, buf);
        if most > 0 {
            let share = format!(" {}% ", u32::from(scroll) * 100 / u32::from(most));
            let line = Rect::new(place.x, place.bottom() - 1, place.width - 1, 1);
            Line::styled(share, t.dimmed().bg(t.popup_bg))
                .right_aligned()
                .render(line, buf);
        }
        self.assist.info_area = place;
        self.assist.most = most;
    }
}

/// Where a box of this size goes: below the line of `at`, or above it where there is more
/// room, and inside `area`.
fn beside(area: Rect, at: (u16, u16), size: (u16, u16)) -> Option<Rect> {
    let below = area.bottom().saturating_sub(at.1 + 1);
    let above = at.1.saturating_sub(area.y);
    let wide = size.0.min(area.width);
    let (y, high) = if below >= size.1 || below >= above {
        (at.1 + 1, size.1.min(below))
    } else {
        let high = size.1.min(above);
        (at.1 - high, high)
    };
    let x = at.0.min(area.right() - wide).max(area.x);
    (high > 2).then(|| Rect::new(x, y, wide, high))
}

fn frame(area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) -> Rect {
    let t = ctx.theme;
    Clear.render(area, buf);
    let block = Block::bordered()
        .border_set(ctx.glyphs.border)
        .border_style(Style::new().fg(t.border).bg(t.popup_bg))
        .style(Style::new().bg(t.popup_bg).fg(t.fg));
    let inner = block.inner(area);
    block.render(area, buf);
    inner
}

fn draw_cells(lines: &[Vec<Cell>], skip: usize, area: Rect, buf: &mut Buffer) {
    for (y, line) in (area.y..area.bottom()).zip(lines.iter().skip(skip)) {
        let spans = line.iter().map(|(c, s)| Span::styled(c.to_string(), *s));
        let row = Rect::new(area.x + 1, y, area.width.saturating_sub(2), 1);
        Line::from_iter(spans).render(row, buf);
    }
}

fn width(line: &[Cell]) -> usize {
    line.iter().map(|(c, _)| c.width().unwrap_or(0)).sum()
}

/// Lines broken at spaces so that they fit.
fn wrapped<'a>(lines: impl Iterator<Item = &'a str>, style: Style, room: usize) -> Vec<Vec<Cell>> {
    lines
        .flat_map(|l| {
            // Control characters must never reach the terminal.
            let plain = l.chars().map(|c| if c.is_control() { ' ' } else { c });
            wrap(plain.map(|c| (c, style)).collect(), room)
        })
        .collect()
}

fn wrap(mut line: Vec<Cell>, room: usize) -> Vec<Vec<Cell>> {
    let mut out = Vec::new();
    loop {
        let mut used = 0;
        let over = line.iter().position(|(c, _)| {
            used += c.width().unwrap_or(0);
            used > room
        });
        let Some(over) = over.filter(|o| *o > 0) else {
            out.push(line);
            return out;
        };
        let space = line[..=over].iter().rposition(|(c, _)| *c == ' ');
        let space = space.filter(|s| line[..*s].iter().any(|(c, _)| *c != ' '));
        let rest = line.split_off(space.map_or(over, |s| s + 1));
        out.push(std::mem::replace(&mut line, rest));
    }
}

/// Documentation as lines: code in its colors, a gap between pieces.
fn parts(parts: &[Part], room: usize, t: &Theme) -> Vec<Vec<Cell>> {
    let plain = Style::new().fg(t.fg);
    let mut out: Vec<Vec<Cell>> = Vec::new();
    let mut code = false;
    for part in parts {
        match part {
            Part::Text(text) => {
                if code {
                    out.push(Vec::new());
                }
                out.extend(wrapped(text.trim().lines(), plain, room));
                code = false;
            }
            Part::Code { lang, text } => {
                if !out.is_empty() {
                    out.push(Vec::new());
                }
                let spans = highlight_code(lang, Path::new(""), text);
                let mut line = Vec::new();
                for (byte, c) in text.char_indices() {
                    if c == '\n' {
                        out.extend(wrap(std::mem::take(&mut line), room));
                        continue;
                    }
                    // The last one is the most specific.
                    let hl = spans.iter().rfind(|s| s.start <= byte && byte < s.end);
                    let style = hl.map_or(plain, |s| plain.patch(t.hl(s.hl)));
                    match c {
                        '\t' => line.extend([(' ', style); 4]),
                        c if c.is_control() => {}
                        c => line.push((c, style)),
                    }
                }
                out.extend(wrap(line, room));
                code = true;
            }
        }
    }
    out
}

fn kind_style(kind: SuggestionKind, t: &Theme) -> Style {
    match kind {
        SuggestionKind::Function => t.hl(Hl::Function),
        SuggestionKind::Variable => t.hl(Hl::VariableBuiltin),
        SuggestionKind::Property => t.hl(Hl::Property),
        SuggestionKind::Type => t.hl(Hl::Type),
        SuggestionKind::Module => t.hl(Hl::Module),
        SuggestionKind::Keyword => t.hl(Hl::Keyword),
        SuggestionKind::Constant => t.hl(Hl::Constant),
        SuggestionKind::Snippet | SuggestionKind::File | SuggestionKind::Other => t.dimmed(),
    }
}
