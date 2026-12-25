//! The frame around the work: the title bar with the project and its branch, the rail of
//! sections on the left, the path at the bottom, and the box to comment on code for an agent.

use std::path::Path;

use gpui::{
    AnyElement, App, Context, Entity, Focusable, Hsla, MouseButton, MouseMoveEvent, Pixels, Point,
    SharedString, Subscription, Window, WindowControlArea, anchored, deferred, div, hsla,
    linear_color_stop, linear_gradient, prelude::*, px,
};
use hefest_core::model::agent::program as known;
use hefest_core::{AgentStatus, DiffTarget};

use crate::actions::*;
use crate::agents::program_icon;
use crate::input::{Input, InputEvent, field};
use crate::panes::{GAP, Item};
use crate::picker::{Choice, Tab};
use crate::platform::{MAC, TERMINAL_KEY};
use crate::side::Section;
use crate::sizes::{TITLE_START, WINDOW_BUTTON, WINDOW_SIGN};
use crate::ui::{button, icon, icon_button, popup, tip};
use crate::workspace::Workspace;

/// A comment being written about some lines, for an agent.
pub struct Comment {
    input: Entity<Input>,
    _events: Subscription,
    at: Point<Pixels>,
    /// Goes in front of the comment: `@src/main.rs#L20`.
    about: String,
    label: String,
    /// The agent it is for. None: a new Claude.
    to: Option<u64>,
}

/// Each project has its own hue, always the same one.
fn hue(name: &str) -> f32 {
    // Blue, violet, teal, rose, green, purple. No orange: that is for what is live.
    const HUES: [f32; 6] = [0.60, 0.70, 0.49, 0.94, 0.38, 0.80];
    let sum = name
        .bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    HUES[sum as usize % HUES.len()]
}

/// `webshop-api` is `WA`, `anvil` is `AN`.
fn initials(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let letters: String = match words[..] {
        [] => return "–".into(),
        [one] => one.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
    };
    letters.to_uppercase()
}

impl Workspace {
    pub fn project(&self) -> Option<String> {
        self.root.as_ref()?.file_name()?;
        Some(self.index.places().title())
    }

    pub fn draw_top(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let pick = |id: &'static str| {
            div()
                .id(id)
                .flex()
                // In a narrow window the names give way, not the buttons.
                .flex_shrink(1.)
                .min_w(px(72.))
                .items_center()
                .gap_1p5()
                .h(px(t.size.bar_button))
                .max_w(px(280.))
                .pl_2()
                .pr_1()
                .rounded_md()
                .border_1()
                .border_color(t.edge)
                .hover(|d| d.bg(t.hover))
                .active(|d| d.bg(t.active))
        };
        let arrow = || icon("down-small", t.dim);
        let name = self.project();
        let badge = name.as_ref().map(|name| {
            let color =
                |l| linear_color_stop(hsla(hue(name), 0.68, l, 1.), if l > 0.5 { 0. } else { 1. });
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(px(5.))
                .bg(linear_gradient(160., color(0.58), color(0.44)))
                .text_size(px(9.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(gpui::white())
                .child(initials(name))
        });
        self.titlebar("top")
            .relative()
            // macOS itself moves the window only by the top 28 points.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.moving = true),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, _| {
                if std::mem::take(&mut this.moving) && e.dragging() {
                    window.start_window_move();
                }
            }))
            .gap_2()
            .pl(px(if window.is_fullscreen() {
                10.
            } else {
                TITLE_START
            }))
            .pr_2()
            .child(
                pick("project")
                    .when(self.menu.is_none(), |d| {
                        d.tooltip(tip("Open another folder", "⌘O", t))
                    })
                    .children(badge)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(name.unwrap_or("No folder open".into())),
                    )
                    .child(arrow())
                    .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                        let menu = this.project_menu();
                        this.open_menu(
                            gpui::point(e.position().x, px(this.theme.size.bar - 4.)),
                            menu,
                            cx,
                        );
                    })),
            )
            .children(
                self.branch_label()
                    .map(|b| match self.repos().count() {
                        0 | 1 => b,
                        _ => format!("{}: {b}", self.git.name()),
                    })
                    .map(|b| {
                        pick("branch")
                            .ml_1()
                            .tooltip(tip("Switch branch", "", t))
                            .child(icon("branch-big", t.dim))
                            .child(div().min_w_0().truncate().child(b))
                            .child(arrow())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_branch(window, cx)),
                            )
                    }),
            )
            .children(self.agents_label(cx).map(|(text, color, about)| {
                pick("agents")
                    .debug_selector(|| "top-agents".into())
                    // In a narrow window it gives way before the names do.
                    .flex_shrink(8.)
                    .ml_1()
                    .pr_2()
                    .tooltip(tip(about, "", t))
                    .child(icon("agent-big", color))
                    .child(div().min_w_0().truncate().child(text))
                    .on_click(cx.listener(|this, _, window, cx| this.show_waiting(window, cx)))
            }))
            // Windows itself moves the window by this part, and maximizes it on a double click.
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .when(!MAC, |d| d.window_control_area(WindowControlArea::Drag)),
            )
            .children(self.update_button(cx))
            .when(self.root.is_some(), |d| {
                d.child(self.start_button("top", cx))
            })
            .when(self.has_projects(), |d| {
                d.child(
                    icon_button("run", "play-big", t)
                        .size(px(t.size.bar_button))
                        .ml_1()
                        // It would cover the menu.
                        .when(self.menu.is_none(), |d| {
                            d.tooltip(tip("Run or test", "F5", t))
                        })
                        .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                            let at = gpui::point(e.position().x, px(this.theme.size.bar - 4.));
                            this.open_menu(at, this.run_menu(), cx);
                        })),
                )
            })
            .child(self.awake_button(cx))
            .child(
                icon_button("open", "search-big", t)
                    .size(px(t.size.bar_button))
                    .ml_1()
                    .tooltip(tip("Search everywhere", "⇧ ⇧", t))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.search_everywhere(Tab::All, "", window, cx);
                    })),
            )
            .child(
                icon_button("palette", "command-big", t)
                    .size(px(t.size.bar_button))
                    .tooltip(tip("All commands", "⇧⌘P", t))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_palette(&CommandPalette, window, cx);
                    })),
            )
            .when(!MAC && !window.is_fullscreen(), |d| {
                d.pr_0().child(self.window_buttons(window))
            })
    }

    /// Windows draws none on a window that has its own title bar, but still does what they say.
    fn window_buttons(&self, window: &Window) -> impl IntoElement + use<> {
        let t = self.theme;
        let button = |id: &'static str, sign: &'static str, area| {
            let close = matches!(area, WindowControlArea::Close);
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(WINDOW_BUTTON))
                .h_full()
                .text_color(t.dim)
                .hover(|d| {
                    if close {
                        d.bg(gpui::rgb(0xc42b1c)).text_color(gpui::white())
                    } else {
                        d.bg(t.hover)
                    }
                })
                .window_control_area(area)
                .child(sign)
        };
        // The signs of Windows' own icon font.
        let size = if window.is_maximized() {
            "\u{e923}"
        } else {
            "\u{e922}"
        };
        div()
            .flex()
            .flex_none()
            .h_full()
            .ml_2()
            .font_family("Segoe MDL2 Assets")
            .text_size(px(WINDOW_SIGN))
            .child(button("minimize", "\u{e921}", WindowControlArea::Min))
            .child(button("maximize", size, WindowControlArea::Max))
            .child(button("close-window", "\u{e8bb}", WindowControlArea::Close))
    }

    /// How many agents wait for you or work, if any do, and what a click does.
    fn agents_label(&self, cx: &App) -> Option<(String, Hsla, &'static str)> {
        let t = self.theme;
        let asking = crate::others::background(cx);
        let asking = asking.iter().filter(|b| b.needs_you()).count();
        Some(
            match (self.agents.working(), self.agents.waiting() + asking) {
                (0, 0) => return None,
                (n, 0) => (format!("{n} working"), t.ember, "Go to the agent at work"),
                (0, n) => (
                    format!("{n} waiting for you"),
                    t.modified,
                    "Go to the agent that waits",
                ),
                (a, b) => (
                    format!("{b} waiting for you, {a} working"),
                    t.modified,
                    "Go to the agent that waits",
                ),
            },
        )
    }

    fn project_menu(&self) -> Vec<Choice> {
        let mut menu = vec![
            Choice::new("folder", "Open a folder…", |w, window, cx| {
                w.choose_folder(&OpenFolder, window, cx);
            })
            .hint("⌘O"),
            Choice::new("pull", "Clone a repository…", |w, window, cx| {
                w.clone_repo(window, cx);
            }),
        ];
        if self.root.is_some() {
            let add = |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                w.choose_more(window, cx);
            };
            menu.push(Choice::new("plus", "Add a folder to this one…", add));
            menu.extend(self.removals());
        }
        if self.git.repo.is_some() {
            let worktrees = |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                w.open_board(window, cx);
            };
            menu.push(Choice::new("trees", "Worktrees", worktrees));
        }
        let others = self
            .recent
            .iter()
            .filter(|p| Some(*p) != self.root.as_ref());
        menu.extend(others.take(8).map(|p| {
            let path = p.clone();
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            Choice::new("history", name, move |w, window, cx| {
                w.open(&path, window, cx)
            })
        }));
        menu
    }

    /// Starts the agent used last; the arrow offers the others.
    pub fn start_button(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let program = self.agents.program.clone();
        let title = known(&program).map_or(program.as_str(), |p| p.title);
        let name = format!("New {title}");
        let image = program_icon(&program);
        // In the title bar it is as large as what is beside it.
        let (high, image) = match (id, image) {
            ("top", "copilot") => (t.size.bar_button, "copilot-big"),
            ("top", "codex") => (t.size.bar_button, "codex-big"),
            ("top", "kiro") => (t.size.bar_button, "kiro-big"),
            ("top", _) => (t.size.bar_button, "agent-big"),
            (_, other) => (t.size.button, crate::icons::small(other)),
        };
        let part = |id: SharedString| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_1p5()
                .h_full()
                .hover(|d| d.bg(t.hover))
                .active(|d| d.bg(t.active))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(high))
            .rounded_md()
            .border_1()
            .border_color(t.edge)
            .overflow_hidden()
            .child(
                part(format!("{id}-start").into())
                    .px_2()
                    .child(icon(image, t.text))
                    .child(name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.new_agent(&program, window, cx);
                    })),
            )
            .child(div().w(px(1.)).h_full().bg(t.edge))
            .child(
                part(format!("{id}-other").into())
                    .px_1()
                    .when(self.menu.is_none(), |d| {
                        d.tooltip(tip("Start another agent", "", t))
                    })
                    .child(icon("down-small", t.dim))
                    .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                        let choices = this.agent_choices();
                        let mut at = e.position();
                        // Under the button, not over it.
                        at.y += px(16.);
                        this.open_menu(at, choices, cx);
                    })),
            )
    }

    // ---- the rail ----------------------------------------------------------------------

    /// Worktrees are a screen, not a panel: the button shows it, or closes it when in front.
    fn draw_board_button(
        &self,
        button: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let front = self.current().filter(|i| matches!(i, Item::Board(_)));
        let front = front.cloned();
        button
            .debug_selector(|| "rail-worktrees".into())
            .when(front.is_some(), |d| d.bg(t.active))
            .tooltip(tip("Worktrees", "⌥⌘W", t))
            .on_click(cx.listener(move |this, _, window, cx| match &front {
                Some(board) => this.remove(board, window, cx),
                None => this.open_board(window, cx),
            }))
    }

    pub fn draw_rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let asking = crate::others::background(cx);
        let asking = asking.iter().filter(|b| b.needs_you()).count();
        let waiting = self.agents.waiting() + asking;
        let working = self.agents.working();
        let (errors, warnings) = self.problem_counts();
        let mark = |color: Hsla, on: bool| {
            div()
                .absolute()
                .top(px(1.))
                .right(px(1.))
                .size(px(6.))
                .rounded_full()
                .bg(if on { t.on_accent } else { color })
        };
        let place = |id: &'static str, image: &'static str, on: bool| {
            div()
                .id(id)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(t.size.bar_button))
                .rounded_md()
                .when(on, |d| d.bg(t.accent))
                .when(!on, |d| d.hover(|d| d.bg(t.hover)))
                .active(|d| d.opacity(0.8))
                .child(icon(image, if on { t.on_accent } else { t.dim }))
        };
        let section = |s: Section, cx: &mut Context<Self>| {
            let (image, name, keys) = s.look();
            let dot = match s {
                Section::Git if self.git.iter().any(|(_, g)| !g.changes.is_empty()) => {
                    Some(t.steel)
                }
                Section::Agents if waiting > 0 => Some(t.modified),
                Section::Agents if working > 0 => Some(t.ember),
                _ => None,
            };
            let searching = s == Section::Search && self.search.popup.is_some();
            let on = searching || self.sidebar && self.section == s;
            place(name, image, on)
                .debug_selector(|| format!("rail-{}", name.to_lowercase()))
                .tooltip(tip(name, keys, t))
                .children(dot.map(|color| mark(color, on)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if s == Section::Search {
                        // The large one; the panel is for results that are kept.
                        this.open_find(window, cx);
                    } else if this.sidebar && this.section == s {
                        this.hide_sidebar(window, cx);
                    } else {
                        this.show_section(s, window, cx);
                    }
                }))
        };
        let gap = || div().flex_none().w(px(20.)).h(px(1.)).bg(t.edge);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap_2p5()
            .w(px(t.size.bar))
            .h_full()
            .pb(px(GAP))
            // In line with the title of the panel beside it.
            .pt(px(GAP + (t.size.head - t.size.bar_button) / 2.))
            .child(section(Section::Files, cx))
            .child(section(Section::Search, cx))
            .child(section(Section::Git, cx))
            .child(self.draw_board_button(place("worktrees", "trees-big", false), cx))
            .child(section(Section::Tasks, cx))
            .child(gap())
            .child(section(Section::Agents, cx))
            .child(section(Section::Brain, cx))
            .child(div().flex_1())
            .child(
                place("problems", "warning-big", false)
                    .tooltip(tip("Problems", "⇧⌘M", t))
                    .children(match (errors, warnings) {
                        (0, 0) => None,
                        (0, _) => Some(mark(t.modified, false)),
                        _ => Some(mark(t.removed, false)),
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pick_problem(&ShowProblems, window, cx);
                    })),
            )
            .when(self.git.repo.is_some(), |d| {
                d.child(
                    place("history", "history-big", false)
                        .tooltip(tip("History", "⇧⌘H", t))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_history(window, cx);
                        })),
                )
            })
            .child(
                place("dock", "terminal-big", false)
                    .when(self.dock, |d| d.bg(t.active))
                    .tooltip(tip("Terminal", TERMINAL_KEY, t))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_dock(&ToggleTerminal, window, cx);
                    })),
            )
            .child(
                place("settings", "sliders-big", false)
                    .tooltip(tip("Settings", "⌘,", t))
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
            )
    }

    // ---- the path of what is shown -----------------------------------------------------

    /// The path in front, from the open folder: a file's, or a diff's.
    fn shown_path(&self, cx: &App) -> Option<String> {
        match self.current()? {
            Item::Editor(e) => self.index.rel(e.read(cx).path()?),
            Item::Preview(p) => self.index.rel(p.read(cx).path()),
            Item::Diff(d) => match &d.read(cx).target {
                DiffTarget::File { path, .. } | DiffTarget::Conflicts(path) => {
                    Some(self.path_of_diff(d.read(cx), path))
                }
                DiffTarget::Commit(_) | DiffTarget::Tree(_) => None,
            },
            _ => None,
        }
    }

    pub fn draw_path(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let (Some(project), Some(path)) = (self.project(), self.shown_path(cx)) else {
            return vec![];
        };
        let mut out = Vec::new();
        let mut upto = String::new();
        // With several folders open, paths begin with the name of theirs.
        let first = (!self.index.places().many()).then_some(project.as_str());
        let above = usize::from(first.is_some());
        let parts: Vec<&str> = first.into_iter().chain(path.split('/')).collect();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                out.push(icon("right", t.faint).into_any_element());
            }
            if i >= above {
                if !upto.is_empty() {
                    upto.push('/');
                }
                upto.push_str(part);
            }
            let to = upto.clone();
            let last = i + 1 == parts.len();
            let crumb = div()
                .id(("crumb", i))
                .flex_shrink_0()
                .px_1()
                .rounded(px(4.))
                .hover(|d| d.bg(t.hover))
                .when(last, |d| d.text_color(t.text))
                .child(part.to_string())
                .on_click(cx.listener(move |this, _, window, cx| this.reveal(&to, window, cx)));
            out.push(crumb.into_any_element());
        }
        out
    }

    /// Shows a path among the files.
    pub fn reveal(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_section(Section::Files, window, cx);
        let is_folder = self.index.abs(path).is_dir();
        let folders = folders_of(path).skip(usize::from(!is_folder));
        self.open_folders.extend(folders);
        self.relist(cx);
        if let Some(i) = self.rows.iter().position(|r| r.path == path) {
            self.tree_scroll
                .scroll_to_item(i, gpui::ScrollStrategy::Center);
        }
    }

    // ---- comments for an agent ---------------------------------------------------------

    /// Asks for a comment on some code. `about` tells the agent which.
    pub fn ask_comment(
        &mut self,
        about: String,
        label: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| Input::new("What should change here?", false, self.theme, cx));
        let events = cx.subscribe_in(&input, window, |this, _, e, window, cx| match e {
            InputEvent::Enter => this.send_comment(window, cx),
            InputEvent::Escape => this.drop_comment(window, cx),
            InputEvent::Changed => cx.notify(),
        });
        window.focus(&input.focus_handle(cx), cx);
        self.comment = Some(Comment {
            input,
            _events: events,
            at,
            about,
            label,
            to: self.agents.addressee(),
        });
        cx.notify();
    }

    /// The selected lines of the editor in front, for a comment.
    pub fn comment_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Item::Diff(d)) = self.current().cloned() {
            d.update(cx, |d, cx| d.comment(None, cx));
            return;
        }
        let (Some(about), Some(e)) = (self.reference(cx), self.editor()) else {
            self.say("Open a file to comment on its lines".into(), cx);
            return;
        };
        let e = e.read(cx);
        let (from, to) = e.selected_lines();
        let at = e.below_caret();
        self.ask_comment(about, lines_label(from + 1, to + 1), at, window, cx);
    }

    fn drop_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.comment = None;
        let focus = self.current().map(|i| i.focus(cx));
        window.focus(&focus.unwrap_or(self.focus.clone()), cx);
        cx.notify();
    }

    fn send_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = &self.comment else { return };
        let text = c.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let text = format!("{} {text}", c.about.trim_end());
        let to = c.to.filter(|id| self.agents.get(*id).is_some());
        self.drop_comment(window, cx);
        match to {
            // You stay in the code: more comments may follow, all sent with one ↩ there.
            Some(id) => self.add_to_prompt(id, &text, cx),
            None => self.start_new_agent("claude", Some(text), window, cx),
        }
    }

    pub fn draw_comment(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = self.comment.as_ref()?;
        let to = c.to.and_then(|id| self.agents.get(id));
        let name = to.map_or("New Claude".to_string(), |a| a.info.name.clone());
        let ready = !c.input.read(cx).text().trim().is_empty();
        let panel = popup(t)
            .w(px(420.))
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(field(&c.input, window, t, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("for")
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .px_1()
                            .h(px(t.size.button))
                            .rounded_md()
                            .hover(|d| d.bg(t.hover))
                            .child(icon("agent-small", t.dim))
                            .child(div().min_w_0().truncate().child(name))
                            .child(icon("down-small", t.dim))
                            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                                let menu = this.addressees();
                                this.open_menu(e.position(), menu, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.dim)
                            .child(c.label.clone()),
                    )
                    .child(button("cancel", "Cancel", false, t).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.drop_comment(window, cx);
                        },
                    )))
                    .child(
                        button("send", "Add to prompt", ready, t).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.send_comment(window, cx);
                            },
                        )),
                    ),
            );
        let place = anchored().position(c.at).snap_to_window_with_margin(px(8.));
        let panel = deferred(place.child(panel)).with_priority(1);
        Some(panel.into_any_element())
    }

    fn addressees(&self) -> Vec<Choice> {
        let live = self
            .agents
            .all()
            .filter(|a| a.info.status != AgentStatus::Exited);
        let mut menu: Vec<Choice> = live
            .map(|a| {
                let id = a.id;
                Choice::new("agent", a.info.name.clone(), move |w, _, _| {
                    if let Some(c) = &mut w.comment {
                        c.to = Some(id);
                    }
                })
            })
            .collect();
        menu.push(Choice::new("plus", "New Claude", |w, _, _| {
            if let Some(c) = &mut w.comment {
                c.to = None;
            }
        }));
        menu
    }
}

/// `Line 3`, `Lines 3–9`
pub fn lines_label(from: usize, to: usize) -> String {
    if from == to {
        format!("Line {from}")
    } else {
        format!("Lines {from}–{to}")
    }
}

/// `a/b/c.rs` is in `a/b`, which is in `a`; the path itself too, in case it is a folder.
fn folders_of(path: &str) -> impl Iterator<Item = String> + '_ {
    Path::new(path)
        .ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_are_told_apart() {
        assert_eq!(initials("webshop-api"), "WA");
        assert_eq!(initials("anvil"), "AN");
        assert_eq!(initials("їжак_у тумані"), "ЇУ");
        assert_eq!(initials("..."), "–");
        assert_eq!(hue("anvil"), hue("anvil"));
    }

    #[test]
    fn a_path_is_in_all_its_folders() {
        let all: Vec<_> = folders_of("a/b/c.rs").collect();
        assert_eq!(all, ["a/b/c.rs", "a/b", "a"]);
        assert_eq!(folders_of("").count(), 0);
        assert_eq!(lines_label(3, 9), "Lines 3–9");
    }
}
