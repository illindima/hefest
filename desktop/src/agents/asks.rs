//! What agents ask to be allowed, answered from Hefest: in the side panel, in the agent's tab if
//! its program does not show the question itself, and in a notification.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Global, ScrollHandle, SharedString, Stateful,
    SystemNotification, SystemNotificationAction, Window, canvas, div, point, prelude::*, px,
    relative,
};
use hefest_agents::ask::Asked;
use hefest_agents::{Answer, Asks, Host, checks, kiro};
use hefest_core::model::agent::{Request, Wish, ago, place, program};

use crate::agents::others;
use crate::base::platform::keys;
use crate::base::theme::Theme;
use crate::base::ui::{button, icon, tip};
use crate::frame::side::Section;
use crate::panes::Item;
use crate::workspace::Workspace;
use crate::workspace::picker::{Choice, Source};

/// All windows look, but not each on its own.
const FRESH: Duration = Duration::from_millis(200);

/// The questions that wait, for all windows.
struct Waiting {
    asks: Asks,
    all: Vec<(Asked, Request)>,
    at: Option<Instant>,
}

impl Global for Waiting {}

pub fn start(host: &Host, cx: &mut App) {
    cx.set_global(Waiting {
        asks: Asks::new(host.state_dir.as_deref()),
        all: Vec::new(),
        at: None,
    });
}

/// All that wait. `now`: even if they were looked at a moment ago.
pub fn look(now: bool, cx: &mut App) -> Vec<(Asked, Request)> {
    if !cx.has_global::<Waiting>() {
        return Vec::new();
    }
    let w = cx.global_mut::<Waiting>();
    if now || w.at.is_none_or(|t| t.elapsed() > FRESH) {
        w.all = w.asks.look();
        w.at = Some(Instant::now());
    }
    w.all.clone()
}

fn answer(request: &Request, answer: Answer, cx: &mut App) -> Result<(), String> {
    if !cx.has_global::<Waiting>() {
        return Err("Nothing is waiting for an answer".into());
    }
    let w = cx.global_mut::<Waiting>();
    w.asks.answer(request, answer)?;
    w.all.retain(|(_, r)| r != request);
    Ok(())
}

/// A notification about an agent. It offers to allow only what it shows in full.
pub fn notification(
    tag: String,
    name: &str,
    what: &str,
    request: Option<&Request>,
) -> SystemNotification {
    let short = request.filter(|r| r.short());
    let action = |id: String, label: &'static str| SystemNotificationAction {
        id: id.into(),
        label: label.into(),
    };
    SystemNotification {
        tag: tag.into(),
        title: match short {
            Some(r) => format!("{name} {}", r.wish.title()).into(),
            None => name.to_string().into(),
        },
        body: short.map_or(what.to_string(), |r| r.what.clone()).into(),
        actions: short.map_or(Vec::new(), |r| {
            vec![
                action(format!("allow-{}", r.id), "Allow once"),
                action(format!("deny-{}", r.id), "Deny"),
            ]
        }),
    }
}

/// A button of a notification was pressed. `false`: the agent is to be shown instead.
pub fn respond(action: &str, cx: &mut App) -> bool {
    let said = match action.split_once('-') {
        Some(("allow", id)) => Some((Answer::Allow, id)),
        Some(("deny", id)) => Some((Answer::Deny, id)),
        _ => None,
    };
    let Some((said, id)) = said else {
        return false;
    };
    let all = look(true, cx).into_iter().map(|(_, r)| r);
    // What was too long to be shown there cannot come from there.
    let request = all.into_iter().find(|r| r.id == id && r.short());
    request.is_some_and(|r| answer(&r, said, cx).is_ok())
}

impl Workspace {
    pub fn answer(&mut self, request: &Request, said: Answer, cx: &mut Context<Self>) {
        self.tried("AllowAgent");
        match answer(request, said, cx) {
            Ok(()) => {
                self.agents.answered(request);
                let text = match said {
                    Answer::Allow => "Allowed, this once",
                    Answer::Deny => "You said no: the agent is told",
                    Answer::There => "The agent asks in its terminal",
                };
                self.say(text.into(), cx);
                others::look(cx).detach();
            }
            Err(e) => self.warn(e, cx),
        }
        cx.notify();
    }

    /// Answers the agent in front.
    pub fn answer_here(&mut self, said: Answer, window: &mut Window, cx: &mut Context<Self>) {
        let front = match self.current() {
            Some(Item::Terminal(v)) => self.agents.of(v),
            _ => None,
        };
        // Allowed with a key is only what the tab shows, to its end.
        let read = front.is_some_and(|a| {
            let same = |r: &Request| *a.asked_id.borrow() == r.id;
            a.info.request.as_ref().is_some_and(same) && a.read_to_end()
        });
        match front.and_then(|a| a.info.request.clone()) {
            Some(_) if said == Answer::Allow && !read => {
                self.show_section(Section::Agents, window, cx);
                self.say("Read it to its end first, then allow it".into(), cx);
            }
            Some(request) => self.answer(&request, said, cx),
            None => self.say(
                "The agent in front asks for nothing. Those that do are in the side panel".into(),
                cx,
            ),
        }
    }

    /// What an agent wants, word for word, and the buttons to answer: in the side panel.
    pub fn draw_request(
        &self,
        id: impl Into<SharedString>,
        r: &Request,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        div()
            .id(id.into())
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(format!("It {}", r.wish.title())),
            )
            .child(words(r, t))
            .children((!r.whole).then(|| not_all(t)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when(r.whole, |d| {
                        d.child(self.answer_button(r, Answer::Allow, "", cx))
                    })
                    .child(self.answer_button(r, Answer::Deny, "", cx)),
            )
            .into_any_element()
    }

    /// The same everywhere, and always in this order: allow, deny, and what else there is.
    pub fn answer_button(
        &self,
        r: &Request,
        said: Answer,
        shortcut: &str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let r = r.clone();
        let (name, label, image) = match said {
            Answer::Allow => ("allow", "Allow once", "check"),
            Answer::Deny => ("deny", "Deny", "close"),
            Answer::There => ("there", "Ask in the terminal", "terminal"),
        };
        let main = said == Answer::Allow;
        let color = if main { t.on_accent } else { t.text };
        button(name, "", main, t)
            .debug_selector(move || name.into())
            .pl(px(7.))
            .text_color(color)
            .child(icon(image, color))
            .child(label)
            .when(!shortcut.is_empty(), |d| {
                let shortcut = div().opacity(0.7).child(keys(shortcut));
                d.child(shortcut.text_size(px(t.size.small)))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.answer(&r, said, cx);
            }))
    }

    /// Under the agent's terminal, while it waits. Its program may ask there, too. A long text
    /// scrolls, and is allowed once its end was seen.
    pub fn draw_question(
        &self,
        a: &crate::agents::Agent,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let r = a.info.request.as_ref()?;
        if a.asked_id.replace(r.id.clone()) != r.id {
            a.asked.set_offset(Default::default());
        }
        let name = program(&a.info.program).map_or(a.info.name.as_str(), |p| p.title);
        let front = matches!(self.current(), Some(Item::Terminal(v)) if *v == a.view);
        // The keys answer the agent in front.
        let shortcut = |s: &'static str| if front && width > 420. { s } else { "" };
        let (id, read) = (a.id, a.read_to_end());
        let (scroll, this) = (a.asked.clone(), cx.entity());
        let more = button("read-on", "", true, t)
            .debug_selector(|| "read-on".into())
            .pl(px(7.))
            .child(icon("down", t.on_accent))
            .child("Read on")
            .tooltip(tip("Allow it once you have seen all of it", "", t))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(a) = this.agents.get(id) {
                    let (at, page) = (a.asked.offset(), a.asked.bounds().size.height);
                    let to = (at.y - page * 0.9).max(-a.asked.max_offset().y.abs());
                    a.asked.set_offset(point(at.x, to));
                }
                cx.notify();
            }));
        let folder = a.info.folder.as_deref().map(place);
        let small = |text: String| {
            let text = div().min_w_0().truncate().child(text);
            text.text_size(px(t.size.small)).opacity(0.8)
        };
        Some(
            div()
                .id("request")
                .debug_selector(|| "request".into())
                .flex_none()
                .max_h(relative(0.7))
                .flex()
                .flex_col()
                .gap_2()
                .px_3()
                .pt_2()
                .pb_3()
                .border_t_1()
                .border_color(t.ask_line)
                .bg(t.ask)
                .text_color(t.ask_text)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .h(px(t.size.line))
                        .child(icon("asking", t.modified))
                        .child(
                            div()
                                .flex_shrink(0.)
                                .max_w(relative(0.7))
                                .truncate()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(format!("{name} {}", r.wish.title())),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .children(folder.map(|f| small(format!("in {f}")))),
                        )
                        .child(small(ago(a.info.since, hefest_sys::now())).flex_none()),
                )
                .child(
                    div()
                        .id("words")
                        .flex_shrink(1.)
                        .min_h(px(t.size.line + 14.))
                        .overflow_y_scroll()
                        .track_scroll(&a.asked)
                        .rounded_md()
                        .border_1()
                        .border_color(t.ask_line)
                        .child(words(r, t)),
                )
                // Whether its end is in view is only known once it is laid out.
                .child(
                    canvas(
                        move |_, _, cx| {
                            if to_end(&scroll) != read {
                                cx.defer(move |cx| this.update(cx, |_, cx| cx.notify()));
                            }
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .size_0(),
                )
                .children((!r.whole).then(|| not_all(t)))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .when(r.whole && read, |d| {
                            d.child(self.answer_button(r, Answer::Allow, shortcut("⌥⌘Y"), cx))
                        })
                        .when(r.whole && !read, |d| d.child(more))
                        .child(self.answer_button(r, Answer::Deny, shortcut("⌥⌘U"), cx))
                        .map(|d| match r.hidden {
                            true => d.child(self.answer_button(r, Answer::There, "", cx)),
                            false if width > 520. => {
                                d.child(small("or answer in the terminal above".into()))
                            }
                            false => d,
                        }),
                )
                .into_any_element(),
        )
    }

    // ---- tests they have to pass ---------------------------------------------------------

    /// Asks for the tests of the repository the agent in front works in, or the open one.
    pub fn ask_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = match self.current() {
            Some(Item::Terminal(v)) => self.agents.of(v),
            _ => None,
        };
        let folder = front.and_then(|a| a.info.folder.clone());
        let folder = folder.or_else(|| self.root.clone());
        let Some((folder, data)) = folder.zip(self.agents.data_dir()) else {
            return self.say("Open a folder first".into(), cx);
        };
        let Some(set) = checks::command(&checks::file(&data), &folder) else {
            let usual = checks::usual(&folder).to_string();
            return self.type_tests(folder, usual, window, cx);
        };
        let (there, command) = (folder.clone(), set.clone());
        let all = vec![
            Choice::new("edit", "Change them…", move |w, window, cx| {
                w.type_tests(there.clone(), command.clone(), window, cx);
            })
            .detail(set),
            Choice::new("close", "Done without tests", move |w, window, cx| {
                w.set_tests(&folder, "", window, cx);
            }),
        ];
        self.open_picker(
            "Tests an agent has to pass",
            Source::Choices(all),
            window,
            cx,
        );
    }

    fn type_tests(
        &mut self,
        folder: PathBuf,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_text(
            "Tests an agent has to pass, such as cargo test",
            &text,
            0..text.len(),
            "The tests an agent has to pass. They run by themselves when one that changed \
             something wants to stop, with what it wrote. While they fail, it goes on.",
            move |this, command, window, cx| this.set_tests(&folder, &command, window, cx),
            window,
            cx,
        );
    }

    fn set_tests(
        &mut self,
        folder: &std::path::Path,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.agents.data_dir() else {
            return;
        };
        if let Err(e) = checks::set(&checks::file(&data), folder, command) {
            return self.warn(format!("The tests could not be kept: {e}"), cx);
        }
        let text = match command.trim() {
            "" => "Agents are done here without tests".to_string(),
            command => format!("Agents are done here when this passes: {command}"),
        };
        self.say(text, cx);
        self.look_at_changes(cx);
        // They run what agents wrote, so only where you trust the folder.
        let own = self.folders().iter().any(|f| f == folder);
        if !command.trim().is_empty() && own && !self.trusts.yes(folder) {
            self.ask_trust(folder.to_path_buf(), window, cx);
        }
    }

    // ---- Kiro ----------------------------------------------------------------------------

    /// Asks once whether Kiro may report, when the first one starts.
    pub fn ask_about_kiro(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state_dir = self.agents.state_dir();
        if state_dir.is_some_and(|d| kiro::ask_once(&d).is_some()) {
            let then = |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                this.let_kiro_report(cx);
            };
            self.confirm(kiro::TITLE, kiro::TEXT, "Let it", then, window, cx);
        }
    }

    pub fn let_kiro_report(&mut self, cx: &mut Context<Self>) {
        let Some(file) = kiro::file() else {
            return self.warn("Hefest cannot do that for Kiro on this system".into(), cx);
        };
        match kiro::set(&file) {
            Ok(()) => self.say(
                "From its next start, Kiro tells Hefest what it does".into(),
                cx,
            ),
            Err(e) => self.warn(format!("Cannot write {}: {e}", file.display()), cx),
        }
    }
}

/// Word for word. What an edit takes out and puts in has its color.
fn words(r: &Request, t: Theme) -> impl IntoElement {
    let text = div()
        .w_full()
        .px_2()
        .py_1p5()
        .rounded_md()
        .bg(t.plate)
        .font_family(t.size.mono)
        .text_size(px(t.size.small))
        .line_height(px(t.size.line))
        .text_color(t.text);
    if r.wish != Wish::Change {
        return text.child(r.what.clone());
    }
    text.children(r.what.split('\n').map(|line| {
        let color = match line.as_bytes().first() {
            Some(b'+') => t.added,
            Some(b'-') => t.removed,
            _ => t.text,
        };
        // An empty line is as high as the others.
        let line = if line.is_empty() { " " } else { line };
        div().text_color(color).child(line.to_string())
    }))
}

fn not_all(t: Theme) -> Div {
    div()
        .flex_none()
        .text_size(px(t.size.small))
        .text_color(t.modified)
        .child("Not all of it can be shown here. Answer in the agent’s terminal.")
}

/// Whether the end of it is in view.
pub fn to_end(scroll: &ScrollHandle) -> bool {
    let high = scroll.bounds().size.height;
    high > px(0.) && scroll.offset().y <= px(1.) - scroll.max_offset().y.abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_allows_only_what_it_shows() {
        let request = |what: &str, whole| Request {
            id: "a1".into(),
            wish: Wish::Run,
            what: what.into(),
            whole,
            hidden: false,
        };
        let make = |r: Option<&Request>| notification("agent-1".into(), "Fix", "needs you", r);
        let short = request("cargo test", true);
        let n = make(Some(&short));
        assert_eq!(n.body, "cargo test");
        assert_eq!(n.title, "Fix wants to run a command");
        let ids: Vec<_> = n.actions.iter().map(|a| a.id.as_ref()).collect();
        assert_eq!(ids, ["allow-a1", "deny-a1"]);
        for r in [request(&"x".repeat(500), true), request("ls", false)] {
            let n = make(Some(&r));
            assert!(n.actions.is_empty() && n.body == "needs you", "{n:?}");
        }
        assert!(make(None).actions.is_empty());
    }
}
