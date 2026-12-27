//! The tasks view: reading the sources while it is seen, changing tickets, connecting
//! trackers, and putting an agent to work on a ticket.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hefest_core::config::{Connection, Listed, Source};
use hefest_core::model::ticket::{Detail, Draft, Ticket, on_the_web, one_line};
use hefest_core::{PaneId, PaneKind, TicketAt};
use hefest_git::{GitError, Repo};
use hefest_preview::markdown::shown;
use hefest_sys::files;
use hefest_tracker::Tracker;
use hefest_tracker::desk::{self, Desk};
use hefest_tracker::own::Own;
use hefest_tui_state::{Action, Choice, Choose, PromptKind, StatusLevel, TicketCommand};
use hefest_tui_view::{PaneMsg, TicketPage};

use super::App;
use super::trees::TreesReply;
use crate::services::AppMsg;

/// How often the project's own files are read while they are seen, and how often a tracker
/// is asked.
const LOOK: Duration = Duration::from_millis(2500);
const ASK: Duration = Duration::from_secs(90);

type Tickets = Result<Vec<Ticket>, String>;

#[derive(Debug)]
pub enum TicketsReply {
    /// The sources there are, with the tickets of those that are files.
    Sources {
        all: Vec<(Source, Option<Tickets>)>,
        branches: Vec<String>,
        wrong: Option<String>,
    },
    Listed(Source, Tickets),
    Read(TicketAt, Result<Arc<TicketPage>, String>),
    /// Which statuses it can get.
    Moves(TicketAt, Result<Box<Detail>, String>),
    /// The request for an agent that starts in a folder.
    Request {
        agent: String,
        folder: PathBuf,
        ask: Result<String, String>,
    },
    /// A file with its title and description, to be changed in the editor.
    Draft(TicketAt, Result<(PathBuf, Draft), String>),
    /// What was in that file is in the tracker now.
    Sent(PathBuf, Draft),
    /// Something was changed there.
    Done(Option<Source>, Result<String, String>),
}

#[derive(Debug, Default)]
pub struct TicketsState {
    /// None in tests that do not set it: then there are only the folders' own.
    desk: Option<Desk>,
    listed: Vec<Listed>,
    branches: Arc<Vec<String>>,
    /// When each tracker was asked last.
    asked: Vec<(Source, Instant)>,
    wrong: Option<String>,
    /// The descriptions of trackers that are open in the editor, and what the trackers have.
    drafts: Vec<(PathBuf, TicketAt, Draft)>,
    pub next_look: Option<Instant>,
}

impl App {
    pub fn set_tracker_dirs(&mut self, config_dir: &Path, data_dir: &Path) {
        self.tickets.desk = Some(Desk::new(config_dir, data_dir));
    }

    fn ticket_panes(&self) -> Vec<PaneId> {
        let panes = self.state.panes.iter();
        let ours = panes.filter(|(_, k)| **k == PaneKind::Tickets);
        ours.map(|(id, _)| *id).collect()
    }

    /// Runs `job` off the UI thread.
    fn tickets_job(&self, job: impl FnOnce() -> TicketsReply + Send + 'static) {
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(AppMsg::Tickets(job()));
        });
    }

    /// Does something with a source, off the UI thread.
    fn with_source(
        &self,
        source: Source,
        job: impl FnOnce(Result<Box<dyn Tracker>, String>) -> TicketsReply + Send + 'static,
    ) {
        let desk = self.tickets.desk.clone();
        self.tickets_job(move || job(desk::tracker(desk.as_ref(), &source)));
    }

    /// Reads the sources if a pane shows them, and says when to do so again.
    pub(super) fn look_at_tickets(&mut self) {
        self.tickets.next_look = None;
        let panes = self.ticket_panes();
        if panes.is_empty() {
            return;
        }
        self.tickets.next_look = Some(Instant::now() + LOOK);
        let shown = self.state.tab().root.leaves();
        if !panes.iter().any(|id| shown.contains(id)) {
            return;
        }
        let folders: Vec<PathBuf> = self.folders().cloned().collect();
        let repos: Vec<_> = self
            .git
            .iter()
            .filter_map(|(_, g)| g.repo.clone())
            .collect();
        let desk = self.tickets.desk.clone();
        self.tickets_job(move || {
            let (all, wrong) = desk::look(desk.as_ref(), folders);
            let trees = repos.iter().filter_map(|r| r.worktrees().ok()).flatten();
            TicketsReply::Sources {
                all,
                branches: trees.filter_map(|w| w.branch).collect(),
                wrong,
            }
        });
    }

    /// Asks the trackers that were not asked for a while.
    fn ask_trackers(&mut self) {
        let sources: Vec<Source> = self
            .tickets
            .listed
            .iter()
            .map(|l| l.source.clone())
            .collect();
        self.tickets.asked.retain(|(s, _)| sources.contains(s));
        for source in sources {
            let mut asked = self.tickets.asked.iter();
            let lately = asked.any(|(s, at)| *s == source && at.elapsed() < ASK);
            if lately || matches!(source, Source::Own(_)) {
                continue;
            }
            self.tickets.asked.retain(|(s, _)| *s != source);
            self.tickets.asked.push((source.clone(), Instant::now()));
            self.with_source(source.clone(), |tracker| {
                TicketsReply::Listed(source, tracker.and_then(|t| t.list()))
            });
        }
    }

    pub(super) fn show_tickets(&mut self) {
        let listed = Arc::new(self.tickets.listed.clone());
        let branches = Arc::clone(&self.tickets.branches);
        for id in self.ticket_panes() {
            let (listed, branches) = (Arc::clone(&listed), Arc::clone(&branches));
            self.send_to(id, PaneMsg::Tickets { listed, branches });
        }
    }

    /// Returns whether anything on the screen changed.
    pub(super) fn on_tickets(&mut self, reply: TicketsReply) -> bool {
        match reply {
            TicketsReply::Sources {
                all,
                branches,
                wrong,
            } => {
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
                let mut changed = listed != known || branches != *self.tickets.branches;
                self.tickets.listed = listed;
                self.tickets.branches = Arc::new(branches);
                if wrong != self.tickets.wrong {
                    if let Some(wrong) = &wrong {
                        self.set_status(one_line(wrong), StatusLevel::Warn);
                    }
                    self.tickets.wrong = wrong;
                    changed = true;
                }
                self.ask_trackers();
                if changed {
                    self.show_tickets();
                }
                changed
            }
            TicketsReply::Listed(source, tickets) => {
                let mut listed = self.tickets.listed.iter_mut();
                let Some(l) = listed.find(|l| l.source == source) else {
                    return false;
                };
                // What was read before says more than that it cannot be read just now.
                if let (Err(e), Some(Ok(_))) = (&tickets, &l.tickets) {
                    let e = e.clone();
                    self.set_status(e, StatusLevel::Warn);
                    return true;
                }
                if l.tickets.as_ref() == Some(&tickets) {
                    return false;
                }
                l.tickets = Some(tickets);
                self.show_tickets();
                true
            }
            TicketsReply::Read(at, page) => {
                for id in self.ticket_panes() {
                    self.send_to(id, PaneMsg::Ticket(at.clone(), page.clone()));
                }
                true
            }
            TicketsReply::Moves(at, detail) => {
                match detail {
                    Ok(d) if d.moves.is_empty() => {
                        let text = format!("{} cannot get another status now", at.ticket.key);
                        self.set_status(text, StatusLevel::Info);
                    }
                    Ok(d) => {
                        let title = format!("{} is {}", at.ticket.key, d.ticket.status);
                        let items = d.moves.into_iter().map(|m| Choice {
                            title: one_line(&m.name),
                            detail: m.stage.label().into(),
                            action: Action::Ticket(TicketCommand::Move(at.clone(), m)),
                        });
                        self.dispatch(Action::Choose(Choose::new(title, items.collect())));
                    }
                    Err(e) => self.set_status(e, StatusLevel::Error),
                }
                true
            }
            TicketsReply::Request { agent, folder, ask } => {
                match ask {
                    Ok(ask) => self.agent_with(agent, folder, Some(ask)),
                    Err(e) => self.set_status(e, StatusLevel::Error),
                }
                true
            }
            TicketsReply::Draft(at, draft) => {
                match draft {
                    Ok((path, draft)) => {
                        let Source::Tracker(to) = &at.source else {
                            return false;
                        };
                        let said = format!(
                            "Saving sends it to {}. Below the title: {}",
                            to.service.label(),
                            draft.markup.hint()
                        );
                        self.tickets.drafts.retain(|(p, _, _)| *p != path);
                        self.tickets.drafts.push((path.clone(), at, draft));
                        self.dispatch(Action::OpenFile { path, line: None });
                        self.set_status(said, StatusLevel::Info);
                    }
                    Err(e) => self.set_status(e, StatusLevel::Warn),
                }
                true
            }
            TicketsReply::Sent(path, sent) => {
                let mut drafts = self.tickets.drafts.iter_mut();
                if let Some((_, _, there)) = drafts.find(|(p, _, _)| *p == path) {
                    *there = sent;
                }
                false
            }
            TicketsReply::Done(source, result) => {
                match source {
                    Some(source) => self.tickets.asked.retain(|(s, _)| *s != source),
                    None => self.tickets.asked.clear(),
                }
                self.look_at_tickets();
                match result {
                    Ok(said) => self.set_status(said, StatusLevel::Info),
                    Err(e) => self.set_status(e, StatusLevel::Error),
                }
                true
            }
        }
    }

    /// Changes a ticket, and reads it again; `said` when it is done.
    fn change(
        &mut self,
        at: TicketAt,
        said: String,
        job: impl FnOnce(&dyn Tracker) -> Result<(), String> + Send + 'static,
    ) {
        let tx = self.msg_tx.clone();
        self.with_source(at.source.clone(), move |tracker| {
            let done = tracker.and_then(|t| job(&*t).map(|()| t));
            let source = Some(at.source.clone());
            match done {
                Ok(tracker) => {
                    let _ = tx.send(AppMsg::Tickets(TicketsReply::Done(source, Ok(said))));
                    read(Ok(tracker), at)
                }
                Err(e) => TicketsReply::Done(source, Err(e)),
            }
        });
    }

    /// Opens the title and the description in the editor: the project's own file, or one that
    /// stands for what the tracker has.
    fn edit_ticket(&mut self, at: TicketAt) {
        if matches!(at.source, Source::Own(_)) {
            return self.ticket_command(TicketCommand::Show(at));
        }
        let same = |t: &TicketAt| t.source == at.source && t.ticket.id == at.ticket.id;
        let open = self.tickets.drafts.iter().find(|(_, t, _)| same(t));
        if let Some(path) = open.map(|(path, _, _)| path.clone())
            && self.docs.get(&path).is_some()
        {
            return self.dispatch(Action::OpenFile { path, line: None });
        }
        let Some(desk) = self.tickets.desk.clone() else {
            return;
        };
        self.with_source(at.source.clone(), move |tracker| {
            let draft = tracker.and_then(|t| t.open(&at.ticket)).and_then(|d| {
                let lost = "Its formatting would be lost here: press o to change it on its page";
                let draft = d.draft.ok_or(lost)?;
                let path = desk.write_draft(&at, &draft)?;
                Ok((path, draft))
            });
            TicketsReply::Draft(at, draft)
        });
    }

    /// A file was saved. If it stands for a ticket, that gets what is in it.
    pub(super) fn send_draft(&mut self, path: &Path) {
        let desk = self.tickets.desk.as_ref();
        if !desk.is_some_and(|d| path.starts_with(d.drafts())) {
            return;
        }
        let mut drafts = self.tickets.drafts.iter();
        let Some((path, at, old)) = drafts.find(|(p, _, _)| p == path).cloned() else {
            let text = "This was not sent: press e on its task to change it there";
            return self.set_status(text, StatusLevel::Warn);
        };
        let said = format!("{} is changed", at.ticket.key);
        let (tx, ticket) = (self.msg_tx.clone(), at.ticket.clone());
        self.change(at, said, move |t| {
            let text = files::read_text(&path, files::SMALL).map_err(|e| e.to_string())?;
            let new = Draft::from_file(&text, old.markup);
            let new = new.ok_or("Not sent: the first line has to be # and the title")?;
            t.change(&ticket, &old, &new)?;
            let _ = tx.send(AppMsg::Tickets(TicketsReply::Sent(path, new)));
            Ok(())
        });
    }

    pub(super) fn ticket_command(&mut self, command: TicketCommand) {
        match command {
            TicketCommand::Refresh => {
                self.tickets.asked.clear();
                self.look_at_tickets();
            }
            TicketCommand::Read(at) => {
                self.with_source(at.source.clone(), move |tracker| read(tracker, at));
            }
            TicketCommand::AskMove(at) => {
                let text = format!("Looking which statuses {} can get…", at.ticket.key);
                self.set_status(text, StatusLevel::Info);
                self.with_source(at.source.clone(), move |tracker| {
                    let detail = tracker.and_then(|t| t.open(&at.ticket));
                    TicketsReply::Moves(at, detail.map(Box::new))
                });
            }
            TicketCommand::Move(at, to) => {
                let said = format!("{} is {} now", at.ticket.key, one_line(&to.name));
                let ticket = at.ticket.clone();
                self.change(at, said, move |t| t.set(&ticket, &to));
            }
            TicketCommand::AskStart(at) => self.ask_start(at),
            TicketCommand::Start { at, agent, apart } => self.start_on(at, agent, apart),
            TicketCommand::Show(at) => match (&at.source, &at.ticket.url) {
                (Source::Own(folder), _) => match Own::new(folder).file(&at.ticket.id) {
                    Ok(path) => self.dispatch(Action::OpenFile { path, line: None }),
                    Err(e) => self.set_status(e, StatusLevel::Warn),
                },
                (_, Some(url)) if on_the_web(url) => {
                    if let Err(e) = hefest_sys::outside::open(url.as_ref()) {
                        self.set_status(format!("Cannot open {url}: {e}"), StatusLevel::Error);
                    }
                }
                _ => self.set_status("It has no page of its own", StatusLevel::Info),
            },
            TicketCommand::Edit(at) => self.edit_ticket(at),
            TicketCommand::AskRemove(at) => match &at.source {
                Source::Own(_) => self.confirm(
                    format!("Remove the task “{}”?", at.ticket.title),
                    "Its file is deleted.".into(),
                    "Remove",
                    Action::Ticket(TicketCommand::Remove(at)),
                ),
                Source::Tracker(c) => {
                    let text = format!(
                        "Hefest removes nothing in {}: close it with s",
                        c.service.label()
                    );
                    self.set_status(text, StatusLevel::Info);
                }
            },
            TicketCommand::Remove(at) => {
                if let Source::Own(folder) = &at.source {
                    let said = format!("Removed “{}”", at.ticket.title);
                    let gone = Own::new(folder).delete(&at.ticket.id).map(|()| said);
                    self.on_tickets(TicketsReply::Done(Some(at.source), gone));
                }
            }
            TicketCommand::AskDrop(c) => self.confirm(
                format!("Take {} off?", c.name),
                format!(
                    "Nothing changes in {}. Its token is forgotten here.",
                    c.service.label()
                ),
                "Take off",
                Action::Ticket(TicketCommand::Drop(c)),
            ),
            TicketCommand::Drop(c) => {
                let Some(desk) = self.tickets.desk.clone() else {
                    return;
                };
                self.tickets_job(move || {
                    let gone = desk
                        .drop(&c)
                        .map(|()| format!("{} is not shown any more", c.name));
                    TicketsReply::Done(None, gone)
                });
            }
        }
    }

    /// Where the code is that a ticket is about: its own folder, else the repository in front.
    fn folder_of(&self, at: &TicketAt) -> PathBuf {
        match &at.source {
            Source::Own(folder) => folder.clone(),
            Source::Tracker(_) => {
                let repo = self.git.repo.as_ref().map(|r| r.workdir().to_path_buf());
                repo.unwrap_or_else(|| self.index.root().to_path_buf())
            }
        }
    }

    fn ask_start(&mut self, at: TicketAt) {
        let folder = self.folder_of(&at);
        let repo = {
            let mut repos = self.git.iter().filter_map(|(_, g)| g.repo.as_ref());
            repos.any(|r| folder.starts_with(r.workdir()))
        };
        let here = Source::Own(folder.clone()).name();
        let branch = at.ticket.branch();
        let start = |agent: Option<String>, apart| {
            Action::Ticket(TicketCommand::Start {
                at: at.clone(),
                agent,
                apart,
            })
        };
        let mut items = Vec::new();
        for (name, title) in self.agent_programs() {
            if repo {
                items.push(Choice {
                    title: format!("{title} in a worktree"),
                    detail: branch.clone(),
                    action: start(Some(name.clone()), true),
                });
            }
            items.push(Choice {
                title: format!("{title} here"),
                detail: format!("in {here}"),
                action: start(Some(name), false),
            });
        }
        if repo {
            items.push(Choice {
                title: "Only the worktree".into(),
                detail: branch.clone(),
                action: start(None, true),
            });
        }
        let mut choose = Choose::new(format!("Who works on {}?", at.ticket.key), items);
        choose.about = vec![
            "The task is typed for the agent. It starts when you press enter there.".into(),
            String::new(),
        ];
        self.dispatch(Action::Choose(choose));
    }

    fn start_on(&mut self, at: TicketAt, agent: Option<String>, apart: bool) {
        let folder = self.folder_of(&at);
        if !apart {
            let Some(agent) = agent else {
                return;
            };
            self.with_source(at.source.clone(), move |tracker| {
                let detail = tracker.and_then(|t| t.open(&at.ticket));
                TicketsReply::Request {
                    agent,
                    folder,
                    ask: detail.map(|d| d.request(shown)),
                }
            });
            return;
        }
        let branch = at.ticket.branch();
        let text = format!("Making a worktree for {branch}…");
        self.set_status(text, StatusLevel::Info);
        let (desk, trusts) = (self.tickets.desk.clone(), self.trust_file.clone());
        self.in_repo(folder, move |repo: &Repo| {
            // First what may fail without a trace.
            let ask = match (&agent, &at.source) {
                (None, _) => None,
                (Some(_), source) => {
                    let detail =
                        desk::tracker(desk.as_ref(), source).and_then(|t| t.open(&at.ticket));
                    Some(detail.map_err(GitError::Failed)?.request(shown))
                }
            };
            let tree = repo.tree_for(&branch, |b| at.ticket.is_on(b))?;
            // Any other one keeps the answer it has, or is asked about.
            if let Some(file) = trusts.filter(|_| tree.begun) {
                let kept = hefest_sys::trust::keep(&file, &tree.path, true);
                kept.map_err(|e| GitError::Io(e.to_string()))?;
            }
            Ok(TreesReply::Made {
                path: tree.path,
                agent,
                ask,
            })
        });
    }

    /// An answer to one of the prompts about tickets and trackers.
    pub(super) fn ticket_answer(&mut self, kind: PromptKind, text: String) {
        let text = text.trim().to_string();
        match kind {
            PromptKind::NewTicket(source) => {
                self.with_source(source.clone(), move |tracker| {
                    let made = tracker.and_then(|t| t.create(&text, ""));
                    let said =
                        made.map(|t| format!("New task: {}. Press e to describe it", t.title));
                    TicketsReply::Done(Some(source), said)
                });
            }
            PromptKind::ConnectTracker => match Connection::from_address(&text) {
                Ok(to) if to.wants_user() => self.dispatch(Action::OpenPrompt {
                    kind: PromptKind::TrackerUser(Box::new(to)),
                    text: String::new(),
                }),
                Ok(to) => self.dispatch(Action::OpenPrompt {
                    kind: PromptKind::TrackerToken(Box::new(to)),
                    text: String::new(),
                }),
                Err(e) => {
                    self.set_status(e, StatusLevel::Warn);
                    self.dispatch(Action::OpenPrompt {
                        kind: PromptKind::ConnectTracker,
                        text,
                    });
                }
            },
            PromptKind::TrackerUser(mut to) => {
                to.user = text;
                self.dispatch(Action::OpenPrompt {
                    kind: PromptKind::TrackerToken(to),
                    text: String::new(),
                });
            }
            PromptKind::TrackerToken(to) => {
                let Some(desk) = self.tickets.desk.clone() else {
                    return;
                };
                let service = to.service.label();
                self.set_status(format!("Asking {service}…"), StatusLevel::Info);
                self.tickets_job(move || {
                    let name = desk.connect(*to, &text);
                    let said = name.map(|n| format!("Connected {n}: its tasks are in Tasks"));
                    TicketsReply::Done(None, said)
                });
            }
            _ => {}
        }
    }
}

fn read(tracker: Result<Box<dyn Tracker>, String>, at: TicketAt) -> TicketsReply {
    let detail = tracker.and_then(|t| t.open(&at.ticket));
    TicketsReply::Read(at, detail.and_then(TicketPage::new).map(Arc::new))
}
