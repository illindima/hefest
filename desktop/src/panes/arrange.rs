//! Arranging panes by hand: tabs and whole panes are dragged to where they should be, which
//! shows before they are let go; a menu puts all panes in order at once, or starts several
//! agents side by side.

use gpui::{
    AnyElement, Bounds, Context, CursorStyle, DragMoveEvent, Pixels, Point, SharedString, Window,
    anchored, deferred, div, point, prelude::*, px, relative, size,
};
use hefest_core::model::layout::Arrange;
use hefest_core::{Axis, Dir, Node, PaneId};

use crate::base::theme::Theme;
use crate::base::ui::{icon, plate, popup, tip};
use crate::panes::{DOCK, Edge, Group, Item, SHELF, SIDE, SIDE_WIDTH, Share, shares};
use crate::workspace::Workspace;
use crate::workspace::picker::Choice;

/// How near the edge of the whole area something is dropped to take that whole side.
const RIM: f32 = 14.;
/// The part of a pane along each edge that splits it.
const PART: f32 = 0.28;
/// Dragged edges stay at an even share when they come this near.
const SNAP: f32 = 7.;
const EVEN: [f32; 5] = [0.25, 1. / 3., 0.5, 2. / 3., 0.75];

#[derive(Clone, PartialEq)]
pub enum What {
    Tab(Item),
    Pane(PaneId),
}

/// What is under the pointer while it is dragged.
pub struct Dragged {
    pub what: What,
    pub title: SharedString,
    pub theme: Theme,
}

impl Dragged {
    pub fn again(&self) -> Self {
        Self {
            what: self.what.clone(),
            title: self.title.clone(),
            theme: self.theme,
        }
    }
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Beside the pointer: what is under it is where it goes.
        div().pl(px(14.)).pt(px(14.)).child(
            plate(self.theme)
                .px_3()
                .py_1()
                .font_family(".SystemUIFont")
                .text_size(px(self.theme.size.text))
                .text_color(self.theme.text)
                .child(self.title.clone()),
        )
    }
}

/// Where what is dragged would go.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Landing {
    /// A tab among the others there; a pane changes places with it.
    In(PaneId),
    Beside(PaneId, Dir),
    /// A side of the whole area.
    Side(Dir),
}

/// The menu that arranges panes, and where it is.
pub struct ArrangeMenu {
    at: Point<Pixels>,
}

/// The side of `b` that `p` is nearest to, if it is within `part` of it.
fn near(p: Point<Pixels>, b: Bounds<Pixels>, part: f32) -> Option<Dir> {
    let x = f32::from(p.x - b.left()) / f32::from(b.size.width).max(1.);
    let y = f32::from(p.y - b.top()) / f32::from(b.size.height).max(1.);
    let all = [
        (x, Dir::Left),
        (1. - x, Dir::Right),
        (y, Dir::Up),
        (1. - y, Dir::Down),
    ];
    let (d, dir) = all.into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
    (d < part).then_some(dir)
}

/// The half of a share on one side.
fn half(s: Share, side: Dir, part: f32) -> Share {
    let mut out = s;
    match side.axis() {
        Axis::Horizontal => out.w = s.w * part,
        Axis::Vertical => out.h = s.h * part,
    }
    match side {
        Dir::Right => out.x = s.x + s.w - out.w,
        Dir::Down => out.y = s.y + s.h - out.h,
        _ => {}
    }
    out
}

/// A share near an even one becomes that.
pub fn snapped(to: f32, length: f32) -> f32 {
    let close = |even: &f32| (to - even).abs() * length < SNAP;
    EVEN.into_iter().find(close).unwrap_or(to)
}

impl Workspace {
    /// The panes that are drawn, and their shares of the area.
    fn drawn(&self) -> Vec<(PaneId, Share)> {
        let mut out = (Vec::new(), Vec::new());
        shares(&self.shown_tree(), Share::ALL, &mut vec![], &mut out);
        out.0
    }

    fn bounds_of(&self, s: Share) -> Bounds<Pixels> {
        let all = self.area;
        Bounds::new(
            all.origin + point(all.size.width * s.x, all.size.height * s.y),
            size(all.size.width * s.w, all.size.height * s.h),
        )
    }

    /// How wide and high a pane is.
    pub fn size_of(&self, id: PaneId) -> (f32, f32) {
        let mut out = (Vec::new(), Vec::new());
        shares(&self.tree, Share::ALL, &mut vec![], &mut out);
        let share = out.0.into_iter().find(|(pane, _)| *pane == id);
        let size = share.map(|(_, s)| self.bounds_of(s).size);
        size.map_or((0., 0.), |s| (s.width.into(), s.height.into()))
    }

    /// The share of all panes together: what the side panel leaves.
    fn for_panes(&self) -> Share {
        let mut all = Share::ALL;
        if let Some((_, side)) = self.drawn().into_iter().find(|(id, _)| *id == SIDE) {
            all.x = side.w;
            all.w -= side.w;
        }
        all
    }

    /// The pane drawn there.
    pub fn pane_at(&self, p: Point<Pixels>) -> Option<PaneId> {
        let mut all = self.drawn().into_iter();
        all.find(|(_, s)| self.bounds_of(*s).contains(&p))
            .map(|(id, _)| id)
    }

    /// Where it would go if it was let go here. `None`: nowhere else than it is.
    pub fn landing(&self, what: &What, p: Point<Pixels>) -> Option<Landing> {
        let (from, alone) = match what {
            What::Pane(id) => (Some(*id), true),
            What::Tab(item) => {
                let from = self.pane_of(item);
                let one = |g: &Group| g.items.len() == 1;
                let alone = from.and_then(|id| self.groups.get(&id)).is_some_and(one);
                (from, alone)
            }
        };
        // The panel stays where it is, and nothing goes there.
        let area = self.bounds_of(self.for_panes());
        if !area.contains(&p) {
            return None;
        }
        let inner = Bounds::from_corners(
            area.origin + point(px(RIM), px(RIM)),
            area.bottom_right() - point(px(RIM), px(RIM)),
        );
        if !inner.contains(&p) && self.panes_shown() > 1 && !self.zoomed {
            return near(p, area, 1.).map(Landing::Side);
        }
        let id = self.pane_at(p)?;
        let own = from == Some(id);
        let share = self.drawn().into_iter().find(|(i, _)| *i == id)?.1;
        let mut body = self.bounds_of(share);
        // Among the tabs, it is one of them.
        let head = px(self.theme.size.head);
        body.origin.y += head;
        body.size.height -= head;
        let side = near(p, body, PART).filter(|_| body.contains(&p) && !self.zoomed);
        match side {
            Some(side) if !(own && alone) => Some(Landing::Beside(id, side)),
            None if !own => Some(Landing::In(id)),
            _ => None,
        }
    }

    pub fn dragged_over(&mut self, e: &DragMoveEvent<Dragged>, cx: &mut Context<Self>) {
        let what = e.drag(cx).what.clone();
        let pane = matches!(what, What::Pane(_));
        let to = self.landing(&what, e.event.position).map(|to| (to, pane));
        if self.landing != to {
            self.landing = to;
            cx.notify();
        }
    }

    pub fn dropped(&mut self, what: &What, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((to, _)) = self.landing.take() {
            self.put(what, to, window, cx);
        }
        cx.notify();
    }

    fn put(&mut self, what: &What, to: Landing, window: &mut Window, cx: &mut Context<Self>) {
        self.keeping_side(|w| w.put_there(what, to, window, cx));
    }

    fn put_there(&mut self, what: &What, to: Landing, window: &mut Window, cx: &mut Context<Self>) {
        self.zoomed = false;
        // The only tab of a pane takes it along.
        let whole = match what {
            What::Tab(item) if !matches!(to, Landing::In(_)) => {
                let from = self.pane_of(item);
                from.filter(|id| {
                    *id != SHELF && self.groups.get(id).is_some_and(|g| g.items.len() == 1)
                })
            }
            _ => None,
        };
        let whole = whole.map(What::Pane);
        let what = whole.as_ref().unwrap_or(what);
        match (what, to) {
            (What::Pane(id), Landing::In(other)) => self.tree.swap_leaves(*id, other),
            (What::Pane(id), Landing::Beside(other, side)) => {
                self.tree.put_beside(*id, other, side);
            }
            (What::Pane(id), Landing::Side(side)) => {
                self.tree.put_at_side(*id, side);
            }
            (What::Tab(item), to) => {
                let pane = match to {
                    Landing::In(id) => id,
                    Landing::Beside(id, side) => {
                        let new = self.new_pane();
                        self.tree.split(id, side.axis(), new);
                        if side.is_first() {
                            self.tree.swap_sibling(new);
                        }
                        new
                    }
                    Landing::Side(side) => {
                        let new = self.new_pane();
                        self.tree.split(self.tree.first_leaf(), side.axis(), new);
                        self.tree.put_at_side(new, side);
                        new
                    }
                };
                // It may have ended by itself while it was dragged.
                if self.take(item) {
                    self.add(item.clone(), pane, window, cx);
                }
                return;
            }
        }
        if let What::Pane(id) = what {
            self.focus_pane(*id, window, cx);
        }
    }

    /// A light over the place where it would go, and what happens there.
    pub fn draw_landing(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let (to, pane) = self.landing.filter(|_| cx.has_active_drag())?;
        let all = self.drawn();
        let of = |id| all.iter().find(|(i, _)| *i == id).map(|(_, s)| *s);
        let side = |d: Dir| match d {
            Dir::Left => "left",
            Dir::Right => "right",
            Dir::Up => "top",
            Dir::Down => "bottom",
        };
        let (share, text) = match to {
            Landing::In(id) if pane => (of(id)?, "Swap these two".to_string()),
            Landing::In(id) => (of(id)?, "Here, with its tabs".to_string()),
            Landing::Beside(id, d) => (half(of(id)?, d, 0.5), format!("On the {}", side(d))),
            Landing::Side(d) => (
                half(self.for_panes(), d, 0.3),
                format!("The whole {} side", side(d)),
            ),
        };
        Some(
            div()
                .absolute()
                .left(relative(share.x))
                .top(relative(share.y))
                .w(relative(share.w))
                .h(relative(share.h))
                .p(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size_full()
                        .rounded(px(10.))
                        .bg(t.accent.opacity(0.22))
                        .border_2()
                        .border_color(t.accent)
                        // Not a popup: those keep what is dropped to themselves.
                        .child(
                            div()
                                .px_3()
                                .py_1()
                                .rounded(px(7.))
                                .bg(t.accent)
                                .text_color(t.on_accent)
                                .child(text),
                        ),
                )
                .into_any_element(),
        )
    }

    /// How many panes there are, the shells among them.
    fn panes_shown(&self) -> usize {
        self.tree.leaves().iter().filter(|id| **id != SIDE).count()
    }

    /// What a pane is dragged by. It is there once there is somewhere to go.
    pub fn draw_handle(&self, pane: PaneId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        if self.panes_shown() < 2 {
            return None;
        }
        let title = match self.groups.get(&pane).map(|g| (g.current(), g.items.len())) {
            Some((Some(item), 1)) => self.describe(item, cx).1,
            Some((Some(item), n)) => format!("{} and {} more", self.describe(item, cx).1, n - 1),
            _ => "Empty pane".to_string(),
        };
        let what = What::Pane(pane);
        Some(
            div()
                .id("handle")
                .debug_selector(|| format!("handle-{}", pane.0))
                .group("handle")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(18.))
                .h(px(t.size.button))
                .rounded(px(4.))
                .cursor(CursorStyle::OpenHand)
                .hover(|d| d.bg(t.hover))
                // Quiet until it is needed.
                .child(icon("grip", t.faint.opacity(0.7)))
                .tooltip(tip(
                    "Drag to move this pane. Click twice to fill the window",
                    "",
                    t,
                ))
                .on_drag(
                    Dragged {
                        what,
                        title: title.into(),
                        theme: t,
                    },
                    |d, _, _, cx| cx.new(|_| d.again()),
                )
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                    this.focus_pane(pane, window, cx);
                    if e.click_count() == 2 {
                        this.zoomed = !this.zoomed;
                        cx.notify();
                    }
                }))
                .into_any_element(),
        )
    }

    /// Two clicks on an edge: what is on both sides of it gets its fair share.
    pub fn even_edge(&mut self, edge: &Edge, cx: &mut Context<Self>) {
        match edge {
            Edge::Split(path, axis, at) => {
                let side = self.side_share(SIDE_WIDTH) / at.w.max(0.01);
                let mut node = &mut self.tree;
                for second in path {
                    let Node::Split {
                        first, second: s, ..
                    } = node
                    else {
                        return;
                    };
                    node = if *second { s } else { first };
                }
                let is_side = |n: &Node| matches!(n, Node::Leaf { pane: SIDE });
                match node {
                    // The panel is no share of the rest: it has a width of its own.
                    Node::Split { ratio, first, .. }
                        if *axis == Axis::Horizontal && is_side(first) =>
                    {
                        *ratio = side.min(0.5);
                    }
                    _ => node.even_out(),
                }
            }
        }
        cx.notify();
    }

    // ---- all at once -------------------------------------------------------------------

    /// Puts what is open into `slots` panes. Tabs behind others fill the ones that are left;
    /// with fewer panes than now, the last one takes the rest. The shells are one of the panes if
    /// they are shown: nothing else is put on top of them, and only in a single pane they are tabs.
    pub fn arrange(
        &mut self,
        how: Arrange,
        slots: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let front = self.current().cloned();
        let shells = self.dock_shown();
        // The panel stays where it is.
        let aside = self.set_aside(&[SIDE]);
        let mut panes = self.tree.leaves();
        self.dock_even = shells && slots > 1;
        // What the agents made is not hidden behind one of them, as long as they have a pane, too.
        let result = self.result_pane().filter(|_| self.lays_agents());
        let result = result.filter(|_| slots > 1 + usize::from(shells));
        while panes.len() > slots.max(1) {
            let single = slots <= 1 && panes.contains(&DOCK);
            // An empty one goes before one with something in it.
            let empty = |id: &PaneId| self.groups.get(id).is_none_or(|g| g.items.is_empty());
            let goes = |id: &PaneId| *id != DOCK && Some(*id) != result;
            let at = match single {
                true => panes.iter().position(|id| *id == DOCK),
                false => panes.iter().rposition(|id| goes(id) && empty(id)),
            };
            let at = at.or_else(|| panes.iter().rposition(goes));
            let gone = panes.remove(at.unwrap_or(panes.len() - 1));
            let items = match gone {
                // The place for shells is always there.
                DOCK => self.groups.insert(DOCK, Group::default()),
                _ => self.groups.remove(&gone),
            };
            let items = items.map(|g| g.items);
            let last = panes.iter().rfind(|id| goes(id));
            if let Some(last) = last.and_then(|id| self.groups.get_mut(id)) {
                last.items.extend(items.into_iter().flatten());
            }
        }
        while panes.len() < slots {
            let many = |id: &&PaneId| self.groups.get(id).map_or(0, |g| g.items.len());
            let from = panes.iter().max_by_key(many).copied();
            let behind = from.and_then(|id| {
                let g = self.groups.get_mut(&id)?;
                let last = g.items.len().checked_sub(1).filter(|n| *n > 0)?;
                let at = if g.active == last { last - 1 } else { last };
                let item = g.items.remove(at);
                if g.active > at {
                    g.active -= 1;
                }
                Some(item)
            });
            let new = self.new_pane();
            if let Some(g) = self.groups.get_mut(&new) {
                g.items.extend(behind);
            }
            let after = from.and_then(|id| panes.iter().position(|p| *p == id));
            panes.insert(after.map_or(panes.len(), |i| i + 1), new);
        }
        if let Some(tree) = how.tree(&panes) {
            self.tree = tree;
        }
        self.zoomed = false;
        if !self.groups.contains_key(&self.last_main) {
            self.last_main = self.main_leaf();
        }
        self.put_aside(aside);
        match front {
            Some(item) => self.show(&item, window, cx),
            None => self.focus_pane(self.main_leaf(), window, cx),
        }
    }

    /// Starts `n` of one program, each in a pane of its own: beside what is open, or in all
    /// of the area if that is nothing.
    pub fn start_several(
        &mut self,
        program: &str,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.root.is_none() {
            return self.warn("Open a folder first".into(), cx);
        }
        let new: Vec<PaneId> = (0..n).map(|_| self.new_pane()).collect();
        let Some(grid) = Arrange::Grid.tree(&new) else {
            return;
        };
        let aside = self.set_aside(&[SIDE, DOCK]);
        // Empty panes would only take room.
        let leaves = self.tree.leaves();
        for id in leaves {
            if self.groups.get(&id).is_some_and(|g| g.items.is_empty())
                && self.tree.remove(id).is_some()
            {
                self.groups.remove(&id);
            }
        }
        let first = self.tree.first_leaf();
        let empty = self.groups.get(&first).is_none_or(|g| g.items.is_empty());
        if self.tree.leaves().len() == 1 && empty {
            self.groups.remove(&first);
            self.tree = grid;
        } else {
            let old = std::mem::replace(&mut self.tree, Node::leaf(first));
            self.tree = Node::Split {
                axis: Axis::Horizontal,
                ratio: if n > 2 { 0.35 } else { 0.4 },
                first: Box::new(old),
                second: Box::new(grid),
            };
        }
        self.zoomed = false;
        self.help = false;
        if !self.groups.contains_key(&self.last_main) {
            self.last_main = self.main_leaf();
        }
        self.put_aside(aside);
        self.agents.program = program.into();
        for pane in &new {
            self.start_agent_at(program, *pane, window, cx);
        }
        // One that could not start leaves none behind.
        for pane in new.iter().rev() {
            self.drop_if_empty(*pane, window, cx);
        }
        if let Some(first) = new.first().filter(|id| self.groups.contains_key(id)) {
            self.focus_pane(*first, window, cx);
        }
    }

    /// What the split button of a pane offers.
    pub fn split_menu(&self) -> Vec<Choice> {
        let program = self.agents.program.clone();
        let title = hefest_core::model::agent::program(&program)
            .map_or(program.clone(), |p| p.title.to_string());
        let agent = |axis| {
            let program = program.clone();
            move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                let from = w.focused;
                let new = w.new_pane();
                w.tree.split(from, axis, new);
                w.zoomed = false;
                w.start_agent_at(&program, new, window, cx);
                w.drop_if_empty(new, window, cx);
            }
        };
        let image = crate::base::ui::program_icon(&program);
        vec![
            Choice::new("split", "Split to the right", |w, window, cx| {
                w.split(Axis::Horizontal, window, cx);
            })
            .hint("⌘\\"),
            Choice::new("split-down", "Split below", |w, window, cx| {
                w.split(Axis::Vertical, window, cx);
            })
            .hint("⇧⌘\\"),
            Choice::new(
                image,
                format!("New {title} on the right"),
                agent(Axis::Horizontal),
            ),
            Choice::new(image, format!("New {title} below"), agent(Axis::Vertical)),
        ]
    }

    pub fn arrange_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        self.bar_button("arrange", "layout-big", "Arrange", self.arranging.is_some())
            .debug_selector(|| "arrange".into())
            .when(self.arranging.is_none(), |d| {
                d.tooltip(tip("Arrange panes, start several agents", "⌥⌘P", t))
            })
            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                let at = point(e.position().x, px(this.theme.size.bar - 4.));
                this.arranging = Some(ArrangeMenu { at });
                cx.notify();
            }))
    }

    /// From a shortcut: under its button.
    pub fn toggle_arrange(&mut self, window: &Window, cx: &mut Context<Self>) {
        let at = point(
            window.viewport_size().width - px(320.),
            px(self.theme.size.bar - 4.),
        );
        self.arranging = match self.arranging {
            Some(_) => None,
            None => Some(ArrangeMenu { at }),
        };
        cx.notify();
    }

    pub fn draw_arrange(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let at = self.arranging.as_ref()?.at;
        const WAYS: [(Arrange, usize, &str); 7] = [
            (Arrange::Columns, 1, "One pane"),
            (Arrange::Columns, 2, "Two side by side"),
            (Arrange::Rows, 2, "One above the other"),
            (Arrange::Columns, 3, "Three side by side"),
            (Arrange::Main, 3, "One large, two beside it"),
            (Arrange::Grid, 4, "Four"),
            (Arrange::Grid, 6, "Six"),
        ];
        let title = |text: &'static str| {
            div()
                .px_1()
                .text_size(px(t.size.small))
                .text_color(t.dim)
                .child(text)
        };
        let ways = WAYS.into_iter().enumerate().map(|(i, (how, n, name))| {
            div()
                .id(("way", i))
                .debug_selector(move || format!("way-{i}"))
                .p(px(5.))
                .rounded(px(7.))
                .hover(|d| d.bg(t.active))
                .tooltip(tip(name, "", t))
                .child(picture(how, n, t))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.arranging = None;
                    this.arrange(how, n, window, cx);
                }))
        });
        let ways: Vec<_> = ways.collect();
        let programs = self.programs().into_iter().enumerate();
        let programs = programs.map(|(i, (program, image, name))| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(t.size.row))
                .px_1()
                .child(icon(image, t.dim))
                .child(div().flex_1().child(name))
                .children([1usize, 2, 3, 4, 6].map(|n| {
                    let program = program.clone();
                    div()
                        .id(("several", i * 10 + n))
                        .debug_selector(|| format!("several-{program}-{n}"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(t.size.button))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(t.edge)
                        .hover(|d| d.bg(t.accent).text_color(t.on_accent))
                        .child(n.to_string())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.arranging = None;
                            this.start_several(&program, n, window, cx);
                        }))
                }))
        });
        let programs: Vec<_> = programs.collect();
        let menu = popup(t)
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .w(px(372.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.arranging = None;
                cx.notify();
            }))
            .child(title("Arrange what is open"))
            .child(div().flex().justify_between().children(ways))
            .child(div().h(px(1.)).bg(t.line))
            .child(title("Start agents, each in a pane of its own"))
            .children(programs)
            .child(div().h(px(1.)).bg(t.line))
            .child(title(
                "Drag a tab, or the dots of a pane, to move it. Drag the edges between panes; \
                 click one twice to even them out.",
            ));
        let place = anchored().position(at).snap_to_window_with_margin(px(8.));
        Some(deferred(place.child(menu)).with_priority(2))
    }
}

/// An arrangement, drawn small.
fn picture(how: Arrange, n: usize, t: Theme) -> impl IntoElement {
    let ids: Vec<PaneId> = (1..=n as u64).map(PaneId).collect();
    let mut out = (Vec::new(), Vec::new());
    if let Some(tree) = how.tree(&ids) {
        shares(&tree, Share::ALL, &mut vec![], &mut out);
    }
    // Whole pixels, with one between two panes that is theirs together.
    let (w, h) = (36., 24.);
    div()
        .relative()
        .w(px(w))
        .h(px(h))
        .children(out.0.into_iter().map(move |(_, s)| {
            let (x, y) = ((s.x * w).round(), (s.y * h).round());
            let (x2, y2) = (((s.x + s.w) * w).round(), ((s.y + s.h) * h).round());
            let gap = |end: f32, all: f32| if end < all - 0.5 { 2. } else { 0. };
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(x2 - x - gap(x2, w)))
                .h(px(y2 - y - gap(y2, h)))
                .rounded(px(2.))
                .border_1()
                .border_color(t.dim)
                .bg(t.field)
        }))
}

/// The line between two panes: thin, wider to grab than it looks, and lit under the pointer.
pub fn line_of(axis: Axis, t: Theme, held: bool) -> impl IntoElement {
    let line = div()
        .absolute()
        .bg(if held { t.accent } else { t.line })
        .group_hover("grip", |d| d.bg(t.accent));
    match axis {
        Axis::Horizontal => line.left(px(3.)).w(px(1.)).h_full(),
        Axis::Vertical => line.top(px(3.)).h(px(1.)).w_full(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_nearest_edge_wins_and_the_middle_is_none() {
        let b = Bounds::new(point(px(100.), px(100.)), size(px(200.), px(100.)));
        let at = |x: f32, y: f32| near(point(px(100. + x), px(100. + y)), b, PART);
        assert_eq!(at(10., 50.), Some(Dir::Left));
        assert_eq!(at(195., 40.), Some(Dir::Right));
        assert_eq!(at(100., 5.), Some(Dir::Up));
        assert_eq!(at(100., 90.), Some(Dir::Down));
        assert_eq!(at(100., 50.), None);
    }

    #[test]
    fn edges_stay_at_even_shares() {
        assert_eq!(snapped(0.503, 1000.), 0.5);
        assert_eq!(snapped(0.33, 1000.), 1. / 3.);
        assert_eq!(snapped(0.45, 1000.), 0.45);
    }

    #[test]
    fn a_half_is_on_its_side() {
        let s = half(Share::ALL, Dir::Right, 0.5);
        assert_eq!((s.x, s.w, s.h), (0.5, 0.5, 1.));
        let s = half(Share::ALL, Dir::Up, 0.3);
        assert_eq!((s.y, s.h, s.w), (0., 0.3, 1.));
    }
}
