//! The plain frame: the bar on the left, the panes, and a line below.

use gpui::{AnyElement, Context, Window, div, prelude::*};

use crate::base::ui::divider;
use crate::workspace::Workspace;

impl Workspace {
    pub fn draw_with_menu(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
            .child(self.awake_button(cx))
            .child(self.palette_button(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.top_end(top, window))
            .child(self.draw_work(window, cx))
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(t.line)
                    .child(self.draw_status(cx)),
            )
            .into_any_element()
    }
}
