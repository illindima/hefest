//! Keys, the mouse and the clipboard in a terminal.

use super::*;

impl TerminalView {
    pub fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.composing.is_empty() {
            return;
        }
        let Some(key) = to_key(&e.keystroke) else {
            return;
        };
        if self.ended {
            if key == Key::new(KeyCode::Enter, Mods::NONE) {
                cx.emit(TerminalEvent::Again);
                cx.stop_propagation();
            }
            return;
        }
        let Some(term) = &self.term else { return };
        // Letters come back through macOS, which knows about dead keys and input methods.
        if matches!(key.code, KeyCode::Char(_)) && key.mods == Mods::NONE {
            return;
        }
        // Other cmd shortcuts are the app's, never the shell's.
        let edits = matches!(
            key.code,
            KeyCode::Left | KeyCode::Right | KeyCode::Backspace
        );
        if key.mods.cmd && !edits {
            return;
        }
        // As in other terminals of Windows: a copy when something is selected, else an interrupt.
        if !MAC && key == Key::new(KeyCode::Char('c'), Mods::CTRL) && self.copy_selection(cx) {
            if let Some(term) = &self.term {
                term.lock().selection = None;
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let bytes = encode_key(key, term.mode());
        if !bytes.is_empty() {
            self.typed += 1;
            self.write(&bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    /// Whether there was something to copy.
    fn copy_selection(&self, cx: &mut Context<Self>) -> bool {
        let text = self
            .term
            .as_ref()
            .and_then(|t| t.lock().selection_to_string());
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return true;
        }
        false
    }

    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(term) = &self.term {
            self.write(&encode_paste(text, term.mode()));
            cx.notify();
        }
    }

    /// Presses Enter: sends what is in the prompt.
    pub fn enter(&mut self, cx: &mut Context<Self>) {
        self.write(b"\r");
        cx.notify();
    }

    /// Types text into a prompt as it is, for the user to send.
    pub fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(term) = &self.term {
            let text = hefest_term::typed(text, term.mode());
            self.paste_text(&text, cx);
        }
    }

    /// Types a line into a prompt, for the user to send.
    pub fn add_line(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(term) = &self.term {
            let text = hefest_term::unsent(text, term.mode());
            self.paste_text(&text, cx);
        }
    }

    pub fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.paste_text(&text, cx);
        }
    }

    /// Files dropped from Finder become their paths.
    pub fn on_files(&mut self, files: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let paths = files.paths().iter();
        let paths: Option<Vec<String>> = paths.map(|p| hefest_sys::shells::quoted(p)).collect();
        let Some(paths) = paths else {
            let why =
                "This file’s name has characters that a shell would act on, so it was not typed.";
            cx.emit(TerminalEvent::Said(why.into()));
            return;
        };
        self.paste_text(&format!("{} ", paths.join(" ")), cx);
    }

    fn cell_at(&self, p: Point<Pixels>) -> (u16, u16, Side) {
        let x = (f32::from(p.x - self.bounds.left()) - PAD).max(0.) / self.cell.width;
        let y = (f32::from(p.y - self.bounds.top()) - PAD).max(0.) / self.cell.height;
        let (cols, rows) = self.term.as_ref().map_or((80, 24), Terminal::size);
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (
            (x as u16).min(cols.saturating_sub(1)),
            (y as u16).min(rows.saturating_sub(1)),
            side,
        )
    }

    fn report(
        &self,
        button: hefest_term::MouseButton,
        pressed: bool,
        motion: bool,
        at: Point<Pixels>,
        m: gpui::Modifiers,
    ) -> bool {
        let Some(term) = &self.term else { return false };
        let (col, row, _) = self.cell_at(at);
        let report = MouseReport {
            button,
            pressed,
            motion,
            col,
            row,
            mods: Mods {
                ctrl: m.control,
                alt: m.alt,
                shift: m.shift,
                cmd: false,
            },
        };
        match encode_mouse(report, term.mode()) {
            Some(bytes) => {
                term.write(&bytes);
                true
            }
            None => false,
        }
    }

    fn wants_mouse(&self, m: gpui::Modifiers) -> bool {
        // Shift selects text even in programs that take the mouse.
        !m.shift
            && self
                .term
                .as_ref()
                .is_some_and(|t| t.mode().intersects(TermMode::MOUSE_MODE))
    }

    pub fn on_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if let Some(term) = &self.term {
            term.claim();
        }
        if self.wants_mouse(e.modifiers) {
            let button = hefest_term::MouseButton::Left;
            self.report(button, true, false, e.position, e.modifiers);
            self.reporting = Some(button);
        } else if let Some(term) = &self.term {
            let (col, row, side) = self.cell_at(e.position);
            let mut t = term.lock();
            let offset = t.grid().display_offset() as i32;
            let at = Cell::new(Line(i32::from(row) - offset), Column(usize::from(col)));
            let kind = match (e.click_count.max(1) - 1) % 3 {
                0 => SelectionType::Simple,
                1 => SelectionType::Semantic,
                _ => SelectionType::Lines,
            };
            t.selection = Some(Selection::new(kind, at, side));
            drop(t);
            self.selecting = true;
        }
        cx.notify();
    }

    pub fn on_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(button) = self.reporting {
            self.report(button, true, true, e.position, e.modifiers);
            return;
        }
        let Some(term) = &self.term else { return };
        if e.position.y < self.bounds.top() {
            term.scroll(1);
        } else if e.position.y > self.bounds.bottom() {
            term.scroll(-1);
        }
        let (col, row, side) = self.cell_at(e.position);
        let mut t = term.lock();
        let offset = t.grid().display_offset() as i32;
        let at = Cell::new(Line(i32::from(row) - offset), Column(usize::from(col)));
        if let Some(s) = t.selection.as_mut() {
            s.update(at, side);
        }
        drop(t);
        cx.notify();
    }

    pub fn on_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        if let Some(button) = self.reporting.take() {
            self.report(button, false, false, e.position, e.modifiers);
        }
        self.selecting = false;
        cx.notify();
    }

    pub fn on_wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(term) = &self.term else { return };
        self.owed += f32::from(e.delta.pixel_delta(px(self.cell.height)).y);
        let lines = (self.owed / self.cell.height).trunc();
        self.owed -= lines * self.cell.height;
        let (n, up) = (lines.abs() as usize, lines > 0.);
        if n == 0 {
            return;
        }
        let mode = term.mode();
        if self.wants_mouse(e.modifiers) {
            let button = if up {
                hefest_term::MouseButton::WheelUp
            } else {
                hefest_term::MouseButton::WheelDown
            };
            for _ in 0..n {
                self.report(button, true, false, e.position, e.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            // less and man scroll with the arrow keys.
            let key = if up { KeyCode::Up } else { KeyCode::Down };
            term.write(&encode_key(Key::new(key, Mods::NONE), mode).repeat(n));
        } else {
            term.scroll(lines as i32);
        }
        cx.notify();
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composing.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let n = self.composing.encode_utf16().count();
        (n > 0).then_some(0..n)
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        self.typed += 1;
        self.write(text.as_bytes());
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = text.to_string();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.caret)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
