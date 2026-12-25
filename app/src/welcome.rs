//! The welcome screen: the logo, ways to start with what each does, and the shortcuts worth
//! learning. An empty pane shows it, and so does Help.

use std::path::{Path, PathBuf};

use gpui::{
    Action, AnyElement, Bounds, Context, Hsla, KeyDownEvent, Pixels, SharedString, Window, canvas,
    div, fill, point, prelude::*, px, rgb, size,
};
use hefest_core::config::ProjectConfig;

use crate::actions::*;
use crate::commands::keys_of;
use crate::theme::Theme;
use crate::ui::{icon, key_cap, popup};
use crate::workspace::Workspace;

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

enum Run {
    Action(Box<dyn Action>),
    Folder(PathBuf),
}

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

impl Workspace {
    fn starts(&self, window: &Window) -> Vec<Start> {
        let t = self.theme;
        let row = |icon, name: &str, help: &str, action: Box<dyn Action>| Start {
            icon,
            name: name.into(),
            help: help.into(),
            now: None,
            keys: keys_of(action.as_ref(), window),
            run: Run::Action(action),
        };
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
            "commit-big",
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
                "A shell in this folder, below your code.",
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

    fn has_brain(&self) -> bool {
        self.brain_dirs().is_some_and(|d| d.project().is_some())
    }

    fn has_setup(&self) -> bool {
        let own = self.root.as_ref().map(|r| r.join(ProjectConfig::FILE));
        !self.config.setup.is_empty() || own.is_some_and(|f| f.exists())
    }

    /// Folders opened before, without this one.
    fn others(&self) -> Vec<Start> {
        let others = self
            .recent
            .iter()
            .filter(|p| Some(*p) != self.root.as_ref());
        let each = others.take(5).enumerate().map(|(i, p)| Start {
            icon: "folder-big",
            name: p
                .file_name()
                .map_or(tilde(p), |n| n.to_string_lossy().into_owned()),
            help: tilde(p),
            now: None,
            keys: (i + 1).to_string(),
            run: Run::Folder(p.clone()),
        });
        each.collect()
    }

    fn start(&mut self, what: Run, window: &mut Window, cx: &mut Context<Self>) {
        self.help = false;
        match what {
            Run::Action(a) => window.dispatch_action(a, cx),
            Run::Folder(p) => self.open(&p, window, cx),
        }
        cx.notify();
    }

    /// Whether the welcome screen has the keyboard.
    fn welcoming(&self, window: &Window) -> bool {
        self.help || (self.current().is_none() && self.focus.is_focused(window))
    }

    /// Arrows and ↩ choose a way to start; digits open a recent folder.
    pub fn welcome_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() || !self.welcoming(window) {
            return;
        }
        let mut starts = self.starts(window);
        let n = starts.len();
        match e.keystroke.key.as_str() {
            "up" => self.welcome_at = (self.welcome_at.min(n) + n - 1) % n,
            "down" => self.welcome_at = (self.welcome_at + 1) % n,
            "enter" => {
                let run = starts.swap_remove(self.welcome_at.min(n - 1)).run;
                self.start(run, window, cx);
            }
            "escape" if self.help => self.close_help(window, cx),
            key => {
                let digit = key.parse::<usize>().ok().and_then(|d| d.checked_sub(1));
                let mut others = self.others();
                let Some(i) = digit.filter(|i| *i < others.len()) else {
                    return;
                };
                self.start(others.swap_remove(i).run, window, cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn show_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An empty pane shows the same already.
        if self.current().is_some() {
            self.help = true;
            self.welcome_at = 0;
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn close_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.help = false;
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
            .when(on, |d| d.bg(t.accent.opacity(0.24)))
            .when(!on, |d| d.hover(|d| d.bg(t.hover)))
            .active(|d| d.bg(t.active))
            .child(icon(image, if on { t.steel } else { t.dim }))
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

    /// The first things to do in a folder, ticked off as they are done.
    fn steps(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let steps: [(&str, bool, Box<dyn Action>); 4] = [
            ("Open a folder", self.root.is_some(), Box::new(OpenFolder)),
            (
                "Start an agent",
                self.agents.all().next().is_some(),
                Box::new(NewClaude),
            ),
            ("Create a brain", self.has_brain(), Box::new(CreateBrain)),
            ("Write a setup", self.has_setup(), Box::new(CreateSetup)),
        ];
        let done = steps.iter().filter(|s| s.1).count();
        let title = format!("First steps, {done} of {} done", steps.len());
        let rows = steps
            .into_iter()
            .enumerate()
            .map(|(i, (name, ok, action))| {
                let mark = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .child(if ok {
                        icon("check", t.added).into_any_element()
                    } else {
                        let ring = div().size(px(12.)).rounded_full();
                        ring.border_1().border_color(t.faint).into_any_element()
                    });
                div()
                    .id(("step", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(t.size.row))
                    .px_3()
                    .rounded_md()
                    .text_color(if ok { t.dim } else { t.text })
                    .child(mark)
                    .child(name)
                    .when(!ok, |d| {
                        d.hover(|d| d.bg(t.hover)).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.start(Run::Action(action.boxed_clone()), window, cx);
                            },
                        ))
                    })
            });
        section(title, t)
            .children(rows.collect::<Vec<_>>())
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
            (of(&ShowHelp), "This screen"),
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

    /// `width` is what there is for it.
    pub fn draw_welcome(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let wide = width >= 800.;
        let chosen = self.welcoming(window).then_some(self.welcome_at);
        let starts = self.starts(window).into_iter().enumerate();
        let starts: Vec<_> = starts
            .map(|(i, s)| self.start_row(i, s, chosen == Some(i), cx))
            .collect();
        let others: Vec<_> = self
            .others()
            .into_iter()
            .map(|s| self.start_row(100, s, false, cx))
            .collect();
        let others =
            (!others.is_empty()).then(|| section("Recent folders".into(), t).children(others));
        let start = match self.project() {
            Some(name) => section(format!("Start in {name}"), t),
            None => section("Start".into(), t),
        };
        // Whole pixels for each cell, the biggest that fit.
        let cell = ((width - 48.) / COLUMNS).floor().clamp(3., 8.);
        let head = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_4()
            .px_3()
            .child(logo(cell, t))
            .child(div().max_w(px(560.)).text_color(t.dim).child(
                "Code, git, shells and coding agents in one window. Claude Code and \
                         Copilot work side by side, and you see which one needs you.",
            ));
        let column = || div().flex().flex_col().gap_5();
        // With no folder open, an earlier one is the likeliest way on.
        let blank = self.root.is_none();
        let (soon, later) = if blank || !wide {
            (others, None)
        } else {
            (None, others)
        };
        let first = column()
            .flex_1()
            .min_w_0()
            .child(start.children(starts))
            .children(soon);
        let second = column()
            .flex_none()
            .when(wide, |d| d.w(px(300.)))
            .when(!blank, |d| d.child(self.steps(cx)))
            .child(self.shortcuts(window))
            .children(later);
        let body = if wide { div().flex().gap_6() } else { column() };
        let body = body.child(first).child(second);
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
                    .px_3()
                    .py_6()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .max_w(px(if wide { 900. } else { 560. }))
                            .gap_6()
                            .child(head)
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    /// The same over your work, from the Help menu.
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
            .child(self.draw_welcome(width, window, cx))
            .child(
                crate::ui::icon_button("close-help", "close", self.theme)
                    .absolute()
                    .top_2()
                    .right_2()
                    .tooltip(crate::ui::tip("Close", "esc", self.theme))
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
