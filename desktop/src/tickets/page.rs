//! One task, on a page of its own.

use super::*;

pub enum TicketEvent {
    Move(Point<Pixels>),
    Start(Point<Pixels>),
    More(Point<Pixels>),
    Say(String),
    Show,
    Again,
    Web(String),
    Open(PathBuf),
}

pub struct TicketView {
    pub at: TicketAt,
    detail: Option<Result<Detail, String>>,
    /// The worktree that is about it.
    pub branch: Option<String>,
    text: Entity<PreviewView>,
    pub input: Entity<Input>,
    pub busy: bool,
    focus: FocusHandle,
    theme: Theme,
    _events: [Subscription; 2],
}

impl EventEmitter<TicketEvent> for TicketView {}

impl Focusable for TicketView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TicketView {
    pub fn new(at: TicketAt, theme: Theme, cx: &mut Context<Self>) -> Self {
        // Only what is in a file can lead to other files.
        let (path, root) = match &at.source {
            Source::Own(folder) => {
                let file = Own::new(folder).file(&at.ticket.id).unwrap_or_default();
                (file, folder.clone())
            }
            Source::Tracker(_) => Default::default(),
        };
        let text = cx.new(|cx| PreviewView::within(path, root, theme, cx));
        let input = cx.new(|cx| Input::new("Write a comment", true, theme, cx));
        let events = [
            cx.subscribe(&text, |_, _, e, cx| match e {
                PreviewEvent::Web(url) => cx.emit(TicketEvent::Web(url.clone())),
                PreviewEvent::Open(path, _) => cx.emit(TicketEvent::Open(path.clone())),
                PreviewEvent::Text => {}
            }),
            cx.subscribe(&input, |this, _, e, cx| {
                if matches!(e, InputEvent::Enter) {
                    this.say(cx);
                }
            }),
        ];
        Self {
            at,
            detail: None,
            branch: None,
            text,
            input,
            busy: true,
            focus: cx.focus_handle(),
            theme,
            _events: events,
        }
    }

    #[cfg(test)]
    pub fn comment_focus(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.text.update(cx, |v, cx| v.set_theme(theme, cx));
        self.input.update(cx, |i, _| i.theme = theme);
        cx.notify();
    }

    /// What was read. If it cannot be read now, what was read before stays.
    pub fn show(&mut self, detail: Result<Detail, String>, cx: &mut Context<Self>) {
        self.busy = false;
        if let Ok(d) = &detail {
            *self.at.ticket = d.ticket.clone();
            let page = match d.page() {
                page if page.is_empty() => "Nothing more is written about it.".into(),
                page => page,
            };
            self.text.update(cx, |v, cx| v.load(Some(page), cx));
        }
        if detail.is_ok() || !matches!(self.detail, Some(Ok(_))) {
            self.detail = Some(detail);
        }
        cx.notify();
    }

    fn say(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if !text.is_empty() && !self.busy {
            self.busy = true;
            cx.emit(TicketEvent::Say(text));
            cx.notify();
        }
    }

    fn draw_head(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let ticket = &self.at.ticket;
        let own = matches!(self.at.source, Source::Own(_));
        let status = match ticket.status.as_str() {
            "" => ticket.stage.label().to_string(),
            status => status.to_string(),
        };
        let place = |e: &ClickEvent| e.position();
        let show = match &self.at.source {
            Source::Own(_) => Some("Edit the file".to_string()),
            Source::Tracker(c) if ticket.url.is_some() => {
                Some(format!("Open in {}", c.service.label()))
            }
            Source::Tracker(_) => None,
        };
        let above = if own {
            self.at.source.name()
        } else {
            format!("{} in {}", ticket.key, self.at.source.name())
        };
        let fact = |image: &'static str, text: String| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .text_color(t.dim)
                .child(icon(image, t.dim))
                .child(text)
        };
        let chips = Some(ticket.kind.clone()).filter(|k| !k.is_empty());
        let chips = chips.into_iter().chain(ticket.labels.iter().cloned());
        div()
            .flex()
            .flex_none()
            .justify_center()
            .px(px(MARGIN))
            .pt(px(22.))
            .pb(px(14.))
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(px(WIDEST))
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .text_color(t.dim)
                            .child(above)
                            .children(chips.map(|c| chip(c, t.dim, t))),
                    )
                    .child(
                        div()
                            .text_size(px(t.size.text + 8.))
                            .line_height(px(((t.size.text + 8.) * 1.3).round()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(ticket.title.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .pt_1()
                            .child(
                                button("status", "", false, t)
                                    .debug_selector(|| "ticket-status".into())
                                    .pl(px(7.))
                                    .child(icon(sign(ticket.stage), color(ticket.stage, t)))
                                    .child(status)
                                    .child(icon("down-small", t.dim))
                                    .tooltip(tip("Change the status", "", t))
                                    .on_click(cx.listener(move |_, e, _, cx| {
                                        cx.emit(TicketEvent::Move(place(e)));
                                    })),
                            )
                            .child(
                                button("start", "Start an agent", true, t)
                                    .debug_selector(|| "ticket-start".into())
                                    .tooltip(tip(
                                        "Types the task for it. You read it and press return.",
                                        "",
                                        t,
                                    ))
                                    .on_click(cx.listener(move |_, e, _, cx| {
                                        cx.emit(TicketEvent::Start(place(e)));
                                    })),
                            )
                            .children(show.map(|label| {
                                let image = if own { "edit" } else { "globe" };
                                icon_label("show", image, label, t)
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketEvent::Show)))
                            }))
                            .child(
                                tool_button("again", "refresh", t)
                                    .tooltip(tip("Read it again", "", t))
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(TicketEvent::Again)),
                                    ),
                            )
                            .child(
                                tool_button("more", "more", t)
                                    .debug_selector(|| "ticket-more".into())
                                    .tooltip(tip("More", "", t))
                                    .on_click(cx.listener(move |_, e, _, cx| {
                                        cx.emit(TicketEvent::More(place(e)));
                                    })),
                            )
                            .child(div().flex_1())
                            .children(self.branch.clone().map(|b| fact("trees-small", b)))
                            .children(ticket.assignee.clone().map(|a| fact("user-small", a)))
                            .children(ticket.updated.clone().map(|u| fact("history-small", u))),
                    ),
            )
    }

    fn draw_say(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let ready = !self.busy && !self.input.read(cx).text().trim().is_empty();
        div()
            .flex()
            .flex_none()
            .justify_center()
            .px(px(MARGIN))
            .py(px(12.))
            .border_t_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .w_full()
                    .max_w(px(WIDEST))
                    .child(field(&self.input, window, t, cx).flex_1())
                    .child(
                        button("say", "Comment", ready, t)
                            .debug_selector(|| "ticket-say".into())
                            .when(!ready, |d| d.text_color(t.dim))
                            .tooltip(tip("Add the comment", "⌘↩", t))
                            .on_click(cx.listener(|this, _, _, cx| this.say(cx))),
                    ),
            )
    }
}

impl Render for TicketView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let body = match &self.detail {
            None => empty("Reading it…", t).p_4().into_any_element(),
            Some(Err(e)) => div()
                .flex()
                .flex_col()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .px(px(MARGIN))
                .text_color(t.dim)
                .child(format!("It cannot be read: {e}"))
                .child(
                    button("retry", "Try again", false, t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketEvent::Again))),
                )
                .into_any_element(),
            Some(Ok(_)) => self.text.clone().into_any_element(),
        };
        div()
            .key_context("Ticket")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .child(self.draw_head(cx))
            .child(div().flex_1().min_h_0().child(body))
            .child(self.draw_say(window, cx))
    }
}
