//! Project-wide search: a query line and a streaming list of results.

use hefest_core::model::files::Places;
use hefest_core::model::find::{Hit, SearchQuery};
use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_tui_state::Action;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::pane::{Pane, PaneMsg, PaneOutcome, RenderCtx, Request};

#[derive(Debug, Default)]
pub struct SearchPane {
    query: String,
    regex: bool,
    /// `None` = smart case.
    case_sensitive: Option<bool>,
    whole_word: bool,
    /// File mask carried over from the Find in Files popup.
    mask: String,
    /// Only in these of several folders.
    folders: Vec<String>,
    in_results: bool,
    places: Option<Places>,
    hits: Vec<Hit>,
    selected: usize,
    scroll: usize,
    height: usize,
    generation: u64,
    running: bool,
    summary: Option<String>,
    error: Option<String>,
    cursor: Option<Position>,
    /// Input line and result list from the last render, for mouse hits.
    input_area: Rect,
    list_area: Rect,
    reveal: bool,
}

impl SearchPane {
    pub fn new() -> Self {
        Self::default()
    }

    fn query(&self) -> SearchQuery {
        SearchQuery {
            pattern: self.query.clone(),
            regex: self.regex,
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            mask: self.mask.clone(),
            folders: self.folders.clone(),
        }
    }

    fn open_selected(&self) -> PaneOutcome {
        match (self.hits.get(self.selected), &self.places) {
            (Some(hit), Some(places)) => PaneOutcome::Action(Action::OpenFile {
                path: places.abs(&hit.rel),
                line: Some(hit.line.saturating_sub(1)),
            }),
            _ => PaneOutcome::Consumed,
        }
    }

    fn input_key(&mut self, key: Key) -> PaneOutcome {
        match key.code {
            KeyCode::Char('r') if key.mods.alt => self.regex = !self.regex,
            KeyCode::Char('w') if key.mods.alt => self.whole_word = !self.whole_word,
            KeyCode::Char('c') if key.mods.alt => {
                self.case_sensitive = match self.case_sensitive {
                    None => Some(true),
                    Some(true) => Some(false),
                    Some(false) => None,
                }
            }
            KeyCode::Char('p') if key.mods.alt => {
                let now = self.folders.first().map(String::as_str);
                let next = self.places.as_ref().and_then(|p| p.after(now));
                self.folders = next.into_iter().collect();
            }
            KeyCode::Char('u') if key.mods.ctrl => self.query.clear(),
            KeyCode::Char(c) if !key.mods.ctrl && !key.mods.alt => self.query.push(c),
            KeyCode::Backspace => {
                self.query.pop();
            }
            KeyCode::Enter if !self.query.is_empty() => {
                self.error = None;
                return PaneOutcome::Request(Request::Search(self.query()));
            }
            KeyCode::Down | KeyCode::Tab if !self.hits.is_empty() => self.in_results = true,
            KeyCode::Esc if self.running => return PaneOutcome::Request(Request::CancelSearch),
            KeyCode::Esc => return PaneOutcome::Request(Request::Close),
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn results_key(&mut self, key: Key) -> PaneOutcome {
        if key.mods.ctrl || key.mods.alt {
            return PaneOutcome::Ignored;
        }
        let last = self.hits.len().saturating_sub(1);
        let page = self.height.saturating_sub(2).max(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') if self.selected == 0 => self.in_results = false,
            KeyCode::Up | KeyCode::Char('k') => self.selected -= 1,
            KeyCode::PageDown => self.selected = (self.selected + page).min(last),
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.selected = last,
            KeyCode::Enter | KeyCode::Char('o') => return self.open_selected(),
            KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('/') => {
                self.in_results = false
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    /// Inserts one file's hits (already in line order) keeping results sorted by path.
    fn insert_hits(&mut self, batch: Vec<Hit>) {
        let Some(first) = batch.first() else { return };
        let pos = self.hits.partition_point(|h| h.rel < first.rel);
        let keep = self
            .hits
            .get(self.selected)
            .map(|h| (h.rel.clone(), h.line));
        self.hits.splice(pos..pos, batch);
        if self.in_results
            && let Some(k) = keep
            && let Some(i) = self
                .hits
                .iter()
                .position(|h| (&h.rel, h.line) == (&k.0, k.1))
        {
            self.selected = i;
        }
    }
}

impl Pane for SearchPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Search
    }

    fn title(&self) -> String {
        if self.running {
            "Search (running…)".to_string()
        } else {
            "Search".to_string()
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        self.height = usize::from(area.height);
        self.cursor = None;
        let flag = |on: bool, s: &'static str| {
            if on {
                Span::styled(s, Style::new().fg(t.badge_fg).bg(t.accent))
            } else {
                Span::styled(s, Style::new().fg(t.dim))
            }
        };
        let label = Span::styled(format!("{} ", ctx.glyphs.prompt), t.key_hint());
        let input = Line::from(vec![
            label.clone(),
            Span::styled(self.query.clone(), t.text().add_modifier(Modifier::BOLD)),
        ]);
        let input_w = input.width() as u16;
        self.input_area = Rect::new(area.x, area.y, area.width, 1);
        input.render(self.input_area, buf);
        let some = self.places.as_ref().map(|p| p.some_of(&self.folders));
        let some = some.unwrap_or_default();
        let several = self.places.as_ref().is_some_and(Places::many);
        let names: Vec<&str> = some.iter().map(|p| p.name.as_str()).collect();
        let mut flags = vec![
            flag(self.regex, ".*"),
            Span::raw(" "),
            flag(self.case_sensitive == Some(true), "Aa"),
            Span::raw(" "),
            flag(self.whole_word, "W"),
            Span::styled(" alt+r alt+c alt+w", t.dimmed()),
        ];
        if several {
            let (text, style) = match names.is_empty() {
                true => ("all folders".into(), Style::new().fg(t.dim)),
                false => {
                    let on = Style::new().fg(t.badge_fg).bg(t.accent);
                    (format!("in {}", names.join(", ")), on)
                }
            };
            flags.splice(
                0..0,
                [
                    Span::styled(text, style),
                    Span::styled(" alt+p  ", t.dimmed()),
                ],
            );
        }
        let flags = Line::from(flags);
        if area.width > input_w + flags.width() as u16 + 2 {
            flags
                .right_aligned()
                .render(Rect::new(area.x, area.y, area.width, 1), buf);
        }
        if ctx.focused && !self.in_results {
            self.cursor = Some(Position::new(
                (area.x + input_w).min(area.right().saturating_sub(1)),
                area.y,
            ));
        }
        if area.height < 2 {
            return;
        }
        let summary = if let Some(e) = &self.error {
            Line::styled(e.clone(), Style::new().fg(t.error))
        } else if let Some(s) = &self.summary {
            Line::styled(s.clone(), t.dimmed())
        } else if self.running {
            Line::styled(format!("Searching{}", ctx.glyphs.ellipsis), t.dimmed())
        } else {
            Line::styled(
                "Type a query and press Enter. Results: ↑↓ and Enter to open.",
                t.dimmed(),
            )
        };
        summary.render(Rect::new(area.x, area.y + 1, area.width, 1), buf);

        let list = Rect::new(
            area.x,
            area.y + 2,
            area.width,
            area.height.saturating_sub(2),
        );
        self.list_area = list;
        let h = usize::from(list.height).max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + h {
            self.scroll = self.selected + 1 - h;
        }
        for (i, hit) in self.hits.iter().enumerate().skip(self.scroll).take(h) {
            let y = list.y + (i - self.scroll) as u16;
            let row = Rect::new(list.x, y, list.width, 1);
            let selected = i == self.selected && self.in_results;
            let base = if selected {
                Style::new().bg(t.selection_bg).fg(t.fg)
            } else {
                t.text()
            };
            buf.set_style(row, base);
            let mut spans = vec![
                Span::styled(hit.rel.as_str(), base.fg(t.accent)),
                Span::styled(format!(":{}  ", hit.line), base.fg(t.dim)),
            ];
            let used: usize = spans.iter().map(Span::width).sum();
            let room = usize::from(row.width).saturating_sub(used);
            spans.extend(crate::find::match_spans(hit, room, base, t, ctx.glyphs));
            Line::from(spans).render(row, buf);
        }
    }

    fn handle_mouse(&mut self, mouse: Mouse, _clicks: u8) -> PaneOutcome {
        let at = (mouse.x, mouse.y).into();
        match mouse.kind {
            MouseKind::ScrollDown => self.scroll += 3,
            MouseKind::ScrollUp => self.scroll = self.scroll.saturating_sub(3),
            MouseKind::Down(MouseButton::Left) if self.input_area.contains(at) => {
                self.in_results = false;
            }
            MouseKind::Down(MouseButton::Left) if self.list_area.contains(at) => {
                let i = self.scroll + usize::from(mouse.y - self.list_area.y);
                if i < self.hits.len() {
                    self.selected = i;
                    self.in_results = true;
                    return self.open_selected();
                }
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        self.reveal = true;
        if self.in_results {
            self.results_key(key)
        } else {
            self.input_key(key)
        }
    }

    fn handle_paste(&mut self, text: &str) -> PaneOutcome {
        self.query.extend(text.chars().filter(|c| !c.is_control()));
        self.in_results = false;
        PaneOutcome::Consumed
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::Index(index) => {
                let now = index.places();
                // Another folder was added or taken out: the files are called otherwise.
                if let Some(before) = self.places.as_ref().filter(|p| *p != now) {
                    self.hits.retain_mut(|h| {
                        let name = now.renamed(before, &h.rel);
                        name.map(|n| h.rel = n).is_some()
                    });
                    self.selected = self.selected.min(self.hits.len().saturating_sub(1));
                }
                self.places = Some(now.clone());
            }
            PaneMsg::ShowResults { query, hits } => {
                self.generation += 1;
                self.query = query.pattern;
                self.regex = query.regex;
                self.case_sensitive = query.case_sensitive;
                self.whole_word = query.whole_word;
                self.mask = query.mask;
                self.folders = query.folders;
                self.hits = hits;
                self.selected = 0;
                self.scroll = 0;
                self.running = false;
                self.error = None;
                self.in_results = !self.hits.is_empty();
                self.summary = Some(format!(
                    "{} results (from Find in Files; enter re-runs the search)",
                    self.hits.len()
                ));
            }
            PaneMsg::SearchStarted(generation) => {
                self.generation = generation;
                self.hits.clear();
                self.selected = 0;
                self.scroll = 0;
                self.running = true;
                self.summary = None;
                self.error = None;
            }
            PaneMsg::SearchHits(generation, hits) if generation == self.generation => {
                self.insert_hits(hits)
            }
            PaneMsg::SearchDone(generation, result) if generation == self.generation => {
                self.running = false;
                match result {
                    Ok(stats) => {
                        let files = self
                            .hits
                            .iter()
                            .map(|h| h.rel.as_str())
                            .collect::<std::collections::HashSet<_>>()
                            .len();
                        let plural = |n: usize, one: &str, many: &str| {
                            format!("{n} {}", if n == 1 { one } else { many })
                        };
                        let mut s = format!(
                            "{} in {} ({} searched)",
                            plural(self.hits.len(), "result", "results"),
                            plural(files, "file", "files"),
                            stats.files_searched
                        );
                        if stats.truncated {
                            s.push_str(", stopped at the result limit");
                        }
                        if stats.cancelled {
                            s.push_str(", cancelled");
                        }
                        self.summary = Some(s);
                    }
                    Err(e) => self.error = Some(e),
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

    fn hit(rel: &str, line: usize) -> Hit {
        Hit {
            rel: rel.into(),
            line,
            col: 0,
            text: "x".into(),
            ranges: vec![0..1],
        }
    }

    #[test]
    fn one_folder_can_be_searched_alone() {
        let mut p = SearchPane::new();
        let two = Places::new("/web".into(), vec!["/api".into()]);
        let index = hefest_core::model::files::FileIndex::of(two);
        p.on_message(PaneMsg::Index(std::sync::Arc::new(index)));
        p.handle_paste("fn");
        for want in [vec!["web"], vec!["api"], vec![]] {
            p.handle_key(Key::new(KeyCode::Char('p'), hefest_core::Mods::ALT));
            let asked = p.handle_key(Key::plain(KeyCode::Enter));
            let PaneOutcome::Request(Request::Search(q)) = asked else {
                panic!("nothing asked")
            };
            assert_eq!(q.folders, want);
        }
    }

    #[test]
    fn query_enter_requests_search_and_results_open_files() {
        let mut p = SearchPane::new();
        p.on_message(PaneMsg::Index(std::sync::Arc::new(
            hefest_core::model::files::FileIndex::empty("/w".into()),
        )));
        for c in "fn ".chars() {
            p.handle_key(Key::char(c));
        }
        p.handle_key(Key::new(KeyCode::Char('r'), hefest_core::Mods::ALT));
        let out = p.handle_key(Key::plain(KeyCode::Enter));
        assert_eq!(
            out,
            PaneOutcome::Request(Request::Search(SearchQuery {
                pattern: "fn ".into(),
                regex: true,
                case_sensitive: None,
                ..Default::default()
            }))
        );
        p.on_message(PaneMsg::SearchStarted(3));
        p.on_message(PaneMsg::SearchHits(3, vec![hit("b.rs", 1), hit("b.rs", 9)]));
        p.on_message(PaneMsg::SearchHits(3, vec![hit("a.rs", 4)]));
        p.on_message(PaneMsg::SearchHits(2, vec![hit("stale.rs", 1)]));
        let order: Vec<_> = p.hits.iter().map(|h| (h.rel.as_str(), h.line)).collect();
        assert_eq!(order, vec![("a.rs", 4), ("b.rs", 1), ("b.rs", 9)]);
        p.handle_key(Key::plain(KeyCode::Down));
        p.handle_key(Key::plain(KeyCode::Down));
        assert_eq!(
            p.handle_key(Key::plain(KeyCode::Enter)),
            PaneOutcome::Action(Action::OpenFile {
                path: "/w/b.rs".into(),
                line: Some(0)
            })
        );
    }
}
