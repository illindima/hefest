//! "Find in Files": a popup in the style of JetBrains IDEs. A query with match case, whole
//! word and regex toggles, a file mask, a project / this file scope, a live list of matching
//! lines and a syntax-highlighted preview of the selected match. The app runs the searches
//! and loads previews; this type only holds and draws the state.

use std::path::PathBuf;

use hefest_core::model::files::Places;
use hefest_core::model::find::{Hit, SearchQuery, SearchStats};
use hefest_core::{FindRequest, FindScope, Key, KeyCode, Mouse, MouseButton, MouseKind};
use hefest_editor::syntax::Span as HlSpan;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Widget};

use crate::theme::{Glyphs, Theme};

/// A search the popup wants run; results come back tagged with `generation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindSearch {
    pub generation: u64,
    pub query: SearchQuery,
    pub scope: FindScope,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindOutcome {
    Continue,
    Close,
    /// Open a file at a 0-based line and char column.
    Open {
        path: PathBuf,
        line: usize,
        col: usize,
    },
    Search(FindSearch),
    /// Keep the results in the Find tool window and close the popup.
    Pin,
}

/// The text of the file being previewed, with its syntax highlighting.
#[derive(Debug)]
struct Preview {
    path: PathBuf,
    text: String,
    line_starts: Vec<usize>,
    spans: Vec<HlSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Query,
    Mask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Case,
    Word,
    Regex,
    Project,
    /// One of the open folders.
    Folder(usize),
    File,
    Query,
    Mask,
    Row(usize),
    PreviewLine(usize),
}

#[derive(Debug)]
pub struct FindPopup {
    places: Places,
    /// The file the popup was opened from (the "This file" scope).
    file: Option<PathBuf>,
    title: Option<String>,
    query: String,
    mask: String,
    case: bool,
    word: bool,
    regex: bool,
    in_file: bool,
    /// Only in this one of several folders.
    folder: Option<String>,
    /// A fixed list to choose from (several definitions): no editing, no re-search.
    fixed: bool,
    field: Field,
    hits: Vec<Hit>,
    files: usize,
    generation: u64,
    running: bool,
    stats: Option<SearchStats>,
    error: Option<String>,
    selected: usize,
    scroll: usize,
    list_rows: usize,
    preview: Option<Preview>,
    /// The file last asked for (so it is asked for once).
    preview_asked: Option<PathBuf>,
    /// Lines the preview is scrolled by, relative to centering the match.
    preview_offset: isize,
    // From the last render, for the mouse.
    popup: Rect,
    list: Rect,
    targets: Vec<(Rect, Target)>,
}

impl FindPopup {
    /// `file` is the focused editor's file, offered as the "This file" scope.
    pub fn new(req: FindRequest, places: Places, file: Option<PathBuf>) -> Self {
        let (in_file, file) = match req.scope {
            FindScope::File(p) => (true, Some(p)),
            FindScope::Project => (false, file),
        };
        Self {
            places,
            file,
            title: req.title,
            query: req.query,
            mask: String::new(),
            case: req.case_sensitive == Some(true),
            word: req.whole_word,
            regex: req.regex,
            in_file,
            folder: None,
            fixed: false,
            field: Field::Query,
            hits: Vec::new(),
            files: 0,
            generation: 0,
            running: false,
            stats: None,
            error: None,
            selected: 0,
            scroll: 0,
            list_rows: 10,
            preview: None,
            preview_asked: None,
            preview_offset: 0,
            popup: Rect::default(),
            list: Rect::default(),
            targets: Vec::new(),
        }
    }

    pub fn query(&self) -> SearchQuery {
        SearchQuery {
            pattern: self.query.clone(),
            regex: self.regex,
            case_sensitive: self.case.then_some(true),
            whole_word: self.word,
            mask: if self.in_file {
                String::new()
            } else {
                self.mask.clone()
            },
            folders: self.folder.iter().cloned().collect(),
        }
    }

    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Whether the selected match's file is shown in the preview.
    pub fn has_preview(&self) -> bool {
        self.hits
            .get(self.selected)
            .is_some_and(|h| self.preview.as_ref().is_some_and(|p| p.path == self.abs(h)))
    }

    pub fn scope(&self) -> FindScope {
        match (&self.file, self.in_file) {
            (Some(f), true) => FindScope::File(f.clone()),
            _ => FindScope::Project,
        }
    }

    /// Starts (or restarts) the search for the current query.
    pub fn start(&mut self) -> FindOutcome {
        self.generation += 1;
        self.hits.clear();
        self.files = 0;
        self.selected = 0;
        self.scroll = 0;
        self.stats = None;
        self.error = None;
        if self.query.is_empty() {
            self.running = false;
            return FindOutcome::Continue;
        }
        self.running = true;
        FindOutcome::Search(FindSearch {
            generation: self.generation,
            query: self.query(),
            scope: self.scope(),
        })
    }

    pub fn on_hits(&mut self, generation: u64, batch: Vec<Hit>) {
        if generation != self.generation {
            return;
        }
        let keep = self
            .hits
            .get(self.selected)
            .map(|h| (h.rel.clone(), h.line));
        for hit in batch {
            let at = self
                .hits
                .partition_point(|h| (&h.rel, h.line) < (&hit.rel, hit.line));
            let new_file = !(at > 0 && self.hits[at - 1].rel == hit.rel
                || self.hits.get(at).is_some_and(|h| h.rel == hit.rel));
            self.files += usize::from(new_file);
            self.hits.insert(at, hit);
        }
        // The first result stays selected until the user moves; then the selection
        // follows its hit as earlier results arrive.
        if self.selected > 0
            && let Some(key) = keep
        {
            self.selected = self
                .hits
                .partition_point(|h| (&h.rel, h.line) < (&key.0, key.1));
        }
    }

    pub fn on_done(&mut self, generation: u64, result: Result<SearchStats, String>) {
        if generation != self.generation {
            return;
        }
        self.running = false;
        match result {
            Ok(stats) => self.stats = Some(stats),
            Err(e) => self.error = Some(e),
        }
    }

    /// The path of a hit.
    fn abs(&self, hit: &Hit) -> PathBuf {
        match (&self.file, self.in_file) {
            (Some(f), true) => f.clone(),
            _ => self.places.abs(&hit.rel),
        }
    }

    /// A file whose text the preview needs, once per file; answer with [`Self::set_preview`].
    pub fn wants_preview(&mut self) -> Option<PathBuf> {
        let path = self.abs(self.hits.get(self.selected)?);
        if self.preview_asked.as_ref() == Some(&path) {
            return None;
        }
        self.preview_asked = Some(path.clone());
        Some(path)
    }

    pub fn set_preview(&mut self, path: PathBuf, text: String, spans: Vec<HlSpan>) {
        if self.preview_asked.as_ref() != Some(&path) {
            return;
        }
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        self.preview = Some(Preview {
            path,
            text,
            line_starts,
            spans,
        });
    }

    fn select(&mut self, i: usize) {
        let last = self.hits.len().saturating_sub(1);
        let i = i.min(last);
        if i != self.selected {
            self.preview_offset = 0;
        }
        self.selected = i;
    }

    fn open_selected(&self) -> FindOutcome {
        match self.hits.get(self.selected) {
            Some(hit) => FindOutcome::Open {
                path: self.abs(hit),
                line: hit.line.saturating_sub(1),
                col: hit.col,
            },
            None => FindOutcome::Continue,
        }
    }

    fn field_mut(&mut self) -> &mut String {
        match self.field {
            Field::Query => &mut self.query,
            Field::Mask => &mut self.mask,
        }
    }

    fn toggle_scope(&mut self, in_file: bool) -> FindOutcome {
        if in_file && self.file.is_none() || in_file == self.in_file {
            return FindOutcome::Continue;
        }
        self.in_file = in_file;
        self.start()
    }

    /// Looks in one of the folders alone, or in all of them.
    fn look_in(&mut self, folder: Option<String>) -> FindOutcome {
        if !self.in_file && self.folder == folder {
            return FindOutcome::Continue;
        }
        (self.in_file, self.folder) = (false, folder);
        self.start()
    }

    /// All folders, then each of them alone.
    fn next_folder(&mut self) -> FindOutcome {
        let next = match self.in_file {
            true => self.folder.clone(),
            false => self.places.after(self.folder.as_deref()),
        };
        self.look_in(next)
    }

    /// A fixed list to pick from, such as the definitions of a name.
    pub fn with_results(title: String, places: Places, name: String, hits: Vec<Hit>) -> Self {
        let mut p = Self::new(
            FindRequest {
                query: name,
                whole_word: true,
                case_sensitive: Some(true),
                title: Some(title),
                ..FindRequest::default()
            },
            places,
            None,
        );
        p.fixed = true;
        let mut files: Vec<&str> = hits.iter().map(|h| h.rel.as_str()).collect();
        files.dedup();
        p.files = files.len();
        p.hits = hits;
        p
    }

    pub fn paste(&mut self, text: &str) -> FindOutcome {
        if self.fixed {
            return FindOutcome::Continue;
        }
        let line = text.lines().next().unwrap_or_default();
        self.field_mut().push_str(line);
        self.start()
    }

    pub fn handle_key(&mut self, key: Key) -> FindOutcome {
        if self.fixed
            && !matches!(
                key.code,
                KeyCode::Esc
                    | KeyCode::Enter
                    | KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::PageUp
                    | KeyCode::PageDown
            )
        {
            return FindOutcome::Continue;
        }
        let alt = key.mods.alt;
        let ctrl = key.mods.ctrl || key.mods.cmd;
        let page = self.list_rows.max(1);
        match key.code {
            KeyCode::Esc => return FindOutcome::Close,
            KeyCode::Enter if (ctrl || alt) && !self.hits.is_empty() => return FindOutcome::Pin,
            KeyCode::Enter => return self.open_selected(),
            KeyCode::Tab | KeyCode::BackTab => {
                self.field = match self.field {
                    Field::Query if !self.in_file => Field::Mask,
                    _ => Field::Query,
                };
            }
            KeyCode::Up => self.select(self.selected.saturating_sub(1)),
            KeyCode::Down => self.select(self.selected + 1),
            KeyCode::PageUp => self.select(self.selected.saturating_sub(page)),
            KeyCode::PageDown => self.select(self.selected + page),
            KeyCode::Char('c' | 'C') if alt => {
                self.case = !self.case;
                return self.start();
            }
            KeyCode::Char('w' | 'W') if alt => {
                self.word = !self.word;
                return self.start();
            }
            KeyCode::Char('r' | 'R') if alt => {
                self.regex = !self.regex;
                return self.start();
            }
            KeyCode::Char('p' | 'P') if alt => return self.next_folder(),
            KeyCode::Char('f' | 'F') if alt => return self.toggle_scope(true),
            KeyCode::Char('u') if ctrl => {
                self.field_mut().clear();
                return self.start();
            }
            KeyCode::Backspace => {
                if self.field_mut().pop().is_some() {
                    return self.start();
                }
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.field_mut().push(c);
                return self.start();
            }
            _ => {}
        }
        FindOutcome::Continue
    }

    pub fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> FindOutcome {
        let at = Position::new(mouse.x, mouse.y);
        match mouse.kind {
            MouseKind::ScrollDown | MouseKind::ScrollUp => {
                let down = mouse.kind == MouseKind::ScrollDown;
                if self.list.contains(at) {
                    let max = self.hits.len().saturating_sub(self.list_rows);
                    self.scroll = if down {
                        (self.scroll + 3).min(max)
                    } else {
                        self.scroll.saturating_sub(3)
                    };
                    let rows = self.list_rows.max(1);
                    let sel = self.selected.clamp(self.scroll, self.scroll + rows - 1);
                    self.select(sel);
                } else if self.popup.contains(at) {
                    self.preview_offset += if down { 3 } else { -3 };
                }
                FindOutcome::Continue
            }
            MouseKind::Down(MouseButton::Left) => {
                if !self.popup.contains(at) {
                    return FindOutcome::Close;
                }
                let target = self
                    .targets
                    .iter()
                    .find(|(r, _)| r.contains(at))
                    .map(|(_, t)| *t)
                    .filter(|t| {
                        !self.fixed || matches!(t, Target::Row(_) | Target::PreviewLine(_))
                    });
                match target {
                    Some(Target::Case) => {
                        self.case = !self.case;
                        self.start()
                    }
                    Some(Target::Word) => {
                        self.word = !self.word;
                        self.start()
                    }
                    Some(Target::Regex) => {
                        self.regex = !self.regex;
                        self.start()
                    }
                    Some(Target::Project) => self.look_in(None),
                    Some(Target::Folder(i)) => {
                        let folder = self.places.names().into_iter().nth(i);
                        self.look_in(folder)
                    }
                    Some(Target::File) => self.toggle_scope(true),
                    Some(Target::Query) => {
                        self.field = Field::Query;
                        FindOutcome::Continue
                    }
                    Some(Target::Mask) => {
                        self.field = Field::Mask;
                        FindOutcome::Continue
                    }
                    Some(Target::Row(i)) => {
                        self.select(i);
                        if clicks >= 2 {
                            self.open_selected()
                        } else {
                            FindOutcome::Continue
                        }
                    }
                    Some(Target::PreviewLine(line)) if clicks >= 2 => {
                        match self.hits.get(self.selected) {
                            Some(hit) => FindOutcome::Open {
                                path: self.abs(hit),
                                line,
                                col: 0,
                            },
                            None => FindOutcome::Continue,
                        }
                    }
                    _ => FindOutcome::Continue,
                }
            }
            _ => FindOutcome::Continue,
        }
    }

    fn summary(&self, glyphs: &Glyphs) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        if self.query.is_empty() {
            return "Type to search".into();
        }
        let n = self.hits.len();
        if self.fixed {
            return format!("{n} definitions: choose one");
        }
        let mut s = match (n, self.files) {
            (0, _) if self.running => format!("Searching{}", glyphs.ellipsis),
            (0, _) => "No matches".into(),
            (1, _) => "1 match".into(),
            (n, 1) => format!("{n} matches"),
            (n, f) => format!("{n} matches in {f} files"),
        };
        if self.running && n > 0 {
            s.push_str(glyphs.ellipsis);
        }
        if self.stats.is_some_and(|st| st.truncated) {
            s.push_str(" (stopped at the limit)");
        }
        s
    }

    /// Draws the popup over `body`. Returns the input cursor position.
    pub fn render(
        &mut self,
        body: Rect,
        buf: &mut Buffer,
        theme: &Theme,
        glyphs: &Glyphs,
    ) -> Option<Position> {
        self.targets.clear();
        let width = body.width.saturating_sub(4).min(140);
        let height = body.height.saturating_sub(2).min(44);
        if width < 40 || height < 8 {
            return None;
        }
        let area = Rect::new(body.x + (body.width - width) / 2, body.y + 1, width, height);
        self.popup = area;
        let popup = Style::new().bg(theme.popup_bg).fg(theme.fg);
        Clear.render(area, buf);
        buf.set_style(area, popup);

        let chip = |on: bool, s: &str| {
            if on {
                Span::styled(
                    format!(" {s} "),
                    Style::new()
                        .fg(theme.badge_fg)
                        .bg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(format!(" {s} "), popup.fg(theme.dim))
            }
        };
        let title = match &self.title {
            Some(t) => format!(" {t} "),
            None => " Find in Files ".into(),
        };
        let folders = self.places.names();
        let everywhere = !self.in_file && self.folder.is_none();
        let project = match folders.is_empty() {
            true => "In Project",
            false => "All Folders",
        };
        let mut scopes = vec![(chip(everywhere, project), Target::Project)];
        scopes.extend(folders.iter().enumerate().map(|(i, name)| {
            let on = !self.in_file && self.folder.as_ref() == Some(name);
            (chip(on, name), Target::Folder(i))
        }));
        if self.file.is_some() {
            scopes.push((chip(self.in_file, "This File"), Target::File));
        }
        let block = Block::bordered()
            .border_set(glyphs.border_focused)
            .border_style(Style::new().fg(theme.border_focused).bg(theme.popup_bg))
            .title(Line::styled(title, theme.heading()))
            .title_bottom(
                Line::styled(
                    " enter open · ctrl+enter keep in Find window · tab file mask · esc close ",
                    theme.dimmed(),
                )
                .right_aligned(),
            );
        let inner = block.inner(area);
        block.render(area, buf);
        // Scope chips on the top border, right-aligned.
        let wide = |all: &[(Span, Target)]| -> usize { all.iter().map(|s| s.0.width()).sum() };
        if wide(&scopes) + 21 >= usize::from(area.width) {
            // No room for all: what is on can still be seen, and changed with the keys.
            scopes.retain(|(span, _)| span.style.bg == Some(theme.accent));
        }
        let sw = wide(&scopes) as u16 + 1;
        if sw + 20 < area.width && !self.fixed {
            let mut x = area.right() - 1 - sw;
            for (span, target) in scopes {
                let r = Rect::new(x, area.y, span.width() as u16, 1);
                x += r.width;
                Line::from(span).render(r, buf);
                self.targets.push((r, target));
            }
        }

        // Query line with toggles on the right.
        let mut cursor = None;
        let qrow = Rect::new(inner.x, inner.y, inner.width, 1);
        let toggles: &[(bool, &str, Target)] = if self.fixed {
            &[]
        } else {
            &[
                (self.case, "Aa", Target::Case),
                (self.word, "W", Target::Word),
                (self.regex, ".*", Target::Regex),
            ]
        };
        let toggles_w: u16 = toggles.iter().map(|(_, s, _)| s.len() as u16 + 3).sum();
        let mut x = qrow.right().saturating_sub(toggles_w);
        for &(on, s, target) in toggles {
            let span = chip(on, s);
            let w = span.width() as u16;
            Line::from(span).render(Rect::new(x, qrow.y, w, 1), buf);
            self.targets.push((Rect::new(x, qrow.y, w, 1), target));
            x += w + 1;
        }
        let field_w = qrow.width.saturating_sub(toggles_w + 1);
        let prompt = format!(" {} ", glyphs.prompt);
        let input = Line::from(vec![
            Span::styled(prompt, theme.key_hint()),
            Span::styled(self.query.clone(), popup.add_modifier(Modifier::BOLD)),
        ]);
        let qfield = Rect::new(qrow.x, qrow.y, field_w, 1);
        if self.field == Field::Query && !self.fixed {
            cursor = Some(Position::new(
                (qrow.x + input.width() as u16).min(qfield.right().saturating_sub(1)),
                qrow.y,
            ));
        }
        input.render(qfield, buf);
        self.targets.push((qfield, Target::Query));

        // File mask (project scope only).
        let mut y = inner.y + 1;
        if !self.in_file && !self.fixed {
            let label = Span::styled(" File mask: ", popup.fg(theme.dim));
            let label_w = label.width() as u16;
            let value = if self.mask.is_empty() && self.field != Field::Mask {
                Span::styled(
                    "all files  (e.g. *.rs, src/**, !*.lock)",
                    popup.fg(theme.dim),
                )
            } else {
                Span::styled(self.mask.clone(), popup)
            };
            let row = Rect::new(inner.x, y, inner.width, 1);
            if self.field == Field::Mask {
                cursor = Some(Position::new(
                    (row.x + label_w + self.mask.chars().count() as u16)
                        .min(row.right().saturating_sub(1)),
                    y,
                ));
            }
            Line::from(vec![label, value]).render(row, buf);
            self.targets.push((row, Target::Mask));
            y += 1;
        }

        // Summary on a rule.
        let rule = |buf: &mut Buffer, y: u16, text: &str, style: Style| {
            let line = if glyphs.unicode { "─" } else { "-" };
            let r = Rect::new(inner.x, y, inner.width, 1);
            Line::styled(
                line.repeat(usize::from(inner.width)),
                popup.fg(theme.border),
            )
            .render(r, buf);
            Line::styled(format!(" {text} "), style).render(
                Rect::new(inner.x + 1, y, inner.width.saturating_sub(2), 1),
                buf,
            );
        };
        let summary_style = if self.error.is_some() {
            popup.fg(theme.error)
        } else {
            popup.fg(theme.dim)
        };
        rule(buf, y, &self.summary(glyphs), summary_style);
        y += 1;

        // List and preview share the rest.
        let rest = inner.bottom().saturating_sub(y);
        let show_preview = rest >= 10;
        let list_h = if show_preview {
            (rest * 2 / 5).max(3)
        } else {
            rest
        };
        let list = Rect::new(inner.x, y, inner.width, list_h);
        self.list = list;
        self.list_rows = usize::from(list_h);
        self.render_list(list, buf, theme, glyphs, popup);
        if show_preview {
            let py = list.bottom();
            let label = match self.hits.get(self.selected) {
                Some(hit) => format!("{}:{}", hit.rel, hit.line),
                None => String::new(),
            };
            rule(buf, py, &label, popup.fg(theme.accent));
            let parea = Rect::new(inner.x, py + 1, inner.width, inner.bottom() - py - 1);
            self.render_preview(parea, buf, theme, popup);
        }
        cursor
    }

    fn render_list(
        &mut self,
        list: Rect,
        buf: &mut Buffer,
        theme: &Theme,
        glyphs: &Glyphs,
        popup: Style,
    ) {
        let h = usize::from(list.height).max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + h {
            self.scroll = self.selected + 1 - h;
        }
        for (i, hit) in self.hits.iter().enumerate().skip(self.scroll).take(h) {
            let row = Rect::new(list.x, list.y + (i - self.scroll) as u16, list.width, 1);
            self.targets.push((row, Target::Row(i)));
            let selected = i == self.selected;
            let base = if selected {
                popup.bg(theme.selection_bg)
            } else {
                popup
            };
            buf.set_style(row, base);
            // Right: file name and line, like JetBrains.
            let place = format!(" {} {} ", self.places.short(&hit.rel), hit.line);
            let place_w = place.chars().count() as u16;
            let text_w = usize::from(row.width.saturating_sub(place_w + 3));
            let marker = match (selected, glyphs.unicode) {
                (true, true) => " ▸ ",
                (true, false) => " > ",
                _ => "   ",
            };
            let mut spans = vec![Span::styled(marker, base.fg(theme.accent))];
            spans.extend(match_spans(hit, text_w, base, theme, glyphs));
            Line::from(spans).render(row, buf);
            if row.width > place_w + 10 {
                Line::styled(place, base.fg(theme.dim))
                    .render(Rect::new(row.right() - place_w, row.y, place_w, 1), buf);
            }
        }
    }

    fn render_preview(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, popup: Style) {
        let Some(hit) = self.hits.get(self.selected) else {
            return;
        };
        let path = self.abs(hit);
        let Some(p) = self.preview.as_ref().filter(|p| p.path == path) else {
            return;
        };
        let lines = p.line_starts.len();
        let h = usize::from(area.height);
        let target = hit.line.saturating_sub(1);
        let first = (target as isize - (h as isize) / 3 + self.preview_offset)
            .clamp(0, lines.saturating_sub(1) as isize) as usize;
        let num_w = (first + h).to_string().len().max(3);
        // Matches of the same search on the visible lines, from the hit list.
        let file_hits: Vec<&Hit> = self.hits.iter().filter(|x| x.rel == hit.rel).collect();
        for row in 0..h {
            let ln = first + row;
            if ln >= lines {
                break;
            }
            let y = area.y + row as u16;
            let r = Rect::new(area.x, y, area.width, 1);
            let current = ln == target;
            let base = if current {
                popup.bg(theme.selection_bg)
            } else {
                popup
            };
            buf.set_style(r, base);
            let start = p.line_starts[ln];
            let end = p.line_starts.get(ln + 1).copied().unwrap_or(p.text.len());
            let text = p.text[start..end].trim_end_matches(['\n', '\r']);
            let mut styles = vec![base; text.len()];
            for s in p
                .spans
                .iter()
                .filter(|s| s.start < start + text.len() && s.end > start)
            {
                let (a, b) = (s.start.max(start) - start, (s.end - start).min(text.len()));
                for st in &mut styles[a..b] {
                    *st = st.patch(theme.hl(s.hl));
                }
            }
            let indent = text.len() - text.trim_start().len();
            for m in file_hits.iter().filter(|x| x.line == ln + 1) {
                for range in &m.ranges {
                    let (a, b) = (range.start + indent, (range.end + indent).min(text.len()));
                    for st in styles.iter_mut().take(b).skip(a) {
                        *st = st.bg(theme.search_bg).add_modifier(Modifier::BOLD);
                    }
                }
            }
            let mut spans = vec![Span::styled(
                format!(" {:>num_w$} ", ln + 1),
                base.fg(if current {
                    theme.gutter_active
                } else {
                    theme.gutter
                }),
            )];
            spans.extend(runs(text, &styles));
            Line::from(spans).render(r, buf);
            self.targets.push((r, Target::PreviewLine(ln)));
        }
    }
}

/// A result line, cut to `width` columns around its first match, matches highlighted.
pub(crate) fn match_spans<'a>(
    hit: &'a Hit,
    width: usize,
    base: Style,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Span<'a>> {
    let text = hit.text.as_str();
    // Start a little before the first match when it would be off screen.
    let first = hit.ranges.first().map_or(0, |r| r.start);
    let mut from = 0;
    if text[..first.min(text.len())].chars().count() + 8 > width {
        let back = width / 3;
        let chars_before = text[..first].chars().count();
        from = text
            .char_indices()
            .nth(chars_before.saturating_sub(back))
            .map_or(0, |(i, _)| i);
    }
    let mut styles = vec![base; text.len()];
    for r in &hit.ranges {
        let (a, b) = (r.start.min(text.len()), r.end.min(text.len()));
        for st in &mut styles[a..b] {
            *st = base
                .fg(theme.matched)
                .bg(theme.search_bg)
                .add_modifier(Modifier::BOLD);
        }
    }
    let mut out = Vec::new();
    let mut budget = width;
    if from > 0 {
        out.push(Span::styled(glyphs.ellipsis, base.fg(theme.dim)));
        budget = budget.saturating_sub(1);
    }
    let shown: String = text[from..].chars().take(budget).collect();
    out.extend(runs(&shown, &styles[from..from + shown.len()]));
    out
}

/// Groups `text` into spans of equal style (`styles` is per byte); tabs become spaces.
fn runs(text: &str, styles: &[Style]) -> Vec<Span<'static>> {
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut cur = String::new();
    let mut cur_style = None;
    for (i, ch) in text.char_indices() {
        let st = styles.get(i).copied().unwrap_or_default();
        if cur_style != Some(st) && !cur.is_empty() {
            out.push(Span::styled(
                std::mem::take(&mut cur),
                cur_style.unwrap_or_default(),
            ));
        }
        cur_style = Some(st);
        if ch == '\t' {
            cur.push_str("    ");
        } else if !ch.is_control() {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(Span::styled(cur, cur_style.unwrap_or_default()));
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn hit(rel: &str, line: usize, text: &str, ranges: Vec<std::ops::Range<usize>>) -> Hit {
        Hit {
            rel: rel.into(),
            line,
            col: 0,
            text: text.into(),
            ranges,
        }
    }

    fn popup(query: &str) -> FindPopup {
        FindPopup::new(
            FindRequest {
                query: query.into(),
                ..FindRequest::default()
            },
            Places::one("/w".into()),
            Some(PathBuf::from("/w/src/a.rs")),
        )
    }

    #[test]
    fn typing_restarts_and_results_stay_sorted() {
        let mut p = popup("");
        assert_eq!(p.start(), FindOutcome::Continue);
        let FindOutcome::Search(s) = p.handle_key(Key::char('x')) else {
            panic!("no search")
        };
        assert_eq!(s.query.pattern, "x");
        assert_eq!(s.scope, FindScope::Project);
        p.on_hits(s.generation, vec![hit("b.rs", 3, "x", vec![0..1])]);
        p.on_hits(s.generation - 1, vec![hit("stale.rs", 1, "x", vec![])]);
        p.on_hits(
            s.generation,
            vec![hit("a.rs", 9, "x", vec![]), hit("b.rs", 1, "x", vec![])],
        );
        let order: Vec<_> = p.hits().iter().map(|h| (h.rel.as_str(), h.line)).collect();
        assert_eq!(order, vec![("a.rs", 9), ("b.rs", 1), ("b.rs", 3)]);
        assert_eq!(p.files, 2);
        // Down, then the preview asks for that file once.
        p.handle_key(Key::plain(KeyCode::Down));
        assert_eq!(p.wants_preview(), Some(PathBuf::from("/w/b.rs")));
        assert_eq!(p.wants_preview(), None);
        assert_eq!(
            p.handle_key(Key::plain(KeyCode::Enter)),
            FindOutcome::Open {
                path: PathBuf::from("/w/b.rs"),
                line: 0,
                col: 0
            }
        );
    }

    #[test]
    fn toggles_mask_and_scope() {
        let mut p = popup("fn");
        let alt = |c| Key::new(KeyCode::Char(c), hefest_core::Mods::ALT);
        let FindOutcome::Search(s) = p.handle_key(alt('w')) else {
            panic!()
        };
        assert!(s.query.whole_word);
        let FindOutcome::Search(s) = p.handle_key(alt('c')) else {
            panic!()
        };
        assert_eq!(s.query.case_sensitive, Some(true));
        p.handle_key(Key::plain(KeyCode::Tab));
        let FindOutcome::Search(s) = p.handle_key(Key::char('*')) else {
            panic!()
        };
        assert_eq!(
            (s.query.pattern.as_str(), s.query.mask.as_str()),
            ("fn", "*")
        );
        let FindOutcome::Search(s) = p.handle_key(alt('f')) else {
            panic!()
        };
        assert_eq!(s.scope, FindScope::File(PathBuf::from("/w/src/a.rs")));
        assert_eq!(s.query.mask, "", "the mask applies to the project only");
        assert_eq!(p.handle_key(Key::plain(KeyCode::Esc)), FindOutcome::Close);
    }

    #[test]
    fn one_of_several_folders_can_be_searched_alone() {
        let mut p = popup("fn");
        p.places = Places::new("/w".into(), vec!["/api".into()]);
        let mut press = |c| match p.handle_key(Key::new(KeyCode::Char(c), hefest_core::Mods::ALT)) {
            FindOutcome::Search(s) => (s.query.folders, s.scope),
            other => panic!("{other:?}"),
        };
        let only = |n: &str| (vec![n.to_string()], FindScope::Project);
        assert_eq!(press('p'), only("w"));
        assert_eq!(press('p'), only("api"));
        assert!(matches!(press('f').1, FindScope::File(_)));
        // Back to the folder it was in, then all of them.
        assert_eq!(press('p'), only("api"));
        assert_eq!(press('p'), (vec![], FindScope::Project));

        let theme = Theme::new(hefest_core::config::ThemeName::Dark, true);
        let area = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(area);
        p.render(area, &mut buf, &theme, &Glyphs::unicode());
        let top: String = (0..100).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(top.contains(" All Folders  w  api  This File "), "{top}");
        let at = |t: Target| p.targets.iter().find(|x| x.1 == t).unwrap().0;
        let r = at(Target::Folder(1));
        let click = Mouse {
            x: r.x,
            y: r.y,
            kind: MouseKind::Down(MouseButton::Left),
            mods: hefest_core::Mods::default(),
        };
        let FindOutcome::Search(s) = p.handle_mouse(click, 1) else {
            panic!("nothing asked")
        };
        assert_eq!(s.query.folders, ["api"]);
    }

    #[test]
    fn long_lines_are_cut_around_the_match() {
        let theme = Theme::new(hefest_core::config::ThemeName::Dark, true);
        let glyphs = Glyphs::unicode();
        let text = format!("{}needle tail", "x".repeat(100));
        let h = hit("a", 1, &text, vec![100..106]);
        let spans = match_spans(&h, 30, Style::new(), &theme, &glyphs);
        let shown: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            shown.starts_with('…') && shown.contains("needle"),
            "{shown}"
        );
        assert!(shown.chars().count() <= 30);
    }

    #[test]
    fn rel_paths() {}
}
