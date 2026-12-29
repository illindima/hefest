//! The bar on the left, the same in both layouts: an icon for each section of the side panel, and
//! below them what opens elsewhere. The name of one, with its keys and its news, is beside it as
//! soon as the pointer is there.

use std::time::Duration;

use gpui::{App, Context, Div, Hsla, Stateful, div, prelude::*, px};

use crate::base::sizes::{RAIL_GAP, RAIL_GAP_LEAST};
use crate::base::ui::{icon, tip_beside};
use crate::frame::chrome::dot;
use crate::frame::side::Section;
use crate::workspace::Workspace;

const SECTIONS: [Section; 7] = [
    Section::Files,
    Section::Search,
    Section::Git,
    Section::Trees,
    Section::Tasks,
    Section::Agents,
    Section::Brain,
];

/// Icons have no names under them, so nobody should have to wait for one.
const SOON: Duration = Duration::from_millis(80);

impl Workspace {
    fn rail_item(
        &self,
        image: &'static str,
        name: &'static str,
        (about, keys): (Option<String>, &'static str),
        (open, front): (bool, bool),
        news: Option<Hsla>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let says = about.map_or(name.to_string(), |a| format!("{name}: {a}"));
        div()
            .id(name)
            .debug_selector(|| format!("rail-{}", name.to_lowercase()))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(t.size.rail_button))
            .rounded_lg()
            .map(|d| match open {
                true => d.bg(t.active),
                false => d.hover(|d| d.bg(t.hover)),
            })
            .active(|d| d.bg(t.active))
            .child(
                div()
                    .relative()
                    .p(px(3.))
                    .child(icon(image, if open || front { t.text } else { t.dim }))
                    .children(news.map(dot)),
            )
            .tooltip(tip_beside(says, keys, t))
            .tooltip_show_delay(SOON)
    }

    /// What its dot means, in words.
    fn section_news(&self, s: Section, cx: &App) -> Option<String> {
        match s {
            Section::Git => {
                let all: usize = self.git.iter().map(|(_, g)| g.changes.len()).sum();
                match all {
                    0 => None,
                    1 => Some("1 file".into()),
                    n => Some(format!("{n} files")),
                }
            }
            Section::Agents => self.agents_label(cx).map(|l| l.0),
            _ => None,
        }
    }

    pub fn draw_rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let mut items = Vec::new();
        for s in SECTIONS {
            let (image, name, keys) = s.look();
            let (on, news) = self.section_state(s, cx);
            let about = self.section_news(s, cx);
            // One place is lit: the panel that is open. A search in front of it is a tab.
            let open = on && (s != Section::Search || !self.side_shown());
            let item = self.rail_item(image, name, (about, keys), (open, on), news);
            items.push(item.on_click(cx.listener(move |this, _, window, cx| {
                this.press_section(s, window, cx);
            })));
            // The search is a tab in a pane. What was kept of one is in the panel.
            let kept = self.side_shown() && self.section == Section::Search;
            if s == Section::Search && (kept || !self.search.found.is_empty()) {
                let item =
                    self.rail_item("pin-big", "Kept results", (None, ""), (kept, kept), None);
                items.push(
                    item.on_click(cx.listener(move |this, _, window, cx| match kept {
                        true => this.hide_sidebar(window, cx),
                        false => this.show_section(Section::Search, window, cx),
                    })),
                );
            }
        }
        let ends = self.ends().into_iter().map(|(image, name, keys, news)| {
            self.rail_item(image, name, (None, keys), (false, false), news)
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                    // Beside the bar: a menu does not cover its icons.
                    let at = gpui::point(px(this.theme.size.rail), e.position().y);
                    this.press_end(name, at, window, cx);
                }))
        });
        let ends: Vec<_> = ends.collect();
        // In a low window they move together, before anything has to scroll.
        let all = (items.len() + ends.len()) as f32;
        let high = self.viewport.map_or(f32::MAX, |v| f32::from(v.height));
        let room = high - t.size.bar - self.below_panes() - 16. - all * t.size.rail_button;
        let gap = (room / all).clamp(RAIL_GAP_LEAST, RAIL_GAP).floor();
        let column = || div().flex().flex_col().items_center().w_full();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .w(px(t.size.rail))
            .h_full()
            .child(
                // In a very low window it scrolls, and what is below stays.
                column()
                    .id("sections")
                    .debug_selector(|| "sections".into())
                    .flex_1()
                    .min_h_0()
                    .pt(px(6.))
                    .overflow_y_scroll()
                    .gap(px(gap))
                    .children(items),
            )
            .child(
                column()
                    .flex_none()
                    .gap(px(gap))
                    .pt(px(gap))
                    .pb_2()
                    .children(ends),
            )
    }
}
