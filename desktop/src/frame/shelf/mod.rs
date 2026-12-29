//! The frame with a shelf: one session has the window, and every session a card below it
//! (`sessions`). The card says what the agents there do and what they want, and answers from
//! there; a click switches the window to it. An agent of the session in front can also go without
//! a pane: it works on, and its card shows it again.

pub mod cards;
mod who;

use who::{Aim, Card, To, Who};

use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, Entity, Global, Hsla, MouseButton, MouseDownEvent, SharedString,
    Window, div, prelude::*, px,
};
use hefest_agents::Answer;
use hefest_core::model::agent::{Background, Request, ago, place, repeats};
use hefest_core::{AgentStatus, DiffTarget};

use crate::agents::{Agent, LATER};
use crate::base::sizes::Sizes;
use crate::base::theme::Theme;
use crate::base::ui::program_icon;
use crate::base::ui::{button, divider, heat, icon, icon_button, icon_label, tip, tool_button};
use crate::panes::arrange::{Dragged, What};
use crate::panes::{Item, SHELF};
use crate::workspace::Workspace;
use crate::workspace::picker::Choice;
use hefest_sys::now;

/// So many agents have a place on their card. The menu has those beyond.
const SHOWN: usize = 10;

/// How high the row of an agent is, where there are several.
const ROW: f32 = 19.;

/// The rows of a card with so many agents: two each have one of their own, more share them.
fn rows(agents: usize) -> usize {
    match agents {
        0 | 1 => 0,
        2 => 2,
        n => n.min(SHOWN).div_ceil(2),
    }
}

/// How narrow a card gets before the shelf scrolls, and how wide.
const LEAST: f32 = 280.;
/// The same for larger text: what an agent asks is answered on the narrowest card, too.
fn least(t: Theme) -> f32 {
    (LEAST * t.size.text / Sizes::default().text)
        .max(LEAST)
        .round()
}
/// How wide a hint is at least.
const HINT: f32 = 176.;
const MOST: f32 = 440.;
/// Around the cards and between them.
const SPACE: f32 = 10.;

#[derive(Default)]
pub struct Shelf {
    /// Only names, in one row.
    pub low: bool,
    /// How many rows the card with the most agents has.
    rows: Cell<usize>,
}

/// What you will look at later: who waited, and since when. News from it is something else.
#[derive(Default)]
struct Later(HashSet<(String, u64)>);

impl Global for Later {}

fn put_off(key: &(String, u64), cx: &App) -> bool {
    cx.try_global::<Later>().is_some_and(|l| l.0.contains(key))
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

/// How many agents ask something, have something new to show, and work.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Now {
    pub asking: usize,
    pub done: usize,
    pub working: usize,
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

    /// How the agents are, in all sessions of this window and in the background. Those put off are
    /// not counted.
    pub fn agents_now(&self, cx: &App) -> Now {
        let behind = crate::agents::others::background(cx);
        let beside = self.beside(cx);
        let all = beside.iter().map(|v| &v.read(cx).agents);
        let all: Vec<&crate::agents::Agents> = all.chain([&self.agents]).collect();
        let here = all.iter().flat_map(|a| a.all()).map(Who::Here);
        let waits = here
            .chain(behind.iter().map(Who::Behind))
            .filter(|w| w.waits() && !(self.has_shelf() && put_off(&w.key(), cx)));
        let (done, asking): (Vec<Who>, Vec<Who>) = waits.partition(Who::done);
        Now {
            asking: asking.len(),
            done: done.len(),
            working: all.iter().map(|a| a.working()).sum(),
        }
    }

    // ---- drawing -----------------------------------------------------------------------

    /// The strip on top of the shelf.
    fn shelf_head(&self) -> f32 {
        self.theme.size.head
    }

    /// The same on all cards, so that their buttons are in one row. It follows how many agents there
    /// are, never what they do: the panes above keep their size while those work.
    fn card_words(&self) -> f32 {
        (self.shelf.rows.get() as f32 * self.row_height()).max(2. * self.theme.size.line)
    }

    fn row_height(&self) -> f32 {
        self.theme.size.line.max(ROW)
    }

    fn card_height(&self) -> f32 {
        let s = self.theme.size;
        // Its name, what is said, the buttons, and what is around them.
        s.line + self.card_words() + s.button + 36.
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
        {
            let (sessions, behind) = (self.sessions(cx), crate::agents::others::background(cx));
            let all = self.cards(&sessions, &behind, cx);
            let most = all.iter().map(|c| rows(c.agents.len())).max();
            self.shelf.rows.set(most.unwrap_or(0));
        }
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
            .child(self.awake_button(cx));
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
        let (cards, count, hints) = {
            let cx: &Context<Self> = cx;
            let all = self.cards(&sessions, &behind, cx);
            let quiet = all.iter().all(|c| c.agents.is_empty()) && all.len() < 2;
            let count = if quiet { 2 } else { all.len().max(1) } as f32;
            let beside = match self.lays_agents() {
                true => self.theme.size.button,
                false => self.new_width(),
            };
            let room = f32::from(window.viewport_size().width) - beside - 3. * SPACE;
            let least = least(t);
            let wide = (room / count - SPACE).clamp(least, MOST.max(least)).round();
            // Beside a lone card there are hints: as many as fit, and the card gives way to them.
            let hints = match quiet {
                true => (((room - least - SPACE) / HINT) as usize).min(3),
                false => 0,
            };
            let wide = match hints {
                0 => wide,
                n => wide.min((room - SPACE - n as f32 * HINT).max(least).floor()),
            };
            let cards = all.iter().map(|c| match low {
                true => self.draw_name(c, cx),
                false => self.draw_card(c, wide, time, cx),
            });
            (cards.collect::<Vec<_>>(), all.len(), hints)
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
            _ => "",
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
                        .debug_selector(|| "cards".into())
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap(px(SPACE))
                        .overflow_x_scroll()
                        .children(cards)
                        .when(hints > 0, |d| d.child(self.draw_how(hints))),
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
    fn draw_how(&self, count: usize) -> AnyElement {
        let t = self.theme;
        let steps = [
            (
                "plus",
                "Begin a session",
                "A branch, files and agents of its own.",
            ),
            (
                "layout",
                "Click to switch",
                "Or ⌥⌘1 to 9. The others go on.",
            ),
            ("asking", "Answer here", "Amber means an agent asks you."),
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
            .debug_selector(|| "how".into())
            .min_w(px(count as f32 * HINT))
            .h_full()
            .gap_6()
            .px_4()
            .py_3()
            .rounded(px(10.))
            .border_1()
            .border_color(t.line)
            .children(steps.into_iter().take(count).map(step))
            .into_any_element()
    }

    fn new_width(&self) -> f32 {
        (self.theme.size.text * 20.).round()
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
