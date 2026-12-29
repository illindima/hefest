//! The plain frame: the bar on the left, the panes, and a line below.

use gpui::{AnyElement, Context, Window, div, prelude::*};

use crate::workspace::Workspace;

impl Workspace {
    pub fn draw_with_menu(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.title_bar(window, cx))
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
