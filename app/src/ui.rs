//! Small pieces every view is made of.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, AnyView, App, Context, Div, ElementId, Hsla, SharedString,
    Stateful, Svg, Window, div, ease_in_out, prelude::*, px, svg,
};
use hefest_core::AgentStatus;

use crate::icons::small;
use crate::platform::keys;
use crate::sizes::{EDGE, INSET, ROUND};
use crate::theme::Theme;

/// Icons lie on whole pixels at the size they are drawn for: 18, 14 for `…-small` and 20 for
/// `…-big`. Any other size blurs them.
pub fn icon(name: &'static str, color: Hsla) -> Svg {
    let size = match name.rsplit_once('-') {
        Some((_, "big")) => 20.,
        Some((_, "small")) => 14.,
        _ => 18.,
    };
    svg()
        .path(name)
        .size(px(size))
        .flex_none()
        .text_color(color)
}

pub fn icon_button(id: impl Into<ElementId>, name: &'static str, t: Theme) -> Stateful<Div> {
    bare_button(id, t).child(icon(small(name), t.dim))
}

/// One whose icon is still to come.
pub fn bare_button(id: impl Into<ElementId>, t: Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(t.size.button))
        .rounded(px(ROUND))
        .hover(|d| d.bg(t.hover))
        .active(|d| d.bg(t.active))
}

/// A labelled button; `main` is the one thing to press here. The others are outlined, here as in
/// the title bar.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    main: bool,
    t: Theme,
) -> Stateful<Div> {
    let label = label.into();
    let (back, edge, text) = if main {
        (t.accent, t.accent, t.on_accent)
    } else {
        (gpui::transparent_black(), t.edge, t.text)
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_1p5()
        .h(px(t.size.button))
        .px(px(10.))
        .rounded(px(ROUND))
        .border_1()
        .border_color(edge)
        .bg(back)
        .text_color(text)
        .map(|d| match main {
            true => d.hover(|d| d.opacity(0.9)).active(|d| d.opacity(0.8)),
            false => d.hover(|d| d.bg(t.hover)).active(|d| d.bg(t.active)),
        })
        // Without one, what is added stands alone: an empty label would still take a gap.
        .when(!label.is_empty(), |d| d.child(label))
}

/// A button with an icon in front of its label.
pub fn icon_label(
    id: impl Into<ElementId>,
    image: &'static str,
    label: impl Into<SharedString>,
    t: Theme,
) -> Stateful<Div> {
    button(id, "", false, t)
        .pl(px(7.))
        .child(icon(small(image), t.dim))
        .child(label.into())
}

pub fn chip(text: impl Into<SharedString>, color: Hsla, t: Theme) -> Div {
    div()
        .flex_none()
        .px_1p5()
        .rounded(px(4.))
        .text_size(px(t.size.small))
        .line_height(px(t.size.line))
        .text_color(color)
        .bg(color.opacity(0.14))
        .child(text.into())
}

/// The top of the side panel: its name and its buttons.
pub fn panel_head(text: impl Into<SharedString>, t: Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(t.size.head))
        .pl(px(EDGE))
        // The panel's close button is there.
        .pr(px(t.size.button + 16.))
        .text_size(px(t.size.title))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(t.text)
        .child(div().flex_1().min_w_0().truncate().child(text.into()))
}

/// The top of a part of a panel that folds up: what it is, its name, and a word about it.
/// Buttons come after.
pub fn section_head(
    id: impl Into<ElementId>,
    folded: bool,
    image: &'static str,
    name: impl Into<SharedString>,
    about: impl Into<SharedString>,
    t: Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .h(px(t.size.row))
        .pl(px(INSET))
        .rounded(px(ROUND))
        .hover(|d| d.bg(t.hover))
        .child(icon(
            if folded { "right-small" } else { "down-small" },
            t.dim,
        ))
        .child(icon(small(image), t.dim))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(name.into()),
        )
        .child(
            div()
                .flex_1()
                .truncate()
                .text_size(px(t.size.small))
                .text_color(t.dim)
                .child(about.into()),
        )
}

pub fn popup(t: Theme) -> Div {
    div()
        .occlude()
        .rounded(px(10.))
        .bg(t.popup)
        .border_1()
        .border_color(t.edge)
        .shadow_xl()
}

/// While a menu is open. A tip would cover it: the pointer still rests on the button.
pub static MENU: AtomicBool = AtomicBool::new(false);

pub struct Tip(SharedString, SharedString, Theme);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.2;
        if MENU.load(Ordering::Relaxed) {
            return div();
        }
        // Below the pointer, which would cover it.
        div().pt_4().pl_1().child(
            popup(t)
                .flex()
                .gap_2()
                .px_2()
                .py_1()
                .font_family(".SystemUIFont")
                .text_size(px(t.size.small))
                .text_color(t.text)
                .child(self.0.clone())
                .when(!self.1.is_empty(), |d| {
                    d.child(div().text_color(t.dim).child(self.1.clone()))
                }),
        )
    }
}

/// `.tooltip(tip("New terminal", "⌘T", t))`
pub fn tip(
    text: impl Into<SharedString>,
    shortcut: &str,
    t: Theme,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (text, keys) = (text.into(), SharedString::from(keys(shortcut)));
    move |_, cx| {
        let (text, keys) = (text.clone(), keys.clone());
        cx.new(|_| Tip(text, keys, t)).into()
    }
}

/// How hot an agent is: glowing while it works, bright when it waits for you, a cooling
/// ring when it is done.
pub fn heat(id: impl Into<ElementId>, status: AgentStatus, seen: bool, t: Theme) -> AnyElement {
    let dot = |size: f32| div().flex_none().size(px(size)).rounded_full();
    let core = match status {
        AgentStatus::Working => {
            let glow = Animation::new(Duration::from_millis(1600))
                .repeat_synced()
                .with_max_fps(20.)
                .with_easing(ease_in_out);
            return div()
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(18.))
                .child(dot(14.).absolute().with_animation(id, glow, move |d, at| {
                    let heat = 1. - (at * 2. - 1.).abs();
                    d.bg(t.ember.opacity(0.12 + 0.3 * heat))
                }))
                .child(dot(7.).bg(t.ember))
                .into_any_element();
        }
        AgentStatus::NeedsYou => dot(9.).bg(t.modified),
        AgentStatus::Done if !seen => dot(8.).bg(t.added),
        AgentStatus::Done => dot(8.).border_1().border_color(t.added),
        AgentStatus::Starting => dot(8.).border_1().border_color(t.ember.opacity(0.7)),
        AgentStatus::Idle => dot(8.).border_1().border_color(t.dim),
        AgentStatus::Exited => dot(6.).bg(t.faint),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .child(core)
        .into_any_element()
}

/// An empty place: what it is for, and what to do.
pub fn empty(text: impl Into<SharedString>, t: Theme) -> Div {
    div()
        .px(px(EDGE))
        .py_1()
        .text_color(t.dim)
        .child(text.into())
}

/// The keys that work in a popup, along its bottom.
pub fn keys_hint(all: &[(&'static str, &'static str)], t: Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_4()
        .h(px(32.))
        .px_4()
        .border_t_1()
        .border_color(t.line)
        .text_size(px(t.size.small))
        .text_color(t.dim)
        .children(all.iter().map(|(key, what)| {
            div()
                .flex()
                .gap_1p5()
                .child(div().text_color(t.text).child(keys(key)))
                .child(*what)
        }))
}

/// A shortcut, drawn as a key.
pub fn key_cap(shortcut: &str, t: Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(20.))
        .min_w(px(20.))
        .px_1p5()
        .rounded(px(4.))
        .border_1()
        .border_color(t.edge)
        .text_size(px(t.size.small))
        .text_color(t.dim)
        .child(keys(shortcut))
}
