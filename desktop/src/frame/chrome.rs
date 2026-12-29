//! What a frame around the work is made of (`frame`): the parts of the title bar, the path of what
//! is shown, and the box to comment on code for an agent.

use gpui::{
    Action, AnyElement, App, Context, Entity, Focusable, Hsla, MouseButton, MouseMoveEvent, Pixels,
    Point, SharedString, Subscription, Window, WindowControlArea, anchored, deferred, div,
    prelude::*, px,
};
use hefest_agents::voice::Kind;
use hefest_core::model::agent::program as known;
use hefest_core::{AgentStatus, DiffTarget};

use crate::app::updates::Update;
use crate::base::actions::*;
use crate::base::input::{Input, InputEvent, field};
use crate::base::platform::{MAC, TERMINAL_KEY, keys};
use crate::base::sizes::{TITLE_START, WINDOW_BUTTON, WINDOW_SIGN};
use crate::base::tree;
use crate::base::ui::program_icon;
use crate::base::ui::{button, divider, heat, icon, key_cap, lines_label, popup, tip};
use crate::frame::side::Section;
use crate::panes::Item;
use crate::workspace::Workspace;
use crate::workspace::commands::keys_of;
use crate::workspace::picker::{Choice, Tab};

/// A comment being written about some lines, for an agent.
pub struct Comment {
    input: Entity<Input>,
    _events: Subscription,
    at: Point<Pixels>,
    /// Goes in front of the comment: `@src/main.rs#L20`.
    about: String,
    label: String,
    /// The agent it is for. None: a new Claude.
    pub to: Option<u64>,
}

impl Workspace {
    /// What is written in a box over the panes goes on there.
    pub fn focus_box(&self, window: &mut Window, cx: &mut Context<Self>) {
        let comment = self.comment.as_ref().map(|c| &c.input);
        let report = self.reporting.as_ref().map(|r| &r.text);
        if let Some(input) = comment.or(report) {
            window.focus(&input.focus_handle(cx), cx);
        }
    }

    pub fn project(&self) -> Option<String> {
        self.root.as_ref()?.file_name()?;
        Some(self.index.places().title())
    }

    /// The title bar. It is the same in every mode, so none can lack what another has.
    pub fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let top = self
            .top(window, cx)
            .child(self.project_button(cx))
            .children(self.branch_button(cx))
            .child(self.top_space())
            .children(self.update_button(cx))
            .child(self.search_button(window, cx))
            .children(self.agents_button(cx))
            .children(self.voice_button(cx))
            .when(self.root.is_some(), |d| {
                d.child(self.start_button("top", cx))
            })
            .child(divider(t))
            .children(self.run_button(cx))
            .child(self.arrange_button(cx))
            .child(self.terminal_button(cx))
            .child(divider(t))
            .child(self.mode_button(cx))
            .child(self.awake_button(cx));
        self.top_end(top, window)
    }

    /// The title bar, empty. `top_end` closes it.
    fn top(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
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
            .gap_1()
            .pl(px(if window.is_fullscreen() {
                10.
            } else {
                TITLE_START
            }))
            .pr_2()
    }

    fn top_end(
        &self,
        top: gpui::Stateful<gpui::Div>,
        window: &Window,
    ) -> gpui::Stateful<gpui::Div> {
        top.when(!MAC && !window.is_fullscreen(), |d| {
            d.pr_0().child(self.window_buttons(window))
        })
    }

    /// Something in the title bar with a name.
    fn pick(&self, id: &'static str) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        div()
            .id(id)
            .flex()
            // In a narrow window the names give way, not the buttons.
            .flex_shrink(1.)
            .min_w(px(60.))
            .items_center()
            .gap_1p5()
            .h(px(t.size.bar_button))
            .max_w(px(280.))
            .px_2()
            .rounded_md()
    }

    /// The project, and its menu.
    pub fn project_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        self.pick("project")
            .hover(|d| d.bg(t.hover))
            .when(self.menu.is_none(), |d| {
                d.tooltip(tip("Folders and projects", "", t))
            })
            .child(icon("folder-big", t.dim))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(
                        self.called
                            .clone()
                            .or_else(|| self.project())
                            .unwrap_or("No folder open".into()),
                    ),
            )
            .child(icon("down-small", t.dim))
            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                let menu = this.project_menu(cx);
                let at = gpui::point(e.position().x, px(this.theme.size.bar - 4.));
                this.open_menu(at, menu, cx);
            }))
    }

    pub fn branch_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let b = self.branches_label()?;
        let several = self.repos().count() > 1;
        let about = match several {
            true => "Branches of your repositories",
            false => "Switch branch",
        };
        Some(
            self.pick("branch")
                .hover(|d| d.bg(t.hover))
                .text_color(t.dim)
                .when(self.menu.is_none(), |d| d.tooltip(tip(about, "", t)))
                .child(icon("branch-big", t.dim))
                .child(div().min_w_0().truncate().child(b))
                .child(icon("down-small", t.dim))
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                    let at = gpui::point(e.position().x, px(this.theme.size.bar - 4.));
                    this.choose_branch(at, window, cx);
                })),
        )
    }

    /// How many agents wait for you or work, if any do.
    pub fn agents_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let (text, status, about) = self.agents_label(cx)?;
        let waits = status == AgentStatus::NeedsYou;
        Some(
            self.pick("agents")
                .debug_selector(|| "top-agents".into())
                // In a narrow window it gives way before the names do.
                .flex_shrink(8.)
                .when(waits, |d| {
                    // Beside a button with a color of its own.
                    d.mr_2()
                        .bg(t.ask)
                        .text_color(t.ask_text)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .hover(|d| {
                    if waits {
                        d.opacity(0.85)
                    } else {
                        d.bg(t.hover)
                    }
                })
                .tooltip(tip(about, "⌥⌘A", t))
                .child(heat(status, false, t))
                .child(div().min_w_0().truncate().child(text))
                .on_click(cx.listener(|this, _, window, cx| this.show_waiting(window, cx))),
        )
    }

    /// Windows itself moves the window by this part, and maximizes it on a double click.
    pub fn top_space(&self) -> impl IntoElement + use<> {
        div()
            .flex_1()
            .h_full()
            .when(!MAC, |d| d.window_control_area(WindowControlArea::Drag))
    }

    /// Everything that can be searched or done, in one field.
    pub fn search_button(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let wide = f32::from(window.viewport_size().width) > t.size.text * 84.;
        div()
            .id("open")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap_2()
            .h(px(t.size.bar_button))
            .min_w(px(t.size.bar_button))
            .when(wide, |d| d.px_2())
            .rounded_md()
            .text_color(t.dim)
            .hover(|d| d.bg(t.hover))
            .active(|d| d.bg(t.active))
            .child(icon("search-big", t.dim))
            .when(wide, |d| {
                d.child("Search or do")
                    .child(div().text_color(t.faint).child(keys("⇧ ⇧")))
            })
            .tooltip(tip("Search everywhere", "⇧ ⇧", t))
            .on_click(cx.listener(|this, _, window, cx| {
                this.search_everywhere(Tab::All, "", window, cx);
            }))
    }

    /// Whether there is room for names beside the icons.
    pub fn roomy(&self) -> bool {
        let wide = self.viewport.map_or(0., |v| f32::from(v.width));
        wide > self.theme.size.text * 94.
    }

    /// Those one needs most have their names first.
    fn has_name(&self, id: &str) -> bool {
        let wide = self.viewport.map_or(0., |v| f32::from(v.width));
        let most = matches!(id, "run" | "arrange" | "dock");
        self.roomy() && (most || wide > self.theme.size.text * 130.)
    }

    /// A button in the title bar, with its name where there is room.
    pub fn bar_button(
        &self,
        id: &'static str,
        image: &'static str,
        name: &'static str,
        on: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        self.tinted_button(id, image, name, on, if on { t.text } else { t.dim })
    }

    /// The same with an icon of another color.
    pub fn tinted_button(
        &self,
        id: &'static str,
        image: &'static str,
        name: &'static str,
        on: bool,
        tint: Hsla,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        let named = self.has_name(id);
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap_1p5()
            .h(px(t.size.bar_button))
            .min_w(px(t.size.bar_button))
            .when(named, |d| d.px_2())
            .rounded_md()
            .text_color(if on { t.text } else { t.dim })
            .when(on, |d| d.bg(t.active))
            .hover(|d| d.bg(t.hover))
            .active(|d| d.bg(t.active))
            .child(icon(image, tint))
            .when(named, |d| d.child(name))
    }

    pub fn run_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        self.has_projects().then(|| {
            self.bar_button("run", "play-big", "Run", false)
                // It would cover the menu.
                .when(self.menu.is_none(), |d| {
                    d.tooltip(tip("Run or test", "F5", t))
                })
                .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                    let at = gpui::point(e.position().x, px(this.theme.size.bar - 4.));
                    this.open_menu(at, this.run_menu(), cx);
                }))
        })
    }

    pub fn terminal_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        self.bar_button("dock", "terminal-big", "Terminal", self.dock_shown())
            .tooltip(tip("Terminal", TERMINAL_KEY, t))
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_dock(&ToggleTerminal, window, cx);
            }))
    }

    /// Problems, history and settings, the end of the menu or of the title bar: icon, name,
    /// shortcut, and the color of a dot.
    pub fn ends(&self) -> Vec<(&'static str, &'static str, &'static str, Option<Hsla>)> {
        let mark = match self.problem_counts() {
            (0, 0) => None,
            (0, _) => Some(self.theme.modified),
            _ => Some(self.theme.removed),
        };
        let mut out = vec![("warning-big", "Problems", "⇧⌘M", mark)];
        if self.git.repo.is_some() {
            out.push(("history-big", "History", "⇧⌘H", None));
        }
        out.push(("sliders-big", "Settings", "⌘,", None));
        out
    }

    pub fn press_end(
        &mut self,
        name: &str,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match name {
            "Problems" => self.pick_problem(&ShowProblems, window, cx),
            "History" => self.open_history(window, cx),
            _ => {
                let menu = self.settings_menu(window, cx);
                self.open_menu(at, menu, cx);
            }
        }
    }

    /// The settings, and what else is about Hefest itself. Windows has no menu bar for that.
    fn settings_menu(&self, window: &Window, cx: &App) -> Vec<Choice> {
        let update = match self.update_state(cx) {
            Update::None => "Check for updates".to_string(),
            Update::Available(new) => format!("Update to {new}"),
            Update::Installing(new) => format!("Installing {new}…"),
            Update::Ready(_) => "Restart to update".to_string(),
        };
        let one = |image, title: String, action: Box<dyn Action>| {
            let keys = keys_of(action.as_ref(), window);
            Choice::new(image, title, move |_, window, cx| {
                window.dispatch_action(action.boxed_clone(), cx);
            })
            .hint(keys)
        };
        vec![
            one("sliders", "Open config.yaml".into(), Box::new(Settings)),
            one("theme", "Choose a theme…".into(), Box::new(ChooseTheme)),
            one("pull", update, Box::new(CheckForUpdates)),
            one("bug", "Report a problem…".into(), Box::new(ReportProblem)).apart(),
            one("trash", "Uninstall Hefest…".into(), Box::new(Uninstall)),
        ]
    }

    // ---- notes at the bottom -----------------------------------------------------------

    /// What can be done right now, with its keys. A click does it, too.
    fn notes(&self) -> Vec<(&'static str, &'static str, Box<dyn Action>)> {
        let agent = match self.current() {
            Some(Item::Terminal(v)) => self.agents.of(v),
            _ => None,
        };
        let mut out: Vec<(&str, &str, Box<dyn Action>)> = Vec::new();
        match (agent, self.current()) {
            (Some(a), _) if a.info.request.is_some() => {
                out.push(("⌥⌘Y", "Allow once", Box::new(AllowAgent)));
                out.push(("⌥⌘U", "Deny", Box::new(DenyAgent)));
            }
            _ if self.voice.is_some() => match self.voice.as_ref().map(|v| v.kind) {
                Some(Kind::Call) => out.push(("⌥⌘B", "End voice chat", Box::new(CallAgent))),
                _ => out.push(("⌥⌘V", "Stop listening", Box::new(TalkToAgent))),
            },
            (_, Some(Item::Editor(_))) if self.agents.all().next().is_some() => {
                out.push(("⌘L", "Send code to an agent", Box::new(SendToAgent)));
            }
            _ => {}
        }
        if self.root.is_some() {
            out.push(("⌥⌘C", "New Claude", Box::new(NewClaude)));
        }
        if self.agents.all().next().is_some() {
            out.push(("⌥⌘A", "Next agent", Box::new(NextAgent)));
        }
        out.push(("⌥⌘P", "Arrange panes", Box::new(ArrangePanes)));
        out
    }

    pub fn draw_notes(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        // Those that fit beside what the line says about a file.
        let editing = matches!(self.current(), Some(Item::Editor(_)));
        let most = match self.roomy() {
            true => usize::MAX,
            false if editing => 0,
            false => 3,
        };
        let one = |(at, what, action): (&'static str, &'static str, Box<dyn Action>)| {
            div()
                .id(what)
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .h(px(t.size.row - 4.))
                .px_1p5()
                .rounded(px(5.))
                .hover(|d| d.bg(t.hover).text_color(t.text))
                .child(key_cap(at, t))
                .child(what)
                .on_click(cx.listener(move |_, _, window, cx| {
                    window.dispatch_action(action.boxed_clone(), cx);
                }))
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .children(self.notes().into_iter().take(most).map(one)),
        )
    }

    /// Whether a section of the side panel is shown, and the color of its dot if it has news.
    pub fn section_state(&self, s: Section, cx: &App) -> (bool, Option<Hsla>) {
        let t = self.theme;
        let asking = crate::agents::others::background(cx);
        let asking = asking.iter().filter(|b| b.needs_you()).count();
        let dot = match s {
            Section::Git if self.git.iter().any(|(_, g)| !g.changes.is_empty()) => Some(t.steel),
            Section::Agents if self.agents.asking() + asking > 0 => Some(t.modified),
            Section::Agents if self.agents.waiting() > 0 => Some(t.added),
            Section::Agents if self.agents.working() > 0 => Some(t.ember),
            _ => None,
        };
        let searching = s == Section::Search && matches!(self.current(), Some(Item::Search(_)));
        (searching || self.side_shown() && self.section == s, dot)
    }

    /// Opens a section, or hides the panel if it is there already.
    pub fn press_section(&mut self, s: Section, window: &mut Window, cx: &mut Context<Self>) {
        if s == Section::Search {
            // In a pane; the panel is for results that are kept. The one in front is enough.
            match self.current().cloned() {
                Some(open @ Item::Search(_)) => self.show(&open, window, cx),
                _ => self.open_search_tab(window, cx),
            }
        } else if self.side_shown() && self.section == s {
            self.hide_sidebar(window, cx);
        } else {
            self.show_section(s, window, cx);
        }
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

    /// How the agents are, as few words as can be: those that ask, or else what is new.
    pub fn agents_label(&self, cx: &App) -> Option<(String, AgentStatus, &'static str)> {
        let now = self.agents_now(cx);
        let mut says = Vec::new();
        match now.asking {
            0 => {}
            1 => says.push("1 needs you".to_string()),
            n => says.push(format!("{n} need you")),
        }
        if now.done > 0 {
            says.push(format!("{} done", now.done));
        }
        if now.working > 0 {
            says.push(format!("{} working", now.working));
        }
        let (status, about) = match now {
            n if n.asking > 0 => (AgentStatus::NeedsYou, "Go to the agent that waits"),
            n if n.done > 0 => (AgentStatus::Done, "See what came of it"),
            n if n.working > 0 => (AgentStatus::Working, "Go to the agent at work"),
            _ => return None,
        };
        Some((says.join(", "), status, about))
    }

    fn project_menu(&self, cx: &App) -> Vec<Choice> {
        let (image, open) = match self.root {
            Some(_) => ("plus", "Add a folder…"),
            None => ("folder", "Open a folder…"),
        };
        let mut menu = vec![
            Choice::new(image, open, |w, window, cx| {
                w.choose_folder(&OpenFolder, window, cx);
            })
            .hint("⌘O"),
            Choice::new("pull", "Clone a repository…", |w, window, cx| {
                w.clone_repo(window, cx);
            }),
        ];
        if self.root.is_some() {
            menu.extend(self.removals());
            menu.push(Choice::new("window", "New window", |_, _, cx| {
                cx.defer(|cx| crate::open_window(None, cx));
            }));
        }
        if self.git.repo.is_some() {
            let worktrees = |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                w.show_section(Section::Trees, window, cx);
            };
            menu.push(Choice::new("trees", "Worktrees", worktrees));
        }
        if !self.beside(cx).is_empty() {
            let mut all = self.session_choices(cx);
            all.append(&mut menu);
            menu = all;
        }
        let open = self.beside(cx).into_iter();
        let open: Vec<_> = open.filter_map(|v| v.read(cx).root.clone()).collect();
        let here = self.folders();
        let others = self
            .recent
            .iter()
            .filter(|p| !here.contains(p) && !open.contains(p));
        let mut others = others.take(8).map(|p| {
            let path = p.clone();
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let (image, name) = match self.root {
                // It gets a session, and does not come to those that are open.
                Some(_) if hefest_git::is_linked(p) => ("branch", name.into_owned()),
                Some(_) => ("plus", format!("Add {name}")),
                None => ("history", name.into_owned()),
            };
            Choice::new(image, name, move |w, window, cx| w.open(&path, window, cx))
        });
        menu.extend(others.next().map(Choice::apart));
        menu.extend(others);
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
        // In the title bar it is as large as what is beside it, and the main thing to press.
        let top = id == "top";
        let (back, edge, text) = match top {
            true => (t.accent, t.on_accent.opacity(0.3), t.on_accent),
            false => (gpui::transparent_black(), t.edge, t.text),
        };
        let (high, image) = match (id, image) {
            ("top", "copilot") => (t.size.bar_button, "copilot-big"),
            ("top", "codex") => (t.size.bar_button, "codex-big"),
            ("top", "kiro") => (t.size.bar_button, "kiro-big"),
            ("top", _) => (t.size.bar_button, "agent-big"),
            (_, other) => (t.size.button, other),
        };
        let part = |id: SharedString| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_1p5()
                .h_full()
                .hover(|d| {
                    d.bg(if top {
                        t.on_accent.opacity(0.12)
                    } else {
                        t.hover
                    })
                })
                .active(|d| {
                    d.bg(if top {
                        t.on_accent.opacity(0.2)
                    } else {
                        t.active
                    })
                })
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(high))
            .rounded_md()
            .bg(back)
            .text_color(text)
            .when(!top, |d| d.border_1().border_color(edge))
            .overflow_hidden()
            .child(
                part(format!("{id}-start").into())
                    .debug_selector(move || format!("{id}-start"))
                    .px_2()
                    .when(top, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .child(icon(image, text))
                    .child(name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.new_agent(&program, window, cx);
                    })),
            )
            .child(div().w(px(1.)).h_full().bg(edge))
            .child(
                part(format!("{id}-other").into())
                    .px_1()
                    .when(self.menu.is_none(), |d| {
                        d.tooltip(tip("Start another agent", "", t))
                    })
                    .child(icon("down-small", if top { text } else { t.dim }))
                    .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                        let choices = this.agent_choices();
                        let mut at = e.position();
                        // Under the button, not over it.
                        at.y += px(16.);
                        this.open_menu(at, choices, cx);
                    })),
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
        let folders = tree::folders_of(path).skip(usize::from(!is_folder));
        self.open_folders.extend(folders);
        self.relist(cx);
        self.scroll_tree_to(path);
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

/// News, on the corner of a button.
pub fn dot(color: Hsla) -> impl IntoElement {
    div()
        .absolute()
        .top(px(2.))
        .right(px(2.))
        .size(px(6.))
        .rounded_full()
        .bg(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_have_a_label() {
        assert_eq!(lines_label(3, 9), "Lines 3–9");
    }
}
