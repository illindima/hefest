//! A diff as it is drawn: the lines, the folds, and the strip that shows where the changes are.

use super::*;

impl DiffView {
    fn code(&self, text: &str, colors: &Colors, words: &[Range<usize>], word: Hsla) -> Div {
        let t = self.theme;
        let mut out = String::with_capacity(text.len());
        let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        for (i, c) in text.char_indices().take(LONG) {
            let start = out.len();
            match c {
                '\t' => out.push_str("    "),
                c if c.is_control() => out.push('•'),
                c => out.push(c),
            }
            let style = HighlightStyle {
                color: colors
                    .iter()
                    .rfind(|(r, _)| r.contains(&i))
                    .map(|(_, hl)| t.syntax(*hl)),
                background_color: words.iter().any(|w| w.contains(&i)).then_some(word),
                ..Default::default()
            };
            match runs.last_mut() {
                Some((r, s)) if *s == style => r.end = out.len(),
                _ => runs.push((start..out.len(), style)),
            }
        }
        div().flex_1().min_w_0().overflow_hidden().child(
            div()
                .ml(px(-self.left))
                .whitespace_nowrap()
                .child(StyledText::new(out).with_highlights(runs)),
        )
    }

    /// A line of file `f`; side by side it has the number of its side only.
    fn diff_line(&self, f: usize, i: usize, old_side: Option<bool>) -> Div {
        let t = self.theme;
        let line = &self.files[f].review.lines[i];
        let (sign, color) = match line.kind {
            LineKind::Context => (" ", None),
            LineKind::Added => ("+", Some(t.added)),
            LineKind::Removed => ("−", Some(t.removed)),
        };
        let numbers = match old_side {
            None => vec![line.old, line.new],
            Some(true) => vec![line.old],
            Some(false) => vec![line.new],
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when_some(color, |d, c| d.bg(c.opacity(0.11)))
            .children(numbers.into_iter().map(|n| {
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(self.numbers))
                    .text_color(t.faint)
                    .children(n.map(|n| n.to_string()))
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w(px(24.))
                    .text_color(color.unwrap_or(t.dim))
                    .child(sign),
            )
            .child(self.code(
                &line.text,
                &line.colors,
                &line.words,
                color.unwrap_or(t.dim).opacity(0.28),
            ))
            .when(line.unended && line.kind != LineKind::Context, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px_2()
                        .text_color(t.dim)
                        .child("no line break at the end"),
                )
            })
    }

    /// Lines that are hidden, with what shows them.
    fn fold_row(
        &self,
        line: gpui::Stateful<Div>,
        at: usize,
        f: usize,
        n: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let t = self.theme;
        let review = &self.files[f].review;
        let hidden = review.hidden(n);
        let (above, below) = review.fold_ends(n);
        let many = hidden > hefest_editor::review::MORE;
        let some = |id: &'static str, sign, what, says, cx: &mut Context<Self>| {
            crate::base::ui::bare_button((id, at), t)
                .child(icon(sign, t.dim))
                .size(px(18.))
                .tooltip(tip(says, "", t))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.unfold(f, n, what, cx);
                }))
        };
        let selected = self.picked_rows().contains(&at);
        line.text_size(px(t.size.small))
            .text_color(t.dim)
            .bg(if selected {
                t.selection
            } else {
                t.steel.opacity(0.05)
            })
            .hover(|d| d.text_color(t.text).bg(t.steel.opacity(0.12)))
            .tooltip(tip("Show these lines", "↩", t))
            .on_click(cx.listener(move |this, _, _, cx| this.unfold(f, n, Show::All, cx)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .gap_0p5()
                    .w(px(self.numbers * if self.split { 1. } else { 2. } + 24.))
                    .pr_1()
                    .when(many && above, |d| {
                        let says = "20 more lines below the code above";
                        d.child(some("below", "pull", Show::Below, says, cx))
                    })
                    .when(many && below, |d| {
                        let says = "20 more lines above the code below";
                        d.child(some("above", "up", Show::Above, says, cx))
                    })
                    .when(!many, |d| d.child(icon("unfold", t.dim))),
            )
            .child(format!("{hidden} unchanged lines"))
    }

    fn row(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let line = div()
            .id(at)
            .flex()
            .items_center()
            .w_full()
            .h(px(t.size.code_row));
        let ui = |d: gpui::Stateful<Div>| d.font_family(".SystemUIFont").text_size(px(t.size.text));
        match self.rows[at] {
            Row::Message(i) => ui(line)
                .px_4()
                .when(i == 0, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .child(self.message[i].clone())
                .into_any_element(),
            Row::Remark(i, first) => ui(line)
                .pl(px(self.numbers * 2.))
                .pr_4()
                .gap_2()
                .bg(t.ask)
                .text_color(t.ask_text)
                .child(match first {
                    true => icon("comment", t.ask_text).into_any_element(),
                    false => div().flex_none().w(px(18.)).into_any_element(),
                })
                .child(div().min_w_0().truncate().child(self.said[i].clone()))
                .into_any_element(),
            Row::File(f) => {
                let file = &self.files[f];
                let note = match file.status {
                    Some(FileStatus::Added) => " (new)",
                    Some(FileStatus::Deleted) => " (deleted)",
                    _ => "",
                };
                ui(line)
                    .px_4()
                    .gap_2()
                    .bg(t.active)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .hover(|d| d.text_color(t.steel))
                    .child(format!("{}{note}", file.title()))
                    .child(self.counts(&file.review))
                    .when(file.binary, |d| d.child(chip("binary", t.dim, t)))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_at(at, cx)))
                    .into_any_element()
            }
            Row::Code(f, ReviewRow::Fold(n)) => {
                self.fold_row(ui(line), at, f, n, cx).into_any_element()
            }
            Row::Code(_, ReviewRow::Gap) => ui(line)
                .px_4()
                .text_color(t.dim)
                .child("⋯")
                .into_any_element(),
            Row::Code(f, ReviewRow::Hunk(h)) => {
                let review = &self.files[f].review;
                let staged = match &self.target {
                    DiffTarget::File { staged, .. } => Some(*staged),
                    _ => None,
                };
                let some = staged.is_some() && self.chosen(f, h).1;
                let what = if some { "selected lines" } else { "hunk" };
                let small = |id: &'static str,
                             label: String,
                             key: &'static str,
                             discard: bool,
                             cx: &mut Context<Self>| {
                    button((id, at), label, false, t)
                        .h(px(18.))
                        .px_2()
                        .text_size(px(t.size.small))
                        .tooltip(tip("With the change selected", key, t))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| this.act(f, h, discard, cx)))
                };
                let current = self.picked_rows().contains(&at);
                let number = review.new_number(review.first_change(h));
                ui(line)
                    .pl_4()
                    .pr_2()
                    .gap_2()
                    .text_size(px(t.size.small))
                    .text_color(if current { t.text } else { t.dim })
                    .bg(t.steel.opacity(if current { 0.2 } else { 0.09 }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.picked = Some((at, at));
                            cx.notify();
                        }),
                    )
                    .child(format!("Change {} of {}", h + 1, review.hunks()))
                    .child(
                        div()
                            .id(("line", at))
                            .text_color(t.dim)
                            .hover(|d| d.text_color(t.steel))
                            .tooltip(tip("Open the file here", "↩", t))
                            .child(format!("Line {number}"))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_at(at, cx))),
                    )
                    .child(div().flex_1())
                    .when_some(staged, |d, staged| {
                        if staged {
                            d.child(small("unstage", format!("Unstage {what}"), "U", false, cx))
                        } else {
                            d.child(small("discard", format!("Discard {what}"), "D", true, cx))
                                .child(small("stage", format!("Stage {what}"), "S", false, cx))
                        }
                    })
                    .into_any_element()
            }
            Row::Code(f, ReviewRow::Line(i)) => self
                .selectable(line, at, |d| d.child(self.diff_line(f, i, None)), cx)
                .into_any_element(),
            Row::Code(f, ReviewRow::Pair(l, r)) => {
                let side = |i: Option<usize>, old: bool| match i {
                    Some(i) => self.diff_line(f, i, Some(old)),
                    None => div().flex_1().min_w_0().h_full().bg(t.hover),
                };
                self.selectable(
                    line,
                    at,
                    |d| {
                        d.child(side(l, true))
                            .child(div().w(px(1.)).h_full().bg(t.line))
                            .child(side(r, false))
                    },
                    cx,
                )
                .into_any_element()
            }
            Row::Text(i) => line
                .pl_4()
                .child(self.code(&self.texts[i], &vec![], &[], t.dim))
                .into_any_element(),
            Row::Choose(n) => {
                let (ours, theirs) = self
                    .segments
                    .iter()
                    .filter_map(|s| match s {
                        Segment::Conflict(c) => Some((&c.ours_label, &c.theirs_label)),
                        Segment::Text(_) => None,
                    })
                    .nth(n)
                    .map_or(("", ""), |(a, b)| (a.as_str(), b.as_str()));
                let choice = self.choices[n];
                let pick =
                    |id: &'static str, label: String, what: Resolution, cx: &mut Context<Self>| {
                        button((id, at), label, choice == what, t)
                            .h(px(18.))
                            .px_2()
                            .text_size(px(t.size.small))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let c = &mut this.choices[n];
                                *c = if *c == what {
                                    Resolution::Unresolved
                                } else {
                                    what
                                };
                                cx.notify();
                            }))
                    };
                ui(line)
                    .px_4()
                    .gap_2()
                    .bg(t.steel.opacity(0.09))
                    .child(format!("Conflict {} of {}", n + 1, self.choices.len()))
                    .child(div().flex_1())
                    .child(pick(
                        "ours",
                        format!("Keep ours ({ours})"),
                        Resolution::Ours,
                        cx,
                    ))
                    .child(pick(
                        "theirs",
                        format!("Keep theirs ({theirs})"),
                        Resolution::Theirs,
                        cx,
                    ))
                    .child(pick("both", "Keep both".into(), Resolution::Both, cx))
                    .child(pick(
                        "swap",
                        "Both, theirs first".into(),
                        Resolution::BothReversed,
                        cx,
                    ))
                    .into_any_element()
            }
            Row::Part(n, side, i) => {
                let color = [t.added, t.faint, t.steel][usize::from(side)];
                let out = match self.choices[n] {
                    Resolution::Unresolved => false,
                    Resolution::Ours => side != 0,
                    Resolution::Theirs => side != 2,
                    Resolution::Both | Resolution::BothReversed => side == 1,
                };
                line.pl_4()
                    .bg(color.opacity(0.12))
                    .when(out, |d| d.opacity(0.4))
                    .child(self.code(&self.texts[i], &vec![], &[], t.dim))
                    .into_any_element()
            }
        }
    }

    fn selectable(
        &self,
        row: gpui::Stateful<Div>,
        at: usize,
        content: impl FnOnce(gpui::Stateful<Div>) -> gpui::Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let t = self.theme;
        // Shown under the pointer, over the end of the line.
        let comment = div()
            .id("comment")
            .absolute()
            .right_2()
            .top_0()
            .flex()
            .items_center()
            .justify_center()
            .h_full()
            .w(px(26.))
            .rounded(px(4.))
            .bg(t.accent)
            .invisible()
            .group_hover("line", |d| d.visible())
            .tooltip(tip("Comment for an agent", "C", t))
            .child(icon("comment", t.on_accent))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                // About all the selected lines, when it is one of them.
                if !this.picked_rows().contains(&at) {
                    this.picked = Some((at, at));
                }
                this.comment(Some(e.position()), cx);
                cx.notify();
            }));
        row.group("line")
            .relative()
            .when(self.picked_rows().contains(&at), |d| d.bg(t.selection))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    if e.click_count == 2 {
                        this.dragging = false;
                        return this.open_at(at, cx);
                    }
                    let anchor = this.picked.filter(|_| e.modifiers.shift).map(|p| p.0);
                    this.picked = Some((anchor.unwrap_or(at), at));
                    this.dragging = true;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                this.dragging &= e.dragging();
                if let Some(p) = this.picked.as_mut().filter(|p| this.dragging && p.1 != at) {
                    p.1 = at;
                    cx.notify();
                }
            }))
            .map(content)
            .child(comment)
    }

    fn counts(&self, d: &Review) -> Div {
        let t = self.theme;
        div()
            .flex()
            .gap_1p5()
            .text_size(px(t.size.small))
            .child(div().text_color(t.added).child(format!("+{}", d.added)))
            .child(div().text_color(t.removed).child(format!("−{}", d.removed)))
    }

    /// Where the changes are in all of it, and what is in sight: also a scroll bar.
    fn strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let rows = self.rows.len().max(1) as f32;
        let (marks, view) = (self.marks.clone(), cx.entity());
        let seen = -f32::from(self.scroll.0.borrow().base_handle.offset().y) / t.size.code_row;
        let (from, fits) = (seen / rows, self.fits() as f32 / rows);
        let paint = move |b: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let bar = |from: f32, part: f32, x: f32, w: f32, least: f32| {
                let h = (b.size.height * part).max(px(least)).round();
                let y = (b.size.height * from).min(b.size.height - h).round();
                Bounds::new(b.origin + point(px(x), y), size(px(w), h))
            };
            if fits < 1. {
                let thumb = fill(bar(from, fits, 1., STRIP - 2., 24.), t.thumb);
                window.paint_quad(thumb.corner_radii(px(3.)));
            }
            for (part, color) in marks.into_iter().filter(|_| fits < 1.) {
                let mark = bar(part.start, part.end - part.start, 4., 4., 2.);
                window.paint_quad(fill(mark, color));
            }
        };
        let measure = move |b: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
            view.update(cx, |v, _| v.strip_at = b);
        };
        div()
            .id("strip")
            .flex_none()
            .w(px(STRIP))
            .h_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.sliding = true;
                    this.slide(e.position, cx);
                }),
            )
            .child(canvas(measure, paint).size_full())
    }

    /// Below the code, if a line is longer than there is room: moves both sides.
    fn bar_across(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let (thumb, view) = (self.thumb_across(), cx.entity());
        let paint = move |b: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let (from, wide) = thumb;
            let at = b.origin + point(px(from), px((STRIP - 6.) / 2.));
            let thumb = fill(Bounds::new(at, size(px(wide), px(6.))), t.thumb);
            window.paint_quad(thumb.corner_radii(px(3.)));
        };
        let measure = move |b: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
            view.update(cx, |v, _| v.across_at = b);
        };
        div()
            .id("across")
            .debug_selector(|| "diff-across".into())
            .flex_none()
            .h(px(STRIP))
            .mr(px(STRIP))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    let (from, wide) = this.thumb_across();
                    let at = f32::from(e.position.x - this.across_at.left()) - from;
                    let inside = (0. ..=wide).contains(&at);
                    this.across = Some(if inside { at } else { wide / 2. });
                    this.slide_across(e.position, cx);
                }),
            )
            .child(canvas(measure, paint).size_full())
    }

    /// Where its thumb begins, and how wide it is.
    fn thumb_across(&self) -> (f32, f32) {
        let (room, most) = (self.room(), self.most().max(1.));
        let wide = (self.width * room / (room + most)).max(28.).min(self.width);
        ((self.width - wide) * self.left / most, wide)
    }

    fn slide_across(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(grabbed) = self.across else { return };
        let (_, wide) = self.thumb_across();
        let from = f32::from(to.x - self.across_at.left()) - grabbed;
        self.scroll_across(from / (self.width - wide).max(1.) * self.most());
        cx.notify();
    }

    fn drag_bars(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !e.dragging() {
            (self.sliding, self.across) = (false, None);
        } else if self.sliding {
            self.slide(e.position, cx);
        } else {
            self.slide_across(e.position, cx);
        }
    }

    /// Puts the middle of what is seen where the strip is pressed.
    fn slide(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let b = self.strip_at;
        let part = (to.y - b.top()) / b.size.height.max(px(1.));
        let row = part.clamp(0., 1.) * self.rows.len() as f32;
        let half = self.fits() as f32 / 2.;
        let last = (self.rows.len() as f32 - 2. * half).max(0.);
        let y = (row - half).clamp(0., last) * self.theme.size.code_row;
        self.scroll_to(0, -y.round());
        cx.notify();
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let (name, label) = match &self.target {
            DiffTarget::File { path, staged } => {
                (path.clone(), if *staged { "staged" } else { "not staged" })
            }
            DiffTarget::Commit(oid) => (format!("Commit {}", short(oid)), ""),
            DiffTarget::Tree(folder) => (self.tree_name(folder), "all changes"),
            DiffTarget::Conflicts(path) => (path.clone(), "conflicts"),
        };
        let path = match &self.target {
            DiffTarget::File { path, .. } | DiffTarget::Conflicts(path) => Some(path.clone()),
            DiffTarget::Commit(_) | DiffTarget::Tree(_) => None,
        };
        let left = self
            .choices
            .iter()
            .filter(|c| **c == Resolution::Unresolved)
            .count();
        let conflicts = !self.choices.is_empty();
        let commit = self.many();
        let place = match self.place {
            _ if commit => Some(match self.files.iter().filter(|f| self.wants(f)).count() {
                1 => "1 file".to_string(),
                n => format!("{n} files"),
            }),
            Some((n, of)) => Some(format!("{n} of {of}")),
            None => None,
        };
        let name = match &self.about {
            Some(about) if self.finds() || self.files.is_empty() => about.title.clone(),
            Some(_) => "Everything: this point names no file that was changed".into(),
            None => name,
        };
        // Words where there is room for them.
        let roomy = self.width > 56. * t.size.text;
        let split = self.split;
        let half = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h_full()
                .px_2p5()
                .rounded(px(4.))
                .text_color(if on { t.text } else { t.dim })
                .when(on, |d| d.bg(t.active))
                .when(!on, |d| d.hover(|d| d.text_color(t.text)))
                .child(label)
        };
        let view = cx.entity();
        let (zoomed, dragged, row) = (view.clone(), view.clone(), px(t.size.code_row));
        div()
            .id("diff")
            .key_context("Diff")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(t.plate)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_3()
                    .h(px(t.size.head))
                    .pl_4()
                    .pr_2()
                    .border_b_1()
                    .border_color(t.line)
                    .child(div().min_w_0().truncate().child(SharedString::from(name)))
                    .when(!label.is_empty() && self.about.is_none(), |d| {
                        d.child(chip(label, t.steel, t))
                    })
                    .when(matches!(self.target, DiffTarget::File { .. }), |d| {
                        d.children(self.files.first().map(|f| self.counts(&f.review)))
                    })
                    .child(div().flex_1())
                    .when(conflicts, |d| {
                        let label = if left == 0 {
                            "Save and mark resolved".to_string()
                        } else {
                            format!("Save ({left} undecided)")
                        };
                        d.child(
                            button("save", label, left == 0, t)
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        )
                    })
                    .when(self.about.is_some() && self.finds(), |d| {
                        d.child(
                            button("everything", "Everything", false, t)
                                .debug_selector(|| "diff-everything".into())
                                .tooltip(tip("Show all changes again", "", t))
                                .on_click(cx.listener(|this, _, _, cx| this.only(None, cx))),
                        )
                    })
                    .when(!conflicts && roomy, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .h(px(t.size.button))
                                .rounded(px(5.))
                                .border_1()
                                .border_color(t.edge)
                                .text_size(px(t.size.small))
                                .child(
                                    half("unified", "Unified", !split)
                                        .tooltip(tip("Old and new in one column", "V", t))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.choose_split(false, cx);
                                        })),
                                )
                                .child(
                                    half("side-by-side", "Side by side", split)
                                        .tooltip(tip("The old file beside the new one", "V", t))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.choose_split(true, cx);
                                        })),
                                ),
                        )
                    })
                    .when(!conflicts && !roomy, |d| {
                        d.child(
                            tool_button("side-by-side", "split", t)
                                .when(split, |d| d.bg(t.active))
                                .tooltip(tip("Side by side", "V", t))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.choose_split(!split, cx);
                                })),
                        )
                    })
                    .when(!conflicts, |d| {
                        let whole = self.style.whole_file;
                        let says = if whole {
                            "Only the lines around each change"
                        } else {
                            "The whole file with its changes"
                        };
                        let b = if roomy {
                            button("whole", "", false, t)
                                .px_2()
                                .text_size(px(t.size.small))
                                .when(whole, |d| d.bg(t.active))
                                .when(!whole, |d| d.text_color(t.dim))
                                .child(icon("unfold", if whole { t.text } else { t.dim }))
                                .child("Whole file")
                        } else {
                            tool_button("whole", "unfold", t).when(whole, |d| d.bg(t.active))
                        };
                        d.child(b.tooltip(tip(says, "F", t)).on_click(
                            cx.listener(move |this, _, _, cx| this.choose_whole(!whole, cx)),
                        ))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .child(
                                tool_button("previous", "up", t)
                                    .tooltip(tip("Previous change", "⇧N", t))
                                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
                            )
                            .child(
                                tool_button("next", "pull", t)
                                    .tooltip(tip("Next change", "N", t))
                                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
                            ),
                    )
                    .children(place.map(|place| {
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .child(
                                tool_button("previous-file", "left", t)
                                    .tooltip(tip("Previous file", "[", t))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.step_file(false, cx)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(t.size.small))
                                    .text_color(t.dim)
                                    .child(place),
                            )
                            .child(
                                tool_button("next-file", "right", t)
                                    .tooltip(tip("Next file", "]", t))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.step_file(true, cx)),
                                    ),
                            )
                    }))
                    .children(path.map(|p| {
                        tool_button("open", "edit", t)
                            .tooltip(tip("Open the file", "", t))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(DiffEvent::Open(p.clone(), 0));
                            }))
                    })),
            )
            .children(
                self.note
                    .clone()
                    .map(|n| div().p_4().text_color(t.dim).child(n)),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        canvas(
                            move |b: Bounds<Pixels>, window, cx| {
                                let width = f32::from(b.size.width) - STRIP;
                                if view.read(cx).width != width {
                                    // The rows are being drawn: change them after that.
                                    let view = view.clone();
                                    cx.defer(move |cx| {
                                        view.update(cx, |v, cx| v.set_width(width, cx));
                                    });
                                }
                                window.insert_hitbox(b, HitboxBehavior::Normal)
                            },
                            move |b, hitbox, window, _| {
                                // A bar that is held follows the pointer wherever it goes.
                                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                                    if phase.bubble() {
                                        dragged.update(cx, |v, cx| v.drag_bars(e, cx));
                                    }
                                });
                                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                                    // Before the list, which would scroll.
                                    if !phase.capture() || !hitbox.should_handle_scroll(window) {
                                        return;
                                    }
                                    if e.modifiers.secondary(cx) {
                                        cx.stop_propagation();
                                        zoomed.update(cx, |v, cx| v.zoom(e, b.top(), window, cx));
                                        return;
                                    }
                                    let d = e.delta.pixel_delta(row);
                                    // Fingers always drift a little: the way that was meant.
                                    if d.x.abs() > d.y.abs() {
                                        cx.stop_propagation();
                                        zoomed.update(cx, |v, cx| {
                                            v.scroll_across(v.left - f32::from(d.x));
                                            cx.notify();
                                        });
                                    }
                                });
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        uniform_list(
                            "diff-rows",
                            self.rows.len(),
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                range.map(|i| this.row(i, cx)).collect()
                            }),
                        )
                        .track_scroll(&self.scroll)
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .font_family(t.size.mono)
                        .text_size(px(t.size.code)),
                    )
                    .when(!self.rows.is_empty(), |d| d.child(self.strip(cx))),
            )
            .when(self.most() > 0. && self.width > 0., |d| {
                d.child(self.bar_across(cx))
            })
            .on_action(cx.listener(|this, _: &CopyText, _, cx| {
                let text = this.copied();
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }))
    }
}
