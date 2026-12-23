//! A diff in a tab: one file's changes, a commit, or a conflicted file to resolve. Hunks and
//! selected lines can be staged, unstaged or thrown away.

use std::ops::Range;

use gpui::{
    AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable, HighlightStyle, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollEvent,
    ScrollStrategy, SharedString, StyledText, UniformListScrollHandle, Window, div, point,
    prelude::*, px, uniform_list,
};
use hefest_core::DiffTarget;
use hefest_core::model::git::{FileDiffView, PickedLine, short};
use hefest_diff::{FileDiff, FilePatch, FileStatus, LineKind, Resolution, Segment};
use hefest_editor::Hl;

use crate::chrome::lines_label;
use crate::theme::Theme;
use crate::ui::{button, chip, icon, icon_button, tip};

/// Larger diffs are shown without syntax colors.
const MAX_COLORED: usize = 3000;

pub enum Content {
    Loading,
    File(FileDiffView),
    Commit {
        message: String,
        files: Vec<FilePatch>,
    },
    /// The conflicted file's text.
    Conflicts(String),
    Error(String),
}

pub enum DiffEvent {
    Stage(String, Vec<PickedLine>),
    Unstage(String, Vec<PickedLine>),
    Discard(String, Vec<PickedLine>),
    /// The file with the conflicts decided so far; `done`: all of them.
    Resolve {
        path: String,
        text: String,
        done: bool,
    },
    /// Say something about these lines to an agent. `about` begins with `@` and the path.
    Comment {
        about: String,
        label: String,
        at: Point<Pixels>,
    },
    /// Go to the file, at a 0-based line.
    Open(String, usize),
}

type Colors = Vec<(Range<usize>, Hl)>;

struct File {
    path: String,
    title: String,
    binary: bool,
    diff: FileDiff,
    /// Per hunk and line: the words that changed, and syntax colors.
    words: Vec<Vec<Vec<Range<usize>>>>,
    colors: Vec<Vec<Colors>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Message(usize),
    File(usize),
    Hunk(usize, usize),
    Line(usize, usize, usize),
    Pair(usize, usize, Option<usize>, Option<usize>),
    Text(usize),
    Choose(usize),
    /// A line of conflict `.0`: `.1` is ours (0), the common ancestor (1) or theirs (2).
    Part(usize, u8, usize),
}

pub struct DiffView {
    pub target: DiffTarget,
    files: Vec<File>,
    message: Vec<String>,
    segments: Vec<Segment>,
    choices: Vec<Resolution>,
    /// Lines of the conflict view, by row.
    texts: Vec<String>,
    note: Option<String>,
    rows: Vec<Row>,
    split: bool,
    /// Selected rows; the second one moves.
    picked: Option<(usize, usize)>,
    dragging: bool,
    left: f32,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    theme: Theme,
}

impl EventEmitter<DiffEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Syntax colors for each line of a hunk, reading its old and new side as code.
fn colors(path: &str, hunk: &hefest_diff::Hunk) -> Vec<Colors> {
    let mut out = vec![Vec::new(); hunk.lines.len()];
    for old in [true, false] {
        let mut text = String::new();
        let mut starts = Vec::new();
        for (i, l) in hunk.lines.iter().enumerate() {
            let skip = if old {
                LineKind::Added
            } else {
                LineKind::Removed
            };
            if l.kind != skip {
                starts.push((text.len(), i));
                text.push_str(l.text());
                text.push('\n');
            }
        }
        for s in hefest_editor::syntax::highlight_text(std::path::Path::new(path), &text) {
            let mut n = starts.partition_point(|(at, _)| *at <= s.start).max(1) - 1;
            while let Some((at, i)) = starts.get(n).filter(|(at, _)| *at < s.end) {
                let len = hunk.lines[*i].text().len();
                let range = s.start.saturating_sub(*at)..(s.end - at).min(len);
                // Context lines are on both sides; the new one wins.
                let wanted = !old || hunk.lines[*i].kind == LineKind::Removed;
                if wanted && !range.is_empty() {
                    out[*i].push((range, s.hl));
                }
                n += 1;
            }
        }
    }
    out
}

impl File {
    fn new(path: String, title: String, binary: bool, diff: FileDiff) -> Self {
        let size: usize = diff.hunks.iter().map(|h| h.lines.len()).sum();
        let words = diff
            .hunks
            .iter()
            .map(|h| {
                let mut w = vec![Vec::new(); h.lines.len()];
                for (l, r) in h.side_by_side() {
                    if let (Some(l), Some(r)) = (l, r)
                        && l != r
                    {
                        let (a, b) = hefest_diff::word_diff(h.lines[l].text(), h.lines[r].text());
                        w[l] = a;
                        w[r] = b;
                    }
                }
                w
            })
            .collect();
        let colors = diff
            .hunks
            .iter()
            .map(|h| {
                if size > MAX_COLORED {
                    vec![Vec::new(); h.lines.len()]
                } else {
                    colors(&path, h)
                }
            })
            .collect();
        Self {
            path,
            title,
            binary,
            diff,
            words,
            colors,
        }
    }
}

impl DiffView {
    pub fn new(target: DiffTarget, theme: Theme, cx: &mut Context<Self>) -> Self {
        Self {
            target,
            files: Vec::new(),
            message: Vec::new(),
            segments: Vec::new(),
            choices: Vec::new(),
            texts: Vec::new(),
            note: None,
            rows: Vec::new(),
            split: false,
            picked: None,
            dragging: false,
            left: 0.,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Shows another diff in this tab, from its top.
    pub fn aim(&mut self, target: DiffTarget, cx: &mut Context<Self>) {
        if self.target != target {
            self.target = target;
            self.segments.clear();
            self.choices.clear();
            self.left = 0.;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }

    pub fn title(&self) -> String {
        let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
        match &self.target {
            DiffTarget::File { path, staged: true } => format!("{} (staged)", name(path)),
            DiffTarget::File { path, .. } => format!("{} (changes)", name(path)),
            DiffTarget::Commit(oid) => format!("Commit {}", short(oid)),
            DiffTarget::Conflicts(path) => format!("{} (conflicts)", name(path)),
        }
    }

    pub fn show(&mut self, content: Content, cx: &mut Context<Self>) {
        self.files.clear();
        self.message.clear();
        self.note = None;
        self.picked = None;
        match content {
            Content::Loading => self.note = Some("Loading…".into()),
            Content::Error(e) => self.note = Some(e),
            Content::File(v) => {
                if v.diff.is_empty() && !v.binary {
                    self.note = Some("No changes here any more".into());
                }
                let title = v.path.clone();
                self.files.push(File::new(v.path, title, v.binary, v.diff));
            }
            Content::Commit { message, files } => {
                self.message = message.lines().map(String::from).collect();
                self.message.push(String::new());
                for f in files {
                    let title = match f.status {
                        FileStatus::Renamed => format!("{} → {}", f.old_path, f.new_path),
                        FileStatus::Deleted => format!("{} (deleted)", f.old_path),
                        FileStatus::Added => format!("{} (new)", f.new_path),
                        _ => f.path().to_string(),
                    };
                    self.files
                        .push(File::new(f.path().to_string(), title, f.binary, f.diff));
                }
            }
            Content::Conflicts(text) => match hefest_diff::parse_conflicts(&text) {
                Some(segments) => {
                    let n = segments
                        .iter()
                        .filter(|s| matches!(s, Segment::Conflict(_)))
                        .count();
                    self.segments = segments;
                    self.choices = vec![Resolution::Unresolved; n];
                }
                None => {
                    self.note = Some(
                        "No conflicts are left in this file. Stage it to mark it resolved.".into(),
                    );
                }
            },
        }
        self.lay_out();
        cx.notify();
    }

    fn lay_out(&mut self) {
        let mut rows: Vec<Row> = (0..self.message.len()).map(Row::Message).collect();
        let commit = matches!(self.target, DiffTarget::Commit(_));
        for (f, file) in self.files.iter().enumerate() {
            if commit {
                rows.push(Row::File(f));
            }
            for (h, hunk) in file.diff.hunks.iter().enumerate() {
                rows.push(Row::Hunk(f, h));
                if self.split {
                    let pairs = hunk.side_by_side().into_iter();
                    rows.extend(pairs.map(|(l, r)| Row::Pair(f, h, l, r)));
                } else {
                    rows.extend((0..hunk.lines.len()).map(|i| Row::Line(f, h, i)));
                }
            }
        }
        self.texts.clear();
        let mut n = 0;
        for s in &self.segments {
            match s {
                Segment::Text(t) => {
                    for l in t.lines() {
                        rows.push(Row::Text(self.texts.len()));
                        self.texts.push(l.to_string());
                    }
                }
                Segment::Conflict(c) => {
                    rows.push(Row::Choose(n));
                    let base = c.base.as_deref().unwrap_or("");
                    for (side, text) in [(0, c.ours.as_str()), (1, base), (2, &c.theirs)] {
                        for l in text.lines() {
                            rows.push(Row::Part(n, side, self.texts.len()));
                            self.texts.push(l.to_string());
                        }
                    }
                    n += 1;
                }
            }
        }
        self.rows = rows;
    }

    fn lines_of(&self, row: usize) -> Vec<(usize, usize, usize)> {
        match self.rows.get(row) {
            Some(&Row::Line(f, h, i)) => vec![(f, h, i)],
            Some(&Row::Pair(f, h, l, r)) => {
                let mut v: Vec<_> = l.into_iter().chain(r).map(|i| (f, h, i)).collect();
                v.dedup();
                v
            }
            _ => vec![],
        }
    }

    fn picked_rows(&self) -> Range<usize> {
        self.picked.map_or(0..0, |(a, b)| a.min(b)..a.max(b) + 1)
    }

    /// The changed lines among `lines`, as git operations want them.
    fn changed(&self, lines: impl Iterator<Item = (usize, usize, usize)>) -> Vec<PickedLine> {
        lines
            .filter_map(|(f, h, i)| {
                let l = &self.files[f].diff.hunks[h].lines[i];
                let (added, line) = match l.kind {
                    LineKind::Context => return None,
                    LineKind::Added => (true, l.new?),
                    LineKind::Removed => (false, l.old?),
                };
                Some(PickedLine {
                    added,
                    line,
                    text: l.text().to_string(),
                })
            })
            .collect()
    }

    /// The selected changed lines, else the whole hunk.
    fn chosen(&self, f: usize, h: usize) -> (Vec<PickedLine>, bool) {
        let picked = self.changed(self.picked_rows().flat_map(|r| self.lines_of(r)));
        if picked.is_empty() {
            let n = self.files[f].diff.hunks[h].lines.len();
            (self.changed((0..n).map(|i| (f, h, i))), false)
        } else {
            (picked, true)
        }
    }

    /// Where the row with this number starts.
    fn below(&self, row: usize) -> Point<Pixels> {
        let list = &self.scroll.0.borrow().base_handle;
        let (area, moved) = (list.bounds(), list.offset());
        let y = area.top() + moved.y + px(row as f32 * self.theme.size.code_row + 4.);
        point(
            area.left() + px(90.),
            y.clamp(area.top(), area.bottom().max(area.top())),
        )
    }

    /// Asks for a comment on the selected lines.
    pub fn comment(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let picked = self.picked_rows().flat_map(|r| self.lines_of(r));
        let picked: Vec<_> = picked.collect();
        // One comment is about one file.
        let Some(&(f, ..)) = picked.first() else {
            return;
        };
        let lines = |new: bool| {
            let of = picked.iter().filter(|p| p.0 == f).filter_map(|&(f, h, i)| {
                let l = &self.files[f].diff.hunks[h].lines[i];
                if new { l.new } else { l.old }
            });
            let of: Vec<u32> = of.collect();
            Some((*of.iter().min()? as usize, *of.iter().max()? as usize))
        };
        let path = &self.files[f].path;
        let (mut about, label) = match (lines(true), lines(false)) {
            (Some((a, b)), _) if a == b => (format!("@{path}#L{a}"), lines_label(a, b)),
            (Some((a, b)), _) => (format!("@{path}#L{a}-{b}"), lines_label(a, b)),
            (None, Some((a, b))) => {
                let label = format!("Removed, {}", lines_label(a, b).to_lowercase());
                (format!("@{path} ({})", label.to_lowercase()), label)
            }
            _ => return,
        };
        if let DiffTarget::Commit(oid) = &self.target {
            about += &format!(" (as of commit {})", short(oid));
        }
        let at = at.unwrap_or_else(|| self.below(self.picked_rows().end));
        cx.emit(DiffEvent::Comment { about, label, at });
    }

    fn act(&mut self, f: usize, h: usize, discard: bool, cx: &mut Context<Self>) {
        let DiffTarget::File { path, staged } = &self.target else {
            return;
        };
        let (path, lines) = (path.clone(), self.chosen(f, h).0);
        cx.emit(match (staged, discard) {
            (true, _) => DiffEvent::Unstage(path, lines),
            (false, true) => DiffEvent::Discard(path, lines),
            (false, false) => DiffEvent::Stage(path, lines),
        });
    }

    /// Scrolls to the next or previous hunk or conflict.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let top = self.scroll.0.borrow().base_handle.logical_scroll_top().0;
        let stop = |i: &usize| matches!(self.rows[*i], Row::Hunk(..) | Row::Choose(_));
        let at = self.picked.map_or(top, |p| p.1);
        let to = if forward {
            (at + 1..self.rows.len()).find(stop)
        } else {
            (0..at.min(self.rows.len())).rev().find(stop)
        };
        if let Some(i) = to {
            self.picked = Some((i, i));
            self.scroll.scroll_to_item(i, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        if m.platform || m.control {
            return;
        }
        let hunk = self.picked.and_then(|(_, r)| match self.rows.get(r) {
            Some(Row::Hunk(f, h) | Row::Line(f, h, _) | Row::Pair(f, h, ..)) => Some((*f, *h)),
            _ => None,
        });
        let staged = matches!(self.target, DiffTarget::File { staged: true, .. });
        match e.keystroke.key.as_str() {
            "n" => self.step(!m.shift, cx),
            "v" => self.toggle_split(cx),
            "c" => self.comment(None, cx),
            key @ ("up" | "down") => {
                let (anchor, head) = self.picked.unwrap_or((0, 0));
                let last = self.rows.len().saturating_sub(1);
                let head = if key == "up" {
                    head.saturating_sub(1)
                } else {
                    (head + 1).min(last)
                };
                self.picked = Some((if m.shift { anchor } else { head }, head));
                self.scroll.scroll_to_item(head, ScrollStrategy::Nearest);
                cx.notify();
            }
            "escape" => {
                self.picked = None;
                cx.notify();
            }
            key @ ("s" | "u" | "d") => {
                let fits = (key == "u") == staged;
                if let Some((f, h)) = hunk.filter(|_| fits) {
                    self.act(f, h, key == "d", cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn toggle_split(&mut self, cx: &mut Context<Self>) {
        self.split = !self.split;
        self.picked = None;
        self.lay_out();
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let DiffTarget::Conflicts(path) = &self.target {
            cx.emit(DiffEvent::Resolve {
                path: path.clone(),
                text: hefest_diff::resolve(&self.segments, &self.choices),
                done: self.choices.iter().all(|c| *c != Resolution::Unresolved),
            });
        }
    }

    fn code(&self, text: &str, colors: &Colors, words: &[Range<usize>], word: Hsla) -> Div {
        let t = self.theme;
        let mut out = String::with_capacity(text.len());
        let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        for (i, c) in text.char_indices().take(2000) {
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

    fn diff_line(&self, f: usize, h: usize, i: usize, numbers: &[Option<u32>]) -> Div {
        let t = self.theme;
        let line = &self.files[f].diff.hunks[h].lines[i];
        let (sign, color) = match line.kind {
            LineKind::Context => (" ", None),
            LineKind::Added => ("+", Some(t.added)),
            LineKind::Removed => ("−", Some(t.removed)),
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when_some(color, |d, c| d.bg(c.opacity(0.11)))
            .children(numbers.iter().map(|n| {
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(40.))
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
                line.text(),
                &self.files[f].colors[h][i],
                &self.files[f].words[h][i],
                color.unwrap_or(t.dim).opacity(0.28),
            ))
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
            Row::File(f) => {
                let file = &self.files[f];
                let path = file.path.clone();
                ui(line)
                    .px_4()
                    .gap_2()
                    .bg(t.active)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .hover(|d| d.text_color(t.steel))
                    .child(file.title.clone())
                    .child(self.counts(&file.diff))
                    .when(file.binary, |d| d.child(chip("binary", t.dim, t)))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DiffEvent::Open(path.clone(), 0));
                    }))
                    .into_any_element()
            }
            Row::Hunk(f, h) => {
                let hunk = &self.files[f].diff.hunks[h];
                let (path, to) = (self.files[f].path.clone(), hunk.new_start as usize);
                let staged = match &self.target {
                    DiffTarget::File { staged, .. } => Some(*staged),
                    _ => None,
                };
                let some = !self
                    .changed(self.picked_rows().flat_map(|r| self.lines_of(r)))
                    .is_empty();
                let what = if some { "selected lines" } else { "hunk" };
                let small = |id: &'static str,
                             label: String,
                             discard: bool,
                             cx: &mut Context<Self>| {
                    button((id, at), label, false, t)
                        .h(px(18.))
                        .px_2()
                        .text_size(px(t.size.small))
                        .on_click(cx.listener(move |this, _, _, cx| this.act(f, h, discard, cx)))
                };
                ui(line)
                    .px_4()
                    .gap_2()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .bg(t.steel.opacity(0.09))
                    .child(
                        div()
                            .id(("line", at))
                            .hover(|d| d.text_color(t.steel))
                            .child(format!(
                                "Line {}",
                                hunk.new_start + u32::from(hunk.new_len > 0)
                            ))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(DiffEvent::Open(path.clone(), to));
                            })),
                    )
                    .child(div().flex_1())
                    .when_some(staged, |d, staged| {
                        if staged {
                            d.child(small("unstage", format!("Unstage {what}"), false, cx))
                        } else {
                            d.child(small("discard", format!("Discard {what}"), true, cx))
                                .child(small("stage", format!("Stage {what}"), false, cx))
                        }
                    })
                    .into_any_element()
            }
            Row::Line(f, h, i) => {
                let l = &self.files[f].diff.hunks[h].lines[i];
                self.selectable(
                    line,
                    at,
                    |d| d.child(self.diff_line(f, h, i, &[l.old, l.new])),
                    cx,
                )
                .into_any_element()
            }
            Row::Pair(f, h, l, r) => {
                let side = |i: Option<usize>, old: bool| match i {
                    Some(i) => {
                        let l = &self.files[f].diff.hunks[h].lines[i];
                        self.diff_line(f, h, i, &[if old { l.old } else { l.new }])
                    }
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

    fn counts(&self, d: &FileDiff) -> Div {
        let t = self.theme;
        div()
            .flex()
            .gap_1p5()
            .text_size(px(t.size.small))
            .child(div().text_color(t.added).child(format!("+{}", d.added)))
            .child(div().text_color(t.removed).child(format!("−{}", d.removed)))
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
            DiffTarget::Conflicts(path) => (path.clone(), "conflicts"),
        };
        let path = match &self.target {
            DiffTarget::File { path, .. } | DiffTarget::Conflicts(path) => Some(path.clone()),
            DiffTarget::Commit(_) => None,
        };
        let left = self
            .choices
            .iter()
            .filter(|c| **c == Resolution::Unresolved)
            .count();
        let conflicts = !self.choices.is_empty();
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
                    .when(!label.is_empty(), |d| d.child(chip(label, t.steel, t)))
                    .when(matches!(self.target, DiffTarget::File { .. }), |d| {
                        d.children(self.files.first().map(|f| self.counts(&f.diff)))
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
                    .children(path.map(|p| {
                        icon_button("open", "edit", t)
                            .tooltip(tip("Open the file", "", t))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(DiffEvent::Open(p.clone(), 0));
                            }))
                    }))
                    .when(!conflicts, |d| {
                        d.child(
                            icon_button("previous", "up", t)
                                .tooltip(tip("Previous change", "⇧N", t))
                                .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
                        )
                        .child(
                            icon_button("next", "pull", t)
                                .tooltip(tip("Next change", "N", t))
                                .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
                        )
                        .child(
                            icon_button("side-by-side", "split", t)
                                .when(self.split, |d| d.bg(t.active))
                                .tooltip(tip("Side by side", "V", t))
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_split(cx))),
                        )
                    }),
            )
            .children(
                self.note
                    .clone()
                    .map(|n| div().p_4().text_color(t.dim).child(n)),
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
                .pb_4()
                .font_family(t.size.mono)
                .text_size(px(t.size.code)),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                let d = e.delta.pixel_delta(px(this.theme.size.code_row));
                if d.x.abs() > d.y.abs() {
                    this.left = (this.left - f32::from(d.x)).clamp(0., 4000.);
                    cx.notify();
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn hunks_keep_their_own_syntax_colors() {
        let diff = hefest_diff::diff("fn a() {}\nlet x = 1;\n", "fn a() {}\nlet y = \"s\";\n", 3);
        let c = colors("a.rs", &diff.hunks[0]);
        let has = |i: usize, text: &str, hl: Hl| {
            let line = diff.hunks[0].lines[i].text();
            c[i].iter()
                .any(|(r, h)| *h == hl && &line[r.clone()] == text)
        };
        assert!(has(0, "fn", Hl::Keyword));
        assert_eq!(diff.hunks[0].lines[1].kind, LineKind::Removed);
        assert!(has(1, "1", Hl::Number) || has(1, "1", Hl::Constant));
        assert!(has(2, "\"s\"", Hl::String));
    }

    #[gpui::test]
    fn comments_name_the_file_and_its_lines(cx: &mut gpui::TestAppContext) {
        let target = DiffTarget::File {
            path: "src/a.rs".into(),
            staged: false,
        };
        let (view, cx) = cx.add_window_view(|_, cx| DiffView::new(target, Theme::dark(), cx));
        let said = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = said.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, e, _| {
                if let DiffEvent::Comment { about, label, .. } = e {
                    heard.borrow_mut().push((about.clone(), label.clone()));
                }
            })
            .detach();
        });
        let file = FileDiffView {
            path: "src/a.rs".into(),
            side: hefest_core::model::git::Side::Unstaged,
            diff: hefest_diff::diff("one\ntwo\nthree\n", "one\n2\nand\nthree\n", 3),
            binary: false,
            crlf_worktree: false,
        };
        view.update(cx, |v, cx| v.show(Content::File(file), cx));
        cx.run_until_parked();
        // Rows: the hunk, `one`, `-two`, `+2`, `+and`, `three`.
        let area = view.read_with(cx, |v, _| v.scroll.0.borrow().base_handle.bounds());
        let end = |row: f32| {
            point(
                area.right() - px(20.),
                area.top() + px((row + 0.5) * Theme::dark().size.code_row),
            )
        };
        cx.simulate_mouse_move(end(3.), None, gpui::Modifiers::default());
        cx.simulate_click(end(3.), gpui::Modifiers::default());
        view.update(cx, |v, cx| {
            v.picked = Some((4, 3));
            v.comment(None, cx);
            v.picked = Some((2, 2));
            v.comment(None, cx);
            v.picked = None;
            v.comment(None, cx);
        });
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            *said.borrow(),
            [
                s("@src/a.rs#L2", "Line 2"),
                s("@src/a.rs#L2-3", "Lines 2–3"),
                s("@src/a.rs (removed, line 2)", "Removed, line 2"),
            ]
        );
    }
}
