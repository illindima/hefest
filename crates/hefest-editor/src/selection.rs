//! Multi-cursor selections. Positions are char indices between characters.

use crate::change::ChangeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    /// The fixed end of the selection.
    pub anchor: usize,
    /// The moving end (where the cursor is drawn).
    pub head: usize,
}

impl Range {
    pub const fn point(pos: usize) -> Self {
        Self {
            anchor: pos,
            head: pos,
        }
    }

    pub const fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    pub fn from(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn to(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// The same range `by` chars further on.
    pub(crate) fn shifted(self, by: isize) -> Self {
        Self {
            anchor: self.anchor.saturating_add_signed(by),
            head: self.head.saturating_add_signed(by),
        }
    }

    /// Moves the head; keeps the anchor if `extend`, otherwise collapses to the head.
    pub fn put(self, head: usize, extend: bool) -> Self {
        if extend {
            Self {
                anchor: self.anchor,
                head,
            }
        } else {
            Self::point(head)
        }
    }

    pub fn map(self, cs: &ChangeSet) -> Self {
        if self.is_empty() {
            let p = cs.map_pos(self.head, true);
            return Self::point(p);
        }
        // Keep the selection covering exactly the (possibly replaced) text.
        let (from, to) = (cs.map_pos(self.from(), false), cs.map_pos(self.to(), true));
        if self.anchor <= self.head {
            Self::new(from, to)
        } else {
            Self::new(to, from)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    ranges: Vec<Range>,
    primary: usize,
}

impl Selection {
    pub fn point(pos: usize) -> Self {
        Self::single(Range::point(pos))
    }

    pub fn single(range: Range) -> Self {
        Self {
            ranges: vec![range],
            primary: 0,
        }
    }

    /// Builds a normalized selection: sorted, with overlapping ranges merged.
    pub fn new(ranges: Vec<Range>, primary: usize) -> Self {
        let mut s = Self { ranges, primary };
        s.normalize();
        s
    }

    pub fn ranges(&self) -> &[Range] {
        &self.ranges
    }

    pub fn primary(&self) -> Range {
        self.ranges[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// Applies `f` to every range and re-normalizes.
    pub fn transform(&self, mut f: impl FnMut(Range) -> Range) -> Self {
        Self::new(self.ranges.iter().map(|r| f(*r)).collect(), self.primary)
    }

    pub fn map(&self, cs: &ChangeSet) -> Self {
        self.transform(|r| r.map(cs))
    }

    pub fn push(&self, range: Range) -> Self {
        let mut ranges = self.ranges.clone();
        ranges.push(range);
        let primary = ranges.len() - 1;
        Self::new(ranges, primary)
    }

    /// Keeps only the primary range.
    pub fn collapse_to_primary(&self) -> Self {
        Self::single(self.primary())
    }

    fn normalize(&mut self) {
        if self.ranges.is_empty() {
            self.ranges.push(Range::point(0));
        }
        let primary = self.ranges[self.primary.min(self.ranges.len() - 1)];
        self.ranges.sort_by_key(|r| (r.from(), r.to()));
        let mut out: Vec<Range> = Vec::with_capacity(self.ranges.len());
        let mut new_primary = 0;
        for r in self.ranges.drain(..) {
            let is_primary = r == primary;
            match out.last_mut() {
                Some(prev)
                    if r.from() < prev.to()
                        || (r.from() == prev.from() && (r.is_empty() || prev.is_empty())) =>
                {
                    let (from, to) = (prev.from().min(r.from()), prev.to().max(r.to()));
                    *prev = if prev.anchor <= prev.head {
                        Range::new(from, to)
                    } else {
                        Range::new(to, from)
                    };
                    if is_primary {
                        new_primary = out.len() - 1;
                    }
                }
                _ => {
                    if is_primary {
                        new_primary = out.len();
                    }
                    out.push(r);
                }
            }
        }
        self.ranges = out;
        self.primary = new_primary;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_tracks_primary() {
        let s = Selection::new(vec![Range::point(9), Range::new(1, 4), Range::new(3, 6)], 0);
        assert_eq!(s.ranges(), &[Range::new(1, 6), Range::point(9)]);
        assert_eq!(s.primary(), Range::point(9));
        let s = Selection::new(vec![Range::point(2), Range::point(2)], 1);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn maps_through_changes() {
        let cs = ChangeSet::single(0, 0, "ab");
        let s = Selection::new(vec![Range::point(0), Range::new(5, 2)], 0);
        let m = s.map(&cs);
        assert_eq!(m.ranges(), &[Range::point(2), Range::new(7, 4)]);
    }
}
