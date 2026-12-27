//! The tasks in the side panel.

use super::*;

impl Workspace {
    fn ticket_row(
        &self,
        id: SharedString,
        source: &Source,
        ticket: &Ticket,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let at = TicketAt {
            source: source.clone(),
            ticket: Box::new(ticket.clone()),
        };
        let front = match self.current() {
            Some(Item::Ticket(v)) => same(&v.read(cx).at, &at),
            _ => false,
        };
        let worked = self.tickets.branches.iter().any(|b| ticket.is_on(b));
        // The name of a file says what the title says.
        let named = matches!(source, Source::Tracker(_));
        let mut under = Vec::new();
        if named {
            under.push(ticket.key.clone());
        }
        under.extend(Some(ticket.aside()).filter(|a| !a.is_empty()));
        if !named {
            under.extend(ticket.labels.iter().cloned());
            under.extend(ticket.updated.clone());
        }
        let done = ticket.stage == Stage::Done;
        let [moved, asked] = [at.clone(), at.clone()];
        div()
            .id(id)
            .debug_selector(|| format!("ticket-{}", ticket.key))
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(t.size.tall_row))
            .pl(px(2.))
            .pr_1p5()
            .rounded(px(ROUND))
            .when(front, |d| d.bg(t.active))
            .when(!front, |d| d.hover(|d| d.bg(t.hover)))
            .child(
                div()
                    .id("stage")
                    .debug_selector(|| format!("stage-{}", ticket.key))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(t.size.button))
                    .rounded(px(ROUND))
                    .hover(|d| d.bg(t.active))
                    .child(icon(sign(ticket.stage), color(ticket.stage, t)))
                    .tooltip(tip("Change the status", "", t))
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.ask_move(moved.clone(), e.position(), cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .when(done, |d| d.text_color(t.dim))
                            .child(ticket.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.size.small))
                            .text_color(t.dim)
                            .child(match under.is_empty() {
                                true => ticket.stage.label().to_string(),
                                false => under.join("  "),
                            }),
                    ),
            )
            .when(worked, |d| {
                d.child(
                    div()
                        .id("worked")
                        .tooltip(tip("It has a worktree", "", t))
                        .child(icon("trees-small", t.dim)),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_ticket(at.clone(), window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let menu = this.ticket_menu(&asked);
                    this.open_menu(e.position, menu, cx);
                }),
            )
            .into_any_element()
    }

    fn draw_source(&self, i: usize, l: &Listed, words: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let folded = self.tickets.folded.contains(&l.source);
        let (seen, done) = self.tickets.seen(l, words);
        let (image, about) = match &l.source {
            Source::Own(folder) => (
                "folder-small",
                format!("{}/.hefest/tasks", folder.display()),
            ),
            Source::Tracker(c) => ("plug", format!("{} in {}", c.project, c.url)),
        };
        let kind = match &l.source {
            Source::Own(_) => "",
            Source::Tracker(c) => c.service.label(),
        };
        let [fold, new, more, with] = std::array::from_fn(|_| l.source.clone());
        let count = match (kind, seen.len()) {
            (_, 0) => kind.to_string(),
            ("", n) => n.to_string(),
            (kind, n) => format!("{kind}  {n}"),
        };
        let head = section_head(("source", i), folded, image, l.source.name(), count, t)
            .tooltip(tip(about, "", t))
            .child(
                tool_button("new", "plus", t)
                    .debug_selector(|| format!("new-ticket-{i}"))
                    .tooltip(tip("New task", "", t))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.new_ticket(Some(new.clone()), window, cx);
                    })),
            )
            .child(
                tool_button("more", "more", t)
                    .tooltip(tip("More", "", t))
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let menu = this.source_menu(&more);
                        this.open_menu(e.position(), menu, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                flip(&mut this.tickets.folded, &fold);
                cx.notify();
            }));
        let mut rows = vec![head.into_any_element()];
        let say = |text: String| {
            div()
                .px(px(INSET))
                .pt(px(2.))
                .pb_1()
                .text_color(t.dim)
                .child(text)
                .into_any_element()
        };
        if !folded {
            let rest = seen.len().saturating_sub(SHOWN);
            for (n, ticket) in seen.iter().take(SHOWN).enumerate() {
                rows.push(self.ticket_row(format!("ticket-{i}-{n}").into(), &l.source, ticket, cx));
            }
            match &l.tickets {
                None => rows.push(say("Reading…".into())),
                Some(Err(e)) => rows.push(say(e.clone())),
                Some(Ok(_)) if rest > 0 => {
                    rows.push(say(format!("{rest} more. Type to find them.")));
                }
                Some(Ok(all)) if all.is_empty() => rows.push(say(match &l.source {
                    Source::Own(_) => "Nothing to do yet. + writes a task down as a file here.",
                    Source::Tracker(_) => "Nothing is open there.",
                }
                .into())),
                Some(Ok(_)) if seen.is_empty() && !words.is_empty() => {
                    rows.push(say("Nothing like this.".into()));
                }
                Some(Ok(_)) => {}
            }
            let shows = self.tickets.with_done.contains(&l.source) && words.is_empty();
            if done > 0 || shows {
                let label = if shows {
                    "Hide what is done".to_string()
                } else {
                    format!("{done} done")
                };
                rows.push(
                    div()
                        .id("done")
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(t.size.button))
                        .px(px(INSET))
                        .rounded(px(ROUND))
                        .text_size(px(t.size.small))
                        .text_color(t.dim)
                        .hover(|d| d.bg(t.hover))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            flip(&mut this.tickets.with_done, &with);
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }
        div()
            .id(("tickets", i))
            .flex()
            .flex_col()
            .flex_none()
            .pb_3()
            .children(rows)
            .into_any_element()
    }

    pub fn draw_tickets(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let words = self.tickets.input.read(cx).text().trim().to_string();
        let listed = self.tickets.listed.iter().enumerate();
        let sections: Vec<_> = listed
            .map(|(i, l)| self.draw_source(i, l, &words, cx))
            .collect();
        let connected = |l: &Listed| matches!(l.source, Source::Tracker(_));
        let none = !self.tickets.listed.iter().any(connected);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                panel_head("Tasks", t)
                    .child(
                        tool_button("connect", "plug", t)
                            .tooltip(tip("Connect a tracker", "", t))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.connect_tracker(window, cx);
                            })),
                    )
                    .child(
                        tool_button("read-again", "refresh", t)
                            .tooltip(tip("Read them again", "", t))
                            .on_click(cx.listener(|this, _, _, cx| this.ask_again(None, cx))),
                    ),
            )
            .child(div().flex_none().px(px(EDGE)).pb_2().child(field(
                &self.tickets.input,
                window,
                t,
                cx,
            )))
            .children(
                self.tickets
                    .wrong
                    .clone()
                    .map(|e| empty(e, t).text_color(t.removed)),
            )
            .child(
                div()
                    .id("tickets")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px(px(EDGE - INSET))
                    .overflow_y_scroll()
                    .when(self.root.is_none(), |d| {
                        d.child(empty("Open a folder to see its tasks.", t).px(px(INSET)))
                    })
                    .children(sections)
                    .when(none, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap_2()
                                .px(px(INSET))
                                .py_1()
                                .text_color(t.dim)
                                .child(
                                    "Your tasks from Jira, Azure DevOps, GitHub, GitLab or Linear \
                                     can be here, too.",
                                )
                                .child(
                                    icon_label("connect-first", "plug", "Connect a tracker", t)
                                        .text_color(t.text)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.connect_tracker(window, cx);
                                        })),
                                ),
                        )
                    }),
            )
    }
}
