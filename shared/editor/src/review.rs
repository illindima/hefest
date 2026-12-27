//! A file's changes, ready to be read: every line of the file, of which the unchanged ones
//! away from any change are folded until somebody asks for them. The app and the terminal
//! version draw the same rows.

use std::ops::Range;
use std::path::Path;

use hefest_core::model::git::FileDiffView;
use hefest_diff::{FileDiff, FilePatch, FileStatus, LineKind, word_diff};

use crate::syntax::{Hl, highlight_text};

/// Lines a press of "more" shows.
pub const MORE: usize = 20;
/// Fewer hidden lines than this are shown: the row that says so takes a line as well.
const WORTH_FOLDING: usize = 3;
/// Lines that get syntax colors, over all files shown together.
pub const MAX_COLORED: usize = 20_000;

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewLine {
    pub kind: LineKind,
    /// 1-based numbers in the old and in the new file.
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// Without its line break.
    pub text: String,
    /// The last line of a file that does not end with a line break.
    pub unended: bool,
    /// What changed within the line, against the one beside it.
    pub words: Vec<Range<usize>>,
    pub colors: Vec<(Range<usize>, Hl)>,
}

#[derive(Debug, Clone, PartialEq)]
struct Hunk {
    /// Its lines, the unchanged ones around the changes included.
    all: Range<usize>,
    /// From the first changed line to the last.
    changed: Range<usize>,
}

/// One row to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewRow {
    /// Hidden unchanged lines: number of the fold.
    Fold(usize),
    /// Lines are left out here that are not known (a commit too large to load them).
    Gap,
    /// Stands above the first change of a hunk.
    Hunk(usize),
    Line(usize),
    /// Side by side: the old line and the new one.
    Pair(Option<usize>, Option<usize>),
}

impl ReviewRow {
    /// The line shown on the row; side by side the new one, if there is one.
    pub fn line(self) -> Option<usize> {
        match self {
            Self::Line(i) => Some(i),
            Self::Pair(l, r) => r.or(l),
            _ => None,
        }
    }

    pub fn has(self, line: usize) -> bool {
        match self {
            Self::Line(i) => i == line,
            Self::Pair(l, r) => l == Some(line) || r == Some(line),
            _ => false,
        }
    }
}

/// Which hidden lines of a fold to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// Some that follow the code above the fold.
    Below,
    /// Some that lead to the code below it.
    Above,
    All,
}

/// A changed file, on its own or as part of a commit.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewFile {
    pub path: String,
    /// Where a renamed or copied file came from.
    pub from: Option<String>,
    /// What a commit did to it.
    pub status: Option<FileStatus>,
    pub binary: bool,
    pub review: Review,
}

impl ReviewFile {
    /// Slow, as all of these: they read code.
    pub fn of(view: FileDiffView) -> Self {
        let mut review = Review::new(view.diff, (!view.binary).then_some(&view.text));
        review.color(Path::new(&view.path), &mut MAX_COLORED.clone());
        Self {
            path: view.path,
            from: None,
            status: None,
            binary: view.binary,
            review,
        }
    }

    pub fn of_commit(files: Vec<FilePatch>) -> Vec<Self> {
        let mut left = MAX_COLORED;
        let one = |f: FilePatch| {
            let path = f.path().to_string();
            let mut review = Review::new(f.diff, f.text.as_deref());
            review.color(Path::new(&path), &mut left);
            let moved = matches!(f.status, FileStatus::Renamed | FileStatus::Copied);
            Self {
                from: moved.then_some(f.old_path),
                status: Some(f.status),
                binary: f.binary,
                path,
                review,
            }
        };
        files.into_iter().map(one).collect()
    }

    /// The path, and what it was before.
    pub fn title(&self) -> String {
        match &self.from {
            Some(from) => format!("{from} → {}", self.path),
            None => self.path.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Review {
    pub lines: Vec<ReviewLine>,
    pub added: u32,
    pub removed: u32,
    hunks: Vec<Hunk>,
    /// Hidden lines, in order.
    folds: Vec<Range<usize>>,
    /// The lines between the hunks are here, too.
    complete: bool,
    /// Somebody asked for more than is shown at first.
    opened: bool,
}

impl Review {
    /// `text` is the whole new file, from which the lines come that `diff` leaves out.
    pub fn new(diff: FileDiff, text: Option<&str>) -> Self {
        let rest = text.map(hefest_diff::split_lines);
        // A text the diff was not made from is of no use.
        let rest = rest.filter(|rest| {
            let last = diff.hunks.last();
            last.is_none_or(|h| (h.new_start + h.new_len) as usize <= rest.len())
        });
        let mut out = Self {
            added: diff.added,
            removed: diff.removed,
            complete: rest.is_some(),
            ..Self::default()
        };
        // Lines of either file that are done.
        let (mut old, mut new) = (0u32, 0u32);
        for hunk in diff.hunks {
            if let Some(rest) = &rest {
                out.unchanged(rest, &mut old, &mut new, hunk.new_start);
            }
            let start = out.lines.len();
            old = hunk.old_start + hunk.old_len;
            new = hunk.new_start + hunk.new_len;
            out.lines.extend(hunk.lines.into_iter().map(|l| {
                let mut line = ReviewLine::of(l.kind, &l.raw);
                (line.old, line.new) = (l.old, l.new);
                line
            }));
            let is_change = |l: &ReviewLine| l.kind != LineKind::Context;
            let lines = &out.lines[start..];
            let first = lines.iter().position(is_change).unwrap_or(0);
            let last = lines.iter().rposition(is_change).map_or(first, |i| i + 1);
            out.hunks.push(Hunk {
                all: start..out.lines.len(),
                changed: start + first..start + last,
            });
        }
        if let Some(rest) = &rest {
            out.unchanged(rest, &mut old, &mut new, rest.len() as u32);
        }
        out.compare_words();
        out.fold_again();
        out
    }

    /// Adds the lines up to `end` of the new file, which are the same in both.
    fn unchanged(&mut self, rest: &[&str], old: &mut u32, new: &mut u32, end: u32) {
        while *new < end {
            let mut line = ReviewLine::of(LineKind::Context, rest[*new as usize]);
            *old += 1;
            *new += 1;
            (line.old, line.new) = (Some(*old), Some(*new));
            self.lines.push(line);
        }
    }

    fn compare_words(&mut self) {
        for h in 0..self.hunks.len() {
            for (l, r) in self.pairs(self.hunks[h].changed.clone()) {
                if let (Some(l), Some(r)) = (l, r)
                    && l != r
                {
                    let (a, b) = word_diff(&self.lines[l].text, &self.lines[r].text);
                    self.lines[l].words = a;
                    self.lines[r].words = b;
                }
            }
        }
    }

    /// Lines side by side: what was removed stands beside what was added in its place.
    fn pairs(&self, lines: Range<usize>) -> Vec<(Option<usize>, Option<usize>)> {
        let mut out = Vec::with_capacity(lines.len());
        let run = |from: usize, kind| {
            let same = |i: &usize| self.lines[*i].kind == kind;
            from + (from..lines.end).take_while(same).count()
        };
        let mut i = lines.start;
        while i < lines.end {
            if self.lines[i].kind == LineKind::Context {
                out.push((Some(i), Some(i)));
                i += 1;
                continue;
            }
            let added = run(i, LineKind::Removed);
            let end = run(added, LineKind::Added);
            for k in 0..(added - i).max(end - added) {
                let (l, r) = (i + k, added + k);
                out.push(((l < added).then_some(l), (r < end).then_some(r)));
            }
            i = end;
        }
        out
    }

    /// Reads the lines as code. `left` counts down the lines there is time for. With the
    /// whole file at hand each side is read as a whole, so that a comment or a string that
    /// began far above is known as one. Slow: call it off the UI thread.
    pub fn color(&mut self, path: &Path, left: &mut usize) {
        let whole = 0..self.lines.len();
        let pieces: Vec<Range<usize>> = if self.complete && whole.len() <= *left {
            vec![whole]
        } else {
            self.hunks.iter().map(|h| h.all.clone()).collect()
        };
        for piece in pieces {
            if piece.len() > *left {
                break;
            }
            *left -= piece.len();
            for old in [true, false] {
                self.color_side(path, piece.clone(), old);
            }
        }
    }

    fn color_side(&mut self, path: &Path, lines: Range<usize>, old: bool) {
        let other = if old {
            LineKind::Added
        } else {
            LineKind::Removed
        };
        if old && !self.lines[lines.clone()].iter().any(|l| l.new.is_none()) {
            return; // the new side has all of them
        }
        let mut text = String::new();
        let mut starts = Vec::new();
        for i in lines {
            if self.lines[i].kind != other {
                starts.push((text.len(), i));
                text.push_str(&self.lines[i].text);
                text.push('\n');
            }
        }
        for s in highlight_text(path, &text) {
            let mut n = starts.partition_point(|(at, _)| *at <= s.start).max(1) - 1;
            while let Some(&(at, i)) = starts.get(n).filter(|(at, _)| *at < s.end) {
                let line = &mut self.lines[i];
                let range = s.start.saturating_sub(at)..(s.end - at).min(line.text.len());
                // Unchanged lines are on both sides; the new one counts.
                if (!old || line.kind == LineKind::Removed) && !range.is_empty() {
                    line.colors.push((range, s.hl));
                }
                n += 1;
            }
        }
    }

    // ---- what is shown ----------------------------------------------------------------

    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty()
    }

    pub fn hunks(&self) -> usize {
        self.hunks.len()
    }

    /// The lines of a hunk.
    pub fn hunk(&self, h: usize) -> Range<usize> {
        self.hunks[h].all.clone()
    }

    /// The first changed line of a hunk.
    pub fn first_change(&self, h: usize) -> usize {
        self.hunks[h].changed.start
    }

    /// The hunk a line belongs to.
    pub fn hunk_of(&self, line: usize) -> Option<usize> {
        self.hunks.iter().position(|h| h.all.contains(&line))
    }

    /// The hunk nearest to a line.
    pub fn nearest(&self, line: usize) -> Option<usize> {
        let away = |h: &Hunk| {
            let c = &h.changed;
            c.start.saturating_sub(line) + (line + 1).saturating_sub(c.end)
        };
        (0..self.hunks.len()).min_by_key(|&h| away(&self.hunks[h]))
    }

    /// How many lines a fold hides.
    pub fn hidden(&self, fold: usize) -> usize {
        self.folds.get(fold).map_or(0, Range::len)
    }

    /// Whether the fold has shown code above and below it.
    pub fn fold_ends(&self, fold: usize) -> (bool, bool) {
        let Some(f) = self.folds.get(fold) else {
            return (false, false);
        };
        (f.start > 0, f.end < self.lines.len())
    }

    /// A new file, or a deleted one: there is nothing to put beside it.
    pub fn is_one_sided(&self) -> bool {
        let kind = self.lines.first().map(|l| l.kind);
        kind != Some(LineKind::Context) && self.lines.iter().all(|l| Some(l.kind) == kind)
    }

    /// Whether every line of the file is shown.
    pub fn is_whole(&self) -> bool {
        self.complete && self.folds.is_empty()
    }

    pub fn rows(&self, split: bool) -> Vec<ReviewRow> {
        let mut rows = Vec::new();
        let mut folds = self.folds.iter().enumerate().peekable();
        let mut hunks = self.hunks.iter().enumerate().peekable();
        let mut i = 0;
        while i < self.lines.len() {
            if let Some((n, fold)) = folds.next_if(|(_, f)| f.start == i) {
                rows.push(ReviewRow::Fold(n));
                i = fold.end;
                continue;
            }
            if let Some((_, h)) = hunks.peek()
                && !self.complete
                && h.all.start == i
                && self.lines[i].new.or(self.lines[i].old) != Some(1)
            {
                rows.push(ReviewRow::Gap);
            }
            if let Some((n, h)) = hunks.next_if(|(_, h)| h.changed.start == i) {
                rows.push(ReviewRow::Hunk(n));
                if split {
                    let pairs = self.pairs(h.changed.clone()).into_iter();
                    rows.extend(pairs.map(|(l, r)| ReviewRow::Pair(l, r)));
                } else {
                    rows.extend(h.changed.clone().map(ReviewRow::Line));
                }
                i = h.changed.end.max(i + 1);
                continue;
            }
            rows.push(if split {
                ReviewRow::Pair(Some(i), Some(i))
            } else {
                ReviewRow::Line(i)
            });
            i += 1;
        }
        rows
    }

    /// The row of a line, or of the fold that hides it.
    pub fn row_of(&self, rows: &[ReviewRow], line: usize) -> Option<usize> {
        let hides = |n: usize| self.folds.get(n).is_some_and(|f| f.contains(&line));
        rows.iter().position(|row| match row {
            ReviewRow::Fold(n) => hides(*n),
            row => row.has(line),
        })
    }

    /// The first line a fold hides.
    pub fn first_hidden(&self, fold: usize) -> usize {
        self.folds.get(fold).map_or(0, |f| f.start)
    }

    /// Shows hidden lines of a fold.
    pub fn show(&mut self, fold: usize, what: Show) {
        let Some(f) = self.folds.get_mut(fold) else {
            return;
        };
        match what {
            Show::Below => f.start = (f.start + MORE).min(f.end),
            Show::Above => f.end = f.end.saturating_sub(MORE).max(f.start),
            Show::All => f.start = f.end,
        }
        self.opened = true;
        self.folds.retain(|f| f.len() >= WORTH_FOLDING);
    }

    /// Shows more lines on both sides of a hunk. False: there are no more.
    pub fn show_around(&mut self, hunk: usize) -> bool {
        let Some(h) = self.hunks.get(hunk).map(|h| h.all.clone()) else {
            return false;
        };
        let after = self.folds.iter().position(|f| f.start >= h.end);
        let before = self.folds.iter().rposition(|f| f.end <= h.start);
        // The later one first: showing a fold's last lines renumbers those after it.
        if let Some(f) = after {
            self.show(f, Show::Below);
        }
        if let Some(f) = before {
            self.show(f, Show::Above);
        }
        after.is_some() || before.is_some()
    }

    pub fn show_all(&mut self) {
        self.opened = true;
        self.folds.clear();
    }

    /// Hides everything again that is hidden at first.
    pub fn fold_again(&mut self) {
        self.opened = false;
        self.folds.clear();
        if !self.complete {
            return;
        }
        let mut at = 0;
        let ends = self.hunks.iter().map(|h| (h.all.start, h.all.end));
        for (end, next) in ends.chain([(self.lines.len(), 0)]) {
            if end.saturating_sub(at) >= WORTH_FOLDING && !self.hunks.is_empty() {
                self.folds.push(at..end);
            }
            at = next;
        }
    }

    /// The same file was read again: what had been opened in `old` stays open.
    pub fn open_like(&mut self, old: &Review) {
        if !old.opened || !self.complete {
            return;
        }
        if old.is_whole() {
            return self.show_all();
        }
        let hidden: Vec<Range<u32>> = old
            .folds
            .iter()
            .filter_map(|f| Some(old.lines[f.start].new?..old.lines[f.end - 1].new? + 1))
            .collect();
        let mut folds: Vec<Range<usize>> = Vec::new();
        for i in self.folds.iter().flat_map(Clone::clone) {
            let was = |n: u32| hidden.iter().any(|h| h.contains(&n));
            if self.lines[i].new.is_some_and(was) {
                match folds.last_mut().filter(|f| f.end == i) {
                    Some(f) => f.end += 1,
                    None => folds.push(i..i + 1),
                }
            }
        }
        folds.retain(|f| f.len() >= WORTH_FOLDING);
        self.folds = folds;
        self.opened = true;
    }

    /// The line with this number in the new file, or the next one.
    pub fn at_new(&self, number: u32) -> Option<usize> {
        let at_least = |l: &ReviewLine| l.new.is_some_and(|n| n >= number);
        self.lines.iter().position(at_least)
    }

    /// The number of a line in the new file. A removed one stands before the next line
    /// that is still there.
    pub fn new_number(&self, line: usize) -> u32 {
        let after = self.lines.get(line..).unwrap_or_default();
        let before = self.lines[..line.min(self.lines.len())].iter().rev();
        let next = after.iter().find_map(|l| l.new);
        next.or_else(|| before.filter_map(|l| l.new).next().map(|n| n + 1))
            .unwrap_or(1)
    }
}

impl ReviewLine {
    fn of(kind: LineKind, raw: &str) -> Self {
        let text = raw.strip_suffix('\n').unwrap_or(raw);
        let text = text.strip_suffix('\r').unwrap_or(text);
        Self {
            kind,
            old: None,
            new: None,
            text: text.to_string(),
            unended: !raw.ends_with('\n'),
            words: Vec::new(),
            colors: Vec::new(),
        }
    }
}

/// Lines to copy: as they are now, unless all of them are gone.
pub fn copied<'a>(lines: impl Iterator<Item = &'a ReviewLine>) -> String {
    let lines: Vec<_> = lines.collect();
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn numbered(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    fn review(old: &str, new: &str) -> Review {
        Review::new(hefest_diff::diff(old, new, 3), Some(new))
    }

    /// Two changes in a file of 100 lines.
    fn two() -> Review {
        let old = numbered(100);
        let new = old
            .replace("line 20\n", "twenty\nand more\n")
            .replace("line 60\n", "");
        review(&old, &new)
    }

    /// The rows as text: `·9` folds nine lines.
    fn drawn(r: &Review, split: bool) -> Vec<String> {
        let text = |i: Option<usize>| i.map_or("", |i| r.lines[i].text.as_str());
        r.rows(split)
            .into_iter()
            .map(|row| match row {
                ReviewRow::Fold(f) => format!("·{}", r.hidden(f)),
                ReviewRow::Gap => "gap".into(),
                ReviewRow::Hunk(h) => format!("@{h}"),
                ReviewRow::Line(i) => text(Some(i)).into(),
                ReviewRow::Pair(a, b) => format!("{}|{}", text(a), text(b)),
            })
            .collect()
    }

    #[test]
    fn unchanged_lines_are_folded_and_the_hunk_stands_above_its_change() {
        let r = two();
        assert_eq!(
            drawn(&r, false),
            [
                "·16", "line 17", "line 18", "line 19", "@0", "line 20", "twenty", "and more",
                "line 21", "line 22", "line 23", "·33", "line 57", "line 58", "line 59", "@1",
                "line 60", "line 61", "line 62", "line 63", "·37",
            ]
        );
        let split = drawn(&r, true);
        assert_eq!(split[4..7], ["@0", "line 20|twenty", "|and more"]);
        assert_eq!(split[split.len() - 5], "line 60|");
        // Numbers of lines the diff itself does not have.
        let rows = r.rows(false);
        let row = |line| r.row_of(&rows, line);
        assert_eq!((row(3), row(16), row(19)), (Some(0), Some(1), Some(5)));
        assert_eq!((r.first_hidden(1), row(r.first_hidden(1))), (25, Some(11)));
        let last = r.lines.last().unwrap();
        assert_eq!((last.old, last.new), (Some(100), Some(100)));
        assert_eq!((r.lines[30].old, r.lines[30].new), (Some(29), Some(30)));
    }

    #[test]
    fn more_lines_are_shown_from_either_end_around_a_hunk_and_all() {
        let mut r = two();
        r.show(1, Show::Below);
        assert_eq!(r.hidden(1), 13);
        assert_eq!(r.fold_ends(1), (true, true));
        r.show(1, Show::Above);
        assert_eq!(r.folds.len(), 2, "thirteen lines are fewer than a step");
        assert_eq!(r.fold_ends(0), (false, true));

        let mut r = two();
        assert!(r.show_around(0));
        assert_eq!((r.folds.len(), r.hidden(0)), (2, 13));
        assert!(r.show_around(1) && r.show_around(1));
        assert!(!r.show_around(1) && r.is_whole());
        let all = drawn(&r, false);
        assert_eq!(all.len(), 100 + 2 + 2);
        assert_eq!(all[0], "line 1");

        r.fold_again();
        assert_eq!(drawn(&r, false), drawn(&two(), false));
        r.show_all();
        assert_eq!(drawn(&r, false), all);
        // Two lines are not worth a fold.
        let old = numbered(9);
        assert!(review(&old, &old.replace("line 6\n", "six\n")).is_whole());
    }

    #[test]
    fn what_was_opened_stays_open_when_the_file_is_read_again() {
        let mut old = two();
        old.show(2, Show::Below);
        // The first change is staged: it is no longer one.
        let new = numbered(100)
            .replace("line 20\n", "twenty\nand more\n")
            .replace("line 60\n", "");
        let index = numbered(100).replace("line 20\n", "twenty\nand more\n");
        let mut now = review(&index, &new);
        assert_eq!(now.hidden(0), 57);
        now.open_like(&old);
        let rows = drawn(&now, false);
        // Around line 20 it stays as it was; nothing jumps away.
        assert_eq!(rows[..2], ["·16", "line 17"]);
        assert!(rows.contains(&"twenty".to_string()) && rows.contains(&"line 80".to_string()));
        assert!(!rows.contains(&"line 90".to_string()));
        // Nothing was opened: it is folded as at first.
        let mut plain = review(&index, &new);
        plain.open_like(&two());
        assert_eq!(plain.hidden(0), 57);
        old.show_all();
        plain.open_like(&old);
        assert!(plain.is_whole());
    }

    #[test]
    fn a_patch_without_the_file_says_where_lines_are_missing() {
        let old = numbered(50);
        let new = old
            .replace("line 1\n", "one\n")
            .replace("line 30\n", "thirty\n");
        let diff = hefest_diff::diff(&old, &new, 3);
        for text in [None, Some("some other file\n")] {
            let mut r = Review::new(diff.clone(), text);
            let rows = drawn(&r, false);
            assert_eq!(rows[..2], ["@0", "line 1"]);
            assert_eq!(rows.iter().filter(|r| *r == "gap").count(), 1);
            r.show_all();
            assert!(!r.is_whole());
        }
    }

    #[test]
    fn new_deleted_and_unended_files() {
        let r = review("", "a\nb");
        assert_eq!(drawn(&r, true), ["@0", "|a", "|b"]);
        assert!(r.is_one_sided() && !two().is_one_sided());
        assert!(r.lines[1].unended && !r.lines[0].unended);
        let r = review("a\r\nb\r\n", "");
        assert_eq!(drawn(&r, true), ["@0", "a|", "b|"]);
        assert_eq!(r.new_number(1), 1);
        let same = review("a\n", "a\n");
        assert!(same.is_empty() && drawn(&same, false) == ["a"]);
        assert_eq!(same.nearest(0), None);
    }

    #[test]
    fn lines_know_their_hunk_and_number() {
        let r = two();
        let removed = r.lines.iter().position(|l| l.text == "line 60").unwrap();
        assert_eq!(r.hunk_of(removed), Some(1));
        // Line 61 has moved up into its place, with one line more above.
        assert_eq!(r.new_number(removed), 61);
        assert_eq!(r.at_new(61), Some(removed + 1));
        assert_eq!((r.hunk_of(0), r.nearest(0)), (None, Some(0)));
        assert_eq!(r.nearest(r.lines.len() - 1), Some(1));
        assert_eq!(r.nearest(removed), Some(1));
    }

    #[test]
    fn colors_know_what_began_above_the_change() {
        let body = "a\n".repeat(20);
        let old = format!("/*\n{body}one\n*/\nfn a() {{}}\n");
        let new = old.replace("one", "let two");
        let path = Path::new("a.rs");
        let mut r = review(&old, &new);
        r.color(path, &mut MAX_COLORED.clone());
        let of = |r: &Review, text: &str| {
            let line = r.lines.iter().find(|l| l.text == text).unwrap();
            line.colors.iter().map(|(_, hl)| *hl).collect::<Vec<_>>()
        };
        assert_eq!(of(&r, "let two"), [Hl::Comment]);
        assert_eq!(of(&r, "one"), [Hl::Comment]);
        assert!(of(&r, "fn a() {}").contains(&Hl::Keyword));
        // No time for the whole file: the hunk alone, or nothing.
        let mut r = review(&old, &new);
        let mut left = 10;
        r.color(path, &mut left);
        assert!(left < 10 && of(&r, "a").is_empty());
        let mut r = review(&old, &new);
        r.color(path, &mut 2);
        assert!(r.lines.iter().all(|l| l.colors.is_empty()));
    }
}
