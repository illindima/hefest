//! A file in conflict: both sides beside each other, what was chosen of them in their place, and
//! an editor for what neither has right.

use gpui::{Entity, Subscription};
use hefest_core::model::git::InConflict;
use hefest_editor::merge::{Merge, MergeLine, about_whole, side_of};

use super::*;
use crate::base::actions::{Save, Undo};
use crate::base::ui::{icon_label, tool_button};
use crate::views::editor::{EditorEvent, EditorView};

/// How much of the view the editor gets, at most.
const EDITED: f32 = 0.45;

pub enum Clashed {
    Lines(Box<Lines>),
    /// One side or the other, or as it is.
    Whole(Box<InConflict>, Option<Box<ReviewFile>>),
    Resolved,
}

pub struct Lines {
    merge: Merge,
    /// With what both began with.
    base: bool,
    /// What comes of this conflict is written by hand.
    edit: Option<Edit>,
}

struct Edit {
    n: usize,
    editor: Entity<EditorView>,
    _events: Subscription,
}

impl Clashed {
    pub fn new(file: InMerge) -> Self {
        match file {
            InMerge::Lines(merge) => Self::Lines(Box::new(Lines {
                merge: *merge,
                base: false,
                edit: None,
            })),
            InMerge::Whole(file, changes) => Self::Whole(file, changes),
        }
    }
}

/// Where one looks in a file whose rows are about to change.
pub struct Held {
    conflict: usize,
    screen: f32,
}

impl DiffView {
    pub fn merge(&self) -> Option<&Merge> {
        self.lines().map(|l| &l.merge)
    }

    pub(super) fn is_resolved(&self) -> bool {
        matches!(self.clash, Some(Clashed::Resolved))
    }

    fn lines(&self) -> Option<&Lines> {
        match &self.clash {
            Some(Clashed::Lines(l)) => Some(l),
            _ => None,
        }
    }

    fn lines_mut(&mut self) -> Option<&mut Lines> {
        match &mut self.clash {
            Some(Clashed::Lines(l)) => Some(l),
            _ => None,
        }
    }

    pub fn is_editing(&self) -> bool {
        self.lines().is_some_and(|l| l.edit.is_some())
    }

    /// The editor below, to color what is in it.
    pub fn editing(&self) -> Option<&Entity<EditorView>> {
        Some(&self.lines()?.edit.as_ref()?.editor)
    }

    /// The file as it is now. What was decided stays, as far as it is still about it.
    pub(super) fn show_clash(&mut self, new: Clashed, cx: &mut Context<Self>) {
        self.note = None;
        let mut new = new;
        if let (Clashed::Lines(new), Some(Clashed::Lines(old))) = (&mut new, &mut self.clash) {
            if new.merge.is_same(&old.merge) {
                return;
            }
            new.merge.follow(&old.merge);
            new.base = old.base;
            // What is being written is not lost, if there is still a place for it.
            new.edit = old.edit.take().filter(|e| e.n < new.merge.count());
        }
        self.files = match &mut new {
            Clashed::Whole(_, changes) => changes.take().map(|f| *f).into_iter().collect(),
            _ => Vec::new(),
        };
        self.message.clear();
        self.picked = None;
        self.clash = Some(new);
        self.lay_out();
        if self.land.take().is_some() {
            self.left = 0.;
            self.scroll_to(0, 0.);
            let open = self.merge().and_then(|m| m.next_open(m.count()));
            if let Some(row) = open.and_then(|n| self.head_of(n)) {
                self.stop_at(row);
            }
        }
        cx.notify();
    }

    /// Decisions that were made before, in a tab that was closed since.
    pub fn follow_merge(&mut self, old: &Merge, cx: &mut Context<Self>) {
        if let Some(l) = self.lines_mut().filter(|l| !l.merge.is_touched()) {
            l.merge.follow(old);
            self.rearrange(|_| {});
            cx.notify();
        }
    }

    // ---- places -----------------------------------------------------------------------

    pub(super) fn merge_rows(&self) -> Vec<Row> {
        let Some(l) = self.lines() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for row in l.merge.rows(self.split, l.base) {
            rows.push(Row::Merge(row, false));
            // Room for buttons.
            if let MergeRow::Head(_) | MergeRow::Sides(_) | MergeRow::Side(..) = row {
                rows.push(Row::Merge(row, true));
            }
        }
        rows
    }

    pub(super) fn widest_in_merge(&self) -> usize {
        self.merge().map_or(0, Merge::widest)
    }

    pub(super) fn mark_of(&self, row: MergeRow) -> Option<Hsla> {
        let open = *self.merge()?.choice(row.conflict()?) == Resolution::Unresolved;
        Some(if open {
            self.theme.modified
        } else {
            self.theme.added
        })
    }

    fn head_of(&self, n: usize) -> Option<usize> {
        let head = Row::Merge(MergeRow::Head(n), false);
        self.rows.iter().position(|r| *r == head)
    }

    /// The conflict keys are for: the selected one, else the first in sight, else the next.
    fn current_conflict(&self) -> Option<usize> {
        let of = |r: usize| match self.rows.get(r)? {
            Row::Merge(row, _) => row.conflict(),
            _ => None,
        };
        let top = self.top();
        let seen = top..top + self.fits().max(1);
        let picked = self.picked.map(|p| p.1).filter(|r| seen.contains(r));
        picked
            .and_then(of)
            .or_else(|| seen.clone().find_map(of))
            .or_else(|| (seen.end..self.rows.len()).find_map(of))
            .or_else(|| self.merge().filter(|m| m.count() > 0).map(|_| 0))
    }

    pub(super) fn held_in_merge(&self) -> Option<Held> {
        self.merge()?;
        let conflict = self.current_conflict()?;
        let screen = self.screen_of(self.head_of(conflict)?);
        Some(Held { conflict, screen })
    }

    pub(super) fn hold_in_merge(&mut self, held: Held) {
        if let Some(row) = self.head_of(held.conflict) {
            self.scroll_to(row, held.screen);
            self.picked = Some((row, row));
        }
    }

    // ---- deciding ---------------------------------------------------------------------

    fn decide(&mut self, change: impl FnOnce(&mut Merge), cx: &mut Context<Self>) {
        self.rearrange(|v| {
            if let Some(l) = v.lines_mut() {
                change(&mut l.merge);
            }
        });
        cx.emit(DiffEvent::Decided);
        cx.notify();
    }

    fn choose_for(&mut self, n: usize, what: Resolution, cx: &mut Context<Self>) {
        if let Some(row) = self.head_of(n) {
            // One may have clicked on one that is not selected.
            self.picked = Some((row, row));
        }
        self.decide(|m| m.choose(n, what), cx);
    }

    #[cfg(test)]
    pub fn choose_first(&mut self, what: Resolution, cx: &mut Context<Self>) {
        self.choose_for(0, what, cx);
    }

    fn take_all(&mut self, side: Taken, cx: &mut Context<Self>) {
        self.decide(|m| m.choose_all(side), cx);
    }

    fn edit(&mut self, n: usize, cx: &mut Context<Self>) {
        if let Some(m) = self.merge() {
            cx.emit(DiffEvent::Edit(n, m.draft(n)));
        }
    }

    /// The editor for that, which only the window can make.
    pub fn begin_edit(
        &mut self,
        n: usize,
        editor: Entity<EditorView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&editor.focus_handle(cx), cx);
        let events = cx.subscribe_in(&editor, window, |this, _, e, window, cx| match e {
            EditorEvent::Save => this.end_edit(true, window, cx),
            EditorEvent::Close => this.end_edit(false, window, cx),
            _ => cx.notify(),
        });
        if let Some(l) = self.lines_mut() {
            l.edit = Some(Edit {
                n,
                editor,
                _events: events,
            });
        }
        // Above the editor, to be read while one writes.
        if let Some(row) = self.head_of(n) {
            self.picked = Some((row, row));
            self.scroll_to(row, self.theme.size.code_row);
        }
        cx.notify();
    }

    pub fn end_edit(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.lines_mut().and_then(|l| l.edit.take()) else {
            return;
        };
        window.focus(&self.focus, cx);
        if keep {
            let text = edit.editor.read(cx).rope().to_string();
            self.choose_for(edit.n, Resolution::Own(text), cx);
        }
        cx.notify();
    }

    pub(super) fn merge_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        if let Some(Clashed::Whole(f, _)) = &self.clash {
            let (path, both) = (f.path.clone(), f.clash.both() && !f.binary);
            match key {
                "w" if both => cx.emit(DiffEvent::MarkResolved(path)),
                "1" | "o" if !both => cx.emit(DiffEvent::Take(path, Taken::Ours)),
                "2" | "t" if !both => cx.emit(DiffEvent::Take(path, Taken::Theirs)),
                _ => return false,
            }
            return true;
        }
        if self.merge().is_none() {
            return false;
        }
        let Some(n) = self.current_conflict() else {
            return false;
        };
        let what = match key {
            "1" | "o" => Resolution::Ours,
            "2" | "t" => Resolution::Theirs,
            "b" if shift => Resolution::BothReversed,
            "3" | "b" => Resolution::Both,
            "x" => Resolution::Unresolved,
            "e" | "enter" => {
                self.edit(n, cx);
                return true;
            }
            "u" => {
                self.undo_choice(cx);
                return true;
            }
            "i" => {
                self.show_base(cx);
                return true;
            }
            "w" => {
                self.save(cx);
                return true;
            }
            _ => return false,
        };
        self.choose_for(n, what, cx);
        true
    }

    fn undo_choice(&mut self, cx: &mut Context<Self>) {
        self.decide(
            |m| {
                m.undo();
            },
            cx,
        );
    }

    fn show_base(&mut self, cx: &mut Context<Self>) {
        self.rearrange(|v| {
            if let Some(l) = v.lines_mut() {
                l.base = !l.base;
            }
        });
        cx.notify();
    }

    /// Writes the file. With every conflict decided it is resolved.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.merge() {
            cx.emit(DiffEvent::Resolve {
                path: m.path.clone(),
                text: m.text(),
                done: m.left() == 0,
            });
        }
    }

    // ---- drawing ----------------------------------------------------------------------

    fn side_color(&self, side: Taken) -> Hsla {
        match side {
            Taken::Ours => self.theme.steel,
            Taken::Theirs => self.theme.incoming(),
        }
    }

    fn merge_line(&self, line: &MergeLine, color: Hsla, strong: f32) -> Div {
        self.code(&line.text, &line.colors, &line.words, color.opacity(strong))
    }

    pub(super) fn merge_row(
        &self,
        line: gpui::Stateful<Div>,
        at: usize,
        row: MergeRow,
        second: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (t, Some(m)) = (self.theme, self.merge()) else {
            return line.into_any_element();
        };
        let pick = |d: gpui::Stateful<Div>| {
            d.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.picked = Some((at, at));
                    cx.notify();
                }),
            )
        };
        let side_line = |l: &MergeLine, side: Taken| {
            let color = self.side_color(side);
            let back = color.opacity(if l.changed { 0.16 } else { 0.05 });
            let text = self.merge_line(l, color, 0.3);
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .pl_4()
                .bg(back)
                .child(text)
        };
        match row {
            MergeRow::Text(i) => line
                .pl_4()
                .children(m.text_line(i).map(|l| self.merge_line(l, t.dim, 0.)))
                .into_any_element(),
            MergeRow::Pair(n, l, r) => {
                let half = |i: Option<usize>, side: Taken| {
                    let found = i.and_then(|i| m.line(n, side, i));
                    // As far in as the other half, or the two would not be as wide.
                    let none = || div().flex_1().min_w_0().h_full().pl_4().bg(t.hover);
                    found.map_or_else(none, |l| side_line(l, side))
                };
                pick(line)
                    .child(half(l, Taken::Ours))
                    .child(div().w(px(1.)).h_full().bg(t.edge))
                    .child(half(r, Taken::Theirs))
                    .into_any_element()
            }
            MergeRow::Line(n, side, i) => pick(line)
                .children(m.line(n, side, i).map(|l| side_line(l, side)))
                .into_any_element(),
            MergeRow::Base(n, i) => pick(line)
                .pl_4()
                .bg(t.hover)
                .children(m.base_line(n, i).map(|l| self.merge_line(l, t.dim, 0.)))
                .into_any_element(),
            MergeRow::BaseHead(_) => in_words(pick(line), t)
                .px_4()
                .bg(t.hover)
                .text_color(t.dim)
                .child("Before, on both sides")
                .into_any_element(),
            MergeRow::Result(n, i) => {
                let found = m.result(n).nth(i);
                let whose = found.and_then(|(side, _)| side);
                let color = whose.map_or(t.added, |s| self.side_color(s));
                pick(line)
                    .bg(color.opacity(0.07))
                    .child(div().flex_none().w(px(3.)).h_full().bg(color))
                    .child(div().flex_none().w(px(13.)))
                    .children(found.map(|(_, l)| self.merge_line(l, t.dim, 0.)))
                    .into_any_element()
            }
            MergeRow::Nothing(_) => in_words(pick(line), t)
                .px_4()
                .text_color(t.dim)
                .child("These lines are gone")
                .into_any_element(),
            MergeRow::Head(n) => {
                self.tall(pick(line), second, self.conflict_head(m, n, second, cx))
            }
            MergeRow::Sides(n) => {
                let side = |side| self.side_head(m, n, side, second, cx);
                let both = div()
                    .flex()
                    .size_full()
                    .child(side(Taken::Ours))
                    .child(div().w(px(1.)).h_full().bg(t.edge))
                    .child(side(Taken::Theirs));
                self.tall(pick(line), second, both)
            }
            MergeRow::Side(n, side) => {
                let head = self.side_head(m, n, side, second, cx);
                self.tall(pick(line), second, div().flex().size_full().child(head))
            }
        }
    }

    /// What is as high as two rows: each of them shows its half.
    fn tall(&self, line: gpui::Stateful<Div>, second: bool, what: Div) -> AnyElement {
        let row = self.theme.size.code_row;
        in_words(line, self.theme)
            .relative()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(if second { -row } else { 0. }))
                    .w_full()
                    .h(px(row * 2.))
                    .child(what),
            )
            .into_any_element()
    }

    fn small(
        &self,
        id: &'static str,
        n: usize,
        second: bool,
        label: impl Into<SharedString>,
    ) -> gpui::Stateful<Div> {
        let t = self.theme;
        let high = (t.size.code_row * 2. - 10.).min(t.size.button);
        button((id, n * 2 + usize::from(second)), label, false, t)
            .h(px(high))
            .bg(t.plate)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    fn conflict_head(&self, m: &Merge, n: usize, second: bool, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let says = m.says(n);
        let open = says.is_none();
        let current = self.picked.is_some() && self.current_conflict() == Some(n);
        let color = if open { t.modified } else { t.added };
        let title = match says {
            None => format!("Conflict {} of {}", n + 1, m.count()),
            Some(says) => format!("Conflict {}: {says}", n + 1),
        };
        let choose = |id, label: &'static str, says, key, what: Resolution| {
            self.small(id, n, second, label)
                .tooltip(tip(says, key, t))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_for(n, what.clone(), cx);
                }))
        };
        div()
            .flex()
            .items_center()
            .size_full()
            .gap_2()
            .pl_4()
            .pr_2()
            .bg(color.opacity(if current { 0.2 } else { 0.1 }))
            .child(icon(if open { "warning" } else { "check" }, color))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().flex_1())
            .when(open, |d| {
                let says = "First the lines on the left, then those on the right. With shift: the \
                            other way round";
                d.child(choose("both", "Take both", says, "3", Resolution::Both))
            })
            .when(!open, |d| {
                let says = "Choose again";
                d.child(choose("again", "Change", says, "X", Resolution::Unresolved))
            })
            .child(
                self.small("edit", n, second, "Edit…")
                    .tooltip(tip("Write what comes of it yourself", "E", t))
                    .on_click(cx.listener(move |this, _, _, cx| this.edit(n, cx))),
            )
    }

    fn side_head(&self, m: &Merge, n: usize, side: Taken, second: bool, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let color = self.side_color(side);
        let (id, key) = match side {
            Taken::Ours => ("ours", "1"),
            Taken::Theirs => ("theirs", "2"),
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h_full()
            .gap_2()
            .pl_4()
            .pr_2()
            .bg(color.opacity(0.1))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(m.names.name(side).to_string()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(m.names.role(side)),
            )
            .child(div().flex_1())
            .child(
                self.small(id, n, second, "Take this")
                    .debug_selector(move || format!("take-{id}-{n}"))
                    .tooltip(tip(
                        format!("Keep the lines of {}", m.names.name(side)),
                        key,
                        t,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_for(n, side_of(side), cx);
                    })),
            )
    }

    /// Below the file's name: how far it is, and what can be done with the file as a whole.
    pub(super) fn merge_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let t = self.theme;
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .min_h(px(t.size.head))
            .py_1()
            .pl_4()
            .pr_2()
            .border_b_1()
            .border_color(t.line);
        let word = |text: String| div().min_w_0().flex_1().child(text);
        Some(match self.clash.as_ref()? {
            Clashed::Lines(l) => self.lines_bar(l, bar, cx),
            Clashed::Whole(f, _) => {
                let take = |id: &'static str, label: String, main: bool, side: Taken| {
                    let path = f.path.clone();
                    let key = if side == Taken::Ours { "1" } else { "2" };
                    button(id, label, main, t)
                        .tooltip(tip("And go on to the next file", key, t))
                        .debug_selector(move || id.into())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(DiffEvent::Take(path.clone(), side));
                        }))
                };
                let bar = bar.child(word(about_whole(f)));
                if f.clash.both() && !f.binary {
                    let (path, again) = (f.path.clone(), f.path.clone());
                    return Some(
                        bar.child(
                            button("back", "Bring the conflicts back", false, t).on_click(
                                cx.listener(move |_, _, _, cx| {
                                    cx.emit(DiffEvent::Unresolve(again.clone()));
                                }),
                            ),
                        )
                        .child(
                            button("resolved", "Mark resolved", true, t)
                                .tooltip(tip("And go on to the next file", "W", t))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(DiffEvent::MarkResolved(path.clone()));
                                })),
                        ),
                    );
                }
                let label = |side: Taken| match (f.clash.has(side), f.clash.both()) {
                    (true, true) => format!("Take it from {}", f.names.name(side)),
                    (true, false) => "Keep the file".into(),
                    (false, _) => "Delete the file".into(),
                };
                if !f.clash.has(Taken::Ours) && !f.clash.has(Taken::Theirs) {
                    return Some(bar.child(take(
                        "take-ours",
                        label(Taken::Ours),
                        true,
                        Taken::Ours,
                    )));
                }
                bar.child(take("take-ours", label(Taken::Ours), false, Taken::Ours))
                    .child(take(
                        "take-theirs",
                        label(Taken::Theirs),
                        false,
                        Taken::Theirs,
                    ))
            }
            Clashed::Resolved => {
                let DiffTarget::Conflicts(path) = &self.target else {
                    return None;
                };
                let path = path.clone();
                bar.child(icon("check", t.added))
                    .child(word("Resolved, and staged for the commit.".into()))
                    .child(
                        button("back", "Bring the conflicts back", false, t)
                            .debug_selector(|| "conflicts-back".into())
                            .tooltip(tip("Begin again with this file", "", t))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(DiffEvent::Unresolve(path.clone()));
                            })),
                    )
            }
        })
    }

    fn lines_bar(&self, l: &Lines, bar: Div, cx: &Context<Self>) -> Div {
        let (t, m) = (self.theme, &l.merge);
        let (left, all) = (m.left(), m.count());
        let says = match (left, all) {
            (0, _) => "Every conflict is decided".to_string(),
            (1, 1) => "1 conflict to decide".into(),
            (n, all) if n == all => format!("{n} conflicts to decide"),
            (n, all) => format!("{n} of {all} conflicts to decide"),
        };
        let roomy = self.width > 70. * t.size.text;
        let all_of = |id: &'static str, side: Taken| {
            let name = m.names.name(side).to_string();
            let says = format!("Take {name} in every conflict of this file");
            button(id, "", false, t)
                .max_w(px(200.))
                .tooltip(tip(says, "", t))
                .child(
                    div()
                        .flex_none()
                        .size(px(8.))
                        .rounded_full()
                        .bg(self.side_color(side)),
                )
                .child(div().min_w_0().truncate().child(format!("All from {name}")))
                .on_click(cx.listener(move |this, _, _, cx| this.take_all(side, cx)))
        };
        let path = m.path.clone();
        let help = match roomy {
            true => icon_label("help", "agent", "Ask an agent", t),
            false => tool_button("help", "agent", t),
        };
        bar.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(if left == 0 { t.added } else { t.text })
                .child(says),
        )
        .when(m.can_undo(), |d| {
            d.child(
                tool_button("undo", "undo", t)
                    .tooltip(tip("Take the last choice back", "U", t))
                    .on_click(cx.listener(|this, _, _, cx| this.undo_choice(cx))),
            )
        })
        .when(m.has_base() && left > 0, |d| {
            let says = "What these lines were before both sides changed them";
            let b = match roomy {
                true => icon_label("base", "history", "Before", t),
                false => tool_button("base", "history", t),
            };
            d.child(
                b.when(l.base, |d| d.bg(t.active))
                    .tooltip(tip(says, "I", t))
                    .on_click(cx.listener(|this, _, _, cx| this.show_base(cx))),
            )
        })
        .when(left > 0, |d| {
            d.child(
                help.tooltip(tip("Have an agent resolve this file", "", t))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DiffEvent::Help(path.clone()));
                    })),
            )
            .when(roomy, |d| {
                d.child(all_of("all-ours", Taken::Ours))
                    .child(all_of("all-theirs", Taken::Theirs))
            })
        })
        .when(left > 0 && m.is_touched(), |d| {
            d.child(
                button("save", "Save for now", false, t)
                    .tooltip(tip("The others stay in conflict", "W", t))
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
        })
        .when(left == 0, |d| {
            d.child(
                button("save", "Mark resolved", true, t)
                    .debug_selector(|| "mark-resolved".into())
                    .tooltip(tip("Save it, and go on to the next file", "W", t))
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
        })
    }

    pub(super) fn draw_editing(&self, cx: &Context<Self>) -> Option<Div> {
        let (t, m) = (self.theme, self.merge()?);
        let edit = self.lines()?.edit.as_ref()?;
        let lines = edit.editor.read(cx).rope().len_lines() as f32;
        let high = (lines + 3.) * t.size.code_row + t.size.head;
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(t.size.head))
            .pl_4()
            .pr_2()
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(match m.count() {
                        1 => "What comes of this conflict".to_string(),
                        _ => format!("What comes of conflict {}", edit.n + 1),
                    }),
            )
            .child(
                button("cancel-edit", "Cancel", false, t)
                    .on_click(cx.listener(|this, _, window, cx| this.end_edit(false, window, cx))),
            )
            .child(
                button("use-edit", "Use this", true, t)
                    .debug_selector(|| "use-edit".into())
                    .tooltip(tip("Put it in the file's place", "⌘S", t))
                    .on_click(cx.listener(|this, _, window, cx| this.end_edit(true, window, cx))),
            );
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .h(px(high.max(8. * t.size.code_row)))
                .max_h(gpui::relative(EDITED))
                .border_t_1()
                .border_color(t.edge)
                .bg(t.plate)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(head)
                .child(div().flex_1().min_h_0().child(edit.editor.clone())),
        )
    }

    /// ⌘S and ⌘Z, which elsewhere are about the file in an editor.
    pub(super) fn on_save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        match self.is_editing() {
            true => self.end_edit(true, window, cx),
            false if self.merge().is_some() => self.save(cx),
            false => cx.propagate(),
        }
    }

    pub(super) fn on_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        match self.merge().is_some() && !self.is_editing() {
            true => self.undo_choice(cx),
            false => cx.propagate(),
        }
    }
}

fn in_words(d: gpui::Stateful<Div>, t: Theme) -> gpui::Stateful<Div> {
    d.font_family(".SystemUIFont").text_size(px(t.size.text))
}
