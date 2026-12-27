//! Panes as they are drawn: tabs, their buttons, and the edges between.

use super::*;

impl Workspace {
    /// What a tab shows: its mark, its name, and whether it has unsaved edits.
    pub fn describe(&self, item: &Item, cx: &App) -> (AnyElement, String, bool) {
        let t = self.theme;
        let mark = |name| icon(name, t.dim).into_any_element();
        match item {
            Item::Editor(e) => {
                let doc = &e.read(cx).doc();
                let name = doc.display_name();
                let (image, color) = t.file(&name);
                (icon(image, color).into_any_element(), name, doc.is_dirty())
            }
            Item::Terminal(v) => match self.agents.of(v) {
                Some(a) => (a.mark(t), a.info.name.clone(), false),
                None => (mark("terminal"), v.read(cx).title().to_string(), false),
            },
            Item::Diff(d) => (mark("branch"), d.read(cx).title(), false),
            Item::Log(l) => {
                let of = l.read(cx).repo;
                let mut repos = self.repos().filter(|_| self.repos().count() > 1);
                let name = match repos.find(|(id, _)| *id == of) {
                    Some((_, git)) => format!("History of {}", git.name()),
                    None => "History".into(),
                };
                (mark("history"), name, false)
            }
            Item::Board(_) => (mark("trees"), "Worktrees".into(), false),
            Item::Search(v) => (mark("search"), v.read(cx).name(cx), false),
            Item::Result(_) => (mark("check"), "Result".into(), false),
            Item::Spec(v) => {
                let v = v.read(cx);
                let (image, color) = v.sign();
                (icon(image, color).into_any_element(), v.name(), false)
            }
            Item::Ticket(v) => {
                let v = v.read(cx);
                let ticket = &v.at.ticket;
                (
                    mark(crate::tickets::sign(ticket.stage)),
                    crate::tickets::tab(ticket),
                    v.is_unsaved(cx),
                )
            }
            Item::Preview(p) => {
                let p = p.read(cx);
                let name = p.path().file_name().unwrap_or_default().to_string_lossy();
                // The text of the same file may be open beside it.
                let mark = if p.kind().is_text() {
                    mark("eye")
                } else {
                    let (image, color) = t.file(&name);
                    icon(image, color).into_any_element()
                };
                (mark, name.into_owned(), false)
            }
        }
    }

    fn draw_tab(
        &self,
        pane: PaneId,
        i: usize,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let on = self.groups.get(&pane).is_some_and(|g| g.active == i);
        let alone = self.groups.get(&pane).is_some_and(|g| g.items.len() == 1);
        let front = self.focused == pane;
        let (mark, title, dirty) = self.describe(item, cx);
        // Where a shell keeps `ctrl+w` for itself, its tab has another key.
        let close_key = match item {
            Item::Terminal(_) if !MAC => "⇧⌘W",
            _ => "⌘W",
        };
        let close_key = if on && front { close_key } else { "" };
        let title = SharedString::from(title);
        let [show, close, middle, dropped, menu] = std::array::from_fn(|_| item.clone());
        div()
            .id(("tab", i))
            .group("tab")
            .flex()
            // In a narrow pane the name gives way, not the button.
            .flex_shrink_1()
            .min_w(px(if alone { 60. } else { 98. }))
            .relative()
            .items_center()
            .gap_1p5()
            .h(px(t.size.head))
            .max_w(px(240.))
            .pl_1p5()
            .pr_1()
            .text_color(if on { t.text } else { t.dim })
            .when(on, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
            .when(!on, |d| d.hover(|d| d.text_color(t.text)))
            // The line is under the tab the keyboard is in.
            .when(on && front, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_1()
                        .right_1()
                        .bottom_0()
                        .h(px(2.))
                        .bg(t.accent),
                )
            })
            .drag_over::<Dragged>(move |d, what, _, _| match what.what {
                What::Tab(_) => d.bg(t.accent.opacity(0.3)),
                What::Pane(_) => d,
            })
            .child(mark)
            .child(div().min_w_0().truncate().child(title.clone()))
            .child(
                div()
                    .id("close")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(20.))
                    .rounded(px(5.))
                    .hover(|d| d.bg(t.active))
                    .relative()
                    // Unsaved: a dot, which the pointer turns into the button.
                    .when(dirty, |d| {
                        d.child(
                            div()
                                .absolute()
                                .size(px(6.))
                                .rounded_full()
                                .bg(t.ember)
                                .group_hover("tab", |d| d.invisible()),
                        )
                    })
                    .child(
                        icon("close", if on { t.dim } else { t.faint })
                            .when(dirty, |d| d.invisible().group_hover("tab", |d| d.visible())),
                    )
                    .tooltip(tip("Close", close_key, t))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_items(vec![close.clone()], window, cx);
                    })),
            )
            .on_drag(
                Dragged {
                    what: What::Tab(item.clone()),
                    title,
                    theme: t,
                },
                |d, _, _, cx| cx.new(|_| d.again()),
            )
            .on_drop(
                cx.listener(move |this, d: &Dragged, window, cx| match &d.what {
                    What::Tab(item) => {
                        this.landing = None;
                        this.reorder(item, &dropped, window, cx);
                    }
                    what => this.dropped(what, window, cx),
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.show(&show, window, cx)))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    this.close_items(vec![middle.clone()], window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    let choices = this.tab_menu(&menu, pane, cx);
                    this.open_menu(e.position, choices, cx);
                }),
            )
    }

    fn tab_menu(&self, item: &Item, pane: PaneId, cx: &App) -> Vec<Choice> {
        let (one, all) = (item.clone(), item.clone());
        let mut menu = vec![
            Choice::new("close", "Close", move |w, window, cx| {
                w.close_items(vec![one.clone()], window, cx);
            }),
            Choice::new("close", "Close others", move |w, window, cx| {
                let items = w.groups.get(&pane).map(|g| g.items.clone());
                let others = items.into_iter().flatten().filter(|i| *i != all);
                w.close_items(others.collect(), window, cx);
            }),
        ];
        if let Item::Terminal(v) = item
            && let Some(a) = self.agents.of(v)
        {
            let id = a.id;
            menu.push(Choice::new("edit", "Rename…", move |w, window, cx| {
                w.rename_agent(id, window, cx);
            }));
            menu.extend(a.stays().then(|| Self::leaving(id)));
            menu.extend(self.has_shelf().then(|| Self::putting_down(id)));
        }
        if let Item::Editor(e) = item
            && let Some(path) = e.read(cx).path().cloned()
        {
            menu.extend(self.path_menu(&path));
        }
        if let Item::Preview(p) = item {
            menu.extend(self.path_menu(p.read(cx).path()));
        }
        menu
    }

    fn draw_group(
        &self,
        pane: PaneId,
        (width, high): (f32, f32),
        corner: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let t = self.theme;
        let Some(group) = self.groups.get(&pane) else {
            return div().id("gone");
        };
        let title = group.current().map(|i| self.describe(i, cx).1.len());
        group.follow(title.unwrap_or(0), width);
        // A lone pane with nothing in it stays.
        let closes = !group.items.is_empty() || self.main_panes() > 1;
        let close = tool_button("close-pane", "close", t)
            .debug_selector(|| format!("close-pane-{}", pane.0))
            .tooltip(tip(
                match (pane == DOCK, group.items.len()) {
                    (true, _) => "Close these terminals".to_string(),
                    (_, 0 | 1) => "Close this pane".to_string(),
                    (_, n) => format!("Close this pane and its {n} tabs"),
                },
                "",
                t,
            ))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_focused(pane);
                this.close_pane(window, cx);
            }));
        // Text that shows something.
        let shows = match group.current() {
            Some(Item::Editor(e)) => e.read(cx).path().is_some_and(|p| Preview::of(p).is_some()),
            _ => false,
        };
        let ended = match group.current() {
            Some(Item::Terminal(v)) => self.agents.of(v).filter(|_| v.read(cx).ended()),
            _ => None,
        };
        let asking = match group.current() {
            Some(Item::Terminal(v)) => self.agents.of(v),
            _ => None,
        };
        // In a narrow pane its name and × come first. The rest has keys and menus.
        let room = |buttons: f32| width > t.size.button * buttons;
        let hides = match pane {
            DOCK => Some(self.hide_dock_button(cx).into_any_element()),
            _ => asking
                .filter(|_| self.has_shelf() && room(8.))
                .map(|a| self.down_button(a, cx).into_any_element()),
        };
        let several = self.tree.leaves().iter().filter(|id| **id != SIDE).count() > 1;
        let low = high < t.size.head * 6.;
        div()
            .id(("pane", pane.0 as usize))
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .overflow_hidden()
                    .bg(t.plate)
                    .when(corner, |d| d.rounded_tl(px(CORNER)))
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                        if this.focused != pane {
                            this.set_focused(pane);
                            this.seen(cx);
                            cx.notify();
                        }
                        if let Some(item) = this.current().cloned() {
                            this.bring_pair(&item, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(t.size.head))
                            .px_2()
                            .gap_2()
                            .border_b_1()
                            .border_color(t.line)
                            .children(self.draw_handle(pane, cx))
                            .child(
                                div()
                                    .id("strip")
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .min_w_0()
                                    .overflow_x_scroll()
                                    .track_scroll(&group.tabs)
                                    .children(
                                        group
                                            .items
                                            .iter()
                                            .enumerate()
                                            .map(|(i, item)| self.draw_tab(pane, i, item, cx)),
                                    ),
                            )
                            .when(room(10.), |d| {
                                d.child(
                                    tool_button("new", "plus", t)
                                        .tooltip(tip("New tab here", "", t))
                                        .on_click(cx.listener(
                                            move |this, e: &gpui::ClickEvent, window, cx| {
                                                this.focus_pane(pane, window, cx);
                                                let choices = this.new_menu(cx);
                                                this.open_menu(e.position(), choices, cx);
                                            },
                                        )),
                                )
                            })
                            .child(div().flex_1())
                            .when(shows, |d| {
                                d.child(
                                    tool_button("preview", "eye", t)
                                        .debug_selector(|| "preview".into())
                                        .tooltip(tip("Preview", "⇧⌘V", t))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.focused = pane;
                                            this.toggle_preview(window, cx);
                                        })),
                                )
                                .child(divider(t))
                            })
                            // What is about the pane itself, on every one in this order.
                            .when(room(13.), |d| {
                                d.child(
                                    tool_button("split", "split", t)
                                        .debug_selector(|| format!("split-{}", pane.0))
                                        // It would cover the menu.
                                        .when(self.menu.is_none(), |d| {
                                            d.tooltip(tip("Split this pane", "", t))
                                        })
                                        .on_click(cx.listener(
                                            move |this, e: &gpui::ClickEvent, window, cx| {
                                                this.focus_pane(pane, window, cx);
                                                this.open_menu(e.position(), this.split_menu(), cx);
                                            },
                                        )),
                                )
                            })
                            .children(hides)
                            .when(self.zoomed || several && room(11.), |d| {
                                d.child(self.zoom_button(pane, cx))
                            })
                            .when(closes, |d| d.child(close)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .child(match group.current() {
                                Some(item) => item.view(),
                                None => self.draw_welcome(width, window, cx),
                            })
                            .children(ended.map(|a| self.draw_ended(a, cx))),
                    )
                    .children(asking.and_then(|a| self.draw_question(a, width, cx)))
                    .children(asking.and_then(|a| self.draw_talk(a, width, low, cx))),
            )
    }

    /// The terminals below, away and back with one key.
    fn hide_dock_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        tool_button("hide", "minus", t)
            .debug_selector(|| "hide-dock".into())
            .tooltip(tip("Hide. Its shells keep running", TERMINAL_KEY, t))
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_dock(&ToggleTerminal, window, cx);
            }))
    }

    /// This pane alone, or all of them again.
    fn zoom_button(&self, pane: PaneId, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let about = match self.zoomed {
            true => "Show every pane",
            false => "Show only this pane",
        };
        tool_button("zoom", "zoom", t)
            .debug_selector(|| format!("zoom-{}", pane.0))
            .when(self.zoomed, |d| d.bg(t.active))
            .tooltip(tip(about, "⇧⌘↩", t))
            .on_click(cx.listener(move |this, _, window, cx| {
                let zoomed = !this.zoomed;
                this.focus_pane(pane, window, cx);
                this.zoomed = zoomed;
                cx.notify();
            }))
    }

    pub fn draw_panes(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let this = cx.entity();
        let mut out = (Vec::new(), Vec::new());
        shares(&self.shown_tree(), Share::ALL, &mut vec![], &mut out);
        let (panes, mut cuts) = out;
        // Their paths are of the tree without the others.
        if self.zoomed {
            cuts.clear();
        }
        let all = self.area.size.map(f32::from);
        let split = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, _, cx| this.update(cx, |w, _| w.area = bounds),
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(panes.into_iter().map(|(id, s)| {
                let corner = s.x == 0. && s.y == 0.;
                div()
                    .absolute()
                    .left(relative(s.x))
                    .top(relative(s.y))
                    .w(relative(s.w))
                    .h(relative(s.h))
                    .child(match id {
                        SIDE => self.draw_side(corner, window, cx).into_any_element(),
                        _ => self
                            .draw_group(id, (all.width * s.w, all.height * s.h), corner, window, cx)
                            .into_any_element(),
                    })
            }))
            .children(cuts.into_iter().map(|(path, axis, s, ratio)| {
                let edge = Edge::Split(path, axis, s);
                let held = self.dragging.as_ref() == Some(&edge);
                let grip = self.grip(edge, cx).child(line_of(axis, t, held));
                match axis {
                    Axis::Horizontal => grip
                        .left(relative(s.x + s.w * ratio))
                        .top(relative(s.y))
                        .h(relative(s.h))
                        .ml(px(-3.))
                        .w(px(6.))
                        .cursor(CursorStyle::ResizeLeftRight),
                    Axis::Vertical => grip
                        .top(relative(s.y + s.h * ratio))
                        .left(relative(s.x))
                        .w(relative(s.w))
                        .mt(px(-3.))
                        .h(px(6.))
                        .cursor(CursorStyle::ResizeUpDown),
                }
            }))
            .children(self.draw_landing(cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_drag_move(
                cx.listener(|this, e: &gpui::DragMoveEvent<Dragged>, _, cx| {
                    this.dragged_over(e, cx);
                }),
            )
            .on_drop(cx.listener(|this, d: &Dragged, window, cx| {
                this.dropped(&d.what, window, cx);
            }))
            .child(split)
    }

    /// The line between two areas, wider to grab than it looks.
    pub fn grip(&self, edge: Edge, cx: &mut Context<Self>) -> gpui::Div {
        let dragged = cx.has_active_drag();
        let grip = div().group("grip").absolute();
        // What is let go here is for the panes below.
        let grip = grip.when(!dragged, |d| d.occlude());
        grip.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                if e.click_count == 2 {
                    this.even_edge(&edge, cx);
                } else {
                    this.dragging = Some(edge.clone());
                }
                cx.stop_propagation();
                cx.notify();
            }),
        )
    }
}
