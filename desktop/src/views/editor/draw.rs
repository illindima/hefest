//! An editor as it is drawn: which lines are seen, their colors, and what is beside them.

use super::*;

impl EditorView {
    fn layout(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Frame {
        let t = self.theme;
        let mono = font(t.size.mono);
        let sys = window.text_system().clone();
        let id = sys.resolve_font(&mono);
        self.cell = f32::from(sys.layout_width(id, px(self.theme.size.code), 'm')).max(1.);
        let rope = self.rope();
        let total = rope.len_lines();
        let digits = total.to_string().len().max(3);
        let blame = self.blame.clone();
        let column = blame.as_ref().filter(|_| self.who);
        let who = column.map_or(0, |_| WHO + 3);
        let gutter = (who + digits + 3) as f32;
        let version = self.doc().version();
        if self.widest.is_none_or(|w| w.0 != version) {
            let cells = hefest_editor::graphemes::widest(rope.chunks(), self.doc().tab_width);
            self.widest = Some((version, cells.min(MAX_LINE_CHARS)));
        }
        let mut bounds = bounds;
        let room = f32::from(bounds.size.width) - gutter * self.cell - BAR;
        if self.all_across() > room {
            // The scroll bar has a place of its own: it hides no line.
            bounds.size.height = (bounds.size.height - px(BAR)).max(px(0.));
        }
        self.bounds = bounds;
        self.text = Bounds::from_corners(
            point(bounds.left() + px(gutter * self.cell), bounds.top()),
            point(bounds.right() - px(BAR), bounds.bottom()),
        );
        self.ed.view_height = (f32::from(bounds.size.height) / self.theme.size.code_row) as usize;
        self.ed.view_width = usize::MAX / 4;
        self.ed.sync(&self.file.borrow());
        if std::mem::take(&mut self.center) {
            let line = self.ed.cursor_line_col(&self.file.borrow()).0;
            self.ed.scroll_line = line.saturating_sub(self.ed.view_height / 3);
            self.part = 0.;
        }
        // The window may have grown, or the file shrunk.
        self.scroll_to(self.scroll_px());
        self.scroll_across(self.scroll_x);

        let rope = self.rope();
        let first = self.ed.scroll_line.min(total - 1);
        let last = (first + self.ed.view_height + 2).min(total);
        let shown = rope.line_to_byte(first)..rope.line_to_byte(last);
        let spans = self
            .doc()
            .syntax
            .as_ref()
            .map(|s| s.highlight(&rope, shown.clone()))
            .unwrap_or_default();
        let kind = self.ed.prompt.as_ref().map(|p| p.kind);
        let finding = matches!(kind, Some(PromptKind::Find | PromptKind::Replace))
            || self.ed.vim.is_some() && self.ed.last_search.is_some();
        let chars = |all: Vec<Range<usize>>| -> Vec<Range<usize>> {
            let one = |r: Range<usize>| rope.byte_to_char(r.start)..rope.byte_to_char(r.end);
            all.into_iter().map(one).collect()
        };
        let search = self.ed.active_search().filter(|_| finding);
        let found = chars(search.map_or(vec![], |s| s.find_in(&rope, shown.clone())));
        // The other places of the selected word, or of the name at the cursor.
        let same = match found.is_empty() {
            true => chars(self.ed.occurrences(&self.doc(), shown)),
            false => Vec::new(),
        };
        self.find_same(finding);
        self.notes.clear();

        let mut frame = Frame {
            bounds,
            text: self.text,
            behind: Vec::new(),
            lines: Vec::new(),
            numbers: Vec::new(),
            carets: Vec::new(),
            bars: Vec::new(),
            waves: Vec::new(),
            links: Vec::new(),
            ruler: Vec::new(),
            thumb: None,
            across: self.thumb_across(),
        };
        let (cursor_line, _) = self.ed.cursor_line_col(&self.file.borrow());
        let ranges = self.ed.selection.ranges();
        let plain = ranges.len() == 1 && ranges[0].is_empty();
        for (lines, mark) in self.marks.iter() {
            let (from, to) = (lines.start as usize, lines.end as usize);
            if to <= first || from >= last {
                continue;
            }
            let y = |line: usize| {
                bounds.top()
                    + px((line as f32 - first as f32) * self.theme.size.code_row - self.part)
            };
            let x = self.text.left() - px(self.cell);
            let (top, bottom, color) = match mark {
                Mark::Added => (y(from), y(to), t.added),
                Mark::Modified => (y(from), y(to), t.modified),
                Mark::Deleted => (y(from) - px(2.), y(from) + px(2.), t.removed),
            };
            frame.bars.push((
                Bounds::from_corners(point(x, top), point(x + px(3.), bottom)),
                color,
            ));
        }
        let mut lines = Vec::new();
        for index in first..last {
            let y =
                bounds.top() + px((index - first) as f32 * self.theme.size.code_row - self.part);
            let left = self.text.left() - px(self.scroll_x);
            let line = shape(&self.doc(), index, &spans, &mono, &t, window);
            let end = line.first_char + line.starts.len() - 1;
            if index == cursor_line && plain {
                frame.behind.push((
                    Bounds::new(
                        point(bounds.left(), y),
                        size(bounds.size.width, px(self.theme.size.code_row)),
                    ),
                    t.current_line,
                ));
            }
            let mut mark = |from: usize, to: usize, color: Hsla| {
                if from > end || to < line.first_char || from == to {
                    return;
                }
                let x0 = line.x(from.saturating_sub(line.first_char));
                let mut x1 = line.x(to - line.first_char);
                if to > end {
                    // The line break is part of the selection.
                    x1 += px(self.cell / 2.);
                }
                frame.behind.push((
                    Bounds::from_corners(
                        point(left + x0, y),
                        point(left + x1, y + px(self.theme.size.code_row)),
                    ),
                    color,
                ));
            };
            for r in &found {
                mark(r.start, r.end, t.found);
            }
            for r in &same {
                mark(r.start, r.end, t.dim.opacity(0.22));
            }
            for r in ranges {
                mark(r.from(), r.to(), t.selection);
            }
            for r in ranges {
                let own_end = index + 1 == total || r.head <= end;
                if r.head >= line.first_char && r.head <= end && own_end {
                    frame.carets.push(Bounds::new(
                        point(left + line.x(r.head - line.first_char) - px(1.), y + px(1.)),
                        size(px(2.), px(self.theme.size.code_row - 2.)),
                    ));
                }
            }
            if let Some(link) = &self.link
                && link.start >= line.first_char
                && link.end <= end
            {
                let x = |at: usize| line.x(at - line.first_char);
                frame.links.push((
                    point(left + x(link.start), y + px(self.theme.size.code_row - 4.)),
                    x(link.end) - x(link.start),
                ));
            }
            let mut worst = None;
            for d in self.problems.iter().filter(|d| d.on_line(index)) {
                worst = Some(
                    worst.map_or(d.severity, |w: hefest_core::model::diagnostic::Severity| {
                        w.min(d.severity)
                    }),
                );
                let from = if d.start.0 == index { d.start.1 } else { 0 };
                let to = if d.end.0 == index {
                    d.end.1
                } else {
                    line.starts.len() - 1
                };
                let (x0, x1) = (line.x(from), line.x(to.max(from)));
                frame.waves.push((
                    point(left + x0, y + px(self.theme.size.code_row - 4.)),
                    (x1 - x0).max(px(self.cell)),
                    t.severity(d.severity),
                ));
            }
            if index == cursor_line
                && let Some((note, color, wrong)) = self.note(index, &t)
            {
                let note = plain_line(note.into(), &mono, t.size.code, color, window);
                let x = left + line.shaped.width() + px(3. * self.cell);
                if !wrong {
                    let size = size(note.width(), px(self.theme.size.code_row));
                    self.notes.push((Bounds::new(point(x, y), size), index));
                }
                frame.lines.push((point(x, y), note));
            }
            let number: SharedString = (index + 1).to_string().into();
            let color = match worst {
                Some(s) => t.severity(s),
                None if index == cursor_line => t.dim,
                None => t.faint,
            };
            let number = plain_line(number, &mono, t.size.code, color, window);
            frame.numbers.push((
                point(self.text.left() - px(1.8 * self.cell) - number.width(), y),
                number,
            ));
            let by = column.and_then(|b| b.get(index));
            // Once for lines that came together.
            let above = column.and_then(|b| b.get(index.checked_sub(1)?));
            if let Some(b) = by
                && (index == first || above.is_none_or(|a| a.short != b.short))
            {
                let who = plain_line(who_and_when(b).into(), &mono, t.size.code, t.faint, window);
                let x = bounds.left() + px(1.5 * self.cell);
                frame.numbers.push((point(x, y), who));
            }
            if column.is_some() {
                let size = size(px(WHO as f32 * self.cell), px(self.theme.size.code_row));
                let at = point(bounds.left() + px(1.5 * self.cell), y);
                self.notes.push((Bounds::new(at, size), index));
            }
            frame.lines.push((point(left, y), line.shaped.clone()));
            lines.push(line);
        }
        self.lines = lines;
        if let Some(same) = self.same.as_ref().filter(|s| s.lines.len() > 1) {
            // As the scroll bar stands for the whole text.
            let high = f32::from(bounds.size.height);
            let all = (total as f32 * self.theme.size.code_row).max(high);
            let mut last = f32::MIN;
            for line in &same.lines {
                let y = (*line as f32 * self.theme.size.code_row / all * high).round();
                if y - last >= 3. {
                    frame.ruler.push(bounds.top() + px(y));
                    last = y;
                }
            }
        }
        frame.thumb = self.thumb();
        frame
    }

    /// Looks through the whole text for what is marked beside the scroll bar, once.
    fn find_same(&mut self, finding: bool) {
        let rope = self.rope();
        let version = self.doc().version();
        let sought = match &self.ed.prompt {
            _ if rope.len_bytes() > NAMED => None,
            Some(p) if finding => Some(format!("{} {:?}", p.query, p.opts)),
            _ => self
                .ed
                .sought(&self.doc())
                .map(|(text, word)| format!("{text} {word}")),
        };
        let Some(text) = sought else {
            self.same = None;
            return;
        };
        let known = self.same.as_ref();
        if known.is_some_and(|s| s.version == version && s.text == text) {
            return;
        }
        let whole = 0..rope.len_bytes();
        let found = match self.ed.active_search().filter(|_| finding) {
            Some(search) => search.find_in(&rope, whole),
            None => self.ed.occurrences(&self.doc(), whole),
        };
        let lines = found.iter().map(|r| rope.byte_to_line(r.start)).collect();
        self.same = Some(Same {
            version,
            text,
            lines,
        });
    }

    /// Beside the cursor's line: what is wrong with it (`true`), or who wrote it.
    fn note(&self, line: usize, t: &Theme) -> Option<(String, Hsla, bool)> {
        if let Some(d) = self.problem_here() {
            let text = hefest_brain::one_line(&d.full(), 160);
            return Some((text, t.severity(d.severity).opacity(0.8), true));
        }
        if !self.inline && !self.who {
            return None;
        }
        let b = self.blame.as_ref()?.get(line)?;
        let text = b.note(hefest_sys::now());
        Some((hefest_brain::one_line(&text, 160), t.faint, false))
    }

    /// A line's number, a command, or what vim looks for.
    fn prompt(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = self.ed.prompt.as_ref().filter(|p| !p.aside)?;
        let t = self.theme;
        let field = |text: &str, empty: &'static str| {
            div()
                .flex()
                .items_center()
                .h(px(t.size.control))
                .flex_1()
                .min_w(px(120.))
                .max_w(px(230.))
                .px_2()
                .rounded_md()
                .bg(t.plate)
                .border_1()
                .border_color(t.steel)
                .overflow_hidden()
                .map(|d| {
                    if text.is_empty() {
                        d.text_color(t.faint).child(caret(t.ember)).child(empty)
                    } else {
                        d.child(SharedString::from(text.to_string()))
                            .child(caret(t.ember))
                    }
                })
        };
        let finding = matches!(p.kind, PromptKind::Find | PromptKind::Replace);
        let count = finding
            .then(|| self.ed.active_search())
            .flatten()
            .filter(|_| !p.query.is_empty())
            .map(|s| match s.count(&self.rope(), 1000) {
                Some(0) => "none".to_string(),
                Some(n) => format!("{n} found"),
                None => "1000+".to_string(),
            });
        let empty = match p.kind {
            PromptKind::Find | PromptKind::Replace => "Find",
            PromptKind::GotoLine => "Go to line",
            PromptKind::Command => ":",
        };
        Some(
            div()
                .absolute()
                .top_2()
                .right_5()
                .left_5()
                .flex()
                .justify_end()
                .child(
                    div()
                        .p_2()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .items_center()
                        .gap_3()
                        .rounded_lg()
                        .bg(t.popup)
                        .border_1()
                        .border_color(t.line)
                        .shadow_lg()
                        .text_size(px(t.size.small))
                        .occlude()
                        .child(field(&p.query, empty))
                        .children(count.map(|c| div().text_color(t.dim).min_w(px(50.)).child(c)))
                        .children(
                            p.error
                                .clone()
                                .map(|e| div().text_color(t.removed).child(e)),
                        )
                        .child(
                            crate::base::ui::tool_button("close-prompt", "close", t)
                                .tooltip(crate::base::ui::tip("Close", "esc", t))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.press(Key::new(KeyCode::Esc, Mods::NONE), cx);
                                })),
                        ),
                ),
        )
    }

    /// Drags go on outside the editor, so they are watched on the whole window.
    fn listen(&self, this: &gpui::Entity<Self>, window: &mut Window) {
        if self.grabbed.or(self.grabbed_across).is_none() && !self.ed.is_dragging() {
            return;
        }
        let v = this.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase.bubble() {
                v.update(cx, |v, cx| v.on_drag(e, cx));
            }
        });
        let v = this.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() {
                v.update(cx, |v, cx| {
                    v.grabbed = None;
                    v.grabbed_across = None;
                    v.ed.mouse(&v.file.borrow(), MouseAction::Release);
                    cx.notify();
                });
            }
        });
    }
}

pub fn caret(color: Hsla) -> impl IntoElement {
    div().w(px(2.)).h(px(14.)).flex_none().bg(color)
}

/// `Ada Lovelace     3 d`, as wide as its column.
pub fn who_and_when(b: &BlameLine) -> String {
    if b.uncommitted {
        return "Not committed yet".into();
    }
    let when = ago(u64::try_from(b.time).unwrap_or(0), hefest_sys::now());
    let room = WHO.saturating_sub(when.chars().count() + 1);
    let mut name: String = b.author.chars().take(room).collect();
    if b.author.chars().count() > room {
        name.pop();
        name.push('…');
    }
    format!("{name:<room$} {when}")
}

pub fn plain_line(
    text: SharedString,
    font: &Font,
    size: f32,
    color: Hsla,
    window: &Window,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, px(size), &[run], None)
}

pub fn shape(
    doc: &Document,
    index: usize,
    spans: &[hefest_editor::syntax::Span],
    font: &Font,
    t: &Theme,
    window: &Window,
) -> Line {
    let rope = doc.text();
    let line = rope.line(index);
    let from = rope.line_to_byte(index);
    let count = hefest_editor::graphemes::line_len_without_break(line).min(MAX_LINE_CHARS);

    let mut kinds: Vec<Option<Hl>> = vec![None; line.len_bytes()];
    for s in spans {
        let a = s.start.max(from) - from;
        let b = s.end.saturating_sub(from).min(kinds.len());
        if a < b {
            kinds[a..b].fill(Some(s.hl));
        }
    }

    let mut text = String::with_capacity(count + 8);
    let mut starts = Vec::with_capacity(count + 1);
    let mut runs: Vec<TextRun> = Vec::new();
    let mut byte = 0;
    let mut col = 0;
    for c in line.chars().take(count) {
        starts.push(text.len());
        let before = text.len();
        match c {
            '\t' => {
                let n = doc.tab_width - col % doc.tab_width;
                text.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            c if c.is_control() => {
                text.push('•');
                col += 1;
            }
            c => {
                text.push(c);
                col += 1;
            }
        }
        let color = kinds[byte].map_or(t.text, |hl| t.syntax(hl));
        let len = text.len() - before;
        match runs.last_mut() {
            Some(run) if run.color == color => run.len += len,
            _ => runs.push(TextRun {
                len,
                font: font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }),
        }
        byte += c.len_utf8();
    }
    starts.push(text.len());
    Line {
        index,
        first_char: rope.line_to_char(index),
        starts,
        shaped: window
            .text_system()
            .shape_line(text.into(), px(t.size.code), &runs, None),
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, that) = (cx.entity(), cx.entity());
        if let Some(replace) = self.wants_bar.take() {
            self.open_find(replace, window, cx);
        }
        if !self.focus.is_focused(window) {
            self.assist.typing.close();
        }
        let bar = self.draw_bar(window, cx);
        let t = self.theme;
        div()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(t.plate)
            .text_color(t.text)
            .cursor(match self.link {
                Some(_) => CursorStyle::PointingHand,
                None => CursorStyle::IBeam,
            })
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(|v, _: &Cut, _, cx| v.ctrl('x', cx)))
            .on_action(cx.listener(|v, _: &Copy, _, cx| v.ctrl('c', cx)))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|v, _: &SelectAll, _, cx| {
                v.ed.select_all(&v.file.borrow());
                cx.notify();
            }))
            .on_action(cx.listener(|v, _: &Find, window, cx| v.open_find(false, window, cx)))
            .on_action(cx.listener(|v, _: &Replace, window, cx| v.open_find(true, window, cx)))
            .on_action(cx.listener(|v, _: &FindNext, _, cx| v.find_step(true, cx)))
            .on_action(cx.listener(|v, _: &FindPrevious, _, cx| v.find_step(false, cx)))
            .on_action(cx.listener(|v, _: &LineStory, _, cx| v.tell_about_line(cx)))
            .on_action(cx.listener(|v, _: &NextProblem, _, cx| v.next_problem(true, cx)))
            .on_action(cx.listener(|v, _: &PreviousProblem, _, cx| v.next_problem(false, cx)))
            .on_action(cx.listener(Self::go_to_line))
            .on_action(cx.listener(|v, _: &Suggest, _, cx| v.suggest(cx)))
            .on_action(cx.listener(|v, _: &ShowInfo, _, cx| v.show_info(cx)))
            .on_action(cx.listener(|v, _: &MoveLinesUp, _, cx| {
                v.ed.move_lines(&mut v.file.borrow_mut(), true);
                v.touched(cx);
            }))
            .on_action(cx.listener(|v, _: &MoveLinesDown, _, cx| {
                v.ed.move_lines(&mut v.file.borrow_mut(), false);
                v.touched(cx);
            }))
            .on_action(cx.listener(|v, _: &DuplicateLines, _, cx| {
                v.ed.duplicate_lines(&mut v.file.borrow_mut());
                v.touched(cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleComment, _, cx| {
                if !v.ed.toggle_comment(&mut v.file.borrow_mut()) {
                    cx.emit(EditorEvent::Message(
                        "This kind of file has no comments".into(),
                    ));
                }
                v.touched(cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right))
            .on_mouse_move(cx.listener(Self::on_hover))
            .on_hover(cx.listener(|v, on: &bool, _, cx| {
                if !on {
                    v.point_link(None, false, cx);
                    v.point_at_note(None, cx);
                    v.point_at(None, cx);
                }
            }))
            .on_modifiers_changed(cx.listener(Self::on_held))
            .on_scroll(cx.listener(Self::on_wheel))
            .child(
                canvas(
                    move |bounds, window, cx| this.update(cx, |v, _| v.layout(bounds, window)),
                    move |bounds, frame, window, cx| {
                        that.read(cx).listen(&that, window);
                        let focus = that.read(cx).focus.clone();
                        let handler = ElementInputHandler::new(bounds, that.clone());
                        window.handle_input(&focus, handler, cx);
                        let focused = that.read(cx).focus.is_focused(window);
                        paint(frame, &t, focused, window, cx);
                    },
                )
                .size_full(),
            )
            .children(self.prompt(cx))
            .children(bar)
            .children(self.draw_assist(window, cx))
            .children(self.draw_story(window, cx))
    }
}

pub fn paint(frame: Frame, t: &Theme, focused: bool, window: &mut Window, cx: &mut App) {
    let line_height = px(t.size.code_row);
    let bounds = frame.bounds;
    if let Some(b) = frame.across {
        window.paint_quad(fill(b, t.thumb).corner_radii(px(3.)));
    }
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for (at, line) in &frame.numbers {
            let _ = line.paint(*at, line_height, TextAlign::Left, None, window, cx);
        }
        for (b, color) in frame.behind.iter().filter(|b| b.1 == t.current_line) {
            window.paint_quad(fill(*b, *color));
        }
        for (b, color) in &frame.bars {
            window.paint_quad(fill(*b, *color).corner_radii(px(1.5)));
        }
        // A caret at column 0 sits a pixel left of the text.
        let text = Bounds::from_corners(
            point(frame.text.left() - px(1.), bounds.top()),
            bounds.bottom_right(),
        );
        window.with_content_mask(Some(ContentMask { bounds: text }), |window| {
            for (b, color) in frame.behind.iter().filter(|b| b.1 != t.current_line) {
                window.paint_quad(fill(*b, *color));
            }
            for (at, line) in &frame.lines {
                let _ = line.paint(*at, line_height, TextAlign::Left, None, window, cx);
            }
            for (at, width, color) in &frame.waves {
                let style = UnderlineStyle {
                    thickness: px(1.),
                    color: Some(*color),
                    wavy: true,
                };
                window.paint_underline(*at, *width, &style);
            }
            for (at, width) in &frame.links {
                let style = UnderlineStyle {
                    thickness: px(1.),
                    color: Some(t.steel),
                    wavy: false,
                };
                window.paint_underline(*at, *width, &style);
            }
            for b in &frame.carets {
                window.paint_quad(fill(*b, if focused { t.ember } else { t.faint }));
            }
        });
        for y in &frame.ruler {
            let at = Bounds::new(
                point(bounds.right() - px(BAR - 3.), *y),
                size(px(6.), px(2.)),
            );
            window.paint_quad(fill(at, t.steel.opacity(0.75)));
        }
        if let Some(b) = frame.thumb {
            window.paint_quad(fill(b, t.thumb).corner_radii(px(3.)));
        }
    });
}
