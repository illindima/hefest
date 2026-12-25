//! A file as what it is: a picture, an SVG, the pages of a PDF, or Markdown laid out.
//!
//! Pictures are drawn with half blocks, two pixels in every cell. The app reads and paints
//! them ([`Pane::wants_page`]); this pane only says what it needs.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use hefest_core::model::preview::Preview;
use hefest_core::{Action, Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_preview::Picture;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::pane::{Pane, PaneMsg, PaneOutcome, PreviewMsg, RenderCtx, Request};
use crate::theme::Theme;

mod text;

pub use text::Doc;
use text::Laid;

/// Pixels painted for each one that is shown, to each side: their mean is smoother.
const FINER: u32 = 4;
/// Pages are not painted wider.
const WIDEST: u32 = 8000;
/// A page of paper fills its pane up to this many columns.
const PAGE: f32 = 160.;
/// Lines of text are not longer.
const LINE: u16 = 100;
/// Painted pages that are kept.
const KEPT: usize = 6;
const STEP: f32 = 1.25;

#[derive(Debug, Default)]
pub struct PreviewPane {
    path: Option<PathBuf>,
    kind: Option<Preview>,
    error: Option<String>,
    loaded: bool,

    doc: Arc<Doc>,
    laid: Laid,
    /// `laid` is of the text before.
    stale: bool,
    /// The link the keys are on.
    link: Option<usize>,
    /// The heading or line to go to.
    go: Option<Go>,

    pages: Vec<(f32, f32)>,
    /// With the width that was asked for.
    painted: BTreeMap<usize, (u32, Picture)>,
    wants: Option<(usize, u32)>,
    /// 1: as fits.
    zoom: f32,

    /// The first row and column that are seen.
    top: usize,
    left: usize,
    area: Rect,
    dragged: Option<(u16, u16)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Go {
    Heading(String),
    Line(usize),
}

impl PreviewPane {
    pub fn new() -> Self {
        Self {
            zoom: 1.,
            ..Self::default()
        }
    }

    // ---- pages -------------------------------------------------------------------------

    /// How many columns a unit of the first page takes when it fits.
    fn fit(&self) -> f32 {
        let Some(&(w, h)) = self.pages.first() else {
            return 1.;
        };
        let (cols, rows) = (f32::from(self.area.width), f32::from(self.area.height));
        let whole = (cols / w.max(1.)).min(2. * rows / h.max(1.));
        match self.kind {
            Some(Preview::Pdf) => {
                let widest = self.pages.iter().fold(1f32, |a, p| a.max(p.0));
                cols.min(PAGE) / widest
            }
            Some(Preview::Vector) => whole,
            _ => whole.min(1.),
        }
    }

    /// Columns and rows a page takes.
    fn cells(&self, page: usize) -> (usize, usize) {
        let (w, h) = self.pages.get(page).copied().unwrap_or((1., 1.));
        let s = self.fit() * self.zoom;
        let cells = |n: f32| (n.ceil() as usize).max(1);
        (cells(w * s), cells(h * s / 2.))
    }

    /// The page at row `row` of the strip, and the row it begins at.
    fn page_at(&self, row: usize) -> (usize, usize) {
        let mut from = 0;
        for i in 0..self.pages.len() {
            let next = from + self.cells(i).1 + 1;
            if row < next || i + 1 == self.pages.len() {
                return (i, from);
            }
            from = next;
        }
        (0, 0)
    }

    fn page_top(&self, page: usize) -> usize {
        (0..page).map(|i| self.cells(i).1 + 1).sum()
    }

    fn rows(&self) -> usize {
        if self.kind == Some(Preview::Markdown) {
            return self.laid.rows.len();
        }
        self.page_top(self.pages.len()).saturating_sub(1)
    }

    fn zoom_to(&mut self, zoom: f32) {
        let (w, h) = (usize::from(self.area.width), usize::from(self.area.height));
        // As large as can be painted, as small as can be seen.
        let most = WIDEST as f32 / self.cells(0).0 as f32 * self.zoom;
        let zoom = zoom.clamp(0.1, most.max(1.));
        let by = zoom / self.zoom;
        let keep =
            |at: usize, half: usize| (((at + half) as f32 * by) as usize).saturating_sub(half);
        self.zoom = zoom;
        self.top = keep(self.top, h / 2);
        self.left = keep(self.left, w / 2);
    }

    fn draw_pages(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        self.wants = None;
        let cols = usize::from(area.width);
        for y in 0..area.height {
            let row = self.top + usize::from(y);
            let (page, from) = self.page_at(row);
            let (wide, high) = self.cells(page);
            if row - from >= high {
                continue; // Between two pages, or after the last.
            }
            let width = (wide as u32 * FINER).min(WIDEST);
            let there = self.painted.get(&page);
            if there.is_none_or(|p| p.0 != width) && self.wants.is_none() {
                self.wants = Some((page, width));
            }
            let Some((_, picture)) = there else { continue };
            // Which pixels lie under a cell. The upper half and the lower.
            let part = |i: usize, of: usize, size: u32| {
                let at = |i: usize| (i as f32 / of as f32 * size as f32) as u32;
                (at(i), at(i + 1))
            };
            let up = part((row - from) * 2, high * 2, picture.height);
            let down = part((row - from) * 2 + 1, high * 2, picture.height);
            let margin = cols.saturating_sub(wide) / 2;
            for x in 0..cols.min(wide) {
                let across = part(x + self.left, wide, picture.width);
                let (Some(a), Some(b)) = (picture.mean(across, up), picture.mean(across, down))
                else {
                    continue;
                };
                let cell = &mut buf[(area.x + (margin + x) as u16, area.y + y)];
                if ctx.glyphs.unicode {
                    cell.set_symbol("▀");
                    cell.set_style(Style::new().fg(color(a, ctx.theme)).bg(color(b, ctx.theme)));
                } else {
                    let mean = std::array::from_fn(|i| a[i].midpoint(b[i]));
                    cell.set_symbol(" ");
                    cell.set_style(Style::new().bg(color(mean, ctx.theme)));
                }
            }
        }
    }

    // ---- text --------------------------------------------------------------------------

    fn draw_text(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let room = area.width.saturating_sub(4).min(LINE);
        if self.laid.room != room || self.stale {
            // The block in front stays there.
            let line = self.laid.line_at(self.top);
            let within = line.map_or(0, |l| self.top as isize - self.laid.row_of(l) as isize);
            self.stale = false;
            self.laid = Laid::new(&self.doc, room, ctx.theme, ctx.glyphs);
            if let Some(line) = line {
                self.top = self.laid.row_of(line).saturating_add_signed(within);
            }
        }
        let to = match &self.go {
            Some(Go::Heading(name)) => self.doc.heading(name),
            Some(Go::Line(line)) => Some(*line),
            None => None,
        };
        if let Some(line) = to {
            self.top = self.laid.row_of(line);
        }
        if self.loaded {
            self.go = None;
        }
        self.top = self.top.min(self.last_top());
        let rows = self.laid.rows.iter().skip(self.top);
        for (y, row) in (area.y..area.bottom()).zip(rows) {
            let spans = row.cells.iter().map(|c| {
                let on = c.link.is_some() && c.link == self.link && ctx.focused;
                let look = if on {
                    c.style.add_modifier(Modifier::REVERSED)
                } else {
                    c.style
                };
                Span::styled(c.char.to_string(), look)
            });
            let line = Rect::new(
                area.x + 2.min(area.width),
                y,
                area.width.saturating_sub(2),
                1,
            );
            Line::from_iter(spans).render(line, buf);
        }
    }

    /// The next link after the one the keys are on, or after the first row.
    fn next_link(&mut self, back: bool) {
        let count = self.laid.links.len();
        if count == 0 {
            return;
        }
        let row_of = |l: usize| self.laid.links[l].1;
        let next = match (self.link, back) {
            (Some(l), false) => (l + 1) % count,
            (Some(l), true) => (l + count - 1) % count,
            (None, _) => (0..count).find(|l| row_of(*l) >= self.top).unwrap_or(0),
        };
        let row = row_of(next);
        let high = usize::from(self.area.height).max(1);
        if row < self.top || row >= self.top + high {
            self.top = row.saturating_sub(high / 3).min(self.last_top());
        }
        self.link = Some(next);
    }

    fn follow(&self, link: usize) -> PaneOutcome {
        match self.laid.links.get(link) {
            Some((to, _)) => PaneOutcome::Request(Request::Follow(to.clone())),
            None => PaneOutcome::Consumed,
        }
    }

    // ---- both --------------------------------------------------------------------------

    fn last_top(&self) -> usize {
        self.rows().saturating_sub(usize::from(self.area.height))
    }

    fn is_text(&self) -> bool {
        self.kind == Some(Preview::Markdown)
    }

    fn scroll(&mut self, down: isize, right: isize) {
        self.top = self.top.saturating_add_signed(down).min(self.last_top());
        if !self.is_text() {
            self.left = self.left.saturating_add_signed(right);
            self.keep_in_sight();
        }
    }

    fn keep_in_sight(&mut self) {
        let widest = (0..self.pages.len()).map(|i| self.cells(i).0).max();
        let most = widest
            .unwrap_or(0)
            .saturating_sub(usize::from(self.area.width));
        self.left = self.left.min(most);
        self.top = self.top.min(self.last_top());
    }

    /// What it is and what the keys do.
    fn hint(&self) -> String {
        let percent = (self.zoom * 100.).round();
        let what = match self.kind {
            Some(Preview::Pdf) if !self.pages.is_empty() => {
                let page = self.page_at(self.top).0 + 1;
                format!(" Page {page} of {}, {percent}%", self.pages.len())
            }
            Some(Preview::Picture | Preview::Vector) => match self.pages.first() {
                Some((w, h)) => format!(" {} x {}, {percent}%", w.round(), h.round()),
                None => String::new(),
            },
            _ => String::new(),
        };
        let mut keys = Vec::new();
        if !self.is_text() {
            keys.push("+/- zoom");
        }
        if self.kind == Some(Preview::Pdf) {
            keys.push("n/p page");
        }
        if !self.laid.links.is_empty() {
            keys.push("tab links");
        }
        if self.kind.is_some_and(Preview::is_text) {
            keys.push("e edit");
        }
        keys.push("o open outside");
        let gap = if what.is_empty() { " " } else { "  " };
        format!("{what}{gap}{}", keys.join(" · "))
    }
}

/// A colour of a picture, or the nearest one a terminal with 256 of them has.
fn color([r, g, b]: [u8; 3], t: &Theme) -> Color {
    if matches!(t.fg, Color::Rgb(..)) {
        return Color::Rgb(r, g, b);
    }
    // A cube of 6 steps to each side, and 24 greys.
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |c: u8| {
        let far = |i: &usize| STEPS[*i].abs_diff(c);
        (0..6).min_by_key(far).unwrap_or(0)
    };
    let (x, y, z) = (near(r), near(g), near(b));
    let far = |a: [u8; 3]| {
        let d = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
        d(a[0], r) + d(a[1], g) + d(a[2], b)
    };
    let mean = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    let grey = (mean.saturating_sub(3) / 10).min(23) as u8;
    if far([8 + 10 * grey; 3]) < far([STEPS[x], STEPS[y], STEPS[z]]) {
        Color::Indexed(232 + grey)
    } else {
        Color::Indexed((16 + 36 * x + 6 * y + z) as u8)
    }
}

impl Pane for PreviewPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Preview
    }

    fn title(&self) -> String {
        let name = self.path.as_ref().and_then(|p| p.file_name());
        match name {
            // The text may be open beside it, by the same name.
            Some(n) if self.kind.is_some_and(Preview::is_text) => {
                format!("Preview: {}", n.to_string_lossy())
            }
            Some(n) => n.to_string_lossy().into_owned(),
            None => "Preview".into(),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        self.wants = None;
        if area.height < 2 || area.width < 4 {
            return;
        }
        let inside = Rect::new(area.x, area.y, area.width, area.height - 1);
        self.area = inside;
        Line::styled(self.hint(), t.dimmed())
            .render(Rect::new(area.x, area.bottom() - 1, area.width, 1), buf);
        let say = |text: String, buf: &mut Buffer| {
            let room = Rect::new(area.x + 1, area.y, area.width - 2, inside.height);
            let text = Paragraph::new(text).style(t.dimmed());
            text.wrap(Wrap { trim: true }).render(room, buf);
        };
        if let Some(e) = &self.error {
            say(format!("It cannot be shown: {e}"), buf);
        } else if !self.loaded {
            say(format!("Loading{}", ctx.glyphs.ellipsis), buf);
        } else if self.is_text() {
            self.draw_text(inside, buf, ctx);
            if self.laid.rows.is_empty() {
                say("There is nothing in it yet.".into(), buf);
            }
        } else {
            self.keep_in_sight();
            self.draw_pages(inside, buf, ctx);
        }
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if key.mods.ctrl || key.mods.cmd || key.mods.alt {
            return PaneOutcome::Ignored;
        }
        let page = isize::from(self.area.height.saturating_sub(2).max(1) as i16);
        let at = self.page_at(self.top).0;
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.scroll(1, 0),
            KeyCode::Up | KeyCode::Char('k') => self.scroll(-1, 0),
            KeyCode::Left | KeyCode::Char('h') => self.scroll(0, -4),
            KeyCode::Right | KeyCode::Char('l') => self.scroll(0, 4),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll(page, 0),
            KeyCode::PageUp => self.scroll(-page, 0),
            KeyCode::Home | KeyCode::Char('g') => self.top = 0,
            KeyCode::End | KeyCode::Char('G') => self.top = self.last_top(),
            KeyCode::Char('n') if self.kind == Some(Preview::Pdf) => {
                self.top = self.page_top((at + 1).min(self.pages.len().saturating_sub(1)));
                self.keep_in_sight();
            }
            KeyCode::Char('p') if self.kind == Some(Preview::Pdf) => {
                let within = self.top > self.page_top(at);
                self.top = self.page_top(if within { at } else { at.saturating_sub(1) });
            }
            KeyCode::Char('+' | '=') if !self.is_text() => self.zoom_to(self.zoom * STEP),
            KeyCode::Char('-') if !self.is_text() => self.zoom_to(self.zoom / STEP),
            KeyCode::Char('0') if !self.is_text() => self.zoom_to(1.),
            KeyCode::Tab => self.next_link(false),
            KeyCode::BackTab => self.next_link(true),
            KeyCode::Enter => return self.link.map_or(PaneOutcome::Consumed, |l| self.follow(l)),
            KeyCode::Esc if self.link.is_some() => self.link = None,
            KeyCode::Char('e') if self.kind.is_some_and(Preview::is_text) => {
                return PaneOutcome::Action(Action::TogglePreview);
            }
            KeyCode::Char('o') => return PaneOutcome::Request(Request::OpenOutside),
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn handle_mouse(&mut self, mouse: Mouse, _clicks: u8) -> PaneOutcome {
        match mouse.kind {
            MouseKind::ScrollDown if mouse.mods.ctrl => self.zoom_to(self.zoom / STEP),
            MouseKind::ScrollUp if mouse.mods.ctrl => self.zoom_to(self.zoom * STEP),
            MouseKind::ScrollDown => self.scroll(3, 0),
            MouseKind::ScrollUp => self.scroll(-3, 0),
            MouseKind::ScrollLeft => self.scroll(0, -4),
            MouseKind::ScrollRight => self.scroll(0, 4),
            MouseKind::Down(MouseButton::Left) if self.is_text() => {
                let row = usize::from(mouse.y.saturating_sub(self.area.y)) + self.top;
                let col = mouse.x.checked_sub(self.area.x + 2);
                let link = col.and_then(|c| self.laid.link_at(row, usize::from(c)));
                if let Some(link) = link.filter(|_| self.area.contains((mouse.x, mouse.y).into())) {
                    self.link = Some(link);
                    return self.follow(link);
                }
            }
            MouseKind::Down(MouseButton::Left) => self.dragged = Some((mouse.x, mouse.y)),
            MouseKind::Drag(MouseButton::Left) => {
                if let Some((x, y)) = self.dragged.replace((mouse.x, mouse.y)) {
                    let by = |a: u16, b: u16| isize::from(a as i16) - isize::from(b as i16);
                    self.scroll(by(y, mouse.y), by(x, mouse.x));
                }
            }
            MouseKind::Up(_) => self.dragged = None,
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::Preview(PreviewMsg::Open { path, kind }) => {
                *self = Self {
                    path: Some(path),
                    kind: Some(kind),
                    ..Self::new()
                };
            }
            PaneMsg::Preview(PreviewMsg::Go(to)) => self.go = Some(to),
            PaneMsg::Preview(PreviewMsg::Text(doc)) => {
                self.doc = doc;
                self.stale = true;
                self.link = None;
                (self.loaded, self.error) = (true, None);
            }
            PaneMsg::Preview(PreviewMsg::Pages(pages)) => {
                self.pages = pages;
                self.painted.clear();
                (self.loaded, self.error) = (true, None);
            }
            PaneMsg::Preview(PreviewMsg::Painted {
                page,
                width,
                picture,
            }) => {
                self.painted.insert(page, (width, picture));
                while self.painted.len() > KEPT {
                    let far = self.painted.keys().copied();
                    let far = far.max_by_key(|p| p.abs_diff(page));
                    far.and_then(|p| self.painted.remove(&p));
                }
            }
            PaneMsg::LoadFailed { path, error } if self.path.as_ref() == Some(&path) => {
                self.error = Some(error);
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn wants_page(&self) -> Option<(usize, u32)> {
        self.wants.filter(|_| self.error.is_none())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::theme::Glyphs;
    use hefest_core::{AppState, Config, Keymap};

    fn draw(p: &mut PreviewPane, w: u16, h: u16) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        let state = AppState::new(Config::default(), Keymap::defaults());
        let ctx = RenderCtx {
            focused: true,
            theme: &Theme::new(Default::default(), true),
            glyphs: &Glyphs::unicode(),
            state: &state,
        };
        p.render(area, &mut buf, &ctx);
        buf
    }

    fn rows(buf: &Buffer) -> Vec<String> {
        let w = usize::from(buf.area.width);
        let rows = buf.content.chunks(w);
        rows.map(|r| {
            let row: String = r.iter().map(|c| c.symbol()).collect();
            row.trim_end().to_string()
        })
        .collect()
    }

    fn open(kind: Preview, name: &str) -> PreviewPane {
        let mut p = PreviewPane::new();
        let path = PathBuf::from("/w").join(name);
        p.on_message(PaneMsg::Preview(PreviewMsg::Open { path, kind }));
        p
    }

    fn markdown(text: &str) -> PreviewPane {
        let mut p = open(Preview::Markdown, "a.md");
        let doc = Arc::new(Doc::new(text).unwrap());
        p.on_message(PaneMsg::Preview(PreviewMsg::Text(doc)));
        p
    }

    /// Red above, blue below.
    fn paint(p: &mut PreviewPane) {
        let (page, width) = p.wants_page().unwrap();
        let (w, h) = p.pages[page];
        let height = (width as f32 * h / w) as u32;
        let rgba = (0..height).flat_map(|y| {
            let red = y < height / 2;
            let one = if red {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            std::iter::repeat_n(one, width as usize).flatten()
        });
        let rgba = rgba.collect();
        let picture = Picture {
            width,
            height,
            rgba,
        };
        p.on_message(PaneMsg::Preview(PreviewMsg::Painted {
            page,
            width,
            picture,
        }));
    }

    #[test]
    fn a_picture_shows_two_pixels_in_a_cell() {
        let mut p = open(Preview::Picture, "a.png");
        p.on_message(PaneMsg::Preview(PreviewMsg::Pages(vec![(4., 2.)])));
        draw(&mut p, 20, 6);
        // Not larger than it is.
        assert_eq!(p.wants_page(), Some((0, 4 * FINER)));
        paint(&mut p);
        let buf = draw(&mut p, 20, 6);
        assert_eq!(p.wants_page(), None);
        assert_eq!(rows(&buf)[0], "        ▀▀▀▀");
        assert_eq!(buf[(8, 0)].fg, Color::Rgb(255, 0, 0));
        assert_eq!(buf[(8, 0)].bg, Color::Rgb(0, 0, 255));
        p.handle_key(Key::plain(KeyCode::Char('+')));
        draw(&mut p, 20, 6);
        assert_eq!(p.wants_page(), Some((0, 5 * FINER)));
    }

    #[test]
    fn pages_lie_below_each_other() {
        let mut p = open(Preview::Pdf, "a.pdf");
        p.on_message(PaneMsg::Preview(PreviewMsg::Pages(vec![(100., 200.); 3])));
        draw(&mut p, 10, 6);
        // Ten rows each, and one between them.
        assert_eq!(p.rows(), 32);
        assert_eq!(p.wants_page(), Some((0, 40)));
        paint(&mut p);
        p.handle_key(Key::plain(KeyCode::Char('n')));
        assert_eq!(p.top, 11);
        let buf = draw(&mut p, 10, 6);
        assert_eq!(p.wants_page(), Some((1, 40)));
        assert!(rows(&buf)[5].starts_with(" Page 2"));
        p.handle_key(Key::plain(KeyCode::End));
        assert_eq!(p.top, 32 - 5);
        p.handle_key(Key::plain(KeyCode::Char('p')));
        assert_eq!(p.top, 22);
        // Zooming keeps the place.
        for _ in 0..60 {
            p.handle_key(Key::plain(KeyCode::Char('+')));
        }
        draw(&mut p, 10, 6);
        let (page, width) = p.wants_page().unwrap();
        assert_eq!(page, 2);
        assert!(width <= WIDEST);
    }

    #[test]
    fn markdown_is_laid_out() {
        let mut p = markdown(
            "# Shop\n\nSome **bold** words that go on\n\n- [x] one\n- two\n  1. in\n\n> quoted\n\n\
             | a | b |\n|---|--:|\n| `x` | 10 |\n\n```rust\nlet a = 1;\n```\n",
        );
        let buf = draw(&mut p, 26, 24);
        let rows = rows(&buf);
        assert_eq!(
            rows[..18],
            [
                "  Shop",
                "  ━━━━━━━━━━━━━━━━━━━━━━",
                "",
                "  Some bold words that",
                "  go on",
                "",
                "  [x] one",
                "  • two",
                "    1. in",
                "",
                "  │ quoted",
                "",
                "  a │  b",
                "  ──┼───",
                "  x │ 10",
                "",
                "   let a = 1;",
                "",
            ]
        );
        assert!(buf[(7, 3)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn links_are_followed_by_key_and_by_mouse() {
        let mut p = markdown("See [the plan](docs/plan.md#next) and [me](#me).\n\n# Me\n");
        draw(&mut p, 60, 8);
        let follow = |to: &str| PaneOutcome::Request(Request::Follow(to.into()));
        let key = |p: &mut PreviewPane, code| p.handle_key(Key::plain(code));
        key(&mut p, KeyCode::Tab);
        assert_eq!(key(&mut p, KeyCode::Enter), follow("docs/plan.md#next"));
        key(&mut p, KeyCode::Tab);
        assert_eq!(key(&mut p, KeyCode::Enter), follow("#me"));
        let click = Mouse {
            kind: MouseKind::Down(MouseButton::Left),
            x: 7,
            y: 0,
            mods: Default::default(),
        };
        assert_eq!(p.handle_mouse(click, 1), follow("docs/plan.md#next"));
        assert_eq!(
            p.handle_mouse(Mouse { x: 3, ..click }, 1),
            PaneOutcome::Consumed
        );
    }

    #[test]
    fn a_change_of_the_text_keeps_the_place() {
        let text: String = (0..50).map(|i| format!("Part {i}\n\n")).collect();
        let mut p = markdown(&text);
        draw(&mut p, 40, 8);
        p.handle_key(Key::plain(KeyCode::PageDown));
        let before = rows(&draw(&mut p, 40, 8));
        let doc = Arc::new(Doc::new(&text.replace("Part 40", "Changed")).unwrap());
        p.on_message(PaneMsg::Preview(PreviewMsg::Text(doc)));
        assert_eq!(rows(&draw(&mut p, 40, 8)), before);
        // And to a line when asked.
        p.on_message(PaneMsg::Preview(PreviewMsg::Go(Go::Line(80))));
        assert_eq!(rows(&draw(&mut p, 40, 8))[0], "  Changed");
    }

    #[test]
    fn nothing_in_a_text_reaches_the_terminal_as_a_command() {
        let mut p = markdown("a\u{1b}[31mb `\u{7}` \u{9b}x\n\n```\n\u{1b}]0;t\u{7}\n```\n");
        let buf = draw(&mut p, 40, 10);
        let bad = |c: &ratatui::buffer::Cell| c.symbol().chars().any(char::is_control);
        assert!(!buf.content.iter().any(bad));
    }

    #[test]
    fn small_panes_and_odd_sizes_do_not_panic() {
        let mut p =
            markdown("# A\n\n| a | b |\n|--|--|\n| long words | more of them |\n\n> > - x\n");
        for (w, h) in [(1, 1), (4, 2), (5, 3), (12, 40)] {
            draw(&mut p, w, h);
        }
        let mut p = open(Preview::Vector, "a.svg");
        p.on_message(PaneMsg::Preview(PreviewMsg::Pages(vec![(0.1, 9000.)])));
        for (w, h) in [(1, 1), (4, 2), (80, 40)] {
            draw(&mut p, w, h);
            p.handle_key(Key::plain(KeyCode::Char('+')));
        }
    }

    #[test]
    fn colours_are_told_in_256_where_there_are_no_more() {
        let few = Theme::new(Default::default(), false);
        assert_eq!(color([255, 0, 0], &few), Color::Indexed(196));
        assert_eq!(color([128, 128, 128], &few), Color::Indexed(244));
        assert_eq!(color([0, 0, 0], &few), Color::Indexed(16));
    }
}
