//! What the agents of a session made together, in a pane beside them: what you asked each one for,
//! whether the tests pass, which files changed and by whom, and the changes themselves. It is made
//! of what git says and what the agents report, and says so where that is not enough.

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, Hsla, Pixels,
    Point, SharedString, Window, div, prelude::*, px, relative,
};
use hefest_agents::together::{Tested, Verdict, Went};
use hefest_core::AgentStatus;
use hefest_core::model::agent::ago;

use crate::base::sizes::EDGE;
use crate::base::theme::Theme;
use crate::base::ui::{button, empty, heat, icon, icon_label, tip, tool_button};
use crate::views::diff_view::DiffView;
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

/// What an agent that changed nothing has to say, such as after a review.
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

/// `1 agent is still at work`, or nothing.
pub fn still(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("One agent is still at work".into()),
        n => {
            let mut text = number(n);
            if let Some(first) = text.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            Some(format!("{text} agents are still at work"))
        }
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
}

#[derive(Clone, Copy, PartialEq)]
pub enum What {
    Remark(u64),
    Failure,
}

pub struct ResultView {
    pub facts: Facts,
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
    pub fn new(facts: Facts, diff: Entity<DiffView>, theme: Theme) -> Self {
        Self { facts, diff, theme }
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

    fn draw_asked(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        if self.facts.asked.is_empty() {
            return None;
        }
        let time = now();
        let one = |(i, a): (usize, &Asked)| {
            // An agent without a name of its own is called by what it was asked: once is enough.
            let again = a.text.starts_with(a.by.name.trim_end_matches('…'));
            let mut by = a.by.clone();
            if again {
                by.name = by.program.clone();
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
                        .child(self.draw_named(&by, 900 + i, cx))
                        .child(
                            self.small()
                                .flex_none()
                                .text_color(t.faint)
                                .child(ago(a.at, time)),
                        ),
                )
                .child(
                    div()
                        .line_height(px(t.size.line + 2.))
                        .line_clamp(3)
                        .text_color(t.text)
                        .child(a.text.clone()),
                )
        };
        let rows: Vec<_> = self.facts.asked.iter().enumerate().map(one).collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(t.edge)
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("You asked"),
                )
                .children(rows)
                .into_any_element(),
        )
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
        let doubt = still(f.at_work).filter(|_| {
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

    fn draw_remark(&self, r: &Remark, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let id = r.by.id;
        let others = self.facts.agents > 1;
        div()
            .flex()
            .gap_2()
            .py_1()
            .child(icon("comment", t.dim))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .ml(px(-6.))
                            .flex()
                            .child(self.draw_named(&r.by, 800, cx)),
                    )
                    .child(
                        div()
                            .line_height(px(t.size.line + 2.))
                            .line_clamp(4)
                            .child(r.text.clone()),
                    ),
            )
            .when(others, |d| {
                let name = if r.sent { "Passed on" } else { "Give it to…" };
                d.child(
                    button(("pass", id as usize), name, false, t)
                        .debug_selector(|| "result-pass".into())
                        .when(r.sent, |d| d.text_color(t.faint))
                        .tooltip(tip("All of it, into an agent's prompt", "", t))
                        .on_click(cx.listener(move |_, e: &gpui::ClickEvent, _, cx| {
                            cx.emit(ResultEvent::Pass(What::Remark(id), e.position()));
                        })),
                )
            })
            .into_any_element()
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
        let about = still(f.at_work).unwrap_or_else(|| match f.files.len() {
            0 => "Nothing has changed yet".into(),
            _ => "Everyone is done".into(),
        });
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
        let remarks = self.facts.remarks.clone();
        let remarks: Vec<_> = remarks.iter().map(|r| self.draw_remark(r, cx)).collect();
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
            .children(self.draw_asked(cx))
            .child(div().child(self.draw_tests(cx)).children(remarks))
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
        assert_eq!(still(0), None);
        assert_eq!(still(1).as_deref(), Some("One agent is still at work"));
        assert_eq!(still(2).as_deref(), Some("Two agents are still at work"));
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
