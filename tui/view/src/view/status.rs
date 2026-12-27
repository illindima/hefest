//! The status bar: mode badge, pending keys, agents, git, hints.

use hefest_core::model::key::format_seq;
use hefest_tui_state::{AppState, StatusLevel};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::pane::Panes;
use crate::panes::binding;
use crate::theme::{Glyphs, Theme};

pub(super) fn render_status_bar(
    buf: &mut Buffer,
    area: Rect,
    state: &AppState,
    panes: &Panes,
    theme: &Theme,
    glyphs: &Glyphs,
) {
    let pane_status = panes.get(state.focused()).and_then(|p| p.status());
    let bar = Style::new().bg(theme.bar_bg).fg(theme.bar_fg);
    buf.set_style(area, bar);

    let (badge, badge_bg) = if state.palette().is_some() {
        (" PALETTE ".to_string(), theme.badge_palette)
    } else if state.mode == hefest_tui_state::Mode::Finder {
        (" FILES ".to_string(), theme.badge_palette)
    } else if matches!(state.mode, hefest_tui_state::Mode::Prompt(_)) {
        (" INPUT ".to_string(), theme.badge_palette)
    } else if state.mode == hefest_tui_state::Mode::MovePane {
        (" MOVE ".to_string(), theme.badge_pending)
    } else if !state.pending.is_empty() {
        (
            format!(" {} {} ", format_seq(&state.pending), glyphs.ellipsis),
            theme.badge_pending,
        )
    } else if let Some(mode) = pane_status.as_ref().and_then(|s| s.mode.clone()) {
        let bg = if mode.starts_with("INSERT") {
            theme.badge_pending
        } else if mode.starts_with('V') {
            theme.badge_palette
        } else {
            theme.badge_normal
        };
        (format!(" {mode} "), bg)
    } else {
        (" NORMAL ".to_string(), theme.badge_normal)
    };
    let mut left = vec![
        Span::styled(
            badge,
            Style::new()
                .bg(badge_bg)
                .fg(theme.badge_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
    ];
    // Agents at a glance: working, waiting for you, finished out of sight.
    let (working, mut waiting, done) = hefest_core::model::agent::summary(state.agents.values());
    waiting += state.background.iter().filter(|b| b.needs_you()).count();
    let mut agent_spans = Vec::new();
    if working > 0 {
        agent_spans.push(Span::styled(
            format!(
                "{} {working} ",
                hefest_core::AgentStatus::Working.mark(glyphs.unicode)
            ),
            bar.fg(theme.info),
        ));
    }
    if waiting > 0 {
        agent_spans.push(Span::styled(
            format!(
                "{} {waiting} ",
                hefest_core::AgentStatus::NeedsYou.mark(glyphs.unicode)
            ),
            bar.fg(theme.warn).add_modifier(Modifier::BOLD),
        ));
    }
    if done > 0 {
        agent_spans.push(Span::styled(
            format!(
                "{} {done} ",
                hefest_core::AgentStatus::Done.mark(glyphs.unicode)
            ),
            bar.fg(theme.added),
        ));
    }
    if state.awake {
        agent_spans.push(Span::styled("awake ", bar.fg(theme.dim)));
    }
    if !agent_spans.is_empty() {
        left.extend(agent_spans);
    }
    if let Some(git) = &state.git {
        left.extend(git_spans(git, theme, glyphs, bar));
        left.push(Span::raw(" "));
    }
    if let Some(status) = &state.status {
        let color = match status.level {
            StatusLevel::Info => theme.info,
            StatusLevel::Warn => theme.warn,
            StatusLevel::Error => theme.error,
        };
        left.push(Span::styled(status.text.clone(), bar.fg(color)));
    }

    let tab = state.tab();
    let right = match &pane_status {
        Some(s) if !s.info.is_empty() => format!(" {} ", s.info),
        _ => format!(
            " {} commands {} {} quit {} tab {}/{} {} {} pane{} ",
            binding(state, "palette.open"),
            glyphs.dot,
            binding(state, "app.quit"),
            glyphs.dot,
            state.active + 1,
            state.tabs.len(),
            glyphs.dot,
            tab.root.leaves().len(),
            if tab.root.leaves().len() == 1 {
                ""
            } else {
                "s"
            },
        ),
    };
    let right_line = Line::styled(right, bar.fg(theme.dim));
    let left_line = Line::from(left);
    // The right side is dropped first when space runs out: status messages matter more.
    let right_w = right_line.width() as u16;
    let left_w = left_line.width() as u16;
    left_line.render(area, buf);
    if left_w + right_w < area.width {
        right_line.right_aligned().render(area, buf);
    }
}

/// Branch, ahead/behind, change count and any running network operation.
pub(super) fn git_spans(
    git: &hefest_core::GitSummary,
    theme: &Theme,
    glyphs: &Glyphs,
    bar: Style,
) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(
        format!("{}{}", glyphs.branch, git.branch),
        bar.fg(theme.fg),
    )];
    if git.ahead > 0 {
        spans.push(Span::styled(
            format!(" {}{}", glyphs.ahead, git.ahead),
            bar.fg(theme.added),
        ));
    }
    if git.behind > 0 {
        spans.push(Span::styled(
            format!(" {}{}", glyphs.behind, git.behind),
            bar.fg(theme.warn),
        ));
    }
    if git.conflicts > 0 {
        spans.push(Span::styled(
            format!(" {}!", git.conflicts),
            bar.fg(theme.error).add_modifier(Modifier::BOLD),
        ));
    }
    if git.changes > 0 {
        spans.push(Span::styled(
            format!(" {}{}", glyphs.dot, git.changes),
            bar.fg(theme.modified),
        ));
    }
    if let Some(op) = &git.operation {
        spans.push(Span::styled(format!(" {op}"), bar.fg(theme.warn)));
    }
    if let Some(busy) = &git.busy {
        spans.push(Span::styled(format!(" {busy}"), bar.fg(theme.info)));
    }
    spans
}
