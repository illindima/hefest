//! Binary tiling layout tree, geometry, and directional navigation.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::geometry::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaneId(pub u64);

/// What a pane shows. The core only tracks the kind; each version owns the pane objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneKind {
    Welcome,
    Help,
    Scratch,
    Editor,
    /// A file as what it is: a picture, a PDF, Markdown laid out.
    Preview,
    FileTree,
    Search,
    /// Source control: changes, staging, commit, branches, stashes.
    Git,
    /// A file's or commit's changes, or a conflicted file.
    Diff,
    /// Commit history with its graph.
    Log,
    /// A shell (or any program) on a PTY.
    Terminal,
    /// An agent CLI (Claude Code, Copilot CLI, ...) running in a terminal.
    Agent,
    /// Every agent pane with what it is doing.
    Agents,
    /// The worktrees of the repositories the user works with.
    Worktrees,
    /// What there is to do: the project's own tickets and those of trackers.
    Tickets,
    /// The second brain: notes, search, the inbox of proposed notes.
    Brain,
}

impl PaneKind {
    pub fn title(self) -> &'static str {
        match self {
            PaneKind::Welcome => "Welcome",
            PaneKind::Help => "Help",
            PaneKind::Scratch => "Scratch",
            PaneKind::Editor => "Editor",
            PaneKind::Preview => "Preview",
            PaneKind::FileTree => "Files",
            PaneKind::Search => "Search",
            PaneKind::Git => "Source Control",
            PaneKind::Diff => "Diff",
            PaneKind::Log => "History",
            PaneKind::Terminal => "Terminal",
            PaneKind::Agent => "Agent",
            PaneKind::Agents => "Agents",
            PaneKind::Worktrees => "Worktrees",
            PaneKind::Tickets => "Tasks",
            PaneKind::Brain => "Brain",
        }
    }

    /// "Main" panes hold content (files, placeholders); opening a file targets them.
    /// Tool panes (file tree, search, help) never get replaced by an editor.
    /// Panes that take the keyboard for themselves (a shell gets ctrl+e, ctrl+r, ...):
    /// only the window prefix and a few app-wide keys reach the keymap.
    pub fn captures_keys(self) -> bool {
        matches!(self, PaneKind::Terminal | PaneKind::Agent)
    }

    pub fn is_main(self) -> bool {
        matches!(
            self,
            PaneKind::Editor | PaneKind::Preview | PaneKind::Welcome | PaneKind::Scratch
        )
    }
}

/// Split orientation. `Horizontal` places children side by side (left | right);
/// `Vertical` stacks them (top / bottom).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

impl Dir {
    /// Of a split towards that side.
    pub fn axis(self) -> Axis {
        match self {
            Dir::Left | Dir::Right => Axis::Horizontal,
            Dir::Up | Dir::Down => Axis::Vertical,
        }
    }

    /// Whether what is on that side comes first.
    pub fn is_first(self) -> bool {
        matches!(self, Dir::Left | Dir::Up)
    }
}

/// Ways to arrange panes at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Arrange {
    /// All side by side.
    Columns,
    /// One above the other.
    Rows,
    /// Rows of as many columns.
    Grid,
    /// The first one large on the left, the others in a column beside it.
    Main,
}

impl Arrange {
    /// These panes, in reading order. `None`: there are none.
    pub fn tree(self, panes: &[PaneId]) -> Option<Node> {
        let leaves = |of: &[PaneId]| of.iter().copied().map(Node::leaf).collect::<Vec<_>>();
        match self {
            Arrange::Columns => Node::line(leaves(panes), Axis::Horizontal),
            Arrange::Rows => Node::line(leaves(panes), Axis::Vertical),
            Arrange::Grid => {
                let columns = (1..).find(|c| c * c >= panes.len())?.max(1);
                // The rows above have one more where it does not come out even.
                let rows = panes.len().div_ceil(columns).max(1);
                let (each, more) = (panes.len() / rows, panes.len() % rows);
                let mut rest = panes;
                let rows = (0..rows).filter_map(|i| {
                    let (row, after) = rest.split_at(each + usize::from(i < more));
                    rest = after;
                    Node::line(leaves(row), Axis::Horizontal)
                });
                Node::line(rows.collect(), Axis::Vertical)
            }
            Arrange::Main => {
                let (first, others) = panes.split_first()?;
                let first = Node::leaf(*first);
                Some(match Node::line(leaves(others), Axis::Vertical) {
                    Some(others) => Node::Split {
                        axis: Axis::Horizontal,
                        ratio: 0.6,
                        first: Box::new(first),
                        second: Box::new(others),
                    },
                    None => first,
                })
            }
        }
    }
}

pub const MIN_RATIO: f32 = 0.05;
pub const MAX_RATIO: f32 = 0.95;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Node {
    Leaf {
        pane: PaneId,
    },
    Split {
        axis: Axis,
        /// Share of the space given to `first`, clamped to `[MIN_RATIO, MAX_RATIO]`.
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// Where a pane was in its tab (see [`Node::place_of`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    axis: Axis,
    ratio: f32,
    first: bool,
    beside: Vec<PaneId>,
    /// It had a whole side.
    whole: bool,
    /// Of what is left beside this pane, which has a whole side of its own.
    #[serde(default)]
    within: Option<PaneId>,
}

impl Place {
    /// Along the bottom, under everything.
    pub fn below(ratio: f32) -> Self {
        Self {
            axis: Axis::Vertical,
            ratio,
            first: false,
            beside: Vec::new(),
            whole: true,
            within: None,
        }
    }

    /// Along the left side of everything.
    pub fn at_left(ratio: f32) -> Self {
        Self {
            axis: Axis::Horizontal,
            first: true,
            ..Self::below(ratio)
        }
    }

    /// The whole left side is its own.
    pub fn is_at_left(&self) -> bool {
        self.is_beside() && self.first && self.whole && self.within.is_none()
    }

    /// Left or right of its neighbours, not above or below them.
    pub fn is_beside(&self) -> bool {
        self.axis == Axis::Horizontal
    }

    /// The space changed by these factors, and the pane there keeps its size.
    pub fn keep_size(&mut self, wide: f32, high: f32) {
        self.ratio = kept(self.axis, self.ratio, self.first, wide, high);
    }
}

/// The ratio at which one side of a split is as large as before, after the space changed.
fn kept(axis: Axis, ratio: f32, first: bool, wide: f32, high: f32) -> f32 {
    let by = match axis {
        Axis::Horizontal => wide,
        Axis::Vertical => high,
    };
    let share = if first { ratio } else { 1. - ratio };
    let share = share / by.max(0.01);
    let ratio = if first { share } else { 1. - share };
    ratio.clamp(MIN_RATIO, MAX_RATIO)
}

impl Node {
    pub fn leaf(pane: PaneId) -> Node {
        Node::Leaf { pane }
    }

    /// `all` beside or below each other, each as large as the next.
    pub fn line(all: Vec<Node>, axis: Axis) -> Option<Node> {
        let mut out: Option<(Node, f32)> = None;
        for node in all.into_iter().rev() {
            out = Some(match out {
                None => (node, 1.),
                Some((rest, n)) => (
                    Node::Split {
                        axis,
                        ratio: (1. / (n + 1.)).clamp(MIN_RATIO, MAX_RATIO),
                        first: Box::new(node),
                        second: Box::new(rest),
                    },
                    n + 1.,
                ),
            });
        }
        out.map(|(node, _)| node)
    }

    /// How many panes are in a row along `axis`.
    fn along(&self, axis: Axis) -> usize {
        match self {
            Node::Leaf { .. } => 1,
            Node::Split {
                axis: a,
                first,
                second,
                ..
            } => {
                let (first, second) = (first.along(axis), second.along(axis));
                if *a == axis {
                    first + second
                } else {
                    first.max(second)
                }
            }
        }
    }

    /// Gives every pane as much room as those beside it.
    pub fn even_out(&mut self) {
        if let Node::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        {
            let (a, b) = (first.along(*axis) as f32, second.along(*axis) as f32);
            *ratio = (a / (a + b)).clamp(MIN_RATIO, MAX_RATIO);
            first.even_out();
            second.even_out();
        }
    }

    /// Takes leaf `id` to a side of leaf `beside`, half of whose room it gets. Returns `false`
    /// if nothing changed.
    pub fn put_beside(&mut self, id: PaneId, beside: PaneId, side: Dir) -> bool {
        if id == beside || !self.contains(beside) || self.remove(id).is_none() {
            return false;
        }
        self.split(beside, side.axis(), id);
        if side.is_first() {
            self.swap_sibling(id);
        }
        true
    }

    /// Takes leaf `id` to a whole side of the tab.
    pub fn put_at_side(&mut self, id: PaneId, side: Dir) -> bool {
        if self.remove(id).is_none() {
            return false;
        }
        let n = self.along(side.axis()) as f32;
        let share = 1. / (n + 1.);
        let first = side.is_first();
        self.wrap(
            id,
            side.axis(),
            if first { share } else { 1. - share },
            first,
        );
        true
    }

    /// Where leaf `id` is, to put it back there. `None`: not in the tree, or all of it.
    pub fn place_of(&self, id: PaneId) -> Option<Place> {
        let Node::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        else {
            return None;
        };
        let is = |n: &Node| matches!(n, Node::Leaf { pane } if *pane == id);
        let place = |first, other: &Node| Place {
            axis: *axis,
            ratio: *ratio,
            first,
            beside: other.leaves(),
            whole: true,
            within: None,
        };
        match (is(first), is(second)) {
            (true, _) => return Some(place(true, second)),
            (_, true) => return Some(place(false, first)),
            _ => {}
        }
        let (mut found, other) = match first.place_of(id) {
            Some(p) => (p, second),
            None => (second.place_of(id)?, first),
        };
        found.within = match **other {
            Node::Leaf { pane } if found.whole && found.within.is_none() => Some(pane),
            _ => None,
        };
        found.whole = found.within.is_some();
        Some(found)
    }

    /// The space changed by these factors: leaf `id` keeps its size.
    pub fn keep_size(&mut self, id: PaneId, wide: f32, high: f32) {
        let Node::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        else {
            return;
        };
        let is = |n: &Node| matches!(n, Node::Leaf { pane } if *pane == id);
        match (is(first), is(second)) {
            (false, false) => {
                first.keep_size(id, wide, high);
                second.keep_size(id, wide, high);
            }
            (at_first, _) => *ratio = kept(*axis, *ratio, at_first, wide, high),
        }
    }

    /// Puts a new leaf where one was: beside what is left of its neighbours, or along the
    /// whole side it had.
    pub fn put_back(&mut self, id: PaneId, place: &Place) {
        // The one with the other whole side stands aside for a moment.
        let other = place.within.and_then(|o| Some((o, self.place_of(o)?)));
        if let Some((other, at)) = other.filter(|(_, at)| at.whole && at.within.is_none()) {
            self.remove(other);
            self.wrap(id, place.axis, place.ratio, place.first);
            return self.put_back(other, &at);
        }
        let mut left = place.beside.clone();
        left.retain(|b| self.contains(*b));
        let mut node = self;
        while !place.whole && !left.is_empty() {
            let deeper = |n: &Node| left.iter().all(|b| n.contains(*b));
            let second = match &*node {
                Node::Split { first, .. } if deeper(first) => false,
                Node::Split { second, .. } if deeper(second) => true,
                _ => break,
            };
            let Node::Split {
                first, second: s, ..
            } = node
            else {
                return;
            };
            node = if second { s } else { first };
        }
        node.wrap(id, place.axis, place.ratio, place.first);
    }

    /// Pane ids in reading order (left-to-right, top-to-bottom).
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_leaves(&mut out);
        out
    }

    fn collect_leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf { pane } => out.push(*pane),
            Node::Split { first, second, .. } => {
                first.collect_leaves(out);
                second.collect_leaves(out);
            }
        }
    }

    pub fn first_leaf(&self) -> PaneId {
        match self {
            Node::Leaf { pane } => *pane,
            Node::Split { first, .. } => first.first_leaf(),
        }
    }

    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            Node::Leaf { pane } => *pane == id,
            Node::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    /// Replaces leaf `target` with a split holding `target` first and `new` second.
    /// Returns `false` if `target` is not in the tree.
    pub fn split(&mut self, target: PaneId, axis: Axis, new: PaneId) -> bool {
        match self {
            Node::Leaf { pane } if *pane == target => {
                *self = Node::Split {
                    axis,
                    ratio: 0.5,
                    first: Box::new(Node::leaf(target)),
                    second: Box::new(Node::leaf(new)),
                };
                true
            }
            Node::Leaf { .. } => false,
            Node::Split { first, second, .. } => {
                first.split(target, axis, new) || second.split(target, axis, new)
            }
        }
    }

    /// Swaps the two children of the split directly holding leaf `id` (puts a new pane
    /// before its sibling). Returns `false` if `id` is not a direct child of a split.
    pub fn swap_sibling(&mut self, id: PaneId) -> bool {
        match self {
            Node::Leaf { .. } => false,
            Node::Split { first, second, .. } => {
                let direct = |n: &Node| matches!(n, Node::Leaf { pane } if *pane == id);
                if direct(first) || direct(second) {
                    std::mem::swap(first, second);
                    true
                } else {
                    first.swap_sibling(id) || second.swap_sibling(id)
                }
            }
        }
    }

    /// Exchanges the places of leaves `a` and `b` (sizes stay where they are).
    pub fn swap_leaves(&mut self, a: PaneId, b: PaneId) {
        match self {
            Node::Leaf { pane } if *pane == a => *pane = b,
            Node::Leaf { pane } if *pane == b => *pane = a,
            Node::Leaf { .. } => {}
            Node::Split { first, second, .. } => {
                first.swap_leaves(a, b);
                second.swap_leaves(a, b);
            }
        }
    }

    /// Moves pane `id` one step towards `dir`: it trades places with the pane next to it
    /// that way, or, at the edge of the tab, takes that whole side (full height for
    /// left/right, full width for up/down). Returns `false` if nothing changed.
    pub fn move_pane(&mut self, id: PaneId, dir: Dir) -> bool {
        if !self.contains(id) || matches!(self, Node::Leaf { .. }) {
            return false;
        }
        let rects = self.rects(VIRTUAL_AREA);
        if let Some(other) = neighbor(&rects, id, dir) {
            self.swap_leaves(id, other);
            return true;
        }
        let (axis, first) = match dir {
            Dir::Left => (Axis::Horizontal, true),
            Dir::Right => (Axis::Horizontal, false),
            Dir::Up => (Axis::Vertical, true),
            Dir::Down => (Axis::Vertical, false),
        };
        // Already the whole side: nothing to do.
        if let Node::Split {
            axis: a,
            first: f,
            second: s,
            ..
        } = self
        {
            let side = if first { f } else { s };
            if *a == axis && matches!(**side, Node::Leaf { pane } if pane == id) {
                return false;
            }
        }
        if self.remove(id).is_none() {
            return false;
        }
        self.wrap(id, axis, 0.5, first);
        true
    }

    /// Replaces leaf `old` with leaf `new` in place. Returns `false` if `old` is absent.
    pub fn replace_leaf(&mut self, old: PaneId, new: PaneId) -> bool {
        match self {
            Node::Leaf { pane } if *pane == old => {
                *pane = new;
                true
            }
            Node::Leaf { .. } => false,
            Node::Split { first, second, .. } => {
                first.replace_leaf(old, new) || second.replace_leaf(old, new)
            }
        }
    }

    /// Wraps the whole tree in a new split with leaf `new` on one side. `new_first`
    /// puts it left/top; `ratio` is the share of the first child.
    pub fn wrap(&mut self, new: PaneId, axis: Axis, ratio: f32, new_first: bool) {
        let old = std::mem::replace(self, Node::leaf(new));
        let (first, second) = if new_first {
            (Node::leaf(new), old)
        } else {
            (old, Node::leaf(new))
        };
        *self = Node::Split {
            axis,
            ratio: ratio.clamp(MIN_RATIO, MAX_RATIO),
            first: Box::new(first),
            second: Box::new(second),
        };
    }

    /// Removes leaf `target`; its sibling takes the parent's place.
    ///
    /// Returns the pane that should receive focus (the first leaf of the sibling), or
    /// `None` if `target` is not found or is the only leaf (the root cannot be removed).
    pub fn remove(&mut self, target: PaneId) -> Option<PaneId> {
        let Node::Split { first, second, .. } = self else {
            return None;
        };
        let sibling = if matches!(**first, Node::Leaf { pane } if pane == target) {
            Some(std::mem::replace(second.as_mut(), Node::leaf(target)))
        } else if matches!(**second, Node::Leaf { pane } if pane == target) {
            Some(std::mem::replace(first.as_mut(), Node::leaf(target)))
        } else {
            None
        };
        match sibling {
            Some(node) => {
                let focus = node.first_leaf();
                *self = node;
                Some(focus)
            }
            None => first.remove(target).or_else(|| second.remove(target)),
        }
    }

    /// Grows (`delta > 0`) or shrinks the pane `target` along `axis` by moving the divider
    /// of its nearest ancestor split with that axis. Returns `false` if nothing changed.
    /// Sets the ratio of the split directly holding `pane` (its share if it is the first
    /// child, the rest otherwise). Returns whether such a split exists.
    pub fn set_ratio_of(&mut self, pane: PaneId, first_share: f32) -> bool {
        match self {
            Node::Leaf { .. } => false,
            Node::Split {
                ratio,
                first,
                second,
                ..
            } => {
                let is_leaf = |n: &Node| matches!(n, Node::Leaf { pane: p } if *p == pane);
                if is_leaf(first) || is_leaf(second) {
                    *ratio = first_share.clamp(MIN_RATIO, MAX_RATIO);
                    true
                } else {
                    first.set_ratio_of(pane, first_share) || second.set_ratio_of(pane, first_share)
                }
            }
        }
    }

    pub fn resize(&mut self, target: PaneId, axis: Axis, delta: f32) -> bool {
        self.resize_inner(target, axis, delta) == Resize::Done
    }

    fn resize_inner(&mut self, target: PaneId, axis: Axis, delta: f32) -> Resize {
        match self {
            Node::Leaf { pane } if *pane == target => Resize::Found,
            Node::Leaf { .. } => Resize::NotFound,
            Node::Split {
                axis: my_axis,
                ratio,
                first,
                second,
            } => {
                let (res, in_first) = match first.resize_inner(target, axis, delta) {
                    Resize::NotFound => (second.resize_inner(target, axis, delta), false),
                    r => (r, true),
                };
                match res {
                    Resize::Found if *my_axis == axis => {
                        let signed = if in_first { delta } else { -delta };
                        let new = (*ratio + signed).clamp(MIN_RATIO, MAX_RATIO);
                        if (new - *ratio).abs() < f32::EPSILON {
                            Resize::AtLimit
                        } else {
                            *ratio = new;
                            Resize::Done
                        }
                    }
                    other => other,
                }
            }
        }
    }

    /// Computes the rectangle of every leaf inside `area`.
    pub fn rects(&self, area: Rect) -> Vec<(PaneId, Rect)> {
        let mut out = Vec::new();
        self.collect_rects(area, &mut out);
        out
    }

    fn collect_rects(&self, area: Rect, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            Node::Leaf { pane } => out.push((*pane, area)),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (a, b) = split_rect(area, *axis, *ratio);
                first.collect_rects(a, out);
                second.collect_rects(b, out);
            }
        }
    }

    /// Clamps every ratio into the valid range (used after deserializing user data).
    pub fn sanitize(&mut self) {
        if let Node::Split {
            ratio,
            first,
            second,
            ..
        } = self
        {
            *ratio = if ratio.is_finite() {
                ratio.clamp(MIN_RATIO, MAX_RATIO)
            } else {
                0.5
            };
            first.sanitize();
            second.sanitize();
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Resize {
    NotFound,
    /// Target found; still looking for an ancestor split with the right axis.
    Found,
    Done,
    /// The right split was found but its ratio is already at the limit.
    AtLimit,
}

/// Splits `area` along `axis`, giving `ratio` of it to the first part. When there is room,
/// both parts get at least one cell.
/// The boundary between the two children of a split, for mouse resizing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divider {
    /// Path from the root: `false` = first child, `true` = second child.
    pub path: Vec<bool>,
    pub axis: Axis,
    /// The area the split divides.
    pub area: Rect,
    /// The cells that grab this divider: the touching border lines of both sides.
    pub hit: Rect,
}

impl Divider {
    /// The ratio that puts the boundary at the mouse position.
    pub fn ratio_at(&self, x: u16, y: u16) -> f32 {
        let (pos, start, total) = match self.axis {
            Axis::Horizontal => (x, self.area.x, self.area.width),
            Axis::Vertical => (y, self.area.y, self.area.height),
        };
        let first = (pos.saturating_sub(start) + 1).min(total);
        f32::from(first) / f32::from(total.max(1))
    }
}

impl Node {
    /// Every split boundary within `area`, outermost first.
    pub fn dividers(&self, area: Rect) -> Vec<Divider> {
        let mut out = Vec::new();
        self.collect_dividers(area, &mut Vec::new(), &mut out);
        out
    }

    fn collect_dividers(&self, area: Rect, path: &mut Vec<bool>, out: &mut Vec<Divider>) {
        if let Node::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        {
            let (a, b) = split_rect(area, *axis, *ratio);
            let hit = match axis {
                Axis::Horizontal => Rect::new(b.x.saturating_sub(1), area.y, 2, area.height),
                Axis::Vertical => Rect::new(area.x, b.y.saturating_sub(1), area.width, 2),
            };
            out.push(Divider {
                path: path.clone(),
                axis: *axis,
                area,
                hit,
            });
            path.push(false);
            first.collect_dividers(a, path, out);
            path.pop();
            path.push(true);
            second.collect_dividers(b, path, out);
            path.pop();
        }
    }

    /// Sets the ratio of the split at `path`. Returns `false` if there is none.
    pub fn set_ratio(&mut self, path: &[bool], new_ratio: f32) -> bool {
        match (self, path.split_first()) {
            (Node::Split { ratio, .. }, None) => {
                *ratio = new_ratio.clamp(MIN_RATIO, MAX_RATIO);
                true
            }
            (Node::Split { first, second, .. }, Some((side, rest))) => {
                if *side {
                    second.set_ratio(rest, new_ratio)
                } else {
                    first.set_ratio(rest, new_ratio)
                }
            }
            (Node::Leaf { .. }, _) => false,
        }
    }
}

pub fn split_rect(area: Rect, axis: Axis, ratio: f32) -> (Rect, Rect) {
    let total = match axis {
        Axis::Horizontal => area.width,
        Axis::Vertical => area.height,
    };
    let mut first = (f32::from(total) * ratio).round() as u16;
    if total >= 2 {
        first = first.clamp(1, total - 1);
    } else {
        first = first.min(total);
    }
    let second = total - first;
    match axis {
        Axis::Horizontal => (
            Rect::new(area.x, area.y, first, area.height),
            Rect::new(area.x + first, area.y, second, area.height),
        ),
        Axis::Vertical => (
            Rect::new(area.x, area.y, area.width, first),
            Rect::new(area.x, area.y + first, area.width, second),
        ),
    }
}

/// A large virtual canvas used for direction math, so navigation does not depend on the
/// real terminal size.
pub const VIRTUAL_AREA: Rect = Rect::new(0, 0, 10_000, 10_000);

/// Finds the nearest pane from `from` in direction `dir`, among panes whose span overlaps.
pub fn neighbor(rects: &[(PaneId, Rect)], from: PaneId, dir: Dir) -> Option<PaneId> {
    let (_, f) = rects.iter().find(|(id, _)| *id == from)?;
    let (fcx, fcy) = f.center2();
    rects
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, r)| {
            let (gap, overlaps, center_dist) = match dir {
                Dir::Right if r.x >= f.right() => (
                    r.x - f.right(),
                    r.y < f.bottom() && r.bottom() > f.y,
                    r.center2().1.abs_diff(fcy),
                ),
                Dir::Left if r.right() <= f.x => (
                    f.x - r.right(),
                    r.y < f.bottom() && r.bottom() > f.y,
                    r.center2().1.abs_diff(fcy),
                ),
                Dir::Down if r.y >= f.bottom() => (
                    r.y - f.bottom(),
                    r.x < f.right() && r.right() > f.x,
                    r.center2().0.abs_diff(fcx),
                ),
                Dir::Up if r.bottom() <= f.y => (
                    f.y - r.bottom(),
                    r.x < f.right() && r.right() > f.x,
                    r.center2().0.abs_diff(fcx),
                ),
                _ => return None,
            };
            overlaps.then_some((gap, center_dist, *id))
        })
        .min_by_key(|(gap, center_dist, _)| (*gap, *center_dist))
        .map(|(_, _, id)| id)
}

/// Serializable description of all tabs, used for saved layouts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutSnapshot {
    pub version: u32,
    pub active: usize,
    pub tabs: Vec<TabSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabSnapshot {
    /// A name given in the setup, shown on the tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub root: Node,
    pub focused: PaneId,
    pub panes: Vec<(PaneId, PaneKind)>,
    /// Files shown by editor panes. Optional, so layouts saved before M1 still load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<(PaneId, PathBuf)>,
    /// Shells chosen for terminal panes (others run the default one).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shells: Vec<(PaneId, String)>,
    /// What each agent pane runs, and its conversation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_panes: Vec<(PaneId, crate::model::agent::AgentSaved)>,
    /// Commands typed into terminal panes when they start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<(PaneId, String)>,
}

impl LayoutSnapshot {
    /// What it starts besides the shells of these names: the commands typed into terminals, and
    /// programs in place of a shell. Written so that nothing in it is hidden.
    pub fn starts(&self, shells: &[String]) -> Vec<String> {
        let plain = |text: &str| {
            let words = text.split_inclusive(char::is_whitespace);
            let mut out = String::new();
            let mut spaces = 0;
            for word in words {
                spaces = if word.trim().is_empty() {
                    spaces + 1
                } else {
                    0
                };
                match spaces {
                    0..=3 => out.extend(word.escape_debug()),
                    4 => out.push_str("[…] "),
                    _ => {}
                }
            }
            out.trim_end().to_string()
        };
        let mut out = Vec::new();
        for tab in &self.tabs {
            let other = |s: &&(PaneId, String)| !is_shell(shells, &s.1);
            out.extend(tab.shells.iter().filter(other).map(|(_, s)| plain(s)));
            out.extend(tab.runs.iter().map(|(_, r)| plain(r)));
        }
        out
    }

    /// Leaves out what [`LayoutSnapshot::starts`] lists: the terminals open with a shell.
    pub fn without_starts(mut self, shells: &[String]) -> Self {
        for tab in &mut self.tabs {
            tab.runs.clear();
            tab.shells.retain(|(_, s)| is_shell(shells, s));
        }
        self
    }

    /// The agents it starts.
    pub fn agents(&self) -> Vec<String> {
        let all = self.tabs.iter().flat_map(|t| &t.agent_panes);
        all.map(|(_, a)| format!("{} (an agent)", a.program.escape_debug()))
            .collect()
    }

    /// With a shell in place of each agent.
    pub fn without_agents(mut self) -> Self {
        for tab in &mut self.tabs {
            tab.agent_panes.clear();
            for (_, kind) in &mut tab.panes {
                if *kind == PaneKind::Agent {
                    *kind = PaneKind::Terminal;
                }
            }
        }
        self
    }

    /// Whether every file it opens is named as one inside `root`. Any other path is not even
    /// looked at: on Windows that may already sign in to someone's server.
    pub fn stays_in(&self, root: &std::path::Path) -> bool {
        use std::path::Component;
        let inside = |p: &PathBuf| {
            p.strip_prefix(root)
                .is_ok_and(|rel| rel.components().all(|c| matches!(c, Component::Normal(_))))
        };
        self.tabs
            .iter()
            .flat_map(|t| &t.paths)
            .all(|(_, p)| inside(p))
    }
}

fn is_shell(shells: &[String], name: &str) -> bool {
    name.trim().is_empty() || shells.iter().any(|s| s.eq_ignore_ascii_case(name))
}

impl TabSnapshot {
    /// A tab of `root` with nothing else known about its panes yet.
    pub fn empty(root: Node) -> Self {
        let focused = root.first_leaf();
        TabSnapshot {
            name: None,
            root,
            focused,
            panes: Vec::new(),
            paths: Vec::new(),
            shells: Vec::new(),
            agent_panes: Vec::new(),
            runs: Vec::new(),
        }
    }
}

impl LayoutSnapshot {
    pub const VERSION: u32 = 1;

    /// Checks structural invariants of untrusted (on-disk) data.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != Self::VERSION {
            return Err(format!(
                "unsupported layout version {} (expected {})",
                self.version,
                Self::VERSION
            ));
        }
        if self.tabs.is_empty() {
            return Err("layout has no tabs".into());
        }
        if self.active >= self.tabs.len() {
            return Err("active tab index out of range".into());
        }
        let mut seen = std::collections::HashSet::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            let leaves = tab.root.leaves();
            let mut declared: Vec<PaneId> = tab.panes.iter().map(|(id, _)| *id).collect();
            let mut sorted = leaves.clone();
            sorted.sort();
            declared.sort();
            if sorted != declared {
                return Err(format!("tab {}: panes do not match the layout tree", i + 1));
            }
            if !leaves.contains(&tab.focused) {
                return Err(format!("tab {}: focused pane is not in the tab", i + 1));
            }
            for (id, _) in &tab.paths {
                if !tab
                    .panes
                    .iter()
                    .any(|(p, k)| p == id && *k == PaneKind::Editor)
                {
                    return Err(format!(
                        "tab {}: a file path belongs to a non-editor pane",
                        i + 1
                    ));
                }
            }
            for id in leaves {
                if !seen.insert(id) {
                    return Err(format!("pane id {} appears more than once", id.0));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: u64) -> PaneId {
        PaneId(n)
    }

    /// 1 | (2 / 3)
    fn three() -> Node {
        let mut n = Node::leaf(p(1));
        assert!(n.split(p(1), Axis::Horizontal, p(2)));
        assert!(n.split(p(2), Axis::Vertical, p(3)));
        n
    }

    #[test]
    fn split_and_leaves_order() {
        let n = three();
        assert_eq!(n.leaves(), vec![p(1), p(2), p(3)]);
        assert!(!Node::leaf(p(1)).clone().split(p(9), Axis::Vertical, p(2)));
    }

    #[test]
    fn a_pane_comes_back_to_where_it_was() {
        // 1 | (2 / 3)
        for id in [1, 2, 3] {
            let mut n = three();
            let place = n.place_of(p(id)).unwrap();
            n.remove(p(id)).unwrap();
            n.put_back(p(id), &place);
            assert_eq!(n, three(), "{id}");
        }
        assert_eq!(Node::leaf(p(1)).place_of(p(1)), None);
        assert_eq!(three().place_of(p(9)), None);
        // Its neighbour went meanwhile: along the same side of all that is left.
        let mut n = three();
        let place = n.place_of(p(3)).unwrap();
        n.remove(p(3)).unwrap();
        n.remove(p(2)).unwrap();
        n.put_back(p(3), &place);
        assert_eq!(n.leaves(), vec![p(1), p(3)]);
        // One along a whole side stays that, whatever came beside the others.
        let mut n = three();
        n.wrap(p(4), Axis::Vertical, 0.7, false);
        let place = n.place_of(p(4)).unwrap();
        n.remove(p(4)).unwrap();
        n.wrap(p(5), Axis::Horizontal, 0.5, false);
        n.put_back(p(4), &place);
        let Node::Split { second, axis, .. } = &n else {
            panic!()
        };
        assert_eq!((&**second, *axis), (&Node::leaf(p(4)), Axis::Vertical));
        let mut n = three();
        n.put_back(p(0), &Place::below(0.7));
        assert_eq!(n.leaves(), vec![p(1), p(2), p(3), p(0)]);
        // Two with whole sides, whichever goes and comes first.
        n.put_back(p(9), &Place::at_left(0.2));
        let before = n.clone();
        for order in [[0, 9], [9, 0]] {
            let gone = order.map(|id| {
                let place = n.place_of(p(id)).unwrap();
                n.remove(p(id));
                (id, place)
            });
            for (id, place) in gone.iter().rev() {
                n.put_back(p(*id), place);
            }
            assert_eq!(n, before, "{order:?}");
        }
        // It is still under all of the others, not under the one it was beside.
        let place = n.place_of(p(0)).unwrap();
        n.remove(p(0));
        assert!(n.split(p(3), Axis::Horizontal, p(4)));
        n.put_back(p(0), &place);
        let mut same = n.clone();
        same.remove(p(9));
        assert!(same.place_of(p(0)).unwrap().whole);
    }

    #[test]
    fn a_pane_keeps_its_size_in_a_larger_window() {
        let mut n = three();
        n.put_back(p(9), &Place::at_left(0.25));
        n.keep_size(p(9), 2., 1.);
        let Node::Split { ratio, .. } = &n else {
            panic!()
        };
        assert!((ratio - 0.125).abs() < 1e-4);
        // At the bottom, only its height counts.
        n.keep_size(p(3), 2., 1.);
        n.keep_size(p(3), 1., 2.);
        let at = n.place_of(p(3)).unwrap();
        assert!((at.ratio - 0.75).abs() < 1e-4);
    }

    #[test]
    fn panes_are_arranged_in_reading_order_and_evenly() {
        let area = Rect::new(0, 0, 120, 60);
        let sizes = |how: Arrange, n: u64| {
            let all: Vec<PaneId> = (1..=n).map(p).collect();
            let tree = how.tree(&all).unwrap();
            assert_eq!(tree.leaves(), all);
            let rects = tree.rects(area);
            rects
                .iter()
                .map(|(_, r)| (r.width, r.height))
                .collect::<Vec<_>>()
        };
        assert_eq!(sizes(Arrange::Grid, 1), [(120, 60)]);
        assert_eq!(sizes(Arrange::Grid, 4), [(60, 30); 4]);
        assert_eq!(
            sizes(Arrange::Grid, 5),
            [(40, 30), (40, 30), (40, 30), (60, 30), (60, 30)]
        );
        assert_eq!(sizes(Arrange::Columns, 3), [(40, 60); 3]);
        assert_eq!(sizes(Arrange::Rows, 3), [(120, 20); 3]);
        assert_eq!(sizes(Arrange::Main, 3), [(72, 60), (48, 30), (48, 30)]);
        assert_eq!(Arrange::Grid.tree(&[]), None);

        // 1 | 2 | 3, after two splits of halves.
        let mut n = Node::leaf(p(1));
        n.split(p(1), Axis::Horizontal, p(2));
        n.split(p(2), Axis::Horizontal, p(3));
        n.even_out();
        assert_eq!(n, Arrange::Columns.tree(&[p(1), p(2), p(3)]).unwrap());
    }

    #[test]
    fn a_pane_is_put_beside_another_or_at_a_whole_side() {
        let mut n = three();
        assert!(n.put_beside(p(1), p(3), Dir::Left));
        // 2 / (1 | 3)
        assert_eq!(n.leaves(), vec![p(2), p(1), p(3)]);
        assert!(!n.put_beside(p(1), p(1), Dir::Left));
        assert!(!n.put_beside(p(1), p(9), Dir::Left));
        assert_eq!(n.leaves().len(), 3);
        assert!(n.put_at_side(p(3), Dir::Up));
        assert_eq!(n.leaves(), vec![p(3), p(2), p(1)]);
        // As large as each of those below it.
        let rects = n.rects(Rect::new(0, 0, 90, 90));
        assert!(rects.iter().all(|(_, r)| r.height == 30 && r.width == 90));
        assert!(!Node::leaf(p(1)).put_at_side(p(1), Dir::Up));
    }

    #[test]
    fn moving_a_pane_swaps_with_its_neighbour_or_takes_the_edge() {
        // 1 | (2 / 3): 3 moves up past 2, then left past 1.
        let mut n = three();
        assert!(n.move_pane(p(3), Dir::Up));
        assert_eq!(n.leaves(), vec![p(1), p(3), p(2)]);
        assert!(n.move_pane(p(3), Dir::Left));
        assert_eq!(n.leaves(), vec![p(3), p(1), p(2)]);
        // 3 is now the whole left side: left again changes nothing.
        assert!(!n.move_pane(p(3), Dir::Left));
        // Up from the right column's top pane (1): no pane above, so 1 takes the top.
        assert!(n.move_pane(p(1), Dir::Up));
        let rects = n.rects(Rect::new(0, 0, 100, 40));
        assert_eq!(rects[0], (p(1), Rect::new(0, 0, 100, 20)));
        assert_eq!(n.leaves(), vec![p(1), p(3), p(2)]);
        // A lone pane cannot move; unknown panes neither.
        assert!(!Node::leaf(p(1)).move_pane(p(1), Dir::Right));
        assert!(!n.move_pane(p(9), Dir::Right));
    }

    #[test]
    fn rects_tile_area_exactly() {
        let n = three();
        let area = Rect::new(0, 0, 81, 25);
        let rects = n.rects(area);
        let total: u32 = rects.iter().map(|(_, r)| r.area()).sum();
        assert_eq!(total, area.area());
        assert_eq!(rects[0].1, Rect::new(0, 0, 41, 25));
        assert_eq!(rects[1].1, Rect::new(41, 0, 40, 13));
        assert_eq!(rects[2].1, Rect::new(41, 13, 40, 12));
    }

    #[test]
    fn split_rect_keeps_both_sides_visible() {
        let (a, b) = split_rect(Rect::new(0, 0, 10, 2), Axis::Horizontal, 0.99);
        assert_eq!((a.width, b.width), (9, 1));
        let (a, b) = split_rect(Rect::new(0, 0, 1, 1), Axis::Horizontal, 0.5);
        assert_eq!(a.width + b.width, 1);
    }

    #[test]
    fn remove_promotes_sibling_and_returns_focus() {
        let mut n = three();
        assert_eq!(n.remove(p(1)), Some(p(2)));
        assert_eq!(n.leaves(), vec![p(2), p(3)]);
        assert_eq!(n.remove(p(3)), Some(p(2)));
        assert_eq!(n, Node::leaf(p(2)));
        // The root leaf cannot be removed.
        assert_eq!(n.remove(p(2)), None);
        assert_eq!(n.remove(p(42)), None);
    }

    #[test]
    fn resize_moves_nearest_matching_divider() {
        let mut n = three();
        // Pane 3 is in the second half of the horizontal split: growing it moves the divider left.
        assert!(n.resize(p(3), Axis::Horizontal, 0.1));
        let Node::Split { ratio, .. } = &n else {
            panic!("expected split")
        };
        assert!((ratio - 0.4).abs() < 1e-6);
        // Pane 1 has no vertical ancestor.
        assert!(!n.resize(p(1), Axis::Vertical, 0.1));
    }

    #[test]
    fn resize_clamps() {
        let mut n = three();
        for _ in 0..20 {
            n.resize(p(1), Axis::Horizontal, 0.1);
        }
        let Node::Split { ratio, .. } = &n else {
            panic!("expected split")
        };
        assert!((ratio - MAX_RATIO).abs() < 1e-6);
    }

    #[test]
    fn directional_neighbors() {
        let rects = three().rects(VIRTUAL_AREA);
        assert_eq!(neighbor(&rects, p(1), Dir::Right), Some(p(2)));
        assert_eq!(neighbor(&rects, p(2), Dir::Down), Some(p(3)));
        assert_eq!(neighbor(&rects, p(3), Dir::Up), Some(p(2)));
        assert_eq!(neighbor(&rects, p(3), Dir::Left), Some(p(1)));
        assert_eq!(neighbor(&rects, p(1), Dir::Left), None);
        assert_eq!(neighbor(&rects, p(1), Dir::Up), None);
    }

    #[test]
    fn snapshot_validation() {
        let root = three();
        let good = LayoutSnapshot {
            version: LayoutSnapshot::VERSION,
            active: 0,
            tabs: vec![TabSnapshot {
                name: None,
                runs: vec![],
                root: root.clone(),
                focused: p(2),
                panes: vec![
                    (p(1), PaneKind::Welcome),
                    (p(2), PaneKind::Scratch),
                    (p(3), PaneKind::Help),
                ],
                paths: vec![],
                shells: vec![],
                agent_panes: vec![],
            }],
        };
        assert!(good.validate().is_ok());

        let mut missing = good.clone();
        missing.tabs[0].panes.pop();
        assert!(missing.validate().is_err());

        let mut bad_focus = good.clone();
        bad_focus.tabs[0].focused = p(9);
        assert!(bad_focus.validate().is_err());

        let mut dup = good.clone();
        dup.tabs.push(good.tabs[0].clone());
        assert!(dup.validate().is_err());

        let json = serde_json::to_string(&good).unwrap();
        let back: LayoutSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, good);
    }

    #[test]
    fn dividers_hit_both_borders_and_set_ratio() {
        let mut n = three(); // 1 | (2 / 3)
        let area = Rect::new(0, 0, 100, 10);
        let ds = n.dividers(area);
        assert_eq!(ds.len(), 2);
        assert_eq!(ds[0].path, Vec::<bool>::new());
        assert_eq!(ds[0].hit, Rect::new(49, 0, 2, 10));
        assert_eq!(ds[1].path, vec![true]);
        assert_eq!(ds[1].axis, Axis::Vertical);
        let r = ds[0].ratio_at(29, 5);
        assert!((r - 0.3).abs() < 1e-6);
        assert!(n.set_ratio(&[], r));
        assert_eq!(n.rects(area)[0].1.width, 30);
        assert!(n.set_ratio(&[true], 0.99));
        assert!(!n.set_ratio(&[false], 0.5), "first child is a leaf");
    }

    #[test]
    fn replace_and_wrap() {
        let mut n = three();
        assert!(n.replace_leaf(p(2), p(9)));
        assert_eq!(n.leaves(), vec![p(1), p(9), p(3)]);
        n.wrap(p(7), Axis::Horizontal, 0.2, true);
        assert_eq!(n.leaves(), vec![p(7), p(1), p(9), p(3)]);
        let rects = n.rects(Rect::new(0, 0, 100, 10));
        assert_eq!(rects[0].1.width, 20);
    }

    #[test]
    fn old_snapshots_without_paths_still_load() {
        let json = r#"{"version":1,"active":0,"tabs":[{"root":{"type":"leaf","pane":1},"focused":1,"panes":[[1,"welcome"]]}]}"#;
        let snap: LayoutSnapshot = serde_json::from_str(json).unwrap();
        assert!(snap.validate().is_ok());
        assert!(snap.tabs[0].paths.is_empty());
    }

    #[test]
    fn sanitize_fixes_bad_ratios() {
        let mut n = Node::Split {
            axis: Axis::Horizontal,
            ratio: f32::NAN,
            first: Box::new(Node::leaf(p(1))),
            second: Box::new(Node::Split {
                axis: Axis::Vertical,
                ratio: 7.0,
                first: Box::new(Node::leaf(p(2))),
                second: Box::new(Node::leaf(p(3))),
            }),
        };
        n.sanitize();
        let Node::Split { ratio, second, .. } = &n else {
            panic!()
        };
        assert_eq!(*ratio, 0.5);
        let Node::Split { ratio, .. } = second.as_ref() else {
            panic!()
        };
        assert_eq!(*ratio, MAX_RATIO);
    }
}
