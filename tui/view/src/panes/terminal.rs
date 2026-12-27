//! A terminal pane: draws the emulator grid, sends keys, paste and mouse to the program,
//! scrolls the scrollback, selects with the mouse (copied on release) and has a keyboard
//! copy mode with search (`ctrl+w [`).

use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_term::alacritty_terminal::grid::{Dimensions, Scroll};
use hefest_term::alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use hefest_term::alacritty_terminal::selection::{Selection, SelectionType};
use hefest_term::alacritty_terminal::term::TermMode;
use hefest_term::alacritty_terminal::term::cell::Flags;
use hefest_term::alacritty_terminal::term::color::Colors;
use hefest_term::alacritty_terminal::term::search::RegexSearch;
use hefest_term::alacritty_terminal::vi_mode::ViMotion;
use hefest_term::alacritty_terminal::vte::ansi::{Color as VtColor, NamedColor};
use hefest_term::{MouseReport, TermEvent, Terminal, encode_key, encode_mouse, encode_paste};
use hefest_tui_state::PaneCommand;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line as TextLine, Span};
use ratatui::widgets::Widget;

use crate::pane::{Pane, PaneMsg, PaneOutcome, PaneStatus, RenderCtx, Request};

/// Keyboard selection and search in the scrollback.
#[derive(Debug, Default)]
struct CopyMode {
    /// Typing a search (`/` backwards, `?` forwards): the text so far.
    typing: Option<(String, Direction)>,
    /// The last search, for `n` / `N`.
    last: Option<(String, Direction)>,
    message: Option<String>,
    /// The selection `v` / `V` started (a search match is selected too, but not by them).
    selecting: Option<SelectionType>,
}

#[derive(Debug)]
pub struct TerminalPane {
    /// `Terminal`, or `Agent` for an agent CLI (same pane, other title and status).
    kind: PaneKind,
    term: Option<Terminal>,
    error: Option<String>,
    /// Set by the program (OSC 0/2).
    title: Option<String>,
    /// What it was started for; stands in for what the shell calls itself.
    task: Option<String>,
    copy: Option<CopyMode>,
    copy_on_select: bool,
    /// Grid area from the last render.
    area: Rect,
    cursor: Option<Position>,
    dragging: bool,
}

impl TerminalPane {
    pub fn new(copy_on_select: bool) -> Self {
        Self {
            kind: PaneKind::Terminal,
            term: None,
            error: None,
            title: None,
            task: None,
            copy: None,
            copy_on_select,
            area: Rect::default(),
            cursor: None,
            dragging: false,
        }
    }

    /// A pane for an agent CLI (Claude Code, Copilot, ...).
    pub fn agent(copy_on_select: bool) -> Self {
        Self {
            kind: PaneKind::Agent,
            ..Self::new(copy_on_select)
        }
    }

    pub fn terminal(&self) -> Option<&Terminal> {
        self.term.as_ref()
    }

    /// The grid point under a screen cell (accounting for the scrollback position).
    fn point_at(&self, term: &Terminal, x: u16, y: u16) -> Point {
        let t = term.lock();
        let offset = t.grid().display_offset() as i32;
        let col = usize::from(x.saturating_sub(self.area.x)).min(t.columns().saturating_sub(1));
        let row = i32::from(y.saturating_sub(self.area.y)).min(t.screen_lines() as i32 - 1);
        Point::new(Line(row - offset), Column(col))
    }

    fn exit_copy(&mut self) {
        self.copy = None;
        if let Some(term) = &self.term {
            let mut t = term.lock();
            if t.mode().contains(TermMode::VI) {
                t.toggle_vi_mode();
            }
            t.selection = None;
            t.scroll_display(Scroll::Bottom);
        }
    }

    fn enter_copy(&mut self) {
        if let Some(term) = &self.term {
            let mut t = term.lock();
            if !t.mode().contains(TermMode::VI) {
                t.toggle_vi_mode();
            }
            self.copy = Some(CopyMode::default());
        }
    }

    fn search(&mut self, pattern: &str, dir: Direction) {
        let Some(term) = &self.term else { return };
        let escaped = regex_escape(pattern);
        let found = match RegexSearch::new(&escaped) {
            Ok(mut regex) => {
                let mut t = term.lock();
                let origin = t.vi_mode_cursor.point;
                // Step off the current match so `n` moves on.
                let origin = match dir {
                    Direction::Left => origin.sub(&*t, alacritty_boundary(), 1),
                    Direction::Right => origin.add(&*t, alacritty_boundary(), 1),
                };
                let m = t.search_next(&mut regex, origin, dir, Side::Left, None);
                if let Some(m) = &m {
                    t.vi_goto_point(*m.start());
                    let mut sel = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
                    sel.update(*m.end(), Side::Right);
                    t.selection = Some(sel);
                }
                m.is_some()
            }
            Err(_) => false,
        };
        if let Some(c) = self.copy.as_mut() {
            c.selecting = None;
            c.message = (!found).then(|| format!("Not found: {pattern}"));
            c.last = Some((pattern.to_string(), dir));
        }
    }

    fn copy_key(&mut self, key: Key) -> PaneOutcome {
        let Some(term) = self.term.as_ref() else {
            return PaneOutcome::Consumed;
        };
        // Typing a search.
        if let Some((text, dir)) = self.copy.as_mut().and_then(|c| c.typing.as_mut()) {
            match key.code {
                KeyCode::Esc => {
                    if let Some(c) = self.copy.as_mut() {
                        c.typing = None;
                    }
                }
                KeyCode::Enter => {
                    let (text, dir) = (text.clone(), *dir);
                    if let Some(c) = self.copy.as_mut() {
                        c.typing = None;
                    }
                    if !text.is_empty() {
                        self.search(&text, dir);
                    }
                }
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(ch) if !key.mods.ctrl && !key.mods.alt => text.push(ch),
                _ => {}
            }
            return PaneOutcome::Consumed;
        }
        let motion = |m: ViMotion| {
            term.lock().vi_motion(m);
        };
        let half = (term.lock().screen_lines() / 2).max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.exit_copy(),
            KeyCode::Char('c') if key.mods.ctrl => self.exit_copy(),
            KeyCode::Left | KeyCode::Char('h') => motion(ViMotion::Left),
            KeyCode::Right | KeyCode::Char('l') => motion(ViMotion::Right),
            KeyCode::Up | KeyCode::Char('k') => motion(ViMotion::Up),
            KeyCode::Down | KeyCode::Char('j') => motion(ViMotion::Down),
            KeyCode::Char('u') if key.mods.ctrl => (0..half).for_each(|_| motion(ViMotion::Up)),
            KeyCode::Char('d') if key.mods.ctrl => (0..half).for_each(|_| motion(ViMotion::Down)),
            KeyCode::PageUp => (0..half * 2).for_each(|_| motion(ViMotion::Up)),
            KeyCode::PageDown => (0..half * 2).for_each(|_| motion(ViMotion::Down)),
            KeyCode::Char('w') => motion(ViMotion::SemanticRight),
            KeyCode::Char('b') => motion(ViMotion::SemanticLeft),
            KeyCode::Char('e') => motion(ViMotion::SemanticRightEnd),
            KeyCode::Char('0') | KeyCode::Home => motion(ViMotion::First),
            KeyCode::Char('$') | KeyCode::End => motion(ViMotion::Last),
            KeyCode::Char('^') => motion(ViMotion::FirstOccupied),
            KeyCode::Char('H') => motion(ViMotion::High),
            KeyCode::Char('M') => motion(ViMotion::Middle),
            KeyCode::Char('L') => motion(ViMotion::Low),
            KeyCode::Char('g') => {
                let mut t = term.lock();
                t.scroll_display(Scroll::Top);
                let top = Point::new(t.topmost_line(), Column(0));
                t.vi_goto_point(top);
            }
            KeyCode::Char('G') => {
                let mut t = term.lock();
                t.scroll_display(Scroll::Bottom);
                let bottom = Point::new(t.bottommost_line(), Column(0));
                t.vi_goto_point(bottom);
            }
            KeyCode::Char(ch @ ('v' | 'V')) => {
                let mut t = term.lock();
                let ty = if ch == 'V' {
                    SelectionType::Lines
                } else {
                    SelectionType::Simple
                };
                let active = self.copy.as_ref().and_then(|c| c.selecting);
                let next = (active != Some(ty)).then_some(ty);
                // Covers the cell under the cursor at once (an empty selection would not
                // follow the cursor).
                t.selection = next.map(|ty| {
                    let mut sel = Selection::new(ty, t.vi_mode_cursor.point, Side::Left);
                    sel.include_all();
                    sel
                });
                if let Some(c) = self.copy.as_mut() {
                    c.selecting = next;
                }
            }
            KeyCode::Char('y') | KeyCode::Enter => {
                let text = term.lock().selection_to_string();
                self.exit_copy();
                return match text.filter(|t| !t.is_empty()) {
                    Some(t) => PaneOutcome::Request(Request::Copy(t)),
                    None => PaneOutcome::Consumed,
                };
            }
            KeyCode::Char('/') => {
                if let Some(c) = self.copy.as_mut() {
                    c.typing = Some((String::new(), Direction::Left));
                }
            }
            KeyCode::Char('?') => {
                if let Some(c) = self.copy.as_mut() {
                    c.typing = Some((String::new(), Direction::Right));
                }
            }
            KeyCode::Char(ch @ ('n' | 'N')) => {
                if let Some((text, dir)) = self.copy.as_ref().and_then(|c| c.last.clone()) {
                    let dir = match (ch, dir) {
                        ('n', d) => d,
                        (_, Direction::Left) => Direction::Right,
                        (_, Direction::Right) => Direction::Left,
                    };
                    self.search(&text, dir);
                    // `N` searches the other way once; keep the original direction.
                    if let Some(c) = self.copy.as_mut()
                        && let Some(last) = c.last.as_mut()
                    {
                        last.1 = if ch == 'n' { dir } else { flip(dir) };
                    }
                }
            }
            _ => {}
        }
        PaneOutcome::Consumed
    }

    fn draw_grid(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let Some(term) = self.term.as_ref() else {
            return;
        };
        let t = term.lock();
        let content = t.renderable_content();
        let offset = content.display_offset as i32;
        let colors = content.colors;
        let selection = content.selection;
        let theme = ctx.theme;
        let vi = content.mode.contains(TermMode::VI);
        let vi_cursor = t.vi_mode_cursor.point;
        for cell in content.display_iter {
            let row = cell.point.line.0 + offset;
            if row < 0 || row >= i32::from(area.height) {
                continue;
            }
            let col = cell.point.column.0;
            if col >= usize::from(area.width) || cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let (x, y) = (area.x + col as u16, area.y + row as u16);
            let mut fg = map_color(cell.fg, colors, true);
            let mut bg = map_color(cell.bg, colors, false);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
                if fg == Color::Reset {
                    fg = theme.popup_bg;
                }
                if bg == Color::Reset {
                    bg = theme.fg;
                }
            }
            let mut style = Style::new().fg(fg).bg(bg);
            let f = cell.flags;
            if f.intersects(Flags::BOLD) {
                style = style.add_modifier(Modifier::BOLD);
            }
            if f.contains(Flags::ITALIC) {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if f.intersects(Flags::ALL_UNDERLINES) {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            if f.contains(Flags::DIM) {
                style = style.add_modifier(Modifier::DIM);
            }
            if f.contains(Flags::STRIKEOUT) {
                style = style.add_modifier(Modifier::CROSSED_OUT);
            }
            if selection.is_some_and(|s| s.contains(cell.point)) {
                style = style.bg(theme.selection_bg).fg(theme.fg);
            }
            if vi && cell.point == vi_cursor {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let ch = if f.contains(Flags::HIDDEN) || cell.c == '\0' {
                ' '
            } else {
                cell.c
            };
            if let Some(c) = buf.cell_mut((x, y)) {
                let mut s = String::from(ch);
                if let Some(extra) = cell.zerowidth() {
                    s.extend(extra.iter().take(8));
                }
                c.set_symbol(&s);
                c.set_style(style);
            }
        }
        let cursor = content.cursor.point;
        self.cursor = (ctx.focused
            && !vi
            && offset == 0
            && content.mode.contains(TermMode::SHOW_CURSOR)
            && cursor.line.0 >= 0
            && cursor.line.0 < i32::from(area.height)
            && cursor.column.0 < usize::from(area.width))
        .then(|| {
            Position::new(
                area.x + cursor.column.0 as u16,
                area.y + cursor.line.0 as u16,
            )
        });
        if offset > 0 && !vi {
            let label = format!(" ↑ {offset} lines (scroll down or type to return) ");
            let w = label.chars().count() as u16;
            if w < area.width {
                TextLine::styled(label, Style::new().fg(theme.badge_fg).bg(theme.accent))
                    .render(Rect::new(area.right() - w, area.y, w, 1), buf);
            }
        }
    }
}

fn flip(d: Direction) -> Direction {
    match d {
        Direction::Left => Direction::Right,
        Direction::Right => Direction::Left,
    }
}

/// Searches across the whole scrollback, wrapping at the ends.
fn alacritty_boundary() -> hefest_term::alacritty_terminal::index::Boundary {
    hefest_term::alacritty_terminal::index::Boundary::None
}

/// Copy-mode search is literal text: escape the regex syntax.
fn regex_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A terminal color as a ratatui color. The 16 ANSI colors stay ANSI so the user's terminal
/// theme applies; default foreground and background are the pane's.
fn map_color(c: VtColor, colors: &Colors, _fg: bool) -> Color {
    let ansi = [
        Color::Black,
        Color::Red,
        Color::Green,
        Color::Yellow,
        Color::Blue,
        Color::Magenta,
        Color::Cyan,
        Color::Gray,
        Color::DarkGray,
        Color::LightRed,
        Color::LightGreen,
        Color::LightYellow,
        Color::LightBlue,
        Color::LightMagenta,
        Color::LightCyan,
        Color::White,
    ];
    let indexed = |i: usize| {
        if let Some(rgb) = colors[i] {
            return Color::Rgb(rgb.r, rgb.g, rgb.b);
        }
        match ansi.get(i) {
            Some(c) => *c,
            None => Color::Indexed(i as u8),
        }
    };
    match c {
        VtColor::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        VtColor::Indexed(i) => indexed(usize::from(i)),
        VtColor::Named(n) => match n {
            NamedColor::Foreground
            | NamedColor::Background
            | NamedColor::Cursor
            | NamedColor::BrightForeground
            | NamedColor::DimForeground => {
                // An OSC 10/11 override still applies.
                match colors[n] {
                    Some(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
                    None => Color::Reset,
                }
            }
            n => {
                let i = n as usize;
                // Dim colors map onto their normal counterparts.
                let i = if i >= NamedColor::DimBlack as usize {
                    i - NamedColor::DimBlack as usize
                } else {
                    i
                };
                indexed(i)
            }
        },
    }
}

impl Pane for TerminalPane {
    fn kind(&self) -> PaneKind {
        self.kind
    }

    fn title(&self) -> String {
        let name = self
            .term
            .as_ref()
            .map(|t| t.spawn_spec().name.clone())
            .unwrap_or_else(|| "Terminal".into());
        let own = self.title.as_deref().filter(|t| !t.is_empty());
        let mut title = match self.task.as_deref().map_or(own, |_| None) {
            Some(t) => format!("{name}: {t}"),
            None => self.task.clone().unwrap_or(name),
        };
        if let Some(exit) = self.term.as_ref().and_then(Terminal::exit) {
            title.push_str(&match exit.code {
                Some(c) => format!(" (exited {c})"),
                None => " (exited)".into(),
            });
        }
        title
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        self.cursor = None;
        let theme = ctx.theme;
        let Some(term) = self.term.as_mut() else {
            let msg = match &self.error {
                Some(e) => TextLine::styled(e.clone(), Style::new().fg(theme.error)),
                None => TextLine::styled(
                    format!("Starting shell{}", ctx.glyphs.ellipsis),
                    theme.dimmed(),
                ),
            };
            msg.render(area, buf);
            return;
        };
        let exited = term.exit();
        let footer = self.copy.is_some() || exited.is_some();
        let grid = if footer && area.height > 1 {
            Rect::new(area.x, area.y, area.width, area.height - 1)
        } else {
            area
        };
        // Resize propagation: the program learns the new size before the next frame.
        term.resize(grid.width, grid.height);
        self.area = grid;
        self.draw_grid(grid, buf, ctx);
        if !footer || area.height < 2 {
            return;
        }
        let bar = Rect::new(area.x, area.bottom() - 1, area.width, 1);
        buf.set_style(bar, Style::new().bg(theme.bar_bg).fg(theme.bar_fg));
        let badge = |s: &str| {
            Span::styled(
                format!(" {s} "),
                Style::new()
                    .fg(theme.badge_fg)
                    .bg(theme.badge_pending)
                    .add_modifier(Modifier::BOLD),
            )
        };
        let line = if let Some(copy) = &self.copy {
            match (&copy.typing, &copy.message) {
                (Some((text, dir)), _) => {
                    let label = if *dir == Direction::Left { " /" } else { " ?" };
                    let spans = vec![badge("COPY"), Span::raw(label), Span::raw(text.clone())];
                    let x = bar.x + spans.iter().map(Span::width).sum::<usize>() as u16;
                    if ctx.focused {
                        self.cursor = Some(Position::new(x.min(bar.right() - 1), bar.y));
                    }
                    TextLine::from(spans)
                }
                (None, Some(msg)) => TextLine::from(vec![
                    badge("COPY"),
                    Span::styled(format!(" {msg}"), Style::new().fg(theme.warn)),
                ]),
                (None, None) => TextLine::from(vec![
                    badge("COPY"),
                    Span::styled(
                        " v select · V lines · y copy · / ? search · n N next · g G top/bottom · q exit",
                        theme.dimmed(),
                    ),
                ]),
            }
        } else {
            let code = exited
                .and_then(|e| e.code)
                .map_or_else(String::new, |c| format!(" with code {c}"));
            TextLine::from(vec![
                badge("EXITED"),
                Span::styled(
                    format!(" Process ended{code} · enter restart · esc close"),
                    theme.dimmed(),
                ),
            ])
        };
        line.render(bar, buf);
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if self.copy.is_some() {
            return self.copy_key(key);
        }
        let Some(term) = self.term.as_ref() else {
            return match key.code {
                KeyCode::Esc => PaneOutcome::Request(Request::Close),
                _ => PaneOutcome::Consumed,
            };
        };
        if term.exit().is_some() {
            return match key.code {
                KeyCode::Enter => PaneOutcome::Request(Request::RestartTerminal),
                KeyCode::Esc => PaneOutcome::Request(Request::Close),
                _ => PaneOutcome::Consumed,
            };
        }
        // shift+pageup/down scroll the scrollback, as in most terminals.
        if key.mods.shift && !key.mods.ctrl && !key.mods.alt {
            let page = i32::from(self.area.height.max(2)) - 1;
            match key.code {
                KeyCode::PageUp => {
                    term.scroll(page);
                    return PaneOutcome::Consumed;
                }
                KeyCode::PageDown => {
                    term.scroll(-page);
                    return PaneOutcome::Consumed;
                }
                _ => {}
            }
        }
        let bytes = encode_key(key, term.mode());
        if !bytes.is_empty() {
            term.scroll_to_bottom();
            term.lock().selection = None;
            term.write(&bytes);
        }
        PaneOutcome::Consumed
    }

    fn handle_paste(&mut self, text: &str) -> PaneOutcome {
        if let Some(term) = self.term.as_ref().filter(|t| t.exit().is_none()) {
            term.scroll_to_bottom();
            term.write(&encode_paste(text, term.mode()));
        }
        PaneOutcome::Consumed
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        let Some(term) = self.term.as_ref() else {
            return PaneOutcome::Ignored;
        };
        let inside = self.area.contains(Position::new(mouse.x, mouse.y));
        if inside && matches!(mouse.kind, MouseKind::Down(_)) {
            term.claim();
        }
        let mode = term.mode();
        // Programs that asked for the mouse get it, unless shift is held (then we select).
        if mode.intersects(TermMode::MOUSE_MODE) && !mouse.mods.shift && self.copy.is_none() {
            let (button, pressed, motion) = match mouse.kind {
                MouseKind::Down(b) => (button_of(b), true, false),
                MouseKind::Up(b) => (button_of(b), false, false),
                MouseKind::Drag(b) => (button_of(b), true, true),
                MouseKind::ScrollUp => (hefest_term::MouseButton::WheelUp, true, false),
                MouseKind::ScrollDown => (hefest_term::MouseButton::WheelDown, true, false),
                MouseKind::Moved => (hefest_term::MouseButton::None, false, true),
                _ => return PaneOutcome::Ignored,
            };
            if !inside && !motion {
                return PaneOutcome::Ignored;
            }
            let report = MouseReport {
                button,
                pressed,
                motion,
                col: mouse
                    .x
                    .saturating_sub(self.area.x)
                    .min(self.area.width.saturating_sub(1)),
                row: mouse
                    .y
                    .saturating_sub(self.area.y)
                    .min(self.area.height.saturating_sub(1)),
                mods: mouse.mods,
            };
            if let Some(bytes) = encode_mouse(report, mode) {
                term.write(&bytes);
            }
            return PaneOutcome::Consumed;
        }
        match mouse.kind {
            MouseKind::ScrollUp | MouseKind::ScrollDown => {
                let up = mouse.kind == MouseKind::ScrollUp;
                if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
                    && self.copy.is_none()
                {
                    // Full-screen programs (less, man) scroll with arrow keys.
                    let key = Key::plain(if up { KeyCode::Up } else { KeyCode::Down });
                    let bytes = encode_key(key, mode);
                    for _ in 0..3 {
                        term.write(&bytes);
                    }
                } else {
                    term.scroll(if up { 3 } else { -3 });
                }
            }
            MouseKind::Down(MouseButton::Left) if inside => {
                let point = self.point_at(term, mouse.x, mouse.y);
                let ty = match clicks {
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                let mut t = term.lock();
                let mut sel = Selection::new(ty, point, Side::Left);
                if clicks >= 2 {
                    sel.update(point, Side::Right);
                }
                t.selection = Some(sel);
                if t.mode().contains(TermMode::VI) {
                    t.vi_goto_point(point);
                }
                drop(t);
                self.dragging = true;
                if clicks >= 2 {
                    return self.finish_selection();
                }
            }
            MouseKind::Drag(MouseButton::Left) if self.dragging => {
                // Dragging past the edges scrolls the scrollback.
                if mouse.y < self.area.y {
                    term.scroll(1);
                } else if mouse.y >= self.area.bottom() {
                    term.scroll(-1);
                }
                let point = self.point_at(term, mouse.x, mouse.y);
                if let Some(sel) = term.lock().selection.as_mut() {
                    sel.update(point, Side::Right);
                }
            }
            MouseKind::Up(MouseButton::Left) if self.dragging => {
                self.dragging = false;
                return self.finish_selection();
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn command(&mut self, cmd: PaneCommand) -> PaneOutcome {
        let Some(term) = self.term.as_ref() else {
            return PaneOutcome::Ignored;
        };
        match cmd {
            PaneCommand::CopyMode => {
                if self.copy.is_some() {
                    self.exit_copy();
                } else {
                    self.enter_copy();
                }
            }
            PaneCommand::SendPrefix => term.write(&[0x1d]),
            PaneCommand::Clear => {
                term.clear_history();
                // ctrl+l: the shell clears the screen and redraws its prompt.
                term.write(&[0x0c]);
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::Terminal(term) => {
                self.term = Some(*term);
                self.error = None;
                self.title = None;
                self.copy = None;
                PaneOutcome::Consumed
            }
            PaneMsg::TerminalFailed(e) => {
                self.term = None;
                self.error = Some(e);
                PaneOutcome::Consumed
            }
            PaneMsg::Task(title) => {
                self.task = Some(title);
                PaneOutcome::Consumed
            }
            PaneMsg::Type(keys) => match self.term.as_ref().filter(|t| t.exit().is_none()) {
                Some(term) => {
                    term.write(&keys);
                    PaneOutcome::Consumed
                }
                None => PaneOutcome::Ignored,
            },
            PaneMsg::TerminalActivity => {
                let Some(term) = self.term.as_ref() else {
                    return PaneOutcome::Ignored;
                };
                term.take_dirty();
                let mut out = PaneOutcome::Consumed;
                for event in term.take_events() {
                    match event {
                        TermEvent::Title(t) => self.title = Some(t),
                        TermEvent::Clipboard(text) => {
                            out = PaneOutcome::Request(Request::Copy(text))
                        }
                        TermEvent::Bell => {
                            if matches!(out, PaneOutcome::Consumed) {
                                out = PaneOutcome::Request(Request::Bell);
                            }
                        }
                    }
                }
                out
            }
            _ => PaneOutcome::Ignored,
        }
    }

    fn cursor(&self) -> Option<Position> {
        self.cursor
    }

    fn exited(&self) -> bool {
        self.term.as_ref().is_some_and(|t| t.exit().is_some())
    }

    fn failed(&self) -> Option<String> {
        self.term.as_ref()?.failed()
    }

    fn close(&mut self) {
        if let Some(term) = &mut self.term {
            term.close();
        }
    }

    fn as_terminal(&self) -> Option<&Terminal> {
        self.term.as_ref()
    }

    fn attachment(&self) -> Option<crate::pane::Attachment> {
        let text = self.term.as_ref()?.lock().selection_to_string()?;
        (!text.trim().is_empty()).then(|| crate::pane::Attachment {
            text: Some(text),
            ..Default::default()
        })
    }

    fn status(&self) -> Option<PaneStatus> {
        let term = self.term.as_ref()?;
        let (cols, rows) = term.size();
        let mode = if self.copy.is_some() { "COPY" } else { "TERM" };
        Some(PaneStatus {
            mode: Some(mode.into()),
            info: format!("{} · {cols}×{rows}", term.spawn_spec().name),
        })
    }
}

impl TerminalPane {
    fn finish_selection(&mut self) -> PaneOutcome {
        let Some(term) = self.term.as_ref() else {
            return PaneOutcome::Consumed;
        };
        let text = term.lock().selection_to_string().filter(|t| !t.is_empty());
        match text {
            Some(t) if self.copy_on_select && self.copy.is_none() => {
                PaneOutcome::Request(Request::Copy(t))
            }
            Some(_) => PaneOutcome::Consumed,
            None => {
                term.lock().selection = None;
                PaneOutcome::Consumed
            }
        }
    }
}

fn button_of(b: MouseButton) -> hefest_term::MouseButton {
    match b {
        MouseButton::Left => hefest_term::MouseButton::Left,
        MouseButton::Middle => hefest_term::MouseButton::Middle,
        MouseButton::Right => hefest_term::MouseButton::Right,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[cfg(unix)]
    use std::sync::Arc;
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    #[cfg(unix)]
    fn draw(p: &mut TerminalPane, w: u16, h: u16) -> Buffer {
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

    #[cfg(unix)]
    fn text(buf: &Buffer) -> String {
        let a = buf.area;
        (a.y..a.bottom())
            .map(|y| {
                (a.x..a.right())
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A pane running `/bin/sh -c script`, drawn until `until` shows.
    #[cfg(unix)]
    fn running(script: &str, until: &str) -> (TerminalPane, Buffer) {
        let spawn = hefest_term::Spawn {
            name: "sh".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
        };
        let mut p = TerminalPane::new(true);
        let t = Terminal::spawn(spawn, 40, 8, Arc::new(|| {})).unwrap();
        p.on_message(PaneMsg::Terminal(Box::new(t)));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let buf = draw(&mut p, 40, 8);
            if text(&buf).contains(until) {
                return (p, buf);
            }
            assert!(
                Instant::now() < deadline,
                "never showed {until}:\n{}",
                text(&buf)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    #[test]
    fn draws_colors_and_shows_the_exit() {
        let (mut p, buf) = running(r"printf '\033[31mred\033[0m plain\n'; exit 4", "EXITED");
        assert!(text(&buf).contains("red plain"));
        let cell = buf.content().iter().find(|c| c.symbol() == "r").unwrap();
        assert_eq!(cell.fg, Color::Red);
        assert!(p.title().ends_with("(exited 4)"), "{}", p.title());
        assert_eq!(
            p.handle_key(Key::plain(KeyCode::Enter)),
            PaneOutcome::Request(Request::RestartTerminal)
        );
    }

    #[cfg(unix)]
    #[test]
    fn copy_mode_searches_the_scrollback_and_yanks() {
        let script = "for i in $(seq 1 40); do echo line$i; done; echo needle here; for i in $(seq 1 20); do echo after$i; done; sleep 30";
        let (mut p, _) = running(script, "after20");
        p.command(PaneCommand::CopyMode);
        for k in ["/", "n", "e", "e", "d", "l", "e", "enter"] {
            p.handle_key(Key::parse(k).unwrap());
        }
        let buf = draw(&mut p, 40, 8);
        assert!(text(&buf).contains("needle here"), "{}", text(&buf));
        // Select to the end of the word and copy it.
        for k in ["v", "e"] {
            p.handle_key(Key::parse(k).unwrap());
        }
        assert_eq!(
            p.handle_key(Key::parse("y").unwrap()),
            PaneOutcome::Request(Request::Copy("needle".into()))
        );
        assert!(p.copy.is_none());
    }

    #[test]
    fn colors_keep_ansi_and_map_dim_to_normal() {
        let colors = Colors::default();
        assert_eq!(
            map_color(VtColor::Named(NamedColor::Red), &colors, true),
            Color::Red
        );
        assert_eq!(
            map_color(VtColor::Named(NamedColor::DimRed), &colors, true),
            Color::Red
        );
        assert_eq!(
            map_color(VtColor::Named(NamedColor::BrightBlue), &colors, true),
            Color::LightBlue
        );
        assert_eq!(
            map_color(VtColor::Named(NamedColor::Foreground), &colors, true),
            Color::Reset
        );
        assert_eq!(
            map_color(VtColor::Indexed(200), &colors, true),
            Color::Indexed(200)
        );
        assert_eq!(regex_escape("a.b*"), "a\\.b\\*");
    }
}
