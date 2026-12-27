//! The agents in the side panel.

use super::*;

impl Workspace {
    /// `here`: it runs in this window.
    fn agent_row(&self, a: &Agent, here: bool, now: u64, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let id = a.id;
        let status = a.info.status;
        let front = matches!(self.current(), Some(Item::Terminal(v)) if *v == a.view);
        let detail = a.info.detail.trim();
        let doing = if a.starts_later(cx) {
            Some(LATER)
        } else if a.info.request.is_some() {
            None
        } else if matches!(status, AgentStatus::Working | AgentStatus::NeedsYou) {
            Some(detail).filter(|d| !d.is_empty())
        } else {
            None
        };
        let (_, added, removed) = a.changed();
        let listed = a.open && here;
        let row = div()
            .id(("agent", id as usize))
            .flex()
            .flex_col()
            .w_full()
            .px_1()
            .py(px(2.))
            .rounded_md()
            .when(front, |d| d.bg(t.active))
            .hover(|d| d.bg(if front { t.active } else { t.hover }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(t.size.row - 2.))
                    .child(div().id("files").flex_none().size(px(18.)).when(
                        here && !a.track.files().is_empty(),
                        |d| {
                            let arrow = if listed { "down" } else { "right" };
                            d.child(icon(arrow, t.dim)).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(a) = this.agents.get_mut(id) {
                                        a.open = !a.open;
                                    }
                                    cx.notify();
                                },
                            ))
                        },
                    ))
                    .child(a.mark(t))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(a.info.name.clone()),
                    )
                    .when(added + removed > 0, |d| {
                        d.child(lines_changed(added, removed, t))
                    })
                    .child(match status {
                        AgentStatus::NeedsYou => {
                            chip("Needs you", t.modified, t).into_any_element()
                        }
                        _ => div()
                            .flex_none()
                            .text_size(px(t.size.small))
                            .text_color(t.faint)
                            .child(ago(a.info.since, now))
                            .into_any_element(),
                    }),
            )
            .children(doing.map(|text| {
                div()
                    .pl(px(48.))
                    .pb(px(4.))
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(text.to_string())
            }))
            .children(a.info.request.as_ref().map(|r| {
                let ask = self.draw_request(format!("ask-{id}"), r, cx);
                div().pl(px(28.)).py_1().pr_1().child(ask)
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if here {
                    this.show_agent(id, window, cx);
                } else {
                    cx.defer(move |cx| crate::show_agent(id, cx));
                }
            }))
            .when(here, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        let menu = this.agent_menu(id);
                        this.open_menu(e.position, menu, cx);
                    }),
                )
            });
        let files = a.track.files().iter().enumerate().filter(|_| listed);
        div()
            .child(row)
            .children(files.map(|(i, (path, added, removed))| {
                let path = PathBuf::from(path);
                let shown = path.file_name().unwrap_or_default().to_string_lossy();
                let (image, tint) = t.file(&shown);
                div()
                    .id(("edited", i))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(t.size.row))
                    .pl(px(28.))
                    .pr_1()
                    .rounded_md()
                    .hover(|d| d.bg(t.hover))
                    .child(icon(image, tint))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.steel)
                            .child(shown.into_owned()),
                    )
                    .child(lines_changed(*added, *removed, t))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_edited(&path, window, cx);
                    }))
            }))
            .into_any_element()
    }

    fn background_row(&self, b: &Background, now: u64, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let mark = match b.status {
            Some(s) if s != AgentStatus::Idle => heat(s, true, t),
            _ => icon(program_icon(&b.program), t.dim).into_any_element(),
        };
        let mut below = place(&b.folder);
        if !b.detail.trim().is_empty() && b.request.is_none() {
            below = format!("{below}: {}", b.detail.trim());
        }
        let right = if b.needs_you() {
            chip("Needs you", t.modified, t).into_any_element()
        } else {
            faint(ago(b.since, now), t)
        };
        let (saved, one) = (b.saved(), b.clone());
        let row = plain_row(
            format!("live-{}", b.id),
            mark,
            &b.name,
            right,
            Some(below),
            t,
        );
        row.children(b.request.as_ref().map(|r| {
            let ask = self.draw_request(format!("ask-{}", b.id), r, cx);
            div().pl(px(28.)).py_1().pr_1().child(ask)
        }))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.go_to_agent(saved.clone(), window, cx);
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                let menu = this.background_menu(&one);
                this.open_menu(e.position, menu, cx);
            }),
        )
        .into_any_element()
    }

    /// The latest ones; the search has all.
    fn past_rows(&self, now: u64, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let past = others::past(cx);
        if past.is_empty() {
            return Vec::new();
        }
        let head = div()
            .id("past")
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(t.size.row))
            .px_1()
            .mt_2()
            .rounded_md()
            .text_color(t.dim)
            .hover(|d| d.bg(t.hover))
            .child(icon("history", t.dim))
            .child(div().flex_1().child("Past conversations"))
            .child(icon("search", t.dim))
            .tooltip(crate::base::ui::tip("Search all of them", "⌥⌘R", t))
            .on_click(cx.listener(|this, _, window, cx| this.pick_past(window, cx)));
        let row = |p: &Past| {
            let below = place_of(p);
            let mark = icon(program_icon(&p.program), t.faint).into_any_element();
            let right = faint(ago(p.last, now), t);
            let (one, other) = (p.clone(), p.clone());
            let row = plain_row(
                format!("past-{}", p.session),
                mark,
                &p.title,
                right,
                Some(below),
                t,
            );
            row.on_click(cx.listener(move |this, _, window, cx| {
                this.continue_past(&one, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let menu = this.past_menu(&other);
                    this.open_menu(e.position, menu, cx);
                }),
            )
            .into_any_element()
        };
        let first = std::iter::once(head.into_any_element());
        first.chain(past.iter().take(MOST_PAST).map(row)).collect()
    }

    /// A changed file's diff, or the file if git has nothing to compare.
    fn open_edited(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.root.as_ref().map_or(path.into(), |r| r.join(path));
        let rel = self.index.rel(&path);
        let changed = rel.is_some_and(|r| self.change_of(&r).is_some());
        let of = self.repo_of(&path).filter(|_| changed);
        let shown = of.and_then(|of| {
            self.at_repo(of, |this| {
                let path = this.git.repo.as_ref()?.rel(&path)?;
                let target = DiffTarget::File {
                    path,
                    staged: false,
                };
                this.open_diff(target, window, cx);
                Some(())
            })
        });
        if shown.flatten().is_none() {
            self.open_file(&path, window, cx);
        }
    }

    pub fn draw_agents(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let now = now();
        let group = |name: String, here: bool| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .h(px(t.size.row))
                .px_1()
                .text_color(if here { t.text } else { t.dim })
                .child(icon("folder", t.dim))
                .child(div().min_w_0().truncate().child(name))
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        if !self.agents.list.is_empty() {
            rows.push(group(self.project().unwrap_or("Home".into()), true).into_any_element());
        }
        rows.extend(self.agents.all().map(|a| self.agent_row(a, true, now, cx)));
        // The agents of other sessions. This one cannot be read: it is being drawn.
        for (_, view) in crate::workspace::sessions::all(cx) {
            if view.entity_id() == self.id {
                continue;
            }
            let w = view.read(cx);
            if w.agents.list.is_empty() {
                continue;
            }
            let name = w.session_name();
            rows.push(group(name, false).mt_2().into_any_element());
            rows.extend(w.agents.all().map(|a| self.agent_row(a, false, now, cx)));
        }
        let background = others::background(cx);
        if !background.is_empty() {
            let head = |name: &str, image| {
                let d = div().flex().flex_none().items_center().gap_1p5();
                d.h(px(t.size.row))
                    .px_1()
                    .mt_2()
                    .text_color(t.dim)
                    .child(icon(image, t.dim))
                    .child(name.to_string())
            };
            rows.push(head("In the background", "minus").into_any_element());
        }
        rows.extend(background.iter().map(|b| self.background_row(b, now, cx)));
        rows.extend(self.past_rows(now, cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(panel_head("Agents", t))
            .child(
                div()
                    .flex()
                    .flex_none()
                    // With large text they do not fit side by side.
                    .flex_wrap()
                    .gap_2()
                    .px(px(EDGE))
                    .pb_2()
                    .child(self.start_button("side", cx))
                    .child(
                        icon_label("add-folder", "folder", "Open folder", t).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.choose_folder(&OpenFolder, window, cx);
                            },
                        )),
                    ),
            )
            .when(rows.is_empty(), |d| {
                d.child(empty(
                    "Start one here. You will see what each agent is doing, what it changed, and \
                     which one waits for you.",
                    t,
                ))
            })
            .child(
                div()
                    .id("agents")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .px_2()
                    .pb_2()
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}

pub fn lines_changed(added: usize, removed: usize, t: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap_1()
        .text_size(px(t.size.small))
        .child(div().text_color(t.added).child(format!("+{added}")))
        .child(div().text_color(t.removed).child(format!("−{removed}")))
}

/// Where a conversation was: its folder and branch. A worktree is mostly named like its branch.
pub fn place_of(p: &Past) -> String {
    let folder = place(&p.folder);
    match &p.branch {
        Some(branch) if *branch != folder => format!("{folder}, {branch}"),
        _ => folder,
    }
}

pub fn faint(text: String, t: Theme) -> AnyElement {
    let d = div().flex_none().text_size(px(t.size.small));
    d.text_color(t.faint).child(text).into_any_element()
}

/// Built like the row of an agent in this window.
pub fn plain_row(
    id: String,
    mark: AnyElement,
    name: &str,
    right: AnyElement,
    below: Option<String>,
    t: Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::SharedString::from(id))
        .flex()
        .flex_col()
        .w_full()
        .px_1()
        .py(px(2.))
        .rounded_md()
        .hover(|d| d.bg(t.hover))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .h(px(t.size.row - 2.))
                .child(div().flex_none().size(px(18.)))
                .child(mark)
                .child(div().flex_1().min_w_0().truncate().child(name.to_string()))
                .child(right),
        )
        .children(below.map(|text| {
            div()
                .pl(px(48.))
                .pb(px(4.))
                .truncate()
                .text_size(px(t.size.small))
                .text_color(t.dim)
                .child(text)
        }))
}
