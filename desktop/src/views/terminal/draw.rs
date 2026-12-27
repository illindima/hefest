//! A terminal as it is drawn: the grid of characters, and blocks that fill their cells.

use super::*;

impl TerminalView {
    fn color(&self, c: Color, colors: &Colors, plain: Hsla) -> Hsla {
        let at = |i: usize| -> Hsla {
            if let Some(c) = colors[i] {
                return rgb(u32::from_be_bytes([0, c.r, c.g, c.b])).into();
            }
            rgb(match i {
                0..=15 => self.theme.ansi[i],
                16..=231 => {
                    let i = i - 16;
                    let part = |n: usize| if n == 0 { 0 } else { 55 + 40 * n as u32 };
                    part(i / 36) << 16 | part(i / 6 % 6) << 8 | part(i % 6)
                }
                _ => (8 + 10 * (i as u32 - 232)) * 0x010101,
            })
            .into()
        };
        match c {
            Color::Spec(c) => rgb(u32::from_be_bytes([0, c.r, c.g, c.b])).into(),
            Color::Indexed(i) => at(usize::from(i)),
            Color::Named(n) => match n as usize {
                i @ 0..=15 => at(i),
                i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize)
                    .contains(&i) =>
                {
                    at(i - NamedColor::DimBlack as usize).opacity(0.7)
                }
                _ => plain,
            },
        }
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) -> Frame {
        let mono = font(self.theme.size.mono);
        let sys = window.text_system().clone();
        let id = sys.resolve_font(&mono);
        let fs = px(self.theme.size.terminal);
        let tall = f32::from(sys.ascent(id, fs)) + f32::from(sys.descent(id, fs)).abs();
        self.cell = size(
            f32::from(sys.layout_width(id, fs, 'm')).max(1.),
            (tall * 1.12).ceil().max(1.),
        );
        self.bounds = bounds;
        self.unseen = false;
        let (cols, rows) = self.cells();
        match &mut self.term {
            Some(t) => t.resize(cols, rows),
            None if self.ask == Some(Ask::WhenShown) => {
                self.ask = Some(Ask::Asked);
                cx.emit(TerminalEvent::Begin);
            }
            None if self.ask.is_some() => {}
            None if self.error.is_none() && !self.ended => self.start(cols, rows),
            None => {}
        }
        let mut frame = Frame {
            behind: Vec::new(),
            text: Vec::new(),
            blocks: Vec::new(),
            hollow: None,
        };
        let Some(term) = &self.term else {
            return frame;
        };

        let theme = self.theme;
        let focused = self.focus.is_focused(window) && window.is_window_active();
        let origin = point(bounds.left() + px(PAD), bounds.top() + px(PAD));
        let place = |col: usize, row: i32, cells: usize| {
            Bounds::new(
                point(
                    origin.x + px(col as f32 * self.cell.width),
                    origin.y + px(row as f32 * self.cell.height),
                ),
                size(px(cells as f32 * self.cell.width), px(self.cell.height)),
            )
        };

        // Neighbouring cells that look the same are shaped together.
        struct Run {
            row: i32,
            col: usize,
            cells: usize,
            text: String,
            style: TextRun,
        }
        let mut runs: Vec<Run> = Vec::new();
        let mut backs: Vec<(i32, usize, usize, Hsla)> = Vec::new();

        let t = term.lock();
        let content = t.renderable_content();
        let offset = content.display_offset as i32;
        let cursor = content.cursor;
        for cell in content.display_iter {
            let (row, col) = (cell.point.line.0 + offset, cell.point.column.0);
            let f = cell.flags;
            if f.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let cells = if f.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            let mut fg = self.color(cell.fg, content.colors, theme.text);
            let has_back = cell.bg != Color::Named(NamedColor::Background);
            let mut bg = has_back.then(|| self.color(cell.bg, content.colors, theme.plate));
            if f.contains(Flags::INVERSE) {
                let old = fg;
                fg = bg.unwrap_or(theme.plate);
                bg = Some(old);
            }
            if f.contains(Flags::DIM) {
                fg = fg.opacity(0.6);
            }
            if content.selection.is_some_and(|s| s.contains(cell.point)) {
                bg = Some(theme.selection);
            }
            if cell.point == cursor.point && cursor.shape != CursorShape::Hidden {
                let b = place(col, row, cells);
                match cursor.shape {
                    _ if !focused => frame.hollow = Some(b),
                    CursorShape::Beam => frame.blocks.push((
                        Bounds::new(b.origin, size(px(2.), b.size.height)),
                        theme.ember,
                    )),
                    CursorShape::Underline => frame.blocks.push((
                        Bounds::new(
                            point(b.left(), b.bottom() - px(2.)),
                            size(b.size.width, px(2.)),
                        ),
                        theme.ember,
                    )),
                    _ => {
                        bg = Some(theme.ember);
                        fg = theme.plate;
                    }
                }
            }
            if let Some(bg) = bg {
                match backs.last_mut() {
                    Some(b) if b.0 == row && b.1 + b.2 == col && b.3 == bg => b.2 += cells,
                    _ => backs.push((row, col, cells, bg)),
                }
            }
            if f.contains(Flags::HIDDEN) || cell.c == '\0' {
                continue;
            }
            let lined = f.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
            if cell.c == ' ' && !lined {
                continue;
            }
            // Fonts leave seams between block characters; rectangles do not.
            if let Some(parts) = block(cell.c) {
                let b = place(col, row, 1);
                for (x0, y0, x1, y1, alpha) in parts {
                    let at = |x: f32, y: f32| {
                        point(
                            (b.left() + b.size.width * x).round(),
                            (b.top() + b.size.height * y).round(),
                        )
                    };
                    frame.blocks.push((
                        Bounds::from_corners(at(x0, y0), at(x1, y1)),
                        fg.opacity(alpha),
                    ));
                }
                continue;
            }
            let mut face = mono.clone();
            if f.contains(Flags::BOLD) {
                face.weight = FontWeight::BOLD;
            }
            if f.contains(Flags::ITALIC) {
                face.style = FontStyle::Italic;
            }
            let mut text = String::from(cell.c);
            text.extend(cell.zerowidth().into_iter().flatten().take(8));
            let style = TextRun {
                len: text.len(),
                font: face,
                color: fg,
                background_color: None,
                underline: f.intersects(Flags::ALL_UNDERLINES).then(|| UnderlineStyle {
                    color: Some(fg),
                    thickness: px(1.),
                    wavy: f.contains(Flags::UNDERCURL),
                }),
                strikethrough: f.contains(Flags::STRIKEOUT).then(|| StrikethroughStyle {
                    color: Some(fg),
                    thickness: px(1.),
                }),
            };
            match runs.last_mut() {
                Some(r)
                    if r.row == row
                        && r.col + r.cells == col
                        && cells == 1
                        && cell.c.is_ascii()
                        && r.text.is_ascii()
                        && r.style.color == style.color
                        && r.style.font == style.font
                        && r.style.underline == style.underline
                        && r.style.strikethrough == style.strikethrough =>
                {
                    r.text.push_str(&text);
                    r.style.len += text.len();
                    r.cells += 1;
                }
                _ => runs.push(Run {
                    row,
                    col,
                    cells,
                    text,
                    style,
                }),
            }
        }
        let end = t.screen_lines() as i32;
        drop(t);

        let row = (cursor.point.line.0 + offset).clamp(0, end.max(1) - 1);
        self.caret = place(cursor.point.column.0, row, 1);
        if !self.composing.is_empty() {
            let text = self.composing.clone();
            let cells = text.chars().count();
            backs.push((row, cursor.point.column.0, cells, theme.popup));
            runs.push(Run {
                row,
                col: cursor.point.column.0,
                cells: 1,
                style: TextRun {
                    len: text.len(),
                    font: mono.clone(),
                    color: theme.text,
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        color: Some(theme.steel),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    strikethrough: None,
                },
                text,
            });
        }

        frame.behind = backs
            .into_iter()
            .map(|(row, col, cells, color)| (place(col, row, cells), color))
            .collect();
        frame.text = runs
            .into_iter()
            .map(|r| {
                let at = place(r.col, r.row, 1).origin;
                let width = (r.cells > 1 && r.text.is_ascii()).then_some(px(self.cell.width));
                (at, sys.shape_line(r.text.into(), fs, &[r.style], width))
            })
            .collect();
        frame
    }

    fn listen(&self, this: &gpui::Entity<Self>, window: &mut Window) {
        if !self.selecting && self.reporting.is_none() {
            return;
        }
        let v = this.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase.bubble() {
                v.update(cx, |v, cx| v.on_drag(e, cx));
            }
        });
        let v = this.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() {
                v.update(cx, |v, cx| v.on_up(e, cx));
            }
        });
    }
}

/// Left, top, right, bottom and opacity, in a cell of size 1.
pub type Part = (f32, f32, f32, f32, f32);

/// Block elements (`▀█▌░▙`…) as rectangles.
pub fn block(c: char) -> Option<Vec<Part>> {
    let n = u32::from(c);
    let eighth = |n: u32| n as f32 / 8.;
    Some(match n {
        0x2580 => vec![(0., 0., 1., 0.5, 1.)],
        0x2581..=0x2588 => vec![(0., 1. - eighth(n - 0x2580), 1., 1., 1.)],
        0x2589..=0x258f => vec![(0., 0., eighth(0x2590 - n), 1., 1.)],
        0x2590 => vec![(0.5, 0., 1., 1., 1.)],
        0x2591..=0x2593 => vec![(0., 0., 1., 1., (n - 0x2590) as f32 * 0.25)],
        0x2594 => vec![(0., 0., 1., 0.125, 1.)],
        0x2595 => vec![(0.875, 0., 1., 1., 1.)],
        0x2596..=0x259f => {
            // Quadrants: upper left, upper right, lower left, lower right.
            let on = [
                0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111,
            ][(n - 0x2596) as usize];
            [
                (0b1000, 0., 0.),
                (0b0100, 0.5, 0.),
                (0b0010, 0., 0.5),
                (0b0001, 0.5, 0.5),
            ]
            .into_iter()
            .filter(|(bit, ..)| on & bit != 0)
            .map(|(_, x, y)| (x, y, x + 0.5, y + 0.5, 1.))
            .collect()
        }
        _ => return None,
    })
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, that) = (cx.entity(), cx.entity());
        let t = self.theme;
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(t.plate)
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|v, _: &ClearTerminal, _, cx| v.clear(cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_scroll(cx.listener(Self::on_wheel))
            .on_drop(cx.listener(Self::on_files))
            .child(
                canvas(
                    move |bounds, window, cx| this.update(cx, |v, cx| v.layout(bounds, window, cx)),
                    move |bounds, frame, window, cx| {
                        that.read(cx).listen(&that, window);
                        let focus = that.read(cx).focus.clone();
                        let handler = ElementInputHandler::new(bounds, that.clone());
                        window.handle_input(&focus, handler, cx);
                        let high = px(that.read(cx).cell.height);
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            for (b, color) in &frame.behind {
                                window.paint_quad(fill(*b, *color));
                            }
                            for (at, line) in &frame.text {
                                let _ = line.paint(*at, high, TextAlign::Left, None, window, cx);
                            }
                            for (b, color) in &frame.blocks {
                                window.paint_quad(fill(*b, *color));
                            }
                            if let Some(b) = frame.hollow {
                                window.paint_quad(outline(b, t.faint, gpui::BorderStyle::Solid));
                            }
                        });
                    },
                )
                .size_full(),
            )
            .children(self.error.clone().map(|e| {
                div()
                    .absolute()
                    .top_3()
                    .left_3()
                    .right_3()
                    .text_color(t.removed)
                    .child(e)
            }))
    }
}
