//! A file in conflict, ready to be resolved: what both sides made of the same lines, beside
//! each other, and what was chosen of it. The app and the terminal version draw the same rows.

use std::ops::Range;
use std::path::Path;

use hefest_core::model::git::{Clash, FileDiffView, InConflict, Merging, Side, Taken};
use hefest_diff::{Conflict, LineKind, Resolution, Segment, kept_lines, split_lines, word_diff};

use crate::review::{MAX_COLORED, ReviewFile};
use crate::syntax::{Hl, highlight_text};

/// A line of one of the versions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MergeLine {
    /// Without its line break.
    pub text: String,
    /// This side changed it.
    pub changed: bool,
    /// What is not as in the line beside it.
    pub words: Vec<Range<usize>>,
    pub colors: Vec<(Range<usize>, Hl)>,
}

/// One row to draw. `.0` is the number of the conflict, from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeRow {
    /// A line both agree on.
    Text(usize),
    /// Stands above a conflict: which one it is, and what was chosen.
    Head(usize),
    /// Side by side: the names of the sides, then a line of each.
    Sides(usize),
    Pair(usize, Option<usize>, Option<usize>),
    /// In one column: the name of a side, then its lines.
    Side(usize, Taken),
    Line(usize, Taken, usize),
    /// What both began with.
    BaseHead(usize),
    Base(usize, usize),
    /// What was chosen.
    Result(usize, usize),
    /// Nothing is left of the lines that were in conflict.
    Nothing(usize),
}

impl MergeRow {
    /// The conflict it belongs to.
    pub fn conflict(self) -> Option<usize> {
        match self {
            Self::Text(_) => None,
            Self::Head(n)
            | Self::Sides(n)
            | Self::Pair(n, ..)
            | Self::Side(n, _)
            | Self::Line(n, ..)
            | Self::BaseHead(n)
            | Self::Base(n, _)
            | Self::Result(n, _)
            | Self::Nothing(n) => Some(n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Block {
    ours: Vec<MergeLine>,
    theirs: Vec<MergeLine>,
    /// None: it is not known.
    base: Option<Vec<MergeLine>>,
    pairs: Vec<(Option<usize>, Option<usize>)>,
    /// Written by hand.
    own: Vec<MergeLine>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Merge {
    pub path: String,
    pub names: Merging,
    segments: Vec<Segment>,
    choices: Vec<Resolution>,
    past: Vec<Vec<Resolution>>,
    texts: Vec<MergeLine>,
    blocks: Vec<Block>,
}

impl Merge {
    /// None: there are no conflicts marked in it. Slow: it reads code.
    pub fn new(file: &InConflict) -> Option<Self> {
        let segments = hefest_diff::parse_conflicts(file.text.as_deref()?)?;
        let path = Path::new(&file.path);
        let count = of_conflicts(&segments).count();
        let whole = |what: Resolution| {
            let text = hefest_diff::resolve(&segments, &vec![what; count]);
            read(path, &text).into_iter()
        };
        // As whole files, so that a comment that began far above is known as one.
        let (mut ours, mut theirs) = (whole(Resolution::Ours), whole(Resolution::Theirs));
        let mut texts = Vec::new();
        let mut blocks = Vec::new();
        let mut bases = Bases::new(file);
        for (i, segment) in segments.iter().enumerate() {
            match segment {
                Segment::Text(t) => {
                    let n = split_lines(t).len();
                    texts.extend(ours.by_ref().take(n));
                    theirs.by_ref().take(n).for_each(drop);
                }
                Segment::Conflict(c) => {
                    let mut b = Block {
                        ours: ours.by_ref().take(split_lines(&c.ours).len()).collect(),
                        theirs: theirs.by_ref().take(split_lines(&c.theirs).len()).collect(),
                        ..Block::default()
                    };
                    let base = c.base.clone().or_else(|| bases.of(&segments, i, c));
                    b.compare(c, base.as_deref());
                    b.base = base.map(|t| read(path, &t));
                    blocks.push(b);
                }
            }
        }
        Some(Self {
            path: file.path.clone(),
            names: file.names.clone(),
            choices: vec![Resolution::Unresolved; blocks.len()],
            segments,
            past: Vec::new(),
            texts,
            blocks,
        })
    }

    // ---- what is chosen ---------------------------------------------------------------

    /// How many conflicts there are.
    pub fn count(&self) -> usize {
        self.choices.len()
    }

    /// How many are not decided.
    pub fn left(&self) -> usize {
        let open = |c: &&Resolution| **c == Resolution::Unresolved;
        self.choices.iter().filter(open).count()
    }

    pub fn choice(&self, n: usize) -> &Resolution {
        self.choices.get(n).unwrap_or(&Resolution::Unresolved)
    }

    /// Whether anything is decided that is not in the file.
    pub fn is_touched(&self) -> bool {
        self.left() < self.count()
    }

    pub fn choose(&mut self, n: usize, what: Resolution) {
        if n >= self.count() || self.choices[n] == what {
            return;
        }
        self.past.push(self.choices.clone());
        self.choices[n] = what;
        self.read_own(n);
    }

    /// Takes one side of every conflict.
    pub fn choose_all(&mut self, side: Taken) {
        let all = vec![side_of(side); self.count()];
        if self.choices != all {
            self.past.push(std::mem::replace(&mut self.choices, all));
        }
    }

    /// Takes the last choice back.
    pub fn undo(&mut self) -> bool {
        let Some(before) = self.past.pop() else {
            return false;
        };
        self.choices = before;
        (0..self.count()).for_each(|n| self.read_own(n));
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    fn read_own(&mut self, n: usize) {
        self.blocks[n].own = match &self.choices[n] {
            Resolution::Own(text) => read(Path::new(&self.path), text),
            _ => Vec::new(),
        };
    }

    /// The conflict to decide after this one: the next open one, else the first.
    pub fn next_open(&self, after: usize) -> Option<usize> {
        let open = |n: &usize| self.choices[*n] == Resolution::Unresolved;
        let mut later = (after + 1).min(self.count())..self.count();
        later.find(open).or_else(|| (0..self.count()).find(open))
    }

    /// The file changed in the meantime: what was decided about conflicts still in it stays.
    pub fn follow(&mut self, old: &Self) {
        let known: Vec<_> = of_conflicts(&old.segments).zip(&old.choices).collect();
        let mut from = 0;
        let new: Vec<_> = of_conflicts(&self.segments).cloned().collect();
        for (n, c) in new.iter().enumerate() {
            let same = |(o, _): &(&Conflict, _)| o.ours == c.ours && o.theirs == c.theirs;
            if let Some(i) = known[from..].iter().position(same) {
                self.choices[n] = known[from + i].1.clone();
                self.read_own(n);
                from += i + 1;
            }
        }
    }

    /// Whether it is the same file with the same conflicts.
    pub fn is_same(&self, other: &Self) -> bool {
        self.path == other.path && self.names == other.names && self.segments == other.segments
    }

    /// The file as it is with these choices.
    pub fn text(&self) -> String {
        hefest_diff::resolve(&self.segments, &self.choices)
    }

    /// What to begin with when a conflict is resolved by hand: what is chosen, else both.
    pub fn draft(&self, n: usize) -> String {
        let both = Resolution::Both;
        let what = match self.choice(n) {
            Resolution::Unresolved => &both,
            other => other,
        };
        let conflict = of_conflicts(&self.segments).nth(n).cloned();
        let segments: Vec<_> = conflict.map(Segment::Conflict).into_iter().collect();
        hefest_diff::resolve(&segments, std::slice::from_ref(what)).replace("\r\n", "\n")
    }

    // ---- what is shown ----------------------------------------------------------------

    pub fn has_base(&self) -> bool {
        self.blocks.iter().any(|b| b.base.is_some())
    }

    /// `base`: with what both began with.
    pub fn rows(&self, split: bool, base: bool) -> Vec<MergeRow> {
        let (mut rows, mut text, mut n) = (Vec::new(), 0, 0);
        for segment in &self.segments {
            let Segment::Text(t) = segment else {
                self.block_rows(n, split, base, &mut rows);
                n += 1;
                continue;
            };
            let lines = split_lines(t).len();
            rows.extend((text..text + lines).map(MergeRow::Text));
            text += lines;
        }
        rows
    }

    fn block_rows(&self, n: usize, split: bool, base: bool, rows: &mut Vec<MergeRow>) {
        let b = &self.blocks[n];
        rows.push(MergeRow::Head(n));
        if *self.choice(n) != Resolution::Unresolved {
            let lines = self.result(n).count();
            rows.extend((0..lines).map(|i| MergeRow::Result(n, i)));
            if lines == 0 {
                rows.push(MergeRow::Nothing(n));
            }
            return;
        }
        if split {
            rows.push(MergeRow::Sides(n));
            rows.extend(b.pairs.iter().map(|(l, r)| MergeRow::Pair(n, *l, *r)));
        } else {
            for (side, lines) in [(Taken::Ours, &b.ours), (Taken::Theirs, &b.theirs)] {
                rows.push(MergeRow::Side(n, side));
                rows.extend((0..lines.len()).map(|i| MergeRow::Line(n, side, i)));
            }
        }
        if let Some(lines) = b.base.as_ref().filter(|_| base) {
            rows.push(MergeRow::BaseHead(n));
            rows.extend((0..lines.len()).map(|i| MergeRow::Base(n, i)));
        }
    }

    pub fn text_line(&self, i: usize) -> Option<&MergeLine> {
        self.texts.get(i)
    }

    pub fn line(&self, n: usize, side: Taken, i: usize) -> Option<&MergeLine> {
        let b = self.blocks.get(n)?;
        match side {
            Taken::Ours => b.ours.get(i),
            Taken::Theirs => b.theirs.get(i),
        }
    }

    pub fn base_line(&self, n: usize, i: usize) -> Option<&MergeLine> {
        self.blocks.get(n)?.base.as_ref()?.get(i)
    }

    /// The lines that were chosen, and whose they are. None: written by hand.
    pub fn result(&self, n: usize) -> impl Iterator<Item = (Option<Taken>, &MergeLine)> {
        let b = &self.blocks[n];
        let of = |side: Taken| {
            let lines = match side {
                Taken::Ours => &b.ours,
                Taken::Theirs => &b.theirs,
            };
            (Some(side), lines.as_slice())
        };
        let none = (None, &[][..]);
        let (first, second) = match self.choice(n) {
            Resolution::Unresolved => (none, none),
            Resolution::Ours => (of(Taken::Ours), none),
            Resolution::Theirs => (of(Taken::Theirs), none),
            Resolution::Both => (of(Taken::Ours), of(Taken::Theirs)),
            Resolution::BothReversed => (of(Taken::Theirs), of(Taken::Ours)),
            Resolution::Own(_) => ((None, b.own.as_slice()), none),
        };
        let lines = |(side, lines): (Option<Taken>, _)| {
            let lines: &[MergeLine] = lines;
            lines.iter().map(move |l| (side, l))
        };
        lines(first).chain(lines(second))
    }

    /// What was chosen, in words. None: nothing yet.
    pub fn says(&self, n: usize) -> Option<String> {
        let (ours, theirs) = (&self.names.ours, &self.names.theirs);
        Some(match self.choice(n) {
            Resolution::Unresolved => return None,
            Resolution::Ours => format!("took {ours}"),
            Resolution::Theirs => format!("took {theirs}"),
            Resolution::Both => format!("took both, {ours} first"),
            Resolution::BothReversed => format!("took both, {theirs} first"),
            Resolution::Own(_) => "edited by hand".into(),
        })
    }

    /// Where a conflict begins in the file, from 0.
    pub fn starts_at(&self, n: usize) -> usize {
        let is = |s: &Segment| matches!(s, Segment::Conflict(_));
        let mut places = self.segments.iter().enumerate().filter(|(_, s)| is(s));
        let end = places.nth(n).map_or(0, |(i, _)| i);
        let before = &self.segments[..end];
        let open = vec![Resolution::Unresolved; self.count()];
        split_lines(&hefest_diff::resolve(before, &open)).len()
    }

    /// The longest line, to scroll that far.
    pub fn widest(&self) -> usize {
        let blocks = self.blocks.iter().flat_map(|b| {
            let base = b.base.iter().flatten();
            b.ours.iter().chain(&b.theirs).chain(&b.own).chain(base)
        });
        let texts = self.texts.iter().chain(blocks).map(|l| l.text.as_str());
        crate::graphemes::widest(texts, 4)
    }
}

/// A file in conflict, as it can be resolved.
#[derive(Debug, Clone, PartialEq)]
pub enum InMerge {
    /// Conflict by conflict.
    Lines(Box<Merge>),
    /// As a whole: one side has deleted it, or it is not text, or nothing is marked in it any
    /// more. With what changed in it, if that can be shown.
    Whole(Box<InConflict>, Option<Box<ReviewFile>>),
}

impl InMerge {
    /// Slow: it reads code.
    pub fn new(file: InConflict) -> Self {
        if let Some(m) = Merge::new(&file).filter(|_| file.clash.both()) {
            return Self::Lines(Box::new(m));
        }
        let left = file.ours.as_deref().or(file.theirs.as_deref());
        // What the other side did to the file that one deleted; else what it has become.
        let (old, new) = match file.clash.both() {
            true => (file.ours.as_deref(), file.text.as_deref()),
            false => (file.base.as_deref(), file.text.as_deref().or(left)),
        };
        let view = new.filter(|_| !file.binary).map(|new| FileDiffView {
            path: file.path.clone(),
            side: Side::Unstaged,
            diff: hefest_diff::diff(old.unwrap_or(""), new, hefest_diff::DEFAULT_CONTEXT),
            text: new.to_string(),
            binary: false,
            crlf_worktree: false,
        });
        let changes = view.map(|v| Box::new(ReviewFile::of(v)));
        Self::Whole(Box::new(file), changes)
    }
}

/// What there is to say about a file that is resolved as a whole.
pub fn about_whole(f: &InConflict) -> String {
    let (ours, theirs) = (&f.names.ours, &f.names.theirs);
    match f.clash {
        Clash::OursDeleted => format!("{ours} deleted this file, and {theirs} changed it."),
        Clash::TheirsDeleted => format!("{theirs} deleted this file, and {ours} changed it."),
        Clash::OnlyOurs => format!("Only {ours} has this file: it was renamed on the way."),
        Clash::OnlyTheirs => format!("Only {theirs} has this file: it was renamed on the way."),
        Clash::BothDeleted => "Both sides deleted or renamed this file.".into(),
        _ if f.binary => format!("{ours} and {theirs} both changed this file, which is not text."),
        _ => "No conflicts are left in this file.".into(),
    }
}

pub fn side_of(side: Taken) -> Resolution {
    match side {
        Taken::Ours => Resolution::Ours,
        Taken::Theirs => Resolution::Theirs,
    }
}

fn of_conflicts(segments: &[Segment]) -> impl Iterator<Item = &Conflict> {
    segments.iter().filter_map(|s| match s {
        Segment::Conflict(c) => Some(c),
        Segment::Text(_) => None,
    })
}

/// The lines of a text, with their colors.
fn read(path: &Path, text: &str) -> Vec<MergeLine> {
    let raw = split_lines(text);
    let mut starts = Vec::with_capacity(raw.len());
    let mut at = 0;
    let mut lines: Vec<MergeLine> = Vec::with_capacity(raw.len());
    for l in &raw {
        starts.push(at);
        at += l.len();
        lines.push(MergeLine {
            text: l.trim_end_matches(['\n', '\r']).to_string(),
            ..MergeLine::default()
        });
    }
    if lines.len() > MAX_COLORED {
        return lines;
    }
    for s in highlight_text(path, text) {
        let mut n = starts.partition_point(|at| *at <= s.start).max(1) - 1;
        while let Some(at) = starts.get(n).filter(|at| **at < s.end) {
            let line = &mut lines[n];
            let range = s.start.saturating_sub(*at)..(s.end - at).min(line.text.len());
            if !range.is_empty() {
                line.colors.push((range, s.hl));
            }
            n += 1;
        }
    }
    lines
}

impl Block {
    /// Puts the lines of both beside each other, and finds out who changed what.
    fn compare(&mut self, c: &Conflict, base: Option<&str>) {
        let all = u32::MAX / 4;
        let diff = hefest_diff::diff(&c.ours, &c.theirs, all);
        let (mut l, mut r) = (0, 0);
        let mut run = (0, 0);
        let mut pairs = Vec::new();
        let mut end_run = |l: &mut usize, r: &mut usize, run: &mut (usize, usize)| {
            for k in 0..run.0.max(run.1) {
                let left = (k < run.0).then_some(*l + k);
                pairs.push((left, (k < run.1).then_some(*r + k)));
            }
            (*l, *r) = (*l + run.0, *r + run.1);
            *run = (0, 0);
        };
        for line in diff.hunks.iter().flat_map(|h| &h.lines) {
            match line.kind {
                LineKind::Removed => run.0 += 1,
                LineKind::Added => run.1 += 1,
                LineKind::Context => {
                    end_run(&mut l, &mut r, &mut run);
                    run = (1, 1);
                    end_run(&mut l, &mut r, &mut run);
                }
            }
        }
        end_run(&mut l, &mut r, &mut run);
        // Both are the same (but for a line end, say).
        if diff.hunks.is_empty() {
            for k in 0..self.ours.len().max(self.theirs.len()) {
                let side = |lines: &[MergeLine]| (k < lines.len()).then_some(k);
                pairs.push((side(&self.ours), side(&self.theirs)));
            }
        }
        for (l, r) in &pairs {
            let texts = l
                .zip(*r)
                .map(|(l, r)| (&self.ours[l].text, &self.theirs[r].text));
            let same = texts.is_some_and(|(a, b)| a == b);
            let words = texts.filter(|_| !same).map(|(a, b)| word_diff(a, b));
            let (old, new) = words.unwrap_or_default();
            if let Some(l) = l {
                self.ours[*l].changed = !same;
                self.ours[*l].words = old;
            }
            if let Some(r) = r {
                self.theirs[*r].changed = !same;
                self.theirs[*r].words = new;
            }
        }
        self.pairs = pairs;
        let Some(base) = base else { return };
        for (text, lines) in [(&c.ours, &mut self.ours), (&c.theirs, &mut self.theirs)] {
            for (line, kept) in lines.iter_mut().zip(kept_lines(base, text)) {
                line.changed = kept.is_none();
            }
        }
    }
}

/// Finds what both sides began with, which git does not write into the file by default.
struct Bases<'a> {
    base: Vec<&'a str>,
    sides: [Option<Known<'a>>; 2],
}

struct Known<'a> {
    lines: Vec<&'a str>,
    /// For each of its lines: which one of the base it is.
    kept: Vec<Option<usize>>,
    /// What comes before is done with.
    from: usize,
}

impl<'a> Bases<'a> {
    fn new(file: &'a InConflict) -> Self {
        let base = file.base.as_deref();
        let of = |side: &'a Option<String>| {
            let text = side.as_deref()?;
            Some(Known {
                lines: split_lines(text),
                kept: kept_lines(base?, text),
                from: 0,
            })
        };
        Self {
            sides: [of(&file.ours), of(&file.theirs)],
            base: base.map(split_lines).unwrap_or_default(),
        }
    }

    /// Of conflict `c`, which is segment `i`.
    fn of(&mut self, segments: &[Segment], i: usize, c: &Conflict) -> Option<String> {
        let text = |s: Option<&'_ Segment>| match s {
            Some(Segment::Text(t)) => split_lines(t).into_iter().map(String::from).collect(),
            _ => Vec::new(),
        };
        let before: Vec<String> = text(i.checked_sub(1).and_then(|i| segments.get(i)));
        let after: Vec<String> = text(segments.get(i + 1));
        let around = (before.last(), after.first());
        let mut found: Option<Range<usize>> = None;
        for (known, part) in self.sides.iter_mut().zip([&c.ours, &c.theirs]) {
            let Some(at) = known.as_mut().and_then(|k| k.find(part, around)) else {
                continue;
            };
            let at = at.start..at.end.unwrap_or(self.base.len());
            // Where both know, what is in both.
            found = Some(match found {
                Some(f) => f.start.max(at.start)..f.end.min(at.end),
                None => at,
            });
        }
        let at = found?;
        Some(self.base.get(at.start..at.end.max(at.start))?.concat())
    }
}

/// Lines of the base; without an end: to its last one.
struct Found {
    start: usize,
    end: Option<usize>,
}

impl Known<'_> {
    fn find(&mut self, part: &str, around: (Option<&String>, Option<&String>)) -> Option<Found> {
        let part = split_lines(part);
        if part.is_empty() {
            return None;
        }
        let here = |at: &usize| self.lines[*at..].starts_with(&part);
        let last = self.lines.len().checked_sub(part.len())?;
        // The same lines may be there more often: the right ones have the right neighbours.
        let fits = |at: &usize| {
            let before = at.checked_sub(1).and_then(|i| self.lines.get(i));
            let next = self.lines.get(at + part.len());
            usize::from(before.copied() == around.0.map(String::as_str))
                + usize::from(next.copied() == around.1.map(String::as_str))
        };
        let mut best: Option<(usize, usize)> = None;
        for at in (self.from..=last).filter(here) {
            let score = fits(&at);
            if best.is_none_or(|(s, _)| score > s) {
                best = Some((score, at));
            }
            if score == 2 {
                break;
            }
        }
        let (_, at) = best?;
        self.from = at + part.len();
        let start = self.kept[..at].iter().rev().find_map(|k| *k);
        Some(Found {
            start: start.map_or(0, |k| k + 1),
            end: self.kept[self.from..].iter().find_map(|k| *k),
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const BASE: &str = "use a;\nfn one() {\n    old();\n}\nfn two() {\n    old();\n}\n";

    fn file(text: &str, ours: &str, theirs: &str) -> InConflict {
        InConflict {
            path: "src/a.rs".into(),
            clash: Clash::BothChanged,
            names: Merging {
                ours: "main".into(),
                theirs: "guests".into(),
                ..Merging::default()
            },
            text: Some(text.into()),
            base: Some(BASE.into()),
            ours: Some(ours.into()),
            theirs: Some(theirs.into()),
            binary: false,
        }
    }

    /// Two conflicts, whose old lines are the same.
    fn merge() -> Merge {
        let block = |n: u8| {
            format!(
                "<<<<<<< HEAD\n    ours({n});\n    log();\n=======\n    theirs({n});\n>>>>>>> guests\n"
            )
        };
        let whole = |a: &str, b: &str| format!("use a;\nfn one() {{\n{a}}}\nfn two() {{\n{b}}}\n");
        let ours = |n: u8| format!("    ours({n});\n    log();\n");
        let theirs = |n: u8| format!("    theirs({n});\n");
        Merge::new(&file(
            &whole(&block(1), &block(2)),
            &whole(&ours(1), &ours(2)),
            &whole(&theirs(1), &theirs(2)),
        ))
        .unwrap()
    }

    #[test]
    fn both_sides_stand_beside_each_other() {
        let m = merge();
        assert_eq!((m.count(), m.left(), m.is_touched()), (2, 2, false));
        let rows = m.rows(true, true);
        let first: Vec<_> = rows.iter().filter(|r| r.conflict() == Some(0)).collect();
        assert_eq!(
            first,
            [
                &MergeRow::Head(0),
                &MergeRow::Sides(0),
                &MergeRow::Pair(0, Some(0), Some(0)),
                &MergeRow::Pair(0, Some(1), None),
                &MergeRow::BaseHead(0),
                &MergeRow::Base(0, 0),
            ]
        );
        // The base is found again for each, though the lines are alike.
        for n in 0..2 {
            assert_eq!(m.base_line(n, 0).unwrap().text, "    old();");
            assert!(m.base_line(n, 1).is_none());
        }
        let line = m.line(0, Taken::Ours, 0).unwrap();
        assert!(line.changed && !line.words.is_empty() && !line.colors.is_empty());
        let rows = m.rows(false, false);
        assert!(rows.contains(&MergeRow::Side(1, Taken::Theirs)));
        assert!(rows.contains(&MergeRow::Line(1, Taken::Theirs, 0)));
        assert_eq!(m.text_line(1).unwrap().text, "fn one() {");
    }

    #[test]
    fn choices_make_the_file_and_can_be_taken_back() {
        let mut m = merge();
        m.choose(0, Resolution::Theirs);
        assert_eq!((m.left(), m.next_open(0)), (1, Some(1)));
        assert_eq!(m.says(0).as_deref(), Some("took guests"));
        let rows = m.rows(true, true);
        assert!(rows.contains(&MergeRow::Result(0, 0)));
        assert!(!rows.contains(&MergeRow::Sides(0)));
        assert_eq!(m.draft(0), "    theirs(1);\n");
        assert_eq!(m.draft(1), "    ours(2);\n    log();\n    theirs(2);\n");
        m.choose(1, Resolution::Own("    mine();".into()));
        assert_eq!((m.left(), m.next_open(1)), (0, None));
        assert_eq!(
            m.text(),
            "use a;\nfn one() {\n    theirs(1);\n}\nfn two() {\n    mine();\n}\n"
        );
        let own: Vec<_> = m.result(1).map(|(s, l)| (s, l.text.as_str())).collect();
        assert_eq!(own, [(None, "    mine();")]);
        // Nothing of it at all.
        m.choose(1, Resolution::Own(String::new()));
        assert!(m.rows(true, false).contains(&MergeRow::Nothing(1)));
        assert!(m.undo() && m.undo());
        assert_eq!((m.left(), m.can_undo()), (1, true));
        m.choose_all(Taken::Ours);
        assert_eq!(m.left(), 0);
        assert!(m.undo() && m.undo() && !m.undo());
        assert_eq!(m.left(), 2);
    }

    #[test]
    fn what_was_decided_outlives_a_change_of_the_file() {
        let mut old = merge();
        old.choose(1, Resolution::Both);
        let mut new = merge();
        assert!(new.is_same(&old));
        new.follow(&old);
        assert_eq!(
            (new.choice(0), new.choice(1)),
            (old.choice(0), old.choice(1))
        );
        // Somebody resolved the first one in the file itself.
        let text = {
            let mut m = merge();
            m.choose(0, Resolution::Ours);
            m.text()
        };
        let mut new = Merge::new(&file(&text, "", "")).unwrap();
        new.follow(&old);
        assert_eq!((new.count(), new.choice(0)), (1, &Resolution::Both));
        assert!(!new.has_base());
        assert!(Merge::new(&file("plain\n", "", "")).is_none());
    }

    #[test]
    fn a_file_without_marks_is_resolved_as_a_whole() {
        let mut f = file("", "", "still used\n");
        (f.clash, f.ours, f.text) = (Clash::OursDeleted, None, Some("still used\n".into()));
        assert_eq!(
            about_whole(&f),
            "main deleted this file, and guests changed it."
        );
        let InMerge::Whole(_, Some(changes)) = InMerge::new(f.clone()) else {
            panic!("a whole file");
        };
        assert_eq!((changes.review.added, changes.review.removed), (1, 7));
        f.binary = true;
        assert!(matches!(InMerge::new(f), InMerge::Whole(_, None)));
    }

    #[test]
    fn a_side_may_have_nothing_there() {
        let text = "a\n<<<<<<< HEAD\n=======\nb\n>>>>>>> guests\nc\n";
        let mut f = file(text, "a\nc\n", "a\nb\nc\n");
        f.base = Some("a\nold\nc\n".into());
        let m = Merge::new(&f).unwrap();
        assert!(
            m.rows(true, true)
                .contains(&MergeRow::Pair(0, None, Some(0)))
        );
        assert_eq!(m.base_line(0, 0).unwrap().text, "old");
    }
}
