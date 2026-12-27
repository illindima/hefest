//! The frame for several agents on one task. It is the one with the shelf (`frame_shelf`), and
//! each agent of the session in front has a pane of its own, with its real terminal. Above them is
//! what they work on and what is for all of them; beside them what they made (`result`), or, where
//! that is closed, one line of it below.

use gpui::{AnyElement, Context, Window, div, prelude::*, px};
use hefest_core::config::desktop::AppLayout;
use hefest_core::{AgentStatus, Axis, PaneId};

use crate::base::sizes::EDGE;
use crate::base::ui::{button, icon, icon_label, tip};
use crate::panes::{Item, is_main};
use crate::views::result::{What, counts, number};
use crate::workspace::Workspace;

/// A pane is not split into parts smaller than these: an agent needs so much for its lines.
const WIDE: f32 = 430.;
const NARROW: f32 = 300.;
const HIGH: f32 = 190.;
/// The same for a file, a search or the result.
const READ: f32 = 480.;
const READ_HIGH: f32 = 320.;
/// Files named in the line below.
const NAMED: usize = 3;

impl Workspace {
    /// The agents have a pane each, and their result one, too.
    pub fn lays_agents(&self) -> bool {
        self.config.desktop.layout == AppLayout::Crew
    }

    // ---- a pane for each -----------------------------------------------------------------

    /// Where the next agent goes. The largest pane with an agent is shared, the way that leaves
    /// both the longer lines; without room for one more, it is a tab there.
    pub fn own_pane(&mut self) -> PaneId {
        let leaves: Vec<PaneId> = self
            .tree
            .leaves()
            .into_iter()
            .filter(|p| is_main(*p))
            .collect();
        let empty = |id: &&PaneId| self.groups.get(id).is_some_and(|g| g.items.is_empty());
        let here = [self.focused];
        if let Some(id) = here
            .iter()
            .chain(&leaves)
            .filter(|p| is_main(**p))
            .find(empty)
        {
            return *id;
        }
        let agents: Vec<PaneId> = leaves
            .iter()
            .copied()
            .filter(|id| self.only_agents(*id))
            .collect();
        let area = |id: &PaneId| {
            let (w, h) = self.size_of(*id);
            w * h
        };
        // Of several as large, the first one read.
        let largest = agents
            .into_iter()
            .reduce(|a, b| if area(&b) > area(&a) * 1.02 { b } else { a });
        let Some(largest) = largest else {
            let result = self.result_pane();
            let files = leaves.into_iter().find(|id| Some(*id) != result);
            let new = self.new_pane();
            match files {
                // The agents get the larger part.
                Some(files) => {
                    self.tree.split(files, Axis::Horizontal, new);
                    self.tree.set_ratio_of(files, 0.4);
                }
                // Beside the result, on its left as always.
                None => self.keeping_side(|w| w.tree.wrap(new, Axis::Horizontal, 0.64, true)),
            }
            return new;
        };
        let (w, h) = self.size_of(largest);
        let axis = match () {
            () if w >= 2. * WIDE && w >= h => Axis::Horizontal,
            () if h >= 2. * HIGH => Axis::Vertical,
            () if w >= 2. * NARROW => Axis::Horizontal,
            () => return largest,
        };
        let new = self.new_pane();
        self.tree.split(largest, axis, new);
        self.zoomed = false;
        new
    }

    /// A pane beside the result, or the one it is in if that is too small to be shared.
    pub fn beside_result(&mut self, result: PaneId) -> PaneId {
        let (w, h) = self.size_of(result);
        let axis = match () {
            () if w >= 2. * READ && w >= h => Axis::Horizontal,
            () if h >= 2. * READ_HIGH => Axis::Vertical,
            () => return result,
        };
        let new = self.new_pane();
        self.tree.split(result, axis, new);
        self.zoomed = false;
        new
    }

    /// Agents that are tabs of one pane get one each.
    pub fn spread_agents(&mut self) {
        for pane in self.tree.leaves() {
            let Some(g) = self.groups.get(&pane).filter(|_| is_main(pane)) else {
                continue;
            };
            let front = g.current().cloned();
            let agent = |i: &&Item| matches!(i, Item::Terminal(v) if self.agents.of(v).is_some());
            let mut agents: Vec<Item> = g.items.iter().filter(agent).cloned().collect();
            // One stays, if there is nothing else.
            if agents.len() == g.items.len() {
                let stays = agents.iter().position(|i| Some(i) == front.as_ref());
                if !agents.is_empty() {
                    agents.remove(stays.unwrap_or(0));
                }
            }
            for item in agents {
                self.take(&item);
                let to = self.own_pane();
                if let Some(g) = self.groups.get_mut(&to) {
                    g.items.push(item);
                }
            }
        }
    }

    // ---- to all of them ------------------------------------------------------------------

    /// `all three`
    fn all_of(n: usize) -> String {
        match n {
            0 | 1 => "it".into(),
            2 => "both".into(),
            n => format!("all {}", number(n)),
        }
    }

    pub fn write_to_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.team().len();
        if n == 0 {
            return self.say("No agent works here yet".into(), cx);
        }
        self.ask_text(
            format!("Write to {}", Self::all_of(n)),
            "",
            0..0,
            "Those that are ready get it at once. One at work, or with something in its prompt, \
             finds it there for you to send. One that asks you something gets nothing before you \
             answered.",
            |this, text, _, cx| this.tell_all(&text, cx),
            window,
            cx,
        );
    }

    /// Return is only pressed where nothing can be asked at that moment: there it would be a yes.
    pub fn tell_all(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let (mut send, mut add, mut asks) = (Vec::new(), Vec::new(), Vec::new());
        for a in self.team() {
            let named = (a.id, a.info.name.clone());
            match a.info.status {
                _ if a.starts_later(cx) => {}
                AgentStatus::NeedsYou => asks.push(named),
                _ if a.rests() && a.view.read(cx).prompt_is_empty() => send.push(named),
                _ => add.push(named),
            }
        }
        for (id, _) in send.iter().chain(&add) {
            self.type_to(*id, text, cx);
        }
        self.enter_later(send.iter().map(|(id, _)| *id).collect(), cx);
        let names = |all: &[(u64, String)]| {
            let all: Vec<String> = all.iter().map(|(_, n)| format!("“{n}”")).collect();
            all.join(", ")
        };
        let mut said = Vec::new();
        if !send.is_empty() {
            said.push(format!("Sent to {}", names(&send)));
        }
        if !add.is_empty() {
            said.push(format!("In the prompt of {}, to send there", names(&add)));
        }
        if !asks.is_empty() {
            said.push(format!("Not to {}: answer first", names(&asks)));
        }
        self.say(said.join(". "), cx);
    }

    // ---- drawing -------------------------------------------------------------------------

    /// How high what this frame adds above the panes is.
    pub fn above_panes(&self) -> f32 {
        match self.lays_agents() && self.root.is_some() {
            true => self.theme.size.head + 4.,
            false => 0.,
        }
    }

    /// How high the line with the result is: there while the result itself is not.
    pub fn result_line(&self) -> f32 {
        let any = self.together.facts.agents > 0;
        // A spec says itself how far its work is.
        match self.lays_agents() && any && !self.result_shown() && !self.spec_shown() {
            true => self.theme.size.head,
            false => 0.,
        }
    }

    /// What the agents in front work on, and what is for all of them.
    pub fn draw_task(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        if self.above_panes() == 0. {
            return None;
        }
        let team = self.team();
        let n = team.len();
        let folder = self.project().unwrap_or_default();
        let who = match n {
            0 => "no agent in it yet".to_string(),
            1 => "one agent in it".to_string(),
            n => format!("{} agents in it", number(n)),
        };
        let about = match self.linked {
            true => format!("a worktree of its own, {who}"),
            false => format!("the folder {folder} itself, {who}"),
        };
        let first = team.iter().min_by_key(|a| match a.info.status {
            AgentStatus::NeedsYou => 0,
            AgentStatus::Working => 1,
            AgentStatus::Done if !a.info.seen => 2,
            _ => 3,
        });
        let mark = match first {
            Some(a) => a.mark(t),
            None => icon("folder", t.dim).into_any_element(),
        };
        let rename = cx.listener(|this, e: &gpui::ClickEvent, window, cx| {
            if e.click_count() == 2 {
                this.rename_session(window, cx);
            }
        });
        let label = match self.roomy() {
            true => format!("Write to {}", Self::all_of(n)),
            false => "Write".into(),
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .h(px(self.above_panes()))
                .pl(px(EDGE))
                .pr_2()
                .border_b_1()
                .border_color(t.line)
                .child(mark)
                .child(
                    div()
                        .id("task")
                        .debug_selector(|| "task".into())
                        .min_w_0()
                        .truncate()
                        .text_size(px(t.size.title))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(self.session_name())
                        .tooltip(tip("Click twice to give it another name", "", t))
                        .on_click(rename),
                )
                .child(
                    div()
                        .flex()
                        .flex_shrink_1()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .pl_2()
                        .text_color(t.dim)
                        .child(icon("branch", t.faint))
                        .child(div().min_w_0().truncate().child(about)),
                )
                .child(div().flex_1())
                .child(
                    icon_label("new-spec", "file-text", "New spec", t)
                        .debug_selector(|| "new-spec".into())
                        .tooltip(tip("Have one page written before anything is built", "", t))
                        .on_click(cx.listener(|this, _, window, cx| this.new_spec(window, cx))),
                )
                .when(n > 1, |d| {
                    d.child(
                        icon_label("write-all", "edit", label, t)
                            .debug_selector(|| "write-all".into())
                            .tooltip(tip("The same words to every agent here", "", t))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.write_to_all(window, cx);
                            })),
                    )
                })
                .child(
                    icon_label("add-agent", "plus", "Add an agent", t)
                        .debug_selector(|| "add-agent".into())
                        .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                            let choices = this.agent_choices();
                            this.open_menu(e.position(), choices, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    /// The result while it has no pane.
    pub fn draw_result_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        if self.result_line() == 0. {
            return None;
        }
        let f = &self.together.facts;
        let (image, color, text) = f.tests(t);
        let named = if self.roomy() { NAMED } else { 0 };
        let files = f.files.iter().take(named).map(|c| {
            let (image, color) = t.file(&c.path);
            let name = c.path.rsplit('/').next().unwrap_or(&c.path).to_string();
            div()
                .flex()
                .flex_shrink_1()
                .min_w_0()
                .items_center()
                .gap_1p5()
                .child(icon(image, color))
                .child(div().min_w_0().truncate().child(name))
                .children(counts(c.added, c.removed, t))
        });
        let more = f.files.len().saturating_sub(named);
        let remarks: Vec<_> = f.remarks.iter().filter(|r| !r.sent).collect();
        let about = match f.files.len() {
            0 => "Nothing has changed yet".to_string(),
            1 if named == 0 => "1 file changed".to_string(),
            n if named == 0 => format!("{n} files changed"),
            _ if more == 1 => "and 1 more file".to_string(),
            _ => format!("and {more} more files"),
        };
        let first = remarks.first().map(|r| r.by.id);
        Some(
            div()
                .debug_selector(|| "result-line".into())
                .flex()
                .flex_none()
                .items_center()
                .gap_4()
                .h(px(self.result_line()))
                .pl(px(EDGE))
                .pr_2()
                .border_t_1()
                .border_color(t.line)
                .child(
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(if f.at_work > 0 {
                            "Result so far"
                        } else {
                            "Result"
                        }),
                )
                .children(files)
                .when(more > 0 || f.files.is_empty(), |d| {
                    d.child(div().flex_none().text_color(t.dim).child(about))
                })
                .when(f.command.is_some(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_shrink_1()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(icon(image, color))
                            .child(div().min_w_0().truncate().child(text)),
                    )
                })
                .child(div().flex_1())
                .when_some(first, |d, id| {
                    let text = match remarks.len() {
                        1 => "1 remark: give it to…".to_string(),
                        n => format!("{n} remarks: give the first to…"),
                    };
                    d.child(
                        icon_label("line-pass", "comment", text, t).on_click(cx.listener(
                            move |this, e: &gpui::ClickEvent, _, cx| {
                                this.pass_on(What::Remark(id), e.position(), cx);
                            },
                        )),
                    )
                })
                .child(
                    icon_label("show-result", "up", "Show the result", t)
                        .debug_selector(|| "show-result".into())
                        .on_click(cx.listener(|this, _, window, cx| this.open_result(window, cx))),
                )
                .into_any_element(),
        )
    }

    /// Where work begins, in the title bar: the cards need the room below.
    pub fn new_session_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        button("new-session", "", true, t)
            .debug_selector(|| "new-session".into())
            .h(px(t.size.bar_button))
            .pl(px(7.))
            .child(icon("plus", t.on_accent))
            .when(self.roomy(), |d| d.child("New session"))
            .tooltip(tip(
                "Begin something else, in a worktree of its own",
                "⌥⌘K",
                t,
            ))
            .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx)))
    }
}
