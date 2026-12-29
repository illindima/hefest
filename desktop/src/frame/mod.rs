//! What is around the panes. There are three ways, `app.layout` in the settings: only the bar on
//! the left (`frame_menu`); also your sessions on a shelf below your work (`frame_shelf`); or with
//! that a pane for each agent of a session, and one for what they made (`frame_agents`). All have
//! the same bar (`rail`), panes, side panel and buttons (`chrome`).

pub mod agents;
pub mod chrome;
pub mod menu;
pub mod rail;
pub mod shelf;
pub mod side;

use gpui::{AnyElement, Context, Pixels, Size, Window, div, prelude::*, px, size};
use hefest_core::config::DesktopConfig;
use hefest_core::config::desktop::AppLayout;

use crate::base::ui::{icon, tip};
use crate::panes::CORNER;
use crate::workspace::Workspace;
use crate::workspace::picker::Choice;

impl Workspace {
    pub fn has_shelf(&self) -> bool {
        matches!(
            self.config.desktop.layout,
            AppLayout::Parallel | AppLayout::Crew
        )
    }

    pub fn draw_frame(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match self.config.desktop.layout {
            AppLayout::Solo => self.draw_with_menu(window, cx),
            AppLayout::Parallel | AppLayout::Crew => self.draw_with_shelf(window, cx),
        }
    }

    /// What the frame leaves of the window to the panes is that much less.
    pub fn frame_takes(&self) -> Size<Pixels> {
        let t = self.theme.size;
        let above = t.bar + self.above_panes();
        size(px(t.rail), px(above + self.below_panes()))
    }

    /// How high what is below the panes is.
    pub fn below_panes(&self) -> f32 {
        let status = self.theme.size.row;
        match self.config.desktop.layout {
            AppLayout::Solo => status,
            AppLayout::Parallel => status + self.shelf_height(),
            AppLayout::Crew => status + self.shelf_height() + self.result_line(),
        }
    }

    /// The bar on the left, and the panes.
    pub fn draw_work(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.draw_rail(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .border_l_1()
                    .border_t_1()
                    .border_color(self.theme.line)
                    .rounded_tl(px(CORNER))
                    .children(self.draw_task(cx))
                    .child(self.draw_panes(window, cx))
                    .children(self.draw_result_line(cx)),
            )
    }

    pub fn set_layout(&mut self, to: AppLayout, window: &mut Window, cx: &mut Context<Self>) {
        if self.config.desktop.layout == to {
            return;
        }
        self.tried("SwitchLayout");
        self.config.desktop.layout = to;
        self.layout_changed(window, cx);
        let new = |text: &str| DesktopConfig::with_layout(text, to);
        self.keep_in_file("The layout", "app.layout", new, cx);
    }

    pub fn layout_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing may be left where it is not shown.
        if !self.has_shelf() {
            self.clear_shelf();
        }
        if self.lays_agents() {
            self.spread_agents();
            self.fit_result(window, cx);
            self.look_at_changes(cx);
        }
        // The panes are measured anew; the panel and the terminals keep their size.
        self.viewport = None;
        self.focus_pane(self.focused, window, cx);
    }

    fn mode_menu(&self) -> Vec<Choice> {
        let now = self.config.desktop.layout;
        let modes = AppLayout::ALL.map(|to| {
            let run = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                w.set_layout(to, window, cx);
            };
            Choice::new(image(to).0, to.title(), run)
                .detail(to.about())
                .on(now == to)
        });
        let theme = Choice::new("theme", "Theme…", |w, window, cx| {
            w.pick_theme(window, cx)
        });
        let mut all = Vec::from(modes);
        all.push(theme.hint(self.theme.name.title()).apart());
        all
    }

    /// Which way the window is, and the others.
    pub fn mode_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let now = self.config.desktop.layout;
        div()
            .id("mode")
            .debug_selector(|| "mode".into())
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(t.size.bar_button))
            .px_2()
            .rounded_md()
            .text_color(t.dim)
            .hover(|d| d.bg(t.hover))
            .active(|d| d.bg(t.active))
            .child(icon(image(now).1, t.dim))
            .when(self.roomy(), |d| d.child(now.title()))
            .child(icon("down-small", t.dim))
            // It would cover the menu.
            .when(self.menu.is_none(), |d| {
                d.tooltip(tip("Mode and theme", "⌥⌘S", t))
            })
            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                let at = gpui::point(e.position().x, px(this.theme.size.bar - 4.));
                this.open_menu(at, this.mode_menu(), cx);
            }))
    }
}

/// Small windows, in the menu and in the title bar.
fn image(of: AppLayout) -> (&'static str, &'static str) {
    match of {
        AppLayout::Solo => ("simple", "simple-big"),
        AppLayout::Parallel => ("shelf", "shelf-big"),
        AppLayout::Crew => ("panes", "panes-big"),
    }
}
