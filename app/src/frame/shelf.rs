//! The frame with a shelf: one session has the window, and every session a card below it
//! (`sessions`). The card says what the agents there do and what they want, and answers from
//! there; a click switches the window to it. An agent of the session in front can also go without
//! a pane: it works on, and its card shows it again.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, Entity, Global, Hsla, MouseButton, MouseDownEvent, SharedString,
    Window, div, prelude::*, px,
};
use hefest_agents::Answer;
use hefest_core::model::agent::{Background, Request, ago, place};
use hefest_core::{AgentStatus, DiffTarget};

use crate::agents::{Agent, LATER};
use crate::base::theme::Theme;
use crate::base::ui::program_icon;
use crate::base::ui::{button, divider, heat, icon, icon_button, icon_label, tip, tool_button};
use crate::work::Workspace;
use crate::work::arrange::{Dragged, What};
use crate::work::panes::{Item, SHELF};
use crate::work::picker::Choice;
use hefest_sys::now;

/// How narrow a card gets before the shelf scrolls, and how wide.
const LEAST: f32 = 264.;
const MOST: f32 = 440.;
/// Around the cards and between them.
const SPACE: f32 = 10.;

#[derive(Default)]
pub struct Shelf {
    /// Only names, in one row.
    pub low: bool,
}

/// What you will look at later: who waited, and since when. News from it is something else.
#[derive(Default)]
struct Later(HashSet<(String, u64)>);

impl Global for Later {}

fn put_off(key: &(String, u64), cx: &App) -> bool {
    cx.try_global::<Later>().is_some_and(|l| l.0.contains(key))
}

/// Which session a card is of. `None` is the one in front.
type To = Option<Entity<Workspace>>;

struct Card<'a> {
    /// Its number in the window. Without one: an agent whose folder is not open.
    session: Option<(usize, &'a Workspace, To)>,
    /// What wants something from you is first.
    agents: Vec<Who<'a>>,
}

impl Card<'_> {
    fn to(&self) -> Option<To> {
        self.session.as_ref().map(|(_, _, to)| to.clone())
    }

    fn key(&self) -> String {
        match (&self.session, self.agents.first()) {
            (Some((i, ..)), _) => format!("session-{i}"),
            (_, Some(w)) => w.key().0,
            _ => String::new(),
        }
    }
}

/// An agent to go to.
#[derive(Clone)]
enum Aim {
    Here(u64),
    Behind(Box<Background>),
}

impl Aim {
    fn of(w: &Who) -> Self {
        match w {
            Who::Here(a) => Aim::Here(a.id),
            Who::Behind(b) => Aim::Behind(Box::new((*b).clone())),
        }
    }
}

/// An agent of a session, or one that runs without one.
enum Who<'a> {
    Here(&'a Agent),
    Behind(&'a Background),
}

impl Who<'_> {
    fn key(&self) -> (String, u64) {
        match self {
            Who::Here(a) => (a.id.to_string(), a.info.since),
            Who::Behind(b) => (b.id.clone(), b.since),
        }
    }

    fn name(&self) -> &str {
        match self {
            Who::Here(a) => &a.info.name,
            Who::Behind(b) => &b.name,
        }
    }

    fn program(&self) -> &str {
        match self {
            Who::Here(a) => &a.info.program,
            Who::Behind(b) => &b.program,
        }
    }

    fn here(&self) -> Option<&Agent> {
        match self {
            Who::Here(a) => Some(a),
            Who::Behind(_) => None,
        }
    }

    fn behind(&self) -> Option<&Background> {
        match self {
            Who::Here(_) => None,
            Who::Behind(b) => Some(b),
        }
    }

    fn request(&self) -> Option<&Request> {
        match self {
            Who::Here(a) => a.info.request.as_ref(),
            Who::Behind(b) => b.request.as_ref(),
        }
    }

    /// It wants something, or has something new to show.
    fn waits(&self) -> bool {
        match self {
            Who::Here(a) => a.info.waits(),
            Who::Behind(b) => b.needs_you(),
        }
    }

    fn works(&self) -> bool {
        match self {
            Who::Here(a) => a.info.status == AgentStatus::Working,
            Who::Behind(b) => b.status == Some(AgentStatus::Working),
        }
    }

    fn done(&self) -> bool {
        matches!(self, Who::Here(a) if a.info.status == AgentStatus::Done && !a.info.seen)
    }
}

/// All of a request, in the two lines a card so wide has for it: only then it can be allowed there.
/// They are drawn as they are cut here. Left to wrap by itself, a text of the same length could
/// need a third line, which nobody would see.
fn two_lines(r: &Request, columns: usize) -> Option<(&str, &str)> {
    let what = r.what.as_str();
    let plain = what.bytes().all(|b| b == b' ' || b.is_ascii_graphic());
    if !r.whole || !plain || what.len() > columns * 2 {
        return None;
    }
    if what.len() <= columns {
        return Some((what, ""));
    }
    // Between two words, if the rest still fits.
    let least = what.len() - columns;
    let space = what[..columns].rfind(' ').map(|i| i + 1);
    Some(what.split_at(space.filter(|i| *i >= least).unwrap_or(columns)))
}

/// How many signs of the font for code fit, whichever it is.
fn columns(wide: f32, t: Theme, cx: &App) -> usize {
    let (text, size) = (cx.text_system(), px(t.size.small));
    let font = text.resolve_font(&gpui::font(t.size.mono));
    let sign = text
        .advance(font, size, 'W')
        .map_or(0., |s| f32::from(s.width));
    (wide / sign.max(t.size.small * 0.62)) as usize
}

impl Workspace {
    // ---- up and down -------------------------------------------------------------------

    /// Puts an agent on the shelf. It works on.
    pub fn put_down(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let agent = matches!(item, Item::Terminal(v) if self.agents.of(v).is_some());
        if !agent || !self.has_shelf() || self.pane_of(item) == Some(SHELF) {
            return;
        }
        let front = item.focus(cx).contains_focused(window, cx);
        self.take(item);
        self.groups
            .entry(SHELF)
            .or_default()
            .items
            .push(item.clone());
        if front {
            self.focus_pane(self.focused, window, cx);
        }
        cx.notify();
    }

    /// Everything on it goes back into a pane.
    pub fn clear_shelf(&mut self) {
        let Some(items) = self.groups.remove(&SHELF).map(|g| g.items) else {
            return;
        };
        for item in items {
            let pane = self.agent_pane();
            if let Some(g) = self.groups.get_mut(&pane) {
                g.items.push(item);
            }
        }
    }

    pub fn putting_down(id: u64) -> Choice {
        Choice::new("minus", "Hide its pane, work on", move |w, window, cx| {
            if let Some(item) = w.agents.get(id).map(|a| Item::Terminal(a.view.clone())) {
                w.put_down(&item, window, cx);
            }
        })
    }

    /// The same, on top of its pane.
    pub fn down_button(&self, a: &Agent, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = Item::Terminal(a.view.clone());
        tool_button("put-down", "minus", self.theme)
            .debug_selector(|| "put-down".into())
            .tooltip(tip(
                "Hide this pane. The agent works on, on its card below",
                "",
                self.theme,
            ))
            .on_click(cx.listener(move |this, _, window, cx| this.put_down(&item, window, cx)))
    }

    fn drop_on_shelf(&mut self, what: &What, window: &mut Window, cx: &mut Context<Self>) {
        self.landing = None;
        let items = match what {
            What::Tab(item) => vec![item.clone()],
            What::Pane(id) => self.groups.get(id).map_or(vec![], |g| g.items.clone()),
        };
        for item in items {
            self.put_down(&item, window, cx);
        }
        cx.notify();
    }

    // ---- later -------------------------------------------------------------------------

    /// How many agents wait for you, in all sessions of this window and in the background, and how
    /// many work. Those put off are not counted.
    pub fn agents_now(&self, cx: &App) -> (usize, usize) {
        let behind = crate::agents::others::background(cx);
        let beside = self.beside(cx);
        let all = beside.iter().map(|v| &v.read(cx).agents);
        let all: Vec<&crate::agents::Agents> = all.chain([&self.agents]).collect();
        let here = all.iter().flat_map(|a| a.all()).map(Who::Here);
        let waits = here
            .chain(behind.iter().map(Who::Behind))
            .filter(|w| w.waits() && !(self.has_shelf() && put_off(&w.key(), cx)))
            .count();
        (waits, all.iter().map(|a| a.working()).sum())
    }

    // ---- drawing -----------------------------------------------------------------------

    /// The strip on top of the shelf.
    fn shelf_head(&self) -> f32 {
        self.theme.size.head
    }

    fn card_height(&self) -> f32 {
        let s = self.theme.size;
        // Its name, two lines, the buttons, and what is around them.
        3. * s.line + s.button + 36.
    }

    pub fn shelf_height(&self) -> f32 {
        match self.shelf.low {
            true => self.shelf_head(),
            // Its buttons are elsewhere, and need no strip.
            false if self.lays_agents() => self.card_height() + 2. * SPACE,
            false => self.shelf_head() + self.card_height() + SPACE,
        }
    }

    pub fn draw_with_shelf(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let top = self
            .top(window, cx)
            .child(self.project_button(cx))
            .children(self.branch_button(cx))
            .child(self.top_space())
            .children(self.update_button(cx))
            .child(self.search_button(window, cx))
            .children(self.agents_button(cx))
            .children(self.voice_button(cx))
            .when(self.lays_agents(), |d| d.child(self.new_session_button(cx)))
            .child(divider(t))
            .children(self.run_button(cx))
            .child(self.arrange_button(cx))
            .child(self.terminal_button(cx))
            .child(divider(t))
            .child(self.mode_button(cx))
            .child(self.awake_button(cx))
            .child(self.palette_button(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.top_end(top, window))
            .child(self.draw_work(window, cx))
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(t.line)
                    .child(self.draw_shelf(window, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(t.line)
                    .child(self.draw_status(cx)),
            )
            .into_any_element()
    }

    fn draw_shelf(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let low = self.shelf.low;
        let bare = self.lays_agents() && !low;
        let behind = crate::agents::others::background(cx);
        let sessions = self.sessions(cx);
        let time = now();
        let start = low.then(|| self.start_button("shelf", cx).into_any_element());
        let start = start.filter(|_| self.root.is_some());
        let (cards, count, quiet) = {
            let cx: &Context<Self> = cx;
            let all = self.cards(&sessions, &behind, cx);
            let quiet = all.iter().all(|c| c.agents.is_empty()) && all.len() < 2;
            let count = if quiet { 2 } else { all.len().max(1) } as f32;
            let beside = match self.lays_agents() {
                true => self.theme.size.button,
                false => self.new_width(),
            };
            let room = f32::from(window.viewport_size().width) - beside - 3. * SPACE;
            let wide = (room / count - SPACE).clamp(LEAST, MOST).round();
            let cards = all.iter().map(|c| match low {
                true => self.draw_name(c, cx),
                false => self.draw_card(c, wide, time, cx),
            });
            (cards.collect::<Vec<_>>(), all.len(), quiet)
        };
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(self.shelf_head()))
            .pl(px(16.))
            .pr(px(SPACE))
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Sessions"),
            )
            .when(count > 1, |d| {
                let about = div().flex_none().text_color(t.faint);
                d.child(about.child(count.to_string()))
            });
        let (names, cards) = if low {
            (cards, vec![])
        } else {
            (vec![], cards)
        };
        let about = match count {
            0 | 1 => "Work on several things at once, each apart from the others",
            _ => "Click one to switch this window to it. The others go on",
        };
        let head = head
            .child(match low {
                true => div()
                    .id("names")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .pl_2()
                    .overflow_x_scroll()
                    .children(names)
                    .into_any_element(),
                false => div()
                    .flex_1()
                    .min_w_0()
                    .pl_1()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(t.faint)
                    .child(about)
                    .into_any_element(),
            })
            .when(low, |d| {
                d.child(
                    icon_label("shelf-new", "plus", "New session", t)
                        .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx))),
                )
            })
            .children(start)
            .child(
                icon_label("past", "history", "Past conversations", t)
                    .border_color(gpui::transparent_black())
                    .text_color(t.dim)
                    .tooltip(tip("Go on with one", "⌥⌘R", t))
                    .on_click(cx.listener(|this, _, window, cx| this.pick_past(window, cx))),
            )
            .child(
                tool_button("shelf-low", if low { "unfold" } else { "fold" }, t)
                    .debug_selector(|| "shelf-low".into())
                    .tooltip(tip(
                        if low {
                            "Show the cards"
                        } else {
                            "Only their names"
                        },
                        "",
                        t,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shelf.low = !this.shelf.low;
                        cx.notify();
                    })),
            );
        let body = (!low).then(|| {
            div()
                .flex()
                .flex_none()
                .h(px(self.card_height()))
                .gap(px(SPACE))
                .px(px(SPACE))
                .when(bare, |d| d.mt(px(SPACE)))
                .child(
                    div()
                        .id("cards")
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap(px(SPACE))
                        .overflow_x_scroll()
                        .children(cards)
                        .when(quiet, |d| d.child(self.draw_how())),
                )
                .child(match bare {
                    true => self.draw_shelf_tools(cx),
                    false => self.draw_new(cx).into_any_element(),
                })
        });
        div()
            .id("shelf")
            .debug_selector(|| "shelf".into())
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .h(px(self.shelf_height()))
            .drag_over::<Dragged>(move |d, _, _, _| d.bg(t.accent.opacity(0.16)))
            .on_drop(cx.listener(|this, d: &Dragged, window, cx| {
                this.drop_on_shelf(&d.what, window, cx);
            }))
            .when(!bare, |d| d.child(head))
            .children(body)
    }

    /// What else the strip has, where there is none.
    fn draw_shelf_tools(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .child(
                tool_button("shelf-low", "fold", t)
                    .debug_selector(|| "shelf-low".into())
                    .tooltip(tip("Only their names", "", t))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shelf.low = true;
                        cx.notify();
                    })),
            )
            .child(
                tool_button("past", "history", t)
                    .tooltip(tip("Past conversations", "⌥⌘R", t))
                    .on_click(cx.listener(|this, _, window, cx| this.pick_past(window, cx))),
            )
            .into_any_element()
    }

    /// How this works, until there is more than one.
    fn draw_how(&self) -> AnyElement {
        let t = self.theme;
        let steps = [
            (
                "plus",
                "Begin a session",
                "With a branch, files and agents of its own.",
            ),
            (
                "layout",
                "Click to switch",
                "Or ⌥⌘1 to 9. The others go on.",
            ),
            (
                "asking",
                "Answer from here",
                "A card is amber when its agent needs a yes.",
            ),
        ];
        let step = |(image, title, text): (&'static str, &'static str, &'static str)| {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .child(icon(image, t.dim))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                        .child(
                            div()
                                .pt_1()
                                .text_size(px(t.size.small))
                                .text_color(t.dim)
                                .child(crate::base::platform::keys(text)),
                        ),
                )
        };
        div()
            .flex()
            .flex_1()
            .min_w(px(LEAST * 2.))
            .h_full()
            .gap_6()
            .px_4()
            .py_3()
            .rounded(px(10.))
            .border_1()
            .border_color(t.line)
            .children(steps.map(step))
            .into_any_element()
    }

    fn new_width(&self) -> f32 {
        (self.theme.size.text * 17.).round()
    }

    /// Where work begins: apart from the rest, or in the session that is in front.
    fn draw_new(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let wide = |d: gpui::Stateful<gpui::Div>| d.w_full().justify_start().pl(px(9.)).gap_2();
        let keys = |d: gpui::Stateful<gpui::Div>, keys: &'static str| {
            d.child(div().flex_1()).child(
                div()
                    .text_size(px(t.size.small))
                    .opacity(0.7)
                    .child(crate::base::platform::keys(keys)),
            )
        };
        let new = wide(button("new-session", "", true, t))
            .debug_selector(|| "new-session".into())
            .child(icon("plus", t.on_accent))
            .child("New session")
            .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx)));
        let agent = wide(button("new-agent", "", false, t))
            .debug_selector(|| "new-agent".into())
            .bg(t.field)
            .child(icon("agent", t.dim))
            .child("New agent here")
            .child(div().flex_1())
            .child(icon("down-small", t.dim))
            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                let choices = this.agent_choices();
                this.open_menu(e.position(), choices, cx);
            }));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .justify_between()
            .w(px(self.new_width()))
            .h_full()
            .p(px(11.))
            .rounded(px(10.))
            .border_1()
            .border_color(t.edge)
            .child(keys(new, "⌥⌘K"))
            .child(agent)
            .child(
                div()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(t.faint)
                    .child("A session has its own worktree"),
            )
    }

    // ---- the cards ---------------------------------------------------------------------

    /// One for each session, then the agents whose folder is open in none.
    fn cards<'a>(
        &'a self,
        sessions: &'a [Option<Entity<Workspace>>],
        behind: &'a [Background],
        cx: &'a App,
    ) -> Vec<Card<'a>> {
        let open = |of: &'a Option<Entity<Workspace>>| of.as_ref().map_or(self, |v| v.read(cx));
        let folders: Vec<Vec<PathBuf>> = sessions.iter().map(|s| open(s).folders()).collect();
        // Which session a folder is of: the one that has it, else the one it is inside of.
        let of = |folder: &Path| {
            let exact = folders.iter().position(|f| f.iter().any(|f| f == folder));
            exact.or_else(|| {
                let inside = |f: &Vec<PathBuf>| f.iter().any(|f| folder.starts_with(f));
                folders.iter().position(inside)
            })
        };
        let mut out: Vec<Card> = Vec::new();
        for (i, session) in sessions.iter().enumerate() {
            let w = open(session);
            if w.root.is_none() && w.agents.all().next().is_none() {
                continue;
            }
            out.push(Card {
                session: Some((i, w, session.clone())),
                agents: w.agents.all().map(Who::Here).collect(),
            });
        }
        for b in behind {
            let home = of(&b.folder);
            let card = out.iter_mut().find(|c| {
                let (Some((i, ..)), Some(home)) = (&c.session, home) else {
                    return false;
                };
                *i == home
            });
            match card {
                Some(card) => card.agents.push(Who::Behind(b)),
                None => out.push(Card {
                    session: None,
                    agents: vec![Who::Behind(b)],
                }),
            }
        }
        for card in &mut out {
            // What wants something from you first, then what goes on.
            card.agents.sort_by_key(|w| match w {
                w if self.is_loud(w, cx) => 0,
                w if w.done() => 1,
                Who::Here(a) if a.info.status == AgentStatus::Working => 2,
                Who::Behind(b) if b.status == Some(AgentStatus::Working) => 2,
                Who::Here(a) if a.info.status == AgentStatus::Exited => 4,
                _ => 3,
            });
        }
        out
    }

    fn mark_of(&self, w: &Who, cx: &App) -> AnyElement {
        match w {
            // Not running yet.
            Who::Here(a) if a.starts_later(cx) => icon("todo", self.theme.dim).into_any_element(),
            Who::Here(a) => a.mark(self.theme),
            Who::Behind(b) => match b.status {
                Some(s) => heat(s, true, self.theme),
                None => icon("todo", self.theme.dim).into_any_element(),
            },
        }
    }

    fn mark_of_card(&self, c: &Card, cx: &App) -> AnyElement {
        let quiet = |w: &&Who| match w {
            Who::Here(a) => a.info.status == AgentStatus::Idle,
            Who::Behind(_) => false,
        };
        match (c.agents.first().filter(|w| !quiet(w)), &c.session) {
            (Some(w), _) => self.mark_of(w, cx),
            (None, Some((_, w, _))) if w.linked => {
                icon("branch", self.theme.dim).into_any_element()
            }
            _ => icon("folder", self.theme.dim).into_any_element(),
        }
    }

    /// It waits for you, and was not put off.
    fn is_loud(&self, w: &Who, cx: &App) -> bool {
        w.waits() && !w.done() && !put_off(&w.key(), cx)
    }

    /// How it is doing, in a word, and the color of that.
    fn word(&self, w: &Who, cx: &App) -> (&'static str, Hsla) {
        let t = self.theme;
        if let (Who::Here(a), Some(v)) = (w, &self.voice)
            && v.agent == a.id
        {
            return (v.word(), t.ember);
        }
        let status = match w {
            Who::Here(a) if a.starts_later(cx) => return ("Waits", t.faint),
            Who::Here(a) => Some(a.info.status),
            Who::Behind(b) => b.status,
        };
        match status {
            Some(AgentStatus::NeedsYou) if self.is_loud(w, cx) => ("Needs you", t.ask_text),
            Some(AgentStatus::NeedsYou) => ("Later", t.modified),
            Some(AgentStatus::Working) => ("Working", t.ember),
            Some(AgentStatus::Done) => ("Done", if w.done() { t.added } else { t.faint }),
            Some(AgentStatus::Starting) => ("Starting", t.faint),
            Some(AgentStatus::Idle) => ("Ready", t.faint),
            Some(AgentStatus::Exited) => ("Ended", t.faint),
            None => ("Running", t.faint),
        }
    }

    /// Goes to a card's session, or to the agent named, and does something there.
    fn at_card(
        &mut self,
        to: &To,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match to {
            Some(view) => crate::work::sessions::go((self.window, view.clone()), then, cx),
            None => then(self, window, cx),
        }
    }

    /// What a card and a name have in common: a click goes there, a right click shows its menu,
    /// and what is in front there can be dragged to a pane.
    fn on_shelf(&self, c: &Card, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        let loud = c.agents.first().is_some_and(|w| self.is_loud(w, cx));
        let here = matches!(c.session, Some((_, _, None)));
        let first = c.agents.first().map(Aim::of);
        let id = SharedString::from(format!("card-{}", c.key()));
        let to = c.to();
        let card = div()
            .id(id)
            .flex()
            .flex_none()
            .cursor_pointer()
            .border_1()
            .border_color(match (here, loud) {
                (true, _) => t.accent,
                (_, true) => t.ask_line,
                _ => t.line,
            })
            .map(|d| match loud {
                true => d.bg(t.ask).text_color(t.ask_text),
                false => d.bg(t.plate).hover(|d| d.bg(t.popup)),
            });
        let card = match c.agents.first() {
            Some(Who::Here(a)) => {
                let id = a.id;
                let dragged = Dragged {
                    what: What::Tab(Item::Terminal(a.view.clone())),
                    title: a.info.name.clone().into(),
                    theme: t,
                };
                card.debug_selector(|| format!("card-{id}"))
                    // Only a pane of this session can take it.
                    .when(here, |d| {
                        d.on_drag(dragged, |d, _, _, cx| cx.new(|_| d.again()))
                    })
            }
            _ => card,
        };
        let menu = self.card_menu(c, cx);
        card.on_click(cx.listener(move |this, _, window, cx| {
            // To what matters there. Going to another one leaves it as it was, unless it asks.
            let aim = first.clone().filter(|_| here || loud);
            let show = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| match aim {
                Some(aim) => w.aim(&aim, window, cx),
                None => w.focus_pane(w.focused, window, cx),
            };
            match (&to, &first) {
                (Some(to), _) => this.at_card(to, show, window, cx),
                (None, Some(first)) => this.aim(first, window, cx),
                _ => {}
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.open_menu(e.position, menu.clone(), cx);
            }),
        )
    }

    fn aim(&mut self, at: &Aim, window: &mut Window, cx: &mut Context<Self>) {
        match at {
            Aim::Here(id) => self.show_agent(*id, window, cx),
            Aim::Behind(b) => self.go_to_agent(b.saved(), window, cx),
        }
    }

    fn is_down(&self, id: u64) -> bool {
        let item = self.agents.get(id).map(|a| Item::Terminal(a.view.clone()));
        item.and_then(|i| self.pane_of(&i)) == Some(SHELF)
    }

    fn up_or_down(&self, id: u64) -> Choice {
        if !self.is_down(id) {
            return Self::putting_down(id);
        }
        Choice::new("up", "Open in a pane", move |w, window, cx| {
            w.show_agent(id, window, cx);
        })
    }

    /// All that can be done with a session and its agents.
    fn card_menu(&self, c: &Card, cx: &App) -> Vec<Choice> {
        let Some((i, w, view)) = &c.session else {
            let behind = c.agents.first().and_then(Who::behind);
            return behind.map_or(vec![], |b| self.background_menu(b));
        };
        let mut menu = Vec::new();
        // Done there, whichever is in front by then.
        let there = |mut choice: Choice| {
            if let Some(view) = view.clone() {
                let run = choice.run.clone();
                choice.run = std::rc::Rc::new(move |this, window, cx| {
                    let run = run.clone();
                    let to = Some(view.clone());
                    this.at_card(&to, move |w, window, cx| run(w, window, cx), window, cx);
                });
            }
            choice
        };
        if view.is_some() {
            let go = Choice::new("right", "Switch to it", |_, _, _| ());
            menu.push(match i {
                0..9 => go.hint(format!("⌥⌘{}", i + 1)),
                _ => go,
            });
        }
        let first = c.agents.first().filter(|w| self.is_loud(w, cx));
        if let Some(key) = first.map(Who::key) {
            menu.push(Choice::new("history", "Later", move |_, _, cx| {
                cx.default_global::<Later>().0.insert(key.clone());
                cx.notify();
            }));
        }
        match c.agents.as_slice() {
            [] => {}
            [Who::Here(a)] => {
                menu.push(w.up_or_down(a.id));
                menu.extend(w.agent_menu(a.id));
            }
            all => menu.extend(all.iter().map(|who| {
                let aim = Aim::of(who);
                let image = program_icon(who.program());
                Choice::new(
                    image,
                    format!("Show {}", who.name()),
                    move |w, window, cx| {
                        w.aim(&aim, window, cx);
                    },
                )
            })),
        }
        let program = w.agents.program.clone();
        let title = hefest_core::model::agent::program(&program)
            .map_or(program.clone(), |p| p.title.to_string());
        menu.push(Choice::new(
            "plus",
            match view {
                Some(_) => format!("New {title} there"),
                None => format!("New {title} here"),
            },
            move |w, window, cx| w.new_agent(&program, window, cx),
        ));
        if w.git.repo.is_some()
            && let Some(root) = w.root.clone()
        {
            menu.push(Choice::new(
                "split",
                "Review changes",
                move |w, window, cx| {
                    w.open_diff(DiffTarget::Tree(root.clone()), window, cx);
                },
            ));
        }
        menu.push(Choice::new(
            "edit",
            "Rename the session…",
            |w, window, cx| {
                w.rename_session(window, cx);
            },
        ));
        let mut menu: Vec<Choice> = menu.into_iter().map(there).collect();
        if !self.beside(cx).is_empty() {
            let view = view.clone();
            menu.push(Choice::new(
                "close",
                "Close the session",
                move |w, window, cx| {
                    match &view {
                        // It can go without being looked at.
                        Some(view) => crate::work::sessions::close(view.clone(), window, cx),
                        None => w.close_session(window, cx),
                    }
                },
            ));
        }
        menu
    }

    fn name_of(&self, c: &Card) -> String {
        match (&c.session, c.agents.first()) {
            (Some((_, w, _)), _) => w.session_name(),
            (None, Some(w)) => w.name().to_string(),
            _ => String::new(),
        }
    }

    /// On a low shelf.
    fn draw_name(&self, c: &Card, cx: &Context<Self>) -> AnyElement {
        self.on_shelf(c, cx)
            .items_center()
            .gap_1p5()
            .h(px(self.theme.size.button))
            .max_w(px(LEAST))
            .px_2()
            .rounded(px(7.))
            .child(self.mark_of_card(c, cx))
            .child(div().min_w_0().truncate().child(self.name_of(c)))
            .into_any_element()
    }

    fn draw_card(&self, c: &Card, wide: f32, time: u64, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let first = c.agents.first();
        let loud = first.is_some_and(|w| self.is_loud(w, cx));
        let columns = columns(wide - 28., t, cx);
        let small = |d: gpui::Div| {
            d.flex_none()
                .h(px(2. * t.size.line))
                .overflow_hidden()
                .text_size(px(t.size.small))
                .line_height(px(t.size.line))
        };
        let words = match (first, c.agents.as_slice()) {
            (Some(w), _) if loud && w.request().is_some() => {
                let words = small(div()).font_family(t.size.mono);
                match w.request().map(|r| (r, two_lines(r, columns))) {
                    Some((_, Some((first, second)))) => words
                        .whitespace_nowrap()
                        .child(div().child(first.to_string()))
                        .child(div().child(second.to_string())),
                    // Its button shows all of it.
                    Some((r, None)) => words.child(r.what.clone()),
                    None => words,
                }
            }
            (Some(w), [_]) => {
                let (first, second) = self.says(w, cx);
                small(div())
                    .when(!loud, |d| d.text_color(t.dim))
                    .child(div().truncate().child(first))
                    .children(second.map(|s| div().truncate().text_color(t.faint).child(s)))
            }
            (Some(_), all) => {
                let rows = all
                    .iter()
                    .take(2)
                    .map(|w| self.draw_agent_line(c, w, loud, cx));
                small(div()).children(rows.collect::<Vec<_>>())
            }
            (None, _) => {
                let changed = c
                    .session
                    .as_ref()
                    .map_or(0, |(_, w, _)| w.git.changes.len());
                let changed = match changed {
                    0 => "Nothing changed yet".to_string(),
                    1 => "1 file changed".to_string(),
                    n => format!("{n} files changed"),
                };
                small(div())
                    .text_color(t.dim)
                    .child(div().truncate().child("No agent works here"))
                    .child(div().truncate().text_color(t.faint).child(changed))
            }
        };
        let state = first.map(|w| {
            let (word, color) = self.word(w, cx);
            div()
                .flex()
                .flex_none()
                .gap_1p5()
                .text_size(px(t.size.small))
                .child(div().text_color(color).child(word))
                .child(
                    div()
                        .when(!loud, |d| d.text_color(t.faint))
                        .child(ago(w.key().1, time)),
                )
        });
        let number = c.session.as_ref().map(|(i, ..)| *i);
        let menu = self.card_menu(c, cx);
        let who = match c.agents.as_slice() {
            // Its buttons need the room.
            _ if loud => None,
            [] => None,
            [w] => Some(icon(program_icon(w.program()), t.faint).into_any_element()),
            // Its buttons need the room.
            _ if wide < 340. => None,
            // Which programs, at a glance.
            all if self.lays_agents() => Some(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .children(all.iter().take(5).map(|w| {
                        let color = match () {
                            () if w.done() => t.added,
                            () if w.waits() => t.modified,
                            () if w.works() => t.ember,
                            () => t.faint,
                        };
                        icon(program_icon(w.program()), color)
                    }))
                    .when(all.len() > 5, |d| {
                        let more = div().text_size(px(t.size.small)).text_color(t.faint);
                        d.child(more.child(format!("+{}", all.len() - 5)))
                    })
                    .into_any_element(),
            ),
            all => Some(
                div()
                    .flex_none()
                    .text_size(px(t.size.small))
                    .text_color(t.faint)
                    .child(format!("{} agents", all.len()))
                    .into_any_element(),
            ),
        };
        self.on_shelf(c, cx)
            .flex_col()
            .gap(px(5.))
            .w(px(wide))
            .h_full()
            .px(px(13.))
            .py(px(11.))
            .rounded(px(10.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(px(t.size.line))
                    .child(self.mark_of_card(c, cx))
                    .child(
                        div()
                            .when_some(number, |d, i| d.debug_selector(|| format!("session-{i}")))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.name_of(c)),
                    )
                    .children(state),
            )
            .child(words)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    // Whatever there is no room for, the menu beside them has it, too.
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            .gap_1p5()
                            .children(self.card_buttons(c, loud, columns, cx)),
                    )
                    .children(who)
                    .child(
                        icon_button("card-more", "more", t)
                            .debug_selector(|| "card-more".into())
                            .tooltip(tip("All that can be done with it", "", t))
                            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_menu(e.position(), menu.clone(), cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// One of several in a session. A click goes to it.
    fn draw_agent_line(&self, c: &Card, w: &Who, loud: bool, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let (to, aim) = (c.to(), Aim::of(w));
        let (says, _) = self.says(w, cx);
        div()
            .id(SharedString::from(format!("line-{}", w.key().0)))
            .when_some(w.here(), |d, a| {
                d.debug_selector(|| format!("line-{}", a.id))
            })
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(t.size.line))
            .rounded(px(4.))
            .hover(|d| d.bg(t.hover))
            .child(self.mark_of(w, cx))
            .child(
                div()
                    .flex_none()
                    .max_w(px(LEAST / 2.))
                    .truncate()
                    .child(w.name().to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(!loud, |d| d.text_color(t.faint))
                    .child(says),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let aim = aim.clone();
                if let Some(to) = &to {
                    let show = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        w.aim(&aim, window, cx);
                    };
                    this.at_card(to, show, window, cx);
                }
            }))
            .into_any_element()
    }

    /// What it does, and what came of it.
    fn says(&self, w: &Who, cx: &App) -> (String, Option<String>) {
        match w {
            Who::Here(a) => {
                let detail = a.info.detail.trim();
                let first = match a.info.status {
                    _ if a.starts_later(cx) => LATER,
                    AgentStatus::Exited => "Has ended",
                    AgentStatus::Done if detail.is_empty() => "It waits for what is next",
                    AgentStatus::Starting => "Starts",
                    AgentStatus::Idle if detail.is_empty() => "Ready for a task",
                    _ if detail.is_empty() => "At work",
                    _ => detail,
                };
                let second = match a.changed() {
                    (0, ..) => a.info.folder.as_deref().map(place),
                    (1, a, r) => Some(format!("+{a} −{r} in 1 file")),
                    (n, a, r) => Some(format!("+{a} −{r} in {n} files")),
                };
                (first.to_string(), second)
            }
            Who::Behind(b) => {
                let detail = b.detail.trim();
                let first = if detail.is_empty() {
                    "In the background"
                } else {
                    detail
                };
                (first.to_string(), Some(place(&b.folder)))
            }
        }
    }

    fn card_buttons(
        &self,
        c: &Card,
        loud: bool,
        columns: usize,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let t = self.theme;
        let to = c.to();
        let here = matches!(to, Some(None));
        let first = c.agents.first();
        let aim = first.map(Aim::of);
        // Goes there, and to an agent that has something to say.
        let show = |name: &'static str, main: bool, aim: Option<Aim>| {
            let to = to.clone();
            button("show", name, main, t)
                .debug_selector(|| "card-show".into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let aim = aim.clone();
                    let show = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        if let Some(aim) = &aim {
                            w.aim(aim, window, cx);
                        }
                    };
                    this.at_card(to.as_ref().unwrap_or(&None), show, window, cx);
                }))
                .into_any_element()
        };
        let Some(w) = first else {
            if !here {
                return vec![show("Open", false, None)];
            }
            let program = self.agents.program.clone();
            let title = hefest_core::model::agent::program(&program)
                .map_or(program.clone(), |p| p.title.to_string());
            return vec![
                icon_label(
                    "start-here",
                    program_icon(&program),
                    format!("Start {title}"),
                    t,
                )
                .debug_selector(|| "card-start".into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.new_agent(&program, window, cx);
                }))
                .into_any_element(),
            ];
        };
        let key = w.key();
        let later = || {
            let (key, to, aim) = (key.clone(), to.clone(), aim.clone());
            button("later", if loud { "Later" } else { "Got it" }, false, t)
                .debug_selector(|| "card-later".into())
                .text_color(if loud { t.ask_text } else { t.text })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    // What is done has been noticed, that is all.
                    match &aim {
                        Some(Aim::Here(id)) if !loud => this.saw(&to, *id, cx),
                        _ => _ = cx.default_global::<Later>().0.insert(key.clone()),
                    }
                    cx.notify();
                }))
                .into_any_element()
        };
        if loud {
            let Some(r) = w.request() else {
                return vec![show("Answer", true, aim.clone()), later()];
            };
            let say =
                |id: &'static str, image: &'static str, name: &'static str, main: bool, said| {
                    let r = r.clone();
                    let color = if main { t.on_accent } else { t.ask_text };
                    button(id, "", main, t)
                        .debug_selector(|| id.into())
                        .pl(px(7.))
                        .text_color(color)
                        .child(icon(image, color))
                        .child(name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.answer(&r, said, cx);
                        }))
                        .into_any_element()
                };
            let first = match two_lines(r, columns) {
                Some(_) => say("card-allow", "check", "Allow once", true, Answer::Allow),
                None => show("Read it all", true, aim.clone()),
            };
            let no = say("card-deny", "close", "Deny", false, Answer::Deny);
            // On a narrow card it is in the menu.
            let later = (columns >= 40).then(later);
            return [first, no].into_iter().chain(later).collect();
        }
        let Who::Here(a) = w else {
            return vec![show("Open", false, aim)];
        };
        let mut out = Vec::new();
        let new = w.done();
        let session = c.session.as_ref().map(|(_, w, _)| *w);
        let folder = a.info.folder.clone();
        let folder = folder.or_else(|| session.and_then(|w| w.root.clone()));
        let repo = session.is_some_and(|w| w.git.repo.is_some());
        let folder = folder.filter(|_| repo && a.changed().0 > 0);
        if let Some(folder) = folder.filter(|_| a.info.status == AgentStatus::Done) {
            let (agent, to) = (a.id, to.clone());
            out.push(
                button("review", "Review changes", new, t)
                    .debug_selector(|| "card-review".into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let folder = folder.clone();
                        let show =
                            move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                                w.agents.saw(agent);
                                w.open_diff(DiffTarget::Tree(folder), window, cx);
                            };
                        this.at_card(to.as_ref().unwrap_or(&None), show, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        let item = Item::Terminal(a.view.clone());
        if new && !(here && self.is_shown(&item)) {
            let main = out.is_empty();
            out.push(show("Open", main, aim.clone()));
            out.push(later());
            return out;
        }
        if new {
            out.push(later());
        }
        if !here || self.is_down(a.id) {
            out.push(show("Open", false, aim.filter(|_| here)));
        } else {
            out.push(
                button("down", "Hide pane", false, t)
                    .debug_selector(|| "card-down".into())
                    .tooltip(tip("It works on, and its card stays", "", t))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.put_down(&item, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    fn saw(&mut self, to: &Option<To>, id: u64, cx: &mut Context<Self>) {
        match to {
            Some(Some(view)) => view.update(cx, |w, cx| {
                w.agents.saw(id);
                cx.notify();
            }),
            _ => self.agents.saw(id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_read_in_full_is_allowed_on_a_card() {
        let request = |what: &str, whole| Request {
            id: "a".into(),
            wish: Default::default(),
            what: what.into(),
            whole,
            hidden: false,
        };
        let all = |what: &str, columns| {
            let r = request(what, true);
            two_lines(&r, columns).map(|(a, b)| (a.to_string(), b.to_string()))
        };
        let two = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        assert_eq!(all("npm test -- cart", 28), two("npm test -- cart", ""));
        assert_eq!(all("npm test -- cart", 12), two("npm test -- ", "cart"));
        assert_eq!(two_lines(&request("npm test -- cart", false), 28), None);
        // Words that would take three lines if they went to the next one whole.
        let long = format!("sh {}", "x".repeat(37));
        assert_eq!(all(&long, 28), two(&long[..28], &long[28..]));
        let three = format!("{} {} {}", "a".repeat(8), "b".repeat(22), "c".repeat(8));
        assert_eq!(all(&three, 28), two(&three[..28], &three[28..]));
        for n in 0..70 {
            for word in 1..40 {
                let what: String = (0..n)
                    .map(|i| if i % word == 0 { ' ' } else { 'x' })
                    .collect();
                match all(&what, 28) {
                    Some((a, b)) => {
                        assert!(a.len() <= 28 && b.len() <= 28);
                        assert_eq!(a + &b, what);
                    }
                    None => assert!(n > 56),
                }
            }
        }
        // Lines and signs that take room, or none, may hide what follows.
        for what in ["ls\nrm -r src", "ls \u{202e}x", "ls\t\tx", "echo 漢字"] {
            assert_eq!(all(what, 28), None, "{what}");
        }
    }
}
