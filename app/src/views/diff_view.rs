//! A diff in a tab: one file's changes, a commit, or a conflicted file to resolve. Side by
//! side where it fits, with the unchanged lines away from any change folded until they are
//! asked for. Hunks and selected lines can be staged, unstaged or thrown away.

use std::ops::Range;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, Div, EventEmitter, FocusHandle, Focusable,
    HighlightStyle, HitboxBehavior, Hsla, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollEvent, ScrollStrategy, SharedString, StyledText,
    UniformListScrollHandle, Window, canvas, div, fill, point, prelude::*, px, size, uniform_list,
};
use hefest_core::DiffTarget;
use hefest_core::config::{DiffConfig, DiffLayout};
use hefest_core::model::git::{PickedLine, short};
use hefest_diff::{FileStatus, LineKind, Resolution, Segment};
use hefest_editor::Hl;
use hefest_editor::review::{Review, ReviewFile, ReviewRow, Show};

use crate::base::actions::Copy as CopyText;
use crate::base::theme::Theme;
use crate::base::ui::lines_label;
use crate::base::ui::{button, chip, icon, tip, tool_button};
use crate::base::wheel::Turns;
use crate::views::editor_view::zoom_action;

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

fn folder_name(folder: &std::path::Path) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
}

type Colors = Vec<(Range<usize>, Hl)>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Row {
    Message(usize),
    File(usize),
    /// A row of file `.0`.
    Code(usize, ReviewRow),
    Text(usize),
    Choose(usize),
    /// A line of conflict `.0`: `.1` is ours (0), the common ancestor (1) or theirs (2).
    Part(usize, u8, usize),
}

/// What a row is about, whatever number it has.
#[derive(Clone, Copy)]
enum Spot {
    File(usize),
    Hunk(usize, usize),
    Line(usize, usize),
}

pub struct DiffView {
    pub target: DiffTarget,
    /// The repository it is of (`Each`).
    pub repo: u64,
    /// Which one it is of all the changes, and how many there are.
    pub place: Option<(usize, usize)>,
    files: Vec<ReviewFile>,
    message: Vec<String>,
    segments: Vec<Segment>,
    choices: Vec<Resolution>,
    /// Lines of the conflict view, by row.
    texts: Vec<String>,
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
    left: f32,
    turns: Turns,
    /// A file to scroll to when it is there.
    wanted: Option<String>,
    /// Where the wheel zooms, below the top edge: the row there stays there.
    zoom_at: Option<f32>,
    scroll: UniformListScrollHandle,
    strip_at: Bounds<Pixels>,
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
            files: Vec::new(),
            message: Vec::new(),
            segments: Vec::new(),
            choices: Vec::new(),
            texts: Vec::new(),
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
            left: 0.,
            turns: Turns::default(),
            wanted: None,
            zoom_at: None,
            scroll: UniformListScrollHandle::new(),
            strip_at: Bounds::default(),
            focus: cx.focus_handle(),
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        let (old, new) = (self.theme.size, theme.size);
        self.theme = theme;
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
        self.style.view.divides((self.width / self.char()) as usize)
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
            cx.notify();
        }
    }

    /// Shows another diff in this tab.
    pub fn aim(&mut self, target: DiffTarget, land: Land, cx: &mut Context<Self>) {
        if self.target != target {
            self.target = target;
            self.place = None;
            self.segments.clear();
            self.choices.clear();
            self.land = Some(land);
            cx.notify();
        }
    }

    pub fn title(&self) -> String {
        let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
        match &self.target {
            DiffTarget::File { path, staged: true } => format!("{} (staged)", name(path)),
            DiffTarget::File { path, .. } => format!("{} (changes)", name(path)),
            DiffTarget::Commit(oid) => format!("Commit {}", short(oid)),
            DiffTarget::Tree(folder) => format!("{} (all changes)", folder_name(folder)),
            DiffTarget::Conflicts(path) => format!("{} (conflicts)", name(path)),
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

    // ---- where things are --------------------------------------------------------------

    /// The first row that is seen, wholly or in part.
    fn top(&self) -> usize {
        let y = -f32::from(self.scroll.0.borrow().base_handle.offset().y);
        (y / self.theme.size.code_row).max(0.) as usize
    }

    /// How many rows fit.
    fn fits(&self) -> usize {
        let height = self.scroll.0.borrow().base_handle.bounds().size.height;
        (f32::from(height) / self.theme.size.code_row) as usize
    }

    /// How far below the top edge a row is.
    fn screen_of(&self, row: usize) -> f32 {
        let y = f32::from(self.scroll.0.borrow().base_handle.offset().y);
        row as f32 * self.theme.size.code_row + y
    }

    /// Scrolls so that a row is `screen` below the top edge, or as near as there is room.
    fn scroll_to(&self, row: usize, screen: f32) {
        let mut state = self.scroll.0.borrow_mut();
        state.deferred_scroll_to_item = None;
        let y = (screen - row as f32 * self.theme.size.code_row).min(0.);
        state.base_handle.set_offset(point(px(0.), px(y)));
    }

    fn spot(&self, row: usize) -> Option<Spot> {
        match *self.rows.get(row)? {
            Row::File(f) => Some(Spot::File(f)),
            Row::Code(f, ReviewRow::Hunk(h)) => Some(Spot::Hunk(f, h)),
            Row::Code(f, ReviewRow::Fold(n)) => {
                Some(Spot::Line(f, self.files[f].review.first_hidden(n)))
            }
            Row::Code(f, row) => Some(Spot::Line(f, row.line()?)),
            _ => None,
        }
    }

    fn row_of(&self, spot: Spot) -> Option<usize> {
        let is = |row: Row| self.rows.iter().position(|r| *r == row);
        match spot {
            Spot::File(f) => is(Row::File(f)),
            Spot::Hunk(f, h) => is(Row::Code(f, ReviewRow::Hunk(h))),
            Spot::Line(f, line) => {
                let of = |r: &Row| match *r {
                    Row::Code(g, row) if g == f => Some(row),
                    _ => None,
                };
                let first = self.rows.iter().position(|r| of(r).is_some())?;
                let rows: Vec<_> = self.rows[first..].iter().map_while(of).collect();
                Some(first + self.files.get(f)?.review.row_of(&rows, line)?)
            }
        }
    }

    /// Lays the rows out again after `change`. What is selected, or else in sight, stays
    /// where it is.
    fn rearrange(&mut self, change: impl FnOnce(&mut Self)) {
        let seen = self.top()..self.top() + self.fits().max(1);
        let picked = self.picked.map(|p| p.1).filter(|r| seen.contains(r));
        let is_code = |r: &usize| {
            let row = self.rows.get(*r);
            matches!(row, Some(Row::Code(_, row)) if row.line().is_some())
        };
        let at = picked.or_else(|| seen.clone().find(is_code));
        let held = at.and_then(|r| Some((self.spot(r)?, self.screen_of(r))));
        change(self);
        self.picked = None;
        self.lay_out();
        if let Some((spot, screen)) = held
            && let Some(row) = self.row_of(spot)
        {
            self.scroll_to(row, screen);
            self.picked = picked.map(|_| (row, row));
        }
    }

    /// Shows hidden lines. They appear where the fold was.
    fn unfold(&mut self, f: usize, fold: usize, what: Show, cx: &mut Context<Self>) {
        self.files[f].review.show(fold, what);
        self.picked = None;
        self.lay_out();
        cx.notify();
    }

    fn lay_out(&mut self) {
        let mut rows: Vec<Row> = (0..self.message.len()).map(Row::Message).collect();
        let commit = self.many();
        for (f, file) in self.files.iter().enumerate() {
            if commit {
                rows.push(Row::File(f));
            }
            if !file.review.is_empty() {
                // A new file has nothing beside it: it gets all the room, unless asked for.
                let alone = self.style.view == DiffLayout::Auto && file.review.is_one_sided();
                let code = file.review.rows(self.split && !alone).into_iter();
                rows.extend(code.map(|row| Row::Code(f, row)));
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
        let lines = || self.files.iter().flat_map(|f| &f.review.lines);
        let number = lines().filter_map(|l| l.new.max(l.old)).max().unwrap_or(1);
        self.numbers = (number.to_string().len().max(3) as f32 + 1.6) * self.char();
        let texts = lines().map(|l| &l.text).chain(&self.texts);
        let longest = texts.map(|t| t.chars().count() + 3 * t.matches('\t').count());
        self.longest = longest.max().unwrap_or(0) as f32 * self.char();
        self.mark_changes();
    }

    /// Where the changes are, for the strip on the right.
    fn mark_changes(&mut self) {
        let (t, all) = (self.theme, self.rows.len().max(1) as f32);
        let mut marks: Vec<(Range<usize>, Hsla)> = Vec::new();
        for (at, row) in self.rows.iter().enumerate() {
            let color = match *row {
                Row::Code(_, ReviewRow::Pair(Some(l), Some(r))) if l != r => t.modified,
                Row::Code(f, row) => match row.line().map(|i| self.files[f].review.lines[i].kind) {
                    Some(LineKind::Added) => t.added,
                    Some(LineKind::Removed) => t.removed,
                    _ => continue,
                },
                Row::Choose(_) | Row::Part(..) => t.modified,
                _ => continue,
            };
            match marks.last_mut() {
                Some((r, c)) if r.end == at && *c == color => r.end += 1,
                _ => marks.push((at..at + 1, color)),
            }
        }
        let part = |(r, c): (Range<usize>, Hsla)| (r.start as f32 / all..r.end as f32 / all, c);
        self.marks = marks.into_iter().map(part).collect();
    }

    /// Lines on a row as (file, line).
    fn lines_of(&self, row: usize) -> Vec<(usize, usize)> {
        match self.rows.get(row) {
            Some(&Row::Code(f, ReviewRow::Line(i))) => vec![(f, i)],
            Some(&Row::Code(f, ReviewRow::Pair(l, r))) => {
                let mut v: Vec<_> = l.into_iter().chain(r).map(|i| (f, i)).collect();
                v.dedup();
                v
            }
            _ => vec![],
        }
    }

    fn hunk_of(&self, row: usize) -> Option<(usize, usize)> {
        match self.spot(row)? {
            Spot::Hunk(f, h) => Some((f, h)),
            Spot::Line(f, i) => Some((f, self.files[f].review.hunk_of(i)?)),
            Spot::File(_) => None,
        }
    }

    fn picked_rows(&self) -> Range<usize> {
        self.picked.map_or(0..0, |(a, b)| a.min(b)..a.max(b) + 1)
    }

    /// The changed lines among `lines`, as git operations want them.
    fn changed(&self, lines: impl Iterator<Item = (usize, usize)>) -> Vec<PickedLine> {
        lines
            .filter_map(|(f, i)| {
                let l = &self.files[f].review.lines[i];
                let (added, line) = match l.kind {
                    LineKind::Context => return None,
                    LineKind::Added => (true, l.new?),
                    LineKind::Removed => (false, l.old?),
                };
                Some(PickedLine {
                    added,
                    line,
                    text: l.text.clone(),
                })
            })
            .collect()
    }

    /// The selected changed lines, if the selection is in this hunk; else all of the hunk.
    fn chosen(&self, f: usize, h: usize) -> (Vec<PickedLine>, bool) {
        let all = self.files[f].review.hunk(h);
        let picked: Vec<_> = self.picked_rows().flat_map(|r| self.lines_of(r)).collect();
        let here = picked.iter().filter(|(g, i)| *g == f && all.contains(i));
        if self.changed(here.copied()).is_empty() {
            (self.changed(all.map(|i| (f, i))), false)
        } else {
            (self.changed(picked.into_iter()), true)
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
            let of = picked.iter().filter(|p| p.0 == f).filter_map(|&(f, i)| {
                let l = &self.files[f].review.lines[i];
                if new { l.new } else { l.old }
            });
            let of: Vec<u32> = of.collect();
            Some((*of.iter().min()? as usize, *of.iter().max()? as usize))
        };
        let mut path = self.files[f].path.clone();
        // An agent that works elsewhere finds it, too.
        if let DiffTarget::Tree(folder) = &self.target {
            path = folder.join(&path).display().to_string();
        }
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

    fn is_stop(&self, row: usize) -> bool {
        matches!(
            self.rows.get(row),
            Some(Row::Code(_, ReviewRow::Hunk(_)) | Row::Choose(_))
        )
    }

    fn stop_at(&mut self, row: usize) {
        self.picked = Some((row, row));
        self.scroll_to(row, LEAD as f32 * self.theme.size.code_row);
    }

    /// Goes to the next or previous change or conflict, and past the last one to the next
    /// file.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let top = self.top();
        let seen = top..top + self.fits().max(1);
        // Where one looks: at what is selected, unless it was scrolled away.
        let at = self.picked.map(|p| p.1).filter(|r| seen.contains(r));
        let at = at.unwrap_or(if forward { top + LEAD } else { top });
        let to = if forward {
            (at + 1..self.rows.len()).find(|i| self.is_stop(*i))
        } else {
            (0..at.min(self.rows.len()))
                .rev()
                .find(|i| self.is_stop(*i))
        };
        match to {
            Some(i) => self.stop_at(i),
            None => {
                if let DiffTarget::File { .. } = self.target {
                    let land = if forward { Land::First } else { Land::Last };
                    cx.emit(DiffEvent::Next { forward, land });
                }
            }
        }
        cx.notify();
    }

    /// Goes to the next or previous file, of the commit or of all that changed.
    fn step_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.many() {
            let land = Land::First;
            cx.emit(DiffEvent::Next { forward, land });
            return;
        }
        let top = self.top();
        let is_file = |i: &usize| matches!(self.rows[*i], Row::File(_));
        let to = if forward {
            (top + 1..self.rows.len()).find(is_file)
        } else {
            (0..top.min(self.rows.len())).rev().find(is_file)
        };
        if let Some(i) = to {
            self.picked = None;
            self.scroll_to(i, 0.);
            cx.notify();
        }
    }

    /// Shows more lines around the change that is selected, or in sight.
    fn more(&mut self, cx: &mut Context<Self>) {
        let seen = self.top()..self.top() + self.fits().max(1);
        let picked = self.picked.map(|p| p.1).filter(|r| seen.contains(r));
        let at = picked.or_else(|| seen.clone().find(|r| self.is_stop(*r)));
        let near = match at.or(Some(self.top())).and_then(|r| self.spot(r)) {
            Some(Spot::Hunk(f, h)) => Some((f, h)),
            Some(Spot::Line(f, i)) => self.files[f].review.nearest(i).map(|h| (f, h)),
            _ => None,
        };
        if let Some((f, h)) = near {
            self.picked = self.picked.or(at.map(|r| (r, r)));
            self.rearrange(|v| {
                v.files[f].review.show_around(h);
            });
            cx.notify();
        }
    }

    /// Opens the file at the line of a row.
    fn open_at(&self, row: usize, cx: &mut Context<Self>) {
        let (f, line) = match self.spot(row) {
            Some(Spot::File(f)) => (f, 0),
            Some(Spot::Hunk(f, h)) => (f, self.files[f].review.first_change(h)),
            Some(Spot::Line(f, i)) => (f, i),
            None => return,
        };
        let file = &self.files[f];
        let number = file.review.new_number(line) as usize;
        cx.emit(DiffEvent::Open(file.path.clone(), number.saturating_sub(1)));
    }

    /// The selected lines, as they are now; removed ones only by themselves.
    fn copied(&self) -> String {
        let lines = self.picked_rows().flat_map(|r| self.lines_of(r));
        let lines: Vec<_> = lines.map(|(f, i)| &self.files[f].review.lines[i]).collect();
        let gone = lines.iter().all(|l| l.kind == LineKind::Removed);
        let mut text = String::new();
        for l in lines {
            if gone || l.kind != LineKind::Removed {
                text.push_str(&l.text);
                text.push('\n');
            }
        }
        text
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        if m.platform || m.control {
            return;
        }
        let staged = matches!(self.target, DiffTarget::File { staged: true, .. });
        let conflicts = !self.choices.is_empty();
        match e.keystroke.key.as_str() {
            "n" => self.step(!m.shift, cx),
            "]" => self.step_file(true, cx),
            "[" => self.step_file(false, cx),
            "v" if !conflicts => self.choose_split(!self.split, cx),
            "f" if !conflicts => self.choose_whole(!self.style.whole_file, cx),
            "e" if !conflicts => self.more(cx),
            "c" => self.comment(None, cx),
            "enter" | "o" => {
                if let Some((_, row)) = self.picked {
                    match self.rows.get(row) {
                        Some(&Row::Code(f, ReviewRow::Fold(n))) => {
                            self.unfold(f, n, Show::All, cx);
                        }
                        _ => self.open_at(row, cx),
                    }
                }
            }
            key @ ("up" | "down") => {
                let (anchor, head) = self.picked.unwrap_or((self.top(), self.top()));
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
                let hunk = self.picked.and_then(|(_, r)| self.hunk_of(r));
                if let Some((f, h)) = hunk.filter(|_| fits) {
                    self.act(f, h, key == "d", cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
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
}

impl DiffView {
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
            DiffTarget::Tree(folder) => (folder_name(folder), "all changes"),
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
            _ if commit => Some(match self.files.len() {
                1 => "1 file".to_string(),
                n => format!("{n} files"),
            }),
            Some((n, of)) => Some(format!("{n} of {of}")),
            None => None,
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
        let zoomed = view.clone();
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
                                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                                    // Before the list, which would scroll.
                                    if phase.capture()
                                        && e.modifiers.secondary(cx)
                                        && hitbox.should_handle_scroll(window)
                                    {
                                        cx.stop_propagation();
                                        zoomed.update(cx, |v, cx| v.zoom(e, b.top(), window, cx));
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
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.sliding &= e.dragging();
                if this.sliding {
                    this.slide(e.position, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyText, _, cx| {
                let text = this.copied();
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                let d = e.delta.pixel_delta(px(this.theme.size.code_row));
                if d.x.abs() > d.y.abs() {
                    let columns = if this.split { 2. } else { 1. };
                    let room = this.width / columns - this.numbers * 2. / columns - 40.;
                    let most = (this.longest - room).max(0.);
                    this.left = (this.left - f32::from(d.x)).clamp(0., most);
                    cx.notify();
                }
            }))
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
