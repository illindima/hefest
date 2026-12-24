//! The agents overview: every agent pane, what it is doing, and keys to reach it or start
//! another. Everything shown comes from `AppState::agents`, kept current by the app.

use std::borrow::Cow;

use hefest_core::model::agent::ago;
use hefest_core::{
    Action, AgentStatus, Key, KeyCode, Mouse, MouseButton, MouseKind, PaneId, PaneKind,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::binding;
use crate::pane::{Pane, PaneOutcome, RenderCtx};
use crate::theme::Theme;

#[derive(Debug, Default)]
pub struct AgentsPane {
    /// Agent panes in display order, as last rendered.
    rows: Vec<PaneId>,
    selected: usize,
    /// Screen row of the first agent.
    first_y: u16,
    /// Renaming the selected agent: the name typed so far.
    renaming: Option<String>,
}

impl AgentsPane {
    pub fn new() -> Self {
        Self::default()
    }

    fn selected_pane(&self) -> Option<PaneId> {
        self.rows.get(self.selected).copied()
    }
}

/// The color of a status.
pub(crate) fn status_style(t: &Theme, s: AgentStatus) -> Style {
    let c = match s {
        AgentStatus::Working | AgentStatus::Starting => t.info,
        AgentStatus::NeedsYou => t.warn,
        AgentStatus::Done => t.added,
        AgentStatus::Idle => t.fg,
        AgentStatus::Exited => t.dim,
    };
    Style::new().fg(c)
}

/// Unix time now (for "how long ago").
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Pane for AgentsPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Agents
    }

    fn title(&self) -> String {
        "Agents".into()
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        let state = ctx.state;
        // Agents of the active tab in layout order (their numbers are the focus keys),
        // then the other tabs'.
        let leaves = state.tab().root.leaves();
        let mut rows: Vec<(Option<usize>, PaneId)> = leaves
            .iter()
            .enumerate()
            .filter(|(_, id)| state.agents.contains_key(id))
            .map(|(i, id)| (Some(i + 1), *id))
            .collect();
        rows.extend(
            state
                .agents
                .keys()
                .filter(|id| !leaves.contains(id))
                .map(|id| (None, *id)),
        );
        self.rows = rows.iter().map(|(_, id)| *id).collect();
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));

        let mut lines = vec![
            Line::from(vec![
                Span::styled("n", t.key_hint()),
                Span::styled(" Claude Code  ", t.dimmed()),
                Span::styled("c", t.key_hint()),
                Span::styled(" Copilot  ", t.dimmed()),
                Span::styled("enter", t.key_hint()),
                Span::styled(" go to  ", t.dimmed()),
                Span::styled("r", t.key_hint()),
                Span::styled(" rename", t.dimmed()),
            ]),
            Line::raw(""),
        ];
        if rows.is_empty() {
            lines.push(Line::styled("No agents yet.", t.text()));
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                "Press n to start Claude Code (c: Copilot CLI). Each runs in its own pane",
                t.dimmed(),
            ));
            lines.push(Line::styled(
                "with the full interface; this list shows what each one is doing and",
                t.dimmed(),
            ));
            lines.push(Line::styled("tells you when one needs you.", t.dimmed()));
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::styled(binding(state, "agent.new"), t.key_hint()),
                Span::styled(" starts Claude Code from anywhere.", t.dimmed()),
            ]));
            self.first_y = area.y + lines.len() as u16;
            Paragraph::new(lines).render(area, buf);
            return;
        }
        let nw = rows
            .iter()
            .filter_map(|(_, id)| state.agents.get(id))
            .map(|a| a.name.chars().count())
            .max()
            .unwrap_or(0)
            .max(8);
        let now = now();
        self.first_y = area.y + lines.len() as u16;
        for (i, (n, id)) in rows.iter().enumerate() {
            let Some(a) = state.agents.get(id) else {
                continue;
            };
            let selected = i == self.selected && ctx.focused;
            let number = n.map_or_else(|| "  ".to_string(), |n| format!("{n:>2}"));
            let alert = a.status.wants_you() && !a.seen;
            let mut name_style = t.text();
            if alert {
                name_style = name_style.add_modifier(Modifier::BOLD);
            }
            let name: Cow<'_, str> = match (&self.renaming, selected) {
                (Some(r), true) => format!("{r}{}", ctx.glyphs.cursor).into(),
                _ => a.name.as_str().into(),
            };
            let mut spans = vec![
                Span::styled(format!("{number} "), t.key_hint()),
                Span::styled(
                    format!("{} ", a.status.mark(ctx.glyphs.unicode)),
                    status_style(t, a.status),
                ),
                Span::styled(format!("{name:<nw$}  "), name_style),
                Span::styled(
                    format!("{:<9}  ", a.status.label()),
                    status_style(t, a.status),
                ),
            ];
            if a.since > 0 {
                spans.push(Span::styled(
                    format!("{:>4}  ", ago(a.since, now)),
                    t.dimmed(),
                ));
            }
            if !a.detail.is_empty() {
                spans.push(Span::styled(a.detail.clone(), t.dimmed()));
            }
            let mut line = Line::from(spans);
            if selected {
                line = line.style(Style::new().bg(t.selection_bg));
            }
            lines.push(line);
        }
        Paragraph::new(lines).render(area, buf);
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if let Some(name) = &mut self.renaming {
            match key.code {
                KeyCode::Enter => {
                    let name = std::mem::take(name);
                    self.renaming = None;
                    return match self.selected_pane() {
                        Some(pane) => PaneOutcome::Action(Action::RenameAgent { pane, name }),
                        None => PaneOutcome::Consumed,
                    };
                }
                KeyCode::Esc => self.renaming = None,
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char(c) if !key.mods.ctrl && !key.mods.alt && !key.mods.cmd => {
                    name.push(c);
                }
                _ => return PaneOutcome::Ignored,
            }
            return PaneOutcome::Consumed;
        }
        let plain = !key.mods.ctrl && !key.mods.alt && !key.mods.cmd;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') if plain => {
                self.selected = self.selected.saturating_sub(1);
                PaneOutcome::Consumed
            }
            KeyCode::Down | KeyCode::Char('j') if plain => {
                self.selected = (self.selected + 1).min(self.rows.len().saturating_sub(1));
                PaneOutcome::Consumed
            }
            KeyCode::Enter => match self.selected_pane() {
                Some(id) => PaneOutcome::Action(Action::FocusPane(id)),
                None => PaneOutcome::Consumed,
            },
            KeyCode::Char('n') if plain => PaneOutcome::Action(Action::NewAgent { program: None }),
            KeyCode::Char('c') if plain => PaneOutcome::Action(Action::NewAgent {
                program: Some(Cow::Borrowed("copilot")),
            }),
            KeyCode::Char('r') if plain && self.selected_pane().is_some() => {
                self.renaming = Some(String::new());
                PaneOutcome::Consumed
            }
            _ => PaneOutcome::Ignored,
        }
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        if let MouseKind::Down(MouseButton::Left) = mouse.kind
            && mouse.y >= self.first_y
        {
            let i = usize::from(mouse.y - self.first_y);
            if let Some(id) = self.rows.get(i).copied() {
                self.selected = i;
                // One click selects, a double click goes there.
                return if clicks >= 2 {
                    PaneOutcome::Action(Action::FocusPane(id))
                } else {
                    PaneOutcome::Consumed
                };
            }
        }
        PaneOutcome::Ignored
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn keys_start_agents_and_rename() {
        let mut p = AgentsPane::new();
        assert!(matches!(
            p.handle_key(Key::char('n')),
            PaneOutcome::Action(Action::NewAgent { program: None })
        ));
        match p.handle_key(Key::char('c')) {
            PaneOutcome::Action(Action::NewAgent { program: Some(c) }) => {
                assert_eq!(c, "copilot");
            }
            other => panic!("{other:?}"),
        }
        // Nothing to rename yet.
        assert!(matches!(p.handle_key(Key::char('r')), PaneOutcome::Ignored));
        p.rows = vec![PaneId(7)];
        p.handle_key(Key::char('r'));
        for c in "api".chars() {
            p.handle_key(Key::char(c));
        }
        match p.handle_key(Key::plain(KeyCode::Enter)) {
            PaneOutcome::Action(Action::RenameAgent { pane, name }) => {
                assert_eq!((pane, name.as_str()), (PaneId(7), "api"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            p.handle_key(Key::plain(KeyCode::Enter)),
            PaneOutcome::Action(Action::FocusPane(PaneId(7)))
        ));
    }
}
