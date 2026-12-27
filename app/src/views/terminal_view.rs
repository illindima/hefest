//! A shell in a pane: Hefest's terminal (a real PTY and the alacritty emulator), drawn with
//! GPUI.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementInputHandler,
    EntityInputHandler, EventEmitter, ExternalPaths, FocusHandle, Focusable, FontStyle, FontWeight,
    Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, ShapedLine, StrikethroughStyle, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, canvas, div, fill, font, outline, point, prelude::*, px, rgb, size,
};
use hefest_agents::voice::Press;
use hefest_core::{Key, KeyCode, Mods};
use hefest_sys::shells::ShellProfile;
use hefest_term::alacritty_terminal::grid::Dimensions;
use hefest_term::alacritty_terminal::index::{Column, Line, Point as Cell, Side};
use hefest_term::alacritty_terminal::selection::{Selection, SelectionType};
use hefest_term::alacritty_terminal::term::TermMode;
use hefest_term::alacritty_terminal::term::cell::Flags;
use hefest_term::alacritty_terminal::term::color::Colors;
use hefest_term::alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use hefest_term::keep::Open;
use hefest_term::{
    MouseReport, Spawn, TermEvent, Terminal, encode_key, encode_mouse, encode_paste,
};

use crate::base::actions::*;
use crate::base::keys::to_key;
use crate::base::platform::MAC;
use crate::base::theme::Theme;

const PAD: f32 = 8.;

pub enum TerminalEvent {
    Title,
    /// The program printed something.
    Output,
    Bell,
    /// The program ended.
    Closed,
    /// Enter was pressed after the program ended.
    Again,
    /// It is shown, and its program is to be started.
    Begin,
    /// Something to tell the user.
    Said(String),
    /// The program in it, not the user, put something on the clipboard.
    Copied,
}

const FALLBACK: &str = if MAC { "/bin/sh" } else { "cmd.exe" };

/// What starts a shell: `profile`, else the first one found.
pub fn shell(profile: Option<ShellProfile>, cwd: PathBuf) -> Spawn {
    let profile = profile.or_else(|| hefest_sys::shells::shell_profiles().into_iter().next());
    let (name, program, args) = match profile {
        Some(s) => (s.name, s.program, s.args),
        None => ("shell".to_string(), FALLBACK.into(), vec![]),
    };
    Spawn {
        name,
        program,
        args,
        cwd,
        env: vec![],
    }
}

/// By then a terminal is drawn, if its window is.
const DRAWN: Duration = Duration::from_millis(500);

struct Frame {
    behind: Vec<(Bounds<Pixels>, Hsla)>,
    text: Vec<(Point<Pixels>, ShapedLine)>,
    blocks: Vec<(Bounds<Pixels>, Hsla)>,
    hollow: Option<Bounds<Pixels>>,
}

pub struct TerminalView {
    term: Option<Terminal>,
    /// Finds or starts the keeper of what runs in it.
    open: Option<Open>,
    /// Somebody else says what runs in it, once it is shown.
    ask: Option<Ask>,
    /// When it started.
    since: Instant,
    spawn: Spawn,
    wake: mpsc::UnboundedSender<()>,
    error: Option<String>,
    title: String,
    /// What was started in it from the app; stands in for what the shell calls itself.
    pub task: Option<String>,
    focus: FocusHandle,
    theme: Theme,
    cell: gpui::Size<f32>,
    bounds: Bounds<Pixels>,
    selecting: bool,
    /// The button a program in the terminal is being told about.
    reporting: Option<hefest_term::MouseButton>,
    /// Scrolling not yet worth a whole line.
    owed: f32,
    /// Typed once the program starts.
    first: Option<String>,
    /// Text an input method is still composing.
    composing: String,
    caret: Bounds<Pixels>,
    ended: bool,
    /// Starts without having been shown.
    unseen: bool,
    typed: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    WhenShown,
    Asked,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    pub fn new(mut spawn: Spawn, theme: Theme, cx: &mut Context<Self>) -> Self {
        // Apps started from Finder have no locale; without one, zsh mangles non-ASCII text.
        if std::env::var_os("LANG").is_none() {
            spawn.env.push(("LANG".into(), "en_US.UTF-8".into()));
        }
        let (wake, mut woken) = mpsc::unbounded();
        cx.spawn(async move |this, cx| {
            while woken.next().await.is_some() {
                if this.update(cx, |t, cx| t.output(cx)).is_err() {
                    break;
                }
                // The first output shows at once; a flood is looked at once a frame.
                cx.background_executor()
                    .timer(Duration::from_millis(7))
                    .await;
            }
        })
        .detach();
        Self {
            title: spawn.name.clone(),
            task: None,
            term: None,
            open: None,
            ask: None,
            since: Instant::now(),
            spawn,
            wake,
            error: None,
            focus: cx.focus_handle(),
            theme,
            cell: size(7., 16.),
            bounds: Bounds::default(),
            selecting: false,
            reporting: None,
            owed: 0.,
            first: None,
            composing: String::new(),
            typed: 0,
            caret: Bounds::default(),
            ended: false,
            unseen: false,
        }
    }

    /// Starts it soon, shown or not: a window that is covered or minimised is not drawn, and
    /// what the user started must not wait for that.
    pub fn start_soon(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(DRAWN);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.unseen = true;
                if this.ask == Some(Ask::WhenShown) {
                    this.ask = Some(Ask::Asked);
                    cx.emit(TerminalEvent::Begin);
                }
                this.start_unseen();
            });
        })
        .detach();
    }

    /// The size to start with if it is not shown: that of one in the same place.
    pub fn sized_like(&mut self, other: &Self) {
        (self.bounds, self.cell) = (other.bounds, other.cell);
    }

    pub fn was_shown(&self) -> bool {
        self.bounds.size.width > px(2. * PAD)
    }

    fn start_unseen(&mut self) {
        if self.unseen && self.ask.is_none() && !self.started() {
            let (cols, rows) = if self.was_shown() {
                self.cells()
            } else {
                (100, 30)
            };
            self.start(cols, rows);
        }
    }

    /// Columns and rows that fit into its bounds.
    fn cells(&self) -> (u16, u16) {
        let fit = |all: Pixels, one: f32| (f32::from(all) - 2. * PAD) / one;
        let size = self.bounds.size;
        (
            fit(size.width, self.cell.width).max(2.) as u16,
            fit(size.height, self.cell.height).max(1.) as u16,
        )
    }

    /// Types `line` and enter once the program is up.
    pub fn run(&mut self, line: String) {
        self.first = Some(line + "\r");
    }

    /// Stops what runs (as ctrl+c does) and types `line` and enter.
    pub fn run_instead(&mut self, line: String, cx: &mut Context<Self>) {
        let ready = self.since.elapsed() >= hefest_core::model::task::STARTING;
        let Some(term) = self.term.as_ref().filter(|_| ready) else {
            self.run(line);
            self.restart(self.spawn.clone(), cx);
            return;
        };
        term.write(b"\x03");
        let timer = cx
            .background_executor()
            .timer(hefest_core::model::task::STOPPING);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, _| {
                if let Some(term) = &this.term {
                    term.write(format!("{line}\r").as_bytes());
                }
            });
        })
        .detach();
    }

    /// Nothing starts until [`TerminalEvent::Begin`] is answered with [`Self::begin`].
    pub fn wait(&mut self) {
        self.ask = Some(Ask::WhenShown);
    }

    /// `open`: it runs in a process of its own.
    pub fn begin(&mut self, spawn: Spawn, open: Option<Open>, cx: &mut Context<Self>) {
        self.restart(spawn, cx);
        self.open = open;
        self.ask = None;
        self.start_unseen();
    }

    /// The user is done with what runs in it.
    pub fn close(&mut self) {
        if let Some(term) = &mut self.term {
            term.close();
        }
    }

    /// What runs in it, as far as it has started.
    pub fn terminal(&self) -> Option<&Terminal> {
        self.term.as_ref()
    }

    /// Starts over with another program (or the same one again).
    pub fn restart(&mut self, spawn: Spawn, cx: &mut Context<Self>) {
        self.title.clone_from(&spawn.name);
        self.spawn = spawn;
        self.term = None;
        self.error = None;
        self.ended = false;
        cx.notify();
    }

    /// Shows why the program could not start.
    pub fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        self.ended = true;
        cx.notify();
    }

    /// The shell's name.
    pub fn program(&self) -> &str {
        &self.spawn.name
    }

    /// A program starts when its terminal is first shown.
    pub fn started(&self) -> bool {
        self.term.is_some() || self.ended
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn selected(&self) -> Option<String> {
        let term = self.term.as_ref()?;
        let text = term.lock().selection_to_string();
        text.filter(|t| !t.trim().is_empty())
    }

    /// Forgets everything above the prompt.
    fn clear(&mut self, cx: &mut Context<Self>) {
        if let Some(term) = &self.term {
            term.clear_history();
            self.write(b"\x0c");
            cx.notify();
        }
    }

    pub fn title(&self) -> &str {
        self.task.as_ref().unwrap_or(&self.title)
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// The row of the cursor.
    pub fn cursor_row(&self) -> usize {
        self.term.as_ref().map_or(0, |t| t.around_cursor().0)
    }

    /// Whether nothing is typed in the prompt of the Claude Code in it.
    pub fn prompt_is_empty(&self) -> bool {
        self.term.as_ref().is_some_and(|t| {
            let (_, left, right) = t.around_cursor();
            hefest_agents::voice::empty_prompt(&left, &right)
        })
    }

    /// How often the user typed into it.
    pub fn typed(&self) -> usize {
        self.typed
    }

    /// Presses keys for the user, but never Return after a line. Returns the key that has to be held from now on.
    pub fn press(&mut self, press: &Press, cx: &mut Context<Self>) -> Option<Key> {
        let mode = self.term.as_ref()?.mode();
        match press {
            Press::Hold(key) => {
                self.write(&encode_key(*key, mode));
                return Some(*key);
            }
            Press::Keys(keys) => keys.iter().for_each(|k| self.write(&encode_key(*k, mode))),
            // Return comes later: see `Workspace::enter_later`.
            Press::Line(line) => self.write(line.as_bytes()),
            Press::Nothing => {}
        }
        cx.notify();
        None
    }

    pub fn screen(&self) -> String {
        self.term
            .as_ref()
            .map(Terminal::screen_text)
            .unwrap_or_default()
    }

    fn output(&mut self, cx: &mut Context<Self>) {
        let Some(term) = &self.term else { return };
        term.take_dirty();
        for event in term.take_events() {
            match event {
                TermEvent::Title(title) => {
                    self.title = if title.trim().is_empty() {
                        self.spawn.name.clone()
                    } else {
                        title
                    };
                    cx.emit(TerminalEvent::Title);
                }
                TermEvent::Clipboard(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    cx.emit(TerminalEvent::Copied);
                }
                TermEvent::Bell => cx.emit(TerminalEvent::Bell),
            }
        }
        cx.emit(TerminalEvent::Output);
        if term.exit().is_some() && !self.ended {
            self.ended = true;
            cx.emit(TerminalEvent::Closed);
        }
        cx.notify();
    }

    fn write(&self, bytes: &[u8]) {
        if let Some(term) = &self.term
            && !bytes.is_empty()
        {
            let mut t = term.lock();
            t.selection = None;
            drop(t);
            term.scroll_to_bottom();
            term.write(bytes);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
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

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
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

    /// Types text into a prompt, for the user to send.
    pub fn add_line(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(term) = &self.term {
            let text = hefest_term::unsent(text, term.mode());
            self.paste_text(&text, cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.paste_text(&text, cx);
        }
    }

    /// Files dropped from Finder become their paths.
    fn on_files(&mut self, files: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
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

    fn on_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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

    fn on_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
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

    fn on_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        if let Some(button) = self.reporting.take() {
            self.report(button, false, false, e.position, e.modifiers);
        }
        self.selecting = false;
        cx.notify();
    }

    fn on_wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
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

    fn start(&mut self, cols: u16, rows: u16) {
        let wake = self.wake.clone();
        let notify = Arc::new(move || {
            let _ = wake.unbounded_send(());
        });
        let spawn = self.spawn.clone();
        let started = match self.open.take() {
            Some(open) => Terminal::join(spawn, cols, rows, notify, open),
            None => Terminal::spawn(spawn, cols, rows, notify),
        };
        match started {
            Ok(t) => {
                if let Some(first) = self.first.take() {
                    t.write(first.as_bytes());
                }
                self.term = Some(t);
                self.since = Instant::now();
            }
            Err(e) => {
                self.error = Some(e);
                self.ended = true;
            }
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
type Part = (f32, f32, f32, f32, f32);

/// Block elements (`▀█▌░▙`…) as rectangles.
fn block(c: char) -> Option<Vec<Part>> {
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use gpui::{AppContext as _, TestAppContext};
    use hefest_term::Spawn;

    use super::{DRAWN, TerminalEvent, TerminalView, block};
    use crate::base::theme::Theme;

    fn view(cx: &mut TestAppContext) -> gpui::Entity<TerminalView> {
        let spawn = Spawn {
            name: "none".into(),
            // That it was tried shows. A real one has threads, which these tests cannot have.
            program: std::env::temp_dir().join("hefest-no-such-program"),
            args: vec![],
            cwd: std::env::temp_dir(),
            env: vec![],
        };
        cx.new(|cx| TerminalView::new(spawn, Theme::dark(), cx))
    }

    #[gpui::test]
    fn what_the_user_started_does_not_wait_to_be_drawn(cx: &mut TestAppContext) {
        let (lazy, soon, asks) = (view(cx), view(cx), view(cx));
        let asked = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = asked.clone();
        cx.update(|cx| {
            soon.update(cx, |v, cx| v.start_soon(cx));
            asks.update(cx, |v, cx| {
                v.wait();
                v.start_soon(cx);
            });
            cx.subscribe(&asks, move |view, event, cx| {
                if matches!(event, TerminalEvent::Begin) {
                    count.set(count.get() + 1);
                    view.update(cx, |v, cx| v.begin(v.spawn.clone(), None, cx));
                }
            })
            .detach();
        });
        cx.run_until_parked();
        assert!(!cx.read(|cx| soon.read(cx).started() || asks.read(cx).started()));
        cx.executor().advance_clock(DRAWN * 2);
        cx.run_until_parked();
        assert!(cx.read(|cx| soon.read(cx).started() && asks.read(cx).started()));
        assert!(!cx.read(|cx| lazy.read(cx).started()));
        assert_eq!(asked.get(), 1);
        assert!(cx.read(|cx| soon.read(cx).error.is_some()));
    }

    #[test]
    fn block_characters_cover_the_right_part_of_the_cell() {
        assert_eq!(block('█'), Some(vec![(0., 0., 1., 1., 1.)]));
        assert_eq!(block('▄'), Some(vec![(0., 0.5, 1., 1., 1.)]));
        assert_eq!(block('▌'), Some(vec![(0., 0., 0.5, 1., 1.)]));
        // Claude Code's logo: ▛ all but the lower right, ▜ all but the lower left, ▝ and ▘.
        let quads = |c| block(c).map(|b| b.iter().map(|q| (q.0, q.1)).collect::<Vec<_>>());
        assert_eq!(quads('▛'), Some(vec![(0., 0.), (0.5, 0.), (0., 0.5)]));
        assert_eq!(quads('▜'), Some(vec![(0., 0.), (0.5, 0.), (0.5, 0.5)]));
        assert_eq!(quads('▝'), Some(vec![(0.5, 0.)]));
        assert_eq!(quads('▘'), Some(vec![(0., 0.)]));
        assert_eq!(block('a'), None);
    }
}
