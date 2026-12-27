//! The "go to file" overlay: fuzzy matching over the workspace index with nucleo, which
//! matches on background threads so typing never waits for large repositories.

use std::path::PathBuf;
use std::sync::Arc;

use hefest_core::model::files::FileIndex;
use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind};
use nucleo::pattern::{CaseMatching, Normalization};
use nucleo::{Config, Matcher, Nucleo};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Widget};

use crate::theme::{Glyphs, Theme};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinderOutcome {
    Continue,
    Close,
    /// Open this file, optionally at a 0-based line (from a `path:42` query).
    Open {
        path: PathBuf,
        line: Option<usize>,
    },
}

pub struct Finder {
    nucleo: Nucleo<String>,
    matcher: Matcher,
    index: Arc<FileIndex>,
    query: String,
    /// The part of the query used for matching (without a `:line` suffix).
    pattern: String,
    selected: u32,
    /// Popup and list areas from the last render, and the index of the first visible row.
    popup: Rect,
    list: Rect,
    first_row: u32,
}

impl std::fmt::Debug for Finder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Finder")
            .field("query", &self.query)
            .finish_non_exhaustive()
    }
}

/// Splits `src/main.rs:42` into the path part and a 0-based line.
fn split_line(query: &str) -> (&str, Option<usize>) {
    if let Some((path, line)) = query.rsplit_once(':')
        && !line.is_empty()
        && let Ok(n) = line.parse::<usize>()
    {
        return (path, Some(n.saturating_sub(1)));
    }
    (query, None)
}

impl Finder {
    /// `notify` runs on a matcher thread whenever new results are ready; it should wake
    /// the UI loop for a redraw.
    pub fn new(index: Arc<FileIndex>, notify: Arc<dyn Fn() + Sync + Send>) -> Self {
        let nucleo = Nucleo::new(Config::DEFAULT.match_paths(), notify, None, 1);
        let injector = nucleo.injector();
        for f in index.files() {
            injector.push(f.clone(), |s, cols| cols[0] = s.as_str().into());
        }
        Self {
            nucleo,
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            index,
            query: String::new(),
            pattern: String::new(),
            selected: 0,
            popup: Rect::default(),
            list: Rect::default(),
            first_row: 0,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    fn set_query(&mut self, query: String) {
        let (pattern, _) = split_line(&query);
        let pattern = pattern.to_string();
        if pattern != self.pattern {
            let append = pattern.starts_with(&self.pattern);
            self.nucleo.pattern.reparse(
                0,
                &pattern,
                CaseMatching::Smart,
                Normalization::Smart,
                append,
            );
            self.pattern = pattern;
            self.selected = 0;
        }
        self.query = query;
    }

    /// Lets the matcher publish results. Call once per frame while the finder is open.
    pub fn tick(&mut self) {
        self.nucleo.tick(10);
        let n = self.nucleo.snapshot().matched_item_count();
        self.selected = self.selected.min(n.saturating_sub(1));
    }

    pub fn matched(&self) -> u32 {
        self.nucleo.snapshot().matched_item_count()
    }

    fn selected_path(&self) -> Option<String> {
        let snap = self.nucleo.snapshot();
        if self.selected >= snap.matched_item_count() {
            return None;
        }
        snap.get_matched_item(self.selected).map(|i| i.data.clone())
    }

    pub fn paste(&mut self, text: &str) {
        let mut q = self.query.clone();
        q.extend(text.chars().filter(|c| !c.is_control()));
        self.set_query(q);
    }

    pub fn handle_key(&mut self, key: Key) -> FinderOutcome {
        let ctrl = key.mods.ctrl;
        let n = self.matched();
        let mv = |sel: u32, d: i64| -> u32 {
            if n == 0 {
                0
            } else {
                (i64::from(sel) + d).clamp(0, i64::from(n) - 1) as u32
            }
        };
        match key.code {
            KeyCode::Esc => return FinderOutcome::Close,
            KeyCode::Char('c' | 'o') if ctrl => return FinderOutcome::Close,
            KeyCode::Enter => {
                self.tick();
                let (_, line) = split_line(&self.query);
                return match self.selected_path() {
                    Some(rel) => FinderOutcome::Open {
                        path: self.index.abs(&rel),
                        line,
                    },
                    None => FinderOutcome::Continue,
                };
            }
            KeyCode::Up | KeyCode::BackTab => self.selected = mv(self.selected, -1),
            KeyCode::Down | KeyCode::Tab => self.selected = mv(self.selected, 1),
            KeyCode::Char('p' | 'k') if ctrl => self.selected = mv(self.selected, -1),
            KeyCode::Char('n' | 'j') if ctrl => self.selected = mv(self.selected, 1),
            KeyCode::PageUp => self.selected = mv(self.selected, -10),
            KeyCode::PageDown => self.selected = mv(self.selected, 10),
            KeyCode::Char('u') if ctrl => self.set_query(String::new()),
            KeyCode::Backspace => {
                let mut q = self.query.clone();
                q.pop();
                self.set_query(q);
            }
            KeyCode::Char(c) if !ctrl && !key.mods.alt => {
                let mut q = self.query.clone();
                q.push(c);
                self.set_query(q);
            }
            _ => {}
        }
        FinderOutcome::Continue
    }

    /// Click a row to open it, click outside to close, wheel to move the selection.
    pub fn handle_mouse(&mut self, mouse: Mouse) -> FinderOutcome {
        let at = (mouse.x, mouse.y).into();
        match mouse.kind {
            MouseKind::ScrollDown => self.handle_key(Key::plain(KeyCode::Down)),
            MouseKind::ScrollUp => self.handle_key(Key::plain(KeyCode::Up)),
            MouseKind::Down(MouseButton::Left) if !self.popup.contains(at) => FinderOutcome::Close,
            MouseKind::Down(MouseButton::Left) if self.list.contains(at) => {
                let i = self.first_row + u32::from(mouse.y - self.list.y);
                if i < self.matched() {
                    self.selected = i;
                    self.handle_key(Key::plain(KeyCode::Enter))
                } else {
                    FinderOutcome::Continue
                }
            }
            _ => FinderOutcome::Continue,
        }
    }

    /// Draws the popup over `body`. Returns the input cursor position.
    pub fn render(
        &mut self,
        body: Rect,
        buf: &mut Buffer,
        theme: &Theme,
        glyphs: &Glyphs,
    ) -> Option<Position> {
        self.tick();
        let width = body.width.saturating_sub(4).min(96);
        let max_rows = body.height.saturating_sub(4).min(18);
        if width < 20 || max_rows < 1 {
            return None;
        }
        let snap = self.nucleo.snapshot();
        let matched = snap.matched_item_count();
        let rows = (matched as u16).clamp(1, max_rows);
        let height = rows + 3;
        let area = Rect::new(
            body.x + (body.width - width) / 2,
            body.y + (body.height.saturating_sub(height) / 4).min(3),
            width,
            height,
        );
        self.popup = area;
        let popup = Style::new().bg(theme.popup_bg).fg(theme.fg);
        Clear.render(area, buf);
        buf.set_style(area, popup);
        let block = Block::bordered()
            .border_set(glyphs.border_focused)
            .border_style(Style::new().fg(theme.border_focused).bg(theme.popup_bg))
            .title(Line::styled(" Go to file ", theme.heading()))
            .title_bottom(
                Line::styled(
                    format!(" {}/{} ", matched, snap.item_count()),
                    theme.dimmed(),
                )
                .right_aligned(),
            );
        let inner = block.inner(area);
        block.render(area, buf);

        let prompt = format!(" {} ", glyphs.prompt);
        let input = Line::from(vec![
            Span::styled(prompt.clone(), theme.key_hint()),
            Span::styled(
                self.query.clone(),
                theme.text().add_modifier(Modifier::BOLD),
            ),
        ]);
        let cursor_x = inner.x + input.width() as u16;
        input.render(Rect::new(inner.x, inner.y, inner.width, 1), buf);
        let list = Rect::new(
            inner.x,
            inner.y + 1,
            inner.width,
            inner.height.saturating_sub(1),
        );
        if matched == 0 {
            let msg = if snap.item_count() == 0 {
                "   No files indexed yet"
            } else {
                "   No matching files"
            };
            Line::styled(msg, theme.dimmed()).render(list, buf);
        } else {
            let visible = u32::from(list.height);
            let start = self.selected.saturating_sub(visible.saturating_sub(1));
            self.first_row = start;
            let end = (start + visible).min(matched);
            let pattern = snap.pattern().column_pattern(0);
            let mut indices = Vec::new();
            for (row, item) in snap.matched_items(start..end).enumerate() {
                let i = start + row as u32;
                let y = list.y + row as u16;
                let row_area = Rect::new(list.x, y, list.width, 1);
                let selected = i == self.selected;
                let base = if selected {
                    popup.bg(theme.selection_bg).add_modifier(Modifier::BOLD)
                } else {
                    popup
                };
                buf.set_style(row_area, base);
                indices.clear();
                pattern.indices(
                    item.matcher_columns[0].slice(..),
                    &mut self.matcher,
                    &mut indices,
                );
                indices.sort_unstable();
                indices.dedup();
                let marker = match (selected, glyphs.unicode) {
                    (true, true) => " ▸ ",
                    (true, false) => " > ",
                    _ => "   ",
                };
                let mut spans = vec![Span::styled(marker, base)];
                // Dim the directory part so the file name stands out.
                let name_start = item.data.rfind('/').map_or(0, |i| i + 1);
                for (ci, ch) in item.data.chars().enumerate() {
                    let mut style = if item
                        .data
                        .char_indices()
                        .nth(ci)
                        .is_some_and(|(b, _)| b < name_start)
                    {
                        base.fg(theme.dim)
                    } else {
                        base
                    };
                    if indices.binary_search(&(ci as u32)).is_ok() {
                        style = style.fg(theme.matched).add_modifier(Modifier::UNDERLINED);
                    }
                    spans.push(Span::styled(ch.to_string(), style));
                }
                Line::from(spans).render(row_area, buf);
            }
        }
        Some(Position::new(
            cursor_x.min(inner.right().saturating_sub(1)),
            inner.y,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn finder() -> Finder {
        let mut idx = FileIndex::empty(PathBuf::from("/w"));
        for f in [
            "src/main.rs",
            "src/editor/view.rs",
            "README.md",
            "docs/guide.md",
        ] {
            idx.insert(f.to_string());
        }
        Finder::new(Arc::new(idx), Arc::new(|| {}))
    }

    fn settle(f: &mut Finder) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let status = f.nucleo.tick(10);
            if !status.running {
                break;
            }
        }
    }

    #[test]
    fn fuzzy_match_and_open_with_line() {
        let mut f = finder();
        for c in "edview:12".chars() {
            f.handle_key(Key::char(c));
        }
        settle(&mut f);
        assert_eq!(f.matched(), 1);
        assert_eq!(
            f.handle_key(Key::plain(KeyCode::Enter)),
            FinderOutcome::Open {
                path: PathBuf::from("/w")
                    .join("src")
                    .join("editor")
                    .join("view.rs"),
                line: Some(11)
            }
        );
        assert_eq!(f.handle_key(Key::plain(KeyCode::Esc)), FinderOutcome::Close);
    }

    #[test]
    fn empty_query_lists_everything() {
        let mut f = finder();
        settle(&mut f);
        assert_eq!(f.matched(), 4);
        f.handle_key(Key::plain(KeyCode::Down));
        f.handle_key(Key::plain(KeyCode::Down));
        f.handle_key(Key::plain(KeyCode::Down));
        f.handle_key(Key::plain(KeyCode::Down));
        assert_eq!(f.selected, 3);
    }

    #[test]
    fn split_line_suffix() {
        assert_eq!(split_line("a.rs:10"), ("a.rs", Some(9)));
        assert_eq!(split_line("a.rs:"), ("a.rs:", None));
        assert_eq!(split_line("c:x"), ("c:x", None));
    }
}
