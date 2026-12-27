//! A shell in a pane: Hefest's terminal (a real PTY and the alacritty emulator), drawn with
//! GPUI.

mod draw;
pub mod input;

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
    pub behind: Vec<(Bounds<Pixels>, Hsla)>,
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
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use gpui::{AppContext as _, TestAppContext};
    use hefest_term::Spawn;

    use super::draw::block;
    use super::{DRAWN, TerminalEvent, TerminalView};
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
