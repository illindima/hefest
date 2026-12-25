//! An emulator's whole state as the bytes that make it again: what a window gets that joins a
//! terminal which has been running. The other emulator has to be new and of the same size.

use std::fmt::Write as _;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

/// The bytes. The emulator is as before afterwards, but for a selection in its other screen.
/// `region`: the command that set the lines the program scrolls, which the emulator keeps to
/// itself.
pub fn replay<L: EventListener>(term: &mut Term<L>, title: &str, region: &[u8]) -> Vec<u8> {
    let mode = *term.mode();
    let mut out = String::new();
    if !title.is_empty() {
        let title: String = title.chars().filter(|c| !c.is_control()).collect();
        let _ = write!(out, "\x1b]2;{title}\x07");
    }
    if mode.contains(TermMode::ALT_SCREEN) {
        // The screen below is only reached by going there, which empties this one.
        let front = term.grid().clone();
        term.swap_alt();
        grid(term.grid(), "", &mut out);
        term.swap_alt();
        *term.grid_mut() = front;
        out.push_str("\x1b[?1049h\x1b[H");
    }
    let region = std::str::from_utf8(region).unwrap_or_default();
    grid(term.grid(), region, &mut out);

    let mut private = |n: u32, on: bool| {
        let _ = write!(out, "\x1b[?{n}{}", if on { 'h' } else { 'l' });
    };
    // Those that are on in a new emulator, then those that are off.
    for (n, flag) in [
        (7, TermMode::LINE_WRAP),
        (25, TermMode::SHOW_CURSOR),
        (1007, TermMode::ALTERNATE_SCROLL),
    ] {
        if !mode.contains(flag) {
            private(n, false);
        }
    }
    for (n, flag) in [
        (1, TermMode::APP_CURSOR),
        (1000, TermMode::MOUSE_REPORT_CLICK),
        (1002, TermMode::MOUSE_DRAG),
        (1003, TermMode::MOUSE_MOTION),
        (1004, TermMode::FOCUS_IN_OUT),
        (1005, TermMode::UTF8_MOUSE),
        (1006, TermMode::SGR_MOUSE),
        (2004, TermMode::BRACKETED_PASTE),
    ] {
        if mode.contains(flag) {
            private(n, true);
        }
    }
    if mode.contains(TermMode::APP_KEYPAD) {
        out.push_str("\x1b=");
    }
    if mode.contains(TermMode::INSERT) {
        out.push_str("\x1b[4h");
    }
    if mode.contains(TermMode::LINE_FEED_NEW_LINE) {
        out.push_str("\x1b[20h");
    }
    let style = term.cursor_style();
    let shape = match style.shape {
        CursorShape::Underline => 4,
        CursorShape::Beam => 6,
        _ => 2,
    };
    let _ = write!(out, "\x1b[{} q", shape - u32::from(style.blinking));
    out.into_bytes()
}

/// One screen with the lines above it, and its cursor.
fn grid(grid: &Grid<Cell>, region: &str, out: &mut String) {
    let columns = grid.columns();
    let top = -(grid.history_size() as i32);
    let end = grid.screen_lines() as i32;
    let mut pen = Pen::default();
    let mut wrapped = false;
    for n in top..end {
        let row = &grid[Line(n)];
        let last = &row[Column(columns - 1)];
        let wraps = last.flags.contains(Flags::WRAPLINE);
        let used = if wraps {
            columns
        } else {
            let blank = Cell::default();
            let filled = (0..columns).rev().find(|c| row[Column(*c)] != blank);
            // A line that goes on here only does so when something is written.
            filled.map_or(usize::from(wrapped), |c| c + 1)
        };
        for c in 0..used {
            pen.cell(&row[Column(c)], out);
        }
        if !wraps && n + 1 < end {
            pen.plain(out);
            out.push_str("\r\n");
        }
        wrapped = wraps;
    }
    out.push_str(region);
    for (cursor, save) in [(&grid.saved_cursor, true), (&grid.cursor, false)] {
        let (line, column) = (cursor.point.line, cursor.point.column);
        let _ = write!(out, "\x1b[{};{}H", line.0 + 1, column.0 + 1);
        if cursor.input_needs_wrap {
            // Just behind the last column, where only writing in it leads.
            let cell = &grid[line][column];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) && column.0 > 0 {
                let _ = write!(out, "\x1b[{};{}H", line.0 + 1, column.0);
                pen.cell(&grid[line][column - 1], out);
            } else {
                pen.cell(cell, out);
            }
        }
        pen.set(&cursor.template, out);
        if save {
            out.push_str("\x1b7");
        }
    }
}

/// How the next letter would look.
#[derive(Default)]
struct Pen {
    /// What is in force; none: nothing was said yet.
    now: Option<Cell>,
}

const LOOKS: Flags = Flags::BOLD_ITALIC
    .union(Flags::DIM)
    .union(Flags::HIDDEN)
    .union(Flags::STRIKEOUT)
    .union(Flags::INVERSE)
    .union(Flags::ALL_UNDERLINES);

impl Pen {
    fn cell(&mut self, cell: &Cell, out: &mut String) {
        // The second half of a wide letter is written with it.
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            return;
        }
        self.set(cell, out);
        out.push(if cell.c.is_control() { ' ' } else { cell.c });
        out.extend(cell.zerowidth().into_iter().flatten());
    }

    fn plain(&mut self, out: &mut String) {
        self.set(&Cell::default(), out);
    }

    fn set(&mut self, to: &Cell, out: &mut String) {
        let same = |a: &Cell| {
            a.fg == to.fg
                && a.bg == to.bg
                && a.flags & LOOKS == to.flags & LOOKS
                && a.underline_color() == to.underline_color()
        };
        if !self.now.as_ref().is_some_and(same) {
            out.push_str("\x1b[0");
            let looks = [
                (Flags::BOLD, "1"),
                (Flags::DIM, "2"),
                (Flags::ITALIC, "3"),
                (Flags::UNDERLINE, "4"),
                (Flags::DOUBLE_UNDERLINE, "4:2"),
                (Flags::UNDERCURL, "4:3"),
                (Flags::DOTTED_UNDERLINE, "4:4"),
                (Flags::DASHED_UNDERLINE, "4:5"),
                (Flags::INVERSE, "7"),
                (Flags::HIDDEN, "8"),
                (Flags::STRIKEOUT, "9"),
            ];
            for (flag, code) in looks {
                if to.flags.contains(flag) {
                    let _ = write!(out, ";{code}");
                }
            }
            color(to.fg, 30, out);
            color(to.bg, 40, out);
            if let Some(c) = to.underline_color() {
                color(c, 50, out);
            }
            out.push('m');
        }
        let link = |c: &Cell| c.hyperlink();
        if self.now.as_ref().and_then(link) != link(to) {
            match link(to) {
                Some(l) => {
                    let _ = write!(out, "\x1b]8;id={};{}\x1b\\", l.id(), l.uri());
                }
                None => out.push_str("\x1b]8;;\x1b\\"),
            }
        }
        self.now = Some(to.clone());
    }
}

/// `base`: 30 for letters, 40 for what is behind them, 50 for the line under them.
fn color(c: Color, base: u32, out: &mut String) {
    let _ = match c {
        Color::Spec(c) => write!(out, ";{};2;{};{};{}", base + 8, c.r, c.g, c.b),
        Color::Indexed(i) => write!(out, ";{};5;{i}", base + 8),
        Color::Named(n) => match n as u32 {
            n @ 0..=7 if base < 50 => write!(out, ";{}", base + n),
            n @ 8..=15 if base < 50 => write!(out, ";{}", base + 60 + n - 8),
            n @ 0..=15 => write!(out, ";{};5;{n}", base + 8),
            _ if n == NamedColor::Foreground || n == NamedColor::Background => Ok(()),
            _ => Ok(()),
        },
    };
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::terminal::{TermEvent, detached, feed};
    use alacritty_terminal::vte::ansi::Processor;

    /// Feeds `bytes` to one emulator and what it replays to another: both have to be the same,
    /// and stay so when more comes.
    fn same_after(bytes: &str) {
        let (cols, rows) = (12, 4);
        let (mut a, events) = detached(cols, rows);
        feed(&mut a, &mut Processor::new(), bytes.as_bytes());
        let mut title = String::new();
        for e in events.lock().unwrap().iter() {
            if let TermEvent::Title(t) = e {
                title.clone_from(t);
            }
        }
        let before = cells(a.grid());
        let made = replay(&mut a, &title, b"");
        assert_eq!(cells(a.grid()), before, "replaying changed it: {bytes:?}");
        let (mut b, told) = detached(cols, rows);
        feed(&mut b, &mut Processor::new(), &made);
        let shown = String::from_utf8_lossy(&made).into_owned();
        assert_eq!(cells(b.grid()), before, "{bytes:?}\n{shown:?}");
        assert_eq!(b.mode(), a.mode(), "{bytes:?}\n{shown:?}");
        assert_eq!(b.cursor_style(), a.cursor_style());
        if !title.is_empty() {
            assert_eq!(*told.lock().unwrap(), [TermEvent::Title(title)]);
        }
        let more = "Z\x1b[Kmore and more\r\nline\x1b8X";
        feed(&mut a, &mut Processor::new(), more.as_bytes());
        feed(&mut b, &mut Processor::new(), more.as_bytes());
        assert_eq!(cells(b.grid()), cells(a.grid()), "more after {bytes:?}");
        // The screen below too.
        feed(&mut a, &mut Processor::new(), b"\x1b[?1049l");
        feed(&mut b, &mut Processor::new(), b"\x1b[?1049l");
        assert_eq!(cells(b.grid()), cells(a.grid()), "below {bytes:?}");
    }

    type Shown = (usize, Vec<Cell>, i32, usize, bool, Cell);

    fn cells(g: &Grid<Cell>) -> Shown {
        let top = -(g.history_size() as i32);
        let lines = top..g.screen_lines() as i32;
        let all = lines.flat_map(|n| (0..g.columns()).map(move |c| (n, c)));
        let c = &g.cursor;
        (
            g.history_size(),
            all.map(|(n, c)| g[Line(n)][Column(c)].clone()).collect(),
            c.point.line.0,
            c.point.column.0,
            c.input_needs_wrap,
            c.template.clone(),
        )
    }

    #[test]
    fn what_is_replayed_is_what_was_there() {
        for bytes in [
            "",
            "hello",
            "one\r\ntwo\r\n\r\n",
            // More than fits, with an empty line and one that is exactly full.
            "1\r\n2\r\n3\r\n\r\nabcdefghijkl\r\n6\r\n7\r\n8",
            // Goes on over three lines, and one that ends with blanks.
            "abcdefghijklmnopqrstuvwxyz0123456789",
            "abcdefghijkl        \r\nx",
            // Behind the last column.
            "abcdefghijkl",
            "\x1b[31mred\x1b[1;4;44mall\x1b[0m\x1b[38;2;1;2;3mrgb\x1b[48;5;200mindexed",
            "\x1b[90mgray\x1b[107mwhite\x1b[2;3;7;8;9mx\x1b[0;4:3;58;2;9;8;7mcurl\x1b[58;5;4my",
            // Wide letters, one of which does not fit in the line; marks over letters.
            "\u{4f60}\u{597d}ab\u{4f60}\u{597d}abc\u{4f60}\u{597d}",
            "abcdefghij\u{4f60}",
            "e\u{301}a\u{308}\u{1f468}\u{200d}\u{1f469}",
            "\x1b[44m\x1b[2J\x1b[3;5Hblue",
            "ab\x1b[2;3H\x1b7\x1b[31mcd\x1b[4;1H",
            "\x1b]8;id=a;https://example.com/x\x1b\\link\x1b]8;;\x1b\\ no",
            "\x1b]0;my title\x07x",
            "\x1b[?1h\x1b=\x1b[?1002;1006;2004;1004h\x1b[?25l\x1b[5 q",
            "\x1b[?7l\x1b[?1007l\x1b[?1003h\x1b[4h\x1b[3 q",
            // A program with a screen of its own, over what was there before.
            "shell\r\n$ vi\r\n1\r\n2\r\n3\x1b[?1049h\x1b[2J\x1b[2;2H\x1b[32mfull\x1b[4;12Hx",
        ] {
            same_after(bytes);
        }
    }
}
