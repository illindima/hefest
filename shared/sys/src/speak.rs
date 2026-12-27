//! Reads a text aloud with the voice the user chose for the computer. Nothing leaves it.

use std::io::{self, Write};
use std::process::{Child, Command, Stdio};

use crate::process::background_command;

/// A text that is being read. Dropped, it stops.
#[derive(Debug)]
pub struct Speech(Option<Child>);

impl Speech {
    pub fn start(text: &str) -> io::Result<Self> {
        let mut child = command()?;
        child.stdin(Stdio::piped());
        child.stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = child.spawn()?;
        let to = child.stdin.take();
        let speech = Self(Some(child));
        // As input, so no text is ever taken for an option.
        if let Some(mut to) = to {
            to.write_all(text.as_bytes())?;
        }
        Ok(speech)
    }

    /// Says nothing: for tests.
    pub fn pretend(_: &str) -> io::Result<Self> {
        Ok(Self(None))
    }

    pub fn goes_on(&mut self) -> bool {
        let child = self.0.as_mut();
        child.is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
}

impl Drop for Speech {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(windows)]
fn command() -> io::Result<Command> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let shell = r"System32\WindowsPowerShell\v1.0\powershell.exe";
    let mut c = background_command(std::path::Path::new(&root).join(shell));
    c.args(["-NoProfile", "-NonInteractive", "-Command"]).arg(
        "[Console]::InputEncoding = [Text.Encoding]::UTF8; \
         Add-Type -AssemblyName System.Speech; \
         (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak([Console]::In.ReadToEnd())",
    );
    Ok(c)
}

#[cfg(unix)]
fn command() -> io::Result<Command> {
    if cfg!(target_os = "macos") {
        let mut c = background_command("/usr/bin/say");
        c.args(["-f", "-"]);
        return Ok(c);
    }
    let none = || io::Error::new(io::ErrorKind::NotFound, "there is no espeak-ng");
    let mut c = background_command(crate::shells::which("espeak-ng").ok_or_else(none)?);
    c.arg("--stdin");
    Ok(c)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// The real program, with nothing to say.
    #[test]
    fn it_ends_by_itself() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let mut s = Speech::start("").unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while s.goes_on() {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!Speech::pretend("x").unwrap().goes_on());
    }
}
