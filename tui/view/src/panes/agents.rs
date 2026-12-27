//! The agents overview: every agent pane, what it is doing, and keys to reach it or start
//! another. Below, the agents that run without a pane, and past conversations to continue.
//! Everything shown comes from the state, kept current by the app.

use std::borrow::Cow;

use hefest_core::model::agent::{Answer, Request, ago, place};
use hefest_core::{AgentStatus, Key, KeyCode, Mouse, MouseButton, MouseKind, PaneId, PaneKind};
use hefest_tui_state::{Action, PaneCommand, PromptKind, StatusLevel};
use ratatui::buffer::{Buffer, CellWidth};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use unicode_segmentation::UnicodeSegmentation;

use super::binding;
use crate::pane::{Pane, PaneOutcome, RenderCtx};
use crate::theme::Theme;
use crate::view::fit;

/// Past conversations listed at most; searching finds the others.
const MOST_PAST: usize = 200;

/// What a line is about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Here(PaneId),
    /// Runs without a pane here.
    Also(String),
    /// A past conversation.
    Past(String),
}

#[derive(Debug, Default)]
pub struct AgentsPane {
    /// Everything that can be selected, in display order, as last rendered.
    rows: Vec<Row>,
    selected: usize,
    /// The row under each visible line.
    hits: Vec<Option<usize>>,
    first_y: u16,
    scroll: usize,
    /// Renaming the selected agent: the name so far.
    renaming: Option<String>,
    /// What the past conversations are searched for, and whether it is being typed.
    words: String,
    searching: bool,
    /// The next frame selects the first past conversation.
    to_past: bool,
    /// What the keys need of the rows, as last rendered.
    names: Vec<String>,
    opens: Vec<Action>,
    requests: Vec<Option<Request>>,
    /// Lines of the selected row that are above the list: it can be taller than that.
    within: usize,
    /// Whether the selected row goes on below the list, as last rendered.
    below: bool,
    page: usize,
    /// How much of the selected request was on the screen, from its start.
    read: Read,
}

/// See [`AgentsPane::read`].
#[derive(Debug, Default)]
struct Read {
    id: String,
    /// Another width breaks the lines elsewhere.
    width: usize,
    lines: usize,
    whole: bool,
}

impl AgentsPane {
    pub fn new() -> Self {
        Self::default()
    }

    fn row(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }

    fn go(&self, i: usize) -> PaneOutcome {
        let action = self.opens.get(i).cloned();
        action.map_or(PaneOutcome::Consumed, PaneOutcome::Action)
    }

    fn step(&mut self, by: isize) {
        // First to the end of what it asks, or back to its start.
        if by > 0 && self.below {
            self.within += self.page;
            return;
        }
        if by < 0 && self.within > 0 {
            self.within = self.within.saturating_sub(self.page);
            return;
        }
        let last = self.rows.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(by).min(last);
    }

    fn name_typed(&mut self, key: Key) -> PaneOutcome {
        let Some(name) = &mut self.renaming else {
            return PaneOutcome::Ignored;
        };
        match key.code {
            KeyCode::Enter => {
                let name = std::mem::take(name);
                self.renaming = None;
                return match self.row().cloned() {
                    Some(Row::Here(pane)) => {
                        PaneOutcome::Action(Action::RenameAgent { pane, name })
                    }
                    Some(Row::Past(session)) => {
                        PaneOutcome::Action(Action::RenamePast { session, name })
                    }
                    _ => PaneOutcome::Consumed,
                };
            }
            KeyCode::Esc => self.renaming = None,
            KeyCode::Backspace => {
                name.pop();
            }
            KeyCode::Char('u') if key.mods.ctrl => name.clear(),
            KeyCode::Char(c) if !key.mods.ctrl && !key.mods.alt && !key.mods.cmd => name.push(c),
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    /// The rest is for the list, so that arrows and enter work while typing.
    fn word_typed(&mut self, key: Key) -> Option<PaneOutcome> {
        match key.code {
            KeyCode::Esc => {
                self.searching = false;
                self.words.clear();
            }
            KeyCode::Backspace => {
                self.words.pop();
                self.to_past = true;
            }
            KeyCode::Char('u') if key.mods.ctrl => self.words.clear(),
            KeyCode::Char(c) if !key.mods.ctrl && !key.mods.alt && !key.mods.cmd => {
                self.words.push(c);
                self.to_past = true;
            }
            _ => return None,
        }
        Some(PaneOutcome::Consumed)
    }
}

/// Text in lines of at most `width` characters, three at most.
fn wrapped(text: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![String::new()];
    for word in text.split_whitespace() {
        let line = out.last_mut().map_or(0, |l| l.chars().count());
        if line > 0 && line + 1 + word.chars().count() > width {
            out.push(String::new());
        }
        if let Some(l) = out.last_mut() {
            if !l.is_empty() {
                l.push(' ');
            }
            l.push_str(word);
        }
    }
    out.truncate(3);
    out
}

/// How many cells a text takes. Counted by the signs that are drawn, as ratatui does: several
/// characters can make one, and a wider one than they are alone.
pub(crate) fn cells(text: &str) -> usize {
    text.graphemes(true)
        .map(|g| usize::from(g.cell_width()))
        .sum()
}

/// All of a text in lines of `width` cells (two at least), with nothing left out or moved
/// together: it is what somebody decides about. What cannot be drawn is spelled out.
pub(crate) fn unchanged(text: &str, width: usize) -> Vec<String> {
    let width = width.max(2);
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.replace('\t', " ");
        let (mut row, mut used) = (String::new(), 0);
        let mut add = |sign: &str, wide: usize| {
            if used + wide > width {
                out.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push_str(sign);
            used += wide;
        };
        for sign in line.graphemes(true) {
            if sign.contains(char::is_control) || !(1..=width).contains(&cells(sign)) {
                let code = sign.escape_unicode().to_string();
                code.split_inclusive(|_| true).for_each(|c| add(c, 1));
            } else {
                add(sign, cells(sign));
            }
        }
        out.push(row);
    }
    out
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
        let width = usize::from(area.width);
        let mut hints = Vec::new();
        for (key, what) in [
            ("enter", "open"),
            ("n", "Claude Code"),
            ("c", "Copilot"),
            ("a", "another"),
            ("r", "rename"),
            ("b", "to background"),
            ("x", "stop"),
            ("/", "search"),
        ] {
            hints.push(Span::styled(key, t.key_hint()));
            hints.push(Span::styled(format!(" {what}  "), t.dimmed()));
        }
        let head = vec![Line::from(hints), Line::raw("")];

        self.rows.clear();
        self.names.clear();
        self.opens.clear();
        self.requests.clear();
        let mut lines: Vec<(Line<'static>, Option<usize>)> = Vec::new();
        self.here(&mut lines, width, ctx);
        self.also(&mut lines, width, ctx);
        if self.rows.is_empty() {
            for text in [
                "No agents yet.",
                "",
                "Press n to start Claude Code (c: Copilot, a: another). Each runs in its own pane",
                "with the full interface; this list shows what each one is doing and",
                "tells you when one needs you.",
                "",
            ] {
                let style = if text.starts_with("No") {
                    t.text()
                } else {
                    t.dimmed()
                };
                lines.push((Line::styled(text, style), None));
            }
            let start = Line::from(vec![
                Span::styled(binding(state, "agent.new"), t.key_hint()),
                Span::styled(" starts Claude Code from anywhere.", t.dimmed()),
            ]);
            lines.push((start, None));
        }
        let first_past = self.rows.len();
        self.past(&mut lines, width, ctx);
        if std::mem::take(&mut self.to_past) && self.rows.len() > first_past {
            self.selected = first_past;
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));

        let top = area.y + head.len() as u16;
        let list = Rect::new(
            area.x,
            top.min(area.bottom()),
            area.width,
            area.bottom().saturating_sub(top),
        );
        Paragraph::new(head).render(area, buf);
        let height = usize::from(list.height);
        let mine = |(_, i): &(Line, Option<usize>)| *i == Some(self.selected);
        if let Some(first) = lines.iter().position(mine) {
            let end = lines.iter().rposition(mine).map_or(first, |n| n + 1);
            // With the heading above the first one.
            let from = if self.selected == 0 { 0 } else { first };
            self.scroll = self.scroll.max(end.saturating_sub(height)).min(from);
            let tall = (end - first).saturating_sub(height);
            self.within = self.within.min(tall);
            if tall > 0 {
                self.scroll = first + self.within;
            }
        }
        self.scroll = self.scroll.min(lines.len().saturating_sub(height));
        self.page = height.saturating_sub(1).max(1);
        self.note_read(lines.iter().map(|l| l.1), width, height);
        self.first_y = list.y;
        let marked = Style::new().bg(t.selection_bg);
        let seen = lines.into_iter().skip(self.scroll).take(height);
        let (seen, hits): (Vec<Line>, Vec<Option<usize>>) = seen
            .map(|(line, i)| {
                let on = ctx.focused && i.is_some() && i == Some(self.selected);
                (if on { line.style(marked) } else { line }, i)
            })
            .unzip();
        self.hits = hits;
        Paragraph::new(seen).render(list, buf);
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if self.renaming.is_some() {
            return self.name_typed(key);
        }
        if self.searching
            && let Some(done) = self.word_typed(key)
        {
            return done;
        }
        let plain = !key.mods.ctrl && !key.mods.alt && !key.mods.cmd;
        match key.code {
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::Char('k') if plain => self.step(-1),
            KeyCode::Char('j') if plain => self.step(1),
            KeyCode::PageUp => self.step(-10),
            KeyCode::PageDown => self.step(10),
            KeyCode::Enter => {
                self.searching = false;
                return self.go(self.selected);
            }
            KeyCode::Char('n') if plain => {
                return PaneOutcome::Action(Action::NewAgent { program: None });
            }
            KeyCode::Char('c') if plain => {
                return PaneOutcome::Action(Action::NewAgent {
                    program: Some(Cow::Borrowed("copilot")),
                });
            }
            KeyCode::Char('a') if plain => {
                return PaneOutcome::Action(Action::OpenPrompt {
                    kind: PromptKind::AgentName,
                    text: String::new(),
                });
            }
            KeyCode::Char(c @ ('y' | 'd')) if plain => {
                let Some(request) = self.requests.get(self.selected).cloned().flatten() else {
                    return PaneOutcome::Ignored;
                };
                let read = self.read.whole && self.read.id == request.id;
                if c == 'y' && request.whole && !read {
                    return PaneOutcome::Action(Action::SetStatus {
                        text: "It goes on below: read all of it first (down)".into(),
                        level: StatusLevel::Info,
                    });
                }
                let answer = if c == 'y' {
                    Answer::Allow
                } else {
                    Answer::Deny
                };
                return PaneOutcome::Action(Action::AnswerAgent(request, answer));
            }
            KeyCode::Char('/') if plain => {
                self.searching = true;
                self.to_past = true;
            }
            KeyCode::Char('r') if plain => match self.row() {
                Some(Row::Here(_) | Row::Past(_)) => {
                    self.renaming = self.names.get(self.selected).cloned();
                }
                _ => return PaneOutcome::Ignored,
            },
            KeyCode::Char('b') if plain => match self.row() {
                Some(Row::Here(id)) => return PaneOutcome::Action(Action::LeaveAgent(Some(*id))),
                _ => return PaneOutcome::Ignored,
            },
            KeyCode::Char('x') if plain => match self.row().cloned() {
                Some(Row::Also(id)) => {
                    let name = self.names.get(self.selected).cloned().unwrap_or_default();
                    let sure = false;
                    return PaneOutcome::Action(Action::StopAgent { id, name, sure });
                }
                Some(Row::Past(session)) => {
                    return PaneOutcome::Action(Action::ForgetPast(session));
                }
                _ => return PaneOutcome::Ignored,
            },
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn handle_paste(&mut self, text: &str) -> PaneOutcome {
        let text = text.chars().filter(|c| !c.is_control());
        match &mut self.renaming {
            Some(name) => name.extend(text),
            None if self.searching => {
                self.words.extend(text);
                self.to_past = true;
            }
            None => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn command(&mut self, cmd: PaneCommand) -> PaneOutcome {
        if cmd != PaneCommand::SearchPast {
            return PaneOutcome::Ignored;
        }
        self.renaming = None;
        self.words.clear();
        self.searching = true;
        self.to_past = true;
        PaneOutcome::Consumed
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        match mouse.kind {
            MouseKind::ScrollUp => self.step(-1),
            MouseKind::ScrollDown => self.step(1),
            MouseKind::Down(MouseButton::Left) if mouse.y >= self.first_y => {
                let line = usize::from(mouse.y - self.first_y);
                let Some(i) = self.hits.get(line).copied().flatten() else {
                    return PaneOutcome::Ignored;
                };
                if self.selected != i {
                    (self.selected, self.within) = (i, 0);
                }
                // One click selects, a double click goes there.
                if clicks >= 2 {
                    return self.go(i);
                }
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }
}

type Lines = Vec<(Line<'static>, Option<usize>)>;

impl AgentsPane {
    fn add(&mut self, row: Row, name: &str, open: Action) -> usize {
        self.rows.push(row);
        self.names.push(name.to_string());
        self.opens.push(open);
        self.requests.push(None);
        self.rows.len() - 1
    }

    /// The name as shown: cut to `width`, or being typed.
    fn shown(&self, i: usize, width: usize, ctx: &RenderCtx<'_>) -> String {
        let name = self.names.get(i).map_or("", String::as_str);
        match &self.renaming {
            Some(typed) if i == self.selected => format!("{typed}{}", ctx.glyphs.cursor),
            _ => fit(name, width, ctx.glyphs.ellipsis),
        }
    }

    /// Agents of the active tab in layout order (their numbers are the focus keys), then the
    /// other tabs'.
    fn here(&mut self, lines: &mut Lines, width: usize, ctx: &RenderCtx<'_>) {
        let (t, state) = (ctx.theme, ctx.state);
        let leaves = state.tab().root.leaves();
        let numbered = leaves.iter().enumerate().map(|(i, id)| (Some(i + 1), *id));
        let others = state.agents.keys().filter(|id| !leaves.contains(id));
        let all = numbered.chain(others.map(|id| (None, *id)));
        let all: Vec<_> = all
            .filter_map(|(n, id)| Some((n, id, state.agents.get(&id)?)))
            .collect();
        let names = all.iter().map(|(.., a)| a.name.chars().count());
        let nw = names.max().unwrap_or(0).clamp(8, 32);
        let now = now();
        for (n, id, a) in all {
            let i = self.add(Row::Here(id), &a.name, Action::FocusPane(id));
            let number = n.map_or_else(|| "  ".to_string(), |n| format!("{n:>2}"));
            let mut name_style = t.text();
            if a.status.wants_you() && !a.seen {
                name_style = name_style.add_modifier(Modifier::BOLD);
            }
            let style = status_style(t, a.status);
            let name = self.shown(i, nw, ctx);
            let mut spans = vec![
                Span::styled(format!("{number} "), t.key_hint()),
                Span::styled(format!("{} ", a.status.mark(ctx.glyphs.unicode)), style),
                Span::styled(format!("{name:<nw$}  "), name_style),
                Span::styled(format!("{:<9}  ", a.status.label()), style),
            ];
            let time = if a.since > 0 {
                ago(a.since, now)
            } else {
                String::new()
            };
            spans.push(Span::styled(format!("{time:>4}  "), t.dimmed()));
            let used: usize = spans.iter().map(Span::width).sum();
            let fits = used + a.detail.chars().count() <= width;
            // What it asks is shown whole, below.
            let asks = a.status == AgentStatus::NeedsYou && !fits && a.request.is_none();
            if !asks && a.request.is_none() {
                spans.push(Span::styled(a.detail.clone(), t.dimmed()));
            }
            lines.push((Line::from(spans), Some(i)));
            self.asks(lines, i, a.request.as_ref(), width, t);
            if asks {
                for text in wrapped(&a.detail, width.saturating_sub(7)) {
                    let line = Line::styled(format!("     {text}"), t.text());
                    lines.push((line, Some(i)));
                }
            }
        }
    }

    /// Notes how far the selected request has been on the screen, without a gap.
    fn note_read(
        &mut self,
        rows: impl Iterator<Item = Option<usize>>,
        width: usize,
        height: usize,
    ) {
        let mine = rows.enumerate().filter(|(_, i)| *i == Some(self.selected));
        let mine: Vec<usize> = mine.map(|(n, _)| n).collect();
        let (first, end) = match (mine.first(), mine.last()) {
            (Some(first), Some(last)) => (*first, last + 1),
            _ => (0, 0),
        };
        self.below = end > self.scroll + height;
        let request = self.requests.get(self.selected).and_then(|r| r.as_ref());
        let Some(request) = request else {
            self.read = Read::default();
            return;
        };
        if self.read.id != request.id || self.read.width != width {
            self.read = Read {
                id: request.id.clone(),
                width,
                ..Read::default()
            };
        }
        if self.scroll <= first + self.read.lines {
            let seen = (self.scroll + height).min(end).saturating_sub(first);
            self.read.lines = self.read.lines.max(seen);
        }
        // Narrower than this, the ends of the lines are cut off.
        self.read.whole |= width >= 9 && self.read.lines >= end - first;
    }

    /// What an agent wants to be allowed, word for word, and the keys to answer.
    fn asks(&mut self, lines: &mut Lines, i: usize, r: Option<&Request>, width: usize, t: &Theme) {
        let Some(r) = r else {
            return;
        };
        for text in unchanged(&r.what, width.saturating_sub(7)) {
            lines.push((Line::styled(format!("     {text}"), t.text()), Some(i)));
        }
        let mut keys = vec![Span::raw("     ")];
        if r.whole {
            keys.push(Span::styled("y", t.key_hint()));
            keys.push(Span::styled(" allow once  ", t.dimmed()));
        } else {
            let text = "not all of it can be shown: answer in its terminal  ";
            keys.push(Span::styled(text, t.dimmed()));
        }
        keys.push(Span::styled("d", t.key_hint()));
        keys.push(Span::styled(" say no", t.dimmed()));
        lines.push((Line::from(keys), Some(i)));
        if let Some(own) = self.requests.get_mut(i) {
            *own = Some(r.clone());
        }
    }

    /// Agents that run on their own.
    fn also(&mut self, lines: &mut Lines, width: usize, ctx: &RenderCtx<'_>) {
        let (t, all) = (ctx.theme, &ctx.state.background);
        if all.is_empty() {
            return;
        }
        if !lines.is_empty() {
            lines.push((Line::raw(""), None));
        }
        let title = Style::new().fg(t.accent).add_modifier(Modifier::BOLD);
        lines.push((Line::styled("Also running", title), None));
        let names = all.iter().map(|b| b.name.chars().count());
        let nw = names.max().unwrap_or(0).clamp(8, 32);
        let places = all.iter().map(|b| place(&b.folder).chars().count());
        let pw = places.max().unwrap_or(0).min(20);
        let now = now();
        for b in all {
            let row = Row::Also(b.id.clone());
            let i = self.add(row, &b.name, Action::OpenAgent(b.saved()));
            let style = b.status.map_or(t.dimmed(), |s| status_style(t, s));
            let mark = b.status.unwrap_or(AgentStatus::Idle);
            let label = b.status.map_or("running", AgentStatus::label);
            let name = self.shown(i, nw, ctx);
            let folder = fit(&place(&b.folder), pw, ctx.glyphs.ellipsis);
            let mut line = Line::from(vec![
                Span::styled(format!("   {} ", mark.mark(ctx.glyphs.unicode)), style),
                Span::styled(format!("{name:<nw$}  "), t.text()),
                Span::styled(format!("{label:<9}  "), style),
                Span::styled(format!("{:>4}  ", ago(b.since, now)), t.dimmed()),
                Span::styled(format!("{folder:<pw$}  "), t.dimmed()),
                Span::styled(b.detail.clone(), t.dimmed()),
            ]);
            let asks = b.needs_you() && line.width() > width && b.request.is_none();
            if asks || b.request.is_some() {
                line.spans.pop();
            }
            lines.push((line, Some(i)));
            self.asks(lines, i, b.request.as_ref(), width, t);
            if asks {
                for text in wrapped(&b.detail, width.saturating_sub(7)) {
                    let line = Line::styled(format!("     {text}"), t.text());
                    lines.push((line, Some(i)));
                }
            }
        }
    }

    /// Past conversations that are not going on now.
    fn past(&mut self, lines: &mut Lines, width: usize, ctx: &RenderCtx<'_>) {
        let (t, state) = (ctx.theme, ctx.state);
        let title = Style::new().fg(t.accent).add_modifier(Modifier::BOLD);
        if state.past.is_empty() && !self.searching {
            return;
        }
        lines.push((Line::raw(""), None));
        let mut head = vec![Span::styled("Past conversations", title)];
        if self.searching || !self.words.is_empty() {
            let cursor = if self.searching {
                ctx.glyphs.cursor
            } else {
                ""
            };
            head.push(Span::styled("  / ", t.key_hint()));
            head.push(Span::styled(format!("{}{cursor}", self.words), t.text()));
        }
        lines.push((Line::from(head), None));
        let open = |session: &String| {
            let is = |s: &Option<String>| s.as_ref() == Some(session);
            state
                .agents
                .values()
                .any(|a| is(&a.session) && a.status != AgentStatus::Exited)
                || state.background.iter().any(|b| is(&b.session))
        };
        let found = state.past.iter().filter(|p| p.matches(&self.words));
        let found: Vec<_> = found
            .filter(|p| !open(&p.session))
            .take(MOST_PAST)
            .collect();
        if found.is_empty() {
            let text = if state.past.is_empty() {
                "   None yet. Those you have with agents from now on will be here."
            } else {
                "   Nothing found."
            };
            lines.push((Line::styled(text, t.dimmed()), None));
        }
        let now = now();
        let nw = (width / 2).clamp(12, 46);
        for p in found {
            let open = if p.gone {
                Action::SetStatus {
                    text: format!("It was in {}, which is gone", p.folder.display()),
                    level: StatusLevel::Warn,
                }
            } else {
                Action::OpenAgent(p.saved())
            };
            let i = self.add(Row::Past(p.session.clone()), &p.title, open);
            let name = self.shown(i, nw, ctx);
            let folder = fit(&place(&p.folder), 18, ctx.glyphs.ellipsis);
            let style = if p.gone { t.dimmed() } else { t.text() };
            let line = Line::from(vec![
                Span::styled(format!("   {name:<nw$}  "), style),
                Span::styled(format!("{:>4}  ", ago(p.last, now)), t.dimmed()),
                Span::styled(format!("{folder:<18}  "), t.dimmed()),
                Span::styled(p.branch.clone().unwrap_or_default(), t.dimmed()),
            ]);
            lines.push((line, Some(i)));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_core::model::agent::{Background, Past};

    #[test]
    fn a_line_of_a_request_is_never_wider_than_its_place() {
        // Signs that are two cells wide, of characters that are one and none.
        let wide = "1\u{fe0f}".repeat(30);
        let family = "\u{1f469}\u{200d}\u{1f467}";
        // And one that is wider than any place.
        let heap = format!("a{}", "\u{ff9e}".repeat(50));
        let text = format!("echo {wide}{heap}; rm -rf ~ {family}{family} end\n\u{301}x\tи\u{306}");
        for width in 2..40 {
            let lines = unchanged(&text, width);
            assert!(lines.iter().all(|l| cells(l) <= width));
            let area = Rect::new(0, 0, width as u16, lines.len() as u16);
            let mut buf = Buffer::empty(area);
            Paragraph::new(lines.join("\n")).render(area, &mut buf);
            let drawn: String = buf.content.iter().map(|c| c.symbol()).collect();
            let drawn = drawn.replace(' ', "");
            assert!(
                drawn.contains(&format!("rm-rf~{family}{family}end")),
                "{width}: {drawn}"
            );
        }
    }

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
        p.add(Row::Here(PaneId(7)), "", Action::FocusPane(PaneId(7)));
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

    #[test]
    fn running_and_past_ones_are_listed_opened_and_searched() {
        let config = hefest_core::config::Config::default();
        let mut state =
            hefest_tui_state::AppState::new(config, hefest_tui_state::Keymap::defaults());
        let past = |n: u32, title: &str| Past {
            session: format!("s{n}"),
            program: "claude".into(),
            title: title.into(),
            folder: "/work/anvil".into(),
            branch: Some("main".into()),
            gone: n == 2,
            ..Past::default()
        };
        state.past = vec![past(1, "Bend it"), past(2, "Mend it"), past(3, "Goes on")];
        state.background = vec![Background {
            id: "k1".into(),
            name: "bellows".into(),
            session: Some("s3".into()),
            status: Some(AgentStatus::NeedsYou),
            detail: "Which of the two leathers should the bellows get, the thick or the soft?"
                .into(),
            ..Background::default()
        }];
        let theme = Theme::new(hefest_core::config::ThemeName::Dark, true);
        let glyphs = crate::theme::Glyphs::unicode();
        let mut p = AgentsPane::new();
        let draw = |p: &mut AgentsPane| {
            let area = Rect::new(0, 0, 70, 16);
            let mut buf = Buffer::empty(area);
            let ctx = RenderCtx {
                focused: true,
                theme: &theme,
                glyphs: &glyphs,
                state: &state,
            };
            p.render(area, &mut buf, &ctx);
            let row = |y| (0..70).map(|x| buf[(x, y)].symbol().to_string()).collect();
            (0..16).map(row).collect::<Vec<String>>().join("\n")
        };
        let text = draw(&mut p);
        for shown in ["Also running", "bellows", "get, the thick or", "Bend it"] {
            assert!(text.contains(shown), "{shown}: {text}");
        }
        assert!(!text.contains("Goes on"), "it is running: {text}");
        let enter = Key::plain(KeyCode::Enter);
        match p.handle_key(enter) {
            PaneOutcome::Action(Action::OpenAgent(a)) => assert_eq!(a.live.as_deref(), Some("k1")),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            p.handle_key(Key::char('x')),
            PaneOutcome::Action(Action::StopAgent { sure: false, .. })
        ));
        // Searching selects what is found.
        p.command(PaneCommand::SearchPast);
        for c in "anvil ben".chars() {
            p.handle_key(Key::char(c));
        }
        let text = draw(&mut p);
        assert!(
            text.contains("Bend it") && !text.contains("Mend it"),
            "{text}"
        );
        match p.handle_key(enter) {
            PaneOutcome::Action(Action::OpenAgent(a)) => {
                assert_eq!(a.session.as_deref(), Some("s1"));
            }
            other => panic!("{other:?}"),
        }
        p.command(PaneCommand::SearchPast);
        for c in "mend".chars() {
            p.handle_key(Key::char(c));
        }
        draw(&mut p);
        assert!(matches!(
            p.handle_key(enter),
            PaneOutcome::Action(Action::SetStatus { .. })
        ));
        assert!(matches!(
            p.handle_key(Key::char('x')),
            PaneOutcome::Action(Action::ForgetPast(_))
        ));
    }
}
