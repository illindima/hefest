//! What agents ask to be allowed, answered from Hefest: in the side panel, in the agent's tab if
//! its program does not show the question itself, and in a notification.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Global, SharedString, SystemNotification, SystemNotificationAction,
    Window, div, prelude::*, px, relative,
};
use hefest_agents::ask::Asked;
use hefest_agents::{Answer, Asks, Host, checks, kiro};
use hefest_core::model::agent::{Request, program};

use crate::others;
use crate::panes::Item;
use crate::picker::{Choice, Source};
use crate::side::Section;
use crate::theme::Theme;
use crate::ui::button;
use crate::workspace::Workspace;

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
            Some(_) => format!("{name} asks to do this").into(),
            None => name.to_string().into(),
        },
        body: short.map_or(what.to_string(), |r| r.what.clone()).into(),
        actions: short.map_or(Vec::new(), |r| {
            vec![
                action(format!("allow-{}", r.id), "Allow Once"),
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
            let (at, high) = (a.asked.offset().y, a.asked.bounds().size.height);
            let end = -a.asked.max_offset().y.abs();
            a.info.request.as_ref().is_some_and(|r| r.hidden) && high > px(0.) && at <= end + px(1.)
        });
        match front.and_then(|a| a.info.request.clone()) {
            Some(_) if said == Answer::Allow && !read => {
                self.show_section(Section::Agents, window, cx);
                self.say(
                    "Read it to its end first. The button to allow it is there".into(),
                    cx,
                );
            }
            Some(request) => self.answer(&request, said, cx),
            None => self.say(
                "The agent in front asks for nothing. Those that do are in the side panel".into(),
                cx,
            ),
        }
    }

    /// What an agent wants, word for word, and the buttons to answer. `tab`: in its own tab.
    pub fn draw_request(
        &self,
        id: impl Into<SharedString>,
        r: &Request,
        tab: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let id = id.into();
        let press = |name: &'static str, label: String, main: bool, said: Answer| {
            let r = r.clone();
            button(name, label, main, t)
                .debug_selector(move || name.into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.answer(&r, said, cx);
                }))
        };
        div()
            .id(id)
            .flex()
            .flex_col()
            .gap_2()
            .child(words(r, t))
            .when(!r.whole, |d| {
                d.child(
                    div()
                        .text_size(px(t.size.small))
                        .text_color(t.modified)
                        .child("Not all of it can be shown here. Answer in the agent’s terminal."),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when(r.whole, |d| {
                        d.child(press("allow", "Allow once".into(), true, Answer::Allow))
                    })
                    .child(press("deny", "Deny".into(), false, Answer::Deny))
                    .when(tab, |d| {
                        d.child(press(
                            "there",
                            "Ask in the terminal".into(),
                            false,
                            Answer::There,
                        ))
                    }),
            )
            .into_any_element()
    }

    /// The same over the end of the agent's tab: its program waits for Hefest there.
    pub fn draw_hidden_request(&self, a: &crate::agents::Agent, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(r) = a.info.request.as_ref().filter(|r| r.hidden) else {
            return div().into_any_element();
        };
        let name = program(&a.info.program).map_or(a.info.name.as_str(), |p| p.title);
        div()
            .id("request")
            .absolute()
            .left(px(8.))
            .right(px(8.))
            .bottom(px(8.))
            .max_h(relative(0.9))
            .overflow_y_scroll()
            .track_scroll(&a.asked)
            .occlude()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(t.edge)
            .bg(t.popup)
            .child(div().child(format!("{name} wants to do this")))
            .child(self.draw_request("hidden", r, true, cx))
            .into_any_element()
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
            self.confirm(kiro::TITLE, kiro::TEXT, "Let It", then, window, cx);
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

fn words(r: &Request, t: Theme) -> impl IntoElement {
    div()
        .w_full()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(t.hover)
        .font_family(t.size.mono)
        .text_size(px(t.size.small))
        .text_color(t.text)
        .child(r.what.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_allows_only_what_it_shows() {
        let request = |what: &str, whole| Request {
            id: "a1".into(),
            what: what.into(),
            whole,
            hidden: false,
        };
        let make = |r: Option<&Request>| notification("agent-1".into(), "Fix", "needs you", r);
        let short = request("cargo test", true);
        let n = make(Some(&short));
        assert_eq!(n.body, "cargo test");
        let ids: Vec<_> = n.actions.iter().map(|a| a.id.as_ref()).collect();
        assert_eq!(ids, ["allow-a1", "deny-a1"]);
        for r in [request(&"x".repeat(500), true), request("ls", false)] {
            let n = make(Some(&r));
            assert!(n.actions.is_empty() && n.body == "needs you", "{n:?}");
        }
        assert!(make(None).actions.is_empty());
    }
}
