//! Source control: the repository's changes grouped as Conflicts / Staged / Changes /
//! Untracked, a commit message box, and views for branches and stashes.
//!
//! Keys say what they do: `s` stage, `u` unstage, `space` toggles, `d` discard (press
//! twice), `c` commit (`shift+c` amends), `f` fetch, `p` pull, `shift+p` push, `b` branches,
//! `l` history, `enter` shows the diff, `o` opens the file. `tab` cycles the views.

use std::sync::Arc;

use hefest_core::model::git::{Branch, Change, Entry, Stash, Status, Worktree};
use hefest_core::{
    Action, DiffTarget, GitCommand, Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind,
    PromptKind,
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::pane::{GitInfo, GitRequest, Pane, PaneMsg, PaneOutcome, RenderCtx, Request};
use crate::theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Changes,
    Branches,
    Stashes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Conflicts,
    Staged,
    Changes,
    Untracked,
}

impl Section {
    const ALL: [Section; 4] = [
        Section::Conflicts,
        Section::Staged,
        Section::Changes,
        Section::Untracked,
    ];

    fn title(self) -> &'static str {
        match self {
            Section::Conflicts => "Conflicts",
            Section::Staged => "Staged",
            Section::Changes => "Changes",
            Section::Untracked => "Untracked",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Header(Section, usize),
    File(Section, String),
    Note(&'static str),
    Group(&'static str),
    Branch(usize),
    Worktree(usize),
    Stash(usize),
}

/// The commit message being written. `cursor` is a byte offset.
#[derive(Debug, Clone, Default)]
struct Composer {
    text: String,
    cursor: usize,
    amend: bool,
}

impl Composer {
    fn insert(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    fn backspace(&mut self) {
        if let Some((i, _)) = self.text[..self.cursor].char_indices().next_back() {
            self.text.replace_range(i..self.cursor, "");
            self.cursor = i;
        }
    }

    fn left(&mut self) {
        if let Some((i, _)) = self.text[..self.cursor].char_indices().next_back() {
            self.cursor = i;
        }
    }

    fn right(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.cursor += c.len_utf8();
        }
    }

    /// (line, column in chars) of the cursor.
    fn line_col(&self) -> (usize, usize) {
        let before = &self.text[..self.cursor];
        let line = before.matches('\n').count();
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
        (line, col)
    }

    fn vertical(&mut self, down: bool) {
        let (line, col) = self.line_col();
        let lines: Vec<&str> = self.text.split('\n').collect();
        let target = if down {
            if line + 1 >= lines.len() {
                return;
            }
            line + 1
        } else if line == 0 {
            return;
        } else {
            line - 1
        };
        let start: usize = lines[..target].iter().map(|l| l.len() + 1).sum();
        let within: usize = lines[target].chars().take(col).map(char::len_utf8).sum();
        self.cursor = start + within;
    }
}

#[derive(Debug, Default)]
pub struct GitPane {
    info: Option<GitInfo>,
    /// A message arrived (so "no repository" can be told apart from "loading").
    loaded: bool,
    view: Option<View>,
    collapsed: [bool; 4],
    rows: Vec<Row>,
    selected: usize,
    scroll: usize,
    list_area: Rect,
    composer: Option<Composer>,
    /// Typing goes to the commit box.
    composing: bool,
    /// An agent is writing the message: what was in the box when it began.
    writing: Option<String>,
    branches: Vec<Branch>,
    stashes: Vec<Stash>,
    worktrees: Vec<Worktree>,
    /// A destructive request waiting for the same key again.
    confirm: Option<(KeyCode, String, GitRequest)>,
    working: bool,
    cursor: Option<Position>,
}

impl GitPane {
    pub fn new() -> Self {
        Self::default()
    }

    fn view(&self) -> View {
        self.view.unwrap_or(View::Changes)
    }

    fn status(&self) -> Option<&Arc<Status>> {
        self.info.as_ref().map(|i| &i.status)
    }

    fn entries(&self, section: Section) -> Vec<&Entry> {
        let Some(s) = self.status() else {
            return Vec::new();
        };
        match section {
            Section::Conflicts => s.conflicts().collect(),
            Section::Staged => s.staged().collect(),
            Section::Changes => s.unstaged().collect(),
            Section::Untracked => s.untracked().collect(),
        }
    }

    fn rebuild(&mut self) {
        let keep = self.rows.get(self.selected).cloned();
        let mut rows = Vec::new();
        match self.view() {
            View::Changes => {
                if let Some(s) = self.status() {
                    if s.is_clean() {
                        rows.push(Row::Note("No changes. The work tree matches HEAD."));
                    }
                    for section in Section::ALL {
                        let entries = self.entries(section);
                        if entries.is_empty() {
                            continue;
                        }
                        rows.push(Row::Header(section, entries.len()));
                        if !self.collapsed[section.index()] {
                            rows.extend(entries.iter().map(|e| Row::File(section, e.path.clone())));
                        }
                    }
                }
            }
            View::Branches => {
                let (local, remote): (Vec<_>, Vec<_>) =
                    (0..self.branches.len()).partition(|&i| !self.branches[i].remote);
                rows.push(Row::Group("Local branches"));
                if local.is_empty() {
                    rows.push(Row::Note("No branches yet: commit first."));
                }
                rows.extend(local.into_iter().map(Row::Branch));
                if !remote.is_empty() {
                    rows.push(Row::Group("Remote branches"));
                    rows.extend(remote.into_iter().map(Row::Branch));
                }
                if self.worktrees.len() > 1 {
                    rows.push(Row::Group("Worktrees"));
                    rows.extend((0..self.worktrees.len()).map(Row::Worktree));
                }
            }
            View::Stashes => {
                if self.stashes.is_empty() {
                    rows.push(Row::Note("No stashes. n stashes all current changes."));
                }
                rows.extend((0..self.stashes.len()).map(Row::Stash));
            }
        }
        self.rows = rows;
        // Keep the same row selected; else stay near the old position.
        self.selected = keep
            .and_then(|k| self.rows.iter().position(|r| *r == k))
            .unwrap_or(self.selected)
            .min(self.rows.len().saturating_sub(1));
        if !self.selectable(self.selected) {
            self.step(1);
        }
    }

    fn selectable(&self, i: usize) -> bool {
        matches!(
            self.rows.get(i),
            Some(
                Row::Header(..) | Row::File(..) | Row::Branch(_) | Row::Worktree(_) | Row::Stash(_)
            )
        )
    }

    /// Moves the selection by `delta` rows, skipping notes and group titles.
    fn step(&mut self, delta: isize) {
        let n = self.rows.len() as isize;
        if n == 0 {
            return;
        }
        let mut i = self.selected as isize;
        loop {
            let next = i + delta.signum();
            if next < 0 || next >= n {
                break;
            }
            i = next;
            if self.selectable(i as usize) && (i - self.selected as isize).abs() >= delta.abs() {
                break;
            }
        }
        if self.selectable(i as usize) {
            self.selected = i as usize;
        }
    }

    fn set_view(&mut self, view: View) -> PaneOutcome {
        self.view = Some(view);
        self.selected = 0;
        self.scroll = 0;
        self.rebuild();
        if view == View::Changes {
            PaneOutcome::Consumed
        } else {
            PaneOutcome::Request(Request::Git(GitRequest::LoadRefs))
        }
    }

    fn git(&mut self, req: GitRequest) -> PaneOutcome {
        self.working = true;
        PaneOutcome::Request(Request::Git(req))
    }

    /// Asks for the same key again before running a destructive request.
    fn confirm(&mut self, key: KeyCode, question: String, req: GitRequest) -> PaneOutcome {
        self.confirm = Some((key, question, req));
        PaneOutcome::Consumed
    }

    fn section_paths(&self, section: Section) -> Vec<String> {
        self.entries(section)
            .iter()
            .map(|e| e.path.clone())
            .collect()
    }

    fn open_diff(&self, section: Section, path: &str) -> PaneOutcome {
        let target = match section {
            Section::Conflicts => DiffTarget::Conflicts(path.to_string()),
            Section::Staged => DiffTarget::File {
                path: path.to_string(),
                staged: true,
            },
            Section::Changes | Section::Untracked => DiffTarget::File {
                path: path.to_string(),
                staged: false,
            },
        };
        PaneOutcome::Action(Action::OpenDiff(target))
    }

    fn changes_key(&mut self, key: Key) -> PaneOutcome {
        let row = self.rows.get(self.selected).cloned();
        match (key.code, row) {
            (KeyCode::Enter, Some(Row::Header(section, _))) => {
                self.collapsed[section.index()] = !self.collapsed[section.index()];
                self.rebuild();
                PaneOutcome::Consumed
            }
            (KeyCode::Enter, Some(Row::File(section, path))) => self.open_diff(section, &path),
            (KeyCode::Char('o'), Some(Row::File(_, path))) => match &self.info {
                Some(info) => PaneOutcome::Action(Action::OpenFile {
                    path: info.abs(&path),
                    line: None,
                }),
                None => PaneOutcome::Consumed,
            },
            // Stage: a file, or a whole section from its header.
            (KeyCode::Char('s'), Some(Row::File(Section::Conflicts, path))) => self.confirm(
                KeyCode::Char('s'),
                format!("Mark {path} resolved (stage it as it is)? Press s again"),
                GitRequest::Stage(vec![path]),
            ),
            (
                KeyCode::Char('s') | KeyCode::Char(' '),
                Some(Row::File(Section::Changes | Section::Untracked, path)),
            ) => self.git(GitRequest::Stage(vec![path])),
            (KeyCode::Char('s') | KeyCode::Char(' '), Some(Row::Header(s, _)))
                if matches!(s, Section::Changes | Section::Untracked) =>
            {
                let paths = self.section_paths(s);
                self.git(GitRequest::Stage(paths))
            }
            (KeyCode::Char('u') | KeyCode::Char(' '), Some(Row::File(Section::Staged, path))) => {
                self.git(GitRequest::Unstage(vec![path]))
            }
            (KeyCode::Char('u') | KeyCode::Char(' '), Some(Row::Header(Section::Staged, _))) => {
                self.git(GitRequest::UnstageAll)
            }
            (KeyCode::Char('d'), Some(Row::File(s, path)))
                if matches!(s, Section::Changes | Section::Untracked) =>
            {
                let what = if s == Section::Untracked {
                    format!("Delete untracked {path}?")
                } else {
                    format!("Discard changes to {path}?")
                };
                self.confirm(
                    KeyCode::Char('d'),
                    format!("{what} Press d again"),
                    GitRequest::Discard(vec![path]),
                )
            }
            (KeyCode::Char('d'), Some(Row::Header(s, n)))
                if matches!(s, Section::Changes | Section::Untracked) =>
            {
                let what = if s == Section::Untracked {
                    format!("Delete {n} untracked file(s)?")
                } else {
                    format!("Discard changes to {n} file(s)?")
                };
                let paths = self.section_paths(s);
                self.confirm(
                    KeyCode::Char('d'),
                    format!("{what} Press d again"),
                    GitRequest::Discard(paths),
                )
            }
            (KeyCode::Char('a'), _) => self.git(GitRequest::StageAll),
            (KeyCode::Char('c'), _) => {
                let draft = self
                    .composer
                    .take()
                    .filter(|c| !c.amend)
                    .unwrap_or_default();
                self.composer = Some(draft);
                self.composing = true;
                PaneOutcome::Consumed
            }
            (KeyCode::Char('w'), _) => self.write_message(),
            (KeyCode::Char('C'), _) => {
                PaneOutcome::Request(Request::Git(GitRequest::LoadHeadMessage))
            }
            _ => PaneOutcome::Ignored,
        }
    }

    fn branches_key(&mut self, key: Key) -> PaneOutcome {
        match (key.code, self.rows.get(self.selected).cloned()) {
            (KeyCode::Enter, Some(Row::Branch(i))) => {
                let b = &self.branches[i];
                if b.head {
                    return PaneOutcome::Consumed;
                }
                let req = GitRequest::Switch {
                    name: b.name.clone(),
                    remote: b.remote,
                };
                self.git(req)
            }
            (KeyCode::Enter, Some(Row::Worktree(i))) => {
                PaneOutcome::Action(Action::OpenWorkspace(self.worktrees[i].path.clone()))
            }
            (KeyCode::Char('n'), _) => PaneOutcome::Action(Action::OpenPrompt {
                kind: PromptKind::NewBranch,
                text: String::new(),
            }),
            (KeyCode::Char(c @ ('d' | 'D')), Some(Row::Branch(i))) if !self.branches[i].remote => {
                let name = self.branches[i].name.clone();
                let force = c == 'D';
                let q = if force {
                    format!("Delete {name} even if it is not merged? Press D again")
                } else {
                    format!("Delete branch {name}? Press d again")
                };
                self.confirm(
                    KeyCode::Char(c),
                    q,
                    GitRequest::DeleteBranch { name, force },
                )
            }
            _ => PaneOutcome::Ignored,
        }
    }

    fn stashes_key(&mut self, key: Key) -> PaneOutcome {
        let stash = match self.rows.get(self.selected) {
            Some(Row::Stash(i)) => self.stashes.get(*i).map(|s| s.name.clone()),
            _ => None,
        };
        match (key.code, stash) {
            (KeyCode::Enter | KeyCode::Char('p'), Some(name)) => {
                self.git(GitRequest::StashPop(name))
            }
            (KeyCode::Char('a'), Some(name)) => self.git(GitRequest::StashApply(name)),
            (KeyCode::Char('d'), Some(name)) => self.confirm(
                KeyCode::Char('d'),
                format!("Drop {name}? Its changes are lost. Press d again"),
                GitRequest::StashDrop(name),
            ),
            (KeyCode::Char('n'), _) => PaneOutcome::Action(Action::Git(GitCommand::Stash)),
            _ => PaneOutcome::Ignored,
        }
    }

    fn composer_key(&mut self, key: Key) -> PaneOutcome {
        let Some(c) = self.composer.as_mut() else {
            self.composing = false;
            return PaneOutcome::Ignored;
        };
        let m = key.mods;
        match key.code {
            KeyCode::Esc => self.composing = false,
            // ctrl+s / cmd+s "saves" the message as a commit; ctrl+enter where terminals
            // can tell it from enter.
            KeyCode::Char('s') if m.ctrl || m.cmd => return self.commit(),
            KeyCode::Enter if m.ctrl || m.cmd || m.alt => return self.commit(),
            KeyCode::Char('w') if m.alt => return self.write_message(),
            KeyCode::Enter => c.insert("\n"),
            KeyCode::Backspace => c.backspace(),
            KeyCode::Left => c.left(),
            KeyCode::Right => c.right(),
            KeyCode::Up => c.vertical(false),
            KeyCode::Down => c.vertical(true),
            KeyCode::Home => {
                let (_, col) = c.line_col();
                for _ in 0..col {
                    c.left();
                }
            }
            KeyCode::End => {
                while c.text[c.cursor..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch != '\n')
                {
                    c.right();
                }
            }
            KeyCode::Tab => c.insert("    "),
            KeyCode::Char(ch) if !m.ctrl && !m.alt && !m.cmd => {
                let mut buf = [0u8; 4];
                c.insert(ch.encode_utf8(&mut buf));
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    /// Has an agent write the message into the box, or stops the one that does.
    fn write_message(&mut self) -> PaneOutcome {
        if self.writing.take().is_some() {
            return PaneOutcome::Request(Request::Git(GitRequest::StopWriting));
        }
        self.view = Some(View::Changes);
        self.composing = true;
        let c = self.composer.get_or_insert_default();
        let (amend, note) = (c.amend, c.text.clone());
        self.writing = Some(note.clone());
        PaneOutcome::Request(Request::Git(GitRequest::WriteMessage { amend, note }))
    }

    fn written(&mut self, message: Option<String>) -> PaneOutcome {
        let was = self.writing.take();
        let (Some(was), Some(text), Some(c)) = (was, message, self.composer.as_mut()) else {
            return PaneOutcome::Consumed;
        };
        if c.text != was {
            return PaneOutcome::Action(Action::SetStatus {
                text: "Kept what you wrote meanwhile; the agent's message is dropped".into(),
                level: hefest_core::StatusLevel::Info,
            });
        }
        // At the start, where the summary is seen.
        c.cursor = 0;
        c.text = text;
        PaneOutcome::Consumed
    }

    fn commit(&mut self) -> PaneOutcome {
        let Some(c) = &self.composer else {
            return PaneOutcome::Consumed;
        };
        let message = c.text.trim().to_string();
        if message.is_empty() {
            return PaneOutcome::Action(Action::SetStatus {
                text: "Write a commit message first".into(),
                level: hefest_core::StatusLevel::Warn,
            });
        }
        let staged = self.status().is_some_and(|s| s.staged().next().is_some());
        if !staged && !c.amend {
            return PaneOutcome::Action(Action::SetStatus {
                text: "Nothing staged: s stages a file, a stages everything".into(),
                level: hefest_core::StatusLevel::Warn,
            });
        }
        let amend = c.amend;
        self.git(GitRequest::Commit { message, amend })
    }

    fn render_composer(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) -> u16 {
        let t = ctx.theme;
        let Some(c) = &self.composer else { return 0 };
        let lines: Vec<&str> = c.text.split('\n').collect();
        let rows = (lines.len() as u16).clamp(1, 6);
        let height = rows + 1;
        if area.height < height + 2 {
            return 0;
        }
        let title = if c.amend {
            "Amend message"
        } else {
            "Commit message"
        };
        let key = if ctx.state.keymap.primary_cmd() {
            "cmd+s"
        } else {
            "ctrl+s"
        };
        let style = if self.composing {
            t.heading()
        } else {
            t.dimmed()
        };
        Line::from(vec![
            Span::styled(title, style),
            Span::styled(
                if self.writing.is_some() {
                    format!("  an agent is writing… {} alt+w stop", ctx.glyphs.dot)
                } else {
                    let dot = ctx.glyphs.dot;
                    format!("  {key} commit {dot} alt+w write it for me {dot} esc leave")
                },
                t.dimmed(),
            ),
        ])
        .render(Rect::new(area.x, area.y, area.width, 1), buf);
        let (cur_line, cur_col) = c.line_col();
        let first = cur_line.saturating_sub(usize::from(rows) - 1);
        let bg = Style::new().bg(t.selection_bg).fg(t.fg);
        for (i, line) in lines.iter().enumerate().skip(first).take(usize::from(rows)) {
            let y = area.y + 1 + (i - first) as u16;
            let r = Rect::new(area.x, y, area.width, 1);
            buf.set_style(r, bg);
            // The first line is the summary: warn past 72 columns, like git tooling does.
            let style = if i == 0 && line.chars().count() > 72 {
                bg.fg(t.warn)
            } else {
                bg
            };
            Line::styled(format!(" {line}"), style).render(r, buf);
        }
        if self.composing && ctx.focused {
            let x = area.x + 1 + cur_col as u16;
            let y = area.y + 1 + (cur_line - first) as u16;
            self.cursor = Some(Position::new(x.min(area.right().saturating_sub(1)), y));
        }
        height + 1
    }

    fn header(&self, ctx: &RenderCtx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let g = ctx.glyphs;
        let Some(s) = self.status() else {
            return Line::default();
        };
        let mut spans = vec![Span::styled(
            format!("{}{}", g.branch, s.head.label()),
            t.heading(),
        )];
        if s.ahead > 0 {
            spans.push(Span::styled(
                format!(" {}{}", g.ahead, s.ahead),
                Style::new().fg(t.added),
            ));
        }
        if s.behind > 0 {
            spans.push(Span::styled(
                format!(" {}{}", g.behind, s.behind),
                Style::new().fg(t.warn),
            ));
        }
        if s.upstream.is_none() && matches!(s.head, hefest_core::model::git::Head::Branch(_)) {
            spans.push(Span::styled(" (not published)", t.dimmed()));
        }
        if let Some(op) = s.operation {
            spans.push(Span::styled(
                format!("  {}", op.label()),
                Style::new().fg(t.warn),
            ));
        }
        let tabs = [
            (View::Changes, "changes"),
            (View::Branches, "branches"),
            (View::Stashes, "stashes"),
        ];
        spans.push(Span::raw("  "));
        for (v, name) in tabs {
            let style = if v == self.view() {
                Style::new()
                    .fg(t.fg)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                t.dimmed()
            };
            spans.push(Span::styled(name, style));
            spans.push(Span::raw(" "));
        }
        Line::from(spans)
    }

    fn hints(&self) -> &'static str {
        match (self.view(), self.rows.get(self.selected)) {
            (
                View::Changes,
                Some(Row::File(Section::Staged, _) | Row::Header(Section::Staged, _)),
            ) => {
                "u unstage · enter diff · o open · c commit · w write the message · shift+p push · tab views"
            }
            (View::Changes, Some(Row::File(Section::Conflicts, _))) => {
                "enter resolve · o open · s mark resolved · tab views"
            }
            (View::Changes, _) => {
                "s stage · d discard · enter diff · a stage all · c commit · w write the message · f fetch · p pull · shift+p push · l history · tab views"
            }
            (View::Branches, _) => "enter switch · n new · d delete · shift+d force · tab views",
            (View::Stashes, _) => "enter pop · a apply · d drop · n new stash · tab views",
        }
    }

    fn render_row(
        &self,
        row: &Row,
        selected: bool,
        r: Rect,
        buf: &mut Buffer,
        ctx: &RenderCtx<'_>,
    ) {
        let t = ctx.theme;
        let g = ctx.glyphs;
        let base = if selected && ctx.focused && !self.composing {
            Style::new().bg(t.selection_bg).fg(t.fg)
        } else {
            t.text()
        };
        buf.set_style(r, base);
        let line = match row {
            Row::Header(section, n) => {
                let arrow = if self.collapsed[section.index()] {
                    g.collapsed
                } else {
                    g.expanded
                };
                let color = match section {
                    Section::Conflicts => t.error,
                    _ => t.accent,
                };
                Line::from(vec![
                    Span::styled(
                        format!("{arrow} {}", section.title()),
                        base.fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!(" {n}"), base.fg(t.dim)),
                ])
            }
            Row::File(section, path) => {
                let entry = self
                    .status()
                    .and_then(|s| s.entries.iter().find(|e| &e.path == path));
                let change = entry.and_then(|e| match section {
                    Section::Staged => e.staged.clone(),
                    Section::Conflicts => None,
                    _ => e.unstaged.clone(),
                });
                let (letter, color) = match (&change, section) {
                    (_, Section::Conflicts) => ('!', t.error),
                    (Some(Change::Untracked), _) => ('?', t.added),
                    (Some(Change::Added), _) => ('A', t.added),
                    (Some(Change::Deleted), _) => ('D', t.removed),
                    (Some(c), _) => (c.letter(), t.modified),
                    (None, _) => (' ', t.dim),
                };
                let (dir, name) = match path.rsplit_once('/') {
                    Some((d, n)) => (format!("{d}/"), n.to_string()),
                    None => (String::new(), path.clone()),
                };
                let mut spans = vec![
                    Span::styled(
                        format!("  {letter} "),
                        base.fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(name, base),
                    Span::styled(format!("  {dir}"), base.fg(t.dim)),
                ];
                if let Some(Change::Renamed { from }) = &change {
                    spans.push(Span::styled(format!(" ← {from}"), base.fg(t.dim)));
                }
                Line::from(spans)
            }
            Row::Note(text) => Line::styled(format!(" {text}"), t.dimmed()),
            Row::Group(text) => Line::styled(
                format!(" {text}"),
                base.fg(t.accent).add_modifier(Modifier::BOLD),
            ),
            Row::Branch(i) => {
                let b = &self.branches[*i];
                let mark = if b.head { "● " } else { "  " };
                let mut spans = vec![
                    Span::styled(format!(" {mark}"), base.fg(t.added)),
                    Span::styled(
                        b.name.clone(),
                        if b.head {
                            base.add_modifier(Modifier::BOLD)
                        } else {
                            base
                        },
                    ),
                ];
                if b.ahead > 0 {
                    spans.push(Span::styled(
                        format!(" {}{}", g.ahead, b.ahead),
                        base.fg(t.added),
                    ));
                }
                if b.behind > 0 {
                    spans.push(Span::styled(
                        format!(" {}{}", g.behind, b.behind),
                        base.fg(t.warn),
                    ));
                }
                if b.gone {
                    spans.push(Span::styled(" (upstream gone)", base.fg(t.warn)));
                }
                spans.push(Span::styled(
                    format!("  {} {}", ago(b.time), b.summary),
                    base.fg(t.dim),
                ));
                Line::from(spans)
            }
            Row::Worktree(i) => {
                let w = &self.worktrees[*i];
                let branch = w.branch.clone().unwrap_or_else(|| {
                    format!("detached {}", hefest_core::model::git::short(&w.head))
                });
                Line::from(vec![
                    Span::styled(format!("   {branch}"), base),
                    Span::styled(format!("  {}", w.path.display()), base.fg(t.dim)),
                ])
            }
            Row::Stash(i) => {
                let s = &self.stashes[*i];
                Line::from(vec![
                    Span::styled(format!(" {}", s.name), base.fg(t.accent)),
                    Span::styled(format!("  {}", s.message), base),
                    Span::styled(format!("  {}", ago(s.time)), base.fg(t.dim)),
                ])
            }
        };
        line.render(r, buf);
    }
}

/// "3m", "5h", "2d", "4w", "8mo", "2y" since `time` (seconds since the epoch).
pub(crate) fn ago(time: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let s = (now - time).max(0);
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        86_400..604_800 => format!("{}d", s / 86_400),
        604_800..2_592_000 => format!("{}w", s / 604_800),
        2_592_000..31_536_000 => format!("{}mo", s / 2_592_000),
        _ => format!("{}y", s / 31_536_000),
    }
}

/// A one-row style for a hint/confirmation line.
fn hint_line(text: &str, t: &Theme, warn: bool) -> Line<'static> {
    let style = if warn {
        Style::new().fg(t.warn)
    } else {
        t.dimmed()
    };
    Line::styled(format!(" {text}"), style)
}

impl Pane for GitPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Git
    }

    fn title(&self) -> String {
        match self.status() {
            // Short: it lives in a narrow sidebar.
            Some(s) if !s.is_clean() => format!("Git ({})", s.entries.len()),
            _ => "Git".to_string(),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        self.cursor = None;
        if area.height == 0 {
            return;
        }
        if self.info.is_none() {
            let lines = if self.loaded {
                vec![
                    Line::styled(" Not a git repository.", t.text()),
                    Line::raw(""),
                    Line::styled(" Git: clone repository… (palette) clones one,", t.dimmed()),
                    Line::styled(" Open folder… opens another folder.", t.dimmed()),
                ]
            } else {
                vec![Line::styled(
                    format!(" Reading status{}", ctx.glyphs.ellipsis),
                    t.dimmed(),
                )]
            };
            for (i, l) in lines.into_iter().enumerate().take(usize::from(area.height)) {
                l.render(Rect::new(area.x, area.y + i as u16, area.width, 1), buf);
            }
            return;
        }
        let mut y = area.y;
        self.header(ctx)
            .render(Rect::new(area.x, y, area.width, 1), buf);
        y += 1;
        let remaining = Rect::new(area.x, y, area.width, area.bottom().saturating_sub(y));
        y += self.render_composer(remaining, buf, ctx);
        let footer = 1u16;
        let list_h = area.bottom().saturating_sub(y).saturating_sub(footer);
        let list = Rect::new(area.x, y, area.width, list_h);
        self.list_area = list;
        let h = usize::from(list_h).max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + h {
            self.scroll = self.selected + 1 - h;
        }
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(h));
        for (i, row) in self.rows.iter().enumerate().skip(self.scroll).take(h) {
            let r = Rect::new(list.x, list.y + (i - self.scroll) as u16, list.width, 1);
            self.render_row(row, i == self.selected, r, buf, ctx);
        }
        if list_h > 0 && area.height > 2 {
            let fy = area.bottom() - 1;
            let line = match (&self.confirm, self.working) {
                (Some((_, q, _)), _) => hint_line(q, t, true),
                (None, true) => hint_line(&format!("Working{}", ctx.glyphs.ellipsis), t, false),
                (None, false) => hint_line(self.hints(), t, false),
            };
            line.render(Rect::new(area.x, fy, area.width, 1), buf);
        }
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if let Some((confirm_key, _, req)) = self.confirm.take() {
            if key.code == confirm_key && !key.mods.ctrl && !key.mods.cmd {
                return self.git(req);
            }
            if key.code == KeyCode::Esc {
                return PaneOutcome::Consumed; // just cancels the question
            }
        }
        if self.composing {
            return self.composer_key(key);
        }
        if key.mods.ctrl || key.mods.cmd || key.mods.alt {
            return PaneOutcome::Ignored;
        }
        if self.info.is_none() {
            return match key.code {
                KeyCode::Esc => PaneOutcome::Request(Request::Close),
                _ => PaneOutcome::Ignored,
            };
        }
        let page = usize::from(self.list_area.height).max(1) as isize;
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::PageDown => self.step(page),
            KeyCode::PageUp => self.step(-page),
            KeyCode::Home | KeyCode::Char('g') => {
                self.selected = 0;
                if !self.selectable(0) {
                    self.step(1);
                }
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.selected = self.rows.len().saturating_sub(1);
            }
            KeyCode::Tab => {
                let next = match self.view() {
                    View::Changes => View::Branches,
                    View::Branches => View::Stashes,
                    View::Stashes => View::Changes,
                };
                return self.set_view(next);
            }
            KeyCode::BackTab => {
                let prev = match self.view() {
                    View::Changes => View::Stashes,
                    View::Branches => View::Changes,
                    View::Stashes => View::Branches,
                };
                return self.set_view(prev);
            }
            KeyCode::Esc if self.view() != View::Changes => return self.set_view(View::Changes),
            KeyCode::Esc => return PaneOutcome::Request(Request::Close),
            KeyCode::Char('b') => return self.set_view(View::Branches),
            KeyCode::Char('l') => return PaneOutcome::Action(Action::OpenLog),
            KeyCode::Char('f') => return self.git(GitRequest::Command(GitCommand::Fetch)),
            KeyCode::Char('p') if self.view() != View::Stashes => {
                return self.git(GitRequest::Command(GitCommand::Pull));
            }
            KeyCode::Char('P') => return self.git(GitRequest::Command(GitCommand::Push)),
            KeyCode::Char('r') => {
                return PaneOutcome::Request(Request::Git(GitRequest::Command(
                    GitCommand::Refresh,
                )));
            }
            _ => {
                return match self.view() {
                    View::Changes => self.changes_key(key),
                    View::Branches => self.branches_key(key),
                    View::Stashes => self.stashes_key(key),
                };
            }
        }
        PaneOutcome::Consumed
    }

    fn handle_paste(&mut self, text: &str) -> PaneOutcome {
        match (&mut self.composer, self.composing) {
            (Some(c), true) => {
                c.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
                PaneOutcome::Consumed
            }
            _ => PaneOutcome::Ignored,
        }
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        match mouse.kind {
            MouseKind::ScrollDown => self.step(3),
            MouseKind::ScrollUp => self.step(-3),
            MouseKind::Down(MouseButton::Left)
                if self.list_area.contains((mouse.x, mouse.y).into()) =>
            {
                let i = self.scroll + usize::from(mouse.y - self.list_area.y);
                if self.selectable(i) {
                    self.selected = i;
                    self.composing = false;
                    if clicks >= 2 {
                        return self.handle_key(Key::plain(KeyCode::Enter));
                    }
                }
            }
            MouseKind::Down(MouseButton::Left) if self.composer.is_some() => {
                self.composing = true;
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::GitStatus(info) => {
                self.loaded = true;
                self.info = info;
                self.rebuild();
            }
            PaneMsg::GitRefs {
                branches,
                stashes,
                worktrees,
            } => {
                self.branches = branches;
                self.stashes = stashes;
                self.worktrees = worktrees;
                self.rebuild();
            }
            PaneMsg::GitCompose { amend, message } => {
                let keep = self
                    .composer
                    .take()
                    .filter(|c| c.amend == amend && !c.text.is_empty());
                self.composer = Some(keep.unwrap_or(Composer {
                    cursor: message.len(),
                    text: message,
                    amend,
                }));
                self.composing = true;
                self.view = Some(View::Changes);
                self.rebuild();
            }
            PaneMsg::GitShowBranches => return self.set_view(View::Branches),
            PaneMsg::GitWrite => return self.write_message(),
            PaneMsg::GitWritten(message) => return self.written(message),
            PaneMsg::GitDone => self.working = false,
            PaneMsg::GitCommitted => {
                self.working = false;
                self.composer = None;
                self.composing = false;
                if self.writing.take().is_some() {
                    return PaneOutcome::Request(Request::Git(GitRequest::StopWriting));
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

#[cfg(test)]
mod tests {
    use super::*;
    use hefest_core::model::git::{Entry, Head};
    use std::path::PathBuf;

    fn status(entries: Vec<Entry>) -> PaneMsg {
        PaneMsg::GitStatus(Some(GitInfo {
            workdir: PathBuf::from("/repo"),
            status: Arc::new(Status {
                head: Head::Branch("main".into()),
                upstream: Some("origin/main".into()),
                ahead: 1,
                behind: 0,
                operation: None,
                entries,
            }),
        }))
    }

    fn e(path: &str, staged: Option<Change>, unstaged: Option<Change>) -> Entry {
        Entry {
            path: path.into(),
            staged,
            unstaged,
            conflict: false,
        }
    }

    fn key(p: &mut GitPane, k: &str) -> PaneOutcome {
        let mut last = PaneOutcome::Ignored;
        for k in Key::parse_seq(k).unwrap() {
            last = p.handle_key(k);
        }
        last
    }

    #[test]
    fn keys_map_to_requests() {
        let mut p = GitPane::new();
        p.on_message(status(vec![
            e("a.rs", Some(Change::Modified), None),
            e("b.rs", None, Some(Change::Modified)),
            e("new.txt", None, Some(Change::Untracked)),
        ]));
        key(&mut p, "j"); // a.rs (staged)
        assert_eq!(
            key(&mut p, "u"),
            PaneOutcome::Request(Request::Git(GitRequest::Unstage(vec!["a.rs".into()])))
        );
        key(&mut p, "j j"); // Changes header, b.rs
        assert_eq!(
            key(&mut p, "space"),
            PaneOutcome::Request(Request::Git(GitRequest::Stage(vec!["b.rs".into()])))
        );
        assert_eq!(
            key(&mut p, "enter"),
            PaneOutcome::Action(Action::OpenDiff(DiffTarget::File {
                path: "b.rs".into(),
                staged: false
            }))
        );
        // Discard needs the key twice.
        assert_eq!(key(&mut p, "d"), PaneOutcome::Consumed);
        assert_eq!(
            key(&mut p, "d"),
            PaneOutcome::Request(Request::Git(GitRequest::Discard(vec!["b.rs".into()])))
        );
        // Another key cancels the question.
        key(&mut p, "d");
        key(&mut p, "k");
        assert!(p.confirm.is_none());
        // Header of Untracked stages the whole section.
        key(&mut p, "G k");
        assert_eq!(p.rows[p.selected], Row::Header(Section::Untracked, 1));
        assert_eq!(
            key(&mut p, "s"),
            PaneOutcome::Request(Request::Git(GitRequest::Stage(vec!["new.txt".into()])))
        );
    }

    #[test]
    fn an_agent_writes_into_the_box() {
        let mut p = GitPane::new();
        p.on_message(status(vec![e("a.rs", Some(Change::Added), None)]));
        let ask = |note: &str| {
            PaneOutcome::Request(Request::Git(GitRequest::WriteMessage {
                amend: false,
                note: note.into(),
            }))
        };
        assert_eq!(p.handle_key(Key::char('w')), ask(""));
        p.on_message(PaneMsg::GitWritten(Some("Add a".into())));
        assert_eq!(p.composer.as_ref().unwrap().text, "Add a");
        // What is there already is a note for the agent, and typing meanwhile wins.
        let again = || Key::new(KeyCode::Char('w'), hefest_core::Mods::ALT);
        assert_eq!(p.handle_key(again()), ask("Add a"));
        p.handle_key(Key::char('!'));
        p.on_message(PaneMsg::GitWritten(Some("Other".into())));
        assert_eq!(p.composer.as_ref().unwrap().text, "!Add a");
        // The same key stops it, and what still comes is not taken.
        p.handle_key(again());
        let stop = PaneOutcome::Request(Request::Git(GitRequest::StopWriting));
        assert_eq!(p.handle_key(again()), stop);
        p.on_message(PaneMsg::GitWritten(Some("Late".into())));
        assert_eq!(p.composer.as_ref().unwrap().text, "!Add a");
    }

    #[test]
    fn composer_commits_with_ctrl_s() {
        let mut p = GitPane::new();
        p.on_message(status(vec![e("a.rs", Some(Change::Added), None)]));
        key(&mut p, "c");
        assert!(p.composing);
        for c in "Fix it".chars() {
            p.handle_key(Key::char(c));
        }
        p.handle_key(Key::plain(KeyCode::Enter));
        p.handle_paste("Body\r\nline");
        assert_eq!(p.composer.as_ref().unwrap().text, "Fix it\nBody\nline");
        let out = key(&mut p, "ctrl+s");
        assert_eq!(
            out,
            PaneOutcome::Request(Request::Git(GitRequest::Commit {
                message: "Fix it\nBody\nline".into(),
                amend: false
            }))
        );
        key(&mut p, "esc");
        assert!(!p.composing);
    }

    #[test]
    fn composer_cursor_moves_by_line() {
        let mut c = Composer {
            text: "abc\nde".into(),
            cursor: 6,
            amend: false,
        };
        c.vertical(false);
        assert_eq!(c.line_col(), (0, 2));
        c.vertical(true);
        assert_eq!(c.line_col(), (1, 2));
        c.left();
        c.backspace();
        assert_eq!(c.text, "abc\ne");
    }

    #[test]
    fn ago_formats() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert_eq!(ago(now), "now");
        assert_eq!(ago(now - 7200), "2h");
        assert_eq!(ago(now - 3 * 86_400), "3d");
    }
}
