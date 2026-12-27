//! What there is to do: the project's own tickets and those of trackers, one source at a time,
//! and all about the one that is opened.

use std::sync::Arc;

use hefest_core::config::{Listed, Source};
use hefest_core::model::ticket::{Detail, Stage, Ticket};
use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind, TicketAt};
use hefest_tui_state::{Action, PromptKind, TicketCommand};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use unicode_width::UnicodeWidthStr;

use super::preview::{Doc, Laid};
use crate::pane::{Pane, PaneMsg, PaneOutcome, RenderCtx};
use crate::theme::Theme;

/// What is in progress comes first.
const ORDER: [Stage; 3] = [Stage::Doing, Stage::Todo, Stage::Done];
/// The longest line of a text that is easy to read.
const LINE: u16 = 100;

/// All about a ticket, ready to be laid out.
#[derive(Debug)]
pub struct TicketPage {
    pub detail: Detail,
    doc: Doc,
}

impl TicketPage {
    /// Takes a while: not for the thread that draws.
    pub fn new(detail: Detail) -> Result<TicketPage, String> {
        let doc = Doc::new(&detail.page())?;
        Ok(TicketPage { detail, doc })
    }
}

#[derive(Debug)]
struct Opened {
    at: TicketAt,
    page: Option<Result<Arc<TicketPage>, String>>,
    laid: Laid,
    /// The page is another one than the one that was laid out.
    stale: bool,
    top: usize,
}

#[derive(Debug, Default)]
pub struct TicketsPane {
    listed: Arc<Vec<Listed>>,
    branches: Arc<Vec<String>>,
    /// Which source is shown.
    source: usize,
    /// The key of the ticket that is selected.
    selected: Option<String>,
    filter: String,
    typing: bool,
    opened: Option<Opened>,
    scroll: usize,
    area: Rect,
    first_y: u16,
    /// The tickets on the visible lines, from the top of the list.
    hits: Vec<Option<String>>,
    /// Where the names of the sources are.
    tabs: Vec<(u16, u16)>,
    tabs_y: Option<u16>,
}

fn cut(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.into();
    }
    let mut out = String::new();
    for c in text.chars() {
        let mut next = out.clone();
        next.push(c);
        if next.width() + 1 > width {
            break;
        }
        out = next;
    }
    out + "…"
}

fn stage_style(t: &Theme, stage: Stage) -> Style {
    match stage {
        Stage::Todo => t.dimmed(),
        Stage::Doing => Style::new().fg(t.modified),
        Stage::Done => Style::new().fg(t.added),
    }
}

impl TicketsPane {
    pub fn new() -> Self {
        Self::default()
    }

    fn here(&self) -> Option<&Listed> {
        self.listed.get(self.source)
    }

    /// Those that are shown, in their order.
    fn shown(&self) -> Vec<&Ticket> {
        let all = self.here().and_then(|l| l.tickets.as_ref()?.as_ref().ok());
        let all = all.map(Vec::as_slice).unwrap_or_default();
        let of = |stage| {
            let matches = move |t: &&Ticket| t.stage == stage && t.matches(&self.filter);
            all.iter().filter(matches)
        };
        ORDER.into_iter().flat_map(of).collect()
    }

    fn current(&self) -> Option<TicketAt> {
        let key = self.selected.as_ref()?;
        let ticket = self.shown().into_iter().find(|t| t.key == *key)?.clone();
        Some(TicketAt {
            source: self.here()?.source.clone(),
            ticket: Box::new(ticket),
        })
    }

    fn step(&mut self, by: isize) {
        let all: Vec<String> = self.shown().iter().map(|t| t.key.clone()).collect();
        let at = all.iter().position(|k| Some(k) == self.selected.as_ref());
        let next = at.map_or(0, |i| {
            i.saturating_add_signed(by).min(all.len().saturating_sub(1))
        });
        self.selected = all.get(next).cloned();
    }

    fn show_source(&mut self, source: usize) {
        self.source = source;
        self.selected = None;
        self.opened = None;
        self.scroll = 0;
        self.filter.clear();
        self.typing = false;
    }

    fn open(&mut self, at: TicketAt) -> PaneOutcome {
        self.opened = Some(Opened {
            at: at.clone(),
            page: None,
            laid: Laid::default(),
            stale: true,
            top: 0,
        });
        PaneOutcome::Action(Action::Ticket(TicketCommand::Read(at)))
    }

    fn keys(&self, t: &Theme) -> Vec<Line<'static>> {
        let line = |keys: &[(&'static str, &'static str)]| {
            let spans = keys.iter().flat_map(|(key, what)| {
                [
                    Span::styled(*key, t.key_hint()),
                    Span::styled(format!(" {what}  "), t.dimmed()),
                ]
            });
            Line::from(spans.collect::<Vec<_>>())
        };
        if self.opened.is_some() {
            return vec![
                line(&[
                    ("w", "start work"),
                    ("s", "status"),
                    ("c", "comment"),
                    ("o", "open its page"),
                    ("esc", "back"),
                ]),
                Line::raw(""),
            ];
        }
        vec![
            line(&[
                ("enter", "read"),
                ("w", "start work"),
                ("s", "status"),
                ("n", "new"),
                ("/", "filter"),
            ]),
            line(&[
                ("c", "comment"),
                ("o", "open its page"),
                ("tab", "next source"),
                ("+", "connect a tracker"),
                ("-", "take off"),
            ]),
            Line::raw(""),
        ]
    }

    fn sources(&mut self, area: Rect, y: u16, t: &Theme) -> Line<'static> {
        let mut spans = Vec::new();
        let mut x = area.x;
        self.tabs.clear();
        self.tabs_y = Some(y);
        for (i, l) in self.listed.iter().enumerate() {
            let on = i == self.source;
            let text = format!(" {} ", l.source.name());
            let kind = format!("{}   ", l.source.kind());
            let wide = (text.width() + kind.width()) as u16;
            self.tabs.push((x, x + wide));
            x += wide;
            let style = if on {
                t.heading().add_modifier(Modifier::REVERSED)
            } else {
                t.text()
            };
            spans.push(Span::styled(text, style));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(kind[..kind.len() - 1].to_string(), t.dimmed()));
        }
        Line::from(spans)
    }

    fn row(
        &self,
        ticket: &Ticket,
        keys: usize,
        ctx: &RenderCtx<'_>,
        width: usize,
    ) -> Line<'static> {
        let t = ctx.theme;
        let selected = self.selected.as_ref() == Some(&ticket.key);
        let mark = match (selected, ctx.glyphs.unicode) {
            (true, true) => "› ",
            (true, false) => "> ",
            _ => "  ",
        };
        let mut aside = ticket.aside();
        if let Some(b) = self.branches.iter().find(|b| ticket.is_on(b)) {
            let gap = if aside.is_empty() { "" } else { "  " };
            aside = format!("{} {b}{gap}{aside}", ctx.glyphs.branch.trim());
        }
        // The title is what one looks for: the rest has what it leaves.
        let room = width.saturating_sub(keys + 6);
        let aside = cut(&aside, (room / 3).max(12).min(room));
        let left = room.saturating_sub(aside.width() + 2);
        let title = cut(&ticket.title, left);
        let gap = left.saturating_sub(title.width()) + 2;
        let key = cut(&ticket.key, keys);
        let pad = keys.saturating_sub(key.width());
        let title_style = match ticket.stage {
            Stage::Done => t.dimmed(),
            _ => t.text(),
        };
        let mut spans = vec![
            Span::styled(mark, t.key_hint()),
            Span::styled(
                format!("{} ", ticket.stage.mark(ctx.glyphs.unicode)),
                stage_style(t, ticket.stage),
            ),
        ];
        if keys > 0 {
            let key = format!("{key}{}  ", " ".repeat(pad));
            spans.push(Span::styled(key, t.dimmed()));
        }
        spans.push(Span::styled(title, title_style));
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(aside, t.dimmed()));
        let line = Line::from(spans);
        if selected && ctx.focused {
            return line.style(Style::new().bg(t.selection_bg));
        }
        line
    }

    fn draw_list(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        let mut head = self.keys(t);
        self.tabs_y = None;
        if self.listed.len() > 1 {
            let y = area.y + head.len() as u16;
            let line = self.sources(area, y, t);
            head.push(line);
            head.push(Line::raw(""));
        }
        if self.typing || !self.filter.is_empty() {
            let cursor = if self.typing { ctx.glyphs.cursor } else { "" };
            head.push(Line::from(vec![
                Span::styled("/ ", t.key_hint()),
                Span::styled(format!("{}{cursor}", self.filter), t.text()),
            ]));
            head.push(Line::raw(""));
        }
        head.truncate(usize::from(area.height));

        let shown = self.shown();
        let at = |k: &String| shown.iter().any(|t| t.key == *k);
        if !self.selected.as_ref().is_some_and(at) {
            self.selected = shown.first().map(|t| t.key.clone());
        }
        let shown = self.shown();
        let mut lines: Vec<(Line<'static>, Option<String>)> = Vec::new();
        let own = matches!(self.here().map(|l| &l.source), Some(Source::Own(_)));
        // The names of files say what the titles do.
        let keys = match own {
            true => 0,
            false => shown
                .iter()
                .map(|t| t.key.width())
                .max()
                .unwrap_or(0)
                .min(14),
        };
        for stage in ORDER {
            let of: Vec<_> = shown.iter().filter(|t| t.stage == stage).collect();
            if of.is_empty() {
                continue;
            }
            if !lines.is_empty() {
                lines.push((Line::raw(""), None));
            }
            let title = vec![
                Span::styled(stage.label(), t.heading()),
                Span::styled(format!("  {}", of.len()), t.dimmed()),
            ];
            lines.push((Line::from(title), None));
            for ticket in of {
                let line = self.row(ticket, keys, ctx, usize::from(area.width));
                lines.push((line, Some(ticket.key.clone())));
            }
        }
        if lines.is_empty() {
            let say = |text: String, style| (Line::styled(text, style), None);
            match self.here().map(|l| &l.tickets) {
                None | Some(None) => lines.push(say("reading…".into(), t.dimmed())),
                Some(Some(Err(e))) => lines.push(say(e.clone(), Style::new().fg(t.removed))),
                Some(Some(Ok(all))) if !all.is_empty() => {
                    lines.push(say(format!("Nothing has {}", self.filter), t.dimmed()));
                }
                Some(Some(Ok(_))) if own => {
                    lines.push(say(
                        "Nothing to do yet. Press n to write something down.".into(),
                        t.text(),
                    ));
                    let about = "Each is a file in .hefest/tasks/, to commit with the code.";
                    lines.push(say(about.into(), t.dimmed()));
                    let more =
                        "Press + for the tasks of Jira, Azure DevOps, GitHub, GitLab or Linear.";
                    lines.push(say(more.into(), t.dimmed()));
                }
                Some(Some(Ok(_))) => lines.push(say("Nothing to do.".into(), t.text())),
            }
        }
        let height = usize::from(area.height).saturating_sub(head.len());
        let selected = lines
            .iter()
            .position(|(_, k)| k.is_some() && *k == self.selected);
        if let Some(at) = selected {
            // With the title of its group, if it is the first one there.
            let top = if at > 0 && lines[at - 1].1.is_none() {
                at - 1
            } else {
                at
            };
            self.scroll = self.scroll.max((at + 1).saturating_sub(height)).min(top);
        }
        self.scroll = self.scroll.min(lines.len().saturating_sub(height));
        self.first_y = area.y + head.len() as u16;
        let seen = lines.into_iter().skip(self.scroll).take(height);
        let (seen, hits): (Vec<_>, Vec<_>) = seen.unzip();
        self.hits = hits;
        head.extend(seen);
        Paragraph::new(head).render(area, buf);
    }

    fn draw_opened(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        let mut head = self.keys(t);
        let Some(o) = &mut self.opened else {
            return;
        };
        let page = o.page.as_ref().and_then(|p| p.as_ref().ok());
        let ticket = page.map_or(&*o.at.ticket, |p| &p.detail.ticket);
        head.push(Line::from(vec![
            Span::styled(format!("{}  ", ticket.key), t.dimmed()),
            Span::styled(ticket.title.clone(), t.heading()),
        ]));
        let mut about = vec![
            Span::styled(
                format!("{} ", ticket.stage.mark(ctx.glyphs.unicode)),
                stage_style(t, ticket.stage),
            ),
            Span::styled(ticket.status.clone(), stage_style(t, ticket.stage)),
        ];
        let some = [
            Some(ticket.kind.clone()).filter(|k| !k.is_empty()),
            ticket.assignee.clone(),
            Some(ticket.labels.join(", ")).filter(|l| !l.is_empty()),
            ticket.updated.as_ref().map(|d| format!("changed {d}")),
        ];
        for part in some.into_iter().flatten() {
            about.push(Span::styled(format!("   {part}"), t.dimmed()));
        }
        head.push(Line::from(about));
        if let Some(b) = self.branches.iter().find(|b| ticket.is_on(b)) {
            let text = format!("{} {b}", ctx.glyphs.branch.trim());
            head.push(Line::styled(text, t.dimmed()));
        }
        head.push(Line::raw(""));
        head.truncate(usize::from(area.height));
        let top = head.len() as u16;
        Paragraph::new(head).render(area, buf);
        let below = Rect::new(area.x, area.y + top, area.width, area.height - top);
        match &o.page {
            None => Line::styled("reading…", t.dimmed()).render(below, buf),
            Some(Err(e)) => {
                Line::styled(e.clone(), Style::new().fg(t.removed)).render(below, buf);
            }
            Some(Ok(page)) => {
                let room = below.width.min(LINE);
                if o.stale || o.laid.room != room {
                    o.laid = Laid::new(&page.doc, room, t, ctx.glyphs);
                    o.stale = false;
                }
                if o.laid.rows.is_empty() {
                    Line::styled("Nothing is written about it.", t.dimmed()).render(below, buf);
                }
                let last = o.laid.rows.len().saturating_sub(usize::from(below.height));
                o.top = o.top.min(last);
                let rows = o.laid.rows.iter().skip(o.top);
                for (y, row) in (below.y..below.bottom()).zip(rows) {
                    let line = Rect::new(below.x, y, below.width, 1);
                    row.line(None).render(line, buf);
                }
            }
        }
    }

    /// The ticket that keys are about: the one that is open, else the one that is selected.
    fn about(&self) -> Option<TicketAt> {
        match &self.opened {
            Some(o) => {
                let mut at = o.at.clone();
                if let Some(Ok(page)) = &o.page {
                    *at.ticket = page.detail.ticket.clone();
                }
                Some(at)
            }
            None => self.current(),
        }
    }
}

impl Pane for TicketsPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Tickets
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        self.area = area;
        if self.opened.is_some() {
            self.draw_opened(area, buf, ctx);
        } else {
            self.draw_list(area, buf, ctx);
        }
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if key.mods.ctrl || key.mods.alt || key.mods.cmd {
            return PaneOutcome::Ignored;
        }
        if self.typing {
            match key.code {
                KeyCode::Char(c) => self.filter.push(c),
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Enter => self.typing = false,
                KeyCode::Esc => {
                    self.typing = false;
                    self.filter.clear();
                }
                KeyCode::Up => self.step(-1),
                KeyCode::Down => self.step(1),
                _ => {}
            }
            return PaneOutcome::Consumed;
        }
        let page = usize::from(self.area.height / 2).max(1);
        if let Some(o) = &mut self.opened {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => o.top = o.top.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => o.top += 1,
                KeyCode::PageUp => o.top = o.top.saturating_sub(page),
                KeyCode::PageDown | KeyCode::Char(' ') => o.top += page,
                KeyCode::Esc | KeyCode::Backspace | KeyCode::Left => self.opened = None,
                KeyCode::Char('w' | 's' | 'c' | 'o' | 'x') => return self.act(key.code),
                _ => return PaneOutcome::Ignored,
            }
            return PaneOutcome::Consumed;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::PageUp => self.step(-(page as isize)),
            KeyCode::PageDown => self.step(page as isize),
            KeyCode::Tab if !self.listed.is_empty() => {
                self.show_source((self.source + 1) % self.listed.len());
            }
            KeyCode::BackTab if !self.listed.is_empty() => {
                let n = self.listed.len();
                self.show_source((self.source + n - 1) % n);
            }
            KeyCode::Char('/') => self.typing = true,
            KeyCode::Esc if !self.filter.is_empty() => self.filter.clear(),
            KeyCode::Char('r') => {
                return PaneOutcome::Action(Action::Ticket(TicketCommand::Refresh));
            }
            KeyCode::Char('+') => {
                return PaneOutcome::Action(Action::OpenPrompt {
                    kind: PromptKind::ConnectTracker,
                    text: String::new(),
                });
            }
            KeyCode::Char('-') => {
                if let Some(Source::Tracker(c)) = self.here().map(|l| &l.source) {
                    let drop = TicketCommand::AskDrop(c.clone());
                    return PaneOutcome::Action(Action::Ticket(drop));
                }
            }
            KeyCode::Char('n') => {
                if let Some(l) = self.here() {
                    return PaneOutcome::Action(Action::OpenPrompt {
                        kind: PromptKind::NewTicket(l.source.clone()),
                        text: String::new(),
                    });
                }
            }
            KeyCode::Enter => {
                if let Some(at) = self.current() {
                    return self.open(at);
                }
            }
            KeyCode::Char('w' | 's' | 'c' | 'o' | 'x') => return self.act(key.code),
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn handle_paste(&mut self, text: &str) -> PaneOutcome {
        if self.typing {
            self.filter.extend(text.chars().filter(|c| !c.is_control()));
        }
        PaneOutcome::Consumed
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        let step: isize = match mouse.kind {
            MouseKind::ScrollUp => -1,
            MouseKind::ScrollDown => 1,
            MouseKind::Down(MouseButton::Left) if self.opened.is_none() => {
                if Some(mouse.y) == self.tabs_y {
                    let on = |(from, to): &(u16, u16)| (*from..*to).contains(&mouse.x);
                    if let Some(i) = self.tabs.iter().position(on) {
                        self.show_source(i);
                    }
                    return PaneOutcome::Consumed;
                }
                let line = mouse.y.checked_sub(self.first_y);
                let hit = line.and_then(|l| self.hits.get(usize::from(l))).cloned();
                if let Some(Some(key)) = hit {
                    self.selected = Some(key);
                    if clicks >= 2
                        && let Some(at) = self.current()
                    {
                        return self.open(at);
                    }
                }
                return PaneOutcome::Consumed;
            }
            _ => return PaneOutcome::Ignored,
        };
        match &mut self.opened {
            Some(o) => o.top = o.top.saturating_add_signed(step * 3),
            None => self.step(step),
        }
        PaneOutcome::Consumed
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::Tickets { listed, branches } => {
                // The one that is shown stays, wherever it is now.
                let was = self.here().map(|l| l.source.clone());
                let at = listed.iter().position(|l| Some(&l.source) == was.as_ref());
                match at {
                    Some(at) => self.source = at,
                    None => self.show_source(0),
                }
                (self.listed, self.branches) = (listed, branches);
                PaneOutcome::Consumed
            }
            PaneMsg::Ticket(at, page) => {
                let same =
                    |o: &&mut Opened| o.at.source == at.source && o.at.ticket.key == at.ticket.key;
                if let Some(o) = self.opened.as_mut().filter(same) {
                    o.page = Some(page);
                    o.stale = true;
                }
                PaneOutcome::Consumed
            }
            _ => PaneOutcome::Ignored,
        }
    }
}

impl TicketsPane {
    fn act(&self, key: KeyCode) -> PaneOutcome {
        let Some(at) = self.about() else {
            return PaneOutcome::Consumed;
        };
        let command = match key {
            KeyCode::Char('w') => TicketCommand::AskStart(at),
            KeyCode::Char('s') => TicketCommand::AskMove(at),
            KeyCode::Char('x') => TicketCommand::AskRemove(at),
            KeyCode::Char('c') => {
                return PaneOutcome::Action(Action::OpenPrompt {
                    kind: PromptKind::TicketSay(at),
                    text: String::new(),
                });
            }
            _ => TicketCommand::Show(at),
        };
        PaneOutcome::Action(Action::Ticket(command))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_tui_state::AppState;

    fn ticket(key: &str, title: &str, stage: Stage) -> Ticket {
        Ticket {
            key: key.into(),
            id: key.into(),
            title: title.into(),
            stage,
            status: stage.label().into(),
            ..Ticket::default()
        }
    }

    fn pane(tickets: Vec<Ticket>) -> TicketsPane {
        let mut p = TicketsPane::new();
        let source = Source::Tracker(Arc::new(
            hefest_core::config::Connection::from_address("https://a.atlassian.net/browse/SHOP")
                .unwrap(),
        ));
        let own = Source::Own("/code/shop".into());
        p.on_message(PaneMsg::Tickets {
            listed: Arc::new(vec![
                Listed {
                    source,
                    tickets: Some(Ok(tickets)),
                },
                Listed {
                    source: own,
                    tickets: Some(Ok(Vec::new())),
                },
            ]),
            branches: Arc::new(vec!["main".into(), "shop-2-slow".into()]),
        });
        p
    }

    fn draw(p: &mut TicketsPane) -> String {
        let theme = Theme::new(hefest_core::config::ThemeName::Dark, true);
        let glyphs = crate::theme::Glyphs::unicode();
        let keys = hefest_tui_state::keymap::Keymap::defaults();
        let state = AppState::new(Default::default(), keys);
        let ctx = RenderCtx {
            focused: true,
            state: &state,
            theme: &theme,
            glyphs: &glyphs,
        };
        let area = Rect::new(0, 0, 90, 24);
        let mut buf = Buffer::empty(area);
        p.render(area, &mut buf, &ctx);
        let line = |y| (0..90).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..24)
            .map(|y| line(y).trim_end().to_string() + "\n")
            .collect()
    }

    fn press(p: &mut TicketsPane, code: KeyCode) -> PaneOutcome {
        p.handle_key(Key::new(code, Default::default()))
    }

    #[test]
    fn tickets_by_stage_with_what_is_known_of_each() {
        let mut first = ticket("SHOP-1", "Cart forgets", Stage::Todo);
        first.assignee = Some("Olha".into());
        let mut second = ticket("SHOP-2", "Slow start", Stage::Doing);
        second.status = "In Review".into();
        let mut p = pane(vec![first, second, ticket("SHOP-3", "Old", Stage::Done)]);
        let s = draw(&mut p);
        let place = |w: &str| s.find(w).unwrap_or_else(|| panic!("{w}\n{s}"));
        assert!(place("In progress  1") < place("› ◐ SHOP-2  Slow start"));
        assert!(place("SHOP-2") < place("To do  1") && place("SHOP-1") < place("Done  1"));
        assert!(
            s.contains("shop-2-slow  In Review") && s.contains("Olha"),
            "{s}"
        );

        // Enter reads the selected one.
        press(&mut p, KeyCode::Down);
        let PaneOutcome::Action(Action::Ticket(TicketCommand::Read(at))) =
            press(&mut p, KeyCode::Enter)
        else {
            panic!("nothing was asked");
        };
        assert_eq!(at.ticket.key, "SHOP-1");
        assert!(draw(&mut p).contains("reading…"));
        let mut detail = Detail {
            ticket: (*at.ticket).clone(),
            ..Detail::default()
        };
        detail.ticket.body = "It is **empty**".into();
        let page = Arc::new(TicketPage::new(detail).unwrap());
        p.on_message(PaneMsg::Ticket(at, Ok(page)));
        let s = draw(&mut p);
        assert!(s.contains("It is empty") && s.contains("start work"), "{s}");
        press(&mut p, KeyCode::Esc);
        assert!(draw(&mut p).contains("SHOP-3"));
    }

    #[test]
    fn a_filter_and_other_sources() {
        let mut p = pane(vec![
            ticket("SHOP-1", "Cart forgets", Stage::Todo),
            ticket("SHOP-2", "Slow start", Stage::Todo),
        ]);
        draw(&mut p);
        press(&mut p, KeyCode::Char('/'));
        for c in "slow".chars() {
            press(&mut p, KeyCode::Char(c));
        }
        let s = draw(&mut p);
        assert!(
            s.contains("Slow start") && !s.contains("Cart forgets"),
            "{s}"
        );
        press(&mut p, KeyCode::Enter);
        // The one that is hidden is no longer what keys are about.
        let PaneOutcome::Action(Action::Ticket(TicketCommand::AskStart(at))) =
            press(&mut p, KeyCode::Char('w'))
        else {
            panic!("nothing was asked");
        };
        assert_eq!(at.ticket.key, "SHOP-2");
        press(&mut p, KeyCode::Tab);
        let s = draw(&mut p);
        assert!(s.contains("Press n to write something down"), "{s}");
    }

    #[test]
    fn long_lines_are_cut() {
        assert_eq!(cut("abcdef", 6), "abcdef");
        assert_eq!(cut("abcdefg", 6), "abcde…");
        assert_eq!(cut("日本語", 5), "日本…");
    }
}
