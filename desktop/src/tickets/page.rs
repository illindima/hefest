//! One task, on a page of its own.

use super::*;

pub enum TicketEvent {
    Move(Point<Pixels>),
    Start(Point<Pixels>),
    More(Point<Pixels>),
    Save,
    /// Something the user should know.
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
    title: Entity<Input>,
    body: Entity<Input>,
    /// What was written there when the user began to change it. None: it is only read.
    from: Option<Draft>,
    /// It is to be changed as soon as it is read.
    begins: bool,
    scroll: ScrollHandle,
    pub busy: bool,
    focus: FocusHandle,
    theme: Theme,
    _events: [Subscription; 3],
}

impl EventEmitter<TicketEvent> for TicketView {}

impl Focusable for TicketView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TicketView {
    pub fn new(at: TicketAt, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Only what is in a file can lead to other files.
        let (path, root) = match &at.source {
            Source::Own(folder) => {
                let file = Own::new(folder).file(&at.ticket.id).unwrap_or_default();
                (file, folder.clone())
            }
            Source::Tracker(_) => Default::default(),
        };
        let text = cx.new(|cx| PreviewView::within(path, root, theme, cx));
        let scroll = ScrollHandle::new();
        let title = cx.new(|cx| Input::new("Title", false, theme, cx).larger(4.));
        let within = scroll.clone();
        let body = cx.new(|cx| Input::new("What is it about?", true, theme, cx).within(within));
        let events = [
            cx.subscribe(&text, |_, _, e, cx| match e {
                PreviewEvent::Web(url) => cx.emit(TicketEvent::Web(url.clone())),
                PreviewEvent::Open(path, _) => cx.emit(TicketEvent::Open(path.clone())),
                PreviewEvent::Text | PreviewEvent::Trust | PreviewEvent::Focused => {}
            }),
            cx.subscribe_in(&title, window, |this, _, e, window, cx| match e {
                InputEvent::Enter => window.focus(&this.body.focus_handle(cx), cx),
                InputEvent::Escape => this.leave(window, cx),
                InputEvent::Changed => cx.notify(),
            }),
            cx.subscribe_in(&body, window, |this, _, e, window, cx| match e {
                InputEvent::Enter => cx.emit(TicketEvent::Save),
                InputEvent::Escape => this.leave(window, cx),
                InputEvent::Changed => cx.notify(),
            }),
        ];
        Self {
            at,
            detail: None,
            branch: None,
            text,
            title,
            body,
            from: None,
            begins: false,
            scroll,
            busy: true,
            focus: cx.focus_handle(),
            theme,
            _events: events,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.text.update(cx, |v, cx| v.set_theme(theme, cx));
        for field in [&self.title, &self.body] {
            field.update(cx, |i, _| i.theme = theme);
        }
        cx.notify();
    }

    /// What was read. If it cannot be read now, what was read before stays.
    pub fn show(
        &mut self,
        detail: Result<Detail, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        if let Ok(d) = &detail {
            *self.at.ticket = d.ticket.clone();
            let page = d.ticket.body.clone();
            self.text.update(cx, |v, cx| v.load(Some(page), cx));
        }
        if detail.is_ok() || !matches!(self.detail, Some(Ok(_))) {
            self.detail = Some(detail);
        }
        if std::mem::take(&mut self.begins) {
            self.edit(window, cx);
        }
        cx.notify();
    }

    // ---- changing it -------------------------------------------------------------------

    /// The title and the description become fields.
    pub fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.from.is_some() {
            return;
        }
        let Some(Ok(detail)) = &self.detail else {
            self.begins = self.detail.is_none();
            return;
        };
        let Some(draft) = detail.draft.clone() else {
            let there = match &self.at.source {
                Source::Tracker(c) => c.service.label(),
                Source::Own(_) => "its file",
            };
            let text = format!("Its formatting would be lost here. Change it in {there}.");
            return cx.emit(TicketEvent::Say(text));
        };
        self.title
            .update(cx, |i, cx| i.set(draft.title.clone(), cx));
        self.body.update(cx, |i, cx| {
            i.set(draft.body.clone(), cx);
            i.select(draft.body.len()..draft.body.len());
        });
        self.from = Some(draft);
        window.focus(&self.body.focus_handle(cx), cx);
        cx.notify();
    }

    fn written(&self, cx: &App) -> Option<(Draft, Draft)> {
        let old = self.from.clone()?;
        let (title, body) = (self.title.read(cx).text(), self.body.read(cx).text());
        let new = Draft::written(title, body, old.markup);
        Some((old, new))
    }

    /// Whether something would be lost if the page was closed.
    pub fn is_unsaved(&self, cx: &App) -> bool {
        self.written(cx)
            .is_some_and(|(old, new)| !old.says_the_same(&new))
    }

    /// What to write over what. None: there is nothing to write.
    pub fn begin_save(&mut self, cx: &mut Context<Self>) -> Option<(Draft, Draft)> {
        let both = self.written(cx).filter(|_| !self.busy)?;
        self.busy = true;
        cx.notify();
        Some(both)
    }

    pub fn saved(&mut self, done: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = false;
        if done {
            self.stop(window, cx);
        }
        cx.notify();
    }

    /// Shows it as it is written down. What was changed is dropped.
    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.from = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Escape drops nothing that was written.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_unsaved(cx) {
            let text = "It is not saved yet. Save it, or press Cancel to drop your changes.";
            return cx.emit(TicketEvent::Say(text.into()));
        }
        self.stop(window, cx);
    }

    fn draw_head(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let ticket = &self.at.ticket;
        let own = matches!(self.at.source, Source::Own(_));
        let status = match ticket.status.as_str() {
            "" => ticket.stage.label().to_string(),
            status => status.to_string(),
        };
        let place = |e: &ClickEvent| e.position();
        let show = match &self.at.source {
            Source::Tracker(c) if ticket.url.is_some() => {
                Some(format!("Open in {}", c.service.label()))
            }
            _ => None,
        };
        let changes = self.from.is_some();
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
                    .child(if changes {
                        field(&self.title, window, t, cx).into_any_element()
                    } else {
                        div()
                            .id("title")
                            .debug_selector(|| "ticket-title".into())
                            .text_size(px(t.size.text + 8.))
                            .line_height(px(((t.size.text + 8.) * 1.3).round()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor(gpui::CursorStyle::IBeam)
                            .child(ticket.title.clone())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit(window, cx);
                                window.focus(&this.title.focus_handle(cx), cx);
                            }))
                            .into_any_element()
                    })
                    .child(if changes {
                        self.draw_saving(cx).into_any_element()
                    } else {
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
                            .child(
                                icon_label("edit", "edit", "Edit", t)
                                    .debug_selector(|| "ticket-edit".into())
                                    .tooltip(tip("Change the title and the description", "", t))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.edit(window, cx)),
                                    ),
                            )
                            .children(show.map(|label| {
                                icon_label("show", "globe", label, t)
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
                            .children(ticket.updated.clone().map(|u| fact("history-small", u)))
                            .into_any_element()
                    }),
            )
    }

    /// What stands in the place of the buttons while it is changed.
    fn draw_saving(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let hint = self.from.as_ref().map_or("", |d| d.markup.hint());
        div()
            .flex()
            .items_center()
            .gap_2()
            .pt_1()
            .child(
                button("save", if self.busy { "Saving…" } else { "Save" }, true, t)
                    .debug_selector(|| "ticket-save".into())
                    .tooltip(tip("Save", "⌘↩", t))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketEvent::Save))),
            )
            .child(
                button("cancel", "Cancel", false, t)
                    .debug_selector(|| "ticket-cancel".into())
                    .on_click(cx.listener(|this, _, window, cx| this.stop(window, cx))),
            )
            .child(div().flex_1())
            .child(div().text_color(t.faint).child(hint))
    }

    /// The description as a field, as wide as it is read.
    fn draw_body(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let body = self.body.focus_handle(cx);
        div()
            .id("ticket-body")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .items_center()
            .px(px(MARGIN))
            .py(px(18.))
            .cursor(gpui::CursorStyle::IBeam)
            // Below the last line, too.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&body, cx);
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w_full()
                    .max_w(px(WIDEST))
                    .child(self.body.clone()),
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
            Some(Ok(_)) if self.from.is_some() => self.draw_body(cx).into_any_element(),
            Some(Ok(d)) if d.ticket.body.trim().is_empty() => div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(
                    icon_label("describe", "edit", "Describe it", t)
                        .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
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
            .on_action(cx.listener(|_, _: &Save, _, cx| cx.emit(TicketEvent::Save)))
            .child(self.draw_head(window, cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}
