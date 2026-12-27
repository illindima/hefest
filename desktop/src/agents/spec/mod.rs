//! Specs in a session. Several can be worked on at the same time: each is a tab of its own, and
//! has the agent that writes it. Here they are asked for, found, and talked about with that agent;
//! `runs` has their tests and what is known of each, `point` what was changed for one and taking it
//! over. The page is `views::spec`, what is behind it `hefest_agents::specs`.

mod point;
mod runs;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Context, Entity, Pixels, Point as At, Window, prelude::*};
use hefest_agents::specs::{self, Notes, Ran, is_spec};
use hefest_agents::together;
use hefest_agents::voice::{Claude, Kind, claude_dir};
use hefest_core::model::spec::{self, Said, Wrong};
use hefest_core::model::ticket::one_line;
use hefest_core::{AgentSaved, AgentStatus, PaneId};

use super::voice::asks;
use crate::agents::Agent;
use crate::base::ui::program_icon;
use crate::panes::{DOCK, Item, SHELF};
use crate::views::diff::DiffView;
use crate::views::spec::{Do, Mark, Page, SpecEvent, SpecView};
use crate::workspace::Workspace;
use crate::workspace::picker::{Choice, Source};

/// The specs of a session.
#[derive(Default)]
pub struct Specs {
    open: Vec<Open>,
    /// Those an agent was asked to write: each is shown once its file is there.
    wanted: Vec<(String, u64)>,
    /// Closed by hand: they do not come back by themselves.
    closed: HashSet<String>,
    /// Which agent works on which, also while its tab is closed.
    by: HashMap<String, u64>,
    /// Which reading of a file is the latest.
    turns: HashMap<String, usize>,
    /// What each test said last, and when it began.
    ran: HashMap<String, (Ran, u64)>,
    /// One at a time: two builds in one folder would only wait for each other.
    running: Option<Running>,
    stop: Arc<AtomicBool>,
    /// Commands nobody has allowed.
    unread: HashSet<String>,
    /// When any agent here last changed a file.
    edited: u64,
    /// What was changed for a point.
    diff: Option<Entity<DiffView>>,
}

/// One that is open.
struct Open {
    view: Entity<SpecView>,
    /// When a file was last changed that matters to it.
    edited: u64,
    /// For which state of the files its tests ran by themselves.
    tried: (u64, Vec<String>),
    /// Tests that wait for those of another spec, and whether the user asked for them.
    next: Option<(Vec<String>, bool)>,
}

struct Running {
    /// The spec they are run for.
    rel: String,
    test: String,
    left: Vec<String>,
    of: usize,
    /// The user pressed the button for it.
    asked: bool,
}

impl Drop for Specs {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
impl Workspace {
    pub fn spec_views(&self) -> Vec<Entity<SpecView>> {
        self.specs.views().cloned().collect()
    }

    pub fn forget_writers(&mut self) {
        self.specs.by.clear();
    }
}

impl Specs {
    fn views(&self) -> impl Iterator<Item = &Entity<SpecView>> {
        self.open.iter().map(|o| &o.view)
    }

    fn of(&mut self, view: &Entity<SpecView>) -> Option<&mut Open> {
        self.open.iter_mut().find(|o| o.view == *view)
    }
}

impl Workspace {
    // ---- having one written --------------------------------------------------------------

    pub fn new_spec(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.root.is_none() {
            return self.say("Open a folder first".into(), cx);
        }
        self.ask_text(
            "What is to be built?",
            "",
            0..0,
            "The agent looks at your code and writes one page about it: what is done when, and what \
             it has to ask you. You read it here before anything is built.",
            Self::place_spec,
            window,
            cx,
        );
    }

    /// Beside others that are worked on it is asked where: they could break each other's tests.
    fn place_spec(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let live = |id: &u64| self.agents.get(*id).is_some_and(|a| !a.gone());
        if self.git.repo.is_none() || !self.specs.by.values().any(live) {
            return self.begin_spec(text, None, true, cx);
        }
        let (here, apart) = (text.clone(), text.clone());
        let roots = self.repo_folders();
        let several = roots.len() > 1;
        let mut choices = vec![
            Choice::new("file-text", "Here, beside the others", move |w, _, cx| {
                w.begin_spec(here.clone(), None, true, cx);
            })
            .detail("An agent of its own, in the same files"),
            Choice::new("trees", "In a worktree of its own", move |w, _, cx| {
                w.spec_apart(apart.clone(), &[], cx);
            })
            .detail(match several {
                true => "One in every repository. Nothing the others do can break it",
                false => "Nothing the others do can break it",
            }),
        ];
        for root in roots.iter().filter(|_| several) {
            let mut out = roots.clone();
            out.retain(|r| r != root);
            let place = self.index.places().of(root);
            let name = place.map_or_else(|| root.display().to_string(), |p| p.name.clone());
            let (text, title) = (text.clone(), format!("In a worktree of {name} alone"));
            let only = Choice::new("trees", title, move |w, _, cx| {
                w.spec_apart(text.clone(), &out, cx);
            });
            choices.push(only.detail("The other repositories have no part in it"));
        }
        let ask = format!("“{}”", one_line(&text));
        self.open_picker(ask, Source::Choices(choices), window, cx);
    }

    fn spec_apart(&mut self, text: String, out: &[PathBuf], cx: &mut Context<Self>) {
        let (from, program) = (self.home(), self.agents.program.clone());
        self.session_for(
            text,
            out,
            move |w, text, _, cx| {
                w.agents.program = program;
                if let Err(e) = specs::carry(&from, &w.home()) {
                    w.warn(e, cx);
                }
                w.begin_spec(text, None, true, cx);
            },
            cx,
        );
    }

    /// Has a spec written for these words, `about` what if they do not begin with it. `own`: the
    /// user wrote them, so they are sent; others wait in the prompt.
    pub fn begin_spec(
        &mut self,
        words: String,
        about: Option<String>,
        own: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone().filter(|_| !words.trim().is_empty()) else {
            return;
        };
        self.job(
            move || specs::prepare(&root).map(|_| specs::all(&root)),
            move |this, ready, window, cx| {
                let mut taken = match ready {
                    Ok(there) => there,
                    Err(e) => return this.warn(e, cx),
                };
                taken.extend(this.specs.wanted.iter().map(|(rel, _)| rel.clone()));
                let rel = spec::file_for(about.as_ref().unwrap_or(&words), &taken);
                let to = this.free_writer();
                let text = spec::begin(&words, &rel);
                if let Some(id) = this.tell(to, text, own, window, cx) {
                    this.specs.by.insert(rel.clone(), id);
                    this.specs.wanted.push((rel, id));
                }
            },
            cx,
        );
    }

    /// The agent last looked at, if it has nothing to do: else a new spec gets a new one.
    fn free_writer(&self) -> Option<u64> {
        let a = self.agents.get(self.agents.addressee()?)?;
        let begins = a.info.status == AgentStatus::Starting && a.pending.is_none();
        let free = (a.rests() || begins) && !asks(a);
        let writes = self.specs.by.values().any(|id| *id == a.id);
        (free && !writes && a.info.folder.is_none()).then_some(a.id)
    }

    // ---- who writes which ------------------------------------------------------------------

    /// Whether this agent changed a file, given from the root.
    fn touched(&self, a: &Agent, rel: &str) -> bool {
        !together::authors(&self.home(), rel, &[a.files()]).is_empty()
    }

    /// The agent it is talked about with.
    fn writer_of(&self, rel: &str) -> Option<&Agent> {
        let live = |id: u64| self.agents.get(id).filter(|a| !a.gone());
        if let Some(a) = self.specs.by.get(rel).and_then(|id| live(*id)) {
            return Some(a);
        }
        // After a restart it may only be known from what they did.
        let free = |a: &&Agent| {
            let mut others = self.specs.by.iter();
            !others.any(|(of, id)| *id == a.id && of != rel)
        };
        let team = self.team();
        let mut free: Vec<&Agent> = team.into_iter().filter(free).collect();
        if let Some(i) = free.iter().position(|a| self.touched(a, rel)) {
            return Some(free.swap_remove(i));
        }
        let last = self.agents.addressee();
        free.into_iter().find(|a| Some(a.id) == last)
    }

    /// Those whose work may matter to it: its own, those with no spec, and whoever changed its
    /// files. One that writes another spec does not make its tests old with every line.
    fn around(&self, rel: &str, code: &[String]) -> Vec<&Agent> {
        let own = self.writer_of(rel).map(|a| a.id);
        let matters = |a: &&Agent| {
            let elsewhere = self
                .specs
                .by
                .iter()
                .any(|(of, id)| *id == a.id && of != rel);
            let files = || code.iter().map(String::as_str).chain([rel]);
            Some(a.id) == own || !elsewhere || files().any(|f| self.touched(a, f))
        };
        self.team().into_iter().filter(matters).collect()
    }

    /// For the session that is kept: which conversation belongs to which.
    pub fn spec_writers(&self) -> Vec<(String, AgentSaved)> {
        let saved = |(rel, id): (&String, &u64)| {
            let a = self.agents.get(*id)?;
            Some((rel.clone(), self.agents.saved(&a.view)?))
        };
        let mut all: Vec<_> = self.specs.by.iter().filter_map(saved).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    pub fn restore_writers(&mut self, writers: Vec<(String, AgentSaved)>) {
        for (rel, was) in writers {
            let same = |a: &&&Agent| {
                let talks = was.session.is_some() && a.info.session == was.session;
                talks || was.live.is_some() && a.info.live == was.live
            };
            let id = self.team().iter().find(same).map(|a| a.id);
            self.specs.by.extend(id.map(|id| (rel, id)));
        }
    }

    /// Sends a text to an agent; without one, to a new one. Return is only pressed where nothing
    /// can be asked at that moment: there it would be a yes. Which agent gets the text, if one does.
    fn tell(
        &mut self,
        to: Option<u64>,
        text: String,
        send: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let Some(a) = to.and_then(|id| self.agents.get(id)) else {
            let program = self.agents.program.clone();
            return self.tell_new(&program, text, send, window, cx);
        };
        let (id, name, status) = (a.id, a.info.name.clone(), a.info.status);
        if asks(a) {
            self.show_agent(id, window, cx);
            self.warn(
                format!("“{name}” asks you something. Answer that first"),
                cx,
            );
            return None;
        }
        let ready = send && a.rests() && a.view.read(cx).prompt_is_empty();
        self.type_to(id, &text, cx);
        let said = match status {
            _ if ready => {
                self.enter_later(vec![id], cx);
                // It may be behind the changes.
                if let Some(view) = self.agents.get(id).map(|a| a.view.clone()) {
                    self.bring(&Item::Terminal(view));
                }
                format!("Sent to “{name}”")
            }
            AgentStatus::Starting => {
                if send {
                    self.agents.sends_first(id);
                }
                self.show_agent(id, window, cx);
                format!("“{name}” gets it once it has started")
            }
            _ => {
                if !send {
                    self.show_agent(id, window, cx);
                }
                format!("In the prompt of “{name}”, to send there")
            }
        };
        self.say(said, cx);
        Some(id)
    }

    fn tell_new(
        &mut self,
        program: &str,
        text: String,
        send: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let before = self.agents.last;
        self.start_new_agent(program, Some(text), window, cx);
        let id = self.agents.last.filter(|id| Some(*id) != before)?;
        if send {
            self.agents.sends_first(id);
        }
        Some(id)
    }

    /// To the agent of a spec, which is a new one if it has none.
    fn tell_writer(
        &mut self,
        view: &Entity<SpecView>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let rel = view.read(cx).rel.clone();
        let to = self.writer_of(&rel).map(|a| a.id);
        let got = self.tell(to, text, true, window, cx);
        self.specs.by.extend(got.map(|id| (rel, id)));
        got.is_some()
    }

    // ---- finding and showing them ----------------------------------------------------------

    fn view_of(&self, rel: &str, cx: &Context<Self>) -> Option<Entity<SpecView>> {
        let mut views = self.specs.views();
        views.find(|v| v.read(cx).rel == rel).cloned()
    }

    /// The pane that specs are in: the one with a spec in front, if they are in several.
    pub fn spec_pane(&self) -> Option<PaneId> {
        let item = |v: &Entity<SpecView>| Item::Spec(v.clone());
        let mut shown = self.specs.views().map(item);
        let front = shown.find(|i| self.is_shown(i));
        let any = || self.specs.views().map(item).find_map(|i| self.pane_of(&i));
        let pane = front.and_then(|i| self.pane_of(&i)).or_else(any);
        pane.filter(|p| *p != SHELF)
    }

    pub fn spec_shown(&self) -> bool {
        let mut views = self.specs.views();
        views.any(|v| self.is_shown(&Item::Spec(v.clone())))
    }

    /// Every spec of the folder, to open one.
    pub fn pick_spec(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return self.say("Open a folder first".into(), cx);
        };
        self.job(
            move || specs::all(&root),
            |this, all, window, cx| {
                let mut choices = vec![Choice::new("plus", "New spec…", |w, window, cx| {
                    w.new_spec(window, cx);
                })];
                choices.extend(all.into_iter().map(|rel| {
                    let name = rel.rsplit('/').next().unwrap_or(&rel);
                    let name = name.trim_end_matches(".md").to_string();
                    let open = this.view_of(&rel, cx).is_some();
                    let choice = Choice::new("file-text", name, move |w, _, cx| {
                        w.read_spec(rel.clone(), Some(true), cx);
                    });
                    choice.detail(if open { "open" } else { "" })
                }));
                let choices = Source::Choices(choices);
                this.open_picker("Open a spec", choices, window, cx);
            },
            cx,
        );
    }

    /// Files of the folder have changed: `None`, nobody knows which.
    pub fn look_at_spec(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        let home = self.home();
        let Some(path) = path else {
            let open: Vec<String> = self.specs.views().map(|v| v.read(cx).rel.clone()).collect();
            for rel in open {
                self.read_spec(rel, None, cx);
            }
            return;
        };
        let inside = path.strip_prefix(&home).ok().and_then(|p| p.to_str());
        let Some(rel) = inside.map(|p| p.replace(std::path::MAIN_SEPARATOR, "/")) else {
            return;
        };
        if !is_spec(&rel) {
            return;
        }
        if self.view_of(&rel, cx).is_some() {
            return self.read_spec(rel, None, cx);
        }
        if self.specs.wanted.iter().any(|(of, _)| *of == rel) {
            return self.read_spec(rel, Some(false), cx);
        }
        // One that git brought is not what they work on.
        let works = |a: &&Agent| a.info.status == AgentStatus::Working;
        let written = self.lays_agents() && self.team().iter().any(works);
        if written && self.specs.open.is_empty() && !self.specs.closed.contains(&rel) {
            self.read_spec(rel, Some(false), cx);
        }
    }

    /// An agent that named the file its own way is taken by its word.
    fn find_wanted(&mut self, cx: &mut Context<Self>) {
        let home = self.home();
        let mut found = Vec::new();
        for (rel, id) in &self.specs.wanted {
            let Some(a) = self.agents.get(*id) else {
                continue;
            };
            let files = a.files().iter().filter_map(|(path, ..)| {
                let path = std::path::Path::new(path);
                let inside = path.strip_prefix(&home).ok()?.to_str()?;
                Some(inside.replace(std::path::MAIN_SEPARATOR, "/"))
            });
            let mut other = files.filter(|f| is_spec(f) && !self.specs.by.contains_key(f));
            if let Some(other) = other.next_back().filter(|_| !home.join(rel).is_file()) {
                found.push((rel.clone(), other, *id));
            }
        }
        for (rel, other, id) in found {
            self.specs.wanted.retain(|(of, _)| *of != rel);
            self.specs.by.remove(&rel);
            self.specs.by.insert(other.clone(), id);
            self.read_spec(other, Some(false), cx);
        }
    }

    /// Reads it again. `open`: shows it if it is not there yet, `Some(true)`: in front of others.
    fn read_spec(&mut self, rel: String, open: Option<bool>, cx: &mut Context<Self>) {
        let Some((root, data)) = self.root.clone().zip(self.agents.data_dir()) else {
            return;
        };
        let turn = self.specs.turns.entry(rel.clone()).or_default();
        *turn += 1;
        let (turn, name) = (*turn, rel.clone());
        self.job(
            move || {
                let page = specs::read(&root, &name).map(Page::new);
                let tests = page.as_ref().map(|p| p.spec.tests()).unwrap_or_default();
                let unread = specs::unknown(&data, &root, &tests);
                (page, tests, unread, Notes::load(&data, &root, &name))
            },
            move |this, (page, tests, unread, notes), window, cx| {
                if this.specs.turns.get(&rel) != Some(&turn) {
                    return;
                }
                let there = this.view_of(&rel, cx);
                if there.is_none() {
                    match &page {
                        _ if open.is_none() => return,
                        Err(e) => return this.warn(e.clone(), cx),
                        Ok(_) => {}
                    }
                }
                this.specs.unread.retain(|t| !tests.contains(t));
                this.specs.unread.extend(unread);
                let view = this.spec_view(&rel, notes, window, cx);
                view.update(cx, |v, cx| v.show(page, cx));
                if let Some(front) = open {
                    this.specs.wanted.retain(|(of, _)| *of != rel);
                    this.put_spec(&view, front, window, cx);
                }
                this.know_specs(cx);
            },
            cx,
        );
    }

    fn spec_view(
        &mut self,
        rel: &str,
        notes: Notes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SpecView> {
        if let Some(view) = self.view_of(rel, cx) {
            return view;
        }
        let theme = self.theme;
        let view = cx.new(|cx| SpecView::new(rel.into(), notes, theme, cx));
        let events = cx.subscribe_in(&view, window, Self::on_spec);
        self.subscriptions.push(events);
        self.specs.open.push(Open {
            view: view.clone(),
            edited: 0,
            tried: Default::default(),
            next: None,
        });
        view
    }

    /// Beside the agents, with the other specs. The keyboard stays where it is, and so does a spec
    /// that is being read, unless the user asked for this one.
    fn put_spec(
        &mut self,
        view: &Entity<SpecView>,
        front: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.specs.closed.remove(&view.read(cx).rel);
        let item = Item::Spec(view.clone());
        let reads = !front && self.spec_shown() && !self.is_shown(&item);
        if self.pane_of(&item).is_none_or(|p| p == SHELF) {
            self.take(&item);
            let there = self.spec_pane();
            let pane = there
                .or_else(|| self.result_pane())
                .unwrap_or_else(|| self.pane_for_result());
            if let Some(g) = self.groups.get_mut(&pane) {
                g.items.push(item.clone());
            }
            // They are there to be read: as wide as what stands beside them.
            if there.is_none() {
                self.tree.set_ratio_of(pane, 0.5);
            }
        }
        match reads {
            true => self.say(format!("“{}” is written", view.read(cx).name()), cx),
            false => {
                self.bring(&item);
                self.bring_pair(&item, cx);
            }
        }
        self.fit_result(window, cx);
        cx.notify();
    }

    /// To the front of its pane, without the keyboard.
    fn bring(&mut self, item: &Item) {
        let pane = self.pane_of(item).filter(|p| *p != SHELF);
        if let Some(g) = pane.and_then(|p| self.groups.get_mut(&p)) {
            g.active = g.items.iter().position(|i| i == item).unwrap_or(0);
        }
    }

    /// A spec and its agent belong together: whichever one goes to, the other is seen, too. Only
    /// one of the same kind makes room for it, never a file.
    pub fn bring_pair(&mut self, item: &Item, cx: &mut Context<Self>) {
        let other = match item {
            Item::Spec(v) => {
                let a = self.writer_of(&v.read(cx).rel);
                a.map(|a| Item::Terminal(a.view.clone()))
            }
            Item::Terminal(v) => {
                let id = self.agents.of(v).map(|a| a.id);
                let by = self.specs.by.iter().filter(|(_, of)| Some(**of) == id);
                let its = by.filter_map(|(rel, _)| self.view_of(rel, cx));
                let its: Vec<Item> = its.map(Item::Spec).collect();
                // It may have written several: the one that is seen is as good as another.
                match its.iter().any(|i| self.is_shown(i)) {
                    true => None,
                    false => its.into_iter().next(),
                }
            }
            _ => None,
        };
        let Some(other) = other else { return };
        let pane = self.pane_of(&other).filter(|p| ![SHELF, DOCK].contains(p));
        let Some(pane) = pane.filter(|p| self.pane_of(item) != Some(*p)) else {
            return;
        };
        let front = self.groups.get(&pane).and_then(|g| g.current());
        let gives_way = match (front, &other) {
            (Some(Item::Spec(_)), Item::Spec(_)) => true,
            (Some(Item::Terminal(v)), Item::Terminal(_)) => self.agents.of(v).is_some(),
            _ => false,
        };
        if gives_way {
            self.bring(&other);
            cx.notify();
        }
    }

    /// As it was when the folder was closed.
    pub fn restore_spec(
        &mut self,
        rel: String,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_of(&rel, cx).is_some() || !is_spec(&rel) {
            return;
        }
        let there = self.root.as_ref().is_some_and(|r| r.join(&rel).is_file());
        if !there {
            return;
        }
        let view = self.spec_view(&rel, Notes::default(), window, cx);
        if let Some(g) = self.groups.get_mut(&pane) {
            g.items.push(Item::Spec(view.clone()));
        }
        // Read for the first time: with what was said about it.
        if let Some((root, data)) = self.root.clone().zip(self.agents.data_dir()) {
            let name = rel.clone();
            self.job(
                move || Notes::load(&data, &root, &name),
                move |this, notes, _, cx| {
                    if this.specs.of(&view).is_some() {
                        view.update(cx, |v, cx| v.take_notes(notes, cx));
                        this.read_spec(rel, None, cx);
                    }
                },
                cx,
            );
        }
    }

    /// Its tab is closed.
    pub fn forget_spec(&mut self, view: &Entity<SpecView>, cx: &mut Context<Self>) {
        let rel = view.read(cx).rel.clone();
        self.end_tests_of(&rel, cx);
        self.specs.open.retain(|o| o.view != *view);
        self.specs.turns.entry(rel.clone()).and_modify(|t| *t += 1);
        self.specs.closed.insert(rel);
        if let Some(d) = self.specs.diff.clone() {
            d.update(cx, |d, cx| d.only(None, cx));
        }
    }

    // ---- what the user does with one ---------------------------------------------------------

    /// The spec one is at. What is done is done to one that is seen, if any is: of these to that of
    /// the agent the keyboard is in.
    fn spec_here(&mut self, cx: &mut Context<Self>) -> Option<Entity<SpecView>> {
        let of_agent = match self.current() {
            Some(Item::Spec(v)) => return Some(v.clone()),
            Some(Item::Terminal(v)) => self.agents.of(v).map(|a| a.id),
            _ => None,
        };
        let mut by = self
            .specs
            .by
            .iter()
            .filter(|(_, id)| Some(**id) == of_agent);
        let of_agent = by.find_map(|(rel, _)| self.view_of(rel, cx));
        let is_seen = |v: &&Entity<SpecView>| self.is_shown(&Item::Spec((*v).clone()));
        let seen = self.specs.views().find(is_seen).cloned();
        let view = (of_agent.as_ref().filter(is_seen).cloned())
            .or(seen)
            .or(of_agent)
            .or_else(|| self.specs.views().next().cloned());
        if view.is_none() {
            self.say("Open a spec first".into(), cx);
        }
        view
    }

    pub fn comment_on_spec(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.spec_here(cx) {
            self.show(&Item::Spec(view.clone()), window, cx);
            view.update(cx, |v, cx| v.comment(window, cx));
        }
    }

    /// The button of the page that comes first.
    pub fn go_on_with_spec(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.spec_here(cx)
            && let Some(what) = view.read(cx).choices().0
        {
            self.do_with_spec(&view, what, window, cx);
        }
    }

    fn on_spec(
        &mut self,
        view: &Entity<SpecView>,
        e: &SpecEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            SpecEvent::Noted => {
                self.keep_spec_notes(view, cx);
                self.know_specs(cx);
            }
            SpecEvent::Do(what) => self.do_with_spec(view, *what, window, cx),
            SpecEvent::Review(at) => self.review_spec(view, *at, cx),
            SpecEvent::Changes(n) => self.show_point(view, *n, window, cx),
            SpecEvent::AskNow(said) => {
                let v = view.read(cx);
                let said = std::slice::from_ref(said);
                let text = match v.page.built() {
                    true => spec::send_back(&v.rel, &[], &[], said),
                    false => spec::reply(&v.rel, &[], said),
                };
                if !self.tell_writer(view, text, window, cx) {
                    // Nothing that was written is lost.
                    let kept = said.iter().map(|s| specs::Comment {
                        about: s.about.clone(),
                        text: s.text.clone(),
                    });
                    view.update(cx, |v, _| v.notes.comments.extend(kept));
                    self.keep_spec_notes(view, cx);
                }
            }
            SpecEvent::Dictate(about) => self.dictate_about(view, about, window, cx),
            SpecEvent::Text => {
                let path = self.home().join(&view.read(cx).rel);
                self.open_text(&path, window, cx);
            }
            SpecEvent::Link(to) => self.follow_answer(to, window, cx),
        }
    }

    fn keep_spec_notes(&mut self, view: &Entity<SpecView>, cx: &mut Context<Self>) {
        let Some((root, data)) = self.root.clone().zip(self.agents.data_dir()) else {
            return;
        };
        let v = view.read(cx);
        // Small, and in order: two at the same time could end the wrong way round.
        if let Err(e) = v.notes.save(&data, &root, &v.rel) {
            self.warn(format!("Your comments are not kept: {e}"), cx);
        }
    }

    fn do_with_spec(
        &mut self,
        view: &Entity<SpecView>,
        what: Do,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let v = view.read(cx);
        let (rel, answers, said) = (v.rel.clone(), v.answers(), v.said());
        let text = match what {
            Do::Test => return self.test_spec(view, window, cx),
            Do::Stop => return self.end_tests_of(&rel, cx),
            Do::Accept => return self.accept_spec(view, window, cx),
            Do::Send => spec::reply(&rel, &answers, &said),
            Do::Build => spec::build(&rel, &answers, &said, v.open_asks() > 0),
            Do::SendBack => {
                let points = v.page.spec.points().iter().zip(&v.known.marks);
                let (mut wrong, mut unshown) = (Vec::new(), Vec::new());
                for (p, mark) in points {
                    match mark {
                        Mark::Failed(_, said) => wrong.push(Wrong {
                            point: p.text.clone(),
                            test: p.test.clone().unwrap_or_default(),
                            said: said.clone(),
                        }),
                        Mark::Unshown | Mark::SeenBefore => unshown.push(p.text.clone()),
                        _ => {}
                    }
                }
                let answers = answers
                    .into_iter()
                    .map(|(about, text)| Said { about, text });
                let said: Vec<Said> = answers.chain(said).collect();
                spec::send_back(&rel, &wrong, &unshown, &said)
            }
        };
        if self.tell_writer(view, text, window, cx) {
            view.update(cx, |v, cx| v.sent(cx));
        }
    }

    /// Another agent looks at what was built. What it finds it writes into the spec.
    fn review_spec(&mut self, view: &Entity<SpecView>, at: At<Pixels>, cx: &mut Context<Self>) {
        let rel = view.read(cx).rel.clone();
        let (text, wrote) = (spec::review(&rel), self.writer_of(&rel).map(|a| a.id));
        let mut menu = Vec::new();
        for a in self.team() {
            if Some(a.id) == wrote || asks(a) {
                continue;
            }
            let (id, text) = (a.id, text.clone());
            let choice = Choice::new(
                program_icon(&a.info.program),
                a.info.name.clone(),
                move |w, window, cx| {
                    w.tell(Some(id), text.clone(), true, window, cx);
                },
            );
            menu.push(choice.detail("works here already"));
        }
        for (name, image, title) in self.programs() {
            let text = text.clone();
            menu.push(Choice::new(
                image,
                format!("A new {title}"),
                move |w, window, cx| {
                    w.tell_new(&name, text.clone(), true, window, cx);
                },
            ));
        }
        self.open_menu(at, menu, cx);
    }

    /// The agent's own dictation, with the words it is about in front of it.
    fn dictate_about(
        &mut self,
        view: &Entity<SpecView>,
        about: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rel = view.read(cx).rel.clone();
        if self.voice.is_none()
            && let Some(a) = self
                .writer_of(&rel)
                .filter(|a| a.rests() && !about.trim().is_empty())
        {
            let claude = a.info.program == "claude";
            let its = claude_dir().map(|d| Claude::read(&d)).unwrap_or_default();
            // Its voice may only begin in an empty prompt.
            let bare = claude && (its.tap || !its.on);
            let (id, empty) = (a.id, a.view.read(cx).prompt_is_empty());
            let about = one_line(about);
            match bare {
                true => self.say(format!("Say what it is about, too: “{about}”"), cx),
                false if empty => self.type_to(id, &format!("In {rel}, “{about}”:"), cx),
                false => {}
            }
        }
        if let Some(a) = self.writer_of(&rel) {
            let id = a.id;
            self.begin_voice(id, Kind::Dictate, window, cx);
        } else {
            self.warn("Start an agent first, then talk to it".into(), cx);
        }
    }
}
