//! The cards on the shelf.

use super::*;

impl Workspace {
    /// One for each session, then the agents whose folder is open in none.
    pub fn cards<'a>(
        &'a self,
        sessions: &'a [Option<Entity<Workspace>>],
        behind: &'a [Background],
        cx: &'a App,
    ) -> Vec<Card<'a>> {
        let open = |of: &'a Option<Entity<Workspace>>| of.as_ref().map_or(self, |v| v.read(cx));
        let folders: Vec<Vec<PathBuf>> = sessions.iter().map(|s| open(s).folders()).collect();
        // Which session a folder is of: the one that has it, else the one it is inside of.
        let of = |folder: &Path| {
            let exact = folders.iter().position(|f| f.iter().any(|f| f == folder));
            exact.or_else(|| {
                let inside = |f: &Vec<PathBuf>| f.iter().any(|f| folder.starts_with(f));
                folders.iter().position(inside)
            })
        };
        let mut out: Vec<Card> = Vec::new();
        for (i, session) in sessions.iter().enumerate() {
            let w = open(session);
            if w.root.is_none() && w.agents.all().next().is_none() {
                continue;
            }
            out.push(Card {
                session: Some((i, w, session.clone())),
                agents: w.agents.all().map(Who::Here).collect(),
            });
        }
        for b in behind {
            let home = of(&b.folder);
            let card = out.iter_mut().find(|c| {
                let (Some((i, ..)), Some(home)) = (&c.session, home) else {
                    return false;
                };
                *i == home
            });
            match card {
                Some(card) => card.agents.push(Who::Behind(b)),
                None => out.push(Card {
                    session: None,
                    agents: vec![Who::Behind(b)],
                }),
            }
        }
        for card in &mut out {
            // What wants something from you first, then what goes on.
            card.agents.sort_by_key(|w| match w {
                w if self.is_loud(w, cx) => 0,
                w if w.done() => 1,
                Who::Here(a) if a.info.status == AgentStatus::Working => 2,
                Who::Behind(b) if b.status == Some(AgentStatus::Working) => 2,
                Who::Here(a) if a.info.status == AgentStatus::Exited => 4,
                _ => 3,
            });
        }
        out
    }

    fn mark_of(&self, w: &Who, cx: &App) -> AnyElement {
        match w {
            // Not running yet.
            Who::Here(a) if a.starts_later(cx) => icon("todo", self.theme.dim).into_any_element(),
            Who::Here(a) => a.mark(self.theme),
            Who::Behind(b) => match b.status {
                Some(s) => heat(s, true, self.theme),
                None => icon("todo", self.theme.dim).into_any_element(),
            },
        }
    }

    fn mark_of_card(&self, c: &Card, cx: &App) -> AnyElement {
        let quiet = |w: &&Who| match w {
            Who::Here(a) => a.info.status == AgentStatus::Idle,
            Who::Behind(_) => false,
        };
        match (c.agents.first().filter(|w| !quiet(w)), &c.session) {
            (Some(w), _) => self.mark_of(w, cx),
            (None, Some((_, w, _))) if w.linked => {
                icon("branch", self.theme.dim).into_any_element()
            }
            _ => icon("folder", self.theme.dim).into_any_element(),
        }
    }

    /// It waits for you, and was not put off.
    fn is_loud(&self, w: &Who, cx: &App) -> bool {
        w.waits() && !w.done() && !put_off(&w.key(), cx)
    }

    /// How it is doing, in a word, and the color of that.
    fn word(&self, w: &Who, cx: &App) -> (&'static str, Hsla) {
        let t = self.theme;
        if let (Who::Here(a), Some(v)) = (w, &self.voice)
            && v.agent == a.id
        {
            return (v.word(), t.ember);
        }
        let status = match w {
            Who::Here(a) if a.starts_later(cx) => return ("Waits", t.faint),
            Who::Here(a) => Some(a.info.status),
            Who::Behind(b) => b.status,
        };
        match status {
            Some(AgentStatus::NeedsYou) if self.is_loud(w, cx) => ("Needs you", t.ask_text),
            Some(AgentStatus::NeedsYou) => ("Later", t.modified),
            Some(AgentStatus::Working) => ("Working", t.ember),
            Some(AgentStatus::Done) => ("Done", if w.done() { t.added } else { t.faint }),
            Some(AgentStatus::Starting) => ("Starting", t.faint),
            Some(AgentStatus::Idle) => ("Ready", t.faint),
            Some(AgentStatus::Exited) => ("Ended", t.faint),
            None => ("Running", t.faint),
        }
    }

    /// Goes to a card's session, or to the agent named, and does something there.
    fn at_card(
        &mut self,
        to: &To,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match to {
            Some(view) => crate::workspace::sessions::go((self.window, view.clone()), then, cx),
            None => then(self, window, cx),
        }
    }

    /// What a card and a name have in common: a click goes there, a right click shows its menu,
    /// and what is in front there can be dragged to a pane.
    fn on_shelf(&self, c: &Card, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        let loud = c.agents.first().is_some_and(|w| self.is_loud(w, cx));
        let here = matches!(c.session, Some((_, _, None)));
        let first = c.agents.first().map(Aim::of);
        let id = SharedString::from(format!("card-{}", c.key()));
        let to = c.to();
        let card = div()
            .id(id)
            .flex()
            .flex_none()
            .cursor_pointer()
            .border_1()
            .border_color(match (here, loud) {
                (true, _) => t.accent,
                (_, true) => t.ask_line,
                _ => t.line,
            })
            .map(|d| match loud {
                true => d.bg(t.ask).text_color(t.ask_text),
                false => d.bg(t.plate).hover(|d| d.bg(t.popup)),
            });
        let card = match c.agents.first() {
            Some(Who::Here(a)) => {
                let id = a.id;
                let dragged = Dragged {
                    what: What::Tab(Item::Terminal(a.view.clone())),
                    title: a.info.name.clone().into(),
                    theme: t,
                };
                card.debug_selector(|| format!("card-{id}"))
                    // Only a pane of this session can take it.
                    .when(here, |d| {
                        d.on_drag(dragged, |d, _, _, cx| cx.new(|_| d.again()))
                    })
            }
            _ => card,
        };
        let menu = self.card_menu(c, cx);
        card.on_click(cx.listener(move |this, _, window, cx| {
            // To what matters there. Going to another one leaves it as it was, unless it asks.
            let aim = first.clone().filter(|_| here || loud);
            let show = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| match aim {
                Some(aim) => w.aim(&aim, window, cx),
                None => w.focus_pane(w.focused, window, cx),
            };
            match (&to, &first) {
                (Some(to), _) => this.at_card(to, show, window, cx),
                (None, Some(first)) => this.aim(first, window, cx),
                _ => {}
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.open_menu(e.position, menu.clone(), cx);
            }),
        )
    }

    fn aim(&mut self, at: &Aim, window: &mut Window, cx: &mut Context<Self>) {
        match at {
            Aim::Here(id) => self.show_agent(*id, window, cx),
            Aim::Behind(b) => self.go_to_agent(b.saved(), window, cx),
        }
    }

    fn is_down(&self, id: u64) -> bool {
        let item = self.agents.get(id).map(|a| Item::Terminal(a.view.clone()));
        item.and_then(|i| self.pane_of(&i)) == Some(SHELF)
    }

    fn up_or_down(&self, id: u64) -> Choice {
        if !self.is_down(id) {
            return Self::putting_down(id);
        }
        Choice::new("up", "Open in a pane", move |w, window, cx| {
            w.show_agent(id, window, cx);
        })
    }

    /// All that can be done with a session and its agents.
    fn card_menu(&self, c: &Card, cx: &App) -> Vec<Choice> {
        let Some((i, w, view)) = &c.session else {
            let behind = c.agents.first().and_then(Who::behind);
            return behind.map_or(vec![], |b| self.background_menu(b));
        };
        let mut menu = Vec::new();
        // Done there, whichever is in front by then.
        let there = |mut choice: Choice| {
            if let Some(view) = view.clone() {
                let run = choice.run.clone();
                choice.run = std::rc::Rc::new(move |this, window, cx| {
                    let run = run.clone();
                    let to = Some(view.clone());
                    this.at_card(&to, move |w, window, cx| run(w, window, cx), window, cx);
                });
            }
            choice
        };
        if view.is_some() {
            let go = Choice::new("right", "Switch to it", |_, _, _| ());
            menu.push(match i {
                0..9 => go.hint(format!("⌥⌘{}", i + 1)),
                _ => go,
            });
        }
        let first = c.agents.first().filter(|w| self.is_loud(w, cx));
        if let Some(key) = first.map(Who::key) {
            menu.push(Choice::new("history", "Later", move |_, _, cx| {
                cx.default_global::<Later>().0.insert(key.clone());
                cx.notify();
            }));
        }
        match c.agents.as_slice() {
            [] => {}
            [Who::Here(a)] => {
                menu.push(w.up_or_down(a.id));
                menu.extend(w.agent_menu(a.id));
            }
            all => menu.extend(all.iter().map(|who| {
                let aim = Aim::of(who);
                let image = program_icon(who.program());
                Choice::new(
                    image,
                    format!("Show {}", who.name()),
                    move |w, window, cx| {
                        w.aim(&aim, window, cx);
                    },
                )
            })),
        }
        let program = w.agents.program.clone();
        let title = hefest_core::model::agent::program(&program)
            .map_or(program.clone(), |p| p.title.to_string());
        menu.push(Choice::new(
            "plus",
            match view {
                Some(_) => format!("New {title} there"),
                None => format!("New {title} here"),
            },
            move |w, window, cx| w.new_agent(&program, window, cx),
        ));
        if w.git.repo.is_some()
            && let Some(root) = w.root.clone()
        {
            menu.push(Choice::new(
                "split",
                "Review changes",
                move |w, window, cx| {
                    w.open_diff(DiffTarget::Tree(root.clone()), window, cx);
                },
            ));
        }
        menu.push(Choice::new(
            "edit",
            "Rename the session…",
            |w, window, cx| {
                w.rename_session(window, cx);
            },
        ));
        let mut menu: Vec<Choice> = menu.into_iter().map(there).collect();
        if !self.beside(cx).is_empty() {
            let view = view.clone();
            menu.push(Choice::new(
                "close",
                "Close the session",
                move |w, window, cx| {
                    match &view {
                        // It can go without being looked at.
                        Some(view) => crate::workspace::sessions::close(view.clone(), window, cx),
                        None => w.close_session(window, cx),
                    }
                },
            ));
        }
        menu
    }

    fn name_of(&self, c: &Card) -> String {
        match (&c.session, c.agents.first()) {
            (Some((_, w, _)), _) => w.session_name(),
            (None, Some(w)) => w.name().to_string(),
            _ => String::new(),
        }
    }

    /// On a low shelf.
    pub fn draw_name(&self, c: &Card, cx: &Context<Self>) -> AnyElement {
        self.on_shelf(c, cx)
            .items_center()
            .gap_1p5()
            .h(px(self.theme.size.button))
            .max_w(px(LEAST))
            .px_2()
            .rounded(px(7.))
            .child(self.mark_of_card(c, cx))
            .child(div().min_w_0().truncate().child(self.name_of(c)))
            .into_any_element()
    }

    pub fn draw_card(&self, c: &Card, wide: f32, time: u64, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let first = c.agents.first();
        let loud = first.is_some_and(|w| self.is_loud(w, cx));
        let columns = columns(wide - 28., t, cx);
        let small = |d: gpui::Div| {
            d.flex_none()
                .h(px(2. * t.size.line))
                .overflow_hidden()
                .text_size(px(t.size.small))
                .line_height(px(t.size.line))
        };
        let words = match (first, c.agents.as_slice()) {
            (Some(w), _) if loud && w.request().is_some() => {
                let words = small(div()).font_family(t.size.mono);
                match w.request().map(|r| (r, two_lines(r, columns))) {
                    Some((_, Some((first, second)))) => words
                        .whitespace_nowrap()
                        .child(div().child(first.to_string()))
                        .child(div().child(second.to_string())),
                    // Its button shows all of it.
                    Some((r, None)) => words.child(r.what.clone()),
                    None => words,
                }
            }
            (Some(w), [_]) => {
                let (first, second) = self.says(w, cx);
                small(div())
                    .when(!loud, |d| d.text_color(t.dim))
                    .child(div().truncate().child(first))
                    .children(second.map(|s| div().truncate().text_color(t.faint).child(s)))
            }
            (Some(_), all) => {
                let rows = all
                    .iter()
                    .take(2)
                    .map(|w| self.draw_agent_line(c, w, loud, cx));
                small(div()).children(rows.collect::<Vec<_>>())
            }
            (None, _) => {
                let changed = c
                    .session
                    .as_ref()
                    .map_or(0, |(_, w, _)| w.git.changes.len());
                let changed = match changed {
                    0 => "Nothing changed yet".to_string(),
                    1 => "1 file changed".to_string(),
                    n => format!("{n} files changed"),
                };
                small(div())
                    .text_color(t.dim)
                    .child(div().truncate().child("No agent works here"))
                    .child(div().truncate().text_color(t.faint).child(changed))
            }
        };
        let state = first.map(|w| {
            let (word, color) = self.word(w, cx);
            div()
                .flex()
                .flex_none()
                .gap_1p5()
                .text_size(px(t.size.small))
                .child(div().text_color(color).child(word))
                .child(
                    div()
                        .when(!loud, |d| d.text_color(t.faint))
                        .child(ago(w.key().1, time)),
                )
        });
        let number = c.session.as_ref().map(|(i, ..)| *i);
        let menu = self.card_menu(c, cx);
        let who = match c.agents.as_slice() {
            // Its buttons need the room.
            _ if loud => None,
            [] => None,
            [w] => Some(icon(program_icon(w.program()), t.faint).into_any_element()),
            // Its buttons need the room.
            _ if wide < 340. => None,
            // Which programs, at a glance.
            all if self.lays_agents() => Some(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .children(all.iter().take(5).map(|w| {
                        let color = match () {
                            () if w.done() => t.added,
                            () if w.waits() => t.modified,
                            () if w.works() => t.ember,
                            () => t.faint,
                        };
                        icon(program_icon(w.program()), color)
                    }))
                    .when(all.len() > 5, |d| {
                        let more = div().text_size(px(t.size.small)).text_color(t.faint);
                        d.child(more.child(format!("+{}", all.len() - 5)))
                    })
                    .into_any_element(),
            ),
            all => Some(
                div()
                    .flex_none()
                    .text_size(px(t.size.small))
                    .text_color(t.faint)
                    .child(format!("{} agents", all.len()))
                    .into_any_element(),
            ),
        };
        self.on_shelf(c, cx)
            .flex_col()
            .gap(px(5.))
            .w(px(wide))
            .h_full()
            .px(px(13.))
            .py(px(11.))
            .rounded(px(10.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(px(t.size.line))
                    .child(self.mark_of_card(c, cx))
                    .child(
                        div()
                            .when_some(number, |d, i| d.debug_selector(|| format!("session-{i}")))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.name_of(c)),
                    )
                    .children(state),
            )
            .child(words)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    // Whatever there is no room for, the menu beside them has it, too.
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            .gap_1p5()
                            .children(self.card_buttons(c, loud, columns, cx)),
                    )
                    .children(who)
                    .child(
                        icon_button("card-more", "more", t)
                            .debug_selector(|| "card-more".into())
                            .tooltip(tip("All that can be done with it", "", t))
                            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_menu(e.position(), menu.clone(), cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// One of several in a session. A click goes to it.
    fn draw_agent_line(&self, c: &Card, w: &Who, loud: bool, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let (to, aim) = (c.to(), Aim::of(w));
        let (says, _) = self.says(w, cx);
        div()
            .id(SharedString::from(format!("line-{}", w.key().0)))
            .when_some(w.here(), |d, a| {
                d.debug_selector(|| format!("line-{}", a.id))
            })
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(t.size.line))
            .rounded(px(4.))
            .hover(|d| d.bg(t.hover))
            .child(self.mark_of(w, cx))
            .child(
                div()
                    .flex_none()
                    .max_w(px(LEAST / 2.))
                    .truncate()
                    .child(w.name().to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(!loud, |d| d.text_color(t.faint))
                    .child(says),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let aim = aim.clone();
                if let Some(to) = &to {
                    let show = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        w.aim(&aim, window, cx);
                    };
                    this.at_card(to, show, window, cx);
                }
            }))
            .into_any_element()
    }

    /// What it does, and what came of it.
    fn says(&self, w: &Who, cx: &App) -> (String, Option<String>) {
        match w {
            Who::Here(a) => {
                let detail = a.info.detail.trim();
                let first = match a.info.status {
                    _ if a.starts_later(cx) => LATER,
                    AgentStatus::Exited => "Has ended",
                    AgentStatus::Done if detail.is_empty() => "It waits for what is next",
                    AgentStatus::Starting => "Starts",
                    AgentStatus::Idle if detail.is_empty() => "Ready for a task",
                    _ if detail.is_empty() => "At work",
                    _ => detail,
                };
                let second = match a.changed() {
                    (0, ..) => a.info.folder.as_deref().map(place),
                    (1, a, r) => Some(format!("+{a} −{r} in 1 file")),
                    (n, a, r) => Some(format!("+{a} −{r} in {n} files")),
                };
                (first.to_string(), second)
            }
            Who::Behind(b) => {
                let detail = b.detail.trim();
                let first = if detail.is_empty() {
                    "In the background"
                } else {
                    detail
                };
                (first.to_string(), Some(place(&b.folder)))
            }
        }
    }

    fn card_buttons(
        &self,
        c: &Card,
        loud: bool,
        columns: usize,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let t = self.theme;
        let to = c.to();
        let here = matches!(to, Some(None));
        let first = c.agents.first();
        let aim = first.map(Aim::of);
        // Goes there, and to an agent that has something to say.
        let show = |name: &'static str, main: bool, aim: Option<Aim>| {
            let to = to.clone();
            button("show", name, main, t)
                .debug_selector(|| "card-show".into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let aim = aim.clone();
                    let show = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        if let Some(aim) = &aim {
                            w.aim(aim, window, cx);
                        }
                    };
                    this.at_card(to.as_ref().unwrap_or(&None), show, window, cx);
                }))
                .into_any_element()
        };
        let Some(w) = first else {
            if !here {
                return vec![show("Open", false, None)];
            }
            let program = self.agents.program.clone();
            let title = hefest_core::model::agent::program(&program)
                .map_or(program.clone(), |p| p.title.to_string());
            return vec![
                icon_label(
                    "start-here",
                    program_icon(&program),
                    format!("Start {title}"),
                    t,
                )
                .debug_selector(|| "card-start".into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.new_agent(&program, window, cx);
                }))
                .into_any_element(),
            ];
        };
        let key = w.key();
        let later = || {
            let (key, to, aim) = (key.clone(), to.clone(), aim.clone());
            button("later", if loud { "Later" } else { "Got it" }, false, t)
                .debug_selector(|| "card-later".into())
                .text_color(if loud { t.ask_text } else { t.text })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    // What is done has been noticed, that is all.
                    match &aim {
                        Some(Aim::Here(id)) if !loud => this.saw(&to, *id, cx),
                        _ => _ = cx.default_global::<Later>().0.insert(key.clone()),
                    }
                    cx.notify();
                }))
                .into_any_element()
        };
        if loud {
            let Some(r) = w.request() else {
                return vec![show("Answer", true, aim.clone()), later()];
            };
            let say =
                |id: &'static str, image: &'static str, name: &'static str, main: bool, said| {
                    let r = r.clone();
                    let color = if main { t.on_accent } else { t.ask_text };
                    button(id, "", main, t)
                        .debug_selector(|| id.into())
                        .pl(px(7.))
                        .text_color(color)
                        .child(icon(image, color))
                        .child(name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.answer(&r, said, cx);
                        }))
                        .into_any_element()
                };
            let first = match two_lines(r, columns) {
                Some(_) => say("card-allow", "check", "Allow once", true, Answer::Allow),
                None => show("Read it all", true, aim.clone()),
            };
            let no = say("card-deny", "close", "Deny", false, Answer::Deny);
            // On a narrow card it is in the menu.
            let later = (columns >= 40).then(later);
            return [first, no].into_iter().chain(later).collect();
        }
        let Who::Here(a) = w else {
            return vec![show("Open", false, aim)];
        };
        let mut out = Vec::new();
        let new = w.done();
        let session = c.session.as_ref().map(|(_, w, _)| *w);
        let folder = a.info.folder.clone();
        let folder = folder.or_else(|| session.and_then(|w| w.root.clone()));
        let repo = session.is_some_and(|w| w.git.repo.is_some());
        let folder = folder.filter(|_| repo && a.changed().0 > 0);
        if let Some(folder) = folder.filter(|_| a.info.status == AgentStatus::Done) {
            let (agent, to) = (a.id, to.clone());
            out.push(
                button("review", "Review changes", new, t)
                    .debug_selector(|| "card-review".into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let folder = folder.clone();
                        let show =
                            move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                                w.agents.saw(agent);
                                w.open_diff(DiffTarget::Tree(folder), window, cx);
                            };
                        this.at_card(to.as_ref().unwrap_or(&None), show, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        let item = Item::Terminal(a.view.clone());
        if new && !(here && self.is_shown(&item)) {
            let main = out.is_empty();
            out.push(show("Open", main, aim.clone()));
            out.push(later());
            return out;
        }
        if new {
            out.push(later());
        }
        if !here || self.is_down(a.id) {
            out.push(show("Open", false, aim.filter(|_| here)));
        } else {
            out.push(
                button("down", "Hide pane", false, t)
                    .debug_selector(|| "card-down".into())
                    .tooltip(tip("It works on, and its card stays", "", t))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.put_down(&item, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    fn saw(&mut self, to: &Option<To>, id: u64, cx: &mut Context<Self>) {
        match to {
            Some(Some(view)) => view.update(cx, |w, cx| {
                w.agents.saw(id);
                cx.notify();
            }),
            _ => self.agents.saw(id),
        }
    }
}
