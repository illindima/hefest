//! The welcome screen as it is drawn, and the help beside your work.

use gpui::{HighlightStyle, InteractiveText, StyledText, UnderlineStyle};
use hefest_core::model::glance::{About, Glance};

use super::logo::{COLUMNS, lit_logo};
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
                    .mt(px(8.))
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(s.name),
            )
            .tooltip(tip(s.help, "", t))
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

    /// What goes on here, in a sentence.
    fn said(&self) -> Vec<(String, About)> {
        let project = self.project();
        let branch = self.branches_label();
        match &project {
            Some(project) => Glance {
                project,
                branch: branch.as_deref(),
                changes: self.count_changes(),
                working: self.agents.working(),
                waiting: self.agents.waiting(),
            }
            .say(),
            None => vec![
                ("Open a folder".to_string(), About::Project),
                (", and put agents to work on it.".into(), About::Nothing),
            ],
        }
    }

    /// The same as it is drawn: what matters stands out, and leads there.
    fn glance(&self, said: Vec<(String, About)>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let mut text = String::new();
        let (mut looks, mut links) = (Vec::new(), Vec::new());
        for (words, about) in said {
            let from = text.len();
            text.push_str(&words);
            let color = match about {
                About::Nothing => t.dim,
                About::Working => t.ember,
                About::Waiting => t.modified,
                _ => t.text,
            };
            let leads = !matches!(about, About::Nothing | About::Project);
            let look = HighlightStyle {
                color: Some(color),
                underline: leads.then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color.opacity(0.35)),
                    wavy: false,
                }),
                ..HighlightStyle::default()
            };
            looks.push((from..text.len(), look));
            if leads {
                links.push((from..text.len(), about));
            }
        }
        let (ranges, abouts): (Vec<_>, Vec<_>) = links.into_iter().unzip();
        let this = cx.entity().downgrade();
        let words = InteractiveText::new("glance", StyledText::new(text).with_highlights(looks))
            .on_click(ranges, move |i, window, cx| {
                let at = window.mouse_position();
                let _ = this.update(cx, |this, cx| match abouts.get(i) {
                    Some(About::Branch) => this.choose_branch(at, window, cx),
                    Some(About::Changes) => window.dispatch_action(Box::new(ShowGit), cx),
                    Some(_) => this.show_waiting(window, cx),
                    None => {}
                });
            });
        div()
            .debug_selector(|| "glance".into())
            .text_size(px((t.size.text * 1.7).round()))
            .line_height(px((t.size.text * 2.4).round()))
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(words)
            .into_any_element()
    }

    /// `width` and `height` are what there is for it.
    pub fn draw_welcome(
        &self,
        width: f32,
        height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let chosen = self.welcoming(window) && !self.help;
        let chosen = chosen.then_some(self.welcome_at);
        let Ways { first, go_on } = self.ways(window, cx);
        let wide = (width - 48.).min(WIDE);
        // Side by side while each has room for its name.
        let across = match first.len() {
            n if wide >= 132. * n as f32 => n,
            _ if wide >= 280. => 2,
            _ => 1,
        };
        let tiles = first.len();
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
        let rows = go_on.len();
        let go_on = go_on.into_iter().enumerate();
        let go_on: Vec<_> = go_on
            .map(|(i, r)| self.go_on_row(r, chosen == Some(tiles + i), cx))
            .collect();
        // Whole pixels for each cell.
        let cell = (wide / COLUMNS).floor().clamp(2., 5.);
        // All of it is seen at once: the picture is what gives way.
        let said = self.said();
        let letters: usize = said.iter().map(|s| s.0.chars().count()).sum();
        let words = (letters as f32 * t.size.text * 0.88 / wide).ceil() * t.size.text * 2.4;
        let rest = 12. * cell + words + 82. * lines.len() as f32 + 24. * 7. + t.size.control;
        let rest = rest + rows as f32 * t.size.control + if rows > 0 { t.size.row } else { 0. };
        let fits = wide >= PICTURE_WIDE && height >= rest + crate::panes::tour::HIGH;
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
        let commands: Box<dyn Action> = Box::new(CommandPalette);
        let links = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            // Their words begin where all the others do.
            .ml(px(-7.))
            .child(quiet("all-commands", "All commands", Some(commands)))
            .child(quiet("all-help", "Help", Some(Box::new(ShowHelp))))
            .when(!self.has_tour(), |d| {
                let show = quiet("show-tour", "Show tips", None);
                d.child(
                    show.debug_selector(|| "show-tour".into())
                        .on_click(cx.listener(|this, _, _, cx| this.show_tour(true, cx))),
                )
            });
        let all = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(WIDE))
            .gap(px(24.))
            .child(lit_logo(cell, t))
            .child(self.glance(said, cx))
            .child(div().flex().flex_col().gap_3().children(lines))
            .when(rows > 0, |d| {
                // Their text begins where the tiles do.
                d.child(section("Go on with".into(), t).mx(px(-12.)).children(go_on))
            })
            .when(self.has_tour() && fits, |d| d.child(self.draw_tour(cx)))
            .child(links);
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
