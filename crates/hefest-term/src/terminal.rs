//! A running terminal: the child process, its PTY, and the emulator state.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use hefest_sys::process::ProcessTree;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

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

type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

/// Receives the emulator's requests. Answers to queries (device attributes, cursor
/// position) go straight back to the program.
#[derive(Clone)]
pub struct Listener {
    events: Arc<Mutex<Vec<TermEvent>>>,
    writer: Writer,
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
            Event::PtyWrite(text) => write_all(&self.writer, text.as_bytes()),
            Event::Title(title) => push(TermEvent::Title(title)),
            Event::ResetTitle => push(TermEvent::Title(String::new())),
            Event::ClipboardStore(_, text) => push(TermEvent::Clipboard(text)),
            Event::Bell => push(TermEvent::Bell),
            _ => {}
        }
    }
}

fn write_all(writer: &Writer, bytes: &[u8]) {
    if let Ok(mut w) = writer.lock() {
        let _ = w.write_all(bytes);
        let _ = w.flush();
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

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    writer: Writer,
    master: Box<dyn MasterPty + Send>,
    tree: ProcessTree,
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
            .field("pid", &self.tree.pid())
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
        for (k, v) in &spawn.env {
            cmd.env(k, v);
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
        let writer: Writer = Arc::new(Mutex::new(
            pty.master
                .take_writer()
                .map_err(|e| format!("terminal writer: {e}"))?,
        ));
        let events = Arc::new(Mutex::new(Vec::new()));
        let listener = Listener {
            events: events.clone(),
            writer: writer.clone(),
        };
        let config = Config {
            scrolling_history: SCROLLBACK,
            osc52: Osc52::OnlyCopy,
            ..Config::default()
        };
        let size = Size {
            cols: usize::from(cols),
            rows: usize::from(rows),
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener)));
        let dirty = Arc::new(AtomicBool::new(false));
        let exit = Arc::new(Mutex::new(None));

        // Output: parse a chunk at a time, then signal the UI once until it has looked.
        let (t, d, n) = (term.clone(), dirty.clone(), notify.clone());
        std::thread::Builder::new()
            .name("hefest-pty-read".into())
            .spawn(move || {
                let mut parser: Processor = Processor::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(len) => {
                            parser.advance(&mut *t.lock(), &buf[..len]);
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
            writer,
            master: pty.master,
            tree,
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
        self.tree.pid()
    }

    /// Sends bytes (keys, paste) to the program.
    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            write_all(&self.writer, bytes);
        }
    }

    /// The emulator, locked (keep it short: the reader waits meanwhile).
    pub fn lock(&self) -> impl std::ops::DerefMut<Target = Term<Listener>> + '_ {
        self.term.lock()
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Resizes the PTY (the program gets `SIGWINCH` / a ConPTY resize) and the grid.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        if (cols, rows) == self.size {
            return;
        }
        self.size = (cols, rows);
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        self.term.lock().resize(Size {
            cols: usize::from(cols),
            rows: usize::from(rows),
        });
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

    /// Ends the process tree now (also done on drop).
    pub fn kill(&mut self) {
        self.tree.kill();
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
        self.tree.kill();
    }
}

/// Feeds bytes straight into an emulator (benchmarks and tests: no process).
pub fn feed(term: &mut Term<Listener>, parser: &mut Processor, bytes: &[u8]) {
    parser.advance(term, bytes);
}

/// Events an emulator raised, shared with its listener.
pub type Events = Arc<Mutex<Vec<TermEvent>>>;

/// An emulator with no process behind it (benchmarks and tests), and its event queue.
pub fn detached(cols: usize, rows: usize) -> (Term<Listener>, Events) {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let listener = Listener {
        events: events.clone(),
        writer: Arc::new(Mutex::new(Box::new(std::io::sink()))),
    };
    let term = Term::new(
        Config {
            scrolling_history: SCROLLBACK,
            ..Config::default()
        },
        &Size { cols, rows },
        listener,
    );
    (term, events)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[cfg(unix)]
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

    #[cfg(unix)]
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
}
