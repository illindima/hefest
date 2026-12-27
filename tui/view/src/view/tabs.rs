//! The tab bar: tall tabs with agent marks, or one compact line.

use hefest_tui_state::AppState;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;

use crate::pane::Panes;
use crate::theme::{Glyphs, Theme};

use super::fit;

/// A tab's name from the setup, else the title of its focused pane.
fn tab_title(tab: &hefest_tui_state::Tab, panes: &Panes) -> String {
    tab.name.clone().unwrap_or_else(|| {
        panes
            .get(tab.focused)
            .map_or_else(|| "?".to_string(), |p| p.title())
    })
}

pub(super) fn tab_label(state: &AppState, panes: &Panes, index: usize) -> String {
    let tab = &state.tabs[index];
    let title = tab_title(tab, panes);
    let count = tab.root.leaves().len();
    if count > 1 {
        format!(" {}:{} +{} ", index + 1, title, count - 1)
    } else {
        format!(" {}:{} ", index + 1, title)
    }
}

/// Tall tabs: each a box with its number, the focused pane's name and a mark per agent,
/// the active one open towards the panes below.
///
/// ```text
///  ╭─────────────────╮ ╭──────────╮
///  │ 1  main.rs  ●⚑  │ │ 2  zsh   │       ctrl+] n new tab   hefest
/// ─╯                 ╰─┴──────────┴──────────────────────────────────
/// ```
pub(super) fn render_large_tabs(
    buf: &mut Buffer,
    area: Rect,
    state: &AppState,
    panes: &Panes,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<(usize, Rect)> {
    struct TabBox {
        number: String,
        title: String,
        marks: Vec<(&'static str, Style)>,
        width: u16,
    }
    let (y0, y1, y2) = (area.y, area.y + 1, area.y + 2);
    let u = glyphs.unicode;
    let (tl, tr, h, v) = if u {
        ("╭", "╮", "─", "│")
    } else {
        ("+", "+", "-", "|")
    };
    let (join, open_l, open_r) = if u {
        ("┴", "╯", "╰")
    } else {
        ("+", "+", "+")
    };
    let line = Style::new().fg(theme.border);
    let active_line = Style::new().fg(theme.border_focused);

    let boxes: Vec<TabBox> = state
        .tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            let title = fit(&tab_title(tab, panes), 24, glyphs.ellipsis);
            let marks: Vec<(&'static str, Style)> = tab
                .root
                .leaves()
                .iter()
                .filter_map(|id| state.agents.get(id))
                .map(|a| {
                    (
                        a.status.mark(u),
                        crate::panes::status_style(theme, a.status),
                    )
                })
                .collect();
            let number = (i + 1).to_string();
            // "│ 1  title  ●⚑ │"
            let marks_w = if marks.is_empty() {
                0
            } else {
                2 + marks.len() * 2 - 1
            };
            let inner =
                1 + number.chars().count() + 2 + Line::raw(title.as_str()).width() + marks_w + 1;
            TabBox {
                number,
                title,
                marks,
                width: (inner + 2) as u16,
            }
        })
        .collect();

    // The baseline first; tabs draw their joins over it.
    for x in area.x..area.right() {
        buf.set_string(x, y2, h, line);
    }
    // Room for the tabs (the hint and the name go if they do not fit). Tabs before the
    // active one are skipped when they would push it out of sight.
    let avail = area.width.saturating_sub(1);
    let span = |from: usize, to: usize| -> u16 {
        boxes[from..=to].iter().map(|b| b.width + 1).sum::<u16>()
    };
    let mut first = 0;
    while first < state.active && span(first, state.active) > avail {
        first += 1;
    }
    let mut rects = Vec::with_capacity(boxes.len());
    let mut x = area.x + 1;
    for (i, b) in boxes.iter().enumerate().skip(first) {
        if x + b.width > area.right() {
            break;
        }
        let active = i == state.active;
        let ls = if active { active_line } else { line };
        let right = x + b.width - 1;
        // Top.
        buf.set_string(x, y0, tl, ls);
        for cx in x + 1..right {
            buf.set_string(cx, y0, h, ls);
        }
        buf.set_string(right, y0, tr, ls);
        // Sides and content.
        buf.set_string(x, y1, v, ls);
        buf.set_string(right, y1, v, ls);
        let (num_style, title_style) = if active {
            (
                Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
                Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
            )
        } else {
            (Style::new().fg(theme.dim), Style::new().fg(theme.dim))
        };
        let mut cx = x + 2;
        buf.set_string(cx, y1, &b.number, num_style);
        cx += b.number.chars().count() as u16 + 2;
        buf.set_string(cx, y1, &b.title, title_style);
        cx += Line::raw(b.title.as_str()).width() as u16 + 2;
        for (mark, style) in &b.marks {
            buf.set_string(cx, y1, mark, *style);
            cx += 2;
        }
        // Bottom: open under the active tab, joined to the baseline under the others.
        if active {
            buf.set_string(x, y2, open_l, ls);
            for cx in x + 1..right {
                buf.set_string(cx, y2, " ", Style::new());
            }
            buf.set_string(right, y2, open_r, ls);
        } else {
            buf.set_string(x, y2, join, ls);
            buf.set_string(right, y2, join, ls);
        }
        rects.push((i, Rect::new(x, y0, b.width, 3)));
        x = right + 2;
    }
    // On the right: how to make a tab, and the name.
    let brand = " hefest ";
    let hint = state
        .keymap
        .bindings_for("tab.new")
        .first()
        .map(|k| format!("{k} new tab"))
        .unwrap_or_default();
    let brand_w = brand.len() as u16;
    let hint_w = hint.chars().count() as u16 + 3;
    let mut right = area.right();
    if right.saturating_sub(x) > brand_w + 1 {
        right -= brand_w;
        buf.set_string(
            right,
            y1,
            brand,
            Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
        );
        if !hint.is_empty() && right.saturating_sub(x) > hint_w + 1 {
            buf.set_string(right - hint_w, y1, &hint, theme.dimmed());
        }
    }
    rects
}

pub(super) fn render_tab_bar(
    buf: &mut Buffer,
    area: Rect,
    state: &AppState,
    panes: &Panes,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<(usize, Rect)> {
    let bar = Style::new().bg(theme.bar_bg).fg(theme.bar_fg);
    buf.set_style(area, bar);
    let mut rects = Vec::with_capacity(state.tabs.len());
    let mut x = area.x;
    for i in 0..state.tabs.len() {
        let label = format!("{}{}", glyphs.tab_icon, tab_label(state, panes, i));
        let width = Line::raw(label.as_str()).width() as u16;
        let remaining = area.right().saturating_sub(x);
        if remaining == 0 {
            break;
        }
        let style = if i == state.active {
            Style::new()
                .bg(theme.tab_active_bg)
                .fg(theme.tab_active_fg)
                .add_modifier(Modifier::BOLD)
        } else {
            bar
        };
        let w = width.min(remaining);
        buf.set_stringn(x, area.y, &label, usize::from(w), style);
        rects.push((i, Rect::new(x, area.y, w, 1)));
        x += w;
    }
    let brand = " hefest ";
    let brand_w = brand.len() as u16;
    if area.right().saturating_sub(x) > brand_w {
        buf.set_string(
            area.right() - brand_w,
            area.y,
            brand,
            bar.fg(theme.accent).add_modifier(Modifier::BOLD),
        );
    }
    rects
}
