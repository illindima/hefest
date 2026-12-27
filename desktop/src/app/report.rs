//! “Report a Problem”: what somebody writes, beside all that would be sent with it.

use gpui::{
    AnyElement, App, Context, Entity, Focusable as _, Subscription, Window, div, prelude::*, px,
};
use hefest_update::report::{self, Report};

use crate::app::updates::VERSION;
use crate::base::input::{Input, InputEvent, field};
use crate::base::ui::{button, icon, popup, tip, tool_button};
use crate::workspace::Workspace;

pub struct Reporting {
    pub text: Entity<Input>,
    /// Only for a server: an issue on GitHub is public.
    reply: Option<Entity<Input>>,
    /// Of a crash not long ago, unless it is not to go along.
    crash: Option<String>,
    crashed: bool,
    sending: bool,
    _events: Vec<Subscription>,
}

/// The last time ended with a crash: asks about it, in the first window.
pub fn ask(cx: &mut App) {
    if let Some(first) = crate::workspace::sessions::fronts(cx).first() {
        crate::workspace::sessions::within(first, cx, |w, window, cx| w.report(window, cx));
    }
}

impl Workspace {
    pub fn report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reporting.is_some() {
            return;
        }
        let state = self.paths.as_ref().map(|p| p.state_dir.clone());
        let crash = state.as_deref().and_then(report::crash);
        let mut events = Vec::new();
        let mut make = |about: &'static str, many: bool, cx: &mut Context<Self>| {
            let input = cx.new(|cx| Input::new(about, many, self.theme, cx));
            events.push(
                cx.subscribe_in(&input, window, |this, _, e, window, cx| match e {
                    InputEvent::Escape => this.drop_report(window, cx),
                    InputEvent::Enter => this.send_report(window, cx),
                    InputEvent::Changed => cx.notify(),
                }),
            );
            input
        };
        let text = make("What happened, and what should have happened?", true, cx);
        let reply =
            report::has_server().then(|| make("Your address, if you want an answer", false, cx));
        window.focus(&text.focus_handle(cx), cx);
        self.reporting = Some(Reporting {
            text,
            reply,
            crashed: crash.is_some(),
            crash,
            sending: false,
            _events: events,
        });
        cx.notify();
    }

    pub fn drop_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reporting = None;
        let focus = self.current().map(|i| i.focus(cx));
        window.focus(&focus.unwrap_or(self.focus.clone()), cx);
        cx.notify();
    }

    pub fn whole_report(&self, cx: &App) -> Option<Report> {
        let r = self.reporting.as_ref()?;
        let mut all = Report::new("app", VERSION, r.text.read(cx).text());
        if let Some(reply) = &r.reply {
            all.reply = reply.read(cx).text().trim().to_string();
        }
        all.crash.clone_from(&r.crash);
        Some(all)
    }

    fn send_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(all) = self
            .whole_report(cx)
            .filter(|a| !a.text.is_empty() || a.crash.is_some())
        else {
            return;
        };
        let state = self.paths.as_ref().map(|p| p.state_dir.clone());
        let forget = move || {
            if let Some(state) = &state {
                report::forget(state);
            }
        };
        if !report::has_server() {
            cx.open_url(&all.issue());
            forget();
            self.drop_report(window, cx);
            return self.say(
                "Your browser shows it. Press Create there to send it.".into(),
                cx,
            );
        }
        match &mut self.reporting {
            Some(r) if !r.sending => r.sending = true,
            _ => return,
        }
        let sent = cx.background_executor().spawn(async move { all.send() });
        cx.spawn_in(window, async move |this, cx| {
            let sent = sent.await;
            let _ = this.update_in(cx, |this, window, cx| match sent {
                Ok(id) => {
                    forget();
                    this.drop_report(window, cx);
                    this.say(format!("Thank you. Your report has the number {id}"), cx);
                }
                Err(e) => {
                    // What was written stays.
                    if let Some(r) = &mut this.reporting {
                        r.sending = false;
                    }
                    this.warn(format!("The report was not sent: {e:#}"), cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn draw_report(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let r = self.reporting.as_ref()?;
        let all = self.whole_report(cx)?;
        let ready = !r.sending && (!all.text.is_empty() || all.crash.is_some());
        let server = r.reply.is_some();
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon("bug", t.dim))
            .child(
                div()
                    .flex_1()
                    .text_size(px(t.size.title))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Report a problem"),
            )
            .child(
                tool_button("report-close", "close", t)
                    .tooltip(tip("Close", "esc", t))
                    .on_click(cx.listener(|this, _, window, cx| this.drop_report(window, cx))),
            );
        let crash = r.crashed.then(|| {
            let on = r.crash.is_some();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_color(t.dim)
                        .child("Hefest closed by itself last time. Where it stopped goes along."),
                )
                .children(on.then(|| {
                    button("no-crash", "Leave it out", false, t)
                        .debug_selector(|| "no-crash".into())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(r) = &mut this.reporting {
                                (r.crash, r.crashed) = (None, false);
                            }
                            cx.notify();
                        }))
                }))
        });
        let shown = div()
            .id("report-shown")
            .debug_selector(|| "report-shown".into())
            .max_h(px(t.size.line * 9.))
            .overflow_y_scroll()
            .p_2()
            .rounded(px(6.))
            .bg(t.field)
            .font_family(t.size.mono)
            .text_size(px(t.size.small))
            .text_color(t.dim)
            .child(all.shown().trim_end().to_string());
        let (about, send) = match server {
            _ if r.sending => ("Sending…", "Send"),
            true => ("It goes to Hefest’s makers and nobody else.", "Send"),
            false => (
                "An issue on GitHub is public: everybody can read it.",
                "Open on GitHub",
            ),
        };
        let foot = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(about),
            )
            .child(
                button("report-cancel", "Cancel", false, t)
                    .on_click(cx.listener(|this, _, window, cx| this.drop_report(window, cx))),
            )
            .child(
                button("report-send", send, ready, t)
                    .debug_selector(|| "report-send".into())
                    .on_click(cx.listener(|this, _, window, cx| this.send_report(window, cx))),
            );
        let panel = popup(t)
            .w(px(560.))
            .max_w(gpui::relative(0.94))
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(head)
            .children(crash)
            .child(
                field(&r.text, window, t, cx)
                    .min_h(px(t.size.line * 4.))
                    .items_start(),
            )
            .children(r.reply.as_ref().map(|i| field(i, window, t, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_color(t.dim).child("This is all that is sent:"))
                    .child(shown),
            )
            .child(foot);
        Some(
            div()
                .absolute()
                .top(px(t.size.bar + 40.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(panel)
                .into_any_element(),
        )
    }
}
