//! What agents do with this window (see `hefest_agents::control`). It is done beside what the user
//! has in front, who keeps the keyboard: an agent shows something, and never takes over.

use std::time::Instant;

use gpui::{FocusHandle, Global};
use hefest_agents::control::{self, MOST, Panel, Request, Taken};
use hefest_core::Axis;

use super::*;
use crate::frame::side::Section;
use crate::panes::{DOCK, is_main};
use crate::search::tab::Asked;
use crate::workspace::sessions;

/// Nobody types any more: another session can come to the front without getting the next key.
const QUIET: Duration = Duration::from_secs(1);
const LOOK: Duration = Duration::from_millis(200);
/// One who goes on typing that long stays where they are.
const PATIENCE: Duration = Duration::from_secs(10);

struct LastKey(Instant);

impl Global for LastKey {}

/// Notes when a key was pressed last, in any window.
pub fn watch_keys(cx: &mut App) {
    cx.observe_keystrokes(|_, _, cx| cx.set_global(LastKey(Instant::now())))
        .detach();
}

fn quiet(cx: &App) -> bool {
    let last = cx.try_global::<LastKey>();
    last.is_none_or(|k| k.0.elapsed() > QUIET)
}

/// What the user was at.
struct Front {
    item: Option<Item>,
    focus: Option<FocusHandle>,
}

impl Workspace {
    /// Does it, or says why not, and tells the agent and the user.
    pub(super) fn do_for_agent(
        &mut self,
        id: u64,
        taken: Taken,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.agents.get(id).map(|a| a.info.name.clone()) else {
            return;
        };
        if !self.config.agents.control {
            return taken.answer(Err("The user has turned this off (agents.control)".into()));
        }
        let said = match taken.request.clone() {
            Request::Look => return taken.answer(Ok(self.told_of_window(id, cx))),
            Request::NewSession { name, task, agent } => {
                return self.session_of_agent(id, taken, (name, task, agent), cx);
            }
            Request::GoToSession { name } => return self.go_for_agent(&name, taken, cx),
            _ if self.picker.is_some() || self.search.popup.is_some() => {
                Err("The user has a menu or a search open. Try again in a moment".into())
            }
            request => self.show_for_agent(id, request, window, cx),
        };
        if let Ok(said) = &said {
            self.say(format!("“{name}”: {said}"), cx);
        }
        taken.answer(said);
    }

    fn show_for_agent(
        &mut self,
        id: u64,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let folder = self.folder_of_agent(id);
        let front = Front {
            item: self.current().cloned(),
            focus: window.focused(cx),
        };
        let said = match request {
            Request::OpenFile { path, line } => {
                let path = control::file_in(&path, &folder, &self.folders())?;
                self.make_room(window, cx);
                match line {
                    Some(line) => self.open_at(&path, line.saturating_sub(1), 0, window, cx),
                    None => self.open_file(&path, window, cx),
                }
                format!("opened {}", self.shown(&path))
            }
            Request::OpenChanges { path: Some(path) } => {
                let path = control::file_in(&path, &folder, &self.folders())?;
                let shown = self.shown(&path);
                let rel = self.index.rel(&path);
                let of = self.repo_of(&path);
                let of = of.filter(|_| rel.is_some_and(|r| self.change_of(&r).is_some()));
                let of = of.ok_or(format!("{shown} has not changed since the last commit"))?;
                self.make_room(window, cx);
                self.at_repo(of, |this| {
                    let path = this.git.repo.as_ref()?.rel(&path)?;
                    let staged = false;
                    this.open_diff(DiffTarget::File { path, staged }, window, cx);
                    Some(())
                });
                format!("opened the changes of {shown}")
            }
            // One in a worktree that is not open here: git shows this window another.
            Request::OpenChanges { path: None } if !self.folders().contains(&folder) => {
                self.make_room(window, cx);
                self.open_diff(DiffTarget::Tree(folder), window, cx);
                "opened the changes of its worktree".into()
            }
            Request::OpenChanges { path: None } => {
                self.section_for_agent(Section::Git, &front, window, cx)?
            }
            Request::Search {
                text,
                files,
                regex,
                words,
            } => {
                self.make_room(window, cx);
                let pane = self.main_pane();
                let said = format!("searches for “{text}”");
                let asked = Asked {
                    text,
                    mask: files,
                    regex,
                    words,
                    ..Asked::default()
                };
                self.add_search_tab(asked, pane, window, cx);
                said
            }
            Request::NewAgent { task, agent } => {
                self.agent_beside(id, task, agent.as_deref(), window, cx)?
            }
            Request::OpenTerminal => {
                self.terminal_in(folder, window, cx);
                "opened a terminal".into()
            }
            Request::ShowPanel { panel } => {
                let section = match panel {
                    Panel::Files => Section::Files,
                    Panel::Changes => Section::Git,
                    Panel::Worktrees => Section::Trees,
                    Panel::Agents => Section::Agents,
                    Panel::Tasks => Section::Tasks,
                    Panel::Notes => Section::Brain,
                };
                self.section_for_agent(section, &front, window, cx)?
            }
            Request::Arrange { how } => {
                let panes = self.main_panes() + usize::from(self.dock_shown());
                self.arrange(how.into(), panes, window, cx);
                "arranged the panes".into()
            }
            Request::Look | Request::NewSession { .. } | Request::GoToSession { .. } => {
                return Err("It was to be done in another way".into());
            }
        };
        let hidden = self.give_back(front, window, cx);
        Ok(match hidden {
            true => format!("{said}, in a tab behind the one in use"),
            false => said,
        })
    }

    fn folder_of_agent(&self, id: u64) -> PathBuf {
        let own = self.agents.get(id).and_then(|a| a.info.folder.clone());
        own.unwrap_or_else(|| self.home())
    }

    /// A path as the user knows it.
    fn shown(&self, path: &Path) -> String {
        let rel = self.index.rel(path);
        rel.unwrap_or_else(|| path.display().to_string())
    }

    /// Goes to a pane where a new tab is seen, and covers nothing the user has in front.
    fn make_room(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.focused;
        let used = self.groups.get(&here).is_some_and(|g| !g.items.is_empty());
        if is_main(here) && used && !self.only_agents(here) {
            self.go_beside(window, cx);
        }
        self.zoomed = false;
    }

    /// The user goes on where they were. Whether what was opened is behind that.
    fn give_back(&mut self, front: Front, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let new = self.current().cloned();
        let there = |w: &Self, i: &Option<Item>| i.as_ref().and_then(|i| w.pane_of(i));
        let pane = there(self, &front.item);
        let hidden = new != front.item && pane.is_some() && there(self, &new) == pane;
        if let Some(item) = front.item.filter(|_| pane.is_some()) {
            self.show(&item, window, cx);
            if let Some(focus) = front.focus.filter(|_| !self.behind) {
                window.focus(&focus, cx);
            }
        }
        hidden
    }

    fn section_for_agent(
        &mut self,
        section: Section,
        front: &Front,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        // What they write there would be lost to the next field.
        let in_pane = |i: &Item| i.focus(cx).contains_focused(window, cx);
        if !self.behind && front.item.as_ref().is_some_and(|i| !in_pane(i)) {
            return Err("The user is at work in the side panel. Try again in a moment".into());
        }
        self.show_section(section, window, cx);
        Ok(format!("shows {}", section.look().1.to_lowercase()))
    }

    /// Another one under it, whose task waits in its prompt.
    fn agent_beside(
        &mut self,
        id: u64,
        task: Option<String>,
        program: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let (program, view) = self.program_for(id, program)?;
        if self.agents.list.len() >= MOST {
            return Err(format!("There are {MOST} agents in this session already"));
        }
        let folder = self.agents.get(id).and_then(|a| a.info.folder.clone());
        let from = self.pane_of(&Item::Terminal(view));
        let from = from.filter(|p| is_main(*p) && *p != DOCK);
        let pane = match from {
            Some(from) => {
                let pane = self.new_pane();
                self.tree.split(from, Axis::Vertical, pane);
                self.zoomed = false;
                pane
            }
            None => self.agent_pane(),
        };
        let (last, waits) = (self.agents.last, task.is_some());
        self.start_in_pane(&program, task, folder, pane, window, cx);
        if self.agents.last == last {
            return Err(format!("{program} could not be started"));
        }
        let name = self.agents.last.and_then(|id| self.agents.get(id));
        let name = name.map(|a| a.info.name.clone()).unwrap_or(program);
        Ok(match waits {
            true => format!("started “{name}”. Its task waits there for you to send it"),
            false => format!("started “{name}”"),
        })
    }

    /// The program that was asked for, and the terminal of the one that asks.
    fn program_for(
        &self,
        id: u64,
        named: Option<&str>,
    ) -> Result<(String, Entity<TerminalView>), String> {
        let a = self.agents.get(id).ok_or("This agent is not here")?;
        let all = self.programs().into_iter().map(|(name, ..)| name);
        let program = control::program(named, &a.info.program, all)?;
        start::program(&program, &self.config.agents)?;
        Ok((program, a.view.clone()))
    }

    fn session_of_agent(
        &mut self,
        id: u64,
        taken: Taken,
        (name, task, agent): (String, Option<String>, Option<String>),
        cx: &mut Context<Self>,
    ) {
        let program = match self.program_for(id, agent.as_deref()) {
            Ok((program, _)) => program,
            Err(e) => return taken.answer(Err(e)),
        };
        if self.repos().next().is_none() {
            return taken.answer(Err("No git repository is open".into()));
        }
        if self.sessions(cx).len() >= MOST {
            let text = format!("There are {MOST} sessions in this window already");
            return taken.answer(Err(text));
        }
        let begin = move |w: &mut Self,
                          name: String,
                          window: &mut Window,
                          cx: &mut Context<Self>| {
            w.agents.program.clone_from(&program);
            w.start_new_agent(&program, task.or(Some(name.clone())), window, cx);
            let folder = w.home().display().to_string();
            taken.answer(match w.agents.list.is_empty() {
                true => Err(format!(
                    "The session “{name}” is there, in {folder}, but {program} could not be started in it"
                )),
                false => Ok(format!(
                    "“{name}” has begun in {folder}. Its task waits in the prompt of {program} there: the user reads and sends it"
                )),
            });
        };
        self.session_behind(name, begin, cx);
    }

    /// Waits until nobody types: the next key would go to what is in the other session.
    fn go_for_agent(&mut self, name: &str, taken: Taken, cx: &mut Context<Self>) {
        if self.behind {
            let text = "The user is at work in another session. Tell them where to go instead";
            return taken.answer(Err(text.into()));
        }
        let all: Vec<String> = self
            .sessions(cx)
            .iter()
            .map(|of| self.called_of(of, cx))
            .collect();
        let is_it = |n: &String| n.to_lowercase() == name.to_lowercase();
        let Some(at) = all.iter().position(is_it) else {
            let text = format!(
                "There is no session {name:?}. There are: {}",
                all.join(", ")
            );
            return taken.answer(Err(text));
        };
        let Some(Some(view)) = self.sessions(cx).into_iter().nth(at) else {
            return taken.answer(Ok("It is in front already".into()));
        };
        let start = Instant::now();
        cx.spawn(async move |this, cx| {
            loop {
                if cx.update(|cx| quiet(cx)) {
                    break;
                }
                if start.elapsed() > PATIENCE {
                    let text = "The user is typing here, so this session stays in front";
                    return taken.answer(Err(text.into()));
                }
                cx.background_executor().timer(LOOK).await;
            }
            let _ = this.update(cx, |this, cx| {
                sessions::go((this.window, view), |_, _, _| (), cx);
                taken.answer(Ok("It is in front now".into()));
            });
        })
        .detach();
    }

    fn called_of(&self, of: &Option<Entity<Workspace>>, cx: &App) -> String {
        let name = of.as_ref().map(|v| v.read(cx).session_name());
        name.unwrap_or_else(|| self.session_name())
    }

    fn told_of_agents(&self, own: Option<u64>) -> String {
        let one = |a: &Agent| {
            let you = if own == Some(a.id) { " (you)" } else { "" };
            let detail = a.info.detail.trim();
            let detail = if detail.is_empty() {
                String::new()
            } else {
                format!(", {detail}")
            };
            let (name, program) = (&a.info.name, &a.info.program);
            format!(
                "\n- {name}{you}: {program}, {}{detail}",
                a.info.status.label()
            )
        };
        self.agents.list.iter().map(one).collect()
    }

    /// What is open, for an agent to read.
    fn told_of_window(&self, id: u64, cx: &App) -> String {
        let mut out = format!("Session: {}", self.session_name());
        if self.behind {
            out += " (the user has another one in front)";
        }
        out += "\n\nFolders:";
        for folder in self.folders() {
            out += &format!("\n- {}", folder.display());
        }
        out += "\n\nTabs:";
        for item in self.items() {
            let front = if self.current() == Some(item) {
                " (in front)"
            } else {
                ""
            };
            let what = match item {
                Item::Editor(e) => match e.read(cx).path() {
                    Some(path) => self.shown(path),
                    None => "a file without a name".into(),
                },
                Item::Preview(p) => format!("{} (preview)", self.shown(p.read(cx).path())),
                Item::Diff(d) => match &d.read(cx).target {
                    DiffTarget::File { path, .. } | DiffTarget::Conflicts(path) => {
                        format!("changes of {path}")
                    }
                    DiffTarget::Commit(oid) => format!("commit {oid}"),
                    DiffTarget::Tree(folder) => format!("changes in {}", folder.display()),
                },
                Item::Search(_) => "a search".into(),
                Item::Log(_) => "the history".into(),
                Item::Board(_) => "the worktrees".into(),
                Item::Ticket(_) => "a task".into(),
                // They are below.
                Item::Terminal(v) if self.agents.of(v).is_some() => continue,
                Item::Terminal(_) => "a terminal".into(),
            };
            out += &format!("\n- {what}{front}");
        }
        out += &format!("\n\nAgents:{}", self.told_of_agents(Some(id)));
        for view in self.beside(cx) {
            let w = view.read(cx);
            let (name, folder) = (w.session_name(), w.home());
            let agents = w.told_of_agents(None);
            out += &format!("\n\nOther session: {name} in {}{agents}", folder.display());
        }
        out
    }
}
