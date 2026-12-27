//! Opening tasks, changing them, and starting an agent on one.

use futures::channel::oneshot;
use gpui::Task;

use super::*;

impl Workspace {
    pub fn open_ticket(&mut self, at: TicketAt, window: &mut Window, cx: &mut Context<Self>) {
        self.ticket_page(at, window, cx);
    }

    /// Its page, with the cursor in the description.
    pub fn edit_ticket(&mut self, at: TicketAt, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.ticket_page(at, window, cx);
        view.update(cx, |v, cx| v.edit(window, cx));
    }

    fn ticket_page(
        &mut self,
        at: TicketAt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TicketView> {
        let views = self.ticket_views();
        if let Some(open) = views.into_iter().find(|v| same(&v.read(cx).at, &at)) {
            self.show(&Item::Ticket(open.clone()), window, cx);
            return open;
        }
        let theme = self.theme;
        let view = cx.new(|cx| TicketView::new(at, theme, window, cx));
        let events = cx.subscribe_in(&view, window, Self::on_ticket);
        self.subscriptions.push(events);
        let pane = self.main_pane();
        self.add(Item::Ticket(view.clone()), pane, window, cx);
        self.read_ticket(&view, cx);
        self.watch_tickets(cx);
        view
    }

    /// Writes what was changed on its page. The task ends with whether it is there.
    pub fn save_ticket(&mut self, view: &Entity<TicketView>, cx: &mut Context<Self>) -> Task<bool> {
        let Some((old, new)) = view.update(cx, |v, cx| v.begin_save(cx)) else {
            return Task::ready(true);
        };
        let (done, wait) = oneshot::channel();
        let at = view.read(cx).at.clone();
        let (view, ticket) = (view.clone(), at.ticket);
        let source = at.source.clone();
        self.with_source(
            at.source,
            move |tracker| tracker.change(&ticket, &old, &new),
            move |this, saved, window, cx| {
                view.update(cx, |v, cx| v.saved(saved.is_ok(), window, cx));
                let _ = done.send(saved.is_ok());
                match saved {
                    Ok(()) => {
                        this.read_ticket(&view, cx);
                        this.ask_again(Some(&source), cx);
                    }
                    // What was written stays in the fields.
                    Err(e) => this.warn(e, cx),
                }
            },
            cx,
        );
        cx.background_executor()
            .spawn(async move { wait.await.unwrap_or(false) })
    }

    /// The first one the filter finds.
    pub fn open_first(&mut self, cx: &mut Context<Self>) {
        let words = self.tickets.input.read(cx).text().trim().to_string();
        let first = self.tickets.listed.iter().find_map(|l| {
            let ticket = self.tickets.seen(l, &words).0.first().copied()?.clone();
            Some(TicketAt {
                source: l.source.clone(),
                ticket: Box::new(ticket),
            })
        });
        let window = self.window;
        if let Some(at) = first {
            cx.spawn(async move |this, cx| {
                let _ = window.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| this.open_ticket(at, window, cx))
                });
            })
            .detach();
        }
    }

    fn on_ticket(
        &mut self,
        view: &Entity<TicketView>,
        e: &TicketEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = view.read(cx).at.clone();
        match e {
            TicketEvent::Move(place) => self.ask_move(at, *place, cx),
            TicketEvent::Start(place) => {
                let menu = self.start_choices(&at);
                self.open_menu(*place, menu, cx);
            }
            TicketEvent::More(place) => {
                let menu = self.more_choices(&at);
                self.open_menu(*place, menu, cx);
            }
            TicketEvent::Show => self.show_source(&at, window, cx),
            TicketEvent::Again => self.read_ticket(view, cx),
            TicketEvent::Web(url) => cx.open_url(url),
            TicketEvent::Open(path) => self.open_file(path, window, cx),
            TicketEvent::Save => self.save_ticket(view, cx).detach(),
            TicketEvent::Say(text) => self.say(text.clone(), cx),
        }
    }

    /// Changes a ticket, then reads it and its list again.
    fn change_ticket(&mut self, at: TicketAt, to: Move, cx: &mut Context<Self>) {
        let ticket = at.ticket.clone();
        let said = format!("{} is {} now", tab(&ticket), one_line(&to.name));
        self.with_source(
            at.source.clone(),
            move |tracker| tracker.set(&ticket, &to),
            move |this, done, _, cx| {
                match done {
                    Ok(()) => this.say(said, cx),
                    Err(e) => this.warn(e, cx),
                }
                let views = this.ticket_views();
                if let Some(view) = views.iter().find(|v| same(&v.read(cx).at, &at)) {
                    this.read_ticket(view, cx);
                }
                this.ask_again(Some(&at.source), cx);
            },
            cx,
        );
    }

    /// Asks which status it gets, of those it can get now.
    pub fn ask_move(&mut self, at: TicketAt, place: Point<Pixels>, cx: &mut Context<Self>) {
        let menu = |at: &TicketAt, moves: Vec<Move>| -> Vec<Choice> {
            let one = |to: Move| {
                let at = at.clone();
                Choice::new(sign(to.stage), one_line(&to.name), move |w, _, cx| {
                    w.change_ticket(at.clone(), to.clone(), cx);
                })
            };
            moves.into_iter().map(one).collect()
        };
        if matches!(at.source, Source::Own(_)) {
            let others = Stage::ALL.into_iter().filter(|s| *s != at.ticket.stage);
            let menu = menu(&at, others.map(Move::plain).collect());
            return self.open_menu(place, menu, cx);
        }
        let ticket = at.ticket.clone();
        self.with_source(
            at.source.clone(),
            move |tracker| tracker.open(&ticket),
            move |this, detail, _, cx| match detail {
                Ok(d) if d.moves.is_empty() => {
                    let text = format!("{} cannot get another status now", at.ticket.key);
                    this.say(text, cx);
                }
                Ok(d) => {
                    let menu = menu(&at, d.moves);
                    this.open_menu(place, menu, cx);
                }
                Err(e) => this.warn(e, cx),
            },
            cx,
        );
    }

    pub fn show_source(&mut self, at: &TicketAt, window: &mut Window, cx: &mut Context<Self>) {
        match (&at.source, &at.ticket.url) {
            (Source::Own(folder), _) => match Own::new(folder).file(&at.ticket.id) {
                Ok(path) => self.open_text(&path, window, cx),
                Err(e) => self.warn(e, cx),
            },
            (_, Some(url)) if on_the_web(url) => cx.open_url(url),
            _ => self.say("It has no page of its own".into(), cx),
        }
    }

    /// Where the code is that a ticket is about: its own folder, else the repository shown.
    fn folder_of(&self, at: &TicketAt) -> PathBuf {
        match &at.source {
            Source::Own(folder) => folder.clone(),
            Source::Tracker(_) => {
                let repo = self.git.repo.as_ref().map(|r| r.workdir().to_path_buf());
                repo.unwrap_or_else(|| self.home())
            }
        }
    }

    /// Who works on it, and where.
    pub fn start_choices(&self, at: &TicketAt) -> Vec<Choice> {
        let folder = self.folder_of(at);
        let repo = {
            let mut repos = self.repos().filter_map(|(_, g)| g.repo.as_ref());
            repos.any(|r| folder.starts_with(r.workdir()))
        };
        let here = Source::Own(folder).name();
        let start = |image, title: String, agent: Option<String>, apart: bool| {
            let at = at.clone();
            Choice::new(image, title, move |w, _, cx| {
                w.start_on(&at, agent.clone(), apart, cx);
            })
        };
        let programs = self.programs();
        let there = self.tickets.branches.iter().any(|b| at.ticket.is_on(b));
        let place = if there { "its worktree" } else { "a worktree" };
        let mut menu = Vec::new();
        for (name, image, title) in programs.iter().filter(|_| repo) {
            let title = format!("{title} in {place}");
            menu.push(start(image, title, Some(name.clone()), true));
        }
        for (name, image, title) in &programs {
            let title = format!("{title} in {here}");
            menu.push(start(image, title, Some(name.clone()), false));
        }
        if repo && !there {
            menu.push(start("trees", "Only make a worktree".into(), None, true));
        }
        let at = at.clone();
        menu.push(Choice::new(
            "file-text",
            "Write a spec first",
            move |w, _, cx| {
                w.spec_for(&at, cx);
            },
        ));
        menu
    }

    /// Has a spec written of what the ticket says.
    fn spec_for(&mut self, at: &TicketAt, cx: &mut Context<Self>) {
        let ticket = at.ticket.clone();
        self.with_source(
            at.source.clone(),
            move |tracker| tracker.open(&ticket),
            |this, detail, _, cx| match detail {
                Ok(d) => {
                    // Others may have written it: the user reads it, and sends it.
                    let about = Some(d.ticket.title.clone());
                    this.begin_spec(d.told("The task", shown), about, false, cx);
                }
                Err(e) => this.warn(e, cx),
            },
            cx,
        );
    }

    fn start_on(
        &mut self,
        at: &TicketAt,
        agent: Option<String>,
        apart: bool,
        cx: &mut Context<Self>,
    ) {
        let (folder, ticket) = (self.folder_of(at), at.ticket.clone());
        if !apart {
            let Some(agent) = agent else { return };
            self.with_source(
                at.source.clone(),
                move |tracker| tracker.open(&ticket),
                move |this, detail, window, cx| match detail {
                    Ok(d) => {
                        this.start_agent_on(&agent, folder, Some(d.request(shown)), window, cx);
                    }
                    Err(e) => this.warn(e, cx),
                },
                cx,
            );
            return;
        }
        let branch = ticket.branch();
        self.say(format!("Making a worktree for {branch}…"), cx);
        let trusts = self.paths.as_ref().map(|p| trust::file(&p.data_dir));
        let (desk, source, asks) = (
            self.tickets.desk.clone(),
            at.source.clone(),
            agent.is_some(),
        );
        self.in_repo(
            &folder,
            move |repo| {
                // First what may fail without a trace.
                let ask = if asks {
                    let detail =
                        desk::tracker(desk.as_ref(), &source).and_then(|t| t.open(&ticket));
                    Some(detail.map_err(GitError::Failed)?.request(shown))
                } else {
                    None
                };
                let tree = repo.tree_for(&branch, |b| ticket.is_on(b))?;
                // Any other one keeps the answer it has, or is asked about.
                if let Some(file) = trusts.filter(|_| tree.begun) {
                    let kept = trust::keep(&file, &tree.path, true);
                    kept.map_err(|e| GitError::Io(e.to_string()))?;
                }
                Ok((tree.path, ask))
            },
            move |this, (path, ask), window, cx| {
                match agent {
                    Some(agent) => this.start_agent_on(&agent, path, ask, window, cx),
                    None if this.is_apart(&path, window, cx) => {
                        crate::workspace::sessions::open(path, |_, _, _| (), window, cx);
                    }
                    None => this.say(format!("Made {}", path.display()), cx),
                }
                this.look_at_tickets(cx);
            },
            cx,
        );
    }

    /// `source`: none is the folder in front.
    pub fn new_ticket(
        &mut self,
        source: Option<Source>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = source.or_else(|| Some(Source::Own(self.folder_here(cx)?)));
        let Some(source) = source else {
            return self.say("Open a folder first".into(), cx);
        };
        let note = match &source {
            Source::Own(folder) => {
                let name = Source::Own(folder.clone()).name();
                format!("A file in .hefest/tasks of {name}. Share it through git, or keep it.")
            }
            Source::Tracker(c) => format!("In {}, for all who can see it.", c.service.label()),
        };
        self.ask_text(
            format!("Title of the new task in {}", source.name()),
            "",
            0..0,
            &note,
            move |this, title, _, cx| {
                let source = source.clone();
                this.with_source(
                    source.clone(),
                    move |tracker| tracker.create(&title, ""),
                    move |this, made, window, cx| match made {
                        Ok(ticket) => {
                            this.ask_again(Some(&source), cx);
                            let ticket = Box::new(ticket);
                            this.edit_ticket(TicketAt { source, ticket }, window, cx);
                        }
                        Err(e) => this.warn(e, cx),
                    },
                    cx,
                );
            },
            window,
            cx,
        );
    }

    pub fn remove_ticket(&mut self, at: &TicketAt, window: &mut Window, cx: &mut Context<Self>) {
        let Source::Own(folder) = at.source.clone() else {
            return;
        };
        let at = at.clone();
        self.confirm(
            &format!("Delete the task “{}”?", at.ticket.title),
            "Its file is deleted.",
            "Delete",
            move |this, window, cx| {
                if let Err(e) = Own::new(&folder).delete(&at.ticket.id) {
                    return this.warn(e, cx);
                }
                let views = this.ticket_views();
                if let Some(v) = views.into_iter().find(|v| same(&v.read(cx).at, &at)) {
                    this.remove(&Item::Ticket(v), window, cx);
                }
                this.look_at_tickets(cx);
            },
            window,
            cx,
        );
    }
}
