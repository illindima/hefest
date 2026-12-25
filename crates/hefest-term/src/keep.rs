//! Terminals that outlive the window they are shown in. A keeper, a process of its own, has the
//! program and its emulator ([`serve`]); windows come and go ([`Terminal::join`]), several at
//! once if they like. Each has an emulator too, so that drawing, scrolling and selecting ask
//! nobody. One that comes gets what makes its emulator like the keeper's (see
//! [`crate::replay`]), then the same bytes as all.
//!
//! What is sent, both ways, is a letter for its kind, a length, and that many bytes.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::Processor;
use hefest_sys::local::{self, Door, Key, Stream};

use crate::replay::replay;
use crate::terminal::{Events, Exit, Listener, Spawn, TermEvent, Terminal, emulator};

/// What is said, and how. One of another version is not talked to.
const VERSION: u8 = 1;

/// The file in a keeper's folder that says why it could not start.
const FAILED: &str = "failed";

/// How much may wait for a window that does not keep up. After that it gets the latest screen
/// instead of all that led there.
const MOST_BEHIND: usize = 4 * 1024 * 1024;
/// The largest thing sent at once.
const LARGEST: usize = 64 * 1024 * 1024;
const CHUNK: usize = 256 * 1024;
/// For whoever knocks to say who they are.
const PATIENCE: Duration = Duration::from_secs(5);

mod to_keeper {
    pub const HELLO: u8 = b'h';
    pub const SIZE: u8 = b's';
    pub const TYPED: u8 = b't';
    pub const NOTE: u8 = b'n';
    pub const FORGET: u8 = b'f';
    /// The window closes it for good; another that shows it keeps it.
    pub const CLOSE: u8 = b'c';
    pub const END: u8 = b'e';
}

mod to_window {
    pub const WELCOME: u8 = b'w';
    /// Start over with an emulator of this size.
    pub const SCREEN: u8 = b'r';
    pub const OUTPUT: u8 = b'o';
    pub const SIZE: u8 = b's';
    /// The program rang while nobody was there.
    pub const RANG: u8 = b'b';
    pub const EXIT: u8 = b'x';
}

fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(kind);
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn read_frame(from: &mut impl Read, most: usize) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 5];
    from.read_exact(&mut head)?;
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > most {
        return Err(io::Error::other("too long"));
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body)?;
    Ok((head[0], body))
}

fn size_bytes((cols, rows): (u16, u16)) -> [u8; 4] {
    let ([a, b], [c, d]) = (cols.to_le_bytes(), rows.to_le_bytes());
    [a, b, c, d]
}

/// Sizes no window has would only cost memory.
fn size_of(bytes: &[u8]) -> Option<(u16, u16)> {
    let &[a, b, c, d] = bytes else { return None };
    let (cols, rows) = (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]));
    Some((cols.clamp(2, 2000), rows.clamp(1, 2000)))
}

fn hold<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Bytes the emulator has got but made nothing of yet: half a letter, or half a command. One
/// that joins needs them, or it would take the other half for text.
#[derive(Debug, Default)]
struct Unfinished {
    at: At,
    begun: Vec<u8>,
    /// Between "begin" and "end" of an update the emulator holds everything back.
    held: Vec<u8>,
    /// The lines the program scrolls, which cannot be read from the emulator.
    region: Vec<u8>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum At {
    #[default]
    Text,
    /// This many bytes of a letter are missing.
    Letter(u8),
    Escape,
    Command,
    /// A title, a link, a clipboard text... (this one may end with a bell)
    Said(bool),
}

/// Unfinished text longer than this is given up.
const MOST_BEGUN: usize = 16 * 1024 * 1024;

impl Unfinished {
    /// `held`: how many of the last bytes the emulator holds back.
    fn see(&mut self, bytes: &[u8], held: usize) {
        for &b in bytes {
            self.byte(b);
        }
        if held == 0 {
            self.held.clear();
        } else {
            self.held.extend(bytes);
            let old = self.held.len().saturating_sub(held);
            self.held.drain(..old);
        }
    }

    fn byte(&mut self, b: u8) {
        let next = match (self.at, b) {
            (_, 0x1b) => {
                self.begun.clear();
                At::Escape
            }
            (At::Escape | At::Command | At::Said(_), 0x18 | 0x1a) => At::Text,
            (At::Letter(1), 0x80..=0xbf) => At::Text,
            (At::Letter(n), 0x80..=0xbf) => At::Letter(n - 1),
            (At::Text | At::Letter(_), _) => {
                self.begun.clear();
                match b {
                    0xc2..=0xdf => At::Letter(1),
                    0xe0..=0xef => At::Letter(2),
                    0xf0..=0xf4 => At::Letter(3),
                    _ => At::Text,
                }
            }
            (At::Escape, b'[') => At::Command,
            (At::Escape, b']') => At::Said(true),
            (At::Escape, b'P' | b'X' | b'^' | b'_') => At::Said(false),
            (At::Escape, b'c') => {
                self.region.clear();
                At::Text
            }
            (At::Escape, 0x30..=0x7e) => At::Text,
            (At::Command, 0x40..=0x7e) => {
                let numbers = self.begun.get(2..).unwrap_or_default();
                let plain = numbers.iter().all(|c| c.is_ascii_digit() || *c == b';');
                if b == b'r' && plain {
                    self.region = [&self.begun[..], b"r"].concat();
                }
                At::Text
            }
            (At::Said(true), 0x07) => At::Text,
            (at, _) => at,
        };
        self.at = next;
        if next == At::Text || self.begun.len() > MOST_BEGUN {
            self.at = At::Text;
            self.begun.clear();
        } else {
            self.begun.push(b);
        }
    }

    fn bytes(&self) -> Vec<u8> {
        if self.held.is_empty() {
            return self.begun.clone();
        }
        [b"\x1b[?2026h", &self.held[..]].concat()
    }
}

/// A window that looks on.
struct Window {
    id: u64,
    send: mpsc::Sender<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
    /// It got nothing for a while, as too much was waiting.
    behind: bool,
}

impl Window {
    fn tell(&self, kind: u8, body: &[u8]) {
        let bytes = frame(kind, body);
        self.waiting.fetch_add(bytes.len(), Ordering::AcqRel);
        let _ = self.send.send(bytes);
    }
}

#[derive(Default)]
struct Room {
    windows: Vec<Window>,
    unfinished: Unfinished,
    title: String,
    /// The program rang while no window was there.
    rang: bool,
    size: (u16, u16),
    /// When something last happened.
    last: Option<Instant>,
}

impl std::fmt::Debug for Keep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Keep").field(&self.spawn.name).finish()
    }
}

type Emulator = Arc<FairMutex<Term<Listener>>>;

/// What the threads of a keeper share. The emulator is always locked before the room.
struct Inside {
    term: Emulator,
    room: Arc<Mutex<Room>>,
    program: Mutex<Terminal>,
    key: Key,
    note: Mutex<Note>,
}

/// Called with what a window wants noted.
pub type Note = Box<dyn FnMut(&[u8]) + Send>;

/// What a keeper is to do.
pub struct Keep {
    pub spawn: Spawn,
    pub size: (u16, u16),
    pub note: Note,
    /// Whether to end the program that has been quiet this long, with no window there. Asked
    /// now and then.
    pub enough: Box<dyn Fn(Duration) -> bool>,
}

/// Runs a program until it ends, letting windows in through a door in `folder`.
pub fn serve(folder: &Path, keep: Keep) -> Result<Option<Exit>, String> {
    let served = serve_from(folder, keep);
    if let Err(e) = &served {
        let _ = std::fs::write(folder.join(FAILED), e);
    }
    served
}

fn serve_from(folder: &Path, keep: Keep) -> Result<Option<Exit>, String> {
    let key = Key::make(folder).map_err(|e| format!("cannot keep a terminal: {e}"))?;
    let room = Arc::new(Mutex::new(Room {
        size: keep.size,
        last: Some(Instant::now()),
        ..Room::default()
    }));
    let (woke, wake) = mpsc::channel::<()>();
    let notify = Arc::new(move || {
        let _ = woke.send(());
    });
    let seen = room.clone();
    let tap = move |events: &Events, held: usize, bytes: &[u8]| {
        let mut room = hold(&seen);
        room.last = Some(Instant::now());
        room.unfinished.see(bytes, held);
        for event in std::mem::take(&mut *hold(events)) {
            match event {
                TermEvent::Title(t) => room.title = t,
                TermEvent::Bell => room.rang |= room.windows.is_empty(),
                TermEvent::Clipboard(_) => {}
            }
        }
        for w in &mut room.windows {
            if w.waiting.load(Ordering::Acquire) > MOST_BEHIND {
                w.behind = true;
            }
            if !w.behind {
                w.tell(to_window::OUTPUT, bytes);
            }
        }
    };
    let (cols, rows) = keep.size;
    let program = Terminal::spawn_with(keep.spawn, cols, rows, notify, Some(Box::new(tap)))?;
    let inside = Arc::new(Inside {
        term: program.emulator(),
        room,
        program: Mutex::new(program),
        key,
        note: Mutex::new(keep.note),
    });
    // Only now: whoever finds the door finds the program running.
    let door = Door::open(folder).map_err(|e| format!("cannot keep a terminal: {e}"))?;
    let at_door = inside.clone();
    std::thread::Builder::new()
        .name("hefest-keep-door".into())
        .spawn(move || {
            for id in 0..=u64::MAX {
                match door.accept() {
                    Ok(stream) => at_door.clone().welcome(id, stream),
                    // Such as too many open files: not again at once.
                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        })
        .map_err(|e| e.to_string())?;

    loop {
        let _ = wake.recv_timeout(Duration::from_secs(30));
        // Many calls are one.
        while wake.try_recv().is_ok() {}
        let program = hold(&inside.program);
        program.take_dirty();
        if let Some(exit) = program.exit() {
            drop(program);
            inside.farewell(exit);
            return Ok(Some(exit));
        }
        drop(program);
        let room = hold(&inside.room);
        let quiet = room.last.map_or(Duration::ZERO, |t| t.elapsed());
        let alone = room.windows.is_empty();
        drop(room);
        if alone && (keep.enough)(quiet) {
            hold(&inside.program).kill();
        }
    }
}

impl Inside {
    /// Someone is at the door: a thread for what they say, and one for what they are told.
    fn welcome(self: Arc<Self>, id: u64, stream: Stream) {
        let thread = std::thread::Builder::new().name("hefest-keep-window".into());
        let _ = thread.spawn(move || {
            let _ = self.talk(id, stream);
            hold(&self.room).windows.retain(|w| w.id != id);
        });
    }

    fn talk(self: &Arc<Self>, id: u64, mut stream: Stream) -> io::Result<()> {
        stream.set_read_timeout(Some(PATIENCE))?;
        let (kind, hello) = read_frame(&mut stream, 256)?;
        let (version, key) = hello.split_first().unwrap_or((&0, &[]));
        let key = std::str::from_utf8(key).unwrap_or_default();
        if kind != to_keeper::HELLO || !local::same(key, &self.key.visitor) {
            return Err(io::Error::other("a stranger"));
        }
        let answer = [&[VERSION], self.key.host.as_bytes()].concat();
        stream.write_all(&frame(to_window::WELCOME, &answer))?;
        if *version != VERSION {
            return Ok(());
        }
        stream.set_read_timeout(None)?;

        let (send, told) = mpsc::channel::<Vec<u8>>();
        let waiting = Arc::new(AtomicUsize::new(0));
        self.enter(Window {
            id,
            send,
            waiting: waiting.clone(),
            behind: false,
        });
        let (mut out, inside) = (stream.try_clone()?, self.clone());
        std::thread::Builder::new()
            .name("hefest-keep-tell".into())
            .spawn(move || {
                for bytes in told {
                    if out.write_all(&bytes).is_err() {
                        break;
                    }
                    let left = waiting.fetch_sub(bytes.len(), Ordering::AcqRel) - bytes.len();
                    if left == 0 {
                        inside.catch_up(id);
                    }
                }
                // Whoever listens to it stops too.
                let _ = out.shutdown(std::net::Shutdown::Both);
            })?;

        loop {
            let (kind, body) = read_frame(&mut stream, LARGEST)?;
            hold(&self.room).last = Some(Instant::now());
            match kind {
                to_keeper::TYPED => {
                    hold(&self.room).rang = false;
                    hold(&self.program).write(&body);
                }
                to_keeper::SIZE => {
                    if let Some(size) = size_of(&body) {
                        self.resize(size);
                    }
                }
                to_keeper::NOTE => (hold(&self.note))(&body),
                to_keeper::FORGET => self.term.lock().grid_mut().clear_history(),
                to_keeper::CLOSE => {
                    let others = hold(&self.room).windows.iter().any(|w| w.id != id);
                    if !others {
                        hold(&self.program).kill();
                    }
                    return Ok(());
                }
                to_keeper::END => hold(&self.program).kill(),
                // Something newer.
                _ => {}
            }
        }
    }

    fn enter(&self, window: Window) {
        let mut term = self.term.lock();
        let mut room = hold(&self.room);
        show(&window, &mut term, &mut room);
        room.windows.push(window);
    }

    /// The window has got everything that waited: if it missed something, it starts over.
    fn catch_up(&self, id: u64) {
        let behind = |w: &Window| w.id == id && w.behind;
        if !hold(&self.room).windows.iter().any(behind) {
            return;
        }
        let mut term = self.term.lock();
        let mut room = hold(&self.room);
        if let Some(at) = room.windows.iter().position(behind) {
            let mut window = room.windows.remove(at);
            window.behind = false;
            show(&window, &mut term, &mut room);
            room.windows.push(window);
        }
    }

    fn resize(&self, size: (u16, u16)) {
        let room = &self.room;
        hold(&self.program).resize_then(size.0, size.1, || {
            let mut room = hold(room);
            room.size = size;
            room.unfinished.region.clear();
            for w in &room.windows {
                w.tell(to_window::SIZE, &size_bytes(size));
            }
        });
    }

    /// Says that the program has ended, and gives the windows time to hear it.
    fn farewell(&self, exit: Exit) {
        let code = exit.code.map(u32::to_le_bytes);
        let left = || {
            let room = hold(&self.room);
            let all = room.windows.iter();
            all.map(|w| w.waiting.load(Ordering::Acquire))
                .sum::<usize>()
        };
        for w in &hold(&self.room).windows {
            w.tell(to_window::EXIT, code.as_ref().map_or(&[], |c| &c[..]));
        }
        let started = Instant::now();
        while left() > 0 && started.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Tells a window everything there is to see.
fn show(window: &Window, term: &mut Term<Listener>, room: &mut Room) {
    window.tell(to_window::SCREEN, &size_bytes(room.size));
    let screen = replay(term, &room.title, &room.unfinished.region);
    for part in screen.chunks(CHUNK) {
        window.tell(to_window::OUTPUT, part);
    }
    let begun = room.unfinished.bytes();
    if !begun.is_empty() {
        window.tell(to_window::OUTPUT, &begun);
    }
    if std::mem::take(&mut room.rang) {
        window.tell(to_window::RANG, &[]);
    }
}

/// A window's line to a keeper.
#[derive(Debug)]
pub(crate) struct Line {
    send: mpsc::Sender<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
    /// The size this window would like, and the one the terminal has.
    wanted: AtomicU32,
    size: Arc<AtomicU32>,
    joined: Arc<AtomicBool>,
    failed: Arc<Mutex<Option<String>>>,
}

fn pack((cols, rows): (u16, u16)) -> u32 {
    u32::from(cols) << 16 | u32::from(rows)
}

fn unpack(size: u32) -> (u16, u16) {
    ((size >> 16) as u16, size as u16)
}

impl Line {
    fn tell(&self, kind: u8, body: &[u8], most: usize) {
        let bytes = frame(kind, body);
        let len = bytes.len();
        let before = self.waiting.fetch_add(len, Ordering::AcqRel);
        if before + len > most || self.send.send(bytes).is_err() {
            self.waiting.fetch_sub(len, Ordering::AcqRel);
        }
    }

    pub fn typed(&self, bytes: &[u8]) {
        self.claim();
        for part in bytes.chunks(CHUNK) {
            self.tell(to_keeper::TYPED, part, LARGEST);
        }
    }

    pub fn size(&self) -> (u16, u16) {
        unpack(self.size.load(Ordering::Acquire))
    }

    pub fn resize(&self, size: (u16, u16)) {
        if self.wanted.swap(pack(size), Ordering::AcqRel) != pack(size) {
            self.tell(to_keeper::SIZE, &size_bytes(size), LARGEST);
        }
    }

    /// This window is the one that is used: the terminal gets its size, not another's.
    pub fn claim(&self) {
        let wanted = self.wanted.load(Ordering::Acquire);
        if wanted != self.size.load(Ordering::Acquire) {
            self.tell(to_keeper::SIZE, &size_bytes(unpack(wanted)), LARGEST);
        }
    }

    pub fn note(&self, bytes: &[u8]) {
        self.tell(to_keeper::NOTE, bytes, LARGEST);
    }

    pub fn forget(&self) {
        self.tell(to_keeper::FORGET, &[], LARGEST);
    }

    /// Ends the program, `anyway` or only if no other window shows it.
    pub fn close(&self, anyway: bool) {
        let kind = if anyway {
            to_keeper::END
        } else {
            to_keeper::CLOSE
        };
        self.tell(kind, &[], usize::MAX);
        // Hefest may end right after, and with it what still waits here.
        let started = Instant::now();
        while self.joined.load(Ordering::Acquire)
            && self.waiting.load(Ordering::Acquire) > 0
            && started.elapsed() < Duration::from_millis(300)
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn failed(&self) -> Option<String> {
        hold(&self.failed).clone()
    }
}

/// Finds the folder of a keeper, or starts one: it is given time to open its door.
pub type Open = Box<dyn FnOnce() -> Result<(PathBuf, Duration), String> + Send>;

/// What a window's emulator and its owner share.
pub(crate) struct Shown {
    pub term: Emulator,
    pub events: Events,
    pub exit: Arc<Mutex<Option<Exit>>>,
    pub dirty: Arc<AtomicBool>,
    pub notify: Arc<dyn Fn() + Send + Sync>,
}

impl Shown {
    fn changed(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            (self.notify)();
        }
    }
}

/// Connects in the background. What is typed until then is not lost.
pub(crate) fn join(open: Open, size: (u16, u16), shown: Shown) -> Result<Line, String> {
    let (send, said) = mpsc::channel::<Vec<u8>>();
    let line = Line {
        send,
        waiting: Arc::new(AtomicUsize::new(0)),
        wanted: AtomicU32::new(pack(size)),
        size: Arc::new(AtomicU32::new(pack(size))),
        joined: Arc::new(AtomicBool::new(false)),
        failed: Arc::new(Mutex::new(None)),
    };
    line.tell(to_keeper::SIZE, &size_bytes(size), LARGEST);
    let (waiting, now) = (line.waiting.clone(), line.size.clone());
    let (failed, joined) = (line.failed.clone(), line.joined.clone());
    std::thread::Builder::new()
        .name("hefest-keep-read".into())
        .spawn(move || {
            let mut exit = Exit { code: None };
            match open().and_then(|(folder, wait)| knock(&folder, wait)) {
                Ok(stream) => match say(&stream, said, waiting, joined.clone()) {
                    Ok(()) => match listen(stream, &now, &shown) {
                        Some(e) => exit = e,
                        None => *hold(&failed) = Some("the connection to it was lost".into()),
                    },
                    Err(e) => *hold(&failed) = Some(e.to_string()),
                },
                Err(e) => *hold(&failed) = Some(e),
            }
            joined.store(false, Ordering::Release);
            *hold(&shown.exit) = Some(exit);
            shown.dirty.store(true, Ordering::Release);
            (shown.notify)();
        })
        .map_err(|e| e.to_string())?;
    Ok(line)
}

/// Comes in, or says why not.
fn knock(folder: &Path, wait: Duration) -> Result<Stream, String> {
    let started = Instant::now();
    loop {
        match local::knock(folder).and_then(|s| Ok((s, Key::read(folder)?))) {
            Ok((stream, key)) => return greet(stream, &key),
            Err(e) => {
                if let Ok(why) = hefest_sys::files::read_text(&folder.join(FAILED), 64 * 1024) {
                    return Err(why);
                }
                if started.elapsed() > wait {
                    return Err(format!("it does not answer: {e}"));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn greet(mut stream: Stream, key: &Key) -> Result<Stream, String> {
    let mut talk = || {
        stream.set_read_timeout(Some(PATIENCE))?;
        let hello = [&[VERSION], key.visitor.as_bytes()].concat();
        stream.write_all(&frame(to_keeper::HELLO, &hello))?;
        let answer = read_frame(&mut stream, 256)?;
        stream.set_read_timeout(None)?;
        Ok::<_, io::Error>(answer)
    };
    let (kind, answer) = talk().map_err(|e| format!("it does not answer: {e}"))?;
    let (version, host) = answer.split_first().unwrap_or((&0, &[]));
    let host = std::str::from_utf8(host).unwrap_or_default();
    // Before anything is typed into it.
    if kind != to_window::WELCOME || !local::same(host, &key.host) {
        return Err("something else answers in its place".into());
    }
    if *version != VERSION {
        return Err("it was started by another version of Hefest".into());
    }
    Ok(stream)
}

/// Sends what is said until the window goes.
fn say(
    stream: &Stream,
    said: mpsc::Receiver<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
    joined: Arc<AtomicBool>,
) -> io::Result<()> {
    let mut out = stream.try_clone()?;
    joined.store(true, Ordering::Release);
    std::thread::Builder::new()
        .name("hefest-keep-write".into())
        .spawn(move || {
            for bytes in said {
                let done = out.write_all(&bytes);
                waiting.fetch_sub(bytes.len(), Ordering::AcqRel);
                if done.is_err() {
                    break;
                }
            }
            let _ = out.shutdown(std::net::Shutdown::Both);
        })
        .map(drop)
}

/// Shows what the keeper tells. None: it is gone, and nobody knows what became of the program.
fn listen(stream: Stream, size: &AtomicU32, shown: &Shown) -> Option<Exit> {
    let mut stream = io::BufReader::with_capacity(CHUNK, stream);
    let mut parser: Processor = Processor::new();
    loop {
        let (kind, body) = read_frame(&mut stream, LARGEST).ok()?;
        match kind {
            to_window::OUTPUT => parser.advance(&mut *shown.term.lock(), &body),
            to_window::SCREEN => {
                let now = size_of(&body)?;
                parser = Processor::new();
                *shown.term.lock() = emulator(now, shown.events.clone(), None);
                size.store(pack(now), Ordering::Release);
            }
            to_window::SIZE => {
                let now = size_of(&body)?;
                crate::terminal::set_size(&mut shown.term.lock(), now);
                size.store(pack(now), Ordering::Release);
            }
            to_window::RANG => hold(&shown.events).push(TermEvent::Bell),
            to_window::EXIT => {
                let code = <[u8; 4]>::try_from(&body[..]).ok();
                return Some(Exit {
                    code: code.map(u32::from_le_bytes),
                });
            }
            _ => {}
        }
        shown.changed();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::terminal::{detached, feed};
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line as Row};

    fn text(term: &Term<Listener>) -> String {
        let grid = term.grid();
        let lines = -(grid.history_size() as i32)..grid.screen_lines() as i32;
        lines
            .flat_map(|n| {
                let row = (0..grid.columns()).map(move |c| grid[Row(n)][Column(c)].c);
                row.chain(['\n'])
            })
            .collect()
    }

    #[test]
    fn one_can_join_at_any_byte() {
        let stream = "plain \u{4f60}\u{1f468} e\u{301}\r\n\x1b[31mred\x1b[0m\x1b]0;a title\x07 \
             \x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\\x1b(B\x1bP1$r0m\x1b\\x\
             \x1b[?2026h\x1b[2;1Hheld \u{4f60} back\x1b[?2026l\x1b[1;2r\x1b[2;1Ha\r\nb\r\nc\
             \x1b[r\x1b[4;1Hlast\x1b[?2026h more \x1b[?2026hand\x1b[?2026l done\x1b[?1049hfull"
            .as_bytes();
        let (mut whole, _) = detached(14, 5);
        feed(&mut whole, &mut Processor::new(), stream);
        for at in 0..=stream.len() {
            let (mut kept, events) = detached(14, 5);
            let (mut parser, mut unfinished) = (Processor::new(), Unfinished::default());
            // In parts, as they come.
            for part in stream[..at].chunks(3) {
                feed(&mut kept, &mut parser, part);
                unfinished.see(part, parser.sync_bytes_count());
            }
            let title = |e: &TermEvent| matches!(e, TermEvent::Title(t) if t == "a title");
            let title = events.lock().unwrap().iter().any(title);
            let title = if title { "a title" } else { "" };
            let mut told = replay(&mut kept, title, &unfinished.region);
            told.extend(unfinished.bytes());
            let (mut joined, _) = detached(14, 5);
            let mut parser = Processor::new();
            feed(&mut joined, &mut parser, &told);
            feed(&mut joined, &mut parser, &stream[at..]);
            assert_eq!(text(&joined), text(&whole), "joined at {at}");
        }
    }

    #[cfg(unix)]
    mod programs {
        use super::*;

        fn sh(script: &str) -> Spawn {
            Spawn {
                name: "sh".into(),
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                cwd: std::env::temp_dir(),
                env: vec![],
            }
        }

        type Kept = std::thread::JoinHandle<Result<Option<Exit>, String>>;

        fn keeper(folder: &Path, spawn: Spawn, note: Note) -> Kept {
            let folder = folder.to_path_buf();
            std::thread::spawn(move || {
                let keep = Keep {
                    spawn,
                    size: (40, 6),
                    note,
                    enough: Box::new(|_| false),
                };
                serve(&folder, keep)
            })
        }

        fn window(folder: &Path, cols: u16, rows: u16) -> Terminal {
            let folder = folder.to_path_buf();
            let open = Box::new(move || Ok((folder, Duration::from_secs(10))));
            Terminal::join(sh(""), cols, rows, Arc::new(|| {}), open).unwrap()
        }

        fn wait(what: &str, t: &Terminal, done: impl Fn(&Terminal) -> bool) {
            let started = Instant::now();
            while !done(t) {
                let late = started.elapsed() > Duration::from_secs(20);
                assert!(!late, "{what}: {:?}\n{}", t.failed(), t.screen_text());
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn shows(t: &Terminal, what: &str) {
            wait(what, t, |t| t.screen_text().contains(what));
        }

        const ECHO: &str = "echo ready; while read l; do echo \"got $l\"; stty size; done";

        #[test]
        fn a_program_goes_on_while_windows_come_and_go() {
            let dir = tempfile::tempdir().unwrap();
            let (send, noted) = mpsc::channel();
            let note = Box::new(move |b: &[u8]| send.send(b.to_vec()).unwrap());
            let kept = keeper(dir.path(), sh(ECHO), note);
            let one = window(dir.path(), 50, 8);
            // Typed before it is connected.
            one.write(b"first\r");
            shows(&one, "got first");
            shows(&one, "8 50");
            one.note(b"a name");
            let long = Duration::from_secs(10);
            assert_eq!(noted.recv_timeout(long).unwrap(), b"a name");
            // Another, smaller: it is told all, and as the latest to come sets the size.
            let two = window(dir.path(), 30, 7);
            shows(&two, "got first");
            wait("the size of the second", &one, |t| t.size() == (30, 7));
            two.write(b"second\r");
            shows(&one, "got second");
            shows(&one, "7 30");
            // The one that is used sets it again.
            one.write(b"third\r");
            wait("the size of the first", &two, |t| t.size() == (50, 8));
            shows(&two, "got third");
            // Closing one of two is not the end; nor is leaving.
            let mut one = one;
            one.close();
            drop(one);
            two.write(b"fourth\r");
            shows(&two, "got fourth");
            drop(two);
            std::thread::sleep(Duration::from_millis(50));
            assert!(!kept.is_finished());
            let mut three = window(dir.path(), 50, 12);
            shows(&three, "got fourth");
            three.close();
            assert!(kept.join().unwrap().unwrap().is_some());
        }

        #[test]
        fn its_end_and_a_failed_start_are_told() {
            let dir = tempfile::tempdir().unwrap();
            let kept = keeper(dir.path(), sh("read l; exit 7"), Box::new(|_| {}));
            let t = window(dir.path(), 40, 6);
            t.write(b"\r");
            wait("the end", &t, |t| t.exit().is_some());
            assert_eq!(t.exit().unwrap().code, Some(7));
            assert_eq!(t.failed(), None);
            assert_eq!(kept.join().unwrap().unwrap().unwrap().code, Some(7));

            let dir = tempfile::tempdir().unwrap();
            let mut none = sh("");
            none.program = "/no/such/program".into();
            let kept = keeper(dir.path(), none, Box::new(|_| {}));
            let t = window(dir.path(), 40, 6);
            wait("the failure", &t, |t| t.exit().is_some());
            let why = t.failed().unwrap();
            assert!(why.contains("/no/such/program"), "{why}");
            assert!(kept.join().unwrap().is_err());
        }

        #[test]
        fn a_stranger_gets_nothing_and_types_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let kept = keeper(dir.path(), sh(ECHO), Box::new(|_| {}));
            let mut t = window(dir.path(), 40, 6);
            shows(&t, "ready");
            let mut stream = local::knock(dir.path()).unwrap();
            let hello = [&[VERSION][..], "0".repeat(64).as_bytes()].concat();
            stream
                .write_all(&frame(to_keeper::HELLO, &hello))
                .and_then(|()| stream.write_all(&frame(to_keeper::TYPED, b"bad\r")))
                .unwrap_or_default();
            let mut told = Vec::new();
            let _ = stream.read_to_end(&mut told);
            assert!(told.is_empty(), "{told:?}");
            t.write(b"good\r");
            shows(&t, "got good");
            assert!(!t.screen_text().contains("bad"));
            // Whoever answers without the key is not typed to.
            let fake = tempfile::tempdir().unwrap();
            Key::make(fake.path()).unwrap();
            let door = Door::open(fake.path()).unwrap();
            let heard = std::thread::spawn(move || {
                let mut s = door.accept().unwrap();
                read_frame(&mut s, 256).unwrap();
                let answer = [&[VERSION][..], "0".repeat(64).as_bytes()].concat();
                s.write_all(&frame(to_window::WELCOME, &answer)).unwrap();
                let mut heard = Vec::new();
                let _ = s.read_to_end(&mut heard);
                heard
            });
            let secret = window(fake.path(), 40, 6);
            secret.write(b"secret");
            assert!(heard.join().unwrap().is_empty());
            wait("the refusal", &secret, |t| t.failed().is_some());
            t.kill();
            kept.join().unwrap().unwrap();
        }

        #[test]
        fn a_window_that_falls_behind_gets_the_latest_screen() {
            let dir = tempfile::tempdir().unwrap();
            let flood = "echo ready; read l; yes 0123456789012345678901234567 | head -n 600000; echo the end; read l";
            let kept = keeper(dir.path(), sh(flood), Box::new(|_| {}));
            let mut t = window(dir.path(), 40, 6);
            let slow = window(dir.path(), 40, 6);
            shows(&slow, "ready");
            shows(&t, "ready");
            t.write(b"\r");
            // One does not look for a while: its emulator is taken.
            let taken = slow.lock();
            shows(&t, "the end");
            drop(taken);
            shows(&slow, "the end");
            assert_eq!(text(&slow.lock()), text(&t.lock()));
            t.kill();
            kept.join().unwrap().unwrap();
        }

        #[test]
        fn one_nobody_wants_any_more_is_ended() {
            let dir = tempfile::tempdir().unwrap();
            let (folder, started) = (dir.path().to_path_buf(), Instant::now());
            let keep = Keep {
                // It wakes its keeper, which then asks.
                spawn: sh("while sleep 0.05; do printf x; done"),
                size: (40, 6),
                note: Box::new(|_| {}),
                enough: Box::new(move |_| started.elapsed() > Duration::from_millis(300)),
            };
            assert!(serve(&folder, keep).unwrap().is_some());
            assert!(started.elapsed() >= Duration::from_millis(300));
        }
    }
}
