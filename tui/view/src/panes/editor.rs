//! The code editor pane: a view ([`Editor`]) onto a shared [`Document`].

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use hefest_core::model::diagnostic::{self, Diagnostic, Severity};
use hefest_core::model::git::BlameLine;
use hefest_core::{Key, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_diff::Mark;
use hefest_editor::graphemes::{LONG_LINE, char_at_visual_col, line_len_without_break};
use hefest_editor::syntax::Span as HlSpan;
use hefest_editor::{Document, Editor, MouseAction, Outcome, PromptKind};
use hefest_tui_state::{Action, PaneCommand, StatusLevel};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;
use unicode_width::UnicodeWidthChar;

use crate::pane::{
    GitRequest, LineMarks, Pane, PaneMsg, PaneOutcome, PaneStatus, RenderCtx, Request,
    SharedClipboard,
};
use crate::theme::Theme;

mod assist;

/// The color of a problem's severity.
fn severity_color(t: &Theme, s: Severity) -> Color {
    match s {
        Severity::Error => t.error,
        Severity::Warning => t.warn,
        Severity::Info => t.info,
        Severity::Hint => t.dim,
    }
}

/// The worst problem covering char `ci` of `line` (`len` chars long). A problem with no
/// width marks the char it points at, or the last char when it points past the end.
fn problem_at<'a>(
    diags: &[&'a Diagnostic],
    line: usize,
    ci: usize,
    len: usize,
) -> Option<&'a Diagnostic> {
    let here = (line, ci);
    diags
        .iter()
        .copied()
        .filter(|d| {
            if d.start == d.end {
                d.start == here || (d.start.0 == line && d.start.1 >= len && ci + 1 == len)
            } else {
                d.start <= here && here < d.end
            }
        })
        .min_by_key(|d| d.severity)
}

/// Matches are counted up to this many for the find prompt.
const COUNT_LIMIT: usize = 10_000;

/// What the cached matches depend on: query, options and document version.
type CountKey = (String, hefest_editor::search::SearchOptions, u64);

/// Every match of the find bar's query (up to [`COUNT_LIMIT`]), as byte ranges, and the
/// line each starts on (for the scrollbar markers).
#[derive(Debug, Default)]
struct AllMatches {
    ranges: Vec<std::ops::Range<usize>>,
    lines: Vec<usize>,
    truncated: bool,
}

/// Buttons on the find bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarButton {
    Prev,
    Next,
    Regex,
    Case,
    Word,
    ListAll,
    Close,
}

pub struct EditorPane {
    doc: Option<Rc<RefCell<Document>>>,
    ed: Editor,
    vim: bool,
    auto_close: bool,
    clipboard: SharedClipboard,
    error: Option<String>,
    /// Scroll so the cursor is visible at the next render (after input or a jump).
    reveal: bool,
    cursor: Option<Position>,
    /// (query, doc version) -> match count, for the find prompt.
    count_cache: Option<(CountKey, Arc<AllMatches>)>,
    /// Find bar buttons from the last render.
    bar_buttons: Vec<(Rect, BarButton)>,
    /// Text cells (right of the gutter) and the gutter from the last render.
    text_area: Rect,
    gutter_area: Rect,
    /// Git change marks per line (0-based ranges), from the app.
    marks: Option<LineMarks>,
    /// Blame annotations, shown left of the line numbers while on.
    blame: Option<Arc<Vec<BlameLine>>>,
    blame_on: bool,
    /// The note of who changed the cursor's line, and the bar of a search, as drawn last.
    note_area: Rect,
    bar_area: Rect,
    /// Problems from the language server, sorted by position.
    diags: Arc<Vec<Diagnostic>>,
    /// What language servers offer and say.
    assist: assist::Assist,
}

/// In larger texts only plain words are looked up.
const NAMED: usize = 1024 * 1024;
/// Width of the blame column, including a space.
const BLAME_W: u16 = 23;

impl std::fmt::Debug for EditorPane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorPane")
            .field("doc", &self.doc.as_ref().map(|d| d.borrow().display_name()))
            .field("vim", &self.vim)
            .finish_non_exhaustive()
    }
}

fn new_view(vim: bool, auto_close: bool) -> Editor {
    let mut ed = Editor::new(vim);
    ed.auto_close = auto_close;
    ed
}

impl EditorPane {
    pub fn new(vim: bool, auto_close: bool, clipboard: SharedClipboard) -> Self {
        Self {
            doc: None,
            ed: new_view(vim, auto_close),
            vim,
            auto_close,
            clipboard,
            error: None,
            reveal: true,
            cursor: None,
            count_cache: None,
            bar_buttons: Vec::new(),
            text_area: Rect::default(),
            gutter_area: Rect::default(),
            marks: None,
            blame: None,
            blame_on: false,
            note_area: Rect::default(),
            bar_area: Rect::default(),
            diags: Arc::default(),
            assist: assist::Assist::default(),
        }
    }

    /// Moves to the next (or previous) problem after (before) the cursor, wrapping
    /// around, and shows its whole message in the status line.
    fn goto_problem(&mut self, doc: &Document, forward: bool) -> PaneOutcome {
        let here = self.ed.cursor_line_col(doc);
        // Where the cursor would land: a position past a line's end lands at its end.
        let rope = doc.text();
        let land = |d: &Diagnostic| {
            let line = d.start.0.min(rope.len_lines().saturating_sub(1));
            (line, d.start.1.min(line_len_without_break(rope.line(line))))
        };
        let mut sorted: Vec<((usize, usize), &Diagnostic)> =
            self.diags.iter().map(|d| (land(d), d)).collect();
        sorted.sort_by_key(|(at, d)| (*at, d.severity));
        let target = if forward {
            sorted
                .iter()
                .find(|(at, _)| *at > here)
                .or_else(|| sorted.first())
        } else {
            sorted
                .iter()
                .rev()
                .find(|(at, _)| *at < here)
                .or_else(|| sorted.last())
        };
        let Some(&(_, d)) = target else {
            return PaneOutcome::Action(Action::SetStatus {
                text: "No problems in this file".into(),
                level: hefest_tui_state::StatusLevel::Info,
            });
        };
        self.ed.goto_line(doc, d.start.0, d.start.1);
        self.reveal = true;
        let level = match d.severity {
            Severity::Error => hefest_tui_state::StatusLevel::Error,
            Severity::Warning => hefest_tui_state::StatusLevel::Warn,
            Severity::Info | Severity::Hint => hefest_tui_state::StatusLevel::Info,
        };
        PaneOutcome::Action(Action::SetStatus {
            text: format!("{}: {}", d.severity.label(), d.full()),
            level,
        })
    }

    /// The change mark for a 0-based line.
    fn mark_at(&self, line: usize) -> Option<Mark> {
        let marks = self.marks.as_ref()?;
        let line = line as u32;
        // Sorted, non-overlapping, non-empty ranges.
        let i = marks.partition_point(|(r, _)| r.end <= line);
        marks
            .get(i)
            .filter(|(r, _)| r.contains(&line))
            .map(|(_, m)| *m)
    }

    /// The char position under a screen cell. Rows/columns outside the text area clamp to
    /// its edges (dragging past them), so callers can auto-scroll first.
    fn pos_at(&self, doc: &Document, x: u16, y: u16) -> usize {
        let rope = doc.text();
        let t = self.text_area;
        let row = usize::from(y.clamp(t.y, t.bottom().saturating_sub(1)) - t.y);
        let line = (self.ed.scroll_line + row).min(rope.len_lines().saturating_sub(1));
        let col = self.ed.scroll_col + usize::from(x.saturating_sub(t.x));
        rope.line_to_char(line) + char_at_visual_col(rope.line(line), col, doc.tab_width.max(1))
    }

    fn mouse_doc(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        if mouse.kind == MouseKind::Down(MouseButton::Left)
            && self.ed.prompt.is_some()
            && let Some(&(_, button)) = self
                .bar_buttons
                .iter()
                .find(|(r, _)| r.contains((mouse.x, mouse.y).into()))
        {
            return self.bar_click(button);
        }
        let at = (mouse.x, mouse.y).into();
        if mouse.kind == MouseKind::Down(MouseButton::Left) {
            if self.bar_area.contains(at) {
                if let Some(p) = self.ed.prompt.as_mut() {
                    p.aside = false;
                }
                return PaneOutcome::Consumed;
            }
            // Where one clicks, there the keys go.
            self.ed.leave_prompt();
            if self.note_area.contains(at) {
                return self.command(PaneCommand::LineStory);
            }
        }
        let Some(doc) = self.doc.clone() else {
            return PaneOutcome::Ignored;
        };
        let doc = doc.borrow();
        let t = self.text_area;
        match mouse.kind {
            MouseKind::ScrollUp | MouseKind::ScrollDown if mouse.mods.shift => {
                let d = if mouse.kind == MouseKind::ScrollUp {
                    -6
                } else {
                    6
                };
                self.ed.scroll_by(&doc, 0, d);
            }
            MouseKind::ScrollUp => self.ed.scroll_by(&doc, -3, 0),
            MouseKind::ScrollDown => self.ed.scroll_by(&doc, 3, 0),
            MouseKind::ScrollLeft => self.ed.scroll_by(&doc, 0, -6),
            MouseKind::ScrollRight => self.ed.scroll_by(&doc, 0, 6),
            MouseKind::Down(MouseButton::Left) if self.gutter_area.contains(at) => {
                // A click on a line number selects the line; dragging extends by lines.
                let pos = self.pos_at(&doc, t.x, mouse.y);
                let action = MouseAction::Press {
                    pos,
                    clicks: 3,
                    extend: false,
                    add: false,
                };
                self.ed.mouse(&doc, action);
            }
            // ctrl+click: go to the definition of the name clicked.
            MouseKind::Down(MouseButton::Left)
                if t.contains(at) && (mouse.mods.ctrl || mouse.mods.cmd) =>
            {
                let pos = self.pos_at(&doc, mouse.x, mouse.y);
                let action = MouseAction::Press {
                    pos,
                    clicks: 1,
                    extend: false,
                    add: false,
                };
                self.ed.mouse(&doc, action);
                self.ed.mouse(&doc, MouseAction::Release);
                return PaneOutcome::Action(hefest_tui_state::Action::GotoDefinition);
            }
            MouseKind::Down(MouseButton::Left) if t.contains(at) => {
                let pos = self.pos_at(&doc, mouse.x, mouse.y);
                let action = MouseAction::Press {
                    pos,
                    clicks,
                    extend: mouse.mods.shift,
                    add: mouse.mods.alt,
                };
                self.ed.mouse(&doc, action);
            }
            MouseKind::Drag(MouseButton::Left) if self.ed.is_dragging() => {
                // Dragging past the top or bottom edge scrolls.
                if mouse.y < t.y {
                    self.ed.scroll_by(&doc, -1, 0);
                } else if mouse.y >= t.bottom() {
                    self.ed.scroll_by(&doc, 1, 0);
                }
                if mouse.x < t.x && self.ed.scroll_col > 0 {
                    self.ed.scroll_by(&doc, 0, -1);
                } else if mouse.x >= t.right() {
                    self.ed.scroll_by(&doc, 0, 1);
                }
                let pos = self.pos_at(&doc, mouse.x, mouse.y);
                self.ed.mouse(&doc, MouseAction::Drag { pos });
            }
            MouseKind::Up(MouseButton::Left) => self.ed.mouse(&doc, MouseAction::Release),
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    pub fn editor(&self) -> &Editor {
        &self.ed
    }

    fn map_outcome(out: Outcome, doc: &Document) -> PaneOutcome {
        match out {
            Outcome::Consumed => PaneOutcome::Consumed,
            Outcome::Ignored => PaneOutcome::Ignored,
            Outcome::Save => PaneOutcome::Request(Request::Save(doc.id)),
            Outcome::SaveAndClose => PaneOutcome::Request(Request::SaveAndClose(doc.id)),
            Outcome::Close => PaneOutcome::Action(Action::ClosePane),
            Outcome::Say { text, warn } => PaneOutcome::Action(Action::SetStatus {
                text,
                level: if warn {
                    StatusLevel::Warn
                } else {
                    StatusLevel::Info
                },
            }),
            Outcome::Find(request) => PaneOutcome::Action(Action::FindInFiles(request)),
            Outcome::Info => PaneOutcome::Action(Action::PaneCommand(PaneCommand::Info)),
        }
    }

    /// All matches of the find bar's query, cached per query and document version.
    fn all_matches(&mut self, doc: &Document) -> Option<Arc<AllMatches>> {
        let p = self.ed.prompt.as_ref()?;
        if p.query.is_empty() || p.error.is_some() {
            return None;
        }
        let key: CountKey = (p.query.clone(), p.opts, doc.version());
        if let Some((k, all)) = &self.count_cache
            && *k == key
        {
            return Some(all.clone());
        }
        let rope = doc.text();
        let mut ranges = self
            .ed
            .active_search()
            .map(|s| s.find_in(rope, 0..rope.len_bytes()))
            .unwrap_or_default();
        let truncated = ranges.len() > COUNT_LIMIT;
        ranges.truncate(COUNT_LIMIT);
        let lines = ranges.iter().map(|r| rope.byte_to_line(r.start)).collect();
        let all = Arc::new(AllMatches {
            ranges,
            lines,
            truncated,
        });
        self.count_cache = Some((key, all.clone()));
        Some(all)
    }

    /// The 1-based number of the match the primary selection is exactly on.
    fn current_match(&self, doc: &Document, all: &AllMatches) -> Option<usize> {
        let rope = doc.text();
        let p = self.ed.primary();
        let (from, to) = (rope.char_to_byte(p.from()), rope.char_to_byte(p.to()));
        let i = all.ranges.partition_point(|r| r.start < from);
        let m = all.ranges.get(i)?;
        // Vim's point cursor sits on the match start; otherwise the match is selected.
        (m.start == from && (m.end == to || from == to)).then_some(i + 1)
    }

    /// Match positions down the right edge, like an IDE scrollbar.
    fn render_markers(
        &self,
        area: Rect,
        buf: &mut Buffer,
        ctx: &RenderCtx<'_>,
        doc: &Document,
        all: &AllMatches,
    ) {
        let lines = doc.text().len_lines().max(1);
        let h = usize::from(area.height);
        if h == 0 || area.width < 2 {
            return;
        }
        let x = area.right() - 1;
        let glyph = if ctx.glyphs.unicode { "▐" } else { "|" };
        let row_of = |line: usize| (line * h / lines).min(h - 1) as u16;
        let mut last = None;
        for &line in &all.lines {
            let row = row_of(line);
            if last != Some(row) {
                buf.set_string(x, area.y + row, glyph, Style::new().fg(ctx.theme.matched));
                last = Some(row);
            }
        }
        let cursor_line = doc
            .text()
            .char_to_line(self.ed.primary().head.min(doc.text().len_chars()));
        let cg = if ctx.glyphs.unicode { "◀" } else { "<" };
        buf.set_string(
            x,
            area.y + row_of(cursor_line),
            cg,
            Style::new().fg(ctx.theme.accent),
        );
    }

    fn bar_click(&mut self, button: BarButton) -> PaneOutcome {
        use hefest_core::{KeyCode, Mods};
        let key = match button {
            BarButton::Prev => Key::plain(KeyCode::Up),
            BarButton::Next => Key::plain(KeyCode::Down),
            BarButton::Regex => Key::new(KeyCode::Char('r'), Mods::ALT),
            BarButton::Case => Key::new(KeyCode::Char('c'), Mods::ALT),
            BarButton::Word => Key::new(KeyCode::Char('w'), Mods::ALT),
            BarButton::ListAll => Key::new(KeyCode::Enter, Mods::ALT),
            BarButton::Close => Key::plain(KeyCode::Esc),
        };
        // The keyboard stays where it is, but the button is the bar's.
        let aside = self.ed.prompt.as_ref().is_some_and(|p| p.aside);
        if let Some(p) = self.ed.prompt.as_mut() {
            p.aside = false;
        }
        let out = self.handle_key(key);
        if let Some(p) = self.ed.prompt.as_mut() {
            p.aside = aside;
        }
        out
    }

    fn render_prompt(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>, doc: &Document) {
        let all = self.all_matches(doc);
        let current = all.as_deref().and_then(|a| self.current_match(doc, a));
        self.bar_buttons.clear();
        let mut buttons: Vec<(Rect, BarButton)> = Vec::new();
        let mut bar_spans: Vec<(Rect, Span<'static>)> = Vec::new();
        let Some(p) = &self.ed.prompt else { return };
        let t = ctx.theme;
        buf.set_style(area, Style::new().bg(t.bar_bg).fg(t.bar_fg));
        let label = |s: &'static str| Span::styled(s, t.key_hint().add_modifier(Modifier::BOLD));
        let mut spans = Vec::new();
        let mut cursor_after = 0usize; // display width before the cursor
        let width_of = |spans: &[Span<'_>]| spans.iter().map(Span::width).sum::<usize>();
        match p.kind {
            PromptKind::Find | PromptKind::Replace => {
                spans.push(label(if p.vim_style { "/" } else { " Find: " }));
                spans.push(Span::styled(p.query.clone(), t.text()));
                if !p.in_replacement {
                    cursor_after = width_of(&spans);
                }
                if p.kind == PromptKind::Replace {
                    spans.push(label("  Replace: "));
                    spans.push(Span::styled(p.replacement.clone(), t.text()));
                    if p.in_replacement {
                        cursor_after = width_of(&spans);
                    }
                }
                spans.push(Span::raw("  "));
                if let Some(e) = &p.error {
                    spans.push(Span::styled(e.clone(), Style::new().fg(t.error)));
                } else if let Some(all) = &all {
                    let total = all.ranges.len();
                    let plus = if all.truncated { "+" } else { "" };
                    let text = match (total, current) {
                        (0, _) => "0 results".to_string(),
                        (n, Some(i)) => format!("{i}/{n}{plus}"),
                        (n, None) => format!("{n}{plus} results"),
                    };
                    let style = if total == 0 {
                        Style::new().fg(t.error)
                    } else {
                        Style::new().fg(t.bar_fg).add_modifier(Modifier::BOLD)
                    };
                    spans.push(Span::styled(text, style));
                }
                // Buttons on the right, as in an IDE find bar.
                let g = ctx.glyphs.unicode;
                let items = [
                    (if g { "↑" } else { "^" }, BarButton::Prev, None),
                    (if g { "↓" } else { "v" }, BarButton::Next, None),
                    (
                        "Aa",
                        BarButton::Case,
                        Some(p.opts.case_sensitive == Some(true)),
                    ),
                    ("W", BarButton::Word, Some(p.opts.whole_word)),
                    (".*", BarButton::Regex, Some(p.opts.regex)),
                    ("All", BarButton::ListAll, None),
                    (if g { "×" } else { "x" }, BarButton::Close, None),
                ];
                let total_w: u16 = items
                    .iter()
                    .map(|(s, _, _)| s.chars().count() as u16 + 3)
                    .sum();
                if area.width > total_w + width_of(&spans) as u16 + 2 {
                    let mut x = area.right() - total_w;
                    for (label, button, on) in items {
                        let text = format!(" {label} ");
                        let w = text.chars().count() as u16;
                        let style = match on {
                            Some(true) => Style::new().fg(t.badge_fg).bg(t.accent),
                            Some(false) => Style::new().fg(t.dim),
                            None => Style::new().fg(t.bar_fg).add_modifier(Modifier::BOLD),
                        };
                        let r = Rect::new(x, area.y, w, 1);
                        buttons.push((r, button));
                        bar_spans.push((r, Span::styled(text, style)));
                        x += w + 1;
                    }
                }
            }
            PromptKind::GotoLine => {
                spans.push(label(" Go to line: "));
                spans.push(Span::styled(p.query.clone(), t.text()));
                cursor_after = width_of(&spans);
                spans.push(Span::styled(
                    format!("  of {}", doc.text().len_lines()),
                    Style::new().fg(t.dim),
                ));
            }
            PromptKind::Command => {
                spans.push(label(":"));
                spans.push(Span::styled(p.query.clone(), t.text()));
                cursor_after = width_of(&spans);
                if let Some(e) = &p.error {
                    spans.push(Span::styled(format!("  {e}"), Style::new().fg(t.error)));
                }
            }
        }
        Line::from(spans).render(area, buf);
        for (r, span) in bar_spans {
            Line::from(span).render(r, buf);
        }
        self.bar_buttons = buttons;
        self.bar_area = area;
        if ctx.focused && !p.aside {
            let x = (area.x as usize + cursor_after).min(area.right().saturating_sub(1) as usize);
            self.cursor = Some(Position::new(x as u16, area.y));
        }
    }

    /// One blame cell: short hash, author and age, dimmed on repeats of the line above.
    fn draw_blame(&self, line: usize, x: u16, y: u16, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        let Some(b) = self.blame.as_ref().and_then(|b| b.get(line)) else {
            return;
        };
        let same = line > 0
            && self
                .blame
                .as_ref()
                .and_then(|all| all.get(line - 1))
                .is_some_and(|p| p.short == b.short);
        let text = if same {
            String::new()
        } else if b.uncommitted {
            "not committed yet".to_string()
        } else {
            let author: String = b.author.chars().take(9).collect();
            format!(
                "{} {author:<9} {:>3}",
                b.short.chars().take(7).collect::<String>(),
                crate::panes::git::ago(b.time)
            )
        };
        let style = Style::new().fg(t.dim).bg(t.bar_bg);
        buf.set_stringn(
            x,
            y,
            format!("{text:<w$}", w = usize::from(BLAME_W) - 1),
            usize::from(BLAME_W) - 1,
            style,
        );
    }

    fn render_doc(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>, doc: &Document) {
        let t = ctx.theme;
        let rope = doc.text();
        let len_lines = rope.len_lines();
        let digits = len_lines.to_string().len().max(3);
        // [blame] [mark] number space
        let blame_w: u16 = if self.blame_on && self.blame.is_some() {
            BLAME_W
        } else {
            0
        };
        // The change-mark column is always there, so the text does not shift sideways when
        // the first line changes (or the last change is undone).
        let mark_w: u16 = 1;
        let gutter_w = blame_w + mark_w + (digits + 1) as u16;
        if area.width <= gutter_w + 1 {
            return;
        }
        let text_x = area.x + gutter_w;
        let text_w = area.width - gutter_w;
        let h = usize::from(area.height);
        self.text_area = Rect::new(text_x, area.y, text_w, area.height);
        self.gutter_area = Rect::new(area.x, area.y, gutter_w, area.height);

        if self.reveal || self.ed.view_height != h || self.ed.view_width != usize::from(text_w) {
            self.ed.view_height = h;
            self.ed.view_width = usize::from(text_w);
            self.ed.ensure_cursor_visible(doc);
            self.reveal = false;
        }

        let first = self.ed.scroll_line.min(len_lines.saturating_sub(1));
        let last = (first + h).min(len_lines);
        let start_byte = rope.line_to_byte(first);
        let end_byte = if last >= len_lines {
            rope.len_bytes()
        } else {
            rope.line_to_byte(last)
        };

        // Work proportional to the viewport: highlight and search only the visible bytes.
        let spans: Vec<HlSpan> = doc
            .syntax
            .as_ref()
            .map(|s| s.highlight(rope, start_byte..end_byte))
            .unwrap_or_default();
        let show_matches = self
            .ed
            .prompt
            .as_ref()
            .is_some_and(|p| matches!(p.kind, PromptKind::Find | PromptKind::Replace))
            || (self.vim && self.ed.last_search.is_some());
        let matches = if show_matches {
            self.ed
                .active_search()
                .map(|s| s.find_in(rope, start_byte..end_byte))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        // The match the cursor is on stands out from the others.
        let current = {
            let p = self.ed.primary();
            let (from, to) = (rope.char_to_byte(p.from()), rope.char_to_byte(p.to()));
            matches
                .iter()
                .find(|m| m.start == from && (m.end == to || from == to))
                .cloned()
        };
        // Other uses of the selected word, or of the name under the cursor.
        let occurrences = if matches.is_empty() {
            self.ed.occurrences(doc, start_byte..end_byte)
        } else {
            Vec::new()
        };
        let occurrences = Some(occurrences)
            .filter(|o| o.len() > 1)
            .unwrap_or_default();
        let selections: Vec<(usize, usize)> = if self.ed.vim.as_ref().is_some_and(|v| v.is_visual())
        {
            hefest_editor::vim::visual_ranges(&self.ed, doc)
        } else {
            self.ed
                .selection
                .ranges()
                .iter()
                .map(|r| (r.from(), r.to()))
                .collect()
        };
        let primary = self.ed.primary().head.min(rope.len_chars());
        let heads: Vec<usize> = self.ed.selection.ranges().iter().map(|r| r.head).collect();
        let cursor_line = rope.char_to_line(primary);
        let tab_width = doc.tab_width.max(1);
        let scroll_col = self.ed.scroll_col;
        let base = t.text();
        let sel_bg = t.selection_bg;
        let ctrl_glyph = ctx.glyphs.unicode;
        self.cursor = None;
        let diags = self.diags.clone();
        let inline = ctx.state.config.lsp.inline_messages;
        let blamed = ctx.state.config.editor.blame;
        self.note_area = Rect::default();

        for row in 0..h {
            let y = area.y + row as u16;
            let line_idx = first + row;
            if line_idx >= len_lines {
                break;
            }
            // Gutter.
            let num = format!("{:>width$} ", line_idx + 1, width = digits);
            let line_diags: Vec<&Diagnostic> =
                diags.iter().filter(|d| d.on_line(line_idx)).collect();
            let worst = line_diags.iter().copied().min_by_key(|d| d.severity);
            let mut gstyle = if line_idx == cursor_line {
                Style::new().fg(t.gutter_active)
            } else {
                Style::new().fg(t.gutter)
            };
            // The line number takes the color of the line's worst error or warning.
            if let Some(w) = worst
                && w.severity <= Severity::Warning
            {
                gstyle = gstyle.fg(severity_color(t, w.severity));
            }
            if blame_w > 0 {
                self.draw_blame(line_idx, area.x, y, buf, ctx);
            }
            if mark_w > 0
                && let Some(m) = self.mark_at(line_idx)
            {
                let (glyph, color) = match m {
                    Mark::Added => (ctx.glyphs.change_bar, t.added),
                    Mark::Modified => (ctx.glyphs.change_bar, t.modified),
                    Mark::Deleted => (ctx.glyphs.deleted_mark, t.removed),
                };
                buf.set_string(area.x + blame_w, y, glyph, Style::new().fg(color));
            }
            buf.set_stringn(
                area.x + blame_w + mark_w,
                y,
                &num,
                usize::from(gutter_w - blame_w - mark_w),
                gstyle,
            );

            let line = rope.line(line_idx);
            let content_len = line_len_without_break(line);
            let line_char = rope.line_to_char(line_idx);
            let line_byte = rope.line_to_byte(line_idx);
            let line_end_byte = line_byte + line.len_bytes();
            let line_spans: Vec<&HlSpan> = spans
                .iter()
                .filter(|s| s.start < line_end_byte && s.end > line_byte)
                .collect();
            let long = content_len > LONG_LINE;

            let (mut ci, mut col) = if long {
                let c = scroll_col.min(content_len);
                (c, c)
            } else {
                (0, 0)
            };
            let mut byte = line_byte + line.char_to_byte(ci);
            let mut last_x: Option<u16> = None;
            let right = scroll_col + usize::from(text_w);
            let mut chars = line.chars_at(ci);
            while ci < content_len && col < right {
                let Some(c) = chars.next() else { break };
                let abs = line_char + ci;
                let mut style = base;
                if let Some(sp) = line_spans
                    .iter()
                    .rev()
                    .find(|s| s.start <= byte && byte < s.end)
                {
                    style = style.patch(t.hl(sp.hl));
                }
                if !line_diags.is_empty()
                    && let Some(d) = problem_at(&line_diags, line_idx, ci, content_len)
                {
                    style = style
                        .add_modifier(Modifier::UNDERLINED)
                        .underline_color(severity_color(t, d.severity));
                }
                let on_current = current
                    .as_ref()
                    .is_some_and(|m| m.start <= byte && byte < m.end);
                if on_current {
                    style = style.bg(t.current_match_bg).add_modifier(Modifier::BOLD);
                } else if matches.iter().any(|m| m.start <= byte && byte < m.end) {
                    style = style.bg(t.search_bg);
                } else if occurrences.iter().any(|m| m.start <= byte && byte < m.end) {
                    style = style.bg(t.occurrence_bg);
                }
                if !on_current && selections.iter().any(|(a, b)| *a <= abs && abs < *b) {
                    style = style.bg(sel_bg);
                }
                if abs != primary && heads.contains(&abs) {
                    style = style.add_modifier(Modifier::REVERSED);
                }

                let (symbol, w): (String, usize) = if c == '\t' {
                    (
                        " ".repeat(tab_width - col % tab_width),
                        tab_width - col % tab_width,
                    )
                } else if long {
                    (printable(c, ctrl_glyph), 1)
                } else {
                    match c.width() {
                        Some(0) => {
                            // Combining mark: attach to the previous cell.
                            if let Some(px) = last_x
                                && let Some(cell) = buf.cell_mut((px, y))
                            {
                                let s = format!("{}{c}", cell.symbol());
                                cell.set_symbol(&s);
                            }
                            ci += 1;
                            byte += c.len_utf8();
                            continue;
                        }
                        Some(w) => (c.to_string(), w),
                        None => (printable(c, ctrl_glyph), 1),
                    }
                };
                if abs == primary && ctx.focused && col >= scroll_col {
                    let x = text_x + (col - scroll_col) as u16;
                    self.cursor = Some(Position::new(x, y));
                }
                if c == '\t' {
                    for k in 0..w {
                        let vc = col + k;
                        if vc >= scroll_col && vc < right {
                            let x = text_x + (vc - scroll_col) as u16;
                            if let Some(cell) = buf.cell_mut((x, y)) {
                                cell.set_symbol(" ").set_style(style);
                            }
                        }
                    }
                } else if col >= scroll_col && col + w <= right {
                    let x = text_x + (col - scroll_col) as u16;
                    if let Some(cell) = buf.cell_mut((x, y)) {
                        cell.set_symbol(&symbol).set_style(style);
                        last_x = Some(x);
                    }
                    if w == 2
                        && let Some(cell) = buf.cell_mut((x + 1, y))
                    {
                        cell.reset();
                        cell.set_style(style);
                    }
                } else if col < right && col + w > right {
                    // A wide char cut by the right edge: show a placeholder.
                    let x = text_x + (col.max(scroll_col) - scroll_col) as u16;
                    if let Some(cell) = buf.cell_mut((x, y)) {
                        cell.set_symbol(" ").set_style(style);
                    }
                }
                col += w;
                ci += 1;
                byte += c.len_utf8();
            }
            // The worst problem's message after the line's end, where there is room.
            if inline
                && ci >= content_len
                && let Some(w) = worst
                && w.severity < Severity::Hint
            {
                let from = col.max(scroll_col) + 2;
                if from + 4 < right {
                    let x = text_x + (from - scroll_col) as u16;
                    buf.set_stringn(
                        x,
                        y,
                        format!("{} {}", ctx.glyphs.dot, w.summary()),
                        right - from,
                        Style::new().fg(severity_color(t, w.severity)),
                    );
                }
            }
            // Who changed the cursor's line, where nothing is wrong with it.
            let told = inline && worst.is_some_and(|w| w.severity < Severity::Hint);
            if blamed
                && !told
                && ctx.focused
                && ci >= content_len
                && line_idx == cursor_line
                && let Some(b) = self.blame.as_ref().and_then(|b| b.get(line_idx))
            {
                let from = col.max(scroll_col) + 4;
                if from + 12 < right {
                    let x = text_x + (from - scroll_col) as u16;
                    let note = b.note(crate::panes::git::now());
                    let (end, _) = buf.set_stringn(x, y, note, right - from, t.dimmed());
                    self.note_area = Rect::new(x, y, end - x, 1);
                }
            }
            // Cursor (or selection) at end of line.
            let eol = line_char + content_len;
            if col >= scroll_col && col < right {
                let x = text_x + (col - scroll_col) as u16;
                if eol == primary && ctx.focused {
                    self.cursor = Some(Position::new(x, y));
                } else if eol != primary
                    && heads.contains(&eol)
                    && let Some(cell) = buf.cell_mut((x, y))
                {
                    cell.set_style(base.add_modifier(Modifier::REVERSED));
                }
            }
        }
    }
}

/// Control characters must never reach the terminal raw.
fn printable(c: char, unicode: bool) -> String {
    let code = u32::from(c);
    if unicode && code < 0x20 {
        char::from_u32(0x2400 + code).map_or_else(|| "?".to_string(), |g| g.to_string())
    } else if unicode && code == 0x7f {
        "␡".to_string()
    } else if c.is_control() || c.width().is_none() {
        "?".to_string()
    } else {
        c.to_string()
    }
}

impl Pane for EditorPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Editor
    }

    fn title(&self) -> String {
        match &self.doc {
            Some(doc) => {
                let d = doc.borrow();
                let mut title = d.display_name();
                if d.conflict {
                    title.push_str(" (changed on disk)");
                }
                if d.is_dirty() {
                    title.push_str(" ●");
                }
                title
            }
            None => "Editor".to_string(),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let Some(doc) = self.doc.clone() else {
            self.cursor = None;
            let text = match &self.error {
                Some(e) => Line::styled(e.clone(), Style::new().fg(ctx.theme.error)),
                None => Line::styled("Loading…", ctx.theme.dimmed()),
            };
            text.render(area, buf);
            return;
        };
        let doc = doc.borrow();
        self.ed.sync(&doc);
        let prompt = self.ed.prompt.is_some() && area.height > 1;
        let text_area = if prompt {
            Rect::new(area.x, area.y, area.width, area.height - 1)
        } else {
            area
        };
        self.render_doc(text_area, buf, ctx, &doc);
        self.draw_assist(text_area, buf, ctx, &doc);
        if prompt {
            let prompt_area = Rect::new(area.x, area.bottom() - 1, area.width, 1);
            self.render_prompt(prompt_area, buf, ctx, &doc);
            if let Some(all) = self.all_matches(&doc) {
                self.render_markers(text_area, buf, ctx, &doc, &all);
            }
        } else {
            self.bar_buttons.clear();
            self.bar_area = Rect::default();
        }
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        let Some(doc) = self.doc.clone() else {
            return PaneOutcome::Ignored;
        };
        let mut doc = doc.borrow_mut();
        self.ed.sync(&doc);
        if self.assist_key(key, &mut doc) {
            return PaneOutcome::Consumed;
        }
        let (types, was) = (self.assist_types(), doc.version());
        let out = {
            let mut cb = self.clipboard.0.borrow_mut();
            self.ed.handle_key(&mut doc, key, &mut **cb)
        };
        self.reveal = true;
        self.assist_after(key, types, was, &doc);
        Self::map_outcome(out, &doc)
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        if let Some(doc) = self.doc.clone()
            && let Some(done) = self.assist_mouse(mouse, &mut doc.borrow_mut())
        {
            return done;
        }
        self.mouse_doc(mouse, clicks)
    }

    fn attachment(&self) -> Option<crate::pane::Attachment> {
        let doc = self.doc.as_ref()?.borrow();
        let (line, _) = self.ed.cursor_line_col(&doc);
        let (text, lines) = match self.ed.selection_lines(&doc) {
            Some((text, first, last)) => (Some(text), (first, last)),
            None => (None, (line, line)),
        };
        Some(crate::pane::Attachment {
            path: doc.path.clone(),
            lines: Some(lines),
            text,
        })
    }

    fn location(&self) -> Option<(std::path::PathBuf, usize, usize)> {
        let doc = self.doc.as_ref()?.borrow();
        let (line, col) = self.ed.cursor_line_col(&doc);
        Some((doc.path.clone()?, line, col))
    }

    fn search_seed(&self, word_only: bool) -> Option<String> {
        let doc = self.doc.as_ref()?.borrow();
        if word_only {
            self.ed.word_under_cursor(&doc)
        } else {
            self.ed.search_seed(&doc)
        }
    }

    fn name_here(&self) -> Option<String> {
        let doc = self.doc.as_ref()?.borrow();
        let at = self.ed.primary().head;
        let path = doc.path.as_ref();
        let named = path.filter(|_| doc.text().len_bytes() <= NAMED);
        let named =
            named.and_then(|p| hefest_editor::markup::name_at(p, &doc.text().to_string(), at));
        let word = || self.ed.word_under_cursor(&doc);
        named.map(|n| n.0).or_else(word)
    }

    fn handle_paste(&mut self, text: &str) -> PaneOutcome {
        let Some(doc) = self.doc.clone() else {
            return PaneOutcome::Ignored;
        };
        self.assist.close();
        self.ed.handle_paste(&mut doc.borrow_mut(), text);
        self.reveal = true;
        PaneOutcome::Consumed
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::Doc { doc, line, col } => {
                let same = self.doc.as_ref().is_some_and(|d| Rc::ptr_eq(d, &doc));
                if !same {
                    // A new document gets a fresh view (cursor, scroll, prompt).
                    self.ed = new_view(self.vim, self.auto_close);
                    self.ed.sync(&doc.borrow());
                    self.doc = Some(doc.clone());
                    self.error = None;
                    self.count_cache = None;
                    self.diags = Arc::default();
                    self.assist.close();
                    // What git said was about the file before.
                    self.marks = None;
                    self.blame = None;
                    self.blame_on = false;
                }
                if let Some(line) = line {
                    self.ed.goto_line(&doc.borrow(), line, col);
                }
                self.reveal = true;
                PaneOutcome::Consumed
            }
            PaneMsg::Diagnostics(diags) => {
                self.diags = diags;
                self.assist.problems_changed();
                PaneOutcome::Consumed
            }
            PaneMsg::Typing { auto, signs } => {
                self.assist.typing.auto = auto;
                self.assist.typing.signs = signs;
                PaneOutcome::Consumed
            }
            PaneMsg::Suggestions {
                number,
                items,
                incomplete,
            } => {
                if let Some(doc) = self.doc.clone() {
                    self.offered(number, items, incomplete, &doc.borrow());
                }
                PaneOutcome::Consumed
            }
            PaneMsg::More(more) => {
                match more {
                    Some((id, more)) => self.learned(id, more),
                    None => self.look(),
                }
                PaneOutcome::Consumed
            }
            PaneMsg::Finish(done, more) => {
                if let Some(doc) = self.doc.clone() {
                    self.finished(&done, &more, &mut doc.borrow_mut());
                }
                PaneOutcome::Consumed
            }
            PaneMsg::Info { at, by_key, said } => {
                if let Some(doc) = self.doc.clone() {
                    self.told(at, by_key, said, &doc.borrow());
                }
                PaneOutcome::Consumed
            }
            PaneMsg::Marks { marks, .. } => {
                self.marks = Some(marks);
                PaneOutcome::Consumed
            }
            PaneMsg::Blame(blame) => {
                if blame.is_none() {
                    self.blame_on = false;
                }
                self.blame = blame;
                PaneOutcome::Consumed
            }
            PaneMsg::Story { at, said } => {
                self.assist.close();
                self.show(at..at, None, true, said);
                PaneOutcome::Consumed
            }
            PaneMsg::LoadFailed { path, error } => {
                self.doc = None;
                self.error = Some(format!("Cannot open {}: {error}", path.display()));
                PaneOutcome::Consumed
            }
            _ => PaneOutcome::Ignored,
        }
    }

    fn command(&mut self, cmd: PaneCommand) -> PaneOutcome {
        let Some(doc) = self.doc.clone() else {
            return PaneOutcome::Ignored;
        };
        let mut doc = doc.borrow_mut();
        self.ed.sync(&doc);
        self.reveal = true;
        match cmd {
            PaneCommand::Save => return PaneOutcome::Request(Request::Save(doc.id)),
            PaneCommand::Find => self.ed.open_prompt(&doc, PromptKind::Find),
            PaneCommand::Replace => self.ed.open_prompt(&doc, PromptKind::Replace),
            PaneCommand::GotoLine => self.ed.open_prompt(&doc, PromptKind::GotoLine),
            PaneCommand::Undo => {
                self.ed.undo(&mut doc);
            }
            PaneCommand::Redo => {
                self.ed.redo(&mut doc);
            }
            PaneCommand::SelectAll => self.ed.select_all(&doc),
            PaneCommand::MoveLinesUp | PaneCommand::MoveLinesDown => {
                self.ed
                    .move_lines(&mut doc, cmd == PaneCommand::MoveLinesUp);
            }
            PaneCommand::DuplicateLines => self.ed.duplicate_lines(&mut doc),
            PaneCommand::ToggleComment => {
                if !self.ed.toggle_comment(&mut doc) {
                    return PaneOutcome::Action(Action::SetStatus {
                        text: "No comment marks known for this kind of file".into(),
                        level: hefest_tui_state::StatusLevel::Info,
                    });
                }
            }
            PaneCommand::NextProblem | PaneCommand::PrevProblem => {
                return self.goto_problem(&doc, cmd == PaneCommand::NextProblem);
            }
            PaneCommand::Suggest => self.suggest(&doc),
            PaneCommand::Info => return self.ask_info(&doc),
            PaneCommand::CopyMode
            | PaneCommand::SendPrefix
            | PaneCommand::Clear
            | PaneCommand::ListNotes
            | PaneCommand::SearchPast => {
                return PaneOutcome::Ignored;
            }
            PaneCommand::LineStory => {
                let (line, _) = self.ed.cursor_line_col(&doc);
                let by = self.blame.as_ref().and_then(|b| b.get(line)).cloned();
                return match (by, &doc.path) {
                    (Some(line), Some(path)) => {
                        PaneOutcome::Request(Request::Git(GitRequest::Story {
                            path: path.clone(),
                            line,
                            at: self.ed.primary().head,
                        }))
                    }
                    _ => PaneOutcome::Action(Action::SetStatus {
                        text: "Git knows nothing about this line yet".into(),
                        level: hefest_tui_state::StatusLevel::Info,
                    }),
                };
            }
            PaneCommand::Blame => {
                self.blame_on = !self.blame_on;
                if !self.blame_on {
                    return PaneOutcome::Consumed;
                }
                return match &doc.path {
                    Some(path) => {
                        PaneOutcome::Request(Request::Git(GitRequest::Blame(path.clone())))
                    }
                    None => PaneOutcome::Action(Action::SetStatus {
                        text: "Blame needs a saved file".into(),
                        level: hefest_tui_state::StatusLevel::Info,
                    }),
                };
            }
        }
        PaneOutcome::Consumed
    }

    fn cursor(&self) -> Option<Position> {
        self.cursor
    }

    fn take_wishes(&mut self) -> Vec<crate::pane::Wish> {
        std::mem::take(&mut self.assist.wishes)
    }

    fn waits_for(&self, number: u64) -> bool {
        self.assist.typing.waits_for(number)
    }

    fn shows_info(&self) -> bool {
        self.has_info()
    }

    fn pointed(&mut self, x: u16, y: u16, rests: bool) -> bool {
        let doc = self.doc.clone();
        doc.is_some_and(|d| self.point(x, y, rests, &d.borrow()))
    }

    fn status(&self) -> Option<PaneStatus> {
        let doc = self.doc.as_ref()?.borrow();
        let (line, col) = self.ed.cursor_line_col(&doc);
        let mut info = format!("Ln {}, Col {}", line + 1, col + 1);
        let n = self.ed.selection.len();
        if n > 1 {
            info.push_str(&format!(" · {n} cursors"));
        }
        info.push_str(&format!(
            " · {} · {} · {}",
            doc.encoding.label(),
            doc.line_ending.label(),
            doc.indent.label()
        ));
        let (errors, warnings, _) = diagnostic::counts(&self.diags);
        let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        match (errors, warnings) {
            (0, 0) => {}
            (e, 0) => info.push_str(&format!(" · {}", plural(e, "error"))),
            (0, w) => info.push_str(&format!(" · {}", plural(w, "warning"))),
            (e, w) => info.push_str(&format!(
                " · {}, {}",
                plural(e, "error"),
                plural(w, "warning")
            )),
        }
        match doc.lang {
            Some(lang) if doc.highlighting_disabled() => {
                info.push_str(&format!(" · {} (large file: no highlighting)", lang.name()));
            }
            Some(lang) => info.push_str(&format!(" · {}", lang.name())),
            None => info.push_str(" · plain text"),
        }
        let mode = self.ed.vim.as_ref().map(|v| {
            let pending = v.pending_keys();
            if pending.is_empty() {
                v.mode_label().to_string()
            } else {
                format!("{} {pending}", v.mode_label())
            }
        });
        Some(PaneStatus { mode, info })
    }

    fn doc(&self) -> Option<&Rc<RefCell<Document>>> {
        self.doc.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hefest_editor::DocId;

    fn pane(text: &str, name: &str) -> EditorPane {
        let mut p = EditorPane::new(false, true, SharedClipboard::default());
        let doc = Document::from_bytes(DocId(1), Some(name.into()), text.as_bytes()).unwrap();
        p.on_message(PaneMsg::Doc {
            doc: Rc::new(RefCell::new(doc)),
            line: None,
            col: 0,
        });
        p
    }

    #[test]
    fn line_commands_edit_the_document_or_say_why_not() {
        let mut p = pane("a\nb\n", "x.rs");
        for cmd in [
            PaneCommand::MoveLinesDown,
            PaneCommand::DuplicateLines,
            PaneCommand::ToggleComment,
            PaneCommand::MoveLinesUp,
        ] {
            assert!(matches!(p.command(cmd), PaneOutcome::Consumed), "{cmd:?}");
        }
        let text = |p: &EditorPane| p.doc.as_ref().unwrap().borrow().text().to_string();
        assert_eq!(text(&p), "b\n// a\na\n");

        let mut p = pane("a\n", "x.txt");
        assert!(matches!(
            p.command(PaneCommand::ToggleComment),
            PaneOutcome::Action(Action::SetStatus { .. })
        ));
        assert_eq!(text(&p), "a\n");
    }

    fn draw(p: &mut EditorPane, w: u16, h: u16) -> Buffer {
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
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        p.render(area, &mut buf, &ctx);
        buf
    }

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    #[test]
    fn text_stays_put_when_lines_become_changed() {
        let mut p = pane("one\ntwo\n", "a.txt");
        let before = row(&draw(&mut p, 30, 4), 0);
        let version = p.doc.as_ref().unwrap().borrow().version();
        let marks: LineMarks = std::sync::Arc::new(vec![(0..1, hefest_diff::Mark::Modified)]);
        p.on_message(PaneMsg::Marks { version, marks });
        let after = row(&draw(&mut p, 30, 4), 0);
        let text_at = |r: &str| r[..r.find("one").unwrap()].chars().count();
        assert_eq!(text_at(&before), text_at(&after), "{before:?} → {after:?}");
        assert_ne!(before, after, "the mark is drawn");
    }

    #[test]
    fn what_git_said_goes_with_the_file() {
        let mut p = pane("one\n", "a.txt");
        let clean = row(&draw(&mut p, 60, 4), 0);
        let marks: LineMarks = std::sync::Arc::new(vec![(0..1, hefest_diff::Mark::Added)]);
        p.on_message(PaneMsg::Marks { version: 0, marks });
        p.command(PaneCommand::Blame);
        let who = std::sync::Arc::new(vec![BlameLine::uncommitted()]);
        p.on_message(PaneMsg::Blame(Some(who)));
        assert!(row(&draw(&mut p, 60, 4), 0).contains("not committed yet"));
        let other = Document::from_bytes(DocId(2), Some("b.txt".into()), b"one\n").unwrap();
        p.on_message(PaneMsg::Doc {
            doc: Rc::new(RefCell::new(other)),
            line: None,
            col: 0,
        });
        assert_eq!(row(&draw(&mut p, 60, 4), 0), clean);
    }

    #[test]
    fn find_bar_counts_and_has_buttons() {
        let mut p = pane("foo bar\nfoo\nbaz foo\n", "a.txt");
        p.handle_key(Key::ctrl('f'));
        for c in "foo".chars() {
            p.handle_key(Key::char(c));
        }
        let buf = draw(&mut p, 70, 6);
        let bar = row(&buf, 5);
        assert!(bar.contains("Find: foo") && bar.contains("1/3"), "{bar}");
        assert!(
            bar.contains(" ↑ ") && bar.contains(" Aa ") && bar.contains(" × "),
            "{bar}"
        );
        // Next by clicking ↓, then the counter follows.
        let (r, _) = *p
            .bar_buttons
            .iter()
            .find(|(_, b)| *b == BarButton::Next)
            .unwrap();
        let click = Mouse {
            kind: MouseKind::Down(MouseButton::Left),
            x: r.x + 1,
            y: r.y,
            mods: hefest_core::Mods::NONE,
        };
        p.handle_mouse(click, 1);
        assert!(row(&draw(&mut p, 70, 6), 5).contains("2/3"));
        // Scrollbar markers on the right edge.
        let marks = (0..5).filter(|&y| buf[(69, y)].symbol() != " ").count();
        assert!(marks >= 2, "markers");
        // Close by clicking ×.
        let (r, _) = *p
            .bar_buttons
            .iter()
            .find(|(_, b)| *b == BarButton::Close)
            .unwrap();
        p.handle_mouse(
            Mouse {
                x: r.x + 1,
                ..click
            },
            1,
        );
        assert!(p.ed.prompt.is_none());
    }

    #[test]
    fn ctrl_click_goes_to_the_definition_of_the_clicked_name() {
        let mut p = pane("let x = parse();\n", "a.rs");
        draw(&mut p, 40, 3);
        let t = p.text_area;
        let mut mods = hefest_core::Mods::NONE;
        mods.ctrl = true;
        let out = p.handle_mouse(
            Mouse {
                kind: MouseKind::Down(MouseButton::Left),
                x: t.x + 10,
                y: t.y,
                mods,
            },
            1,
        );
        assert_eq!(out, PaneOutcome::Action(Action::GotoDefinition));
        assert_eq!(p.search_seed(true).as_deref(), Some("parse"));
    }

    #[test]
    fn other_uses_of_the_word_under_the_cursor_are_marked() {
        let mut p = pane("ab x abc ab\n", "a.txt");
        let theme = crate::theme::Theme::new(hefest_core::config::ThemeName::Dark, true);
        let buf = draw(&mut p, 40, 3);
        let x0 = p.text_area.x;
        let bg = |x: u16| buf[(x0 + x, 0)].bg;
        assert_eq!(bg(9), theme.occurrence_bg, "whole word 'ab' at the end");
        assert_ne!(bg(5), theme.occurrence_bg, "'abc' is another name");
    }

    #[test]
    fn typing_marks_dirty_and_save_requests_io() {
        let mut p = pane("abc\n", "a.txt");
        assert_eq!(p.title(), "a.txt");
        p.handle_key(Key::char('x'));
        assert_eq!(p.title(), "a.txt ●");
        assert_eq!(
            p.handle_key(Key::ctrl('s')),
            PaneOutcome::Request(Request::Save(DocId(1)))
        );
        assert_eq!(
            p.command(PaneCommand::Save),
            PaneOutcome::Request(Request::Save(DocId(1)))
        );
    }

    #[test]
    fn status_shows_position_and_file_format() {
        let p = pane("a\r\nb\r\n", "x.rs");
        let s = p.status().unwrap();
        assert_eq!(s.info, "Ln 1, Col 1 · UTF-8 · CRLF · Spaces: 4 · Rust");
        assert_eq!(s.mode, None);
    }

    #[test]
    fn mouse_maps_cells_to_text_positions() {
        let mut p = pane("fn main() {\n\tlet x = 1;\n}\n", "a.rs");
        // As if rendered at (10, 5): 4-column gutter, text from x = 14.
        p.text_area = Rect::new(14, 5, 40, 10);
        p.gutter_area = Rect::new(10, 5, 4, 10);
        let m = |kind, x, y| Mouse {
            kind,
            x,
            y,
            mods: Default::default(),
        };
        let down = MouseKind::Down(MouseButton::Left);
        p.handle_mouse(m(down, 17, 5), 1);
        assert_eq!(p.ed.primary().head, 3);
        // The tab is 4 columns wide: column 5 of line 2 is the 'e' of "let".
        p.handle_mouse(m(down, 19, 6), 1);
        assert_eq!(
            p.ed.cursor_line_col(&p.doc.as_ref().unwrap().borrow()),
            (1, 2)
        );
        p.handle_mouse(m(MouseKind::Drag(MouseButton::Left), 30, 7), 1);
        let r = p.ed.primary();
        assert_eq!(
            (r.anchor, r.head),
            (14, 25),
            "drag past the line end stops at it"
        );
        p.handle_mouse(m(MouseKind::Up(MouseButton::Left), 30, 7), 1);
        // Gutter click selects the whole line.
        p.handle_mouse(m(down, 11, 5), 1);
        let r = p.ed.primary();
        assert_eq!((r.anchor, r.head), (0, 12));
    }

    #[test]
    fn printable_never_emits_control_chars() {
        assert_eq!(printable('\u{1b}', true), "␛");
        assert_eq!(printable('\u{1b}', false), "?");
        assert_eq!(printable('\u{7f}', false), "?");
        assert_eq!(printable('é', false), "é");
    }

    fn problem(
        start: (usize, usize),
        end: (usize, usize),
        severity: Severity,
        msg: &str,
    ) -> Diagnostic {
        Diagnostic {
            start,
            end,
            severity,
            message: msg.into(),
            source: Some("rustc".into()),
            code: None,
        }
    }

    #[test]
    fn problems_are_underlined_colored_and_explained() {
        let mut p = pane("let x = 1;\nfoo();\nok\n", "a.rs");
        p.on_message(PaneMsg::Diagnostics(Arc::new(vec![
            problem((0, 4), (0, 5), Severity::Error, "mismatched types\nmore"),
            problem((1, 99), (1, 99), Severity::Warning, "unused result"),
            problem((2, 0), (2, 2), Severity::Hint, "a hint"),
        ])));
        let theme = crate::theme::Theme::new(hefest_core::config::ThemeName::Dark, true);
        let buf = draw(&mut p, 60, 4);
        let text_x = row(&buf, 0).find("let").unwrap() as u16;
        let x_cell = &buf[(text_x + 4, 0)];
        assert!(x_cell.modifier.contains(Modifier::UNDERLINED));
        assert_eq!(x_cell.underline_color, theme.error);
        assert!(!buf[(text_x, 0)].modifier.contains(Modifier::UNDERLINED));
        assert!(
            row(&buf, 0).contains("let x = 1;  · mismatched types [rustc]"),
            "{:?}",
            row(&buf, 0)
        );
        // The line number shows the worst problem's color.
        let digit = row(&buf, 0).find('1').unwrap() as u16;
        assert_eq!(buf[(digit, 0)].fg, theme.error);
        // A point past the line's end marks its last char.
        let last = &buf[(text_x + 5, 1)];
        assert_eq!(last.symbol(), ";");
        assert_eq!(last.underline_color, theme.warn);
        assert!(row(&buf, 1).contains("· unused result"));
        // Hints are underlined quietly, without a message or a colored number.
        assert!(buf[(text_x, 2)].modifier.contains(Modifier::UNDERLINED));
        assert!(!row(&buf, 2).contains("a hint"));
        assert_eq!(
            p.status()
                .unwrap()
                .info
                .matches("1 error, 1 warning")
                .count(),
            1
        );

        // F8 goes from problem to problem, wrapping, and explains each in the status line.
        let status = |out: PaneOutcome| match out {
            PaneOutcome::Action(Action::SetStatus { text, .. }) => text,
            other => panic!("{other:?}"),
        };
        let at = |p: &EditorPane| p.ed.cursor_line_col(&p.doc.as_ref().unwrap().borrow());
        assert_eq!(
            status(p.command(PaneCommand::NextProblem)),
            "error: mismatched types more [rustc]"
        );
        assert_eq!(at(&p), (0, 4));
        assert!(status(p.command(PaneCommand::NextProblem)).starts_with("warning: unused"));
        assert_eq!(at(&p).0, 1);
        p.command(PaneCommand::NextProblem);
        assert_eq!(at(&p), (2, 0));
        p.command(PaneCommand::NextProblem);
        assert_eq!(at(&p), (0, 4), "wraps to the first");
        p.command(PaneCommand::PrevProblem);
        assert_eq!(at(&p), (2, 0), "and back to the last");

        // A clean file says so.
        p.on_message(PaneMsg::Diagnostics(Arc::default()));
        assert_eq!(
            status(p.command(PaneCommand::NextProblem)),
            "No problems in this file"
        );
        assert!(!p.status().unwrap().info.contains("error"));
    }
}
