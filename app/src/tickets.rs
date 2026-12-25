//! Tasks: the panel with the project's own and those of the trackers, and the page of one.
//! In code they are tickets, because a task here is a command that runs or tests a project.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    MouseButton, MouseDownEvent, Pixels, Point, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use hefest_core::TicketAt;
use hefest_core::config::{Connection, Listed, Service, Source};
use hefest_core::model::ticket::{Detail, Move, Stage, Ticket, on_the_web, one_line};
use hefest_git::GitError;
use hefest_preview::markdown::shown;
use hefest_sys::{Paths, trust};
use hefest_tracker::Tracker;
use hefest_tracker::desk::{self, Desk};
use hefest_tracker::own::Own;

use crate::input::{Input, InputEvent, field};
use crate::markdown_view::{MARGIN, WIDEST};
use crate::panes::Item;
use crate::picker::Choice;
use crate::preview::{PreviewEvent, PreviewView};
use crate::side::Section;
use crate::sizes::{EDGE, INSET, ROUND};
use crate::theme::Theme;
use crate::ui::{
    button, chip, empty, icon, icon_button, icon_label, panel_head, section_head, tip,
};
use crate::workspace::Workspace;

/// How often the project's own files are read while they are seen, and how often a tracker
/// is asked.
const LOOK: Duration = Duration::from_millis(2500);
const ASK: Duration = Duration::from_secs(90);
/// Drawn at once in one section; the filter finds the others.
const SHOWN: usize = 200;
/// Letters of a title in a tab.
const TAB: usize = 28;

type Tickets = Result<Vec<Ticket>, String>;

pub fn sign(stage: Stage) -> &'static str {
    match stage {
        Stage::Todo => "todo",
        Stage::Doing => "doing",
        Stage::Done => "done",
    }
}

fn color(stage: Stage, t: Theme) -> gpui::Hsla {
    match stage {
        Stage::Todo => t.dim,
        Stage::Doing => t.steel,
        Stage::Done => t.added,
    }
}

/// What a tab says: the key where it is short, else the title.
pub fn tab(ticket: &Ticket) -> String {
    let named = ticket.url.is_some();
    let text = if named { &ticket.key } else { &ticket.title };
    match text.char_indices().nth(TAB) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.clone(),
    }
}

fn same(a: &TicketAt, b: &TicketAt) -> bool {
    a.source == b.source && (&a.ticket.key, &a.ticket.id) == (&b.ticket.key, &b.ticket.id)
}

// ---- the page of one -------------------------------------------------------------------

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
    branch: Option<String>,
    text: Entity<PreviewView>,
    input: Entity<Input>,
    busy: bool,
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
    fn new(at: TicketAt, theme: Theme, cx: &mut Context<Self>) -> Self {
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
    fn show(&mut self, detail: Result<Detail, String>, cx: &mut Context<Self>) {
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
                                    .child(icon(
                                        crate::icons::small(sign(ticket.stage)),
                                        color(ticket.stage, t),
                                    ))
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
                                icon_button("again", "refresh", t)
                                    .tooltip(tip("Read it again", "", t))
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(TicketEvent::Again)),
                                    ),
                            )
                            .child(
                                icon_button("more", "more", t)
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

// ---- the panel -------------------------------------------------------------------------

pub struct TicketsState {
    /// None in windows without a home folder: then there are only the folders' own.
    desk: Option<Desk>,
    pub listed: Vec<Listed>,
    branches: Vec<String>,
    /// When each tracker was asked last.
    asked: Vec<(Source, Instant)>,
    /// What is wrong with the file of trackers.
    wrong: Option<String>,
    /// Sections that are folded up, and those that show what is done.
    folded: Vec<Source>,
    with_done: Vec<Source>,
    watching: bool,
    input: Entity<Input>,
    _events: Subscription,
}

impl TicketsState {
    pub fn new(paths: Option<&Paths>, t: Theme, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| Input::new("Filter tasks", false, t, cx));
        let events = cx.subscribe(&input, |this, input, e, cx| match e {
            InputEvent::Changed => cx.notify(),
            InputEvent::Escape => input.update(cx, |i, cx| i.set("", cx)),
            InputEvent::Enter => this.open_first(cx),
        });
        Self {
            desk: paths.map(|p| Desk::new(&p.config_dir, &p.data_dir)),
            listed: Vec::new(),
            branches: Vec::new(),
            asked: Vec::new(),
            wrong: None,
            folded: Vec::new(),
            with_done: Vec::new(),
            watching: false,
            input,
            _events: events,
        }
    }

    pub fn set_theme(&self, t: Theme, cx: &mut App) {
        self.input.update(cx, |i, _| i.theme = t);
    }

    #[cfg(test)]
    pub fn works_on(&self, branch: &str) -> bool {
        self.branches.iter().any(|b| b == branch)
    }

    pub fn input_focus(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }

    /// Those of a section that the filter lets through, by how far they are. Then how many
    /// are done and not shown.
    fn seen<'a>(&self, l: &'a Listed, words: &str) -> (Vec<&'a Ticket>, usize) {
        let all = l.tickets.as_ref().and_then(|t| t.as_ref().ok());
        let found = all.into_iter().flatten().filter(|t| t.matches(words));
        let mut found: Vec<&Ticket> = found.collect();
        found.sort_by_key(|t| t.stage);
        if !words.is_empty() || self.with_done.contains(&l.source) {
            return (found, 0);
        }
        let open = found.partition_point(|t| t.stage != Stage::Done);
        let done = found.len() - open;
        found.truncate(open);
        (found, done)
    }
}

/// Puts something into a list, or takes it out.
fn flip(all: &mut Vec<Source>, one: &Source) {
    match all.iter().position(|s| s == one) {
        Some(i) => drop(all.remove(i)),
        None => all.push(one.clone()),
    }
}

impl Workspace {
    fn ticket_views(&self) -> Vec<Entity<TicketView>> {
        let ours = self.items().filter_map(|i| match i {
            Item::Ticket(v) => Some(v.clone()),
            _ => None,
        });
        ours.collect()
    }

    /// Does something with a source, off the main thread.
    fn with_source<T: Send + 'static>(
        &self,
        source: Source,
        work: impl FnOnce(&dyn Tracker) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let desk = self.tickets.desk.clone();
        self.job(
            move || desk::tracker(desk.as_ref(), &source).and_then(|t| work(&*t)),
            done,
            cx,
        );
    }

    // ---- reading -----------------------------------------------------------------------

    fn tickets_are_seen(&self) -> bool {
        self.sidebar && self.section == Section::Tasks || !self.ticket_views().is_empty()
    }

    /// Reads the sources, and again every few seconds as long as they are seen.
    pub fn watch_tickets(&mut self, cx: &mut Context<Self>) {
        self.look_at_tickets(cx);
        if std::mem::replace(&mut self.tickets.watching, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let seen = this.update(cx, |this, cx| {
                    let seen = this.tickets_are_seen();
                    this.tickets.watching = seen;
                    if seen {
                        this.look_at_tickets(cx);
                    }
                    seen
                });
                if !matches!(seen, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn look_at_tickets(&mut self, cx: &mut Context<Self>) {
        let folders = self.folders();
        let repos: Vec<_> = self.repos().filter_map(|(_, g)| g.repo.clone()).collect();
        let desk = self.tickets.desk.clone();
        self.job(
            move || {
                let (sources, wrong) = match desk {
                    Some(desk) => desk.sources(&folders),
                    None => (folders.into_iter().map(Source::Own).collect(), None),
                };
                let read = |source: Source| {
                    let own = match &source {
                        Source::Own(folder) => Some(Own::new(folder).list()),
                        Source::Tracker(_) => None,
                    };
                    (source, own)
                };
                let all: Vec<_> = sources.into_iter().map(read).collect();
                let trees = repos.iter().filter_map(|r| r.worktrees().ok()).flatten();
                let branches: Vec<String> = trees.filter_map(|w| w.branch).collect();
                (all, branches, wrong)
            },
            |this, (all, branches, wrong), _, cx| this.looked_at(all, branches, wrong, cx),
            cx,
        );
    }

    fn looked_at(
        &mut self,
        all: Vec<(Source, Option<Tickets>)>,
        branches: Vec<String>,
        wrong: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let known = std::mem::take(&mut self.tickets.listed);
        let kept = |source: &Source| {
            let old = known.iter().find(|l| l.source == *source);
            old.and_then(|l| l.tickets.clone())
        };
        let listed = all.into_iter().map(|(source, own)| Listed {
            tickets: own.or_else(|| kept(&source)),
            source,
        });
        let listed: Vec<Listed> = listed.collect();
        let changed = listed != known;
        self.tickets.listed = listed;
        if changed || branches != self.tickets.branches || wrong != self.tickets.wrong {
            self.tickets.branches = branches;
            self.tickets.wrong = wrong;
            cx.notify();
        }
        self.follow_tickets(cx);
        self.ask_trackers(cx);
    }

    /// Open pages follow what the lists say.
    fn follow_tickets(&mut self, cx: &mut Context<Self>) {
        for view in self.ticket_views() {
            let v = view.read(cx);
            let ticket = &v.at.ticket;
            let branch = self.tickets.branches.iter().find(|b| ticket.is_on(b));
            let branch = branch.cloned();
            let listed = self.tickets.listed.iter().find(|l| l.source == v.at.source);
            let listed = listed.and_then(|l| l.tickets.as_ref()?.as_ref().ok());
            let now = listed.and_then(|all| {
                all.iter()
                    .find(|t| (&t.key, &t.id) == (&ticket.key, &ticket.id))
            });
            let own = matches!(v.at.source, Source::Own(_));
            let looks = |t: &Ticket| (t.title.clone(), t.stage, t.status.clone());
            let other = now
                .is_some_and(|now| looks(now) != looks(ticket) || own && now.body != ticket.body);
            let again = other && !v.busy;
            if view.read(cx).branch != branch {
                view.update(cx, |v, cx| {
                    v.branch = branch;
                    cx.notify();
                });
            }
            if again {
                self.read_ticket(&view, cx);
            }
        }
    }

    /// Asks the trackers that were not asked for a while.
    fn ask_trackers(&mut self, cx: &mut Context<Self>) {
        let listed = self.tickets.listed.iter();
        let sources: Vec<Source> = listed.map(|l| l.source.clone()).collect();
        self.tickets.asked.retain(|(s, _)| sources.contains(s));
        for source in sources {
            let mut asked = self.tickets.asked.iter();
            let lately = asked.any(|(s, at)| *s == source && at.elapsed() < ASK);
            if lately || matches!(source, Source::Own(_)) {
                continue;
            }
            self.tickets.asked.retain(|(s, _)| *s != source);
            self.tickets.asked.push((source.clone(), Instant::now()));
            self.with_source(
                source.clone(),
                |tracker| tracker.list(),
                move |this, tickets, _, cx| this.listed(&source, tickets, cx),
                cx,
            );
        }
    }

    fn listed(&mut self, source: &Source, tickets: Tickets, cx: &mut Context<Self>) {
        let mut listed = self.tickets.listed.iter_mut();
        let Some(l) = listed.find(|l| l.source == *source) else {
            return;
        };
        // What was read before says more than that it cannot be read just now.
        if let (Err(e), Some(Ok(_))) = (&tickets, &l.tickets) {
            let e = e.clone();
            return self.say_only(&e, e.clone(), cx);
        }
        l.tickets = Some(tickets);
        self.follow_tickets(cx);
        cx.notify();
    }

    fn ask_again(&mut self, source: Option<&Source>, cx: &mut Context<Self>) {
        self.tickets
            .asked
            .retain(|(s, _)| source.is_some_and(|source| s != source));
        self.look_at_tickets(cx);
    }

    fn read_ticket(&mut self, view: &Entity<TicketView>, cx: &mut Context<Self>) {
        let at = view.update(cx, |v, _| {
            v.busy = true;
            v.at.clone()
        });
        let view = view.clone();
        self.with_source(
            at.source,
            move |tracker| tracker.open(&at.ticket),
            move |_, detail, _, cx| view.update(cx, |v, cx| v.show(detail, cx)),
            cx,
        );
    }

    // ---- opening and changing ----------------------------------------------------------

    pub fn open_ticket(&mut self, at: TicketAt, window: &mut Window, cx: &mut Context<Self>) {
        let views = self.ticket_views();
        if let Some(open) = views.into_iter().find(|v| same(&v.read(cx).at, &at)) {
            return self.show(&Item::Ticket(open), window, cx);
        }
        let theme = self.theme;
        let view = cx.new(|cx| TicketView::new(at, theme, cx));
        let events = cx.subscribe_in(&view, window, Self::on_ticket);
        self.subscriptions.push(events);
        let pane = self.main_pane();
        self.add(Item::Ticket(view.clone()), pane, window, cx);
        self.read_ticket(&view, cx);
        self.watch_tickets(cx);
    }

    /// The first one the filter finds.
    fn open_first(&mut self, cx: &mut Context<Self>) {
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
            TicketEvent::Say(text) => {
                let (text, ticket) = (text.clone(), at.ticket.clone());
                let view = view.clone();
                let source = at.source.clone();
                self.with_source(
                    at.source,
                    move |tracker| tracker.say(&ticket, &text),
                    move |this, said, _, cx| {
                        view.update(cx, |v, cx| {
                            v.busy = false;
                            if said.is_ok() {
                                v.input.update(cx, |i, cx| i.set("", cx));
                            }
                            cx.notify();
                        });
                        match said {
                            Ok(()) => {
                                this.read_ticket(&view, cx);
                                this.ask_again(Some(&source), cx);
                            }
                            // What was written stays in the field.
                            Err(e) => this.warn(e, cx),
                        }
                    },
                    cx,
                );
            }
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
    fn ask_move(&mut self, at: TicketAt, place: Point<Pixels>, cx: &mut Context<Self>) {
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

    fn show_source(&mut self, at: &TicketAt, window: &mut Window, cx: &mut Context<Self>) {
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
    fn start_choices(&self, at: &TicketAt) -> Vec<Choice> {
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
        let mut names = vec!["claude".to_string(), "copilot".to_string()];
        names.extend(self.config.agents.custom.keys().cloned());
        let titled = |name: &str| match name {
            "claude" => ("agent", "Claude".to_string()),
            "copilot" => ("copilot", "Copilot".to_string()),
            other => ("agent", other.to_string()),
        };
        let there = self.tickets.branches.iter().any(|b| at.ticket.is_on(b));
        let place = if there { "its worktree" } else { "a worktree" };
        let mut menu = Vec::new();
        for name in names.iter().filter(|_| repo) {
            let (image, title) = titled(name);
            let title = format!("{title} in {place}");
            menu.push(start(image, title, Some(name.clone()), true));
        }
        for name in &names {
            let (image, title) = titled(name);
            let title = format!("{title} in {here}");
            menu.push(start(image, title, Some(name.clone()), false));
        }
        if repo && !there {
            menu.push(start("trees", "Only make a worktree".into(), None, true));
        }
        menu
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
                            this.open_ticket(TicketAt { source, ticket }, window, cx);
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

    fn remove_ticket(&mut self, at: &TicketAt, window: &mut Window, cx: &mut Context<Self>) {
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

    // ---- trackers ----------------------------------------------------------------------

    pub fn connect_tracker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_address("", window, cx);
    }

    fn ask_address(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<&str> = Service::ALL.iter().map(|s| s.label()).collect();
        let note = format!(
            "For {}: open the project there and copy the address, such as {}",
            names.join(", "),
            Service::Jira.example()
        );
        self.ask_text(
            "Address of the project in your tracker",
            text,
            0..text.len(),
            &note,
            |this, address, window, cx| match Connection::from_address(&address) {
                Ok(to) if to.wants_user() => this.ask_account(to, window, cx),
                Ok(to) => this.ask_token(to, window, cx),
                Err(e) => {
                    this.warn(e, cx);
                    this.ask_address(&address, window, cx);
                }
            },
            window,
            cx,
        );
    }

    fn ask_account(&mut self, to: Connection, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            format!("Your account at {}", to.url.trim_start_matches("https://")),
            "",
            0..0,
            "The email address you sign in with. Jira Cloud wants it beside the token.",
            move |this, user, window, cx| {
                let to = Connection { user, ..to.clone() };
                this.ask_token(to, window, cx);
            },
            window,
            cx,
        );
    }

    fn ask_token(&mut self, to: Connection, window: &mut Window, cx: &mut Context<Self>) {
        let note = format!(
            "{}. It is kept on this computer and sent only to {}.",
            to.service.token(),
            to.url
        );
        self.ask_secret(
            format!("Token for {} in {}", to.project, to.service.label()),
            &note,
            move |this, token, _, cx| {
                let Some(desk) = this.tickets.desk.clone() else {
                    return this.warn("There is no home folder to keep it in".into(), cx);
                };
                let to = to.clone();
                this.say(format!("Asking {}…", to.service.label()), cx);
                this.job(
                    move || desk.connect(to, &token),
                    |this, name, window, cx| match name {
                        Ok(name) => {
                            this.say(format!("Connected {name}"), cx);
                            this.show_section(Section::Tasks, window, cx);
                            this.ask_again(None, cx);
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

    fn drop_tracker(&mut self, c: Arc<Connection>, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(
            &format!("Disconnect {}?", c.name),
            &format!(
                "Nothing changes in {}. Its token is deleted from this computer.",
                c.service.label()
            ),
            "Disconnect",
            move |this, _, cx| {
                let Some(desk) = this.tickets.desk.clone() else {
                    return;
                };
                this.job(
                    move || desk.drop(&c),
                    |this, gone, _, cx| {
                        if let Err(e) = gone {
                            this.warn(e, cx);
                        }
                        this.ask_again(None, cx);
                    },
                    cx,
                );
            },
            window,
            cx,
        );
    }

    // ---- menus -------------------------------------------------------------------------

    /// What the page of a ticket has no button for.
    fn more_choices(&self, at: &TicketAt) -> Vec<Choice> {
        let mut menu = Vec::new();
        if let Some(url) = at.ticket.url.clone() {
            menu.push(Choice::new("copy", "Copy its address", move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
            }));
        }
        let branch = at.ticket.branch();
        menu.push(Choice::new(
            "branch",
            "Copy a name for its branch",
            move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(branch.clone()));
            },
        ));
        if matches!(at.source, Source::Own(_)) {
            let at = at.clone();
            menu.push(Choice::new("trash", "Delete…", move |w, window, cx| {
                w.remove_ticket(&at, window, cx);
            }));
        }
        menu
    }

    fn ticket_menu(&self, at: &TicketAt) -> Vec<Choice> {
        let mut menu = self.start_choices(at);
        let shown = at.clone();
        let (image, title) = match &at.source {
            Source::Own(_) => ("edit", "Edit the file".to_string()),
            Source::Tracker(c) => ("globe", format!("Open in {}", c.service.label())),
        };
        menu.push(Choice::new(image, title, move |w, window, cx| {
            w.show_source(&shown, window, cx);
        }));
        menu.extend(self.more_choices(at));
        menu
    }

    fn source_menu(&self, source: &Source) -> Vec<Choice> {
        let (new, again) = (source.clone(), source.clone());
        let mut menu = vec![
            Choice::new("plus", "New task…", move |w, window, cx| {
                w.new_ticket(Some(new.clone()), window, cx);
            }),
            Choice::new("refresh", "Read again", move |w, _, cx| {
                w.ask_again(Some(&again), cx);
            }),
        ];
        if let Source::Tracker(c) = source {
            let c = c.clone();
            menu.push(Choice::new(
                "close",
                "Disconnect…",
                move |w, window, cx| {
                    w.drop_tracker(c.clone(), window, cx);
                },
            ));
        }
        menu
    }

    // ---- drawing -----------------------------------------------------------------------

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
                    .child(icon(
                        crate::icons::small(sign(ticket.stage)),
                        color(ticket.stage, t),
                    ))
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
                icon_button("new", "plus", t)
                    .debug_selector(|| format!("new-ticket-{i}"))
                    .tooltip(tip("New task", "", t))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.new_ticket(Some(new.clone()), window, cx);
                    })),
            )
            .child(
                icon_button("more", "more", t)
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
                        icon_button("connect", "plug", t)
                            .tooltip(tip("Connect a tracker", "", t))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.connect_tracker(window, cx);
                            })),
                    )
                    .child(
                        icon_button("read-again", "refresh", t)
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
