//! History: commits with a branch graph, loaded a page at a time as you scroll.
//! `enter` shows a commit's changes, `a` toggles all branches, `y` copies the hash.

use hefest_core::model::git::{Commit, GraphBuilder};
use hefest_core::{DiffTarget, Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_tui_state::Action;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::pane::{GitRequest, Pane, PaneMsg, PaneOutcome, RenderCtx, Request};
use crate::panes::git::ago;

/// Commits per page; the app loads the next page when the cursor gets near the end.
pub const LOG_PAGE: usize = 200;

/// Room for the lines of branches: what the commits say needs the rest.
const GRAPH: usize = 20;

/// Its commit stays, even if that is on a branch further to the right.
fn narrow(graph: &str) -> String {
    if graph.chars().count() <= GRAPH {
        return graph.to_string();
    }
    let mut out: String = graph.chars().take(GRAPH).collect();
    if !out.contains('●') {
        out = out.chars().take(GRAPH - 1).collect();
        out.push('●');
    }
    out
}

#[derive(Debug, Default)]
pub struct LogPane {
    commits: Vec<Commit>,
    graph: Vec<String>,
    builder: GraphBuilder,
    all: bool,
    /// The repository whose history this is.
    repo: Option<u64>,
    loading: bool,
    end: bool,
    /// Asked for the first page.
    started: bool,
    selected: usize,
    scroll: usize,
    height: usize,
    list_area: Rect,
}

impl LogPane {
    pub fn new() -> Self {
        Self::default()
    }

    fn load_more(&mut self) -> Option<PaneOutcome> {
        if self.loading || self.end {
            return None;
        }
        self.loading = true;
        Some(PaneOutcome::Request(Request::Git(GitRequest::LoadLog {
            skip: self.commits.len(),
            all: self.all,
        })))
    }

    fn reset(&mut self) -> PaneOutcome {
        *self = Self {
            all: self.all,
            repo: self.repo,
            started: true,
            ..Self::default()
        };
        self.load_more().unwrap_or(PaneOutcome::Consumed)
    }

    fn after_move(&mut self) -> PaneOutcome {
        if self.selected + LOG_PAGE / 4 >= self.commits.len()
            && let Some(req) = self.load_more()
        {
            return req;
        }
        PaneOutcome::Consumed
    }

    fn show(&self) -> PaneOutcome {
        match self.commits.get(self.selected) {
            Some(c) => PaneOutcome::Action(Action::OpenDiff(DiffTarget::Commit(c.oid.clone()))),
            None => PaneOutcome::Consumed,
        }
    }
}

impl Pane for LogPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Log
    }

    fn title(&self) -> String {
        if self.all {
            "History (all branches)".into()
        } else {
            "History".into()
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        if area.height < 2 {
            return;
        }
        let list = Rect::new(area.x, area.y, area.width, area.height - 1);
        self.list_area = list;
        self.height = usize::from(list.height).max(1);
        let h = self.height;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + h {
            self.scroll = self.selected + 1 - h;
        }
        if self.commits.is_empty() {
            let msg = if self.loading || !self.started {
                format!(" Loading history{}", ctx.glyphs.ellipsis)
            } else {
                " No commits yet.".to_string()
            };
            Line::styled(msg, t.dimmed()).render(list, buf);
        }
        let graph_w = self
            .graph
            .iter()
            .skip(self.scroll)
            .take(h)
            .map(|g| g.chars().count())
            .max()
            .unwrap_or(1)
            .min(GRAPH);
        for (i, c) in self.commits.iter().enumerate().skip(self.scroll).take(h) {
            let r = Rect::new(list.x, list.y + (i - self.scroll) as u16, list.width, 1);
            let base = if i == self.selected && ctx.focused {
                Style::new().bg(t.selection_bg).fg(t.fg)
            } else {
                t.text()
            };
            buf.set_style(r, base);
            let graph = narrow(&self.graph[i]);
            let graph = if ctx.glyphs.unicode {
                graph
            } else {
                graph
                    .chars()
                    .map(|ch| match ch {
                        '●' => '*',
                        '│' => '|',
                        '─' => '-',
                        ' ' => ' ',
                        _ => '+',
                    })
                    .collect()
            };
            let mut spans = vec![
                Span::styled(format!(" {graph:<graph_w$} "), base.fg(t.accent)),
                Span::styled(hefest_core::model::git::short(&c.oid), base.fg(t.dim)),
                Span::raw(" "),
            ];
            for r in &c.refs {
                let (label, color) = if let Some(b) = r.strip_prefix("HEAD -> ") {
                    (b.to_string(), t.added)
                } else if let Some(tag) = r.strip_prefix("tag: ") {
                    (tag.to_string(), t.warn)
                } else {
                    (r.clone(), t.info)
                };
                spans.push(Span::styled(
                    format!("({label})"),
                    base.fg(color).add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(c.summary.clone(), base));
            spans.push(Span::styled(
                format!("  {} {}", c.author, ago(c.time)),
                base.fg(t.dim),
            ));
            Line::from(spans).render(r, buf);
        }
        let hint = if self.loading && !self.commits.is_empty() {
            format!(" Loading more{}", ctx.glyphs.ellipsis)
        } else {
            " enter show changes · a all branches · y copy hash · r reload · esc close".to_string()
        };
        Line::styled(hint, t.dimmed())
            .render(Rect::new(area.x, area.bottom() - 1, area.width, 1), buf);
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if key.mods.ctrl || key.mods.cmd || key.mods.alt {
            return PaneOutcome::Ignored;
        }
        let last = self.commits.len().saturating_sub(1);
        let page = self.height.saturating_sub(1).max(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::PageDown => self.selected = (self.selected + page).min(last),
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.selected = last,
            KeyCode::Enter => return self.show(),
            KeyCode::Esc => return PaneOutcome::Request(Request::Close),
            KeyCode::Char('a') => {
                self.all = !self.all;
                return self.reset();
            }
            KeyCode::Char('r') => return self.reset(),
            KeyCode::Char('y') => {
                return match self.commits.get(self.selected) {
                    Some(c) => PaneOutcome::Request(Request::Copy(c.oid.clone())),
                    None => PaneOutcome::Consumed,
                };
            }
            _ => return PaneOutcome::Ignored,
        }
        self.after_move()
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        match mouse.kind {
            MouseKind::ScrollDown => {
                self.scroll += 3;
                self.selected = self
                    .selected
                    .max(self.scroll)
                    .min(self.commits.len().saturating_sub(1));
                return self.after_move();
            }
            MouseKind::ScrollUp => {
                self.scroll = self.scroll.saturating_sub(3);
                self.selected = self
                    .selected
                    .min(self.scroll + self.height.saturating_sub(1));
            }
            MouseKind::Down(MouseButton::Left)
                if self.list_area.contains((mouse.x, mouse.y).into()) =>
            {
                let i = self.scroll + usize::from(mouse.y - self.list_area.y);
                if i < self.commits.len() {
                    self.selected = i;
                    if clicks >= 2 {
                        return self.show();
                    }
                }
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            // The first status message means the repository is known: load history.
            PaneMsg::GitStatus(Some(info)) if self.repo != Some(info.repo) => {
                // Or another one is shown.
                if self.repo.replace(info.repo).is_some() {
                    return self.reset();
                }
                self.started = true;
                return self.load_more().unwrap_or(PaneOutcome::Consumed);
            }
            PaneMsg::LogPage { skip, commits, end } if skip == self.commits.len() => {
                self.loading = false;
                self.end = end;
                for c in &commits {
                    self.graph.push(self.builder.row(c));
                }
                self.commits.extend(commits);
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_branches_leave_room_for_the_words() {
        assert_eq!(narrow("│ ●"), "│ ●");
        let far = format!("{}●", "│ ".repeat(40));
        let cut = narrow(&far);
        assert_eq!(cut.chars().count(), GRAPH);
        assert!(cut.ends_with('●'), "{cut}");
        assert!(!narrow(&format!("●{}", " │".repeat(40))).ends_with('●'));
    }

    fn commit(oid: &str, parents: &[&str]) -> Commit {
        Commit {
            oid: oid.into(),
            parents: parents.iter().map(|s| s.to_string()).collect(),
            author: "A".into(),
            email: String::new(),
            time: 0,
            refs: Vec::new(),
            summary: format!("commit {oid}"),
        }
    }

    #[test]
    fn pages_load_as_the_cursor_nears_the_end() {
        let mut p = LogPane::new();
        p.started = true;
        p.loading = true;
        let page: Vec<Commit> = (0..LOG_PAGE)
            .map(|i| commit(&format!("{i:040}"), &[]))
            .collect();
        p.on_message(PaneMsg::LogPage {
            skip: 0,
            commits: page,
            end: false,
        });
        assert_eq!(p.commits.len(), LOG_PAGE);
        // A stale page (wrong offset) is ignored.
        assert_eq!(
            p.on_message(PaneMsg::LogPage {
                skip: 5,
                commits: vec![],
                end: true
            }),
            PaneOutcome::Ignored
        );
        let out = p.handle_key(Key::plain(KeyCode::End));
        assert_eq!(
            out,
            PaneOutcome::Request(Request::Git(GitRequest::LoadLog {
                skip: LOG_PAGE,
                all: false
            }))
        );
        assert_eq!(
            p.handle_key(Key::plain(KeyCode::Enter)),
            PaneOutcome::Action(Action::OpenDiff(DiffTarget::Commit(format!(
                "{:040}",
                LOG_PAGE - 1
            ))))
        );
    }
}
