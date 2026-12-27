//! Tasks: the panel with the project's own and those of the trackers, and the page of one.
//! In code they are tickets, because a task here is a command that runs or tests a project.

mod change;
mod page;
mod panel;
mod trackers;

pub use page::{TicketEvent, TicketView};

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

use crate::base::input::{Input, InputEvent, field};
use crate::base::sizes::{EDGE, INSET, ROUND};
use crate::base::theme::Theme;
use crate::base::ui::{
    button, chip, empty, icon, icon_label, panel_head, section_head, tip, tool_button,
};
use crate::frame::side::Section;
use crate::panes::Item;
use crate::views::markdown::{MARGIN, WIDEST};
use crate::views::preview::{PreviewEvent, PreviewView};
use crate::workspace::Workspace;
use crate::workspace::picker::Choice;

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
        self.side_shown() && self.section == Section::Tasks || !self.ticket_views().is_empty()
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
}
