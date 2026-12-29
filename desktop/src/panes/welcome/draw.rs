//! The welcome screen as it is drawn, and the help beside your work.

use super::logo::{COLUMNS, logo};
use super::*;

impl Workspace {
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
        if let Some(branch) = self.branches_label() {
            let branch = fact("at-branch", "branch", t.dim, branch, "Switch branch");
            let changes = match self.count_changes() {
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
                    branch.on_click(cx.listener(|this, e: &gpui::ClickEvent, window, cx| {
                        this.choose_branch(e.position(), window, cx);
                    })),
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
            let about = "Writes .hefest.yaml: the panes and agents this folder opens with";
            missing(
                "add-setup",
                "split",
                "Choose what opens here",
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
pub fn way(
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
pub fn section(title: String, t: Theme) -> gpui::Div {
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
