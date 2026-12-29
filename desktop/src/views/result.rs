//! What the agents of a session made together, in a pane beside them: what you asked each one for,
//! whether the tests pass, which files changed and by whom, and the changes themselves. It is made
//! of what git says and what the agents report, and says so where that is not enough.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, Hsla, Pixels,
    Point, SharedString, Window, div, prelude::*, px, relative,
};
use hefest_agents::together::{Tested, Verdict, Went};
use hefest_core::AgentStatus;
use hefest_core::model::agent::{ago, repeats};
use hefest_core::model::preview::Preview;

use crate::base::sizes::EDGE;
use crate::base::theme::Theme;
use crate::base::ui::{button, empty, heat, icon, icon_button, icon_label, tip, tool_button};
use crate::views::diff::DiffView;
use crate::views::markdown::{Doc, Reads, draw_all};
use crate::views::preview::Beside;
use hefest_sys::now;

/// An agent, as the result names it.
#[derive(Clone, PartialEq)]
pub struct Named {
    pub id: u64,
    pub image: &'static str,
    pub name: String,
    pub program: String,
    pub status: AgentStatus,
    pub seen: bool,
}

#[derive(Clone, PartialEq)]
pub struct Asked {
    pub by: Named,
    pub text: String,
    pub at: u64,
}

#[derive(Clone, PartialEq)]
pub struct Changed {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    /// Empty: a command changed it, or somebody by hand.
    pub by: Vec<Named>,
}

/// What an agent that is done has to say: what it did, or found in a review.
#[derive(Clone, PartialEq)]
pub struct Remark {
    pub by: Named,
    /// Which of its answers.
    pub number: u64,
    pub text: String,
    /// It was passed on.
    pub sent: bool,
}

/// All that is shown, so that it is drawn again only when something is new.
#[derive(Clone, PartialEq)]
pub struct Facts {
    pub agents: usize,
    pub at_work: usize,
    /// Those of them that wait for a yes.
    pub asking: usize,
    pub asked: Vec<Asked>,
    pub files: Vec<Changed>,
    /// Those files are only what the agents say: git is not there, or did not answer yet.
    pub reported: bool,
    pub remarks: Vec<Remark>,
    pub verdict: Verdict,
    /// What the tests are run with.
    pub command: Option<String>,
    /// The output of those that failed is there to be passed on.
    pub said: bool,
}

impl Default for Facts {
    fn default() -> Self {
        Self {
            agents: 0,
            at_work: 0,
            asking: 0,
            asked: Vec::new(),
            files: Vec::new(),
            reported: true,
            remarks: Vec::new(),
            verdict: Verdict::None,
            command: None,
            said: false,
        }
    }
}

impl Facts {
    /// What was asked and answered.
    fn texts(&self) -> Vec<&str> {
        let asked = self.asked.iter().map(|a| a.text.as_str());
        asked
            .chain(self.remarks.iter().map(|r| r.text.as_str()))
            .collect()
    }

    /// The tests in a word or two: their mark, its color, and whether there is something to do.
    pub fn tests(&self, t: Theme) -> (&'static str, Hsla, String) {
        match self.verdict {
            _ if self.command.is_none() => ("todo", t.faint, "No tests are chosen".into()),
            Verdict::None => ("todo", t.dim, "The tests did not run yet".into()),
            Verdict::Old => (
                "todo",
                t.modified,
                "Files changed after the tests had begun".into(),
            ),
            Verdict::Is(Tested { went, .. }) => match went {
                Went::Running => ("working", t.ember, "The tests run".into()),
                Went::Passed => ("done", t.added, "The tests pass".into()),
                Went::Failed => ("error", t.removed, "The tests fail".into()),
                Went::NotTrusted => (
                    "asking",
                    t.modified,
                    "Not tested: you did not trust this folder".into(),
                ),
            },
        }
    }
}

/// `two`, `three`: easier to read in a sentence.
pub fn number(n: usize) -> String {
    let words = [
        "no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    words.get(n).map_or(n.to_string(), |w| w.to_string())
}

fn large(mut text: String) -> String {
    if let Some(first) = text.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    text
}

/// `One agent is still at work`, or that it waits for a yes, or nothing.
pub fn still(at_work: usize, asking: usize) -> Option<String> {
    let said = |n: usize, one: &str, more: &str| {
        let text = large(number(n));
        match n {
            1 => format!("{text} agent {one}"),
            _ => format!("{text} agents {more}"),
        }
    };
    match (at_work, asking) {
        (0, _) => None,
        (n, 0) => Some(said(n, "is still at work", "are still at work")),
        (_, n) => Some(said(n, "waits for your answer", "wait for your answer")),
    }
}

pub enum ResultEvent {
    /// To an agent.
    Go(u64),
    /// Runs the tests, or ends them.
    Test,
    ChooseTests,
    /// Gives what an agent said, or the output of the tests, to one that changed something.
    Pass(What, Point<Pixels>),
    Accept,
    Files,
    /// A link in what somebody wrote.
    Link(String),
    /// A changed text, as its readers see it.
    Read(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum What {
    Remark(u64),
    Failure,
}

/// A text of more letters or lines than this shows its beginning, so many lines of it.
const LONG: usize = 700;
const LINES: usize = 12;
const SHOWN: f32 = 9.;

pub struct ResultView {
    pub facts: Facts,
    /// What was asked and answered, laid out, by its text.
    docs: HashMap<String, Arc<Doc>>,
    /// The long ones that are shown to their end.
    whole: HashSet<String>,
    pub diff: Entity<DiffView>,
    theme: Theme,
}

impl EventEmitter<ResultEvent> for ResultView {}

impl Focusable for ResultView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.diff.focus_handle(cx)
    }
}

impl ResultView {
    pub fn new(facts: Facts, diff: Entity<DiffView>, theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            facts: Facts::default(),
            docs: HashMap::new(),
            whole: HashSet::new(),
            diff,
            theme,
        };
        view.show(facts, cx);
        view
    }

    /// How many texts are.
    #[cfg(test)]
    pub fn laid_out(&self) -> usize {
        self.docs.len()
    }

    pub fn show(&mut self, facts: Facts, cx: &mut Context<Self>) {
        self.facts = facts;
        let texts = self.facts.texts();
        self.docs.retain(|k, _| texts.contains(&k.as_str()));
        self.whole.retain(|k| texts.contains(&k.as_str()));
        let known =
            |t: &&str| self.docs.contains_key(*t) || t.len() > hefest_preview::markdown::MOST;
        let new = texts.into_iter().filter(|t| !known(t)).map(str::to_string);
        let new: Vec<String> = new.collect();
        cx.notify();
        if new.is_empty() {
            return;
        }
        // Coloring their code takes a while.
        let read = cx.background_executor().spawn(async move {
            let each = new.into_iter().map(|t| (Arc::new(Doc::new(&t)), t));
            each.collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.docs.extend(read.into_iter().map(|(doc, t)| (t, doc)));
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_theme(&mut self, t: Theme, cx: &mut Context<Self>) {
        self.theme = t;
        self.diff.update(cx, |d, cx| d.set_theme(t, cx));
        cx.notify();
    }

    fn small(&self) -> Div {
        let t = self.theme;
        div()
            .text_size(px(t.size.small))
            .line_height(px(t.size.line))
    }

    /// Who it was, to go there.
    fn draw_named(&self, n: &Named, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let id = n.id;
        self.small()
            .id(("by", at * 1000 + id as usize % 1000))
            .flex()
            .flex_shrink_1()
            .min_w_0()
            .max_w(px(200.))
            .items_center()
            .gap_1p5()
            .px_1p5()
            .rounded(px(4.))
            .text_color(t.dim)
            .hover(|d| d.bg(t.hover).text_color(t.text))
            .when(n.status == AgentStatus::Working, |d| {
                d.child(heat(n.status, n.seen, t))
            })
            .child(icon(n.image, t.dim))
            .child(div().min_w_0().truncate().child(n.name.clone()))
            .tooltip(tip("Go to this agent", "", t))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(ResultEvent::Go(id));
            }))
            .into_any_element()
    }

    fn draw_asked(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.theme;
        let asked = self.facts.asked.clone();
        if asked.is_empty() {
            return None;
        }
        let time = now();
        let one = |(i, a): (usize, &Asked)| {
            let again = repeats(&a.by.name, &a.text);
            let when = self
                .small()
                .flex_none()
                .text_color(t.faint)
                .child(ago(a.at, time));
            if again {
                let id = a.by.id;
                let who = div()
                    .id(("asked", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(t.size.line + 2.))
                    .child(icon(a.by.image, t.dim))
                    .tooltip(tip(format!("Go to this {}", a.by.program), "", t))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ResultEvent::Go(id))));
                let text = self.draw_text(&a.text, i, cx);
                return div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(who)
                    .child(div().flex_1().min_w_0().child(text))
                    .child(when);
            }
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        // Its own padding is what the text below it has not.
                        .ml(px(-6.))
                        .child(self.draw_named(&a.by, 900 + i, cx))
                        .child(when),
                )
                .child(self.draw_text(&a.text, i, cx))
        };
        let rows: Vec<_> = asked.iter().enumerate().map(one).collect();
        Some(card("You asked", t).children(rows))
    }

    /// One thing that is known: its mark, what it is, and what can be done about it.
    fn fact(&self, image: &'static str, color: Hsla, text: impl Into<SharedString>) -> Div {
        let t = self.theme;
        div()
            .flex()
            .items_center()
            .gap_2()
            .min_h(px(t.size.row))
            .child(icon(image, color))
            .child(div().flex_1().min_w_0().truncate().child(text.into()))
    }

    fn draw_tests(&self, cx: &mut Context<Self>) -> AnyElement {
        let (t, f) = (self.theme, &self.facts);
        let (image, color, text) = f.tests(t);
        let since = match f.verdict {
            Verdict::Is(Tested { since, went }) if went != Went::Running => Some(ago(since, now())),
            _ => None,
        };
        let running = matches!(f.verdict, Verdict::Is(x) if x.went == Went::Running);
        let failed = matches!(f.verdict, Verdict::Is(x) if x.went == Went::Failed);
        let row = self.fact(image, color, text).children(since.map(|s| {
            self.small()
                .flex_none()
                .text_color(t.faint)
                .child(s.to_string())
        }));
        let row = match &f.command {
            None => row.child(
                button("choose-tests", "Choose…", false, t)
                    .debug_selector(|| "result-choose".into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ResultEvent::ChooseTests))),
            ),
            Some(command) => row
                .when(failed && f.said, |d| {
                    d.child(
                        button("pass-failure", "Give it to…", false, t)
                            .tooltip(tip("The end of the output, into an agent's prompt", "", t))
                            .on_click(cx.listener(|_, e: &gpui::ClickEvent, _, cx| {
                                cx.emit(ResultEvent::Pass(What::Failure, e.position()));
                            })),
                    )
                })
                .child(
                    tool_button("test", if running { "stop" } else { "play" }, t)
                        .debug_selector(|| "result-test".into())
                        .tooltip(tip(
                            match running {
                                true => format!("Stop {command}"),
                                false => format!("Run {command}"),
                            },
                            "",
                            t,
                        ))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ResultEvent::Test))),
                ),
        };
        // They may see half of what somebody writes at this moment.
        let doubt = still(f.at_work, f.asking).filter(|_| {
            matches!(f.verdict, Verdict::Is(x) if matches!(x.went, Went::Passed | Went::Failed))
        });
        div()
            .child(row)
            .children(doubt.map(|d| {
                self.small()
                    .pl(px(26.))
                    .text_color(t.faint)
                    .child(format!("{d}, so this may change"))
            }))
            .into_any_element()
    }

    /// What somebody wrote, laid out. A long one shows its beginning until it is asked for.
    fn draw_text(&mut self, text: &str, name: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let long = text.chars().count() > LONG || text.lines().count() > LINES;
        let whole = !long || self.whole.contains(text);
        let body = match self.docs.get(text).cloned() {
            Some(doc) => draw_all(self, &doc, name, t, cx),
            // Reading it takes a moment.
            None => div()
                .line_height(px(t.size.line + 2.))
                .child(text.to_string()),
        };
        let clear = t.plate.opacity(0.);
        let shown = div().relative().child(body).when(!whole, |d| {
            d.max_h(px(t.size.line * SHOWN)).overflow_hidden().child(
                // It fades: there is more.
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(t.size.line * 2.))
                    .bg(gpui::linear_gradient(
                        180.,
                        gpui::linear_color_stop(clear, 0.),
                        gpui::linear_color_stop(t.plate, 1.),
                    )),
            )
        });
        let key = text.to_string();
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(shown.w_full())
            .when(long, |d| {
                let name = if whole { "Show less" } else { "Show all" };
                d.child(
                    self.small()
                        .id(("whole", self.docs_name(text)))
                        .debug_selector(|| "result-whole".into())
                        .px_1p5()
                        .ml(px(-6.))
                        .rounded(px(4.))
                        .text_color(t.steel)
                        .hover(|d| d.bg(t.hover))
                        .child(name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.whole.remove(&key) {
                                this.whole.insert(key.clone());
                            }
                            cx.notify();
                        })),
                )
            })
            .into_any_element()
    }

    fn docs_name(&self, text: &str) -> usize {
        let all = self.facts.texts();
        all.iter().position(|t| *t == text).unwrap_or(0)
    }

    fn draw_remarks(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.theme;
        let remarks = self.facts.remarks.clone();
        if remarks.is_empty() {
            return None;
        }
        let others = self.facts.agents > 1;
        let one = |(i, r): (usize, &Remark)| {
            let id = r.by.id;
            let name = if r.sent { "Passed on" } else { "Give it to…" };
            let pass = others.then(|| {
                button(("pass", id as usize), name, false, t)
                    .debug_selector(|| "result-pass".into())
                    .when(r.sent, |d| d.text_color(t.faint))
                    .tooltip(tip("All of it, into an agent's prompt", "", t))
                    .on_click(cx.listener(move |_, e: &gpui::ClickEvent, _, cx| {
                        cx.emit(ResultEvent::Pass(What::Remark(id), e.position()));
                    }))
            });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .when(i > 0, |d| d.pt_3().border_t_1().border_color(t.line))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .ml(px(-6.))
                        .child(self.draw_named(&r.by, 800 + i, cx))
                        .children(pass),
                )
                .child(self.draw_text(&r.text, 100 + i, cx))
        };
        let rows: Vec<_> = remarks.iter().enumerate().map(one).collect();
        Some(card("They answered", t).children(rows))
    }

    fn draw_file(&self, i: usize, f: &Changed, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let (image, color) = t.file(&f.path);
        let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
        let path = f.path.clone();
        let by: Vec<_> =
            f.by.iter()
                .take(2)
                .map(|n| self.draw_named(n, i, cx))
                .collect();
        let more = f.by.len().saturating_sub(2);
        div()
            .id(("file", i))
            .debug_selector(|| format!("result-file-{i}"))
            .flex()
            .items_center()
            .gap_2()
            .h(px(t.size.row))
            .mx(px(-6.))
            .px(px(6.))
            .rounded(px(5.))
            .hover(|d| d.bg(t.hover))
            .child(icon(image, color))
            .child(div().min_w(px(60.)).truncate().child(name))
            .children(counts(f.added, f.removed, t))
            .child(div().flex_1())
            .when(Preview::of(path.as_ref()) == Some(Preview::Markdown), |d| {
                let path = path.clone();
                d.child(
                    icon_button(("read", i), "eye", t)
                        .debug_selector(|| format!("result-read-{i}"))
                        .tooltip(tip("Read it laid out", "", t))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(ResultEvent::Read(path.clone()));
                        })),
                )
            })
            .children(by)
            .when(more > 0, |d| {
                d.child(self.small().text_color(t.faint).child(format!("+{more}")))
            })
            .when(f.by.is_empty(), |d| {
                d.child(
                    self.small()
                        .flex_shrink_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.faint)
                        .child("By hand or a command"),
                )
            })
            .tooltip(tip(path.clone(), "", t))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.diff.update(cx, |d, cx| d.go_to_file(&path, cx));
            }))
            .into_any_element()
    }

    fn draw_end(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (t, f) = (self.theme, &self.facts);
        let ready = f.at_work == 0 && !f.files.is_empty();
        // Between two buttons there is room for a few words.
        let about = match (f.at_work, f.asking, f.files.len()) {
            (0, _, 0) => "Nothing changed yet".into(),
            (0, ..) => "Everyone is done".into(),
            (_, 1, _) => "One waits for you".into(),
            (_, n, _) if n > 0 => format!("{} wait for you", large(number(n))),
            (n, ..) => format!("{} still at work", large(number(n))),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .h(px(t.size.head + 6.))
            .px(px(EDGE))
            .border_t_1()
            .border_color(t.line)
            .when(!f.files.is_empty() && !f.reported, |d| {
                let color = if ready { t.on_accent } else { t.dim };
                d.child(
                    button("accept", "", ready, t)
                        .debug_selector(|| "result-accept".into())
                        .pl(px(7.))
                        .child(icon("check", color))
                        .child("Accept…")
                        .tooltip(tip("Stage all of it, and write what it was", "", t))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ResultEvent::Accept))),
                )
            })
            .child(
                self.small()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.dim)
                    .child(about),
            )
            .child(
                icon_label("its-files", "folder", "Its files", t)
                    .debug_selector(|| "result-files".into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ResultEvent::Files))),
            )
    }
}

/// A titled group with an edge around it.
fn card(title: &'static str, t: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_3()
        .p_3()
        .rounded(px(10.))
        .border_1()
        .border_color(t.edge)
        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
}

impl Reads for ResultView {
    /// Nothing is fetched because an agent wrote it down.
    fn picture(&mut self, _: &str, _: Option<u32>, _: &mut Context<Self>) -> Beside {
        Beside::Missing
    }

    fn follow(&mut self, to: &str, cx: &mut Context<Self>) {
        cx.emit(ResultEvent::Link(to.to_string()));
    }
}

/// `+31 −4`, without what is nothing.
pub fn counts(added: usize, removed: usize, t: Theme) -> Vec<AnyElement> {
    let one = |sign: &str, n: usize, color| {
        let part = div()
            .flex_none()
            .text_size(px(t.size.small))
            .text_color(color)
            .child(format!("{sign}{n}"));
        (n > 0).then(|| part.into_any_element())
    };
    let all = [one("+", added, t.added), one("−", removed, t.removed)];
    all.into_iter().flatten().collect()
}

impl Render for ResultView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let none = self.facts.files.is_empty();
        let files = self.facts.files.clone();
        let files: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(i, f)| self.draw_file(i, f, cx))
            .collect();
        let (asked, remarks) = (self.draw_asked(cx), self.draw_remarks(cx));
        let top = div()
            .id("result-top")
            .flex()
            .flex_col()
            .flex_none()
            .gap_3()
            .px(px(EDGE))
            .py_3()
            .overflow_y_scroll()
            // The changes have the larger part, once there are some.
            .map(|d| match none {
                true => d.flex_1().min_h_0(),
                false => d.max_h(relative(0.55)),
            })
            .child(
                // Side by side where there is room for both.
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .items_start()
                    .gap_3()
                    .children(asked.map(|d| d.flex_1().flex_basis(px(300.)).min_w_0()))
                    .children(remarks.map(|d| d.flex_1().flex_basis(px(420.)).min_w_0())),
            )
            .child(self.draw_tests(cx))
            .when(!none, |d| d.child(div().children(files)))
            .when(none, |d| {
                d.child(
                    empty(
                        "What the agents change here is listed with who changed it, and shown below \
                         line by line.",
                        t,
                    )
                    .px_0(),
                )
            });
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.plate)
            .text_size(px(t.size.text))
            .child(top)
            .when(!none, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .border_t_1()
                        .border_color(t.line)
                        .child(self.diff.clone()),
                )
            })
            .child(self.draw_end(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_words_while_they_are_small() {
        assert_eq!([number(3), number(12)], ["three", "12"]);
        assert_eq!(still(0, 0), None);
        let said = |n, asking| still(n, asking).unwrap();
        assert_eq!(said(1, 0), "One agent is still at work");
        assert_eq!(said(2, 0), "Two agents are still at work");
        assert_eq!(said(2, 1), "One agent waits for your answer");
        assert_eq!(said(2, 2), "Two agents wait for your answer");
    }

    #[test]
    fn the_tests_are_told_in_words() {
        let t = Theme::dark();
        let mut f = Facts {
            command: Some("cargo test".into()),
            verdict: Verdict::Old,
            ..Facts::default()
        };
        assert!(f.tests(t).2.starts_with("Files changed after"));
        f.verdict = Verdict::Is(Tested {
            went: Went::Passed,
            since: 1,
        });
        assert_eq!(f.tests(t).2, "The tests pass");
        f.command = None;
        assert_eq!(f.tests(t).2, "No tests are chosen");
    }
}
