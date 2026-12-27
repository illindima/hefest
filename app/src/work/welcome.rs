//! What an empty pane shows: where one is, the few things one starts with, what one can go on
//! with, and a tour of what there is (`tour`). Help lists it all, with the shortcuts worth
//! learning.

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
use crate::work::Workspace;
use crate::work::commands::keys_of;
use crate::work::tour::FEATURES;
use hefest_sys::now;

/// The terminal app's logo.
const LOGO: [&str; 6] = [
    "██╗  ██╗███████╗███████╗███████╗███████╗████████╗",
    "██║  ██║██╔════╝██╔════╝██╔════╝██╔════╝╚══██╔══╝",
    "███████║█████╗  █████╗  █████╗  ███████╗   ██║   ",
    "██╔══██║██╔══╝  ██╔══╝  ██╔══╝  ╚════██║   ██║   ",
    "██║  ██║███████╗██║     ███████╗███████║   ██║   ",
    "╚═╝  ╚═╝╚══════╝╚═╝     ╚══════╝╚══════╝   ╚═╝   ",
];
const COLUMNS: f32 = 49.;

/// Metal out of the forge: white-hot at the top, cooling downwards.
const HEAT: [u32; 6] = [0xfff1dc, 0xffd6a0, 0xffb066, 0xff8b3d, 0xee6a2c, 0xcf4a26];
/// On white, the hottest is orange.
const HEAT_ON_WHITE: [u32; 6] = [0xf59332, 0xec7c22, 0xe06616, 0xcb5210, 0xb0400f, 0x8f300f];

/// The straight pieces a frame character is made of, in a cell of `w` by `h`: x, y, width,
/// height. Its lines are double, as in a terminal.
fn strokes(c: char, w: f32, h: f32) -> Vec<[f32; 4]> {
    let (cx, cy) = ((w / 2.).floor(), (h / 2.).floor());
    let (near, far) = (-2., 1.);
    // Which way the arms go: right or left, down or up.
    let (right, down) = match c {
        '═' => return vec![[0., cy + near, w, 1.], [0., cy + far, w, 1.]],
        '║' => return vec![[cx + near, 0., 1., h], [cx + far, 0., 1., h]],
        '╔' => (true, true),
        '╗' => (false, true),
        '╚' => (true, false),
        '╝' => (false, false),
        _ => return vec![],
    };
    let mut out = Vec::new();
    for outer in [true, false] {
        let x = cx + if right == outer { near } else { far };
        let y = cy + if down == outer { near } else { far };
        out.push(if right {
            [x, y, w - x, 1.]
        } else {
            [0., y, x + 1., 1.]
        });
        out.push(if down {
            [x, y, 1., h - y]
        } else {
            [x, 0., 1., y + 1.]
        });
    }
    out
}

/// The logo in cells of `w` by `2w`, on whole pixels.
fn logo(w: f32, t: Theme) -> impl IntoElement {
    let h = w * 2.;
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let (left, top) = (bounds.origin.x.floor(), bounds.origin.y.floor());
            let heat = if t.dark { HEAT } else { HEAT_ON_WHITE };
            for (row, (line, color)) in LOGO.iter().zip(heat).enumerate() {
                let color: Hsla = rgb(color).into();
                for (column, c) in line.chars().enumerate() {
                    let at = point(left + px(column as f32 * w), top + px(row as f32 * h));
                    let mut paint = |[x, y, w, h]: [f32; 4], color| {
                        let from = at + point(px(x), px(y));
                        let piece = Bounds::new(from, size(px(w), px(h)));
                        window.paint_quad(fill(piece, color));
                    };
                    if c == '█' {
                        paint([0., 0., w, h], color);
                    }
                    for s in strokes(c, w, h) {
                        paint(s, color.opacity(0.5));
                    }
                }
            }
        },
    )
    .flex_none()
    .w(px(COLUMNS * w))
    .h(px(6. * h))
}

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
    name: String,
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
    name: String,
    /// The folder it is in.
    place: String,
    /// How it is, or when it was.
    now: (String, Hsla),
    key: String,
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
        changes.now = self.branch_label().map(|b| match self.git.changes.len() {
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
                "Write a setup",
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
        const MORE: [&str; 9] = [
            "NewSession",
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
        let past = past.into_iter().map(|p| GoOn {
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

    // ---- drawing -----------------------------------------------------------------------

    fn start_row(&self, i: usize, s: Start, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Start {
            icon: image,
            name,
            help,
            now,
            keys,
            run,
        } = s;
        let run = std::cell::Cell::new(Some(run));
        div()
            .id(SharedString::from(format!("start-{i}-{name}")))
            .flex()
            .items_center()
            .gap_3()
            .h(px(t.size.tall_row))
            .px_3()
            .rounded_md()
            .when(on, |d| d.bg(t.active))
            .when(!on, |d| d.hover(|d| d.bg(t.hover)))
            .active(|d| d.bg(t.active))
            .child(icon(image, if on { t.accent } else { t.dim }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(name),
                            )
                            .children(now.map(|(text, color)| {
                                div().min_w_0().truncate().text_color(color).child(text)
                            })),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.size.small))
                            .text_color(t.dim)
                            .child(help),
                    ),
            )
            .when(!keys.is_empty(), |d| d.child(key_cap(&keys, t)))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(run) = run.take() {
                    this.start(run, window, cx);
                }
            }))
            .into_any_element()
    }

    fn shortcuts(&self, window: &Window) -> AnyElement {
        let t = self.theme;
        let of = |a: &dyn Action| keys_of(a, window);
        let rows: [(String, &str); 10] = [
            ("⇧ ⇧".into(), "Search everywhere"),
            ("⌘1 … ⌘9".into(), "Go to a tab"),
            ("⌥⌘ arrows".into(), "Go to the pane that way"),
            ("⌃⌘ arrows".into(), "Move the pane that way"),
            (of(&SplitRight), "Split the pane"),
            (of(&ZoomPane), "Zoom the pane, and back"),
            (of(&ToggleTerminal), "Show or hide the terminal"),
            (of(&ToggleSidebar), "Show or hide the side panel"),
            ("⌥⌘L".into(), "Comment on lines for an agent"),
            (of(&ShowHelp), "This help"),
        ];
        let rows = rows.into_iter().map(|(keys, what)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(t.size.row))
                .px_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.dim)
                        .child(what),
                )
                .child(key_cap(&keys, t))
        });
        section("Shortcuts".into(), t)
            .children(rows)
            .into_any_element()
    }

    /// One of the few things to start with.
    fn tile(&self, i: usize, s: Start, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let run = std::cell::Cell::new(Some(s.run));
        let top = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(22.))
            .child(icon(s.icon, if on { t.accent } else { t.text }))
            .when(!s.keys.is_empty(), |d| {
                let keys = div().text_size(px(t.size.small)).text_color(t.faint);
                d.child(keys.child(s.keys))
            });
        div()
            .id(("first", i))
            .debug_selector(move || format!("first-{i}"))
            .flex()
            .flex_col()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .p(px(12.))
            .rounded(px(ROUND + 4.))
            .border_1()
            .border_color(if on { t.accent } else { t.line })
            .bg(t.well)
            .hover(|d| d.bg(t.hover))
            .active(|d| d.bg(t.active))
            .child(top)
            .child(
                div()
                    .mt(px(10.))
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(s.name),
            )
            .child(
                div()
                    .mt(px(2.))
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(s.help),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(run) = run.take() {
                    this.start(run, window, cx);
                }
            }))
            .into_any_element()
    }

    fn go_on_row(&self, r: GoOn, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let run = std::cell::Cell::new(Some(r.run));
        let small = || div().text_size(px(t.size.small));
        let selector = r.id.clone();
        div()
            .id(SharedString::from(r.id))
            .debug_selector(move || format!("go-on-{selector}"))
            .flex()
            .items_center()
            .gap_2()
            .h(px(t.size.control))
            .px(px(12.))
            .rounded(px(ROUND))
            .when(on, |d| d.bg(t.active))
            .when(!on, |d| d.hover(|d| d.bg(t.hover)))
            .active(|d| d.bg(t.active))
            .child(r.mark)
            // The name gives way last.
            .child(div().min_w_0().flex_shrink(1.).truncate().child(r.name))
            .child(
                small()
                    .flex_1()
                    .min_w(px(40.))
                    .truncate()
                    .text_color(t.faint)
                    .child(r.place),
            )
            .when(!r.now.0.is_empty(), |d| {
                d.child(small().flex_none().text_color(r.now.1).child(r.now.0))
            })
            .when(!r.key.is_empty(), |d| d.child(key_cap(&r.key, t)))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(run) = run.take() {
                    this.start(run, window, cx);
                }
            }))
            .into_any_element()
    }

    /// Where one is: the project, its branch, and what goes on in it.
    fn whereabouts(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let title = |text: String| {
            div()
                .truncate()
                .text_size(px((t.size.text * 1.7).round()))
                .line_height(px((t.size.text * 2.2).round()))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(text)
        };
        let head = div().flex().flex_col().gap_1();
        let Some(name) = self.project() else {
            let about = "Code, git, shells and coding agents in one window. Several agents work \
                         side by side, and you see which one needs you.";
            return head
                .child(title("What are you working on?".into()))
                .child(div().text_color(t.dim).child(about));
        };
        let fact = |id: &'static str, image, color, text: String, about: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_shrink(1.)
                .min_w_0()
                .items_center()
                .gap_1p5()
                .h(px(t.size.button))
                .px_1p5()
                .rounded(px(ROUND))
                .text_color(t.dim)
                .hover(|d| d.bg(t.hover))
                .child(icon(image, color))
                .child(div().min_w_0().truncate().child(text))
                .tooltip(tip(about, "", t))
        };
        let mut facts = div().flex().items_center().gap_2().ml(px(-6.));
        if let Some(branch) = self.branch_label() {
            let branch = fact("at-branch", "branch", t.dim, branch, "Switch branch");
            let changes = match self.git.changes.len() {
                0 => "No changes".to_string(),
                1 => "1 change".into(),
                n => format!("{n} changes"),
            };
            let changes = fact(
                "at-changes",
                "changes",
                t.dim,
                changes,
                "Read and commit them",
            );
            facts = facts
                .child(
                    branch
                        .on_click(cx.listener(|this, _, window, cx| this.pick_branch(window, cx))),
                )
                .child(changes.on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(ShowGit), cx);
                }));
        }
        let agents = match (self.agents.waiting(), self.agents.working()) {
            (0, 0) => None,
            (0, n) => Some(("working", t.ember, format!("{n} working"))),
            (n, _) => Some(("asking", t.modified, format!("{n} waiting for you"))),
        };
        if let Some((image, color, text)) = agents {
            let agents = fact("at-agents", image, color, text, "Go to it");
            facts =
                facts
                    .child(agents.on_click(
                        cx.listener(|this, _, window, cx| this.show_waiting(window, cx)),
                    ));
        }
        head.child(title(name)).child(facts)
    }

    /// `width` is what there is for it.
    pub fn draw_welcome(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let blank = self.root.is_none();
        let chosen = self.welcoming(window) && !self.help;
        let chosen = chosen.then_some(self.welcome_at);
        let Ways { first, lists } = self.ways(window, cx);
        // Beside the rest where there is room for both, else below it.
        let beside = width >= BESIDE;
        let start_wide = START.min(width * 0.44);
        let tour = (self.has_tour() && width >= NARROW).then(|| {
            let room = if beside {
                width - start_wide - 40.
            } else {
                width
            };
            self.draw_tour((room - 48.).min(TOUR), window, cx)
        });
        let beside = beside && tour.is_some();
        let width = if beside { start_wide + 48. } else { width };
        // Side by side while each has room for its text.
        let across = match first.len() {
            n if width >= 160. * n as f32 => n,
            _ if width >= 320. => 2,
            _ => 1,
        };
        let mut from = first.len();
        let first = first.into_iter().enumerate();
        let mut first: Vec<_> = first
            .map(|(i, s)| self.tile(i, s, chosen == Some(i), cx))
            .collect();
        let mut lines = Vec::new();
        while !first.is_empty() {
            let rest = first.split_off(across.min(first.len()));
            lines.push(div().flex().gap_3().children(first));
            first = rest;
        }
        let first = div().flex().flex_col().gap_3().children(lines);
        let lists = lists.map(|(name, all)| {
            let start = from;
            from += all.len();
            let rows = all.into_iter().enumerate();
            let rows: Vec<_> = rows
                .map(|(i, r)| self.go_on_row(r, chosen == Some(start + i), cx))
                .collect();
            // Their text begins where the tiles do.
            let list = section(name.into(), t).mx(px(-12.));
            (!rows.is_empty()).then(|| list.children(rows))
        });
        // What makes agents better here, until it is there.
        let missing = |id, image, name, about, a: Box<dyn Action>| {
            icon_label(id, image, name, t)
                .tooltip(tip(about, "", t))
                .on_click(move |_, window, cx| window.dispatch_action(a.boxed_clone(), cx))
        };
        let brain = (!blank && !self.has_brain()).then(|| {
            let about = "Notes about this project that agents read and add to";
            missing(
                "add-brain",
                "brain",
                "Create a brain",
                about,
                Box::new(CreateBrain),
            )
        });
        let setup = (!blank && !self.has_setup()).then(|| {
            let about = "The panes and agents this folder opens with";
            missing(
                "add-setup",
                "split",
                "Write a setup",
                about,
                Box::new(CreateSetup),
            )
        });
        let quiet = |id, name: &str, a: Option<Box<dyn Action>>| {
            let keys = a.as_ref().map(|a| keys_of(a.as_ref(), window));
            let b = button(id, name.to_string(), false, t)
                .border_color(gpui::transparent_black())
                .px(px(6.))
                .text_color(t.dim)
                .children(keys.map(|k| div().text_color(t.faint).child(k)));
            match a {
                Some(a) => {
                    b.on_click(move |_, window, cx| window.dispatch_action(a.boxed_clone(), cx))
                }
                None => b,
            }
        };
        let way = |id, name, a: Box<dyn Action>| quiet(id, name, Some(a));
        let links = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            // Their words begin where all the others do.
            .ml(px(-7.))
            .child(way(
                "all-commands",
                "All commands",
                Box::new(CommandPalette),
            ))
            .child(way("all-help", "Help", Box::new(ShowHelp)))
            .when(!self.has_tour(), |d| {
                let show = quiet("show-tour", "Get to know Hefest", None);
                d.child(
                    show.debug_selector(|| "show-tour".into())
                        .on_click(cx.listener(|this, _, _, cx| this.show_tour(true, cx))),
                )
            });
        let foot = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(brain.is_some() || setup.is_some(), |d| {
                let offers = div().flex().flex_wrap().gap_2();
                d.child(offers.children(brain).children(setup))
            })
            .child(links);
        // Whole pixels for each cell. Large where there is nothing else yet.
        let most = if blank { 6. } else { 3. };
        let cell = ((width - 48.) / COLUMNS).floor().clamp(2., most);
        let start = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(24.))
            .child(logo(cell, t))
            .child(self.whereabouts(cx))
            .child(first)
            .children(lists.into_iter().flatten())
            .child(foot);
        let all = match beside {
            true => div()
                .flex()
                .items_start()
                .justify_center()
                .gap(px(40.))
                .w_full()
                .child(start.flex_none().w(px(start_wide)))
                .child(div().flex_1().min_w_0().max_w(px(TOUR)).children(tour)),
            false => start.w_full().max_w(px(720.)).children(tour),
        };
        div()
            .id("welcome")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .min_h_full()
                    .w_full()
                    .px_6()
                    .py_6()
                    .child(all),
            )
            .into_any_element()
    }

    /// What there is and what it does, and the shortcuts.
    fn explained(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let wide = width >= 800.;
        let starts = self.starts(window).into_iter().chain(self.more(window));
        let starts = starts.enumerate();
        let starts: Vec<_> = starts
            .map(|(i, s)| self.start_row(i, s, self.welcome_at == i, cx))
            .collect();
        let first = section("What you can do".into(), t).children(starts);
        let second = div().flex_none().when(wide, |d| d.w(px(300.)));
        let second = second.child(self.shortcuts(window));
        let body = div().flex().gap_6().when(!wide, |d| d.flex_col());
        div()
            .id("explained")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .child(body.child(first.flex_1().min_w_0()).child(second))
            .into_any_element()
    }

    /// It lies over your work.
    pub fn draw_help(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.help {
            return None;
        }
        let all = window.viewport_size();
        let width = (f32::from(all.width) - 80.).min(980.);
        let height = (f32::from(all.height) - 100.).min(760.);
        let panel = popup(self.theme)
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .relative()
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_help(window, cx)))
            .child(self.explained(width, window, cx))
            .child(
                crate::base::ui::tool_button("close-help", "close", self.theme)
                    .absolute()
                    .top_2()
                    .right_2()
                    .tooltip(crate::base::ui::tip("Close", "esc", self.theme))
                    .on_click(cx.listener(|this, _, window, cx| this.close_help(window, cx))),
            );
        Some(
            div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(panel)
                .into_any_element(),
        )
    }
}

/// Something an action does, with its shortcut.
fn way(
    icon: &'static str,
    name: &str,
    help: &str,
    does: Box<dyn Action>,
    window: &Window,
) -> Start {
    Start {
        icon,
        name: name.into(),
        help: help.into(),
        now: None,
        keys: keys_of(does.as_ref(), window),
        run: action(does),
    }
}

/// A titled group.
fn section(title: String, t: Theme) -> gpui::Div {
    div().flex().flex_col().child(
        div()
            .flex()
            .items_center()
            .h(px(t.size.row))
            .px_3()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(t.text)
            .child(div().min_w_0().truncate().child(title)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logo_is_drawn_whole() {
        assert!(LOGO.iter().all(|l| l.chars().count() == COLUMNS as usize));
        // Lines meet at the edges of their cells, and stay inside.
        for c in "═║╔╗╚╝".chars() {
            let all = strokes(c, 8., 16.);
            assert!(!all.is_empty(), "{c}");
            for [x, y, w, h] in all {
                assert!(x >= 0. && y >= 0. && x + w <= 8. && y + h <= 16., "{c}");
                assert!(w == 1. || h == 1., "{c}");
            }
        }
        assert!(strokes('█', 8., 16.).is_empty());
    }
}
