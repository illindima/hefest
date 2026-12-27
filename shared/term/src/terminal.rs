//! A running terminal: the child process, its PTY, and the emulator state.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use hefest_sys::caps;
use hefest_sys::process::ProcessTree;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::keep::{Line, Open, Shown};

/// Lines of scrollback kept per terminal.
pub const SCROLLBACK: usize = 10_000;

/// What to run in the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spawn {
    /// Shown in the pane title until the program sets one.
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Variables it gets. One that is empty is taken away from those it would have had.
    pub env: Vec<(String, String)>,
}

/// Things the program did that the UI handles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    /// The program set the window title (empty: reset).
    Title(String),
    Bell,
    /// OSC 52: the program copied text to the clipboard.
    Clipboard(String),
}

/// How the process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    /// `None` if the status could not be read.
    pub code: Option<u32>,
}

/// How much may wait for a program that does not read: what is typed or pasted, and answers to
/// its own questions.
const MOST_TYPED: usize = 64 * 1024 * 1024;
const MOST_ANSWERED: usize = 64 * 1024;

/// The longest title and clipboard text a program may set.
const MOST_TITLE: usize = 256;
const MOST_COPIED: usize = 8 * 1024 * 1024;

/// Writes to the program on a thread of its own: one that does not read what it is sent would
/// otherwise stop whoever writes, the window with everything in it.
#[derive(Clone)]
pub(crate) struct Writer {
    send: std::sync::mpsc::Sender<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
}

impl Writer {
    fn new(mut to: Box<dyn Write + Send>) -> std::io::Result<Self> {
        let (send, bytes) = std::sync::mpsc::channel::<Vec<u8>>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = waiting.clone();
        let thread = std::thread::Builder::new().name("hefest-pty-write".into());
        thread.spawn(move || {
            for b in bytes {
                let done = to.write_all(&b).and_then(|()| to.flush());
                left.fetch_sub(b.len(), Ordering::AcqRel);
                if done.is_err() {
                    break;
                }
            }
        })?;
        Ok(Self { send, waiting })
    }

    /// What would make more than `most` wait is dropped.
    fn write(&self, bytes: &[u8], most: usize) {
        let before = self.waiting.fetch_add(bytes.len(), Ordering::AcqRel);
        if before + bytes.len() > most || self.send.send(bytes.to_vec()).is_err() {
            self.waiting.fetch_sub(bytes.len(), Ordering::AcqRel);
        }
    }
}

/// Receives the emulator's requests. Answers to queries (device attributes, cursor
/// position) go straight back to the program.
#[derive(Clone)]
pub struct Listener {
    events: Arc<Mutex<Vec<TermEvent>>>,
    /// None: nobody to answer.
    writer: Option<Writer>,
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Listener")
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let push = |e| {
            if let Ok(mut events) = self.events.lock() {
                events.push(e);
            }
        };
        match event {
            Event::PtyWrite(text) => {
                if let Some(w) = &self.writer {
                    w.write(text.as_bytes(), MOST_ANSWERED);
                }
            }
            Event::Title(title) => push(TermEvent::Title(title.chars().take(MOST_TITLE).collect())),
            Event::ResetTitle => push(TermEvent::Title(String::new())),
            Event::ClipboardStore(_, text) if text.len() <= MOST_COPIED => {
                push(TermEvent::Clipboard(text));
            }
            Event::Bell => push(TermEvent::Bell),
            _ => {}
        }
    }
}

/// Grid size for the emulator.
#[derive(Debug, Clone, Copy)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Where the program runs.
enum Behind {
    /// Here: it ends with the terminal.
    Here {
        writer: Writer,
        master: Box<dyn MasterPty + Send>,
        tree: ProcessTree,
    },
    /// In a keeper: it goes on (see [`crate::keep`]).
    Kept(Line),
}

/// Sees the program's bytes when the emulator, still locked, has got them: what happened, how
/// many of the last bytes it holds back, and the bytes.
pub(crate) type Tap = Box<dyn FnMut(&Events, usize, &[u8]) + Send>;

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    behind: Behind,
    events: Arc<Mutex<Vec<TermEvent>>>,
    exit: Arc<Mutex<Option<Exit>>>,
    dirty: Arc<AtomicBool>,
    size: (u16, u16),
    spawn: Spawn,
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("name", &self.spawn.name)
            .field("pid", &self.pid())
            .finish_non_exhaustive()
    }
}

impl Terminal {
    /// Starts `spawn` on a new PTY of `cols`×`rows`. `notify` is called (from a background
    /// thread) when new output or an exit is waiting, once until [`Terminal::take_dirty`].
    pub fn spawn(
        spawn: Spawn,
        cols: u16,
        rows: u16,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Terminal, String> {
        Self::spawn_with(spawn, cols, rows, notify, None)
    }

    /// Shows a program that runs in a keeper, which `open` finds or starts. This returns at
    /// once; if there is no connection in the end, [`Terminal::failed`] says why.
    pub fn join(
        spawn: Spawn,
        cols: u16,
        rows: u16,
        notify: Arc<dyn Fn() + Send + Sync>,
        open: Open,
    ) -> Result<Terminal, String> {
        let size = (cols.max(2), rows.max(1));
        let events = Events::default();
        let term = emulator(size, events.clone(), None);
        let shown = Shown {
            term: Arc::new(FairMutex::new(term)),
            events: events.clone(),
            exit: Arc::default(),
            dirty: Arc::default(),
            notify,
        };
        let (term, exit, dirty) = (shown.term.clone(), shown.exit.clone(), shown.dirty.clone());
        Ok(Terminal {
            term,
            behind: Behind::Kept(crate::keep::join(open, size, shown)?),
            events,
            exit,
            dirty,
            size,
            spawn,
        })
    }

    pub(crate) fn spawn_with(
        spawn: Spawn,
        cols: u16,
        rows: u16,
        notify: Arc<dyn Fn() + Send + Sync>,
        mut tap: Option<Tap>,
    ) -> Result<Terminal, String> {
        let (cols, rows) = (cols.max(2), rows.max(1));
        let pty = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("cannot open a terminal: {e}"))?;
        let mut cmd = CommandBuilder::new(&spawn.program);
        cmd.args(&spawn.args);
        cmd.cwd(&spawn.cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "hefest");
        for name in caps::COLOR_VARS {
            match std::env::var_os(name) {
                Some(value) => cmd.env(name, value),
                None => cmd.env_remove(name),
            }
        }
        if let Some(shared) = caps::wslenv(cmd.get_env("WSLENV")) {
            cmd.env("WSLENV", shared);
        }
        // Hefest may have been started by an agent of another Hefest. What that one was told does
        // not count here.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("HEFEST_AGENT_") {
                cmd.env_remove(name);
            }
        }
        for (k, v) in &spawn.env {
            match v.is_empty() {
                true => cmd.env_remove(k),
                false => cmd.env(k, v),
            }
        }
        let mut child = pty
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("cannot start {}: {e}", spawn.program.display()))?;
        drop(pty.slave);
        let tree = ProcessTree::adopt(child.as_ref());
        let mut reader = pty
            .master
            .try_clone_reader()
            .map_err(|e| format!("terminal reader: {e}"))?;
        let writer = pty.master.take_writer();
        let writer = writer.map_err(|e| format!("terminal writer: {e}"))?;
        let writer = Writer::new(writer).map_err(|e| format!("terminal writer: {e}"))?;
        let events = Arc::new(Mutex::new(Vec::new()));
        let term = emulator((cols, rows), events.clone(), Some(writer.clone()));
        let term = Arc::new(FairMutex::new(term));
        let dirty = Arc::new(AtomicBool::new(false));
        let exit = Arc::new(Mutex::new(None));

        // Output: parse a chunk at a time, then signal the UI once until it has looked.
        let (t, d, n) = (term.clone(), dirty.clone(), notify.clone());
        let raised = events.clone();
        std::thread::Builder::new()
            .name("hefest-pty-read".into())
            .spawn(move || {
                let mut parser: Processor = Processor::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(len) => {
                            let mut term = t.lock();
                            parser.advance(&mut *term, &buf[..len]);
                            if let Some(tap) = &mut tap {
                                tap(&raised, parser.sync_bytes_count(), &buf[..len]);
                            }
                            drop(term);
                            if !d.swap(true, Ordering::AcqRel) {
                                n();
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        // Exit: waited for apart from the reader (ConPTY keeps the reader open until the
        // pseudo console closes).
        let (x, d) = (exit.clone(), dirty.clone());
        std::thread::Builder::new()
            .name("hefest-pty-wait".into())
            .spawn(move || {
                let code = child.wait().ok().map(|s| s.exit_code());
                // Let the last output land before reporting the exit.
                std::thread::sleep(std::time::Duration::from_millis(30));
                if let Ok(mut x) = x.lock() {
                    *x = Some(Exit { code });
                }
                d.store(true, Ordering::Release);
                notify();
            })
            .map_err(|e| e.to_string())?;
        Ok(Terminal {
            term,
            behind: Behind::Here {
                writer,
                master: pty.master,
                tree,
            },
            events,
            exit,
            dirty,
            size: (cols, rows),
            spawn,
        })
    }

    pub fn spawn_spec(&self) -> &Spawn {
        &self.spawn
    }

    pub fn pid(&self) -> Option<u32> {
        match &self.behind {
            Behind::Here { tree, .. } => tree.pid(),
            Behind::Kept(_) => None,
        }
    }

    pub(crate) fn emulator(&self) -> Arc<FairMutex<Term<Listener>>> {
        self.term.clone()
    }

    fn line(&self) -> Option<&Line> {
        match &self.behind {
            Behind::Here { .. } => None,
            Behind::Kept(line) => Some(line),
        }
    }

    /// Whether the program goes on without this window.
    pub fn kept(&self) -> bool {
        self.line().is_some()
    }

    /// Why there is no connection to its keeper (any more).
    pub fn failed(&self) -> Option<String> {
        self.line().and_then(Line::failed)
    }

    /// Something for the keeper to note.
    pub fn note(&self, bytes: &[u8]) {
        if let Some(line) = self.line() {
            line.note(bytes);
        }
    }

    /// This window is the one that is used now: a terminal shown in several gets its size.
    pub fn claim(&self) {
        if let Some(line) = self.line() {
            line.claim();
        }
    }

    /// The window closes the terminal for good. That ends the program, unless another window
    /// shows it too.
    pub fn close(&mut self) {
        match &mut self.behind {
            Behind::Here { tree, .. } => tree.kill(),
            Behind::Kept(line) => line.close(false),
        }
    }

    /// Forgets the lines above the screen.
    pub fn clear_history(&self) {
        self.term.lock().grid_mut().clear_history();
        if let Some(line) = self.line() {
            line.forget();
        }
    }

    /// Sends bytes (keys, paste) to the program.
    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            match &self.behind {
                Behind::Here { writer, .. } => writer.write(bytes, MOST_TYPED),
                Behind::Kept(line) => line.typed(bytes),
            }
        }
    }

    /// The emulator, locked (keep it short: the reader waits meanwhile).
    pub fn lock(&self) -> impl std::ops::DerefMut<Target = Term<Listener>> + '_ {
        self.term.lock()
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    /// The size it has. If another window shows it too, that may be the size of that one.
    pub fn size(&self) -> (u16, u16) {
        self.line().map_or(self.size, Line::size)
    }

    /// Resizes the PTY (the program gets `SIGWINCH` / a ConPTY resize) and the grid. A keeper
    /// is asked to, and the grid follows.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.resize_then(cols, rows, || {});
    }

    /// `then` is called while the emulator is still locked.
    pub(crate) fn resize_then(&mut self, cols: u16, rows: u16, then: impl FnOnce()) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        if (cols, rows) == self.size {
            return;
        }
        self.size = (cols, rows);
        match &self.behind {
            Behind::Here { master, .. } => {
                let _ = master.resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                });
                let mut term = self.term.lock();
                set_size(&mut term, (cols, rows));
                then();
            }
            Behind::Kept(line) => line.resize((cols, rows)),
        }
    }

    /// Scrolls the view through the scrollback (positive: up, into history).
    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
    }

    /// Whether output or an exit arrived since the last call; re-arms the notification.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn take_events(&self) -> Vec<TermEvent> {
        self.events
            .lock()
            .map(|mut e| std::mem::take(&mut *e))
            .unwrap_or_default()
    }

    pub fn exit(&self) -> Option<Exit> {
        self.exit.lock().ok().and_then(|x| *x)
    }

    /// Ends the process tree now (also done on drop, but for one with a keeper).
    pub fn kill(&mut self) {
        match &mut self.behind {
            Behind::Here { tree, .. } => tree.kill(),
            Behind::Kept(line) => line.close(true),
        }
    }

    /// The row of the cursor on the screen, and the text before and after it. What is only
    /// faint, such as a hint, is left out.
    pub fn around_cursor(&self) -> (usize, String, String) {
        use alacritty_terminal::index::Column;
        use alacritty_terminal::term::cell::Flags;
        let term = self.term.lock();
        let grid = term.grid();
        let at = grid.cursor.point;
        let row = &grid[at.line];
        let text = |from: usize, to: usize| -> String {
            let cells = (from..to).map(|c| &row[Column(c)]);
            let solid = cells.filter(|c| !c.flags.contains(Flags::DIM));
            solid.map(|c| c.c).collect()
        };
        let (col, all) = (at.column.0, grid.columns());
        (at.line.0.max(0) as usize, text(0, col), text(col, all))
    }

    /// The visible screen as plain text, one line per row (trailing blanks trimmed).
    pub fn screen_text(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let mut out = String::new();
        for line in 0..grid.screen_lines() {
            let row =
                &grid[alacritty_terminal::index::Line(line as i32 - grid.display_offset() as i32)];
            let text: String = (0..grid.columns())
                .map(|c| row[alacritty_terminal::index::Column(c)].c)
                .collect();
            out.push_str(text.trim_end());
            out.push('\n');
        }
        out
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Behind::Here { tree, .. } = &mut self.behind {
            tree.kill();
        }
    }
}

/// An empty emulator; `writer`: who gets the answers to a program's questions.
pub(crate) fn emulator(size: (u16, u16), events: Events, writer: Option<Writer>) -> Term<Listener> {
    let config = Config {
        scrolling_history: SCROLLBACK,
        osc52: Osc52::OnlyCopy,
        ..Config::default()
    };
    let size = Size {
        cols: usize::from(size.0),
        rows: usize::from(size.1),
    };
    Term::new(config, &size, Listener { events, writer })
}

pub(crate) fn set_size(term: &mut Term<Listener>, (cols, rows): (u16, u16)) {
    term.resize(Size {
        cols: usize::from(cols),
        rows: usize::from(rows),
    });
}

/// Feeds bytes straight into an emulator (benchmarks and tests: no process).
pub fn feed(term: &mut Term<Listener>, parser: &mut Processor, bytes: &[u8]) {
    parser.advance(term, bytes);
}

/// Events an emulator raised, shared with its listener.
pub type Events = Arc<Mutex<Vec<TermEvent>>>;

/// An emulator with no process behind it (benchmarks and tests), and its event queue.
pub fn detached(cols: usize, rows: usize) -> (Term<Listener>, Events) {
    let events = Events::default();
    let size = (cols as u16, rows as u16);
    (emulator(size, events.clone(), None), events)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use alacritty_terminal::vte::ansi::Color;
    use std::time::{Duration, Instant};

    #[cfg(unix)]
    fn shell() -> Spawn {
        let p = hefest_sys::shells::shell_profiles()
            .into_iter()
            .next()
            .unwrap();
        Spawn {
            name: p.name,
            program: p.program,
            // No login profile: tests want a quiet, quick shell.
            args: Vec::new(),
            cwd: std::env::temp_dir(),
            env: vec![("PS1".into(), "$ ".into())],
        }
    }

    fn wait_for(t: &Terminal, what: &str, done: impl Fn(&Terminal) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(t) {
            assert!(
                Instant::now() < deadline,
                "timed out: {what}\n{}",
                t.screen_text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    // The PTY tests use POSIX shell syntax; Windows is covered by the ConPTY notes in
    // docs/PLATFORM_NOTES.md until CI runs there.
    #[cfg(unix)]
    #[test]
    fn runs_a_shell_echoes_resizes_and_exits() {
        let woke = Arc::new(AtomicBool::new(false));
        let w = woke.clone();
        let mut t = Terminal::spawn(
            shell(),
            60,
            10,
            Arc::new(move || w.store(true, Ordering::SeqCst)),
        )
        .unwrap();
        t.write(b"echo hefest-$((40+2))\r");
        wait_for(&t, "echo", |t| t.screen_text().contains("hefest-42"));
        assert!(woke.load(Ordering::SeqCst));
        assert!(t.take_dirty());
        t.resize(80, 20);
        assert_eq!(t.lock().columns(), 80);
        t.write(b"stty size\r");
        wait_for(&t, "resize reached the program", |t| {
            t.screen_text().lines().any(|l| l.trim() == "20 80")
        });
        t.write(b"exit 3\r");
        wait_for(&t, "exit", |t| t.exit().is_some());
        assert_eq!(t.exit().unwrap().code, Some(3));
    }

    #[test]
    fn colors_titles_and_scrollback() {
        let (mut term, events) = detached(20, 3);
        let mut p = Processor::new();
        feed(
            &mut term,
            &mut p,
            b"\x1b]0;my title\x07\x1b[31mred\x1b[0m\r\n",
        );
        for i in 0..10 {
            feed(&mut term, &mut p, format!("line {i}\r\n").as_bytes());
        }
        assert!(term.grid().history_size() >= 8);
        let first =
            &term.grid()[alacritty_terminal::index::Line(-(term.grid().history_size() as i32))];
        assert_eq!(first[alacritty_terminal::index::Column(0)].c, 'r');
        assert!(matches!(
            first[alacritty_terminal::index::Column(0)].fg,
            alacritty_terminal::vte::ansi::Color::Named(
                alacritty_terminal::vte::ansi::NamedColor::Red
            )
        ));
        assert_eq!(
            *events.lock().unwrap(),
            vec![TermEvent::Title("my title".into())]
        );
    }

    /// Also through Windows' console, which writes them anew.
    #[test]
    fn a_program_shows_its_colors_and_does_not_get_what_is_taken_away() {
        let red = "\x1b[38;2;9;8;7mred\x1b[0m";
        let (program, args, taken) = if cfg!(windows) {
            let script = format!("echo {red}& if not defined USERPROFILE echo none");
            ("cmd", vec!["/D".into(), "/C".into(), script], "USERPROFILE")
        } else {
            let script = format!("printf '{red} %s%s' ${{HOME-no}} ${{NO_COLOR-ne}}");
            ("/bin/sh", vec!["-c".into(), script], "HOME")
        };
        let without = [taken, "NO_COLOR"].map(|k| (k.to_string(), String::new()));
        let spawn = Spawn {
            name: "colors".into(),
            program: hefest_sys::shells::which(program).unwrap(),
            args,
            cwd: std::env::temp_dir(),
            env: without.to_vec(),
        };
        let t = Terminal::spawn(spawn, 60, 10, Arc::new(|| {})).unwrap();
        wait_for(&t, "both", |t| {
            let text = t.screen_text();
            text.contains("red") && text.contains("none")
        });
        let term = t.emulator();
        let term = term.lock();
        let first = term.grid().display_iter().find(|c| c.c == 'r').unwrap();
        let Color::Spec(rgb) = first.fg else {
            panic!("{:?}", first.fg)
        };
        assert_eq!((rgb.r, rgb.g, rgb.b), (9, 8, 7));
    }

    #[cfg(unix)]
    #[test]
    fn killing_ends_the_process_tree() {
        let mut spec = shell();
        spec.args = Vec::new();
        let mut t = Terminal::spawn(spec, 40, 5, Arc::new(|| {})).unwrap();
        let start = Instant::now();
        t.kill();
        wait_for(&t, "killed", |t| t.exit().is_some());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_does_not_read_stops_nobody() {
        // Asks for the cursor's place again and again, and reads no answer.
        let ask = "stty raw -echo; i=0; while [ $i -lt 20000 ]; do printf '\\033[6n'; i=$((i+1)); done; printf done; sleep 30";
        let mut spawn = shell();
        spawn.program = "/bin/sh".into();
        spawn.args = vec!["-c".into(), ask.into()];
        let t = Terminal::spawn(spawn, 60, 10, Arc::new(|| {})).unwrap();
        wait_for(&t, "all asked", |t| t.screen_text().contains("done"));
        let started = Instant::now();
        t.write(&[b'x'; 1024 * 1024]);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
