//! Markdown as rows of cells.

use std::collections::HashMap;
use std::ops::Range;

use hefest_core::config::ThemeName;
use hefest_editor::Hl;
use hefest_preview::markdown::{self, Align, Block, Text};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use crate::theme::{Glyphs, Theme};

/// Longer texts take too long to lay out.
const MOST: usize = 1024 * 1024;

/// The colours of code, by language and code.
type Colors = HashMap<(String, String), Vec<(Range<usize>, Hl)>>;

/// A text ready to be laid out.
#[derive(Debug, Default)]
pub struct Doc {
    blocks: Vec<(usize, Block)>,
    colors: Colors,
}

impl Doc {
    /// Takes a while: not for the thread that draws.
    pub fn new(text: &str) -> Result<Self, String> {
        if text.len() > MOST {
            return Err("it is too long to show".into());
        }
        let blocks = markdown::blocks(text);
        let mut colors = HashMap::new();
        for (_, block) in &blocks {
            for (lang, code) in markdown::codes(std::slice::from_ref(block)) {
                let of = hefest_editor::syntax::color_code(lang, code);
                colors.insert((lang.to_string(), code.to_string()), of);
            }
        }
        Ok(Self { blocks, colors })
    }

    /// The line of a heading.
    pub fn heading(&self, name: &str) -> Option<usize> {
        let name = name.to_lowercase();
        let is_it = |b: &Block| matches!(b, Block::Heading { anchor, .. } if *anchor == name);
        self.blocks.iter().find(|b| is_it(&b.1)).map(|b| b.0)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Cell {
    pub char: char,
    pub style: Style,
    pub link: Option<usize>,
}

impl Row {
    /// To be drawn, with the link that is chosen in reverse.
    pub fn line(&self, link: Option<usize>) -> Line<'static> {
        let spans = self.cells.iter().map(|c| {
            let on = c.link.is_some() && c.link == link;
            let look = if on {
                c.style.add_modifier(Modifier::REVERSED)
            } else {
                c.style
            };
            Span::styled(c.char.to_string(), look)
        });
        Line::from_iter(spans)
    }
}

#[derive(Debug, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// The line of the text its block begins at.
    line: usize,
}

/// A text laid out for some width.
#[derive(Debug, Default)]
pub struct Laid {
    pub room: u16,
    pub theme: ThemeName,
    pub rows: Vec<Row>,
    /// Where they lead, and the row they are in.
    pub links: Vec<(String, usize)>,
}

type Cells = Vec<Cell>;

impl Laid {
    pub fn new(doc: &Doc, room: u16, t: &Theme, glyphs: &Glyphs) -> Self {
        let mut pen = Pen {
            t,
            glyphs,
            doc,
            links: Vec::new(),
        };
        let mut rows = Vec::new();
        for (line, block) in &doc.blocks {
            if !rows.is_empty() {
                rows.push(Row {
                    line: *line,
                    ..Row::default()
                });
            }
            let cells = pen.block(block, usize::from(room).max(1));
            rows.extend(cells.into_iter().map(|cells| Row { cells, line: *line }));
        }
        let mut links: Vec<_> = pen.links.into_iter().map(|l| (l, 0)).collect();
        for (i, row) in rows.iter().enumerate().rev() {
            for link in row.cells.iter().filter_map(|c| c.link) {
                links[link].1 = i;
            }
        }
        Self {
            room,
            theme: t.name,
            rows,
            links,
        }
    }

    /// The first row of the block that shows this line.
    pub fn row_of(&self, line: usize) -> usize {
        let after = self.rows.partition_point(|r| r.line <= line);
        let Some(last) = after.checked_sub(1) else {
            return 0;
        };
        let of = self.rows[last].line;
        let first = self.rows.partition_point(|r| r.line < of);
        // Not the gap before it.
        let gap = self.rows[first].cells.is_empty() && first < last;
        first + usize::from(gap)
    }

    pub fn line_at(&self, row: usize) -> Option<usize> {
        self.rows.get(row).map(|r| r.line)
    }

    /// The link in a column of a row.
    pub fn link_at(&self, row: usize, col: usize) -> Option<usize> {
        let mut at = 0;
        let cell = self.rows.get(row)?.cells.iter().find(|c| {
            at += wide(c.char);
            col < at
        });
        cell?.link
    }
}

fn wide(c: char) -> usize {
    c.width().unwrap_or(0)
}

fn width(cells: &[Cell]) -> usize {
    cells.iter().map(|c| wide(c.char)).sum()
}

/// Control characters must never reach the terminal.
fn tame(c: char) -> char {
    if c.is_control() { ' ' } else { c }
}

fn plain(text: &str, style: Style) -> Cells {
    let cell = |c| Cell {
        char: tame(c),
        style,
        link: None,
    };
    text.chars().map(cell).collect()
}

/// Broken at spaces so that it fits.
fn wrap(cells: Cells, room: usize) -> Vec<Cells> {
    let mut out = Vec::new();
    let mut rest = cells.as_slice();
    loop {
        let mut used = 0;
        let over = rest.iter().position(|c| {
            used += wide(c.char);
            used > room
        });
        // One character at least, or it never ends.
        let Some(over) = over.map(|o| o.max(1)).filter(|o| *o < rest.len()) else {
            out.push(rest.to_vec());
            return out;
        };
        let space = rest[..=over].iter().rposition(|c| c.char == ' ');
        let space = space.filter(|s| rest[..*s].iter().any(|c| c.char != ' '));
        let (row, next) = match space {
            Some(s) => (&rest[..s], &rest[s + 1..]),
            None => rest.split_at(over),
        };
        out.push(row.to_vec());
        rest = next;
    }
}

struct Pen<'a> {
    t: &'a Theme,
    glyphs: &'a Glyphs,
    doc: &'a Doc,
    links: Vec<String>,
}

impl Pen<'_> {
    fn sign(&self, nice: &'static str, plain: &'static str) -> &'static str {
        if self.glyphs.unicode { nice } else { plain }
    }

    /// `tight`: with no rows between them.
    fn blocks(&mut self, blocks: &[Block], room: usize, tight: bool) -> Vec<Cells> {
        let mut rows = Vec::new();
        for (i, block) in blocks.iter().enumerate() {
            if i > 0 && !(tight && matches!(block, Block::List { .. })) {
                rows.push(Vec::new());
            }
            rows.extend(self.block(block, room));
        }
        rows
    }

    /// `first` stands before the first row, and as much room or `then` before the others.
    fn after(first: Cells, then: &[Cell], rows: Vec<Cells>) -> Vec<Cells> {
        let put = |(i, row): (usize, Cells)| {
            let mut cells = if i == 0 { first.clone() } else { then.to_vec() };
            cells.extend(row);
            cells
        };
        rows.into_iter().enumerate().map(put).collect()
    }

    fn block(&mut self, block: &Block, room: usize) -> Vec<Cells> {
        let t = self.t;
        match block {
            Block::Heading { level, text, .. } => {
                let style = match level {
                    1..=3 => t.heading(),
                    _ => t.text().add_modifier(Modifier::BOLD),
                };
                let mut rows = self.words(text, style, room);
                let under = match level {
                    1 => self.sign("━", "="),
                    2 => self.sign("─", "-"),
                    _ => return rows,
                };
                rows.push(plain(&under.repeat(room), t.dimmed()));
                rows
            }
            Block::Text(text) => self.words(text, t.text(), room),
            Block::Code { lang, code } => self.code(lang, code, room),
            Block::Quote { kind, blocks } => {
                let style = match kind {
                    Some("Warning") => Style::new().fg(t.warn),
                    Some("Caution") => Style::new().fg(t.error),
                    Some("Tip") => Style::new().fg(t.added),
                    Some(_) => Style::new().fg(t.info),
                    None => t.dimmed(),
                };
                let bar = plain(self.sign("│ ", "| "), style);
                let mut rows = Vec::new();
                if let Some(kind) = kind {
                    rows.push(plain(kind, style.add_modifier(Modifier::BOLD)));
                }
                rows.extend(self.blocks(blocks, room.saturating_sub(2).max(1), false));
                Self::after(bar.clone(), &bar, rows)
            }
            Block::List { start, items } => {
                let last = start.map(|n| n.saturating_add(items.len() as u64));
                let digits = last.map_or(0, |n| n.saturating_sub(1).to_string().len());
                let mut rows = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    let sign = match (item.done, start) {
                        (Some(true), _) => "[x] ".to_string(),
                        (Some(false), _) => "[ ] ".to_string(),
                        (_, Some(n)) => {
                            format!("{:>digits$}. ", n.saturating_add(i as u64))
                        }
                        _ => self.sign("• ", "- ").to_string(),
                    };
                    let style = match item.done {
                        Some(true) => Style::new().fg(t.added),
                        _ => t.dimmed(),
                    };
                    let sign = plain(&sign, style);
                    let gap = plain(&" ".repeat(sign.len()), t.text());
                    let room = room.saturating_sub(sign.len()).max(1);
                    let mut inside = self.blocks(&item.blocks, room, true);
                    if inside.is_empty() {
                        inside.push(Vec::new());
                    }
                    rows.extend(Self::after(sign, &gap, inside));
                }
                rows
            }
            Block::Table { align, rows } => self.table(align, rows, room),
            Block::Picture { file, alt, .. } => {
                let name = if alt.is_empty() { file } else { alt };
                let said = format!("[picture: {name}]");
                self.links.push(file.clone());
                let mut cells = plain(&said, Style::new().fg(t.info));
                let link = Some(self.links.len() - 1);
                cells.iter_mut().for_each(|c| c.link = link);
                wrap(cells, room)
            }
            Block::Rule => vec![plain(&self.sign("─", "-").repeat(room), t.dimmed())],
        }
    }

    fn cells(&mut self, text: &Text, base: Style) -> Cells {
        let t = self.t;
        let mut cells = Cells::new();
        let mut spans = text.spans.iter().peekable();
        let mut link = None;
        for (at, c) in text.text.char_indices() {
            while spans.next_if(|s| s.at.end <= at).is_some() {
                link = None;
            }
            let mut style = base;
            if let Some(s) = spans.peek().filter(|s| s.at.contains(&at)) {
                if s.style.code {
                    style = style.fg(t.syntax.string);
                }
                for (is, look) in [
                    (s.style.bold, Modifier::BOLD),
                    (s.style.italic, Modifier::ITALIC),
                    (s.style.strike, Modifier::CROSSED_OUT),
                ] {
                    if is {
                        style = style.add_modifier(look);
                    }
                }
                if let Some(to) = &s.link {
                    // A link may consist of parts that look different.
                    if link.is_none() {
                        let last = self.links.last() == Some(to);
                        let goes_on = last && cells.last().is_some_and(|c| c.link.is_some());
                        if !goes_on {
                            self.links.push(to.clone());
                        }
                        link = Some(self.links.len() - 1);
                    }
                    style = style.fg(t.info).add_modifier(Modifier::UNDERLINED);
                }
            }
            cells.push(Cell {
                char: c,
                style,
                link: link.filter(|_| style.add_modifier.contains(Modifier::UNDERLINED)),
            });
        }
        cells
    }

    fn words(&mut self, text: &Text, style: Style, room: usize) -> Vec<Cells> {
        let cells = self.cells(text, style);
        let lines = cells.split(|c| c.char == '\n');
        lines
            .flat_map(|line| {
                let mut line = line.to_vec();
                line.iter_mut().for_each(|c| c.char = tame(c.char));
                wrap(line, room)
            })
            .collect()
    }

    fn code(&mut self, lang: &str, code: &str, room: usize) -> Vec<Cells> {
        let ground = Style::new().fg(self.t.fg).bg(self.t.popup_bg);
        let colors = self.doc.colors.get(&(lang.to_string(), code.to_string()));
        let mut colors = colors.into_iter().flatten().peekable();
        let mut lines = vec![Cells::new()];
        for (at, c) in code.char_indices() {
            while colors.next_if(|(r, _)| r.end <= at).is_some() {}
            let hl = colors.peek().filter(|(r, _)| r.contains(&at));
            let style = hl.map_or(ground, |(_, hl)| ground.patch(self.t.hl(*hl)));
            let line = lines.last_mut();
            match (c, line) {
                ('\n', _) => lines.push(Cells::new()),
                ('\t', Some(line)) => line.extend(plain("    ", style)),
                (c, Some(line)) => line.extend(plain(c.encode_utf8(&mut [0; 4]), style)),
                _ => {}
            }
        }
        if lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        let inner = room.saturating_sub(2).max(1);
        let rows = lines.into_iter().flat_map(|l| wrap(l, inner));
        rows.map(|row| {
            let mut cells = plain(" ", ground);
            cells.extend(row);
            let rest = room.saturating_sub(width(&cells));
            cells.extend(plain(&" ".repeat(rest), ground));
            cells
        })
        .collect()
    }

    fn table(&mut self, align: &[Align], rows: &[Vec<Text>], room: usize) -> Vec<Cells> {
        let t = self.t;
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns == 0 {
            return Vec::new();
        }
        let mut wides = vec![1; columns];
        let mut table: Vec<Vec<Cells>> = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let style = match i {
                0 => t.text().add_modifier(Modifier::BOLD),
                _ => t.text(),
            };
            let row: Vec<Cells> = row
                .iter()
                .map(|text| {
                    let mut cells = self.cells(text, style);
                    cells.iter_mut().for_each(|c| c.char = tame(c.char));
                    cells
                })
                .collect();
            for (most, cells) in wides.iter_mut().zip(&row) {
                *most = width(cells).clamp(*most, room);
            }
            table.push(row);
        }
        // The widest give way until all fit.
        let mut over = (wides.iter().sum::<usize>() + 3 * (columns - 1)).saturating_sub(room);
        while over > 0 {
            let Some(most) = wides.iter_mut().max().filter(|w| **w > 3) else {
                break;
            };
            *most -= 1;
            over -= 1;
        }
        let bar = plain(self.sign(" │ ", " | "), t.dimmed());
        let mut out = Vec::new();
        for (i, row) in table.into_iter().enumerate() {
            let cells = row.into_iter().zip(&wides).map(|(c, w)| wrap(c, *w));
            let cells: Vec<Vec<Cells>> = cells.collect();
            let high = cells.iter().map(Vec::len).max().unwrap_or(1);
            for y in 0..high {
                let mut line = Cells::new();
                for (c, wide) in wides.iter().enumerate() {
                    if c > 0 {
                        line.extend_from_slice(&bar);
                    }
                    let part = cells.get(c).and_then(|p| p.get(y));
                    let rest = wide.saturating_sub(part.map_or(0, |p| width(p)));
                    let before = match align.get(c) {
                        Some(Align::Right) => rest,
                        Some(Align::Center) => rest / 2,
                        _ => 0,
                    };
                    line.extend(plain(&" ".repeat(before), t.text()));
                    line.extend(part.into_iter().flatten());
                    line.extend(plain(&" ".repeat(rest - before), t.text()));
                }
                out.push(line);
            }
            if i == 0 {
                let dash = self.sign("─", "-");
                let parts: Vec<String> = wides.iter().map(|w| dash.repeat(*w)).collect();
                let cross = self.sign("─┼─", "-+-");
                out.push(plain(&parts.join(cross), t.dimmed()));
            }
        }
        out
    }
}
