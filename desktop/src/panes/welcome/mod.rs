//! What an empty pane shows: where one is, the few things one starts with, what one can go on
//! with, and a tour of what there is (`tour`). Help lists it all, with the shortcuts worth
//! learning.

mod draw;
mod logo;

use draw::way;

use std::path::{Path, PathBuf};

use gpui::{
    Action, AnyElement, Bounds, Context, Hsla, KeyDownEvent, Pixels, SharedString, Window, canvas,
    div, fill, point, prelude::*, px, rgb, size,
};
use hefest_core::AgentStatus;
use hefest_core::config::ProjectConfig;
use hefest_core::model::agent::{ago, place};

use crate::agents::others;
use crate::base::actions::*;
use crate::base::icons::big;
use crate::base::sizes::ROUND;
use crate::base::theme::Theme;
use crate::base::ui::program_icon;
use crate::base::ui::{button, heat, icon, icon_label, key_cap, popup, tip};
use crate::panes::tour::FEATURES;
use crate::workspace::Workspace;
use crate::workspace::commands::keys_of;
use hefest_sys::now;

/// `~/x` for a path in the home folder.
pub fn tilde(path: &Path) -> String {
    let home = std::env::home_dir().unwrap_or_default();
    match path.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

type Run = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

fn action(a: Box<dyn Action>) -> Run {
    Box::new(move |_, window, cx| window.dispatch_action(a, cx))
}

fn folder(p: PathBuf) -> Run {
    Box::new(move |w, window, cx| w.open(&p, window, cx))
}

/// So many conversations and folders are listed.
const GO_ON: usize = 5;
const GO_ON_BLANK: usize = 3;
const FOLDERS: usize = 6;
const FOLDERS_BESIDE: usize = 3;

/// How wide a pane has to be for the tour, and for it beside the rest; how wide the rest gets then,
/// and the tour.
const NARROW: f32 = 560.;
const BESIDE: f32 = 860.;
const START: f32 = 440.;
const TOUR: f32 = 620.;

/// Something to start with.
struct Start {
    icon: &'static str,
    pub name: String,
    /// What it does.
    help: String,
    /// How things are now: the branch, agents at work.
    now: Option<(String, Hsla)>,
    keys: String,
    run: Run,
}

/// Something to go on with: an agent, a conversation or a folder.
struct GoOn {
    id: String,
    mark: AnyElement,
    pub name: String,
    /// The folder it is in.
    place: String,
    /// How it is, or when it was.
    now: (String, Hsla),
    pub key: String,
    run: Run,
}

/// All of it, in the order the arrows go through it.
struct Ways {
    first: Vec<Start>,
    /// Each with its title.
    lists: [(&'static str, Vec<GoOn>); 2],
}

impl Workspace {
    fn starts(&self, window: &Window) -> Vec<Start> {
        let t = self.theme;
        let row =
            |icon, name: &str, help: &str, a: Box<dyn Action>| way(icon, name, help, a, window);
        let open = row(
            "folder-big",
            "Open a folder…",
            "Your project. Its files, panes and agents come back when you open it again.",
            Box::new(OpenFolder),
        );
        let commands = row(
            "command-big",
            "All commands",
            "Everything Hefest can do, by name, with what it does and its shortcut.",
            Box::new(CommandPalette),
        );
        if self.root.is_none() {
            return vec![
                open,
                row(
                    "pull-big",
                    "Clone a repository…",
                    "Copies a repository from its address into a folder you choose.",
                    Box::new(CloneRepo),
                ),
                row(
                    "terminal-big",
                    "Open a terminal",
                    "A shell in your home folder.",
                    Box::new(NewTerminal),
                ),
                commands,
            ];
        }
        let mut claude = row(
            "agent-big",
            "Start Claude",
            "Claude Code beside your code. Its tab shows when it works, asks or is done.",
            Box::new(NewClaude),
        );
        claude.now = match (self.agents.waiting(), self.agents.working()) {
            (0, 0) => None,
            (0, n) => Some((format!("{n} working"), t.ember)),
            (n, _) => Some((format!("{n} waiting for you"), t.modified)),
        };
        let mut changes = row(
            "changes-big",
            "Changes",
            "Read what changed, comment on it for an agent, stage and commit.",
            Box::new(ShowGit),
        );
        changes.now = self.branches_label().map(|b| match self.count_changes() {
            0 => (format!("{b}, clean"), t.added),
            1 => (format!("{b}, 1 change"), t.modified),
            n => (format!("{b}, {n} changes"), t.modified),
        });
        let brain = if self.has_brain() {
            row(
                "brain-big",
                "Brain",
                "This project's notes. Agents read them and add what they learn.",
                Box::new(ShowBrain),
            )
        } else {
            row(
                "brain-big",
                "Create a brain",
                "Notes for this project that Claude Code reads and adds to.",
                Box::new(CreateBrain),
            )
        };
        let setup = if self.has_setup() {
            row(
                "split-big",
                "Open the setup",
                "The panes and agents that .hefest.yaml describes.",
                Box::new(OpenSetup),
            )
        } else {
            row(
                "split-big",
                "Choose what opens here",
                "A .hefest.yaml with the panes and agents this folder opens with.",
                Box::new(CreateSetup),
            )
        };
        vec![
            claude,
            row(
                "copilot-big",
                "Start another agent",
                "Copilot, Codex, Kiro or one of your own, in the same way.",
                Box::new(ChooseAgent),
            ),
            row(
                "file-text-big",
                "Open a file",
                "Type part of its name. main.rs:20 goes to line 20.",
                Box::new(QuickOpen),
            ),
            row(
                "search-big",
                "Find in files",
                "Text or a regular expression in every file, with a preview.",
                Box::new(FindInFiles),
            ),
            row(
                "terminal-big",
                "Open a terminal",
                "A shell in this folder. Drag its pane where you want it.",
                Box::new(NewTerminal),
            ),
            changes,
            row(
                "trees-big",
                "Worktrees",
                "Every branch at work in a folder of its own: what changed, and which agent is there.",
                Box::new(Worktrees),
            ),
            row(
                "tasks-big",
                "Tasks",
                "This project's own, and those of Jira, Azure DevOps, GitHub, GitLab and Linear.",
                Box::new(ShowTasks),
            ),
            brain,
            setup,
            open,
            commands,
        ]
    }

    /// What else there is, with the first sentence about it.
    fn more(&self, window: &Window) -> impl Iterator<Item = Start> {
        const MORE: [&str; 10] = [
            "NewSession",
            "NewSpec",
            "ShowAgents",
            "ShowResult",
            "SwitchLayout",
            "TalkToAgent",
            "AwakeAgents",
            "TogglePreview",
            "AddFolder",
            "ChooseTheme",
        ];
        let rest = FEATURES.iter().filter(|f| MORE.contains(&f.by[0]));
        rest.map(|f| {
            let help = f.about.split_inclusive(". ").next().unwrap_or(f.about);
            way(big(f.icon), f.name, help.trim(), (f.action)(), window)
        })
    }

    fn has_brain(&self) -> bool {
        self.brain_dirs().is_some_and(|d| d.project().is_some())
    }

    fn has_setup(&self) -> bool {
        let own = self.root.as_ref().map(|r| r.join(ProjectConfig::FILE));
        !self.config.setup.is_empty() || own.is_some_and(|f| f.exists())
    }

    /// The few things one starts with.
    fn first(&self, window: &Window) -> Vec<Start> {
        let row =
            |icon, name: &str, help: &str, a: Box<dyn Action>| way(icon, name, help, a, window);
        let terminal = |help| {
            row(
                "terminal-big",
                "Open a terminal",
                help,
                Box::new(NewTerminal),
            )
        };
        if self.root.is_none() {
            return vec![
                row(
                    "folder-big",
                    "Open a folder",
                    "Its panes and agents come back with it",
                    Box::new(OpenFolder),
                ),
                row(
                    "pull-big",
                    "Clone a repository",
                    "From its address, into a folder you choose",
                    Box::new(CloneRepo),
                ),
                terminal("A shell in your home folder"),
            ];
        }
        let repo = self.git.repo.as_ref().map(|r| r.workdir().to_path_buf());
        let apart = match repo {
            Some(root) => Start {
                run: Box::new(move |w, window, cx| w.new_tree(root, window, cx)),
                // Those of the other are for all of them.
                keys: String::new(),
                ..row(
                    "trees-big",
                    "New worktree",
                    "A task on a branch and in a folder of its own",
                    Box::new(Worktrees),
                )
            },
            None => row(
                "search-big",
                "Find in files",
                "Text in every file, with a preview",
                Box::new(FindInFiles),
            ),
        };
        vec![
            row(
                "agent-big",
                "Start Claude",
                "It works here, beside your code",
                Box::new(NewClaude),
            ),
            apart,
            row(
                "file-text-big",
                "Open a file",
                "By a part of its name",
                Box::new(QuickOpen),
            ),
            terminal("A shell in this folder"),
        ]
    }

    /// Agents that are there, those that wait for you first, then earlier conversations, those
    /// of this folder first.
    fn go_on(&self, cx: &gpui::App) -> Vec<GoOn> {
        let t = self.theme;
        let color = |s: AgentStatus| match s {
            AgentStatus::NeedsYou => t.modified,
            AgentStatus::Working => t.ember,
            _ => t.dim,
        };
        let here = self.root.as_deref();
        let at = |f: Option<&Path>| f.or(here).map(place).unwrap_or_default();
        let mut agents = Vec::new();
        for a in self.agents.all() {
            let (id, s) = (a.id, a.info.status);
            if s == AgentStatus::Exited {
                continue;
            }
            agents.push((
                s,
                GoOn {
                    id: format!("agent-{id}"),
                    mark: heat(s, a.info.seen, t),
                    name: a.info.name.clone(),
                    place: at(a.info.folder.as_deref()),
                    now: (s.label().into(), color(s)),
                    key: String::new(),
                    run: Box::new(move |w, window, cx| w.show_agent(id, window, cx)),
                },
            ));
        }
        for b in others::background(cx) {
            let (saved, s) = (b.saved(), b.status.unwrap_or(AgentStatus::Idle));
            agents.push((
                s,
                GoOn {
                    id: format!("live-{}", b.id),
                    mark: heat(s, true, t),
                    place: at(Some(&b.folder)),
                    now: (s.label().into(), color(s)),
                    name: b.name,
                    key: String::new(),
                    run: Box::new(move |w, window, cx| w.go_to_agent(saved, window, cx)),
                },
            ));
        }
        agents.sort_by_key(|(s, _)| *s != AgentStatus::NeedsYou);
        let mut past = others::past(cx);
        past.retain(|p| !p.gone);
        past.sort_by_key(|p| Some(p.folder.as_path()) != here);
        let time = now();
        let past = others::newest(past).into_iter().map(|p| GoOn {
            id: format!("past-{}", p.session),
            mark: icon(program_icon(&p.program), t.faint).into_any_element(),
            name: p.title.clone(),
            place: at(Some(&p.folder)),
            now: (format!("{} ago", ago(p.last, time)), t.dim),
            key: String::new(),
            run: Box::new(move |w, window, cx| w.continue_past(&p, window, cx)),
        });
        let agents = agents.into_iter().map(|a| a.1);
        agents
            .chain(past)
            .take(if here.is_some() { GO_ON } else { GO_ON_BLANK })
            .collect()
    }

    /// Folders opened before, without this one.
    fn others(&self) -> Vec<GoOn> {
        let t = self.theme;
        let others = self
            .recent
            .iter()
            .filter(|p| Some(*p) != self.root.as_ref());
        let most = match self.root {
            Some(_) => FOLDERS_BESIDE,
            None => FOLDERS,
        };
        let each = others.take(most).enumerate().map(|(i, p)| GoOn {
            id: format!("folder-{i}"),
            mark: icon("folder", t.dim).into_any_element(),
            name: place(p),
            place: p.parent().map(tilde).unwrap_or_default(),
            now: (String::new(), t.dim),
            key: (i + 1).to_string(),
            run: folder(p.clone()),
        });
        each.collect()
    }

    fn ways(&self, window: &Window, cx: &gpui::App) -> Ways {
        let (go_on, folders) = (self.go_on(cx), self.others());
        Ways {
            first: self.first(window),
            // With no folder open, an earlier one is the likeliest way on.
            lists: match self.root {
                Some(_) => [("Go on with", go_on), ("Other folders", folders)],
                None => [("Recent folders", folders), ("Go on with", go_on)],
            },
        }
    }

    fn start(&mut self, run: Run, window: &mut Window, cx: &mut Context<Self>) {
        self.help = false;
        run(self, window, cx);
        cx.notify();
    }

    /// Whether the welcome screen has the keyboard.
    fn welcoming(&self, window: &Window) -> bool {
        self.help || (self.current().is_none() && self.focus.is_focused(window))
    }

    /// Arrows and ↩ choose a way to start; digits open a recent folder.
    pub fn welcome_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        if e.keystroke.key == "space" && self.welcoming(window) && !self.help && self.has_tour() {
            let others = m.control || m.alt || m.platform || m.function;
            if !others {
                self.step_tour(m.shift, cx);
                cx.stop_propagation();
            }
            return;
        }
        if m.modified() || !self.welcoming(window) {
            return;
        }
        // Those that are side by side, and all.
        let (tiles, mut runs): (usize, Vec<Run>) = if self.help {
            let all = self.starts(window).into_iter().chain(self.more(window));
            (0, all.map(|s| s.run).collect())
        } else {
            let all = self.ways(window, cx);
            let rows = all.lists.into_iter().flat_map(|l| l.1);
            let tiles = all.first.len();
            let first = all.first.into_iter().map(|s| s.run);
            (tiles, first.chain(rows.map(|r| r.run)).collect())
        };
        let n = runs.len();
        let at = self.welcome_at.min(n - 1);
        match e.keystroke.key.as_str() {
            "left" if tiles > 0 => self.welcome_at = (at + n - 1) % n,
            "right" if tiles > 0 => self.welcome_at = (at + 1) % n,
            "up" if at < tiles => self.welcome_at = n - 1,
            "up" if tiles > 0 && at == tiles => self.welcome_at = 0,
            "up" => self.welcome_at = (at + n - 1) % n,
            "down" if at < tiles => self.welcome_at = tiles % n,
            "down" => self.welcome_at = (at + 1) % n,
            "enter" => self.start(runs.swap_remove(at), window, cx),
            "escape" if self.help => self.close_help(window, cx),
            key => {
                let digit = key.parse::<usize>().ok().and_then(|d| d.checked_sub(1));
                let mut others = self.others();
                let Some(i) = digit.filter(|i| !self.help && *i < others.len()) else {
                    return;
                };
                self.start(others.swap_remove(i).run, window, cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn show_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.help = true;
        self.welcome_at = 0;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.help = false;
        self.welcome_at = 0;
        self.focus_pane(self.focused, window, cx);
    }
}
