//! Keeps the computer from going to sleep by itself, and its screen on if that is wanted (one
//! whose screen is on does not lock itself). Each system has its own way:
//!
//! - macOS: `caffeinate`, told to end when this program does;
//! - Linux: `gnome-session-inhibit` in GNOME, which does not listen to the other one, else
//!   `systemd-inhibit`. They hold while a program runs, here one that ends with this one;
//! - Windows: a thread that says so to the system. It counts until that thread ends.
//!
//! Closing the lid, or choosing sleep from a menu, still puts the computer to sleep.

use std::io;
use std::path::Path;

use hefest_core::config::{AwakeConfig, Config};

/// The computer stays awake until this is dropped, or this program ends, however it does.
#[derive(Debug)]
pub struct Awake(Option<os::Hold>);

impl Awake {
    pub fn start(screen: bool) -> io::Result<Self> {
        os::Hold::start(screen).map(|h| Self(Some(h)))
    }

    /// Does nothing: for tests.
    pub fn pretend(_: bool) -> io::Result<Self> {
        Ok(Self(None))
    }

    /// Whether it still holds: somebody may have ended the program that does it.
    pub fn holds(&mut self) -> bool {
        self.0.as_mut().is_none_or(os::Hold::holds)
    }
}

/// Holds and lets go as what is wanted changes.
#[derive(Debug)]
pub struct Keeper {
    start: fn(bool) -> io::Result<Awake>,
    now: Option<(bool, Awake)>,
    /// What did not work is not tried again and again.
    failed: Option<bool>,
}

impl Default for Keeper {
    fn default() -> Self {
        Self::new(Awake::start)
    }
}

impl Keeper {
    pub fn new(start: fn(bool) -> io::Result<Awake>) -> Self {
        Self {
            start,
            now: None,
            failed: None,
        }
    }

    pub fn holds(&self) -> bool {
        self.now.is_some()
    }

    /// `want`: whether to stay awake, and then whether the screen should, too. An error is
    /// said once.
    pub fn keep(&mut self, want: Option<bool>) -> Result<(), String> {
        let broken = |e: &dyn std::fmt::Display| format!("Cannot keep the computer awake: {e}");
        if let Some((screen, awake)) = &mut self.now
            && !awake.holds()
        {
            self.failed = Some(*screen);
            self.now = None;
            return Err(broken(&"the system let go of it"));
        }
        if want.is_none() {
            self.failed = None;
        }
        if want == self.now.as_ref().map(|n| n.0) || want.is_some() && want == self.failed {
            return Ok(());
        }
        self.now = None;
        if let Some(screen) = want {
            match (self.start)(screen) {
                Ok(awake) => self.now = Some((screen, awake)),
                Err(e) => {
                    self.failed = want;
                    return Err(broken(&e));
                }
            }
        }
        Ok(())
    }
}

/// Writes it into `config.yaml`, where all else stays as it is.
pub fn keep_setting(file: &Path, awake: AwakeConfig) -> io::Result<()> {
    let text = match std::fs::read_to_string(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Config::template().into(),
        read => read?,
    };
    let by_hand = || io::Error::other("set awake.when and awake.screen in config.yaml by hand");
    let new = awake.written(&text).ok_or_else(by_hand)?;
    if new == text {
        return Ok(());
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    crate::files::write_whole(file, new.as_bytes())
}

#[cfg(unix)]
mod os {
    use std::io;
    use std::process::{Child, Command, Stdio};

    use crate::process::background_command;
    use crate::shells::which;

    #[derive(Debug)]
    pub struct Hold(Child);

    impl Hold {
        pub fn start(screen: bool) -> io::Result<Self> {
            let mut command = command(screen)?;
            // Nothing is ever written there. It closes when this program ends.
            command.stdin(Stdio::piped());
            command.stdout(Stdio::null()).stderr(Stdio::null());
            command.spawn().map(Self)
        }

        pub fn holds(&mut self) -> bool {
            matches!(self.0.try_wait(), Ok(None))
        }
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn command(screen: bool) -> io::Result<Command> {
        if cfg!(target_os = "macos") {
            let mut c = background_command("/usr/bin/caffeinate");
            c.arg(if screen { "-di" } else { "-i" });
            c.arg("-w").arg(std::process::id().to_string());
            return Ok(c);
        }
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let gnome = desktop.split(':').any(|d| d.eq_ignore_ascii_case("gnome"));
        let why = "Agents are at work";
        if let Some(program) = which("gnome-session-inhibit").filter(|_| gnome) {
            let mut c = background_command(program);
            c.args(["--app-id", "hefest", "--reason", why, "--inhibit"]);
            // `idle` is for all that happens when nobody is there: a dark screen, the lock, sleep.
            c.arg(if screen { "idle" } else { "suspend" }).arg("cat");
            return Ok(c);
        }
        let none = || io::Error::new(io::ErrorKind::NotFound, "there is no systemd-inhibit");
        let mut c = background_command(which("systemd-inhibit").ok_or_else(none)?);
        c.args(["--what=idle", "--who=Hefest", "--mode=block"]);
        c.arg(format!("--why={why}")).arg("cat");
        Ok(c)
    }
}

#[cfg(windows)]
mod os {
    use std::io;
    use std::sync::mpsc::{Sender, channel};
    use std::thread::JoinHandle;

    #[derive(Debug)]
    pub struct Hold {
        /// Dropped to end the thread.
        until: Option<Sender<()>>,
        thread: Option<JoinHandle<()>>,
    }

    impl Hold {
        pub fn start(screen: bool) -> io::Result<Self> {
            let (until, end) = channel::<()>();
            let (tell, told) = channel();
            let thread = std::thread::Builder::new()
                .name("hefest-awake".into())
                .spawn(move || {
                    let mut awake = keepawake::Builder::default();
                    let awake = awake.idle(true).display(screen).create();
                    let _ = tell.send(awake.as_ref().map(|_| ()).map_err(ToString::to_string));
                    if awake.is_ok() {
                        // Until the other end is gone.
                        let _ = end.recv();
                    }
                })?;
            let lost = || io::Error::other("the thread for it ended");
            told.recv().map_err(|_| lost())?.map_err(io::Error::other)?;
            Ok(Self {
                until: Some(until),
                thread: Some(thread),
            })
        }

        pub fn holds(&mut self) -> bool {
            self.thread.as_ref().is_some_and(|t| !t.is_finished())
        }
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            drop(self.until.take());
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn it_follows_what_is_wanted() {
        let mut k = Keeper::new(Awake::pretend);
        k.keep(None).unwrap();
        assert!(!k.holds());
        k.keep(Some(true)).unwrap();
        assert!(k.holds());
        k.keep(Some(false)).unwrap();
        assert!(k.holds());
        k.keep(None).unwrap();
        assert!(!k.holds());
    }

    #[test]
    fn what_fails_is_said_once() {
        let mut k = Keeper::new(|_| Err(io::Error::other("no")));
        assert!(k.keep(Some(true)).unwrap_err().ends_with("awake: no"));
        k.keep(Some(true)).unwrap();
        assert!(!k.holds());
        // Another wish is another try.
        k.keep(Some(false)).unwrap_err();
        k.keep(None).unwrap();
        k.keep(Some(false)).unwrap_err();
    }

    /// The real thing, where there always is one.
    #[test]
    fn the_system_is_asked() {
        if !cfg!(any(windows, target_os = "macos")) {
            return;
        }
        for screen in [false, true] {
            let mut awake = Awake::start(screen).unwrap();
            assert!(awake.holds());
        }
    }
}
