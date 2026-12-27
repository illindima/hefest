//! The brain pane: the project's notes and the inbox of proposed ones; search (the same
//! retrieval agents get, with why each note matched), a preview, staleness warnings, and
//! new / approve / move / delete.

use std::collections::HashMap;
use std::path::PathBuf;

use hefest_core::model::note::{Kind, Note, Scope};
use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_tui_state::PaneCommand;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;
use unicode_width::UnicodeWidthStr;

use crate::pane::{Pane, PaneMsg, PaneOutcome, RenderCtx, Request};

/// What the brain pane asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrainRequest {
    Refresh,
    /// Retrieval for the query (answered with `PaneMsg::BrainHits`).
    Search(String),
    /// Opens the note's file in an editor.
    Open(PathBuf),
    /// Makes a note (`kind: title`) and opens it.
    New(String),
    Move {
        id: String,
        to: Scope,
    },
    Delete {
        id: String,
    },
    /// Copies the context pack for the query.
    CopyPack(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Notes,
    Inbox,
}

#[derive(Debug)]
pub struct BrainPane {
    tab: Tab,
    notes: Vec<Note>,
    stale: HashMap<String, Vec<String>>,
    query: String,
    /// Retrieval results for `query`: (id, why).
    hits: Vec<(String, Vec<String>)>,
    selected: usize,
    new_title: Option<String>,
    confirm_delete: Option<String>,
    rows: Vec<(Rect, usize)>,
    cursor: Option<Position>,
    preview_scroll: usize,
    error: Option<String>,
}

impl BrainPane {
    pub fn new() -> Self {
        Self {
            tab: Tab::Notes,
            notes: Vec::new(),
            stale: HashMap::new(),
            query: String::new(),
            hits: Vec::new(),
            selected: 0,
            new_title: None,
            confirm_delete: None,
            rows: Vec::new(),
            cursor: None,
            preview_scroll: 0,
            error: None,
        }
    }

    fn request(r: BrainRequest) -> PaneOutcome {
        PaneOutcome::Request(Request::Brain(r))
    }

    /// The notes listed now: search hits (Notes), or all of the tab's scope.
    fn shown(&self) -> Vec<(&Note, Option<&Vec<String>>)> {
        let inbox = self.tab == Tab::Inbox;
        if !inbox && !self.query.trim().is_empty() {
            return self
                .hits
                .iter()
                .filter_map(|(id, why)| {
                    self.notes
                        .iter()
                        .find(|n| &n.id == id && n.scope != Scope::Inbox)
                        .map(|n| (n, Some(why)))
                })
                .collect();
        }
        let q = self.query.to_lowercase();
        let mut list: Vec<&Note> = self
            .notes
            .iter()
            .filter(|n| (n.scope == Scope::Inbox) == inbox)
            .filter(|n| {
                q.is_empty()
                    || n.title().to_lowercase().contains(&q)
                    || n.body.to_lowercase().contains(&q)
            })
            .collect();
        list.sort_by(|a, b| {
            let stale = |n: &Note| self.stale.contains_key(&n.id);
            stale(b)
                .cmp(&stale(a))
                .then(a.kind.label().cmp(b.kind.label()))
                .then(a.title().to_lowercase().cmp(&b.title().to_lowercase()))
        });
        list.into_iter().map(|n| (n, None)).collect()
    }

    fn selected_note(&self) -> Option<Note> {
        self.shown().get(self.selected).map(|(n, _)| (*n).clone())
    }

    fn count(&self, inbox: bool) -> usize {
        self.notes
            .iter()
            .filter(|n| (n.scope == Scope::Inbox) == inbox)
            .count()
    }

    fn search(&mut self) -> PaneOutcome {
        self.selected = 0;
        self.preview_scroll = 0;
        if self.tab == Tab::Inbox || self.query.trim().is_empty() {
            self.hits.clear();
            return PaneOutcome::Consumed;
        }
        Self::request(BrainRequest::Search(self.query.clone()))
    }

    fn new_key(&mut self, key: Key) -> PaneOutcome {
        let Some(t) = self.new_title.as_mut() else {
            return PaneOutcome::Consumed;
        };
        match key.code {
            KeyCode::Esc => self.new_title = None,
            KeyCode::Enter => {
                let title = self.new_title.take().unwrap_or_default();
                if !title.trim().is_empty() {
                    return Self::request(BrainRequest::New(title.trim().to_string()));
                }
            }
            KeyCode::Backspace => {
                t.pop();
            }
            KeyCode::Char(c) if !key.mods.ctrl && !key.mods.alt && !key.mods.cmd => t.push(c),
            _ => {}
        }
        PaneOutcome::Consumed
    }
}

impl Default for BrainPane {
    fn default() -> Self {
        Self::new()
    }
}

/// Word-wraps `text` to `width` columns.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut out = Vec::new();
    for para in text.lines() {
        if para.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let indent: String = para.chars().take_while(|c| c.is_whitespace()).collect();
        let mut line = indent.clone();
        for word in para.split_whitespace() {
            let need = if line.trim().is_empty() {
                word.width()
            } else {
                line.width() + 1 + word.width()
            };
            if need > width && !line.trim().is_empty() {
                out.push(std::mem::replace(&mut line, indent.clone()));
            }
            if !line.trim().is_empty() {
                line.push(' ');
            }
            if word.width() > width {
                // A very long word (a URL): cut it.
                let mut w = String::new();
                for c in word.chars() {
                    if line.width() + w.width() + 1 > width {
                        line.push_str(&w);
                        out.push(std::mem::replace(&mut line, indent.clone()));
                        w.clear();
                    }
                    w.push(c);
                }
                line.push_str(&w);
            } else {
                line.push_str(word);
            }
        }
        out.push(line);
    }
    out
}

impl Pane for BrainPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Brain
    }

    fn title(&self) -> String {
        match self.count(true) {
            0 => "Brain".into(),
            n => format!("Brain: {n} in the inbox"),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        self.rows.clear();
        self.cursor = None;
        if area.height < 5 || area.width < 20 {
            return;
        }
        let tab = |label: String, on: bool| {
            let style = if on {
                Style::new()
                    .fg(t.badge_fg)
                    .bg(t.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                t.dimmed()
            };
            Span::styled(format!(" {label} "), style)
        };
        let stale = self.stale.len();
        let mut head = vec![
            tab(
                format!("Notes ({})", self.count(false)),
                self.tab == Tab::Notes,
            ),
            Span::raw(" "),
            tab(
                format!("Inbox ({})", self.count(true)),
                self.tab == Tab::Inbox,
            ),
            Span::styled("   tab switches", t.dimmed()),
        ];
        if stale > 0 {
            head.push(Span::styled(
                format!(" · {stale} may be out of date"),
                Style::new().fg(t.warn),
            ));
        }
        Line::from(head).render(Rect::new(area.x, area.y, area.width, 1), buf);

        let (label, text) = match &self.new_title {
            Some(s) => ("New note (type: title): ", s.as_str()),
            None if self.tab == Tab::Notes => ("Search: ", self.query.as_str()),
            None => ("Filter: ", self.query.as_str()),
        };
        let input = Rect::new(area.x, area.y + 1, area.width, 1);
        Line::from(vec![
            Span::styled(format!(" {label}"), t.key_hint()),
            Span::styled(text.to_string(), t.text().add_modifier(Modifier::BOLD)),
        ])
        .render(input, buf);
        if ctx.focused {
            let x = input.x + 1 + (label.width() + text.width()) as u16;
            self.cursor = Some(Position::new(
                x.min(input.right().saturating_sub(1)),
                input.y,
            ));
        }

        let body = Rect::new(
            area.x,
            area.y + 3,
            area.width,
            area.height.saturating_sub(4),
        );
        let wide = body.width >= 80;
        let (list_r, prev_r) = if wide {
            let lw = body.width * 2 / 5;
            (
                Rect::new(body.x, body.y, lw, body.height),
                Rect::new(body.x + lw + 1, body.y, body.width - lw - 1, body.height),
            )
        } else {
            let lh = body.height / 2;
            (
                Rect::new(body.x, body.y, body.width, lh),
                Rect::new(
                    body.x,
                    body.y + lh + 1,
                    body.width,
                    body.height.saturating_sub(lh + 1),
                ),
            )
        };

        let shown: Vec<(Note, Option<Vec<String>>)> = self
            .shown()
            .into_iter()
            .map(|(n, w)| (n.clone(), w.cloned()))
            .collect();
        self.selected = self.selected.min(shown.len().saturating_sub(1));
        if shown.is_empty() {
            let msg = match (self.tab, self.query.is_empty()) {
                (Tab::Inbox, _) => "  Nothing here: agents now save notes straight to the brain.",
                (Tab::Notes, true) if self.notes.is_empty() => {
                    "  No notes yet: ctrl+n makes one (.hefest/brain/ in the project)."
                }
                _ => "  No note matches.",
            };
            Line::styled(msg, t.dimmed())
                .render(Rect::new(list_r.x, list_r.y, list_r.width, 1), buf);
        }
        let h = usize::from(list_r.height);
        let first = (self.selected + 1).saturating_sub(h);
        for (row, (i, (n, _))) in shown.iter().enumerate().skip(first).take(h).enumerate() {
            let r = Rect::new(list_r.x, list_r.y + row as u16, list_r.width, 1);
            let warn = if self.stale.contains_key(&n.id) {
                " ⚠"
            } else {
                ""
            };
            let scope = if n.scope == Scope::Global {
                " ◦global"
            } else {
                ""
            };
            let line = Line::from(vec![
                Span::styled(
                    format!(" {:<10} ", n.kind.label()),
                    Style::new().fg(t.accent),
                ),
                Span::styled(n.title().to_string(), t.text()),
                Span::styled(scope, t.dimmed()),
                Span::styled(warn, Style::new().fg(t.warn)),
            ]);
            if i == self.selected {
                buf.set_style(r, Style::new().bg(t.selection_bg));
            }
            line.render(r, buf);
            self.rows.push((r, i));
        }

        // Preview.
        if let Some((n, why)) = shown.get(self.selected) {
            let w = usize::from(prev_r.width.saturating_sub(1));
            let mut lines: Vec<Line<'static>> = vec![Line::styled(
                n.title().to_string(),
                t.text().add_modifier(Modifier::BOLD),
            )];
            let mut meta = vec![
                n.kind.label().to_string(),
                n.scope.label().to_string(),
                n.confidence.clone(),
            ];
            if !n.tags.is_empty() {
                meta.push(format!("#{}", n.tags.join(" #")));
            }
            if let Some(d) = n.updated.as_ref().or(n.created.as_ref()) {
                meta.push(d.clone());
            }
            if let Some(s) = &n.source {
                meta.push(format!("from {s}"));
            }
            lines.push(Line::styled(meta.join(" · "), t.dimmed()));
            if !n.links.is_empty() {
                lines.push(Line::styled(
                    format!("→ {}", n.links.join(", ")),
                    t.dimmed(),
                ));
            }
            if let Some(why) = why {
                lines.push(Line::styled(
                    format!("why: {}", why.join(", ")),
                    Style::new().fg(t.accent),
                ));
            }
            if let Some(reasons) = self.stale.get(&n.id) {
                for r in reasons {
                    lines.push(Line::styled(format!("⚠ {r}"), Style::new().fg(t.warn)));
                }
            }
            lines.push(Line::raw(""));
            for l in wrap(n.text(), w) {
                let style = if l.trim_start().starts_with("```") || l.starts_with("    ") {
                    Style::new().fg(t.syntax.string)
                } else if l.starts_with('#') {
                    t.text().add_modifier(Modifier::BOLD)
                } else {
                    t.text()
                };
                lines.push(Line::styled(l, style));
            }
            let ph = usize::from(prev_r.height);
            self.preview_scroll = self.preview_scroll.min(lines.len().saturating_sub(ph));
            for (row, l) in lines
                .into_iter()
                .skip(self.preview_scroll)
                .take(ph)
                .enumerate()
            {
                l.render(
                    Rect::new(prev_r.x, prev_r.y + row as u16, prev_r.width, 1),
                    buf,
                );
            }
        }

        let hint = if self.confirm_delete.is_some() {
            Line::styled(
                " Delete this note's file? y yes · any other key no",
                Style::new().fg(t.warn),
            )
        } else if let Some(e) = &self.error {
            Line::styled(format!(" {e}"), Style::new().fg(t.error))
        } else if self.new_title.is_some() {
            Line::styled(
                " e.g. “gotcha: CI cache after a toolchain bump” · enter make · esc cancel",
                t.dimmed(),
            )
        } else {
            match self.tab {
                Tab::Notes => Line::styled(
                    " enter open · ctrl+n new · ctrl+g global↔repo · ctrl+d delete · ctrl+y copy notes for the search · pgup/pgdn preview",
                    t.dimmed(),
                ),
                Tab::Inbox => Line::styled(
                    " ctrl+a approve (repo) · ctrl+g approve (global) · enter open · ctrl+d reject",
                    t.dimmed(),
                ),
            }
        };
        hint.render(Rect::new(area.x, area.bottom() - 1, area.width, 1), buf);
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if self.new_title.is_some() {
            return self.new_key(key);
        }
        if let Some(id) = self.confirm_delete.take() {
            return match key.code {
                KeyCode::Char('y' | 'Y') => Self::request(BrainRequest::Delete { id }),
                _ => PaneOutcome::Consumed,
            };
        }
        self.error = None;
        let m = key.mods;
        let n = self.shown().len();
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                self.tab = match self.tab {
                    Tab::Notes => Tab::Inbox,
                    Tab::Inbox => Tab::Notes,
                };
                self.selected = 0;
                self.preview_scroll = 0;
                return self.search();
            }
            KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                self.preview_scroll = 0;
            }
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(n.saturating_sub(1));
                self.preview_scroll = 0;
            }
            KeyCode::PageUp => self.preview_scroll = self.preview_scroll.saturating_sub(10),
            KeyCode::PageDown => self.preview_scroll += 10,
            KeyCode::Enter => {
                if let Some(note) = self.selected_note() {
                    return Self::request(BrainRequest::Open(note.path));
                }
            }
            KeyCode::Esc => {
                if self.query.is_empty() {
                    return PaneOutcome::Request(Request::Close);
                }
                self.query.clear();
                return self.search();
            }
            KeyCode::Char('n') if m.ctrl => self.new_title = Some(String::new()),
            KeyCode::Char('d') if m.ctrl => {
                self.confirm_delete = self.selected_note().map(|n| n.id);
            }
            KeyCode::Char('a') if m.ctrl && self.tab == Tab::Inbox => {
                if let Some(note) = self.selected_note() {
                    return Self::request(BrainRequest::Move {
                        id: note.id,
                        to: Scope::Repo,
                    });
                }
            }
            KeyCode::Char('g') if m.ctrl => {
                if let Some(note) = self.selected_note() {
                    let to = if note.scope == Scope::Global {
                        Scope::Repo
                    } else {
                        Scope::Global
                    };
                    return Self::request(BrainRequest::Move { id: note.id, to });
                }
            }
            KeyCode::Char('y') if m.ctrl && self.tab == Tab::Notes => {
                if !self.query.trim().is_empty() {
                    return Self::request(BrainRequest::CopyPack(self.query.clone()));
                }
            }
            KeyCode::Backspace => {
                self.query.pop();
                return self.search();
            }
            KeyCode::Char(c) if !m.ctrl && !m.alt && !m.cmd => {
                self.query.push(c);
                return self.search();
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn handle_paste(&mut self, text: &str) -> PaneOutcome {
        let line = text.lines().next().unwrap_or("");
        match self.new_title.as_mut() {
            Some(t) => {
                t.push_str(line);
                PaneOutcome::Consumed
            }
            None => {
                self.query.push_str(line);
                self.search()
            }
        }
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        match mouse.kind {
            MouseKind::Down(MouseButton::Left) => {
                let at = Position::new(mouse.x, mouse.y);
                let Some((_, i)) = self.rows.iter().find(|(r, _)| r.contains(at)) else {
                    return PaneOutcome::Ignored;
                };
                self.selected = *i;
                self.preview_scroll = 0;
                if clicks >= 2
                    && let Some(n) = self.selected_note()
                {
                    return Self::request(BrainRequest::Open(n.path));
                }
            }
            MouseKind::ScrollUp => self.preview_scroll = self.preview_scroll.saturating_sub(3),
            MouseKind::ScrollDown => self.preview_scroll += 3,
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn command(&mut self, cmd: PaneCommand) -> PaneOutcome {
        match cmd {
            PaneCommand::ListNotes => {
                self.tab = Tab::Notes;
                self.selected = 0;
                Self::request(BrainRequest::Refresh)
            }
            _ => PaneOutcome::Ignored,
        }
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::Brain {
                notes,
                stale,
                error,
            } => {
                self.notes = notes;
                self.stale = stale;
                self.error = error;
                if !self.query.trim().is_empty() && self.tab == Tab::Notes {
                    // Notes changed: search again.
                    return Self::request(BrainRequest::Search(self.query.clone()));
                }
            }
            PaneMsg::BrainHits { query, hits } => {
                if query == self.query {
                    self.hits = hits;
                }
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn cursor(&self) -> Option<Position> {
        self.cursor
    }
}

/// The kind and title of `kind: title` (a plain title is a note).
pub fn parse_new(text: &str) -> (Kind, String) {
    match text.split_once(':') {
        Some((k, rest))
            if Kind::ALL
                .iter()
                .any(|x| x.label() == k.trim().to_lowercase()) =>
        {
            (Kind::parse(k), rest.trim().to_string())
        }
        _ => (Kind::Note, text.trim().to_string()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn keys(p: &mut BrainPane, seq: &str) -> Vec<PaneOutcome> {
        Key::parse_seq(seq)
            .unwrap()
            .into_iter()
            .map(|k| p.handle_key(k))
            .collect()
    }

    fn draw(p: &mut BrainPane) -> String {
        let theme = crate::theme::Theme::new(hefest_core::config::ThemeName::Dark, true);
        let glyphs = crate::theme::Glyphs::unicode();
        let state = hefest_tui_state::AppState::new(
            Default::default(),
            hefest_tui_state::keymap::Keymap::defaults(),
        );
        let ctx = RenderCtx {
            focused: true,
            theme: &theme,
            glyphs: &glyphs,
            state: &state,
        };
        let area = Rect::new(0, 0, 110, 16);
        let mut buf = Buffer::empty(area);
        p.render(area, &mut buf, &ctx);
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn note(id: &str, kind: Kind, scope: Scope, title: &str, body: &str) -> Note {
        let mut n = Note::new(id, kind, scope, title, body);
        n.path = format!("/b/{id}.md").into();
        n
    }

    #[test]
    fn searches_previews_and_approves() {
        let mut p = BrainPane::new();
        assert_eq!(
            p.command(PaneCommand::ListNotes),
            BrainPane::request(BrainRequest::Refresh)
        );
        let mut stale = HashMap::new();
        stale.insert(
            "ci".to_string(),
            vec!["ci.yml no longer exists".to_string()],
        );
        p.on_message(PaneMsg::Brain {
            notes: vec![
                note(
                    "ci",
                    Kind::Gotcha,
                    Scope::Repo,
                    "Clear the CI cache",
                    "After a toolchain bump, bump the cache key.",
                ),
                note(
                    "errs",
                    Kind::Convention,
                    Scope::Global,
                    "Errors use thiserror",
                    "In library crates.",
                ),
                note(
                    "prop",
                    Kind::Fact,
                    Scope::Inbox,
                    "Port 8080 is shared",
                    "Tests collide.",
                ),
            ],
            stale,
            error: None,
        });
        assert_eq!(p.title(), "Brain: 1 in the inbox");
        let s = draw(&mut p);
        assert!(s.contains("Notes (2)") && s.contains("Inbox (1)"), "{s}");
        assert!(
            s.contains("gotcha     Clear the CI cache ⚠"),
            "stale first: {s}"
        );
        assert!(s.contains("⚠ ci.yml no longer exists"), "{s}");
        assert!(s.contains("After a toolchain bump"), "{s}");

        let out = keys(&mut p, "e r r");
        assert_eq!(
            out[2],
            BrainPane::request(BrainRequest::Search("err".into()))
        );
        p.on_message(PaneMsg::BrainHits {
            query: "err".into(),
            hits: vec![("errs".into(), vec!["matches “error”".into()])],
        });
        let s = draw(&mut p);
        assert!(s.contains("why: matches “error”"), "{s}");
        assert_eq!(
            keys(&mut p, "enter"),
            vec![BrainPane::request(BrainRequest::Open("/b/errs.md".into()))]
        );
        assert_eq!(
            keys(&mut p, "ctrl+y"),
            vec![BrainPane::request(BrainRequest::CopyPack("err".into()))]
        );

        keys(&mut p, "esc tab");
        assert_eq!(
            keys(&mut p, "ctrl+a"),
            vec![BrainPane::request(BrainRequest::Move {
                id: "prop".into(),
                to: Scope::Repo
            })]
        );
        let out = keys(&mut p, "ctrl+n g o t c h a : space x enter");
        assert_eq!(
            out.last().unwrap(),
            &BrainPane::request(BrainRequest::New("gotcha: x".into()))
        );
        assert_eq!(parse_new("gotcha: x"), (Kind::Gotcha, "x".into()));
        assert_eq!(
            parse_new("plain: title"),
            (Kind::Note, "plain: title".into())
        );
        assert_eq!(wrap("aaa bbb ccc", 8), ["aaa bbb", "ccc"]);
    }
}
