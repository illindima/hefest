//! Panes: the split area in the middle and the dock below, each pane with its own tabs. Tabs
//! are dragged between panes, or to a pane's edge to split it.

use std::cell::Cell;

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, FocusHandle, Focusable, MouseButton,
    MouseMoveEvent, Pixels, ScrollHandle, SharedString, Stateful, Window, canvas, div, prelude::*,
    px, relative,
};
use hefest_core::model::layout::{MAX_RATIO, MIN_RATIO, neighbor};
use hefest_core::model::preview::Preview;
use hefest_core::{Axis, Dir, Node, PaneId, Rect};

use crate::actions::*;
use crate::board::BoardView;
use crate::diff_view::DiffView;
use crate::editor_view::EditorView;
use crate::log_view::LogView;
use crate::picker::Choice;
use crate::platform::{MAC, TERMINAL_KEY};
use crate::preview::PreviewView;
use crate::terminal_view::TerminalView;
use crate::theme::Theme;
use crate::tickets::TicketView;
use crate::ui::{icon, icon_button, popup, tip};
use crate::workspace::Workspace;

/// A rounded plate on the window.
pub fn island(t: Theme) -> gpui::Div {
    div()
        .overflow_hidden()
        .rounded(px(10.))
        .bg(t.plate)
        .border_1()
        .border_color(t.line)
}

/// The pane below the others. It is not part of the split area.
pub const DOCK: PaneId = PaneId(0);
pub const GAP: f32 = 5.;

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
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Share {
    const ALL: Share = Share {
        x: 0.,
        y: 0.,
        w: 1.,
        h: 1.,
    };
}

#[derive(Clone, PartialEq)]
pub enum Edge {
    Sidebar,
    Dock,
    /// The split found by going first (`false`) or second (`true`) at each step.
    Split(Vec<bool>, Axis, Share),
}

struct Dragged {
    item: Item,
    title: SharedString,
    theme: Theme,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        popup(self.theme)
            .px_3()
            .py_1()
            .font_family(".SystemUIFont")
            .text_color(self.theme.text)
            .child(self.title.clone())
    }
}

type Cut = (Vec<bool>, Axis, Share, f32);

fn shares(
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
        self.groups.iter().any(|(id, g)| {
            let hidden =
                (*id == DOCK && !self.dock) || (self.zoomed && *id != self.focused && *id != DOCK);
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
        if let Some(id) = leaves.into_iter().find(|id| !self.only_agents(*id)) {
            return id;
        }
        let id = self.new_pane();
        self.tree.wrap(id, Axis::Horizontal, 0.55, true);
        id
    }

    /// Where an agent opens: with the other agents, else beside your files.
    pub fn agent_pane(&mut self) -> PaneId {
        let leaves = self.tree.leaves();
        if let Some(id) = leaves.iter().copied().find(|id| self.only_agents(*id)) {
            return id;
        }
        let empty = |id: &PaneId| self.groups.get(id).is_some_and(|g| g.items.is_empty());
        if let Some(id) = leaves.into_iter().find(empty) {
            return id;
        }
        let id = self.new_pane();
        self.tree.wrap(id, Axis::Horizontal, 0.55, false);
        id
    }

    // ---- changing ----------------------------------------------------------------------

    pub fn add(&mut self, item: Item, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(g) = self.groups.get_mut(&pane) {
            let at = (g.active + 1).min(g.items.len());
            g.items.insert(at, item.clone());
        }
        self.show(&item, window, cx);
    }

    /// Brings a tab to the front and focuses it.
    pub fn show(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.pane_of(item) else {
            return;
        };
        if let Some(g) = self.groups.get_mut(&pane) {
            g.active = g.items.iter().position(|i| i == item).unwrap_or(0);
        }
        if pane == DOCK {
            self.dock = true;
        }
        self.focus_pane(pane, window, cx);
    }

    pub fn focus_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_focused(pane);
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
    pub fn take(&mut self, item: &Item) {
        let Some(pane) = self.pane_of(item) else {
            return;
        };
        let Some(g) = self.groups.get_mut(&pane) else {
            return;
        };
        let Some(i) = g.items.iter().position(|x| x == item) else {
            return;
        };
        g.items.remove(i);
        if g.active > i || g.active >= g.items.len() {
            g.active = g.active.saturating_sub(1);
        }
        if g.items.is_empty() {
            self.drop_pane(pane);
        }
    }

    fn drop_pane(&mut self, pane: PaneId) {
        if pane == DOCK {
            self.dock = false;
            if self.focused == DOCK {
                self.focused = self.last_main;
            }
        } else if let Some(next) = self.tree.remove(pane) {
            self.groups.remove(&pane);
            self.zoomed = false;
            if self.focused == pane {
                self.focused = next;
            }
            if self.last_main == pane {
                self.last_main = next;
            }
        }
        if !self.groups.contains_key(&self.focused) {
            self.focused = self.tree.first_leaf();
        }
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
        let from = if self.focused == DOCK {
            self.last_main
        } else {
            self.focused
        };
        let id = self.new_pane();
        self.tree.split(from, axis, id);
        self.zoomed = false;
        let group = self.groups.get(&from);
        let several = group.is_some_and(|g| g.items.len() > 1);
        match group.and_then(|g| g.current().cloned()) {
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
        let to = if self.focused == DOCK {
            (dir == Dir::Up).then_some(self.last_main)
        } else {
            let next = neighbor(&self.tree.rects(all), self.focused, dir);
            next.or((dir == Dir::Down && self.dock).then_some(DOCK))
        };
        if let Some(to) = to {
            self.zoomed = false;
            self.focus_pane(to, window, cx);
        }
    }

    pub fn move_dir(&mut self, dir: Dir, cx: &mut Context<Self>) {
        self.tree.move_pane(self.focused, dir);
        cx.notify();
    }

    fn drop_on(
        &mut self,
        item: &Item,
        pane: PaneId,
        side: Option<Dir>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let alone = self.pane_of(item) == Some(pane)
            && self.groups.get(&pane).is_some_and(|g| g.items.len() == 1);
        if alone && side.is_some() || (side.is_none() && self.pane_of(item) == Some(pane)) {
            return;
        }
        let to = match side {
            None => pane,
            Some(side) => {
                let axis = match side {
                    Dir::Left | Dir::Right => Axis::Horizontal,
                    Dir::Up | Dir::Down => Axis::Vertical,
                };
                let id = self.new_pane();
                self.tree.split(pane, axis, id);
                if matches!(side, Dir::Left | Dir::Up) {
                    self.tree.swap_sibling(id);
                }
                id
            }
        };
        self.take(item);
        self.add(item.clone(), to, window, cx);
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

    pub fn drag_edge(&mut self, e: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let Some(edge) = self.dragging.clone() else {
            return;
        };
        if e.pressed_button != Some(MouseButton::Left) {
            self.dragging = None;
            return;
        }
        let all = window.viewport_size();
        match edge {
            Edge::Sidebar => {
                let max = (f32::from(all.width) - 360.).max(200.);
                let to = f32::from(e.position.x) - self.theme.size.bar;
                self.sidebar_width = to.clamp(200., max);
            }
            Edge::Dock => {
                let max = (f32::from(all.height) - 180.).max(100.);
                let up = f32::from(all.height - e.position.y) - self.theme.size.row;
                self.dock_height = up.clamp(100., max);
            }
            Edge::Split(path, axis, at) => {
                let p = e.position - self.area.origin;
                let (pos, len, from, share) = match axis {
                    Axis::Horizontal => (p.x, self.area.size.width, at.x, at.w),
                    Axis::Vertical => (p.y, self.area.size.height, at.y, at.h),
                };
                let to = (f32::from(pos) / f32::from(len).max(1.) - from) / share.max(0.01);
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
                Some(a) => {
                    let id = SharedString::from(format!("tab-{}", a.id));
                    (a.mark(id, t), a.info.name.clone(), false)
                }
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
            Item::Ticket(v) => {
                let ticket = &v.read(cx).at.ticket;
                (
                    mark(crate::tickets::sign(ticket.stage)),
                    crate::tickets::tab(ticket),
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
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(t.size.control))
            .max_w(px(240.))
            .pl_2()
            .pr_1()
            .rounded_md()
            .border_1()
            .border_color(gpui::transparent_black())
            .text_color(if on { t.text } else { t.dim })
            // Blue is the tab the keyboard is in.
            .when(on && front, |d| {
                d.bg(t.accent.opacity(0.32))
                    .border_color(t.accent.opacity(0.8))
            })
            .when(on && !front, |d| d.bg(t.active))
            .when(!on, |d| d.hover(|d| d.bg(t.hover)))
            .drag_over::<Dragged>(move |d, _, _, _| d.bg(t.steel.opacity(0.3)))
            .child(mark)
            .child(div().min_w_0().truncate().child(title.clone()))
            .child(
                div()
                    .id("close")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(16.))
                    .rounded(px(4.))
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
                        icon("close-small", if on { t.dim } else { t.faint })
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
                    item: item.clone(),
                    title,
                    theme: t,
                },
                |d, _, _, cx| {
                    let (item, title, theme) = (d.item.clone(), d.title.clone(), d.theme);
                    cx.new(|_| Dragged { item, title, theme })
                },
            )
            .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
                this.reorder(&d.item, &dropped, window, cx);
            }))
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
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let t = self.theme;
        let Some(group) = self.groups.get(&pane) else {
            return div().id("gone");
        };
        let title = group.current().map(|i| self.describe(i, cx).1.len());
        group.follow(title.unwrap_or(0), width);
        let drop_zone = |side: Option<Dir>, cx: &mut Context<Self>| {
            let zone = div()
                .absolute()
                .drag_over::<Dragged>(move |d, _, _, _| d.bg(t.steel.opacity(0.3)))
                .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
                    this.drop_on(&d.item.clone(), pane, side, window, cx);
                }));
            let (near, far) = (relative(0.25), relative(0.75));
            match side {
                None => zone.left(near).right(near).top(near).bottom(near),
                Some(Dir::Left) => zone.left_0().top_0().bottom_0().right(far),
                Some(Dir::Right) => zone.right_0().top_0().bottom_0().left(far),
                Some(Dir::Up) => zone.left(near).right(near).top_0().bottom(far),
                Some(Dir::Down) => zone.left(near).right(near).bottom_0().top(far),
            }
        };
        // A lone pane with nothing in it stays.
        let closes = !group.items.is_empty() || self.tree.leaves().len() > 1;
        let close = icon_button("close-pane", "close", t)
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
        let asking = asking.filter(|a| a.info.request.as_ref().is_some_and(|r| r.hidden));
        div()
            .id(("pane", pane.0 as usize))
            .flex()
            .flex_col()
            .size_full()
            .p(px(GAP))
            .child(
                island(t)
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
                            .child(
                                icon_button("new", "plus", t)
                                    .tooltip(tip("New tab here", "", t))
                                    .on_click(cx.listener(
                                        move |this, e: &gpui::ClickEvent, window, cx| {
                                            this.focus_pane(pane, window, cx);
                                            let choices = this.new_menu(cx);
                                            this.open_menu(e.position(), choices, cx);
                                        },
                                    )),
                            )
                            .child(div().flex_1())
                            .when(pane != DOCK, |d| {
                                d.when(self.zoomed, |d| {
                                    d.child(
                                        icon_button("zoom", "zoom", t)
                                            .bg(t.active)
                                            .tooltip(tip("Show every pane", "⇧⌘↩", t))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.zoomed = false;
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(shows, |d| {
                                    d.child(
                                        icon_button("preview", "eye", t)
                                            .debug_selector(|| "preview".into())
                                            .tooltip(tip("Preview", "⇧⌘V", t))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.focused = pane;
                                                this.toggle_preview(window, cx);
                                            })),
                                    )
                                })
                                .child(
                                    icon_button("split", "split", t)
                                        .tooltip(tip("Split", "⌘\\", t))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.focused = pane;
                                            this.split(Axis::Horizontal, window, cx);
                                        })),
                                )
                            })
                            .when(pane == DOCK, |d| {
                                d.child(
                                    icon_button("hide", "down", t)
                                        .tooltip(tip(
                                            "Hide. Its shells keep running",
                                            TERMINAL_KEY,
                                            t,
                                        ))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_dock(&ToggleTerminal, window, cx);
                                        })),
                                )
                            })
                            .when(closes, |d| d.child(close)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            // Clear of the island's round corners.
                            .mb(px(4.))
                            .child(match group.current() {
                                Some(item) => item.view(),
                                None => self.draw_welcome(width, window, cx),
                            })
                            .children(ended.map(|a| self.draw_ended(a, cx)))
                            .children(asking.map(|a| self.draw_hidden_request(a, cx)))
                            .when(cx.has_active_drag(), |d| {
                                let sides: &[Option<Dir>] = if pane == DOCK {
                                    &[None]
                                } else {
                                    &[
                                        None,
                                        Some(Dir::Left),
                                        Some(Dir::Right),
                                        Some(Dir::Up),
                                        Some(Dir::Down),
                                    ]
                                };
                                d.children(sides.iter().map(|s| drop_zone(*s, cx)))
                            }),
                    ),
            )
    }

    pub fn draw_panes(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let this = cx.entity();
        let mut out = (Vec::new(), Vec::new());
        let whole = [self.tree.clone(), Node::leaf(self.focused)];
        let zoomed = self.zoomed && self.focused != DOCK;
        shares(
            &whole[usize::from(zoomed)],
            Share::ALL,
            &mut vec![],
            &mut out,
        );
        let (panes, cuts) = out;
        let all = f32::from(self.area.size.width);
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
                div()
                    .absolute()
                    .left(relative(s.x))
                    .top(relative(s.y))
                    .w(relative(s.w))
                    .h(relative(s.h))
                    .child(self.draw_group(id, all * s.w, window, cx))
            }))
            .children(cuts.into_iter().map(|(path, axis, s, ratio)| {
                let edge = Edge::Split(path, axis, s);
                let grip = self.grip(edge, cx);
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
            }));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(split)
            .when(self.dock, |d| {
                d.child(
                    div()
                        .relative()
                        .flex_none()
                        .h(px(self.dock_height))
                        .text_color(t.text)
                        .child(self.draw_group(DOCK, all, window, cx))
                        .child(
                            self.grip(Edge::Dock, cx)
                                .left_0()
                                .right_0()
                                .top(px(-3.))
                                .h(px(6.))
                                .cursor(CursorStyle::ResizeUpDown),
                        ),
                )
            })
    }

    /// The line between two areas, wider to grab than it looks.
    pub fn grip(&self, edge: Edge, cx: &mut Context<Self>) -> gpui::Div {
        div().absolute().occlude().on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.dragging = Some(edge.clone());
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
