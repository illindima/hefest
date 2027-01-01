//! Renders the whole screen: tab bar, tiled panes, status bar and the palette overlay.

use hefest_core::PaneId;
use hefest_tui_state::AppState;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};

use crate::finder::Finder;
use crate::pane::Panes;
use crate::theme::{Glyphs, Theme};

mod leader;
mod overlays;
mod panes;
mod status;
mod tabs;

use hefest_tui_state::OfferAnswer;
use leader::{render_leader, render_move_box};
use overlays::{render_choose, render_offer, render_palette, render_prompt};
use panes::render_panes;
use status::render_status_bar;
use tabs::{render_large_tabs, render_tab_bar};

/// Where things ended up on screen, for mouse hit-testing by the app.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FrameLayout {
    pub panes: Vec<(PaneId, Rect)>,
    /// Tab index and the cells of its label in the tab bar.
    pub tabs: Vec<(usize, Rect)>,
    /// Split boundaries that can be dragged (none while zoomed).
    pub dividers: Vec<hefest_core::Divider>,
    /// The palette popup, its list area and the command index of the first visible row.
    pub palette: Option<(Rect, Rect, usize)>,
    /// The list to choose from: like the palette.
    pub choose: Option<(Rect, Rect, usize)>,
    /// The box that offers to install something, and its buttons.
    pub offer: Option<(Rect, Vec<(OfferAnswer, Rect)>)>,
    /// The close button in each pane's title bar.
    pub close_buttons: Vec<(PaneId, Rect)>,
}

impl FrameLayout {
    pub fn pane_at(&self, x: u16, y: u16) -> Option<PaneId> {
        self.panes
            .iter()
            .find(|(_, r)| r.contains((x, y).into()))
            .map(|(id, _)| *id)
    }

    pub fn divider_at(&self, x: u16, y: u16) -> Option<&hefest_core::Divider> {
        // Innermost first: nested boundaries are more specific than their parents.
        self.dividers.iter().rev().find(|d| {
            let h = d.hit;
            x >= h.x && x < h.x + h.width && y >= h.y && y < h.y + h.height
        })
    }

    pub fn close_button_at(&self, x: u16, y: u16) -> Option<PaneId> {
        self.close_buttons
            .iter()
            .find(|(_, r)| r.contains((x, y).into()))
            .map(|(id, _)| *id)
    }

    pub fn tab_at(&self, x: u16, y: u16) -> Option<usize> {
        self.tabs
            .iter()
            .find(|(_, r)| r.contains((x, y).into()))
            .map(|(i, _)| *i)
    }
}

/// Windows shorter than this get the one-line tab bar even when tall tabs are on.
pub const LARGE_TABS_MIN_HEIGHT: u16 = 20;

/// Rows of the tab bar: 3 for tall tabs, 1 for the compact bar or a short window.
pub fn tab_rows(area: Rect, tabs: hefest_core::config::TabBar) -> u16 {
    if tabs == hefest_core::config::TabBar::Large && area.height >= LARGE_TABS_MIN_HEIGHT {
        3
    } else {
        1
    }
}

/// Splits the terminal into tab bar (`tab_rows` high), body and (optional) status bar.
pub fn chrome_areas(area: Rect, status_bar: bool, tab_rows: u16) -> (Rect, Rect, Option<Rect>) {
    if status_bar {
        let [tabs, body, status] = Layout::vertical([
            Constraint::Length(tab_rows),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);
        (tabs, body, Some(status))
    } else {
        let [tabs, body] =
            Layout::vertical([Constraint::Length(tab_rows), Constraint::Min(0)]).areas(area);
        (tabs, body, None)
    }
}

pub fn render(
    frame: &mut Frame<'_>,
    state: &AppState,
    panes: &mut Panes,
    theme: &Theme,
    glyphs: &Glyphs,
) -> FrameLayout {
    render_with(frame, state, panes, theme, glyphs, Overlay::None)
}

/// Like [`render`], plus the file finder overlay when it is open.
/// A popup drawn over the panes, owned by the app.
#[derive(Debug)]
pub enum Overlay<'a> {
    None,
    Finder(&'a mut Finder),
    Find(&'a mut crate::find::FindPopup),
}

pub fn render_with(
    frame: &mut Frame<'_>,
    state: &AppState,
    panes: &mut Panes,
    theme: &Theme,
    glyphs: &Glyphs,
    mut overlay: Overlay<'_>,
) -> FrameLayout {
    let area = frame.area();
    let rows = tab_rows(area, state.config.ui.tabs);
    let (tab_area, body, status_area) = chrome_areas(area, state.config.ui.status_bar, rows);
    let mut layout = FrameLayout {
        tabs: if rows >= 3 {
            render_large_tabs(frame.buffer_mut(), tab_area, state, panes, theme, glyphs)
        } else {
            render_tab_bar(frame.buffer_mut(), tab_area, state, panes, theme, glyphs)
        },
        ..Default::default()
    };
    (layout.panes, layout.close_buttons) =
        render_panes(frame.buffer_mut(), body, state, panes, theme, glyphs);
    if !state.tab().zoomed {
        layout.dividers = state.tab().root.dividers(to_core(body));
    }
    if let Some(status_area) = status_area {
        render_status_bar(frame.buffer_mut(), status_area, state, panes, theme, glyphs);
    }
    // Under whatever is asked for, and never where a chord's keys are listed.
    if state.mode == hefest_tui_state::Mode::Normal && state.pending.is_empty() {
        layout.offer = render_offer(frame.buffer_mut(), body, state, theme, glyphs);
    }
    if let Some(palette) = state.palette() {
        layout.palette = render_palette(frame, body, palette, state, theme, glyphs);
    } else if let hefest_tui_state::Mode::Prompt(prompt) = &state.mode {
        if let Some(pos) = render_prompt(frame.buffer_mut(), body, prompt, state, theme, glyphs) {
            frame.set_cursor_position(pos);
        }
    } else if let hefest_tui_state::Mode::Choose(choose) = &state.mode {
        layout.choose = render_choose(frame.buffer_mut(), body, choose, theme, glyphs);
    } else if let (Overlay::Finder(finder), hefest_tui_state::Mode::Finder) =
        (&mut overlay, &state.mode)
    {
        if let Some(pos) = finder.render(body, frame.buffer_mut(), theme, glyphs) {
            frame.set_cursor_position(pos);
        }
    } else if let (Overlay::Find(find), hefest_tui_state::Mode::FindInFiles) =
        (&mut overlay, &state.mode)
    {
        if let Some(pos) = find.render(body, frame.buffer_mut(), theme, glyphs) {
            frame.set_cursor_position(pos);
        }
    } else {
        let under = |pos| layout.offer.as_ref().is_some_and(|(r, _)| r.contains(pos));
        let cursor = panes.get(state.focused()).and_then(|p| p.cursor());
        if let Some(pos) = cursor.filter(|pos| !under(*pos)) {
            frame.set_cursor_position(pos);
        }
        if state.mode == hefest_tui_state::Mode::MovePane {
            render_move_box(frame.buffer_mut(), body, theme, glyphs);
        } else if !state.pending.is_empty() {
            render_leader(frame.buffer_mut(), body, state, theme, glyphs);
        }
    }
    theme.fill(frame.buffer_mut());
    layout
}

/// Panes (or their close buttons) and their screen cells.
pub(crate) type PaneRects = Vec<(PaneId, Rect)>;

/// `text` cut to `max` characters, ending in `ellipsis` when cut.
pub(crate) fn fit(text: &str, max: usize, ellipsis: &str) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(ellipsis.chars().count());
    let mut out: String = text.chars().take(keep).collect();
    out.push_str(ellipsis);
    out
}

pub(crate) fn to_ui(r: hefest_core::Rect) -> Rect {
    Rect::new(r.x, r.y, r.width, r.height)
}

pub(crate) fn to_core(r: Rect) -> hefest_core::Rect {
    hefest_core::Rect::new(r.x, r.y, r.width, r.height)
}
