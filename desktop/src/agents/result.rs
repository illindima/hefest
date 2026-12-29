//! What the agents of a session made together: finding it out, showing it beside them, and what
//! can be done with it. The view is `views::result_view`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Context, Entity, Pixels, Point, Window, prelude::*};
use hefest_agents::checks::{self, Checks, Outcome};
use hefest_agents::together::{self, Did, Tested, Verdict, Went};
use hefest_core::model::files::Places;
use hefest_core::{AgentStatus, Axis, DiffTarget, PaneId};
use hefest_editor::review::ReviewFile;
use hefest_git::TreeDiff;

use crate::agents::Agent;
use crate::base::ui::{program_icon, program_name};
use crate::frame::side::Section;
use crate::git::diff_of;
use crate::panes::Item;
use crate::views::diff::Content;
use crate::views::result::*;
use crate::workspace::Workspace;
use crate::workspace::picker::Choice;
use hefest_sys::now;
/// In a window less wide it does not open by itself: it has no room beside them.
const WIDE: f32 = 1180.;
/// The part of the width that is left to the agents.
const AGENTS: f32 = 0.64;

/// What a session knows of the work its agents do together.
#[derive(Default)]
pub struct Together {
    pub view: Option<Entity<ResultView>>,
    pub facts: Facts,
    /// Whether the user wants to see it. `None`: as it fits.
    pub wish: Option<bool>,
    changes: Option<TreeDiff>,
    /// If they are of several repositories: what their files are called.
    places: Option<Places>,
    command: Option<String>,
    /// While what was open comes back.
    pub hold: bool,
    /// For how many agents it was last arranged.
    pub fitted: usize,
    looking: bool,
    again: bool,
    /// When a file was last changed by an agent, as far as was looked.
    edited: u64,
    /// Tests that you started.
    ran: Option<Tested>,
    said: String,
    stop: Arc<AtomicBool>,
    /// Remarks that were passed on: whose, and which.
    sent: HashSet<(u64, u64)>,
}

impl Drop for Together {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Workspace {
    /// Agents of this session that are not over.
    pub fn team(&self) -> Vec<&Agent> {
        let all = self.agents.all();
        all.filter(|a| a.info.status != AgentStatus::Exited)
            .collect()
    }

    pub fn result_pane(&self) -> Option<PaneId> {
        let view = self.together.view.clone()?;
        self.pane_of(&Item::Result(view))
    }

    pub fn result_shown(&self) -> bool {
        let view = self.together.view.clone();
        view.is_some_and(|v| self.is_shown(&Item::Result(v)))
    }

    /// Whether anybody would see what is new.
    fn cares(&self) -> bool {
        self.lays_agents() || self.result_pane().is_some()
    }

    fn result_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<ResultView> {
        if let Some(view) = &self.together.view {
            return view.clone();
        }
        let theme = self.theme;
        let target = DiffTarget::Tree(self.home());
        let diff = self.lone_diff(target, window, cx);
        let facts = self.together.facts.clone();
        let view = cx.new(|cx| ResultView::new(facts, diff, theme, cx));
        let events = cx.subscribe_in(&view, window, Self::on_result);
        self.subscriptions.push(events);
        self.together.view = Some(view.clone());
        self.show_changes(cx);
        view
    }

    /// Opens it because the user asks for it, in any layout.
    pub fn open_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.together.wish = Some(true);
        if self.result_pane().is_none() {
            let pane = self.pane_for_result();
            self.add_result(pane, window, cx);
        }
        if let Some(view) = self.together.view.clone() {
            self.show(&Item::Result(view), window, cx);
        }
        self.look_at_result(window, cx);
        self.look_at_changes(cx);
    }

    pub(super) fn pane_for_result(&mut self) -> PaneId {
        if let Some(pane) = self.spec_pane() {
            return pane;
        }
        let id = self.new_pane();
        // An empty one beside it would only take room.
        let main = self.main_leaf();
        if self.main_panes() == 1 && self.groups.get(&main).is_some_and(|g| g.items.is_empty()) {
            self.groups.remove(&id);
            return main;
        }
        self.keeping_side(|w| w.tree.wrap(id, Axis::Horizontal, AGENTS, false));
        id
    }

    /// Puts it there. The keyboard stays where it is.
    pub fn add_result(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if self.result_pane().is_some() {
            return;
        }
        let view = self.result_view(window, cx);
        if let Some(g) = self.groups.get_mut(&pane) {
            g.items.push(Item::Result(view));
            g.active = g.items.len() - 1;
        }
        cx.notify();
    }

    /// In the layout for agents it is beside them, however many they are; closed, it is a line.
    pub fn fit_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agents = self.team().len();
        self.together.fitted = agents;
        if !self.lays_agents() || self.root.is_none() || self.together.hold {
            return;
        }
        if agents == 0 {
            self.together.wish = None;
        }
        let open = self.result_pane().is_some();
        // Once there it stays.
        let room = open || f32::from(window.viewport_size().width) >= WIDE;
        // A spec has that place.
        let fits = agents > 0 && room && self.spec_pane().is_none();
        match self.together.wish.unwrap_or(fits) {
            true if !open && agents > 0 => {
                let pane = self.pane_for_result();
                self.add_result(pane, window, cx);
                self.look_at_changes(cx);
            }
            false => self.fold_result(),
            true => {}
        }
        self.look_at_result(window, cx);
        cx.notify();
    }

    /// Takes it away, to be a line.
    fn fold_result(&mut self) {
        if let Some(view) = self.together.view.clone() {
            self.take(&Item::Result(view));
        }
    }

    // ---- what is known -----------------------------------------------------------------

    /// Asks git what this worktree changed. What is asked for meanwhile becomes one more look.
    pub fn look_at_changes(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone().filter(|_| self.cares()) else {
            return;
        };
        if self.together.looking {
            self.together.again = true;
            return;
        }
        self.together.looking = true;
        let data = self.agents.data_dir();
        let all = self.all_repos(&root);
        let places = all.as_ref().map(|(_, places)| places.clone());
        // Read a moment ago, and again whenever a file changes.
        let known = self.repos().filter_map(|(_, g)| {
            let dir = g.repo.as_ref()?.workdir().to_path_buf();
            Some((dir, g.status.clone()?))
        });
        let known: Vec<_> = known.collect();
        self.job(
            move || {
                // Looking is all this does, for which nobody has to be trusted.
                let diff = diff_of(&root, all, &known).ok().flatten();
                let diff = diff.and_then(Result::ok);
                let command = data.and_then(|d| checks::command(&checks::file(&d), &root));
                (diff, command)
            },
            move |this, (diff, command), window, cx| {
                this.together.looking = false;
                this.together.command = command;
                if let Some(view) = &this.together.view {
                    let diff = view.read(cx).diff.clone();
                    diff.update(cx, |d, _| d.places.clone_from(&places));
                }
                this.together.places = places;
                if this.together.changes != diff {
                    this.together.changes = diff;
                    this.show_changes(cx);
                }
                this.look_at_result(window, cx);
                if std::mem::take(&mut this.together.again) {
                    this.look_at_changes(cx);
                }
            },
            cx,
        );
    }

    fn show_changes(&mut self, cx: &mut Context<Self>) {
        let Some((view, d)) = self
            .together
            .view
            .clone()
            .zip(self.together.changes.clone())
        else {
            return;
        };
        let diff = view.read(cx).diff.clone();
        let places = self.together.places.clone();
        diff.update(cx, |d, _| d.places = places);
        // Coloring is slow.
        self.job(
            move || Content::Commit {
                message: d.title,
                files: ReviewFile::of_commit(d.files),
            },
            move |_, content, _, cx| diff.update(cx, |v, cx| v.show(content, cx)),
            cx,
        );
    }

    /// Where a file of the result is.
    fn changed_file(&self, path: &str) -> PathBuf {
        match &self.together.places {
            Some(places) => places.abs(path),
            None => self.home().join(path),
        }
    }

    fn facts(&self) -> Facts {
        let team = self.team();
        let named = |a: &Agent| Named {
            id: a.id,
            image: program_icon(&a.info.program),
            name: a.info.name.clone(),
            program: program_name(&a.info.program),
            status: a.info.status,
            seen: a.info.seen,
        };
        let root = self.home();
        let own: Vec<&[(String, usize, usize)]> = team.iter().map(|a| a.files()).collect();
        let by = |rel: &str| -> Vec<Named> {
            let file = self.changed_file(rel).display().to_string();
            let all = together::authors(&root, &file, &own).into_iter();
            all.map(|i| named(team[i])).collect()
        };
        let files: Vec<Changed> = match &self.together.changes {
            Some(d) => {
                let one = |f: &hefest_diff::FilePatch| Changed {
                    path: f.path().to_string(),
                    added: f.diff.added as usize,
                    removed: f.diff.removed as usize,
                    by: by(f.path()),
                };
                d.files.iter().map(one).collect()
            }
            None => {
                let mut all: Vec<Changed> = Vec::new();
                for (path, added, removed) in own.iter().flat_map(|f| f.iter()) {
                    let rel = std::path::Path::new(path).strip_prefix(&root);
                    let rel = rel.map_or(path.clone(), |p| p.display().to_string());
                    match all.iter_mut().find(|c| c.path == rel) {
                        Some(c) => {
                            c.added += added;
                            c.removed += removed;
                        }
                        None => all.push(Changed {
                            by: by(&rel),
                            path: rel,
                            added: *added,
                            removed: *removed,
                        }),
                    }
                }
                all
            }
        };
        let asked = team.iter().filter_map(|a| {
            let (text, at) = a.request()?;
            Some(Asked {
                by: named(a),
                text: text.trim().to_string(),
                at: *at,
            })
        });
        let remarks = team.iter().filter_map(|a| {
            let (number, text) = a.answers();
            let done = a.info.status == AgentStatus::Done && number > 0;
            (done && !text.trim().is_empty()).then(|| Remark {
                by: named(a),
                number,
                text: text.trim().to_string(),
                sent: self.together.sent.contains(&(a.id, number)),
            })
        });
        let mut did: Vec<Did> = team.iter().map(|a| a.did()).collect();
        did.push(Did {
            tests: self.together.ran,
            edited: 0,
        });
        let at_work =
            |a: &&&Agent| matches!(a.info.status, AgentStatus::Working | AgentStatus::NeedsYou);
        let asks = |a: &&&Agent| a.info.status == AgentStatus::NeedsYou;
        let verdict = together::verdict(&did);
        Facts {
            agents: team.len(),
            at_work: team.iter().filter(at_work).count(),
            asking: team.iter().filter(asks).count(),
            asked: asked.collect(),
            files,
            reported: self.together.changes.is_none(),
            remarks: remarks.collect(),
            verdict,
            command: self.together.command.clone(),
            // Only what was run from here is known word for word.
            said: matches!((verdict, self.together.ran), (Verdict::Is(a), Some(b)) if a == b)
                && !self.together.said.is_empty(),
        }
    }

    /// Something may be new about the agents.
    pub fn look_at_result(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.cares() {
            return;
        }
        let edited = self.team().iter().map(|a| a.did().edited).max();
        let edited = edited.unwrap_or(0);
        if edited > self.together.edited {
            self.together.edited = edited;
            self.look_at_changes(cx);
        }
        let facts = self.facts();
        if facts == self.together.facts {
            return;
        }
        if let Some(view) = &self.together.view {
            view.update(cx, |v, cx| v.show(facts.clone(), cx));
        }
        self.together.facts = facts;
        cx.notify();
    }

    // ---- doing something about it ------------------------------------------------------

    fn on_result(
        &mut self,
        _: &Entity<ResultView>,
        e: &ResultEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            ResultEvent::Go(id) => self.show_agent(*id, window, cx),
            ResultEvent::Test => self.test_result(window, cx),
            ResultEvent::ChooseTests => self.ask_tests(window, cx),
            ResultEvent::Pass(what, at) => self.pass_on(*what, *at, cx),
            ResultEvent::Accept => self.accept(window, cx),
            ResultEvent::Files => self.show_section(Section::Files, window, cx),
            ResultEvent::Link(to) => self.follow_answer(to, window, cx),
            ResultEvent::Read(path) => {
                let path = self.changed_file(path);
                self.read_text(&path, window, cx);
            }
        }
    }

    /// Goes where a link in an answer leads: to the web, or to a file of this folder and a line.
    pub(super) fn follow_answer(&mut self, to: &str, window: &mut Window, cx: &mut Context<Self>) {
        if hefest_sys::outside::is_web(to) {
            return cx.open_url(to);
        }
        let Some((path, line)) = place_in(&self.home(), to) else {
            return self.say(format!("{to} is not in this folder"), cx);
        };
        match line {
            _ if !path.is_file() => self.say(format!("There is no {to}"), cx),
            Some(line) => self.open_at(&path, line, 0, window, cx),
            None => self.read_text(&path, window, cx),
        }
    }

    /// Runs the tests that agents have to pass here, on what is there now; or ends them.
    pub fn test_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.together.ran.is_some_and(|t| t.went == Went::Running) {
            self.together.stop.store(true, Ordering::Relaxed);
            return;
        }
        let Some((root, data)) = self.root.clone().zip(self.agents.data_dir()) else {
            return;
        };
        if checks::command(&checks::file(&data), &root).is_none() {
            return self.ask_tests(window, cx);
        }
        // What comes of it is told there.
        if !self.result_shown() && !self.lays_agents() {
            self.open_result(window, cx);
        }
        let Some(own) = self.agents.state_dir().map(|s| own_folder(s, &root)) else {
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.together.stop = stop.clone();
        let since = now();
        self.together.ran = Some(Tested {
            went: Went::Running,
            since,
        });
        self.together.said.clear();
        self.look_at_result(window, cx);
        self.job(
            move || {
                hefest_sys::files::private_dir(&own).ok()?;
                let checks = Checks::of(&data, &root, &own)?;
                Some(checks.run(|| stop.load(Ordering::Relaxed)))
            },
            move |this, outcome, window, cx| {
                let went = match outcome {
                    Some(Outcome::Passed) => Some(Went::Passed),
                    Some(Outcome::Failed(said, _)) => {
                        this.together.said = said;
                        Some(Went::Failed)
                    }
                    Some(Outcome::NotTrusted) => Some(Went::NotTrusted),
                    Some(Outcome::Overtaken) | None => None,
                };
                this.together.ran = went.map(|went| Tested { went, since });
                this.look_at_result(window, cx);
            },
            cx,
        );
    }

    /// Asks whom to give it to, those first who changed something. It lands in the prompt: you
    /// read it, and send it.
    pub fn pass_on(&mut self, what: What, at: Point<Pixels>, cx: &mut Context<Self>) {
        let from = match what {
            What::Remark(id) => Some(id),
            What::Failure => None,
        };
        let mut to: Vec<(usize, Named)> = Vec::new();
        for a in self.team() {
            // What it asks would take the text for an answer.
            let asks = a.info.request.is_some() || a.info.status == AgentStatus::NeedsYou;
            if Some(a.id) == from || asks && !a.over() {
                continue;
            }
            let named = Named {
                id: a.id,
                image: program_icon(&a.info.program),
                name: a.info.name.clone(),
                program: program_name(&a.info.program),
                status: a.info.status,
                seen: a.info.seen,
            };
            to.push((a.files().len(), named));
        }
        to.sort_by_key(|(files, _)| std::cmp::Reverse(*files));
        let menu = to.into_iter().map(|(files, n)| {
            let id = n.id;
            let detail = match files {
                0 => "changed nothing".to_string(),
                1 => "changed 1 file".to_string(),
                n => format!("changed {n} files"),
            };
            Choice::new(n.image, n.name, move |w, window, cx| {
                w.pass_to(what, id, window, cx);
            })
            .detail(detail)
        });
        let menu: Vec<_> = menu.collect();
        if menu.is_empty() {
            return self.say("No other agent can take it now".into(), cx);
        }
        self.open_menu(at, menu, cx);
    }

    fn pass_to(&mut self, what: What, to: u64, window: &mut Window, cx: &mut Context<Self>) {
        let text = match what {
            What::Failure => {
                let command = self.together.command.clone().unwrap_or_default();
                format!("`{command}` fails:\n\n{}", self.together.said)
            }
            What::Remark(from) => {
                let Some(a) = self.agents.get(from) else {
                    return;
                };
                let (number, said) = a.answers();
                let text = format!("“{}” says:\n\n{}", a.info.name, said.trim());
                self.together.sent.insert((from, number));
                text
            }
        };
        self.add_to_prompt(to, &text, cx);
        self.show_agent(to, window, cx);
        self.look_at_result(window, cx);
    }

    /// Stages all of it and goes to the message. Nothing is committed yet.
    pub(super) fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let take = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let all: Vec<u64> = this.repos().map(|(id, _)| id).collect();
            for id in all {
                this.at_repo(id, |this| this.stage_all(true, cx));
            }
            this.show_section(Section::Git, window, cx);
        };
        match still(self.together.facts.at_work, self.together.facts.asking) {
            None => take(self, window, cx),
            Some(who) => self.confirm(
                "Accept what is there now?",
                &format!("{who}. What comes later is not staged."),
                "Accept",
                take,
                window,
                cx,
            ),
        }
    }

    /// The agent that changed this file: a comment on it is for that one.
    pub fn author_of(&self, rel: &str) -> Option<u64> {
        let team = self.team();
        let own: Vec<&[(String, usize, usize)]> = team.iter().map(|a| a.files()).collect();
        let all = together::authors(&self.home(), rel, &own);
        all.last().map(|i| team[*i].id)
    }
}

/// `src/a.rs:12`, `src/a.rs#L12` or the same from the root of the disk: the file, if it is inside
/// of `root`, and the line, counted from 0.
fn place_in(root: &std::path::Path, link: &str) -> Option<(PathBuf, Option<usize>)> {
    let (link, anchor) = link.split_once('#').unwrap_or((link, ""));
    let number = |s: &str| s.parse::<usize>().ok();
    let mut line = anchor.strip_prefix('L').and_then(|l| {
        let end = l.find(|c: char| !c.is_ascii_digit()).unwrap_or(l.len());
        number(&l[..end])
    });
    let mut path = link;
    // `a.rs:12:5`, too.
    while let Some((before, n)) = path
        .rsplit_once(':')
        .and_then(|(p, n)| Some((p, number(n)?)))
    {
        (path, line) = (before, Some(n));
    }
    let inside = std::path::Path::new(path).strip_prefix(root);
    let path = match inside {
        Ok(rest) => rest.to_str()?.replace(std::path::MAIN_SEPARATOR, "/"),
        Err(_) => path.to_string(),
    };
    let (to, _) = hefest_preview::markdown::beside(&root.join("answer"), root, &path)?;
    Some((to, line.map(|l| l.saturating_sub(1))))
}

/// Where the tests that you start for a folder keep what they have to know.
pub(super) fn own_folder(state_dir: PathBuf, root: &std::path::Path) -> PathBuf {
    let key = hefest_brain::store::project_key(root);
    state_dir.join("tests").join(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_in_an_answer_stays_in_the_folder() {
        let root = std::env::temp_dir().join("shop");
        let at = |link: &str| place_in(&root, link);
        let file = |line| Some((root.join("src").join("a.rs"), line));
        assert_eq!(at("src/a.rs"), file(None));
        assert_eq!(at("src/a.rs:12"), file(Some(11)));
        assert_eq!(at("src/a.rs:12:5"), file(Some(11)));
        assert_eq!(at("src/a.rs#L7-L9"), file(Some(6)));
        let whole = root.join("src").join("a.rs");
        assert_eq!(at(&format!("{}:3", whole.display())), file(Some(2)));
        assert_eq!(at("../secret"), None);
        assert_eq!(at("src/../../secret:1"), None);
        assert_eq!(at("javascript:alert(1)"), None);
    }
}
