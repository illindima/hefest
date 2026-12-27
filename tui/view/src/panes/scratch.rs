use std::collections::VecDeque;

use hefest_core::{Key, PaneId, PaneKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::binding;
use crate::pane::{Pane, PaneOutcome, RenderCtx};

const HISTORY: usize = 8;

/// A placeholder pane, used for new splits until real pane types (editor, terminal,
/// agent, …) exist. It echoes the keys it receives, which makes input routing visible.
#[derive(Debug)]
pub struct ScratchPane {
    id: PaneId,
    keys: VecDeque<String>,
    pasted: usize,
}

impl ScratchPane {
    pub fn new(id: PaneId) -> Self {
        Self {
            id,
            keys: VecDeque::with_capacity(HISTORY),
            pasted: 0,
        }
    }

    fn remember(&mut self, entry: String) {
        if self.keys.len() == HISTORY {
            self.keys.pop_front();
        }
        self.keys.push_back(entry);
    }
}

impl Pane for ScratchPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Scratch
    }

    fn title(&self) -> String {
        format!("Scratch {}", self.id.0)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        let mut lines = vec![
            Line::styled("Empty pane", t.heading()),
            Line::styled(
                "Editor, terminal and agent panes will live here.",
                t.dimmed(),
            ),
            Line::from(vec![
                Span::styled("Open the command palette with ", t.dimmed()),
                Span::styled(binding(ctx.state, "palette.open"), t.key_hint()),
                Span::styled(".", t.dimmed()),
            ]),
            Line::raw(""),
        ];
        if self.keys.is_empty() {
            lines.push(Line::styled(
                "Type something: unbound keys are routed to the focused pane.",
                t.dimmed(),
            ));
        } else {
            let keys: Vec<&str> = self.keys.iter().map(String::as_str).collect();
            lines.push(Line::from(vec![
                Span::styled("Received: ", t.dimmed()),
                Span::styled(keys.join(" "), t.text()),
            ]));
        }
        if self.pasted > 0 {
            lines.push(Line::styled(
                format!("Pasted {} characters", self.pasted),
                t.dimmed(),
            ));
        }
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        self.remember(key.to_string());
        PaneOutcome::Consumed
    }

    fn handle_paste(&mut self, text: &str) -> PaneOutcome {
        self.pasted += text.chars().count();
        self.remember("<paste>".to_string());
        PaneOutcome::Consumed
    }
}
