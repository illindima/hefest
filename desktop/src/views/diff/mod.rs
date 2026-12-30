//! A diff in a tab: one file's changes, a commit, or a conflicted file to resolve. Side by
//! side where it fits, with the unchanged lines away from any change folded until they are
//! asked for. Hunks and selected lines can be staged, unstaged or thrown away.

mod draw;
mod merge;
mod place;

use std::ops::Range;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, Div, EventEmitter, FocusHandle, Focusable,
    HighlightStyle, HitboxBehavior, Hsla, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollEvent, ScrollStrategy, SharedString, StyledText,
    UniformListScrollHandle, Window, canvas, div, fill, point, prelude::*, px, size, uniform_list,
};
use hefest_core::DiffTarget;
use hefest_core::config::{DiffConfig, DiffLayout};
use hefest_core::model::files::{Places, folder_name};
use hefest_core::model::git::{PickedLine, Taken, short};
use hefest_diff::{FileStatus, LineKind, Resolution};
use hefest_editor::Hl;
use hefest_editor::merge::{InMerge, MergeRow};
use hefest_editor::review::{Review, ReviewFile, ReviewRow, Show};

use crate::base::actions::Copy as CopyText;
use crate::base::theme::Theme;
use crate::base::ui::lines_label;
use crate::base::ui::{button, chip, icon, tip, tool_button};
use crate::base::wheel::Turns;
use crate::views::editor::zoom_action;
use merge::Clashed;

/// Rows kept above a change that is jumped to: the lines that lead to it.
const LEAD: usize = 5;
/// The strip along the right edge that shows where the changes are.
const STRIP: f32 = 12.;

pub enum Content {
    Loading,
    File(Box<ReviewFile>),
    Commit {
        message: String,
        files: Vec<ReviewFile>,
    },
    Conflicts(InMerge),
    /// The file was in conflict, and is not any more.
    Resolved,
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
    /// Something was decided that is not in the file yet.
    Decided,
    /// Take a side of the file as a whole.
    Take(String, Taken),
    /// It is right as it is.
    MarkResolved(String),
    /// Bring its conflicts back.
    Unresolve(String),
    /// Edit what comes of a conflict: its number, and what to begin with.
    Edit(usize, String),
    /// Have an agent resolve the file.
    Help(String),
    /// Stage all of the file, or take all of it out again.
    Whole {
        path: String,
        stage: bool,
    },
    /// Say something about these lines to an agent. `about` begins with `@` and the path.
    Comment {
        about: String,
        label: String,
        at: Point<Pixels>,
    },
    /// Go to the file, at a 0-based line.
    Open(String, usize),
    /// Show the next (or previous) changed file here.
    Next {
        forward: bool,
        land: Land,
    },
    /// How changes are to be shown from now on.
    Style(DiffConfig),
}

/// Where to start in the file that is shown next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Land {
    First,
    /// At its last change, having come from the file after it.
    Last,
}

/// The part of many files that is about one thing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct About {
    pub title: String,
    /// Paths from the top folder.
    pub files: Vec<String>,
    pub remarks: Vec<Remark>,
}

/// What somebody says about a line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Remark {
    pub path: String,
    /// Counted from 1.
    pub line: usize,
    pub text: String,
}

/// So much of a line is drawn.
const LONG: usize = 2000;

/// A remark is broken into rows of so many letters: all rows of the list are as high.
const REMARK: usize = 72;

type Colors = Vec<(Range<usize>, Hl)>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Row {
    Message(usize),
    File(usize),
    /// A row of file `.0`.
    Code(usize, ReviewRow),
    /// A row of a remark, and whether it is its first one.
    Remark(usize, bool),
    /// Of a file in conflict. Some take two rows: whether this is the second one.
    Merge(MergeRow, bool),
}

/// What a row is about, whatever number it has.
#[derive(Clone, Copy)]
pub enum Spot {
    File(usize),
    Hunk(usize, usize),
    Line(usize, usize),
}

pub struct DiffView {
    pub target: DiffTarget,
    /// The repository it is of (`Each`).
    pub repo: u64,
    /// If it is of all repositories that are open together: what their files are called.
    pub places: Option<Places>,
    /// Which one it is of all the changes, and how many there are.
    pub place: Option<(usize, usize)>,
    files: Vec<ReviewFile>,
    about: Option<About>,
    /// The rows of its remarks.
    said: Vec<String>,
    message: Vec<String>,
    /// The file in conflict.
    clash: Option<Clashed>,
    note: Option<String>,
    rows: Vec<Row>,
    style: DiffConfig,
    /// As the rows are laid out now: side by side.
    split: bool,
    /// How wide the code is drawn, how wide its longest line is, and the line numbers.
    width: f32,
    longest: f32,
    numbers: f32,
    /// Where something changed: the part of the height, from 0 to 1, and the color.
    marks: Vec<(Range<f32>, Hsla)>,
    /// Another diff is on its way: where to start in it.
    land: Option<Land>,
    /// Selected rows; the second one moves.
    picked: Option<(usize, usize)>,
    dragging: bool,
    /// The strip on the right is being dragged.
    sliding: bool,
    /// The bar below is being dragged: where on it it was grabbed.
    across: Option<f32>,
    left: f32,
    turns: Turns,
    /// A file to scroll to when it is there.
    wanted: Option<String>,
    /// Where the wheel zooms, below the top edge: the row there stays there.
    zoom_at: Option<f32>,
    scroll: UniformListScrollHandle,
    strip_at: Bounds<Pixels>,
    across_at: Bounds<Pixels>,
    focus: FocusHandle,
    theme: Theme,
}

impl EventEmitter<DiffEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DiffView {
    pub fn new(
        target: DiffTarget,
        style: DiffConfig,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            target,
            repo: 0,
            place: None,
            places: None,
            files: Vec::new(),
            about: None,
            said: Vec::new(),
            message: Vec::new(),
            clash: None,
            note: None,
            rows: Vec::new(),
            style,
            split: style.view == DiffLayout::SideBySide,
            width: 0.,
            longest: 0.,
            numbers: 0.,
            marks: Vec::new(),
            land: Some(Land::First),
            picked: None,
            dragging: false,
            sliding: false,
            across: None,
            left: 0.,
            turns: Turns::default(),
            wanted: None,
            zoom_at: None,
            scroll: UniformListScrollHandle::new(),
            strip_at: Bounds::default(),
            across_at: Bounds::default(),
            focus: cx.focus_handle(),
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        let (old, new) = (self.theme.size, theme.size);
        self.theme = theme;
        if let Some(editor) = self.editing().cloned() {
            editor.update(cx, |e, cx| e.set_theme(theme, cx));
        }
        self.lay_out();
        let at = self.zoom_at.take();
        if old.code_row != new.code_row {
            let offset = f32::from(self.scroll.0.borrow().base_handle.offset().y);
            // The row at the pointer keeps its place, or else the selected one, if it is seen.
            let picked = self.picked.map(|p| p.1 as f32 * old.code_row + offset);
            let height = f32::from(self.scroll.0.borrow().base_handle.bounds().size.height);
            let at = at.or(picked).filter(|at| (0. ..height).contains(at));
            let at = at.unwrap_or(0.);
            let row = (at - offset) / old.code_row;
            self.scroll_to(0, at - row * new.code_row);
            self.left *= new.code / old.code;
            // There may be room for both sides now, or no more.
            let split = self.divides();
            if split != self.split {
                self.rearrange(|v| v.split = split);
            }
        }
        cx.notify();
    }

    /// Follows what is configured, or was chosen in another diff.
    pub fn set_style(&mut self, style: DiffConfig, cx: &mut Context<Self>) {
        if self.style == style {
            return;
        }
        let whole = (style.whole_file != self.style.whole_file).then_some(style.whole_file);
        self.style = style;
        let split = self.divides();
        self.rearrange(|v| {
            v.split = split;
            for f in &mut v.files {
                match whole {
                    Some(true) => f.review.show_all(),
                    Some(false) => f.review.fold_again(),
                    None => {}
                }
            }
        });
        cx.notify();
    }

    /// Changes how this diff is shown, and those opened later.
    fn choose(&mut self, style: DiffConfig, cx: &mut Context<Self>) {
        self.set_style(style, cx);
        cx.emit(DiffEvent::Style(style));
    }

    fn choose_split(&mut self, split: bool, cx: &mut Context<Self>) {
        let view = if split {
            DiffLayout::SideBySide
        } else {
            DiffLayout::Unified
        };
        self.choose(DiffConfig { view, ..self.style }, cx);
    }

    fn choose_whole(&mut self, whole_file: bool, cx: &mut Context<Self>) {
        self.choose(
            DiffConfig {
                whole_file,
                ..self.style
            },
            cx,
        );
    }

    /// The width of a character of code, nearly.
    fn char(&self) -> f32 {
        self.theme.size.code * 0.602
    }

    fn divides(&self) -> bool {
        let view = match self.target {
            DiffTarget::Conflicts(_) => DiffLayout::Auto,
            _ => self.style.view,
        };
        view.divides((self.width / self.char()) as usize)
    }

    /// How wide the code of one side is.
    fn room(&self) -> f32 {
        let columns = if self.split { 2. } else { 1. };
        (self.width / columns - self.numbers * 2. / columns - 40.).max(1.)
    }

    /// How far it can be moved to the left.
    fn most(&self) -> f32 {
        (self.longest - self.room()).max(0.)
    }

    fn scroll_across(&mut self, x: f32) {
        self.left = x.clamp(0., self.most()).round();
    }

    #[cfg(test)]
    pub fn across(&self) -> (f32, f32) {
        (self.left, self.most())
    }

    /// The wheel with `⌘` held.
    fn zoom(&mut self, e: &ScrollEvent, top: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(up) = self.turns.turn(e.delta) {
            self.zoom_at = Some(f32::from(e.position.y - top));
            window.dispatch_action(zoom_action(up), cx);
        }
    }

    /// The view has become this wide.
    fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            let split = self.divides();
            if split != self.split {
                self.rearrange(|v| v.split = split);
            }
            self.scroll_across(self.left);
            cx.notify();
        }
    }

    /// Shows another diff in this tab.
    pub fn aim(&mut self, target: DiffTarget, land: Land, cx: &mut Context<Self>) {
        if self.target != target {
            self.target = target;
            self.place = None;
            self.clash = None;
            self.split = self.divides();
            self.land = Some(land);
            cx.notify();
        }
    }

    /// Shows only what is about one thing. None: everything.
    pub fn only(&mut self, about: Option<About>, cx: &mut Context<Self>) {
        if self.about == about {
            return;
        }
        self.about = about;
        self.picked = None;
        self.lay_out();
        self.scroll_to(0, 0.);
        cx.notify();
    }

    /// Whether a file is about that. If none is, all of them are shown.
    fn wants(&self, file: &ReviewFile) -> bool {
        let Some(about) = &self.about else {
            return true;
        };
        about.files.contains(&file.path) || !self.finds()
    }

    fn finds(&self) -> bool {
        let mut files = self.files.iter();
        let about = self.about.as_ref();
        about.is_some_and(|a| files.any(|f| a.files.contains(&f.path)))
    }

    fn tree_name(&self, folder: &std::path::Path) -> String {
        let all = self.places.as_ref().map(Places::title);
        all.unwrap_or_else(|| folder_name(folder))
    }

    pub fn title(&self) -> String {
        if self.about.is_some() {
            return "Changes".into();
        }
        let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
        match &self.target {
            DiffTarget::File { path, staged: true } => format!("{} (staged)", name(path)),
            DiffTarget::File { path, .. } => format!("{} (changes)", name(path)),
            DiffTarget::Commit(oid) => format!("Commit {}", short(oid)),
            DiffTarget::Tree(folder) => format!("{} (all changes)", self.tree_name(folder)),
            DiffTarget::Conflicts(path) => format!("{} (conflicts)", name(path)),
        }
    }

    /// Where a file of a worktree's diff is.
    pub fn abs(&self, path: &str) -> Option<std::path::PathBuf> {
        match (&self.target, &self.places) {
            (DiffTarget::Tree(_), Some(places)) => Some(places.abs(path)),
            (DiffTarget::Tree(folder), None) => Some(folder.join(path)),
            _ => None,
        }
    }

    /// Whether it shows many files at once.
    fn many(&self) -> bool {
        matches!(self.target, DiffTarget::Commit(_) | DiffTarget::Tree(_))
    }

    /// Scrolls to a file of many, once it is there.
    pub fn go_to_file(&mut self, path: &str, cx: &mut Context<Self>) {
        self.wanted = Some(path.to_string());
        self.find_wanted();
        cx.notify();
    }

    fn find_wanted(&mut self) {
        let Some(path) = &self.wanted else { return };
        let is_it = |r: &Row| matches!(r, Row::File(f) if self.files[*f].path == *path);
        if let Some(row) = self.rows.iter().position(is_it) {
            self.picked = None;
            self.scroll_to(row, 0.);
            self.wanted = None;
        }
    }

    pub fn show(&mut self, content: Content, cx: &mut Context<Self>) {
        // Git was asked again, and it is all the same: what is selected stays.
        if let (None, None, Content::File(new), [old]) =
            (self.land, &self.note, &content, &self.files[..])
            && new.path == old.path
            && new.review.lines == old.review.lines
        {
            return;
        }
        if let (None, None, Content::Commit { files, .. }) = (self.land, &self.note, &content)
            && files.len() == self.files.len()
            && files
                .iter()
                .zip(&self.files)
                .all(|(a, b)| a.path == b.path && a.review.lines == b.review.lines)
        {
            return;
        }
        let content = match content {
            Content::Conflicts(file) => return self.show_clash(Clashed::new(file), cx),
            Content::Resolved => return self.show_clash(Clashed::Resolved, cx),
            Content::Error(_) | Content::Loading => content,
            other => {
                self.clash = None;
                other
            }
        };
        let at = self.picked.map_or(self.top(), |p| p.1);
        let at = match self.spot(at) {
            Some(Spot::Line(f, i)) => Some((f, self.files[f].review.new_number(i))),
            _ => None,
        };
        let screen = self.screen_of(self.picked.map_or(self.top(), |p| p.1));
        let old = std::mem::take(&mut self.files);
        self.message.clear();
        self.note = None;
        self.picked = None;
        let loading = matches!(content, Content::Loading);
        match content {
            Content::Loading => self.note = Some("Loading…".into()),
            Content::Error(e) => self.note = Some(e),
            Content::File(file) => {
                if file.review.is_empty() && !file.binary {
                    self.note = Some("No changes are left here.".into());
                } else if file.binary {
                    self.note = Some("A binary file: its changes cannot be shown.".into());
                }
                self.files.push(*file);
            }
            Content::Commit { message, files } => {
                self.message = message.lines().map(String::from).collect();
                self.message.push(String::new());
                self.files = files;
            }
            Content::Conflicts(_) | Content::Resolved => {}
        }
        for (i, file) in self.files.iter_mut().enumerate() {
            if self.style.whole_file {
                file.review.show_all();
            } else if let Some(old) = old.get(i).filter(|_| self.land.is_none()) {
                file.review.open_like(&old.review);
            }
        }
        self.lay_out();
        if !loading && let Some(land) = self.land.take() {
            self.left = 0.;
            self.scroll_to(0, 0.);
            let file = matches!(self.target, DiffTarget::File { .. });
            let mut stops = (0..self.rows.len()).filter(|i| self.is_stop(*i));
            let stop = match land {
                Land::First => stops.next(),
                Land::Last => stops.next_back(),
            };
            if let Some(stop) = stop.filter(|_| file) {
                self.stop_at(stop);
            }
        } else if let Some((f, number)) = at
            && let Some(i) = self.files.get(f).and_then(|f| f.review.at_new(number))
            && let Some(row) = self.row_of(Spot::Line(f, i))
        {
            self.scroll_to(row, screen);
        }
        if !loading {
            self.find_wanted();
            self.wanted = None;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    use hefest_core::model::git::{FileDiffView, Side};

    fn file(path: &str, old: &str, new: &str) -> Content {
        Content::File(Box::new(ReviewFile::of(FileDiffView {
            path: path.into(),
            side: Side::Unstaged,
            diff: hefest_diff::diff(old, new, 3),
            text: new.into(),
            binary: false,
            crlf_worktree: false,
        })))
    }

    fn target(path: &str) -> DiffTarget {
        DiffTarget::File {
            path: path.into(),
            staged: false,
        }
    }

    /// Lines 20 and 160 of 200 are changed.
    fn long() -> (String, String) {
        let old: String = (1..=200).map(|i| format!("let x{i} = {i};\n")).collect();
        let new = old
            .replace("let x20 = 20;", "let twenty = 20;")
            .replace("let x160 = 160;", "let more = 160;");
        (old, new)
    }

    #[gpui::test]
    fn zoomed_rows_stay_in_place(cx: &mut gpui::TestAppContext) {
        let style = DiffConfig {
            whole_file: true,
            ..Default::default()
        };
        let (view, cx) =
            cx.add_window_view(|_, cx| DiffView::new(target("a.rs"), style, Theme::dark(), cx));
        cx.simulate_resize(size(px(1400.), px(600.)));
        let (old, new) = long();
        view.update(cx, |v, cx| v.show(file("a.rs", &old, &new), cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| v.step(true, cx));
        cx.run_until_parked();
        let top = view.read_with(cx, |v, _| {
            assert!(v.split);
            v.top()
        });
        assert!(top > 0);
        // The wheel zooms, and the list below it does not scroll. The window makes the change.
        cx.simulate_event(ScrollEvent {
            position: point(px(300.), px(400.)),
            delta: gpui::ScrollDelta::Lines(point(0., 3.)),
            modifiers: gpui::Modifiers::command(),
            ..Default::default()
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            assert_eq!(v.top(), top);
            assert!(v.zoom_at.take().is_some());
            let (row, mut t) = (v.picked.unwrap().1, v.theme);
            let screen = v.screen_of(row);
            t.size.code *= 1.5;
            t.size.code_row *= 1.5;
            v.set_theme(t, cx);
            assert!(v.split);
            assert!((v.screen_of(row) - screen).abs() < 0.1);
            // Too large for two columns.
            t.size.code *= 3.;
            t.size.code_row *= 3.;
            v.set_theme(t, cx);
            assert!(!v.split);
        });
    }

    #[gpui::test]
    fn folds_open_and_what_one_reads_stays_in_place(cx: &mut gpui::TestAppContext) {
        let style = DiffConfig::default();
        let (view, cx) =
            cx.add_window_view(|_, cx| DiffView::new(target("a.rs"), style, Theme::dark(), cx));
        cx.simulate_resize(size(px(1400.), px(600.)));
        let said = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = said.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, e, _| match e {
                DiffEvent::Next { forward, land } => {
                    heard.borrow_mut().push(format!("next {forward} {land:?}"));
                }
                DiffEvent::Style(s) => heard.borrow_mut().push(format!("{:?}", s.view)),
                DiffEvent::Open(path, line) => heard.borrow_mut().push(format!("{path} {line}")),
                _ => {}
            })
            .detach();
        });
        let (old, new) = long();
        view.update(cx, |v, cx| v.show(file("a.rs", &old, &new), cx));
        cx.run_until_parked();
        let hunk = |h| Row::Code(0, ReviewRow::Hunk(h));
        // There is room for both files, and the first change is selected.
        view.read_with(cx, |v, _| {
            assert!(v.split);
            assert_eq!(v.rows[v.picked.unwrap().1], hunk(0));
            assert_eq!(v.marks.len(), 2);
        });
        // The whole file: the second change stays where it was on the screen.
        view.update(cx, |v, cx| {
            v.step(true, cx);
            let row = v.picked.unwrap().1;
            assert_eq!(v.rows[row], hunk(1));
        });
        cx.run_until_parked();
        let screen = |v: &DiffView| v.screen_of(v.picked.unwrap().1);
        let before = view.read_with(cx, |v, _| screen(v));
        view.update(cx, |v, cx| v.choose_whole(true, cx));
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            assert_eq!((v.rows[v.picked.unwrap().1], screen(v)), (hunk(1), before));
            assert!(v.files[0].review.is_whole() && v.top() > 100);
        });
        // Lines are staged from the hunk they are in; another one goes as a whole.
        view.update(cx, |v, _| {
            let row = v.picked.unwrap().1;
            assert_eq!((v.chosen(0, 1).0.len(), v.chosen(0, 1).1), (2, false));
            v.picked = Some((row + 1, row + 1));
            assert!(v.chosen(0, 1).1 && !v.chosen(0, 0).1);
            v.picked = Some((row, row));
        });
        // Past the last change: the next file.
        view.update(cx, |v, cx| {
            v.step(true, cx);
            v.step_file(false, cx);
        });
        // Too narrow for two columns, unless they were asked for.
        cx.simulate_resize(size(px(500.), px(600.)));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            assert!(!v.split);
            assert_eq!(v.rows[v.picked.unwrap().1], hunk(1));
            v.choose_split(true, cx);
            assert!(v.split);
            v.choose_whole(false, cx);
            v.open_at(v.picked.unwrap().1, cx);
        });
        // Fewer rows after a resize, seen from the very end: drawn anew at once.
        view.update(cx, |v, cx| {
            v.set_style(DiffConfig::default(), cx);
            v.scroll_to(v.rows.len(), 0.);
        });
        cx.run_until_parked();
        for (width, split) in [(1400., true), (500., false), (1400., true)] {
            cx.simulate_resize(size(px(width), px(600.)));
            cx.run_until_parked();
            view.read_with(cx, |v, _| assert_eq!(v.split, split));
        }
        view.update(cx, |v, cx| v.choose_split(true, cx));
        // A fold opens at its place.
        view.update(cx, |v, cx| {
            let fold = Row::Code(0, ReviewRow::Fold(1));
            let at = v.rows.iter().position(|r| *r == fold).unwrap();
            v.unfold(0, 1, Show::Below, cx);
            assert_eq!(v.rows[at + 20], fold);
            // The same again from git changes nothing; a new change keeps it open.
            v.picked = Some((3, 5));
            v.show(file("a.rs", &old, &new), cx);
            assert_eq!(v.picked, Some((3, 5)));
            v.show(file("a.rs", &old, &new.replace("x199", "y")), cx);
            assert_eq!((v.picked, v.rows[at + 20]), (None, fold));
        });
        // A new file has the whole width, unless it was asked for otherwise.
        view.update(cx, |v, cx| {
            let line = Row::Code(0, ReviewRow::Line(0));
            for (view, alone) in [(DiffLayout::Auto, true), (DiffLayout::SideBySide, false)] {
                v.set_style(DiffConfig { view, ..style }, cx);
                v.aim(
                    target(if alone { "new.rs" } else { "newer.rs" }),
                    Land::First,
                    cx,
                );
                v.show(file("new.rs", "", "a\nb\n"), cx);
                assert_eq!(v.rows.contains(&line), alone);
            }
        });
        // The one before it is entered at its end.
        view.update(cx, |v, cx| {
            v.aim(target("b.rs"), Land::Last, cx);
            v.show(file("b.rs", &old, &new), cx);
            assert_eq!(v.rows[v.picked.unwrap().1], hunk(1));
        });
        assert_eq!(
            *said.borrow(),
            [
                "Auto",
                "next true First",
                "next false First",
                "SideBySide",
                "SideBySide",
                "a.rs 159",
                "SideBySide"
            ]
        );
    }

    #[gpui::test]
    fn selected_lines_are_copied_as_they_are_now(cx: &mut gpui::TestAppContext) {
        let style = DiffConfig {
            view: DiffLayout::Unified,
            whole_file: false,
        };
        let (view, cx) =
            cx.add_window_view(|_, cx| DiffView::new(target("a"), style, Theme::dark(), cx));
        view.update(cx, |v, cx| {
            v.show(file("a", "one\ntwo\n", "one\n2\n"), cx);
            v.picked = Some((0, 3));
            assert_eq!(v.copied(), "one\n2\n");
            v.picked = Some((2, 2));
            assert_eq!(v.copied(), "two\n");
        });
    }

    #[gpui::test]
    fn comments_name_the_file_and_its_lines(cx: &mut gpui::TestAppContext) {
        let style = DiffConfig {
            view: DiffLayout::Unified,
            whole_file: false,
        };
        let (view, cx) =
            cx.add_window_view(|_, cx| DiffView::new(target("src/a.rs"), style, Theme::dark(), cx));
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
        let file = file("src/a.rs", "one\ntwo\nthree\n", "one\n2\nand\nthree\n");
        view.update(cx, |v, cx| v.show(file, cx));
        cx.run_until_parked();
        // Rows: `one`, the hunk, `-two`, `+2`, `+and`, `three`.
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
