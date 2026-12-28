//! The mouse in an editor: clicking, selecting, scrolling, pointing.

use super::*;

impl EditorView {
    pub fn scroll_px(&self) -> f32 {
        self.ed.scroll_line as f32 * self.theme.size.code_row + self.part
    }

    fn max_scroll(&self) -> f32 {
        let all = self.doc().text().len_lines() as f32 * self.theme.size.code_row;
        (all - f32::from(self.bounds.size.height)).max(0.)
    }

    pub fn scroll_to(&mut self, y: f32) {
        let y = y.clamp(0., self.max_scroll());
        self.ed.scroll_line = (y / self.theme.size.code_row) as usize;
        self.part = y - self.ed.scroll_line as f32 * self.theme.size.code_row;
    }

    /// How much there is from left to right, with a little room for the cursor.
    pub(super) fn all_across(&self) -> f32 {
        (self.widest.map_or(0, |w| w.1) + 4) as f32 * self.cell
    }

    fn max_across(&self) -> f32 {
        (self.all_across() - f32::from(self.text.size.width)).max(0.)
    }

    pub(super) fn scroll_across(&mut self, x: f32) {
        self.scroll_x = x.clamp(0., self.max_across());
    }

    #[cfg(test)]
    pub fn across(&self) -> f32 {
        self.scroll_x
    }

    #[cfg(test)]
    pub fn middle(&self) -> Point<Pixels> {
        self.text.center()
    }

    /// The line drawn there.
    #[cfg(test)]
    pub fn line_at(&self, p: Point<Pixels>) -> usize {
        let y = f32::from(p.y - self.text.top()) + self.part;
        self.ed.scroll_line + (y / self.theme.size.code_row) as usize
    }

    pub fn on_wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.modifiers.secondary(cx) {
            cx.stop_propagation();
            if let Some(up) = self.turns.turn(e.delta) {
                self.assist.close();
                self.zoom_at = Some(f32::from(e.position.y - self.text.top()));
                window.dispatch_action(zoom_action(up), cx);
            }
            return;
        }
        let d = e.delta.pixel_delta(px(self.theme.size.code_row));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        self.assist.close();
        self.told = None;
        // A trackpad always drifts a little: follow the direction that was meant.
        if dy.abs() >= dx.abs() {
            self.scroll_to(self.scroll_px() - dy);
        } else {
            self.scroll_across(self.scroll_x - dx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn char_at(&self, p: Point<Pixels>) -> usize {
        let row = (f32::from(p.y - self.text.top()) + self.part).max(0.) / self.theme.size.code_row;
        let wanted = self.ed.scroll_line + row as usize;
        let Some(line) = self
            .lines
            .iter()
            .find(|l| l.index == wanted)
            .or(self.lines.last())
        else {
            return 0;
        };
        line.char_at(p.x - self.text.left() + px(self.scroll_x))
    }

    pub fn thumb(&self) -> Option<Bounds<Pixels>> {
        let max = self.max_scroll();
        if max <= 0. {
            return None;
        }
        let h = f32::from(self.bounds.size.height);
        let len = (h * h / (h + max)).max(28.);
        let top = (h - len) * self.scroll_px() / max;
        Some(Bounds::new(
            point(
                self.bounds.right() - px(BAR - 3.),
                self.bounds.top() + px(top),
            ),
            size(px(6.), px(len)),
        ))
    }

    /// The one below, if a line is longer than the pane is wide.
    pub fn thumb_across(&self) -> Option<Bounds<Pixels>> {
        let max = self.max_across();
        if max <= 0. {
            return None;
        }
        let w = f32::from(self.text.size.width);
        let len = (w * w / (w + max)).max(28.).min(w);
        let left = (w - len) * self.scroll_x / max;
        Some(Bounds::new(
            point(
                self.text.left() + px(left),
                self.bounds.bottom() + px((BAR - 6.) / 2.),
            ),
            size(px(len), px(6.)),
        ))
    }

    pub fn on_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if e.position.x > self.bounds.right() - px(BAR)
            && let Some(thumb) = self.thumb()
        {
            let at = f32::from(e.position.y - thumb.top());
            let inside = at >= 0. && at <= f32::from(thumb.size.height);
            self.grabbed = Some(if inside {
                at
            } else {
                f32::from(thumb.size.height) / 2.
            });
            self.drag_bar(e.position.y);
        } else if e.position.y > self.bounds.bottom()
            && let Some(thumb) = self.thumb_across()
        {
            let at = f32::from(e.position.x - thumb.left());
            let wide = f32::from(thumb.size.width);
            let inside = (0. ..=wide).contains(&at);
            self.grabbed_across = Some(if inside { at } else { wide / 2. });
            self.drag_across(e.position.x);
        } else {
            self.assist.close();
            self.told = None;
            // A click in the text is an answer to nothing: the line's number, or a command.
            if self.ed.asks() {
                self.ed.prompt = None;
            }
            let pos = self.char_at(e.position);
            let define = e.modifiers.secondary(cx);
            self.ed.mouse(
                &self.file.borrow(),
                MouseAction::Press {
                    pos,
                    clicks: ((e.click_count.max(1) - 1) % 3 + 1) as u8,
                    extend: e.modifiers.shift,
                    add: e.modifiers.alt,
                },
            );
            cx.emit(EditorEvent::Changed);
            if define {
                self.ed.mouse(&self.file.borrow(), MouseAction::Release);
                cx.emit(EditorEvent::Definition);
            }
        }
        cx.notify();
    }

    pub fn on_right(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.assist.close();
        let pos = self.char_at(e.position);
        let r = self.ed.primary();
        if !(r.anchor.min(r.head)..r.anchor.max(r.head)).contains(&pos) {
            let press = MouseAction::Press {
                pos,
                clicks: 1,
                extend: false,
                add: false,
            };
            self.ed.mouse(&self.file.borrow(), press);
            self.ed.mouse(&self.file.borrow(), MouseAction::Release);
        }
        cx.emit(EditorEvent::Menu(e.position));
        cx.notify();
    }

    /// Where something about the cursor's line is shown.
    pub fn below_caret(&self) -> Point<Pixels> {
        let index = self.doc().text().char_to_line(self.ed.primary().head);
        let row = (index as f32 - self.ed.scroll_line as f32).max(0.) + 1.;
        let y = self.text.top() + px(row * self.theme.size.code_row - self.part + 4.);
        point(self.text.left(), y.min(self.text.bottom()))
    }

    /// The character under the pointer, if there is text there.
    fn under(&self, p: Point<Pixels>) -> Option<usize> {
        if !self.text.contains(&p) {
            return None;
        }
        let row = (f32::from(p.y - self.text.top()) + self.part) / self.theme.size.code_row;
        let index = self.ed.scroll_line + row as usize;
        let line = self.lines.iter().find(|l| l.index == index)?;
        let x = p.x - self.text.left() + px(self.scroll_x);
        if x > line.shaped.width() {
            return None;
        }
        // The one it is on, not the gap it is nearest to.
        let byte = line.shaped.index_for_x(x)?;
        let after = line.starts.partition_point(|s| *s <= byte);
        Some(line.first_char + after.saturating_sub(1))
    }

    pub fn on_hover(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.pressed_button.is_none() {
            let at = self.under(e.position);
            self.point_link(at, e.modifiers.secondary(cx), cx);
            self.point_at_note(Some(e.position), cx);
            self.point_at(at, cx);
        }
    }

    /// ⌘ was pressed or let go over a name.
    pub fn on_held(
        &mut self,
        e: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.under(window.mouse_position());
        self.point_link(at, e.modifiers.secondary(cx), cx);
    }

    /// Where the text is, in the window.
    pub fn text_bounds(&self) -> Bounds<Pixels> {
        self.text
    }

    /// The top left corner of a character, if its line is on screen.
    pub fn corner_of(&self, at: usize) -> Option<(Pixels, Pixels)> {
        let index = self.doc().text().char_to_line(at);
        let line = self.lines.iter().find(|l| l.index == index)?;
        let row = (index - self.ed.scroll_line.min(index)) as f32;
        Some((
            self.text.left() - px(self.scroll_x) + line.x(at - line.first_char),
            self.text.top() + px(row * self.theme.size.code_row - self.part),
        ))
    }

    fn drag_bar(&mut self, y: Pixels) {
        if let (Some(grabbed), Some(thumb)) = (self.grabbed, self.thumb()) {
            let room = f32::from(self.bounds.size.height - thumb.size.height).max(1.);
            let top = f32::from(y - self.bounds.top()) - grabbed;
            self.scroll_to(top / room * self.max_scroll());
        }
    }

    fn drag_across(&mut self, x: Pixels) {
        if let (Some(grabbed), Some(thumb)) = (self.grabbed_across, self.thumb_across()) {
            let room = f32::from(self.text.size.width - thumb.size.width).max(1.);
            let left = f32::from(x - self.text.left()) - grabbed;
            self.scroll_across(left / room * self.max_across());
        }
    }

    pub fn on_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.grabbed.is_some() {
            self.drag_bar(e.position.y);
        } else if self.grabbed_across.is_some() {
            self.drag_across(e.position.x);
        } else if self.ed.is_dragging() {
            // Past an edge, the text moves along.
            if e.position.y < self.bounds.top() {
                self.scroll_to(self.scroll_px() - self.theme.size.code_row);
            } else if e.position.y > self.bounds.bottom() {
                self.scroll_to(self.scroll_px() + self.theme.size.code_row);
            }
            if e.position.x < self.text.left() {
                self.scroll_across(self.scroll_x - 2. * self.cell);
            } else if e.position.x > self.text.right() {
                self.scroll_across(self.scroll_x + 2. * self.cell);
            }
            let pos = self.char_at(e.position);
            self.ed
                .mouse(&self.file.borrow(), MouseAction::Drag { pos });
            cx.emit(EditorEvent::Changed);
        } else {
            return;
        }
        cx.notify();
    }
}
