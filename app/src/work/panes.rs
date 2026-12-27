//! Panes: the split area in the middle and the dock below, each pane with its own tabs. Tabs
//! are dragged between panes, or to a pane's edge to split it.

use std::cell::Cell;

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, FocusHandle, Focusable, MouseButton,
    MouseMoveEvent, Pixels, ScrollHandle, SharedString, Size, Stateful, Window, canvas, div,
    prelude::*, px, relative,
};
use hefest_core::model::layout::{MAX_RATIO, MIN_RATIO, Place, neighbor};
use hefest_core::model::preview::Preview;
use hefest_core::{Axis, Dir, Node, PaneId, Rect};

use crate::base::actions::*;
use crate::base::platform::{MAC, TERMINAL_KEY};
use crate::base::theme::Theme;
use crate::base::ui::{divider, icon, tip, tool_button};
use crate::code::search_tab::SearchTab;
use crate::panels::board::BoardView;
use crate::panels::tickets::TicketView;
use crate::views::diff_view::DiffView;
use crate::views::editor_view::EditorView;
use crate::views::log_view::LogView;
use crate::views::preview::PreviewView;
use crate::views::result_view::ResultView;
use crate::views::terminal_view::TerminalView;
use crate::work::Workspace;
use crate::work::arrange::{Dragged, What, line_of, snapped};
use crate::work::picker::Choice;

/// Where shells open. It starts below the others, goes where it is dragged, and can be hidden
/// while its shells run on.
pub const DOCK: PaneId = PaneId(0);

/// The panel with the files, the changes, the worktrees and so on. It has no tabs; else it is a
/// pane as the others are.
pub const SIDE: PaneId = PaneId(u64::MAX);

/// Agents that are put down on the shelf, where that is shown. It is never among the panes.
pub const SHELF: PaneId = PaneId(u64::MAX - 1);

/// None of these.
pub fn is_main(id: PaneId) -> bool {
    id != DOCK && id != SIDE && id != SHELF
}
/// How wide the panel is at first.
pub const SIDE_WIDTH: f32 = 306.;
/// The corner of the work beside the menu.
pub const CORNER: f32 = 10.;
/// No pane is dragged to less.
const LEAST: f32 = 140.;

#[derive(Clone, PartialEq)]
pub enum Item {
    Editor(Entity<EditorView>),
    /// A shell, or an agent.
    Terminal(Entity<TerminalView>),
    Diff(Entity<DiffView>),
    Log(Entity<LogView>),
    Board(Entity<BoardView>),
    Preview(Entity<PreviewView>),
    Ticket(Entity<TicketView>),
    Search(Entity<SearchTab>),
    Result(Entity<ResultView>),
}

impl Item {
    pub fn focus(&self, cx: &App) -> FocusHandle {
        match self {
            Item::Editor(v) => v.focus_handle(cx),
            Item::Terminal(v) => v.focus_handle(cx),
            Item::Diff(v) => v.focus_handle(cx),
            Item::Log(v) => v.focus_handle(cx),
            Item::Board(v) => v.focus_handle(cx),
            Item::Preview(v) => v.focus_handle(cx),
            Item::Ticket(v) => v.focus_handle(cx),
            Item::Search(v) => v.focus_handle(cx),
            Item::Result(v) => v.focus_handle(cx),
        }
    }

    pub fn set_theme(&self, t: Theme, cx: &mut App) {
        match self {
            Item::Editor(v) => v.update(cx, |v, cx| v.set_theme(t, cx)),
            Item::Terminal(v) => v.update(cx, |v, cx| v.set_theme(t, cx)),
            Item::Diff(v) => v.update(cx, |v, cx| v.set_theme(t, cx)),
            Item::Log(v) => v.update(cx, |v, cx| v.set_theme(t, cx)),
            Item::Board(v) => v.update(cx, |v, cx| v.set_theme(t, cx)),
            Item::Preview(v) => v.update(cx, |v, cx| v.set_theme(t, cx)),
            Item::Ticket(v) => v.update(cx, |v, cx| v.set_theme(t, cx)),
            Item::Search(v) => v.update(cx, |v, cx| v.set_theme(t, cx)),
            Item::Result(v) => v.update(cx, |v, cx| v.set_theme(t, cx)),
        }
    }

    fn view(&self) -> AnyElement {
        match self {
            Item::Editor(v) => v.clone().into_any_element(),
            Item::Terminal(v) => v.clone().into_any_element(),
            Item::Diff(v) => v.clone().into_any_element(),
            Item::Log(v) => v.clone().into_any_element(),
            Item::Board(v) => v.clone().into_any_element(),
            Item::Preview(v) => v.clone().into_any_element(),
            Item::Ticket(v) => v.clone().into_any_element(),
            Item::Search(v) => v.clone().into_any_element(),
            Item::Result(v) => v.clone().into_any_element(),
        }
    }
}

#[derive(Default)]
pub struct Group {
    pub items: Vec<Item>,
    pub active: usize,
    tabs: ScrollHandle,
    /// The tab last scrolled to, how many there were, how long its name was, and how wide the
    /// pane.
    shown: Cell<(usize, usize, usize, usize)>,
}

impl Group {
    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.active)
    }

    /// Brings the tab in front into view, once: after that you scroll where you like.
    fn follow(&self, title: usize, width: f32) {
        let now = (self.active, self.items.len(), title, width as usize);
        if self.shown.replace(now) != now {
            self.tabs.scroll_to_item(self.active);
        }
    }
}

/// A part of the split area, in shares of its width and height.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Share {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Share {
    pub const ALL: Share = Share {
        x: 0.,
        y: 0.,
        w: 1.,
        h: 1.,
    };
}

#[derive(Clone, PartialEq)]
pub enum Edge {
    /// The split found by going first (`false`) or second (`true`) at each step.
    Split(Vec<bool>, Axis, Share),
}

pub type Cut = (Vec<bool>, Axis, Share, f32);

pub fn shares(
    node: &Node,
    at: Share,
    path: &mut Vec<bool>,
    out: &mut (Vec<(PaneId, Share)>, Vec<Cut>),
) {
    match node {
        Node::Leaf { pane } => out.0.push((*pane, at)),
        Node::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            out.1.push((path.clone(), *axis, at, *ratio));
            let (a, b) = match axis {
                Axis::Horizontal => {
                    let w = at.w * ratio;
                    let b = Share {
                        x: at.x + w,
                        w: at.w - w,
                        ..at
                    };
                    (Share { w, ..at }, b)
                }
                Axis::Vertical => {
                    let h = at.h * ratio;
                    let b = Share {
                        y: at.y + h,
                        h: at.h - h,
                        ..at
                    };
                    (Share { h, ..at }, b)
                }
            };
            path.push(false);
            shares(first, a, path, out);
            path.pop();
            path.push(true);
            shares(second, b, path, out);
            path.pop();
        }
    }
}

fn set_ratio(node: &mut Node, path: &[bool], to: f32) {
    if let Node::Split {
        ratio,
        first,
        second,
        ..
    } = node
    {
        match path.split_first() {
            None => *ratio = to.clamp(MIN_RATIO, MAX_RATIO),
            Some((false, rest)) => set_ratio(first, rest, to),
            Some((true, rest)) => set_ratio(second, rest, to),
        }
    }
}

impl Workspace {
    // ---- finding -----------------------------------------------------------------------

    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.groups.values().flat_map(|g| g.items.iter())
    }

    pub fn editors(&self) -> impl Iterator<Item = &Entity<EditorView>> {
        self.items().filter_map(|i| match i {
            Item::Editor(e) => Some(e),
            _ => None,
        })
    }

    pub fn current(&self) -> Option<&Item> {
        self.groups.get(&self.focused)?.current()
    }

    /// The editor in the focused pane, or the one you see if a terminal or list has focus.
    pub fn editor(&self) -> Option<&Entity<EditorView>> {
        let shown = |id: &PaneId| match self.groups.get(id)?.current()? {
            Item::Editor(e) => Some(e),
            _ => None,
        };
        shown(&self.focused).or_else(|| {
            let main = shown(&self.last_main);
            main.or_else(|| self.tree.leaves().iter().find_map(shown))
        })
    }

    pub fn is_shown(&self, item: &Item) -> bool {
        !self.behind
            && self.groups.iter().any(|(id, g)| {
                let hidden = !self.tree.contains(*id) || (self.zoomed && *id != self.focused);
                !hidden && g.current() == Some(item)
            })
    }

    pub fn pane_of(&self, item: &Item) -> Option<PaneId> {
        let mut all = self.groups.iter();
        all.find(|(_, g)| g.items.contains(item)).map(|(id, _)| *id)
    }

    pub fn new_pane(&mut self) -> PaneId {
        self.next_pane += 1;
        let id = PaneId(self.next_pane);
        self.groups.insert(id, Group::default());
        id
    }

    pub fn only_agents(&self, id: PaneId) -> bool {
        self.groups.get(&id).is_some_and(|g| {
            !g.items.is_empty() && g.items.iter().all(|i| matches!(i, Item::Terminal(_)))
        })
    }

    /// Where files and diffs open: the pane last used for them, never on top of an agent.
    pub fn main_pane(&mut self) -> PaneId {
        for id in [self.focused, self.last_main] {
            if id != DOCK && self.groups.contains_key(&id) && !self.only_agents(id) {
                return id;
            }
        }
        let leaves = self.tree.leaves();
        let files = |id: &PaneId| is_main(*id) && !self.only_agents(*id);
        if let Some(id) = leaves.into_iter().find(files) {
            return id;
        }
        let id = self.new_pane();
        self.keeping_side(|w| w.tree.wrap(id, Axis::Horizontal, 0.55, true));
        id
    }

    /// Where an agent opens: in the pane in use if that is empty or has agents, with the other
    /// agents, or else beside your files.
    pub fn agent_pane(&mut self) -> PaneId {
        if self.lays_agents() {
            return self.own_pane();
        }
        let mut leaves = self.tree.leaves();
        leaves.retain(|id| is_main(*id));
        let empty = |id: &PaneId| self.groups.get(id).is_some_and(|g| g.items.is_empty());
        let here = self.focused;
        if here != DOCK && (empty(&here) || self.only_agents(here)) {
            return here;
        }
        if let Some(id) = leaves.iter().copied().find(|id| self.only_agents(*id)) {
            return id;
        }
        if let Some(id) = leaves.into_iter().find(empty) {
            return id;
        }
        let id = self.new_pane();
        self.keeping_side(|w| w.tree.wrap(id, Axis::Horizontal, 0.55, false));
        id
    }

    // ---- changing ----------------------------------------------------------------------

    pub fn add(&mut self, item: Item, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(g) = self.groups.get_mut(&pane) {
            let at = (g.active + 1).min(g.items.len());
            g.items.insert(at, item.clone());
        }
        // On the shelf it stays where it is put.
        if pane != SHELF {
            self.show(&item, window, cx);
        }
    }

    /// Brings a tab to the front and focuses it.
    pub fn show(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.pane_of(item) else {
            return;
        };
        if pane == SHELF {
            self.take(item);
            let to = self.agent_pane();
            return self.add(item.clone(), to, window, cx);
        }
        if let Some(g) = self.groups.get_mut(&pane) {
            g.active = g.items.iter().position(|i| i == item).unwrap_or(0);
        }
        if pane == DOCK {
            self.show_dock();
        }
        self.focus_pane(pane, window, cx);
    }

    pub fn focus_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_focused(pane);
        if self.behind {
            return;
        }
        let focus = match self.current() {
            Some(i) => i.focus(cx),
            None => self.focus.clone(),
        };
        window.focus(&focus, cx);
        self.seen(cx);
        self.retitle(window, cx);
        cx.notify();
    }

    fn set_focused(&mut self, pane: PaneId) {
        self.focused = pane;
        if pane != DOCK && !self.only_agents(pane) {
            self.last_main = pane;
        }
    }

    /// Takes a tab out of its pane; an emptied pane goes, unless it is the last.
    pub fn take(&mut self, item: &Item) -> bool {
        let Some(pane) = self.pane_of(item) else {
            return false;
        };
        let Some(g) = self.groups.get_mut(&pane) else {
            return false;
        };
        let Some(i) = g.items.iter().position(|x| x == item) else {
            return false;
        };
        g.items.remove(i);
        if g.active > i || g.active >= g.items.len() {
            g.active = g.active.saturating_sub(1);
        }
        if g.items.is_empty() {
            self.drop_pane(pane);
        }
        true
    }

    fn drop_pane(&mut self, pane: PaneId) {
        if pane == DOCK {
            self.hide_dock();
        } else if pane == SHELF {
            self.groups.remove(&SHELF);
        } else if self.main_panes() < 2 {
            // The last one stays, beside the shells or alone.
        } else if let Some(next) = self.keeping_side(|w| w.tree.remove(pane)) {
            self.groups.remove(&pane);
            self.zoomed = false;
            let next = Some(next).filter(|id| is_main(*id));
            let next = next.unwrap_or_else(|| self.main_leaf());
            if self.focused == pane {
                self.focused = next;
            }
            if self.last_main == pane {
                self.last_main = next;
            }
        }
        if !self.groups.contains_key(&self.focused) {
            self.focused = self.main_leaf();
        }
    }

    /// The first pane that is neither the one for shells nor the panel.
    pub fn main_leaf(&self) -> PaneId {
        let mut leaves = self.tree.leaves().into_iter();
        leaves
            .find(|id| is_main(*id))
            .unwrap_or_else(|| self.tree.first_leaf())
    }

    /// How many panes there are beside those two.
    pub fn main_panes(&self) -> usize {
        let leaves = self.tree.leaves();
        leaves.iter().filter(|id| is_main(**id)).count()
    }

    pub fn dock_shown(&self) -> bool {
        self.tree.contains(DOCK)
    }

    /// Shows the shells where they were last.
    pub fn show_dock(&mut self) {
        if self.dock_shown() {
            return;
        }
        let place = self.dock_place.take().unwrap_or_else(|| {
            let high = f32::from(self.area.size.height).max(480.);
            Place::below(1. - 240. / high)
        });
        self.keeping_side(|w| w.tree.put_back(DOCK, &place));
        self.zoomed = false;
    }

    pub fn hide_dock(&mut self) {
        let Some(place) = self.tree.place_of(DOCK) else {
            return;
        };
        self.dock_place = Some(place);
        self.keeping_side(|w| w.tree.remove(DOCK));
        self.zoomed = false;
        if self.focused == DOCK {
            self.focused = self.last_main;
        }
    }

    pub fn side_shown(&self) -> bool {
        self.tree.contains(SIDE)
    }

    /// Shows the panel, as wide as it was last.
    pub fn show_side(&mut self) {
        if !self.side_shown() {
            let place = self.side_place.take().filter(Place::is_at_left);
            let place = place.unwrap_or_else(|| Place::at_left(self.side_share(SIDE_WIDTH)));
            self.tree.put_back(SIDE, &place);
        }
    }

    pub fn hide_side(&mut self) {
        if let Some(place) = self.tree.place_of(SIDE) {
            self.side_place = Some(place);
            self.tree.remove(SIDE);
        }
    }

    /// How wide the panel is; what it would be at a side, if it is as wide as what is above it.
    pub fn side_width(&self) -> Option<f32> {
        let mut out = (Vec::new(), Vec::new());
        shares(&self.tree, Share::ALL, &mut vec![], &mut out);
        let share = out.0.iter().find(|(id, _)| *id == SIDE)?.1.w;
        let all = f32::from(self.area.size.width);
        Some(if self.tree.place_of(SIDE)?.is_beside() {
            share * all
        } else {
            SIDE_WIDTH
        })
    }

    /// Changes the panes. The panel is no part of that: it has the whole left side, and stays as
    /// wide as it is.
    pub fn keeping_side<R>(&mut self, change: impl FnOnce(&mut Self) -> R) -> R {
        let wide = self.side_width();
        if wide.is_some() {
            self.tree.remove(SIDE);
        }
        let out = change(self);
        if let Some(wide) = wide {
            self.set_side_width(wide);
        }
        out
    }

    /// The panel is shown, this wide.
    pub fn set_side_width(&mut self, wide: f32) {
        self.tree.remove(SIDE);
        let share = wide / f32::from(self.area.size.width).max(1.);
        self.tree.put_back(SIDE, &Place::at_left(share.min(0.8)));
    }

    /// Puts the panel to the left side, wherever it was before.
    pub fn pin_side(&mut self) {
        if self.tree.place_of(SIDE).is_some_and(|p| !p.is_at_left()) {
            self.keeping_side(|_| ());
        }
    }

    /// The part of the area that is so wide.
    pub fn side_share(&self, width: f32) -> f32 {
        (width / f32::from(self.area.size.width).max(1.)).min(0.5)
    }

    /// Takes the shells and the panel out, to arrange the others: `put_aside` ends it.
    pub fn set_aside(&mut self) -> Vec<(PaneId, Place)> {
        let mut out = Vec::new();
        for id in [SIDE, DOCK] {
            if let Some(place) = self.tree.place_of(id) {
                self.tree.remove(id);
                out.push((id, place));
            }
        }
        out
    }

    pub fn put_aside(&mut self, aside: Vec<(PaneId, Place)>) {
        for (id, place) in aside.into_iter().rev() {
            self.tree.put_back(id, &place);
        }
    }

    /// The window has another size: the panel and the shells keep theirs, and the panes between
    /// them take the difference.
    pub fn fit(&mut self, now: Size<Pixels>) {
        let before = self.area.size;
        self.area.size = match self.viewport.replace(now) {
            Some(old) if old == now => return,
            Some(old) => before + (now - old),
            None => now - self.frame_takes(),
        };
        let by = |a: Pixels, b: Pixels| f32::from(b).max(100.) / f32::from(a).max(100.);
        let wide = by(before.width, self.area.size.width);
        let high = by(before.height, self.area.size.height);
        for id in [SIDE, DOCK] {
            self.tree.keep_size(id, wide, high);
        }
        for place in [&mut self.side_place, &mut self.dock_place]
            .into_iter()
            .flatten()
        {
            place.keep_size(wide, high);
        }
    }

    /// What is drawn: with one pane zoomed, that and the panel.
    pub fn shown_tree(&self) -> Node {
        let mut tree = self.tree.clone();
        if self.zoomed {
            for id in self.tree.leaves() {
                if id != self.focused && id != SIDE {
                    tree.remove(id);
                }
            }
        }
        tree
    }

    /// Drops a pane that was made for something that did not open.
    pub fn drop_if_empty(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if self.groups.get(&pane).is_some_and(|g| g.items.is_empty()) {
            self.drop_pane(pane);
            self.focus_pane(self.focused, window, cx);
        }
    }

    /// Closes a tab whose work is safe.
    pub fn remove(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = item.focus(cx).contains_focused(window, cx);
        self.forget(item, cx);
        self.take(item);
        if had_focus {
            self.focus_pane(self.focused, window, cx);
        }
        self.retitle(window, cx);
        cx.notify();
    }

    /// Puts a new pane beside this one, with a second view of the file in front. Another kind
    /// of tab moves there, if the pane has more than one.
    pub fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.focused;
        let id = self.new_pane();
        self.tree.split(from, axis, id);
        self.zoomed = false;
        let group = self.groups.get(&from);
        let several = group.is_some_and(|g| g.items.len() > 1);
        match group.and_then(|g| g.current().cloned()) {
            // Another shell beside a shell, as terminals do.
            Some(Item::Terminal(v)) if self.agents.of(&v).is_none() => {
                self.terminal_at(id, window, cx);
            }
            Some(Item::Editor(e)) => self.add_view(&e, id, window, cx),
            Some(item) if several => {
                self.take(&item);
                self.add(item, id, window, cx);
            }
            _ => self.focus_pane(id, window, cx),
        }
    }

    pub fn close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.groups.get(&self.focused).map(|g| g.items.clone());
        match items {
            Some(items) if !items.is_empty() => self.close_items(items, window, cx),
            _ => {
                self.drop_pane(self.focused);
                self.focus_pane(self.focused, window, cx);
            }
        }
    }

    pub fn focus_dir(&mut self, dir: Dir, window: &mut Window, cx: &mut Context<Self>) {
        let all = Rect::new(0, 0, 1000, 1000);
        let rects = self.tree.rects(all);
        // The panel is not one of them.
        if let Some(to) = neighbor(&rects, self.focused, dir).filter(|id| *id != SIDE) {
            self.zoomed = false;
            self.focus_pane(to, window, cx);
        }
    }

    pub fn move_dir(&mut self, dir: Dir, cx: &mut Context<Self>) {
        self.keeping_side(|w| w.tree.move_pane(w.focused, dir));
        cx.notify();
    }

    /// Moves a tab along its strip, to where another one is.
    fn reorder(&mut self, item: &Item, before: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.pane_of(before).filter(|_| item != before) else {
            return;
        };
        self.take(item);
        if let Some(g) = self.groups.get_mut(&pane) {
            let at = g.items.iter().position(|i| i == before).unwrap_or(0);
            g.items.insert(at, item.clone());
        }
        self.show(item, window, cx);
    }

    pub fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self
            .groups
            .get(&self.focused)
            .filter(|g| !g.items.is_empty())
        else {
            return;
        };
        let to = (g.active as isize + by).rem_euclid(g.items.len() as isize) as usize;
        let item = g.items[to].clone();
        self.show(&item, window, cx);
    }

    pub fn select_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.groups.get(&self.focused).and_then(|g| g.items.get(i));
        if let Some(item) = item.cloned() {
            self.show(&item, window, cx);
        }
    }

    pub fn drag_edge(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(edge) = self.dragging.clone() else {
            return;
        };
        if e.pressed_button != Some(MouseButton::Left) {
            self.dragging = None;
            return;
        }
        match edge {
            // Even shares hold on to it a little.
            Edge::Split(path, axis, at) => {
                let p = e.position - self.area.origin;
                let (pos, len, from, share) = match axis {
                    Axis::Horizontal => (p.x, self.area.size.width, at.x, at.w),
                    Axis::Vertical => (p.y, self.area.size.height, at.y, at.h),
                };
                let to = (f32::from(pos) / f32::from(len).max(1.) - from) / share.max(0.01);
                let long = f32::from(len) * share;
                let least = (LEAST / long.max(1.)).min(0.5);
                let to = snapped(to, long).clamp(least, 1. - least);
                set_ratio(&mut self.tree, &path, to);
            }
        }
        cx.notify();
    }

    // ---- drawing -----------------------------------------------------------------------

    /// What a tab shows: its mark, its name, and whether it has unsaved edits.
    pub fn describe(&self, item: &Item, cx: &App) -> (AnyElement, String, bool) {
        let t = self.theme;
        let mark = |name| icon(name, t.dim).into_any_element();
        match item {
            Item::Editor(e) => {
                let doc = &e.read(cx).doc();
                let name = doc.display_name();
                let (image, color) = t.file(&name);
                (icon(image, color).into_any_element(), name, doc.is_dirty())
            }
            Item::Terminal(v) => match self.agents.of(v) {
                Some(a) => (a.mark(t), a.info.name.clone(), false),
                None => (mark("terminal"), v.read(cx).title().to_string(), false),
            },
            Item::Diff(d) => (mark("branch"), d.read(cx).title(), false),
            Item::Log(l) => {
                let of = l.read(cx).repo;
                let mut repos = self.repos().filter(|_| self.repos().count() > 1);
                let name = match repos.find(|(id, _)| *id == of) {
                    Some((_, git)) => format!("History of {}", git.name()),
                    None => "History".into(),
                };
                (mark("history"), name, false)
            }
            Item::Board(_) => (mark("trees"), "Worktrees".into(), false),
            Item::Search(v) => (mark("search"), v.read(cx).name(cx), false),
            Item::Result(_) => (mark("check"), "Result".into(), false),
            Item::Ticket(v) => {
                let ticket = &v.read(cx).at.ticket;
                (
                    mark(crate::panels::tickets::sign(ticket.stage)),
                    crate::panels::tickets::tab(ticket),
                    false,
                )
            }
            Item::Preview(p) => {
                let p = p.read(cx);
                let name = p.path().file_name().unwrap_or_default().to_string_lossy();
                // The text of the same file may be open beside it.
                let mark = if p.kind().is_text() {
                    mark("eye")
                } else {
                    let (image, color) = t.file(&name);
                    icon(image, color).into_any_element()
                };
                (mark, name.into_owned(), false)
            }
        }
    }

    fn draw_tab(
        &self,
        pane: PaneId,
        i: usize,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let on = self.groups.get(&pane).is_some_and(|g| g.active == i);
        let alone = self.groups.get(&pane).is_some_and(|g| g.items.len() == 1);
        let front = self.focused == pane;
        let (mark, title, dirty) = self.describe(item, cx);
        // Where a shell keeps `ctrl+w` for itself, its tab has another key.
        let close_key = match item {
            Item::Terminal(_) if !MAC => "⇧⌘W",
            _ => "⌘W",
        };
        let close_key = if on && front { close_key } else { "" };
        let title = SharedString::from(title);
        let [show, close, middle, dropped, menu] = std::array::from_fn(|_| item.clone());
        div()
            .id(("tab", i))
            .group("tab")
            .flex()
            // In a narrow pane the name gives way, not the button.
            .flex_shrink_1()
            .min_w(px(if alone { 60. } else { 98. }))
            .relative()
            .items_center()
            .gap_1p5()
            .h(px(t.size.head))
            .max_w(px(240.))
            .pl_1p5()
            .pr_1()
            .text_color(if on { t.text } else { t.dim })
            .when(on, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
            .when(!on, |d| d.hover(|d| d.text_color(t.text)))
            // The line is under the tab the keyboard is in.
            .when(on && front, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_1()
                        .right_1()
                        .bottom_0()
                        .h(px(2.))
                        .bg(t.accent),
                )
            })
            .drag_over::<Dragged>(move |d, what, _, _| match what.what {
                What::Tab(_) => d.bg(t.accent.opacity(0.3)),
                What::Pane(_) => d,
            })
            .child(mark)
            .child(div().min_w_0().truncate().child(title.clone()))
            .child(
                div()
                    .id("close")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(20.))
                    .rounded(px(5.))
                    .hover(|d| d.bg(t.active))
                    .relative()
                    // Unsaved: a dot, which the pointer turns into the button.
                    .when(dirty, |d| {
                        d.child(
                            div()
                                .absolute()
                                .size(px(6.))
                                .rounded_full()
                                .bg(t.ember)
                                .group_hover("tab", |d| d.invisible()),
                        )
                    })
                    .child(
                        icon("close", if on { t.dim } else { t.faint })
                            .when(dirty, |d| d.invisible().group_hover("tab", |d| d.visible())),
                    )
                    .tooltip(tip("Close", close_key, t))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_items(vec![close.clone()], window, cx);
                    })),
            )
            .on_drag(
                Dragged {
                    what: What::Tab(item.clone()),
                    title,
                    theme: t,
                },
                |d, _, _, cx| cx.new(|_| d.again()),
            )
            .on_drop(
                cx.listener(move |this, d: &Dragged, window, cx| match &d.what {
                    What::Tab(item) => {
                        this.landing = None;
                        this.reorder(item, &dropped, window, cx);
                    }
                    what => this.dropped(what, window, cx),
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.show(&show, window, cx)))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    this.close_items(vec![middle.clone()], window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    let choices = this.tab_menu(&menu, pane, cx);
                    this.open_menu(e.position, choices, cx);
                }),
            )
    }

    fn tab_menu(&self, item: &Item, pane: PaneId, cx: &App) -> Vec<Choice> {
        let (one, all) = (item.clone(), item.clone());
        let mut menu = vec![
            Choice::new("close", "Close", move |w, window, cx| {
                w.close_items(vec![one.clone()], window, cx);
            }),
            Choice::new("close", "Close others", move |w, window, cx| {
                let items = w.groups.get(&pane).map(|g| g.items.clone());
                let others = items.into_iter().flatten().filter(|i| *i != all);
                w.close_items(others.collect(), window, cx);
            }),
        ];
        if let Item::Terminal(v) = item
            && let Some(a) = self.agents.of(v)
        {
            let id = a.id;
            menu.push(Choice::new("edit", "Rename…", move |w, window, cx| {
                w.rename_agent(id, window, cx);
            }));
            menu.extend(a.stays().then(|| Self::leaving(id)));
            menu.extend(self.has_shelf().then(|| Self::putting_down(id)));
        }
        if let Item::Editor(e) = item
            && let Some(path) = e.read(cx).path().cloned()
        {
            menu.extend(self.path_menu(&path));
        }
        if let Item::Preview(p) = item {
            menu.extend(self.path_menu(p.read(cx).path()));
        }
        menu
    }

    fn draw_group(
        &self,
        pane: PaneId,
        (width, high): (f32, f32),
        corner: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let t = self.theme;
        let Some(group) = self.groups.get(&pane) else {
            return div().id("gone");
        };
        let title = group.current().map(|i| self.describe(i, cx).1.len());
        group.follow(title.unwrap_or(0), width);
        // A lone pane with nothing in it stays.
        let closes = !group.items.is_empty() || self.main_panes() > 1;
        let close = tool_button("close-pane", "close", t)
            .debug_selector(|| format!("close-pane-{}", pane.0))
            .tooltip(tip(
                match (pane == DOCK, group.items.len()) {
                    (true, _) => "Close these terminals".to_string(),
                    (_, 0 | 1) => "Close this pane".to_string(),
                    (_, n) => format!("Close this pane and its {n} tabs"),
                },
                "",
                t,
            ))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_focused(pane);
                this.close_pane(window, cx);
            }));
        // Text that shows something.
        let shows = match group.current() {
            Some(Item::Editor(e)) => e.read(cx).path().is_some_and(|p| Preview::of(p).is_some()),
            _ => false,
        };
        let ended = match group.current() {
            Some(Item::Terminal(v)) => self.agents.of(v).filter(|_| v.read(cx).ended()),
            _ => None,
        };
        let asking = match group.current() {
            Some(Item::Terminal(v)) => self.agents.of(v),
            _ => None,
        };
        // In a narrow pane its name and × come first. The rest has keys and menus.
        let room = |buttons: f32| width > t.size.button * buttons;
        let hides = match pane {
            DOCK => Some(self.hide_dock_button(cx).into_any_element()),
            _ => asking
                .filter(|_| self.has_shelf() && room(8.))
                .map(|a| self.down_button(a, cx).into_any_element()),
        };
        let several = self.tree.leaves().iter().filter(|id| **id != SIDE).count() > 1;
        let low = high < t.size.head * 6.;
        div()
            .id(("pane", pane.0 as usize))
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .overflow_hidden()
                    .bg(t.plate)
                    .when(corner, |d| d.rounded_tl(px(CORNER)))
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                        if this.focused != pane {
                            this.set_focused(pane);
                            this.seen(cx);
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(t.size.head))
                            .px_2()
                            .gap_2()
                            .border_b_1()
                            .border_color(t.line)
                            .children(self.draw_handle(pane, cx))
                            .child(
                                div()
                                    .id("strip")
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .min_w_0()
                                    .overflow_x_scroll()
                                    .track_scroll(&group.tabs)
                                    .children(
                                        group
                                            .items
                                            .iter()
                                            .enumerate()
                                            .map(|(i, item)| self.draw_tab(pane, i, item, cx)),
                                    ),
                            )
                            .when(room(10.), |d| {
                                d.child(
                                    tool_button("new", "plus", t)
                                        .tooltip(tip("New tab here", "", t))
                                        .on_click(cx.listener(
                                            move |this, e: &gpui::ClickEvent, window, cx| {
                                                this.focus_pane(pane, window, cx);
                                                let choices = this.new_menu(cx);
                                                this.open_menu(e.position(), choices, cx);
                                            },
                                        )),
                                )
                            })
                            .child(div().flex_1())
                            .when(shows, |d| {
                                d.child(
                                    tool_button("preview", "eye", t)
                                        .debug_selector(|| "preview".into())
                                        .tooltip(tip("Preview", "⇧⌘V", t))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.focused = pane;
                                            this.toggle_preview(window, cx);
                                        })),
                                )
                                .child(divider(t))
                            })
                            // What is about the pane itself, on every one in this order.
                            .when(room(13.), |d| {
                                d.child(
                                    tool_button("split", "split", t)
                                        .debug_selector(|| format!("split-{}", pane.0))
                                        // It would cover the menu.
                                        .when(self.menu.is_none(), |d| {
                                            d.tooltip(tip("Split this pane", "", t))
                                        })
                                        .on_click(cx.listener(
                                            move |this, e: &gpui::ClickEvent, window, cx| {
                                                this.focus_pane(pane, window, cx);
                                                this.open_menu(e.position(), this.split_menu(), cx);
                                            },
                                        )),
                                )
                            })
                            .children(hides)
                            .when(self.zoomed || several && room(11.), |d| {
                                d.child(self.zoom_button(pane, cx))
                            })
                            .when(closes, |d| d.child(close)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .child(match group.current() {
                                Some(item) => item.view(),
                                None => self.draw_welcome(width, window, cx),
                            })
                            .children(ended.map(|a| self.draw_ended(a, cx))),
                    )
                    .children(asking.and_then(|a| self.draw_question(a, width, cx)))
                    .children(asking.and_then(|a| self.draw_talk(a, width, low, cx))),
            )
    }

    /// The terminals below, away and back with one key.
    fn hide_dock_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        tool_button("hide", "minus", t)
            .debug_selector(|| "hide-dock".into())
            .tooltip(tip("Hide. Its shells keep running", TERMINAL_KEY, t))
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_dock(&ToggleTerminal, window, cx);
            }))
    }

    /// This pane alone, or all of them again.
    fn zoom_button(&self, pane: PaneId, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let about = match self.zoomed {
            true => "Show every pane",
            false => "Show only this pane",
        };
        tool_button("zoom", "zoom", t)
            .debug_selector(|| format!("zoom-{}", pane.0))
            .when(self.zoomed, |d| d.bg(t.active))
            .tooltip(tip(about, "⇧⌘↩", t))
            .on_click(cx.listener(move |this, _, window, cx| {
                let zoomed = !this.zoomed;
                this.focus_pane(pane, window, cx);
                this.zoomed = zoomed;
                cx.notify();
            }))
    }

    pub fn draw_panes(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let this = cx.entity();
        let mut out = (Vec::new(), Vec::new());
        shares(&self.shown_tree(), Share::ALL, &mut vec![], &mut out);
        let (panes, mut cuts) = out;
        // Their paths are of the tree without the others.
        if self.zoomed {
            cuts.clear();
        }
        let all = self.area.size.map(f32::from);
        let split = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, _, cx| this.update(cx, |w, _| w.area = bounds),
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(panes.into_iter().map(|(id, s)| {
                let corner = s.x == 0. && s.y == 0.;
                div()
                    .absolute()
                    .left(relative(s.x))
                    .top(relative(s.y))
                    .w(relative(s.w))
                    .h(relative(s.h))
                    .child(match id {
                        SIDE => self.draw_side(corner, window, cx).into_any_element(),
                        _ => self
                            .draw_group(id, (all.width * s.w, all.height * s.h), corner, window, cx)
                            .into_any_element(),
                    })
            }))
            .children(cuts.into_iter().map(|(path, axis, s, ratio)| {
                let edge = Edge::Split(path, axis, s);
                let held = self.dragging.as_ref() == Some(&edge);
                let grip = self.grip(edge, cx).child(line_of(axis, t, held));
                match axis {
                    Axis::Horizontal => grip
                        .left(relative(s.x + s.w * ratio))
                        .top(relative(s.y))
                        .h(relative(s.h))
                        .ml(px(-3.))
                        .w(px(6.))
                        .cursor(CursorStyle::ResizeLeftRight),
                    Axis::Vertical => grip
                        .top(relative(s.y + s.h * ratio))
                        .left(relative(s.x))
                        .w(relative(s.w))
                        .mt(px(-3.))
                        .h(px(6.))
                        .cursor(CursorStyle::ResizeUpDown),
                }
            }))
            .children(self.draw_landing(cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_drag_move(
                cx.listener(|this, e: &gpui::DragMoveEvent<Dragged>, _, cx| {
                    this.dragged_over(e, cx);
                }),
            )
            .on_drop(cx.listener(|this, d: &Dragged, window, cx| {
                this.dropped(&d.what, window, cx);
            }))
            .child(split)
    }

    /// The line between two areas, wider to grab than it looks.
    pub fn grip(&self, edge: Edge, cx: &mut Context<Self>) -> gpui::Div {
        let dragged = cx.has_active_drag();
        let grip = div().group("grip").absolute();
        // What is let go here is for the panes below.
        let grip = grip.when(!dragged, |d| d.occlude());
        grip.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                if e.click_count == 2 {
                    this.even_edge(&edge, cx);
                } else {
                    this.dragging = Some(edge.clone());
                }
                cx.stop_propagation();
                cx.notify();
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn shares_follow_the_splits() {
        let mut tree = Node::leaf(PaneId(1));
        tree.split(PaneId(1), Axis::Horizontal, PaneId(2));
        tree.split(PaneId(2), Axis::Vertical, PaneId(3));
        set_ratio(&mut tree, &[], 0.25);
        set_ratio(&mut tree, &[true], 0.95);
        let mut out = (vec![], vec![]);
        shares(&tree, Share::ALL, &mut vec![], &mut out);
        let of = |id| out.0.iter().find(|(p, _)| *p == PaneId(id)).unwrap().1;
        assert_eq!(of(1).w, 0.25);
        assert_eq!((of(2).x, of(2).w), (0.25, 0.75));
        // A pane never shrinks to nothing.
        assert_eq!((of(2).h, of(3).y), (MAX_RATIO, MAX_RATIO));
        assert_eq!(out.1.len(), 2);
    }
}
