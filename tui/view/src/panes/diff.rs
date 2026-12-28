//! A diff: one file's staged or unstaged changes, everything a commit changed, or a
//! conflicted file to resolve. Side by side where it fits; the unchanged lines away from any
//! change are folded, and can be shown.
//!
//! Keys: `n`/`shift+n` next/previous change (or conflict), and on to the next file; `]`/`[`
//! next/previous file. `v` one column ↔ side by side, `f` the whole file, `e` more lines
//! around the change, `enter` on a fold shows it. `shift+↑↓` select lines, `y` copies them.
//! `s` stages, `u` unstages and `d` discards (press twice) the selected lines, or the hunk
//! under the cursor when nothing is selected. Conflicts: `o` ours, `t` theirs, `b` both,
//! `shift+b` both (theirs first), `x` undecided, `w` writes the file (and marks it resolved
//! once every conflict is decided).

use std::path::PathBuf;

use hefest_core::config::{DiffConfig, DiffLayout};
use hefest_core::model::files::folder_name;
use hefest_core::model::git::{PickedLine, Side};
use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_diff::{FileStatus, LineKind, Resolution, Segment};
use hefest_editor::review;
use hefest_editor::review::{ReviewFile, ReviewRow, Show};
use hefest_tui_state::Action;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::pane::{DiffContent, GitRequest, Pane, PaneMsg, PaneOutcome, RenderCtx, Request};
use crate::theme::Theme;

/// Rows kept above a change that is jumped to: the lines that lead to it.
const LEAD: usize = 5;

/// A line of a file: (file, line).
type LineRef = (usize, usize);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Text(String),
    /// Commit view: a file's title line.
    File(usize),
    /// A row of file `.0`.
    Code(usize, ReviewRow),
    /// Conflict view.
    Clean(String),
    ConflictHead(usize),
    ConflictSide {
        conflict: usize,
        theirs: bool,
        text: String,
    },
    ConflictBase(String),
}

/// What the cursor is on, whatever row that is.
#[derive(Debug, Clone, Copy)]
enum Spot {
    Row(usize),
    File(usize),
    Hunk(usize, usize),
    Line(LineRef),
}

/// Where to start in a file that `n` or `[` leads to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Land {
    #[default]
    First,
    Last,
}

#[derive(Debug, Default)]
enum Content {
    #[default]
    Empty,
    File {
        path: String,
        side: Side,
    },
    /// Many files: a commit, or all that a worktree changed.
    Commit {
        oid: String,
        message: String,
        tree: Option<PathBuf>,
    },
    Conflicts {
        path: String,
        segments: Vec<Segment>,
        choices: Vec<Resolution>,
    },
    Error(String),
}

#[derive(Debug, Default)]
pub struct DiffPane {
    workdir: Option<PathBuf>,
    content: Content,
    files: Vec<ReviewFile>,
    rows: Vec<Row>,
    config: DiffConfig,
    /// Chosen here, instead of what the configuration says.
    layout: Option<DiffLayout>,
    whole: Option<bool>,
    /// As the rows are laid out now.
    split: bool,
    /// Which file this is of all that changed, and how many there are.
    place: Option<(usize, usize)>,
    land: Land,
    cursor: usize,
    /// Other end of a line selection (shift+arrows).
    anchor: Option<usize>,
    scroll: usize,
    hscroll: usize,
    /// How many cells the longest line takes.
    widest: usize,
    height: usize,
    area: Rect,
    confirm: Option<GitRequest>,
}

impl DiffPane {
    pub fn new() -> Self {
        Self::default()
    }

    fn set(&mut self, workdir: PathBuf, content: DiffContent, place: Option<(usize, usize)>) {
        let same = match (&self.content, &content) {
            (Content::File { path, side }, DiffContent::File { file, side: s }) => {
                *path == file.path && side == s
            }
            (Content::Commit { oid, .. }, DiffContent::Commit { oid: o, .. }) => oid == o,
            (Content::Commit { tree, .. }, DiffContent::Tree { folder, .. }) => {
                tree.as_ref() == Some(folder)
            }
            (Content::Conflicts { path, .. }, DiffContent::Conflicts { path: p, .. }) => path == p,
            _ => false,
        };
        // Git was asked again, and it is all the same: what is selected stays.
        if let (true, DiffContent::File { file, .. }, [old]) = (same, &content, &self.files[..])
            && file.review.lines == old.review.lines
        {
            self.place = place;
            return;
        }
        if let (true, DiffContent::Tree { files, .. }) = (same, &content)
            && files.len() == self.files.len()
            && files
                .iter()
                .zip(&self.files)
                .all(|(a, b)| a.path == b.path && a.review.lines == b.review.lines)
        {
            return;
        }
        // Line numbers of the new file outlive a change to it.
        let (at, screen) = (self.spot(), self.cursor.saturating_sub(self.scroll));
        let number = match at {
            Spot::Line((f, i)) => self.files.get(f).map(|f| f.review.new_number(i)),
            _ => None,
        };
        let old = std::mem::take(&mut self.files);
        self.workdir = Some(workdir);
        self.place = place;
        self.content = match content {
            DiffContent::File { file, side } => {
                let path = file.path.clone();
                self.files.push(*file);
                Content::File { path, side }
            }
            DiffContent::Commit {
                oid,
                message,
                files,
            } => {
                self.files = files;
                Content::Commit {
                    oid,
                    message,
                    tree: None,
                }
            }
            DiffContent::Tree {
                folder,
                title,
                files,
            } => {
                self.files = files;
                Content::Commit {
                    oid: String::new(),
                    message: title,
                    tree: Some(folder),
                }
            }
            DiffContent::Conflicts { path, text } => match hefest_diff::parse_conflicts(&text) {
                Some(segments) => {
                    let n = segments
                        .iter()
                        .filter(|s| matches!(s, Segment::Conflict(_)))
                        .count();
                    Content::Conflicts {
                        path,
                        segments,
                        choices: vec![Resolution::Unresolved; n],
                    }
                }
                None => Content::Error(format!(
                    "{path} has no conflict markers left. Stage it from Source Control to mark it resolved."
                )),
            },
            DiffContent::Error(e) => Content::Error(e),
        };
        self.anchor = None;
        self.confirm = None;
        let whole = self.is_whole();
        for (i, file) in self.files.iter_mut().enumerate() {
            if whole {
                file.review.show_all();
            } else if let Some(old) = old.get(i).filter(|_| same) {
                file.review.open_like(&old.review);
            }
        }
        self.rebuild();
        self.widest = self.measure();
        if same {
            if let (Spot::Line((f, _)), Some(n)) = (at, number)
                && let Some(i) = self.files.get(f).and_then(|f| f.review.at_new(n))
            {
                self.go(Spot::Line((f, i)), screen);
            }
            return;
        }
        self.scroll = 0;
        self.hscroll = 0;
        if std::mem::take(&mut self.land) == Land::Last {
            self.cursor = self.rows.len();
            self.next_stop(false, false);
        } else {
            self.cursor = 0;
            self.next_stop(true, true);
        }
    }

    fn measure(&self) -> usize {
        let of = |t: &str| hefest_editor::graphemes::widest(std::iter::once(t), 4);
        let code = self.files.iter().flat_map(|f| &f.review.lines);
        let code = code.map(|l| of(&l.text)).max();
        let rows = self.rows.iter().map(|r| match r {
            Row::Clean(t) | Row::ConflictBase(t) | Row::ConflictSide { text: t, .. } => of(t),
            _ => 0,
        });
        code.max(rows.max()).unwrap_or(0)
    }

    /// A line of a file as it is drawn: scrolled sideways.
    fn moved(&self, text: &str) -> String {
        let text = text.replace('\t', "    ");
        text.chars().skip(self.hscroll).collect()
    }

    fn is_whole(&self) -> bool {
        self.whole.unwrap_or(self.config.whole_file)
    }

    fn spot(&self) -> Spot {
        match self.rows.get(self.cursor) {
            Some(Row::File(f)) => Spot::File(*f),
            Some(Row::Code(f, ReviewRow::Hunk(h))) => Spot::Hunk(*f, *h),
            Some(Row::Code(f, ReviewRow::Fold(n))) => {
                Spot::Line((*f, self.files[*f].review.first_hidden(*n)))
            }
            Some(Row::Code(f, row)) if row.line().is_some() => {
                Spot::Line((*f, row.line().unwrap_or(0)))
            }
            _ => Spot::Row(self.cursor),
        }
    }

    /// Puts the cursor back on `spot`, `screen` rows below the top.
    fn go(&mut self, spot: Spot, screen: usize) {
        let found = match spot {
            Spot::Row(i) => Some(i),
            Spot::File(f) => self.rows.iter().position(|r| *r == Row::File(f)),
            Spot::Hunk(f, h) => {
                let head = Row::Code(f, ReviewRow::Hunk(h));
                self.rows.iter().position(|r| *r == head)
            }
            Spot::Line((f, line)) => {
                let of = |r: &Row| match r {
                    Row::Code(g, row) if *g == f => Some(*row),
                    _ => None,
                };
                self.rows
                    .iter()
                    .position(|r| of(r).is_some())
                    .and_then(|first| {
                        let rows: Vec<_> = self.rows[first..].iter().map_while(of).collect();
                        Some(first + self.files.get(f)?.review.row_of(&rows, line)?)
                    })
            }
        };
        if let Some(i) = found {
            self.cursor = i.min(self.rows.len().saturating_sub(1));
            self.scroll = self.cursor.saturating_sub(screen);
        }
    }

    /// Lays the rows out again after `change`; what the cursor is on stays where it is.
    fn rearrange(&mut self, change: impl FnOnce(&mut Self)) {
        let (spot, screen) = (self.spot(), self.cursor.saturating_sub(self.scroll));
        change(self);
        self.anchor = None;
        self.rebuild();
        self.go(spot, screen);
    }

    /// Follows the configuration and the width.
    fn arrange(&mut self, config: DiffConfig, columns: usize) {
        if config.whole_file != self.config.whole_file && self.whole.is_none() {
            self.rearrange(|p| {
                p.config = config;
                p.fold_all(!config.whole_file);
            });
        }
        self.config = config;
        let split = self.layout.unwrap_or(config.view).divides(columns);
        if split != self.split {
            self.rearrange(|p| p.split = split);
        }
    }

    fn fold_all(&mut self, fold: bool) {
        for f in &mut self.files {
            if fold {
                f.review.fold_again();
            } else {
                f.review.show_all();
            }
        }
    }

    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        match &self.content {
            Content::Empty => rows.push(Row::Text("Nothing to show.".into())),
            Content::Error(e) => rows.push(Row::Text(e.clone())),
            Content::Commit { message, .. } => {
                rows.extend(message.lines().map(|l| Row::Text(l.to_string())));
                rows.push(Row::Text(String::new()));
                for f in 0..self.files.len() {
                    rows.push(Row::File(f));
                    self.file_rows(f, &mut rows);
                }
            }
            Content::File { .. } => {
                if self
                    .files
                    .first()
                    .is_some_and(|f| f.review.is_empty() && !f.binary)
                {
                    let next = "No changes are left here. ] goes on to the next file.";
                    rows.push(Row::Text(next.into()));
                } else if !self.files.is_empty() {
                    self.file_rows(0, &mut rows);
                }
            }
            Content::Conflicts { segments, .. } => {
                let mut n = 0;
                for seg in segments {
                    match seg {
                        Segment::Text(t) => {
                            rows.extend(t.lines().map(|l| Row::Clean(l.to_string())));
                        }
                        Segment::Conflict(c) => {
                            rows.push(Row::ConflictHead(n));
                            rows.extend(c.ours.lines().map(|l| Row::ConflictSide {
                                conflict: n,
                                theirs: false,
                                text: l.to_string(),
                            }));
                            if let Some(base) = &c.base {
                                rows.extend(base.lines().map(|l| Row::ConflictBase(l.to_string())));
                            }
                            rows.extend(c.theirs.lines().map(|l| Row::ConflictSide {
                                conflict: n,
                                theirs: true,
                                text: l.to_string(),
                            }));
                            n += 1;
                        }
                    }
                }
            }
        }
        self.rows = rows;
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
    }

    fn file_rows(&self, f: usize, rows: &mut Vec<Row>) {
        let file = &self.files[f];
        if file.binary {
            rows.push(Row::Text("Binary file: not shown.".into()));
            return;
        }
        // A new file has nothing beside it: it gets all the room, unless asked for.
        let auto = self.layout.unwrap_or(self.config.view) == DiffLayout::Auto;
        let split = self.split && !(auto && file.review.is_one_sided());
        let code = file.review.rows(split).into_iter();
        rows.extend(code.map(|row| Row::Code(f, row)));
    }

    /// Whether `n` stops at row `i`: above a change, or at a conflict.
    fn is_stop(&self, i: usize) -> bool {
        matches!(
            self.rows.get(i),
            Some(Row::Code(_, ReviewRow::Hunk(_)) | Row::ConflictHead(_))
        )
    }

    /// Moves the cursor to the next/previous change or conflict; false: there is none.
    /// `here` counts the current row.
    fn next_stop(&mut self, forward: bool, here: bool) -> bool {
        let n = self.rows.len();
        let found = if forward {
            let from = if here { self.cursor } else { self.cursor + 1 };
            (from..n).find(|&i| self.is_stop(i))
        } else {
            (0..self.cursor.min(n)).rev().find(|&i| self.is_stop(i))
        };
        self.cursor = found.unwrap_or(self.cursor).min(n.saturating_sub(1));
        if found.is_some() {
            self.scroll = self.cursor.saturating_sub(LEAD);
        }
        found.is_some()
    }

    /// The next or previous file: of the commit, else of all that changed.
    fn next_file(&mut self, forward: bool, land: Land) -> PaneOutcome {
        if let Content::Commit { .. } = self.content {
            let is_file = |i: &usize| matches!(self.rows[*i], Row::File(_));
            let found = if forward {
                (self.cursor + 1..self.rows.len()).find(is_file)
            } else {
                (0..self.cursor).rev().find(is_file)
            };
            if let Some(i) = found {
                self.anchor = None;
                (self.cursor, self.scroll) = (i, i);
            }
            return PaneOutcome::Consumed;
        }
        self.land = land;
        PaneOutcome::Request(Request::Git(GitRequest::NextDiff { forward }))
    }

    /// The hunk a row belongs to.
    fn hunk_of(&self, row: usize) -> Option<(usize, usize)> {
        match self.rows.get(row)? {
            Row::Code(f, ReviewRow::Hunk(h)) => Some((*f, *h)),
            Row::Code(f, row) => Some((*f, self.files[*f].review.hunk_of(row.line()?)?)),
            _ => None,
        }
    }

    /// Diff lines on a row (one in unified view, up to two side by side).
    fn lines_of(&self, row: usize) -> Vec<LineRef> {
        match self.rows.get(row) {
            Some(Row::Code(f, ReviewRow::Line(i))) => vec![(*f, *i)],
            Some(Row::Code(f, ReviewRow::Pair(l, r))) => {
                let mut v: Vec<LineRef> = l.iter().chain(r).map(|i| (*f, *i)).collect();
                v.dedup();
                v
            }
            _ => Vec::new(),
        }
    }

    fn selected(&self) -> std::ops::RangeInclusive<usize> {
        let a = self.anchor.unwrap_or(self.cursor);
        a.min(self.cursor)..=a.max(self.cursor)
    }

    /// The selected lines as text: as they are now, or were if they are gone.
    fn copied(&self) -> String {
        let lines = self.selected().flat_map(|r| self.lines_of(r));
        review::copied(lines.map(|(f, i)| &self.files[f].review.lines[i]))
    }

    /// The changed lines to act on: the selection, or the hunk under the cursor.
    fn picked(&self) -> Vec<PickedLine> {
        let refs: Vec<LineRef> = match self.anchor {
            Some(_) => self.selected().flat_map(|r| self.lines_of(r)).collect(),
            None => match self.hunk_of(self.cursor) {
                Some((f, h)) => self.files[f].review.hunk(h).map(|i| (f, i)).collect(),
                None => Vec::new(),
            },
        };
        refs.into_iter()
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

    fn line_op(&mut self, code: char) -> PaneOutcome {
        let Content::File { path, side } = &self.content else {
            return PaneOutcome::Ignored;
        };
        let (path, side) = (path.clone(), *side);
        let lines = self.picked();
        if lines.is_empty() {
            return PaneOutcome::Action(Action::SetStatus {
                text: "No changed lines here: move to a change (n) or select lines".into(),
                level: hefest_tui_state::StatusLevel::Info,
            });
        }
        let req = match (code, side) {
            ('s', Side::Unstaged) => GitRequest::StageLines { path, lines },
            ('u', Side::Staged) => GitRequest::UnstageLines { path, lines },
            ('d', Side::Unstaged) => {
                self.confirm = Some(GitRequest::DiscardLines { path, lines });
                return PaneOutcome::Consumed;
            }
            _ => return PaneOutcome::Ignored,
        };
        self.anchor = None;
        PaneOutcome::Request(Request::Git(req))
    }

    fn conflict_at(&self, row: usize) -> Option<usize> {
        // The conflict whose block contains `row`, else the next one below.
        self.rows[..=row.min(self.rows.len().saturating_sub(1))]
            .iter()
            .rev()
            .find_map(|r| match r {
                Row::ConflictHead(n) => Some(*n),
                Row::Clean(_) => Some(usize::MAX),
                _ => None,
            })
            .filter(|n| *n != usize::MAX)
            .or_else(|| {
                self.rows[row..].iter().find_map(|r| match r {
                    Row::ConflictHead(n) => Some(*n),
                    _ => None,
                })
            })
    }

    fn conflict_key(&mut self, c: char) -> PaneOutcome {
        let at = self.conflict_at(self.cursor);
        let Content::Conflicts {
            path,
            segments,
            choices,
        } = &mut self.content
        else {
            return PaneOutcome::Ignored;
        };
        let choice = match c {
            'o' => Resolution::Ours,
            't' => Resolution::Theirs,
            'b' => Resolution::Both,
            'B' => Resolution::BothReversed,
            'x' => Resolution::Unresolved,
            'w' => {
                let done = choices.iter().all(|c| *c != Resolution::Unresolved);
                let text = hefest_diff::resolve(segments, choices);
                return PaneOutcome::Request(Request::Git(GitRequest::Resolve {
                    path: path.clone(),
                    text,
                    done,
                }));
            }
            _ => return PaneOutcome::Ignored,
        };
        if let Some(n) = at
            && let Some(slot) = choices.get_mut(n)
        {
            *slot = choice;
            if choice != Resolution::Unresolved {
                // On to the next undecided conflict.
                let cur = self.cursor;
                self.next_stop(true, false);
                if self.cursor == cur {
                    self.cursor = cur;
                }
            }
        }
        PaneOutcome::Consumed
    }

    fn title_line(&self, t: &Theme) -> Line<'static> {
        match &self.content {
            Content::File { path, side } => {
                let review = self.files.first().map(|f| &f.review);
                let (adds, dels) = review.map_or((0, 0), |r| (r.added, r.removed));
                let mut spans = vec![
                    Span::styled(path.clone(), t.heading()),
                    Span::styled(
                        match side {
                            Side::Staged => "  staged",
                            Side::Unstaged => "  unstaged",
                        },
                        t.dimmed(),
                    ),
                    Span::styled(format!("  +{adds}"), Style::new().fg(t.added)),
                    Span::styled(format!(" -{dels}"), Style::new().fg(t.removed)),
                ];
                if let Some((n, of)) = self.place {
                    spans.push(Span::styled(format!("  file {n} of {of}"), t.dimmed()));
                }
                Line::from(spans)
            }
            Content::Commit { oid, tree, .. } => Line::from(vec![
                Span::styled(
                    match tree {
                        Some(folder) => folder_name(folder),
                        None => format!("commit {}", hefest_core::model::git::short(oid)),
                    },
                    t.heading(),
                ),
                Span::styled(format!("  {} files", self.files.len()), t.dimmed()),
            ]),
            Content::Conflicts { path, choices, .. } => {
                let left = choices
                    .iter()
                    .filter(|c| **c == Resolution::Unresolved)
                    .count();
                Line::from(vec![
                    Span::styled(format!("Resolve {path}"), t.heading()),
                    Span::styled(
                        format!("  {left} of {} undecided", choices.len()),
                        Style::new().fg(if left == 0 { t.added } else { t.warn }),
                    ),
                ])
            }
            Content::Empty | Content::Error(_) => Line::default(),
        }
    }

    fn hints(&self) -> String {
        let view = if self.split {
            "v one column"
        } else {
            "v side by side"
        };
        let whole = if self.is_whole() {
            "f only changes"
        } else {
            "f whole file · e more lines"
        };
        let read = format!("n next · {view} · {whole} · ←→ long lines");
        match &self.content {
            Content::File { side, .. } => {
                let act = match side {
                    Side::Unstaged => "s stage · d discard",
                    Side::Staged => "u unstage",
                };
                format!("esc close · {act} · {read} · ] next file · shift+↑↓ select lines")
            }
            Content::Commit { .. } => {
                format!("esc close · {read} · ] next file · enter open file")
            }
            Content::Conflicts { .. } => {
                "esc close · o ours · t theirs · b both · shift+b both reversed · x undecided · w write · n next · ←→ long lines".into()
            }
            Content::Empty | Content::Error(_) => String::new(),
        }
    }

    /// Spans for one line of diff text: colored as code, and changed words get a stronger
    /// background.
    fn text_spans(
        &self,
        (f, i): LineRef,
        t: &Theme,
        base: Style,
        word_bg: Option<Color>,
    ) -> Vec<(String, Style)> {
        let line = &self.files[f].review.lines[i];
        // On a terminal with few colors that of the line says what happened to it.
        let code = line.kind == LineKind::Context || word_bg.is_some();
        let (text, end) = (&line.text, line.text.len());
        let mut cuts: Vec<usize> = vec![0, end];
        let inner = line.words.iter().chain(line.colors.iter().map(|(r, _)| r));
        cuts.extend(inner.flat_map(|r| [r.start.min(end), r.end.min(end)]));
        cuts.sort_unstable();
        cuts.dedup();
        let mut out: Vec<(String, Style)> = Vec::new();
        for (from, to) in cuts.iter().zip(cuts.iter().skip(1)) {
            let mut style = base;
            // Inner ones come later.
            let hl = line.colors.iter().rfind(|(r, _)| r.contains(from));
            if let Some((_, hl)) = hl.filter(|_| code) {
                style = style.patch(t.hl(*hl));
            }
            if line.words.iter().any(|r| r.contains(from)) {
                style = match word_bg {
                    Some(bg) => style.bg(bg),
                    None => style.add_modifier(Modifier::REVERSED),
                };
            }
            let piece = text.get(*from..*to).unwrap_or_default();
            match out.last_mut() {
                Some((s, last)) if *last == style => s.push_str(piece),
                _ => out.push((piece.to_string(), style)),
            }
        }
        out
    }

    fn line_style(
        &self,
        t: &Theme,
        kind: LineKind,
    ) -> (Style, Option<ratatui::style::Color>, &'static str) {
        let colored = t.added_bg != ratatui::style::Color::Reset;
        match kind {
            LineKind::Context => (t.text(), None, " "),
            LineKind::Added => (
                Style::new()
                    .fg(if colored { t.fg } else { t.added })
                    .bg(t.added_bg),
                colored.then_some(t.added_word_bg),
                "+",
            ),
            LineKind::Removed => (
                Style::new()
                    .fg(if colored { t.fg } else { t.removed })
                    .bg(t.removed_bg),
                colored.then_some(t.removed_word_bg),
                "-",
            ),
        }
    }

    /// Draws one side of a diff line into `area`: line number, sign and text.
    fn draw_line(
        &self,
        r: LineRef,
        area: Rect,
        buf: &mut Buffer,
        t: &Theme,
        num_w: usize,
        // Side by side: whether this is the old side.
        side: Option<bool>,
    ) {
        let (f, i) = r;
        let line = &self.files[f].review.lines[i];
        let (style, word_bg, sign) = self.line_style(t, line.kind);
        buf.set_style(area, style);
        let num = |n: Option<u32>| n.map_or_else(|| " ".repeat(num_w), |n| format!("{n:>num_w$}"));
        let gutter = match side {
            None => format!("{} {} ", num(line.old), num(line.new)),
            Some(true) => format!("{} ", num(line.old)),
            Some(false) => format!("{} ", num(line.new)),
        };
        let mut spans = vec![
            Span::styled(
                gutter,
                Style::new().fg(t.gutter).bg(style.bg.unwrap_or_default()),
            ),
            Span::styled(format!("{sign} "), style.add_modifier(Modifier::BOLD)),
        ];
        let mut skip = self.hscroll;
        for (text, s) in self.text_spans(r, t, style, word_bg) {
            let text = text.replace('\t', "    ");
            let n = text.chars().count();
            if skip >= n {
                skip -= n;
                continue;
            }
            spans.push(Span::styled(text.chars().skip(skip).collect::<String>(), s));
            skip = 0;
        }
        if line.unended {
            spans.push(Span::styled(" ⏎̸ no newline at end", t.dimmed()));
        }
        Line::from(spans).render(area, buf);
    }

    fn render_row(
        &self,
        i: usize,
        area: Rect,
        buf: &mut Buffer,
        ctx: &RenderCtx<'_>,
        num_w: usize,
    ) {
        let t = ctx.theme;
        let row = &self.rows[i];
        match row {
            Row::Text(s) => Line::styled(format!(" {s}"), t.text()).render(area, buf),
            Row::File(f) => {
                let file = &self.files[*f];
                let (letter, color) = match file.status {
                    Some(FileStatus::Added) => ("A", t.added),
                    Some(FileStatus::Deleted) => ("D", t.removed),
                    Some(FileStatus::Renamed) => ("R", t.modified),
                    Some(FileStatus::Copied) => ("C", t.modified),
                    _ => ("M", t.modified),
                };
                buf.set_style(area, Style::new().bg(t.bar_bg));
                Line::from(vec![
                    Span::styled(
                        format!(" {letter} "),
                        Style::new().fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        file.title(),
                        Style::new().fg(t.fg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("  +{} -{}", file.review.added, file.review.removed),
                        t.dimmed(),
                    ),
                ])
                .render(area, buf);
            }
            Row::Code(f, ReviewRow::Fold(n)) => {
                let hidden = self.files[*f].review.hidden(*n);
                let dots = if ctx.glyphs.unicode { "⋯" } else { "..." };
                let mut spans = vec![Span::raw(format!("  {dots} {hidden} unchanged lines"))];
                if i == self.cursor && ctx.focused {
                    spans.push(Span::styled("  enter shows them", t.key_hint()));
                }
                buf.set_style(area, t.dimmed().bg(t.bar_bg));
                Line::from(spans).render(area, buf);
            }
            Row::Code(_, ReviewRow::Gap) => {
                let dots = if ctx.glyphs.unicode { "⋯" } else { "..." };
                Line::styled(format!("  {dots}"), t.dimmed()).render(area, buf);
            }
            Row::Code(f, ReviewRow::Hunk(h)) => {
                let review = &self.files[*f].review;
                let line = review.new_number(review.first_change(*h));
                Line::from(vec![
                    Span::styled(
                        format!("  Change {} of {}", h + 1, review.hunks()),
                        Style::new().fg(t.info),
                    ),
                    Span::styled(format!("  line {line}"), t.dimmed()),
                ])
                .render(area, buf);
            }
            Row::Code(f, ReviewRow::Line(l)) => {
                self.draw_line((*f, *l), area, buf, t, num_w, None);
            }
            Row::Code(f, ReviewRow::Pair(l, r)) => {
                let half = area.width / 2;
                let left = Rect::new(area.x, area.y, half, 1);
                let right = Rect::new(
                    area.x + half + 1,
                    area.y,
                    area.width.saturating_sub(half + 1),
                    1,
                );
                for (line, area, old) in [(l, left, true), (r, right, false)] {
                    match line {
                        Some(l) => self.draw_line((*f, *l), area, buf, t, num_w, Some(old)),
                        // Nothing stands here: not the same as an empty line.
                        None => buf.set_style(area, Style::new().bg(t.bar_bg)),
                    }
                }
                buf.set_string(
                    area.x + half,
                    area.y,
                    if ctx.glyphs.unicode { "│" } else { "|" },
                    Style::new().fg(t.border),
                );
            }
            Row::Clean(s) => {
                Line::styled(format!("   {}", self.moved(s)), t.dimmed()).render(area, buf)
            }
            Row::ConflictHead(n) => {
                let Content::Conflicts {
                    segments, choices, ..
                } = &self.content
                else {
                    return;
                };
                let c = segments
                    .iter()
                    .filter_map(|s| match s {
                        Segment::Conflict(c) => Some(c),
                        Segment::Text(_) => None,
                    })
                    .nth(*n);
                let choice = choices.get(*n).copied().unwrap_or_default();
                let (label, color) = match choice {
                    Resolution::Unresolved => ("undecided".to_string(), t.warn),
                    Resolution::Ours => ("keep ours".into(), t.added),
                    Resolution::Theirs => ("keep theirs".into(), t.added),
                    Resolution::Both => ("keep both, ours first".into(), t.added),
                    Resolution::BothReversed => ("keep both, theirs first".into(), t.added),
                };
                buf.set_style(area, Style::new().bg(t.bar_bg));
                let names = c.map_or(String::new(), |c| {
                    format!("  ours: {}  theirs: {}", c.ours_label, c.theirs_label)
                });
                Line::from(vec![
                    Span::styled(
                        format!(" Conflict {} ", n + 1),
                        Style::new().fg(t.fg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(label, Style::new().fg(color)),
                    Span::styled(names, t.dimmed()),
                ])
                .render(area, buf);
            }
            Row::ConflictSide {
                conflict,
                theirs,
                text,
            } => {
                let choice = match &self.content {
                    Content::Conflicts { choices, .. } => {
                        choices.get(*conflict).copied().unwrap_or_default()
                    }
                    _ => Resolution::Unresolved,
                };
                let kept = match choice {
                    Resolution::Unresolved => None,
                    Resolution::Ours => Some(!theirs),
                    Resolution::Theirs => Some(*theirs),
                    Resolution::Both | Resolution::BothReversed => Some(true),
                };
                let (sign, color, bg) = if *theirs {
                    ("T", t.info, t.added_bg)
                } else {
                    ("O", t.accent, t.removed_bg)
                };
                let mut style = Style::new().fg(t.fg).bg(bg);
                if kept == Some(false) {
                    style = t.dimmed().add_modifier(Modifier::CROSSED_OUT);
                }
                buf.set_style(area, style);
                Line::from(vec![
                    Span::styled(
                        format!(" {sign} "),
                        Style::new().fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(self.moved(text), style),
                ])
                .render(area, buf);
            }
            Row::ConflictBase(text) => {
                Line::styled(
                    format!(" | {}", self.moved(text)),
                    t.dimmed().add_modifier(Modifier::ITALIC),
                )
                .render(area, buf);
            }
        }
    }
}

impl Pane for DiffPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Diff
    }

    fn title(&self) -> String {
        match &self.content {
            Content::File { path, .. } => {
                format!("Diff {}", path.rsplit('/').next().unwrap_or(path))
            }
            Content::Commit {
                tree: Some(folder), ..
            } => format!("Changes in {}", folder_name(folder)),
            Content::Commit { oid, .. } => {
                format!("Commit {}", hefest_core::model::git::short(oid))
            }
            Content::Conflicts { path, .. } => {
                format!("Resolve {}", path.rsplit('/').next().unwrap_or(path))
            }
            _ => "Diff".into(),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        self.area = area;
        self.arrange(ctx.state.config.diff, usize::from(area.width));
        if area.height < 3 {
            return;
        }
        self.title_line(t)
            .render(Rect::new(area.x, area.y, area.width, 1), buf);
        let footer = area.bottom() - 1;
        let hint = match &self.confirm {
            Some(_) => Line::styled(
                " Discard the selected changes? Press d again",
                Style::new().fg(t.warn),
            ),
            None => Line::styled(format!(" {}", self.hints()), t.dimmed()),
        };
        hint.render(Rect::new(area.x, footer, area.width, 1), buf);
        let mut list = Rect::new(area.x, area.y + 1, area.width, area.height - 2);
        self.height = usize::from(list.height).max(1);
        let h = self.height;
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + h {
            self.scroll = self.cursor + 1 - h;
        }
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(h));
        let changes = matches!(self.content, Content::File { .. } | Content::Commit { .. });
        if changes && self.rows.len() > h && list.width > 20 {
            list.width -= 1;
            self.render_overview(Rect::new(list.right(), list.y, 1, list.height), buf, ctx);
        }
        let last_number = |f: &ReviewFile| {
            let numbers = f.review.lines.iter().rev().take(2_000);
            numbers.filter_map(|l| l.new.max(l.old)).max()
        };
        let max_line = self.files.iter().filter_map(last_number).max().unwrap_or(1);
        let num_w = max_line.to_string().len();
        let wide = usize::from(list.width);
        let room = match (changes, self.split) {
            (true, true) => (wide / 2).min(wide.saturating_sub(wide / 2 + 1)),
            _ => wide,
        };
        let beside = match (changes, self.split) {
            (true, true) => num_w + 3,
            (true, false) => 2 * num_w + 4,
            _ => 3,
        };
        let most = self.widest.saturating_sub(room.saturating_sub(beside));
        self.hscroll = self.hscroll.min(most);
        let selection = self
            .anchor
            .map(|a| (a.min(self.cursor), a.max(self.cursor)));
        for i in self.scroll..(self.scroll + h).min(self.rows.len()) {
            let r = Rect::new(list.x, list.y + (i - self.scroll) as u16, list.width, 1);
            self.render_row(i, r, buf, ctx, num_w);
            let selected = selection.is_some_and(|(lo, hi)| (lo..=hi).contains(&i));
            if (i == self.cursor && ctx.focused) || selected {
                // Mark the cursor/selection in the first column without hiding the colors.
                let mark = if selected { "▌" } else { "▶" };
                let mark = if ctx.glyphs.unicode { mark } else { ">" };
                buf.set_string(
                    r.x,
                    r.y,
                    mark,
                    Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
                );
            }
        }
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        // The last request for a file may have led nowhere.
        self.land = Land::First;
        if let Some(req) = self.confirm.take() {
            if key.code == KeyCode::Char('d') {
                self.anchor = None;
                return PaneOutcome::Request(Request::Git(req));
            }
            if key.code == KeyCode::Esc {
                return PaneOutcome::Consumed; // just cancels the question
            }
        }
        let m = key.mods;
        if m.ctrl || m.cmd || m.alt {
            return PaneOutcome::Ignored;
        }
        let last = self.rows.len().saturating_sub(1);
        let page = self.height.saturating_sub(2).max(1);
        let conflicts = matches!(self.content, Content::Conflicts { .. });
        match key.code {
            KeyCode::Down | KeyCode::Up if m.shift => {
                if self.anchor.is_none() {
                    self.anchor = Some(self.cursor);
                }
                self.cursor = if key.code == KeyCode::Down {
                    (self.cursor + 1).min(last)
                } else {
                    self.cursor.saturating_sub(1)
                };
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.anchor = None;
                self.cursor = (self.cursor + 1).min(last);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.anchor = None;
                self.cursor = self.cursor.saturating_sub(1);
            }
            KeyCode::PageDown | KeyCode::Char(' ') => self.cursor = (self.cursor + page).min(last),
            KeyCode::PageUp => self.cursor = self.cursor.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => self.cursor = 0,
            KeyCode::End | KeyCode::Char('G') => self.cursor = last,
            KeyCode::Right | KeyCode::Char('l') => self.hscroll += 8,
            KeyCode::Left | KeyCode::Char('h') => self.hscroll = self.hscroll.saturating_sub(8),
            KeyCode::Char(c @ ('n' | 'N' | 'p')) => {
                self.anchor = None;
                let forward = c == 'n';
                if !self.next_stop(forward, false) && !conflicts {
                    let commit = matches!(self.content, Content::Commit { .. });
                    if !commit {
                        // Past the last change: on to the next file.
                        return self
                            .next_file(forward, if forward { Land::First } else { Land::Last });
                    }
                }
            }
            KeyCode::Char(c @ (']' | '[')) => return self.next_file(c == ']', Land::First),
            KeyCode::Esc if self.anchor.is_some() => self.anchor = None,
            KeyCode::Esc => return PaneOutcome::Request(Request::Close),
            KeyCode::Char('v') | KeyCode::Tab if !conflicts => {
                let split = !self.split;
                self.layout = Some(if split {
                    DiffLayout::SideBySide
                } else {
                    DiffLayout::Unified
                });
                self.rearrange(|p| p.split = split);
            }
            KeyCode::Char('f') if !conflicts => {
                let whole = !self.is_whole();
                self.whole = Some(whole);
                self.rearrange(|p| p.fold_all(!whole));
            }
            KeyCode::Char('e') if !conflicts => {
                let near = match self.spot() {
                    Spot::Hunk(f, h) => Some((f, h)),
                    Spot::Line((f, i)) => self.files[f].review.nearest(i).map(|h| (f, h)),
                    _ => None,
                };
                if let Some((f, h)) = near {
                    self.rearrange(|p| {
                        p.files[f].review.show_around(h);
                    });
                }
            }
            KeyCode::Char('y') if !conflicts => {
                let text = self.copied();
                if !text.is_empty() {
                    self.anchor = None;
                    return PaneOutcome::Request(Request::Copy(text));
                }
            }
            KeyCode::Enter if self.fold_at(self.cursor).is_some() => self.unfold(self.cursor),
            KeyCode::Char(c @ ('s' | 'u' | 'd')) if !conflicts => return self.line_op(c),
            KeyCode::Char(c @ ('o' | 't' | 'b' | 'B' | 'x' | 'w')) if conflicts => {
                return self.conflict_key(c);
            }
            KeyCode::Char('o') | KeyCode::Enter => {
                // Open the file at the line under the cursor.
                let (Some(dir), Some(path)) = (&self.workdir, self.path_at(self.cursor)) else {
                    return PaneOutcome::Ignored;
                };
                let line = self
                    .new_line_at(self.cursor)
                    .map(|n| n.saturating_sub(1) as usize);
                return PaneOutcome::Action(Action::OpenFile {
                    path: path.split('/').fold(dir.clone(), |p, c| p.join(c)),
                    line,
                });
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        let list_y = self.area.y + 1;
        match mouse.kind {
            // With shift, or on a trackpad: sideways. Drawing sees to it that it is not too far.
            MouseKind::ScrollLeft => self.hscroll = self.hscroll.saturating_sub(6),
            MouseKind::ScrollRight => self.hscroll += 6,
            MouseKind::ScrollUp if mouse.mods.shift => {
                self.hscroll = self.hscroll.saturating_sub(6);
            }
            MouseKind::ScrollDown if mouse.mods.shift => self.hscroll += 6,
            MouseKind::ScrollDown => {
                self.scroll = (self.scroll + 3).min(self.rows.len().saturating_sub(1));
                self.cursor = self.cursor.max(self.scroll);
            }
            MouseKind::ScrollUp => {
                self.scroll = self.scroll.saturating_sub(3);
                self.cursor = self.cursor.min(self.scroll + self.height.saturating_sub(1));
            }
            MouseKind::Down(MouseButton::Left) if mouse.y >= list_y => {
                let i = self.scroll + usize::from(mouse.y - list_y);
                if i < self.rows.len() {
                    if mouse.mods.shift {
                        self.anchor.get_or_insert(self.cursor);
                    } else {
                        self.anchor = None;
                    }
                    self.cursor = i;
                    if self.fold_at(i).is_some() {
                        self.unfold(i);
                    } else if clicks >= 2 {
                        return self.handle_key(Key::plain(KeyCode::Enter));
                    }
                }
            }
            MouseKind::Drag(MouseButton::Left) if mouse.y >= list_y => {
                let i = (self.scroll + usize::from(mouse.y - list_y))
                    .min(self.rows.len().saturating_sub(1));
                self.anchor.get_or_insert(self.cursor);
                self.cursor = i;
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::Diff {
                workdir,
                content,
                place,
            } => self.set(workdir, content, place),
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }
}

impl DiffPane {
    /// Down the right edge: where in all of it the changes are, and what is on the screen.
    fn render_overview(&self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let (t, h) = (ctx.theme, usize::from(area.height));
        let mut marks: Vec<Option<Color>> = vec![None; h];
        for (i, row) in self.rows.iter().enumerate() {
            let Row::Code(f, row @ (ReviewRow::Line(_) | ReviewRow::Pair(..))) = row else {
                continue;
            };
            let kind = |i: usize| self.files[*f].review.lines[i].kind;
            let color = match *row {
                ReviewRow::Pair(Some(l), Some(r)) if l != r => t.modified,
                row => match row.line().map(kind) {
                    Some(LineKind::Added) => t.added,
                    Some(LineKind::Removed) => t.removed,
                    _ => continue,
                },
            };
            let mark = &mut marks[i * h / self.rows.len()];
            *mark = Some(if mark.is_some_and(|m| m != color) {
                t.modified
            } else {
                color
            });
        }
        let (bar, mark) = if ctx.glyphs.unicode {
            ("▕", "▐")
        } else {
            ("|", "#")
        };
        let shown = self.scroll * h / self.rows.len()
            ..=(self.scroll + h).min(self.rows.len()).saturating_sub(1) * h / self.rows.len();
        for (y, color) in marks.into_iter().enumerate() {
            let at = (area.x, area.y + y as u16);
            match color {
                Some(c) => buf.set_string(at.0, at.1, mark, Style::new().fg(c)),
                None if shown.contains(&y) => {
                    buf.set_string(at.0, at.1, bar, Style::new().fg(t.dim));
                }
                None => {}
            }
        }
    }

    /// The repo-relative file a row belongs to.
    fn path_at(&self, row: usize) -> Option<String> {
        match &self.content {
            Content::File { path, .. } | Content::Conflicts { path, .. } => Some(path.clone()),
            Content::Commit { .. } => {
                let f = match self.rows.get(row)? {
                    Row::File(f) | Row::Code(f, _) => *f,
                    _ => return None,
                };
                Some(self.files[f].path.clone())
            }
            _ => None,
        }
    }

    /// The new-side line number at a row, for opening the file there.
    fn new_line_at(&self, row: usize) -> Option<u32> {
        let (f, line) = match self.rows.get(row)? {
            Row::Code(f, ReviewRow::Hunk(h)) => (*f, self.files[*f].review.first_change(*h)),
            Row::Code(f, row) => (*f, row.line()?),
            _ => return None,
        };
        Some(self.files[f].review.new_number(line))
    }

    fn fold_at(&self, row: usize) -> Option<(usize, usize)> {
        match self.rows.get(row)? {
            Row::Code(f, ReviewRow::Fold(n)) => Some((*f, *n)),
            _ => None,
        }
    }

    fn unfold(&mut self, row: usize) {
        if let Some((f, n)) = self.fold_at(row) {
            self.rearrange(|p| p.files[f].review.show(n, Show::All));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Glyphs;
    use hefest_core::config::{Config, ThemeName};
    use hefest_core::model::git::FileDiffView;
    use hefest_tui_state::{AppState, Keymap};

    fn file(old: &str, new: &str) -> PaneMsg {
        named("a.rs", old, new)
    }

    fn named(path: &str, old: &str, new: &str) -> PaneMsg {
        PaneMsg::Diff {
            workdir: PathBuf::from("/r"),
            content: DiffContent::File {
                file: Box::new(ReviewFile::of(FileDiffView {
                    path: path.into(),
                    side: Side::Unstaged,
                    diff: hefest_diff::diff(old, new, 3),
                    text: new.into(),
                    binary: false,
                    crlf_worktree: false,
                })),
                side: Side::Unstaged,
            },
            place: Some((2, 7)),
        }
    }

    #[test]
    fn long_lines_scroll_sideways_as_far_as_they_go() {
        let line: String = (0..40).map(|i| format!("w{i:02} ")).collect();
        let mut p = DiffPane::default();
        p.on_message(file("short\n", &format!("{line}\n")));
        let config = DiffConfig::default();
        let seen = |p: &mut DiffPane| draw(p, 80, 8, config).join("\n");
        assert!(seen(&mut p).contains("w00") && !seen(&mut p).contains("w39"));
        let wheel = |kind, shift| Mouse {
            kind,
            x: 20,
            y: 3,
            mods: hefest_core::Mods {
                shift,
                ..hefest_core::Mods::NONE
            },
        };
        p.handle_mouse(wheel(MouseKind::ScrollRight, false), 1);
        p.handle_mouse(wheel(MouseKind::ScrollDown, true), 1);
        assert!(!seen(&mut p).contains("w02"));
        for _ in 0..100 {
            p.handle_key(Key::plain(KeyCode::Right));
        }
        // The end is seen, and one step leads back from it.
        assert!(seen(&mut p).contains("w39"));
        p.handle_mouse(wheel(MouseKind::ScrollLeft, false), 1);
        assert!(!seen(&mut p).contains("w39"));
        for _ in 0..40 {
            p.handle_mouse(wheel(MouseKind::ScrollUp, true), 1);
        }
        assert!(seen(&mut p).contains("w00"));
    }

    /// Lines 20 and 60 of 100 are changed.
    fn long() -> (String, String) {
        let old: String = (1..=100).map(|i| format!("let x{i} = {i};\n")).collect();
        let new = old
            .replace("let x20 = 20;", "let twenty = 20;")
            .replace("let x60 = 60;", "let sixty = 60;");
        (old, new)
    }

    /// Draws the pane and returns its lines.
    fn draw(p: &mut DiffPane, width: u16, height: u16, config: DiffConfig) -> Vec<String> {
        let config = Config {
            diff: config,
            ..Config::default()
        };
        let state = AppState::new(config, Keymap::default());
        let ctx = RenderCtx {
            focused: true,
            theme: &Theme::new(ThemeName::Dark, true),
            glyphs: &Glyphs::unicode(),
            state: &state,
        };
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        p.render(area, &mut buf, &ctx);
        let line = |y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..height).map(line).collect()
    }

    fn key(p: &mut DiffPane, k: &str) -> PaneOutcome {
        let mut last = PaneOutcome::Ignored;
        for k in Key::parse_seq(k).unwrap() {
            last = p.handle_key(k);
        }
        last
    }

    #[test]
    fn stage_hunk_and_selected_lines() {
        let mut p = DiffPane::new();
        p.on_message(file("a\nb\nc\n", "a\nB\nc\nd\n"));
        // Cursor starts on the hunk header.
        assert!(matches!(p.rows[p.cursor], Row::Code(0, ReviewRow::Hunk(0))));
        let PaneOutcome::Request(Request::Git(GitRequest::StageLines { lines, .. })) =
            key(&mut p, "s")
        else {
            panic!("expected stage request")
        };
        assert_eq!(lines.len(), 3, "b removed, B and d added");
        // Select just the "-b" line.
        key(&mut p, "j");
        assert_eq!(p.rows[p.cursor], Row::Code(0, ReviewRow::Line(1)));
        key(&mut p, "shift+down shift+up");
        let PaneOutcome::Request(Request::Git(GitRequest::StageLines { lines, .. })) =
            key(&mut p, "s")
        else {
            panic!("expected stage request")
        };
        assert_eq!(
            lines,
            vec![PickedLine {
                added: false,
                line: 2,
                text: "b".into()
            }]
        );
        // Discard asks first.
        assert_eq!(key(&mut p, "d"), PaneOutcome::Consumed);
        assert!(matches!(
            key(&mut p, "d"),
            PaneOutcome::Request(Request::Git(GitRequest::DiscardLines { .. }))
        ));
    }

    #[test]
    fn side_by_side_where_it_fits_and_as_chosen() {
        let mut p = DiffPane::new();
        p.on_message(file("a\nb\nc\n", "a\nB\nc\n"));
        let pair = Row::Code(0, ReviewRow::Pair(Some(1), Some(2)));
        let auto = DiffConfig::default();
        let wide = draw(&mut p, 120, 10, auto);
        assert!(p.rows.contains(&pair));
        assert!(wide[0].contains("+1 -1  file 2 of 7"), "{}", wide[0]);
        let line = wide.iter().find(|l| l.contains("- b")).unwrap();
        assert!(line.contains("│2 + B"), "{line}");
        draw(&mut p, 60, 10, auto);
        assert!(!p.rows.contains(&pair));
        // A choice holds at any width; the cursor stays on the change.
        key(&mut p, "v");
        draw(&mut p, 60, 10, auto);
        assert!(p.rows.contains(&pair));
        assert_eq!(p.rows[p.cursor], Row::Code(0, ReviewRow::Hunk(0)));
        key(&mut p, "v");
        draw(&mut p, 120, 10, auto);
        assert!(!p.rows.contains(&pair));

        let mut p = DiffPane::new();
        p.on_message(file("a\nb\nc\n", "a\nB\nc\n"));
        let config = DiffConfig {
            view: DiffLayout::Unified,
            whole_file: false,
        };
        draw(&mut p, 120, 10, config);
        assert!(!p.rows.contains(&pair));
    }

    #[test]
    fn folds_open_and_the_cursor_stays_where_it_was() {
        let (old, new) = long();
        let config = DiffConfig::default();
        let mut p = DiffPane::new();
        p.on_message(file(&old, &new));
        let screen = draw(&mut p, 80, 20, config);
        assert!(screen[1].contains("⋯ 16 unchanged lines"), "{screen:?}");
        assert!(screen[5].contains("Change 1 of 2  line 20"), "{screen:?}");
        // On to the second change, and the whole file around it.
        key(&mut p, "n");
        let at = |p: &DiffPane| (p.cursor - p.scroll, p.rows[p.cursor].clone());
        let before = at(&p);
        assert_eq!(before, (LEAD, Row::Code(0, ReviewRow::Hunk(1))));
        key(&mut p, "f");
        assert_eq!(at(&p), before);
        assert!(p.fold_at(0).is_none() && p.rows.len() == 104);
        let screen = draw(&mut p, 80, 20, config);
        assert!(screen[1].contains("let x55"), "{screen:?}");
        // The mark of the change on the right edge.
        assert!(screen.iter().any(|l| l.ends_with('▐')));
        key(&mut p, "f");
        assert_eq!(at(&p), before);

        // `e` shows more around it, enter all that a fold hides.
        key(&mut p, "e");
        assert_eq!(p.rows[p.cursor], before.1);
        assert_eq!(p.files[0].review.hidden(1), 13);
        key(&mut p, "g enter");
        assert_eq!(p.rows[p.cursor], Row::Code(0, ReviewRow::Line(0)));
        // A line between the hunks belongs to none.
        assert!(matches!(
            key(&mut p, "s"),
            PaneOutcome::Action(Action::SetStatus { .. })
        ));
        let PaneOutcome::Action(Action::OpenFile { line, .. }) = key(&mut p, "enter") else {
            panic!("expected the file")
        };
        assert_eq!(line, Some(0));

        // Read again after a change was staged: still open, at the same line.
        key(&mut p, "n");
        let index = old.replace("let x20 = 20;", "let twenty = 20;");
        p.on_message(file(&index, &new));
        assert_eq!(p.files[0].review.hunks(), 1);
        assert!(!p.files[0].review.is_whole());
        assert_eq!(p.rows[0], Row::Code(0, ReviewRow::Line(0)));

        // The whole file at once, if it is configured so.
        let mut p = DiffPane::new();
        p.on_message(file(&old, &new));
        let config = DiffConfig {
            whole_file: true,
            ..config
        };
        let screen = draw(&mut p, 80, 20, config);
        assert!(p.files[0].review.is_whole());
        assert!(screen[5].contains("Change 1 of 2"), "{screen:?}");
    }

    #[test]
    fn past_the_last_change_is_the_next_file() {
        let (old, new) = long();
        let mut p = DiffPane::new();
        p.on_message(file(&old, &new));
        key(&mut p, "n");
        let next = |forward| PaneOutcome::Request(Request::Git(GitRequest::NextDiff { forward }));
        assert_eq!(key(&mut p, "n"), next(true));
        p.on_message(named("b.rs", &old, &new));
        assert_eq!(p.rows[p.cursor], Row::Code(0, ReviewRow::Hunk(0)));
        // Back: the last change of the file before.
        assert_eq!(key(&mut p, "shift+n"), next(false));
        p.on_message(file(&old, &new));
        assert_eq!(p.rows[p.cursor], Row::Code(0, ReviewRow::Hunk(1)));
        assert_eq!(key(&mut p, "["), next(false));
        assert_eq!(key(&mut p, "]"), next(true));
        // All of it was staged.
        p.on_message(file(&new, &new));
        let screen = draw(&mut p, 80, 10, DiffConfig::default());
        assert!(screen[1].contains("No changes are left here"));
        assert_eq!(key(&mut p, "n"), next(true));
    }

    #[test]
    fn a_new_file_gets_all_the_room() {
        let mut p = DiffPane::new();
        p.on_message(file("", "a\nb\n"));
        draw(&mut p, 120, 10, DiffConfig::default());
        let line = Row::Code(0, ReviewRow::Line(0));
        assert!(p.split && p.rows.contains(&line));
        key(&mut p, "v v");
        assert!(p.split && !p.rows.contains(&line));
    }

    #[test]
    fn code_is_colored_and_lines_are_copied() {
        let mut p = DiffPane::new();
        p.on_message(file("let a = 1;\n", "let b = 1;\nlet c = 2;\n"));
        let t = Theme::new(ThemeName::Dark, true);
        let spans = p.text_spans((0, 1), &t, t.text(), Some(t.added_word_bg));
        assert_eq!(
            spans[0],
            (
                "let".into(),
                t.text().patch(t.hl(hefest_editor::Hl::Keyword))
            )
        );
        assert!(
            spans
                .iter()
                .any(|(s, style)| s == "b" && style.bg == Some(t.added_word_bg))
        );
        key(&mut p, "j shift+down shift+down");
        // Git being asked again meanwhile changes nothing.
        p.on_message(file("let a = 1;\n", "let b = 1;\nlet c = 2;\n"));
        let copied = |text: &str| PaneOutcome::Request(Request::Copy(text.into()));
        assert_eq!(key(&mut p, "y"), copied("let b = 1;\nlet c = 2;\n"));
        key(&mut p, "g j");
        assert_eq!(key(&mut p, "y"), copied("let a = 1;\n"));
    }

    #[test]
    fn resolve_conflicts_in_order() {
        let mut p = DiffPane::new();
        let text = "x\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> topic\ny\n<<<<<<< HEAD\n1\n=======\n2\n>>>>>>> topic\n";
        p.on_message(PaneMsg::Diff {
            workdir: PathBuf::from("/r"),
            content: DiffContent::Conflicts {
                path: "f".into(),
                text: text.into(),
            },
            place: None,
        });
        assert!(matches!(p.rows[p.cursor], Row::ConflictHead(0)));
        key(&mut p, "t"); // theirs, moves to conflict 2
        assert!(matches!(p.rows[p.cursor], Row::ConflictHead(1)));
        let PaneOutcome::Request(Request::Git(GitRequest::Resolve { done, .. })) = key(&mut p, "w")
        else {
            panic!()
        };
        assert!(!done);
        key(&mut p, "b");
        let PaneOutcome::Request(Request::Git(GitRequest::Resolve { text, done, .. })) =
            key(&mut p, "w")
        else {
            panic!()
        };
        assert!(done);
        assert_eq!(text, "x\ntheirs\ny\n1\n2\n");
    }
}
