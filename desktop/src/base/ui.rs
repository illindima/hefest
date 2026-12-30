//! Small pieces every view is made of.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gpui::{
    AnyElement, AnyView, App, Context, Div, ElementId, Hsla, Pixels, Point, SharedString, Stateful,
    Svg, Window, div, prelude::*, px, svg,
};
use hefest_core::AgentStatus;
use hefest_core::config::ThemeName;
use hefest_core::model::agent::program;

use crate::base::icons::big;
use crate::base::platform::keys;
use crate::base::sizes::{EDGE, INSET, ROUND};
use crate::base::theme::Theme;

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

/// A button in a row of a list.
pub fn icon_button(id: impl Into<ElementId>, name: &'static str, t: Theme) -> Stateful<Div> {
    bare_button(id, t).child(icon(name, t.dim))
}

/// One of several in a row of a list; `name` is that of a small icon.
pub fn row_button(id: impl Into<ElementId>, name: &'static str, t: Theme) -> Stateful<Div> {
    icon_button(id, name, t).size(px(t.size.row_button))
}

/// A button on top of a pane or a panel, as large as those in the title bar.
pub fn tool_button(id: impl Into<ElementId>, name: &'static str, t: Theme) -> Stateful<Div> {
    bare_button(id, t).child(icon(big(name), t.dim))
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

/// Between groups of buttons.
pub fn divider(t: Theme) -> Div {
    div().flex_none().w(px(1.)).h(px(16.)).mx_1().bg(t.edge)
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
        .child(icon(image, t.dim))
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

/// What a theme looks like: its ground, and what is written, pressed and live on it.
pub fn swatch(name: ThemeName) -> Div {
    let t = Theme::named(name);
    let dot = |color| div().size(px(5.)).rounded_full().bg(color);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(2.))
        .w(px(28.))
        .h(px(18.))
        .rounded(px(5.))
        .border_1()
        .border_color(t.edge)
        .bg(t.plate)
        .children([t.text, t.accent, t.ember].map(dot))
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
        .child(icon(image, t.dim))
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
    plate(t).occlude()
}

/// It looks like one, and the pointer goes through it: for what is dragged along with it, which
/// would otherwise land on itself.
pub fn plate(t: Theme) -> Div {
    div()
        .rounded(px(10.))
        .bg(t.popup)
        .border_1()
        .border_color(t.edge)
        .shadow_xl()
}

/// While a menu is open. A tip would cover it: the pointer still rests on the button.
pub static MENU: AtomicBool = AtomicBool::new(false);

/// Where a button was pressed last, until the pointer leaves it. What it opened is there now, and
/// what it does is known.
static PRESSED: AtomicU64 = AtomicU64::new(u64::MAX);

/// How far the pointer goes before it has left.
const LEFT: f32 = 24.;

pub fn pressed(at: Point<Pixels>) {
    let (x, y) = (f32::from(at.x).to_bits(), f32::from(at.y).to_bits());
    PRESSED.store(u64::from(x) << 32 | u64::from(y), Ordering::Relaxed);
}

/// Whether the pointer still rests where it was pressed.
pub fn rests(at: Point<Pixels>) -> bool {
    let kept = PRESSED.load(Ordering::Relaxed);
    if kept == u64::MAX {
        return false;
    }
    let (x, y) = (
        f32::from_bits((kept >> 32) as u32),
        f32::from_bits(kept as u32),
    );
    let still = (f32::from(at.x) - x).abs() < LEFT && (f32::from(at.y) - y).abs() < LEFT;
    if !still {
        PRESSED.store(u64::MAX, Ordering::Relaxed);
    }
    still
}

/// A text, its keys, and whether it is beside the pointer.
pub struct Tip(SharedString, SharedString, Theme, bool);

impl Render for Tip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.2;
        if MENU.load(Ordering::Relaxed) || rests(window.mouse_position()) {
            return div();
        }
        // Below the pointer, which would cover it.
        let place = match self.3 {
            // Level with the button.
            true => div()
                .relative()
                .top(px(-t.size.button / 2.))
                .pl(px(t.size.rail_button)),
            false => div().pt_4().pl_1(),
        };
        place.child(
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
        cx.new(|_| Tip(text, keys, t, false)).into()
    }
}

/// The same, to the right of a button in the bar on the left, and at once legible.
pub fn tip_beside(
    text: impl Into<SharedString>,
    shortcut: &str,
    t: Theme,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (text, keys) = (text.into(), SharedString::from(keys(shortcut)));
    move |_, cx| {
        let tip = Tip(text.clone(), keys.clone(), t, true);
        cx.new(|_| tip).into()
    }
}

/// How an agent is doing: at work, waiting for you, done. The marks differ in shape as well as in
/// color, and stand still: what moves takes the eye from the work.
pub fn heat(status: AgentStatus, seen: bool, t: Theme) -> AnyElement {
    let (name, color) = match status {
        AgentStatus::Working => ("working", t.ember),
        AgentStatus::NeedsYou => ("asking", t.modified),
        AgentStatus::Done if !seen => ("done", t.added),
        AgentStatus::Done => ("done", t.faint),
        AgentStatus::Starting => ("todo", t.ember),
        AgentStatus::Idle => ("todo", t.dim),
        AgentStatus::Exited => ("minus", t.faint),
    };
    icon(name, color).into_any_element()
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

/// `Line 3`, `Lines 3–9`
pub fn lines_label(from: usize, to: usize) -> String {
    if from == to {
        format!("Line {from}")
    } else {
        format!("Lines {from}–{to}")
    }
}

/// The mark of an agent's program.
pub fn program_icon(name: &str) -> &'static str {
    match program(name).map(|p| p.name) {
        Some("copilot") => "copilot",
        Some("codex") => "codex",
        Some("kiro") => "kiro",
        _ => "agent",
    }
}

/// `+5 −3`, without what is none.
pub fn lines_changed(added: usize, removed: usize, t: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap_1()
        .text_size(px(t.size.small))
        .when(added > 0 || removed == 0, |d| {
            d.child(div().text_color(t.added).child(format!("+{added}")))
        })
        .when(removed > 0, |d| {
            d.child(div().text_color(t.removed).child(format!("−{removed}")))
        })
}
