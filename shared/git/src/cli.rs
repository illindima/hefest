//! Running the `git` executable: plain commands, commands with stdin, and long-running
//! network commands whose progress lines are streamed.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::GitError;

#[derive(Debug, Clone)]
pub struct Cli {
    workdir: PathBuf,
    trusted: bool,
    refused: Arc<AtomicBool>,
}

/// Who wrote the lines of a committed file, whose path comes last. Without `HEAD` it would be
/// about the file in the folder, which goes through the filters the repository names.
pub(crate) const BLAME: &[&str] = &["blame", "--no-textconv", "--porcelain", "HEAD", "--"];

/// What git may do in a repository the user has not trusted: only look, and only where
/// [`Cli::command`] can keep it from running what the repository's own settings name.
const READS: &[&[&str]] = &[
    BLAME,
    &["log"],
    &["show"],
    &["for-each-ref"],
    &["rev-parse"],
    &["rev-list"],
    &["merge-base"],
    // Two trees, never the folder: nothing the repository names is run.
    &["diff-tree"],
    &["remote"],
    &["stash", "list"],
    &["worktree", "list"],
    // From the index alone.
    &["ls-files", "--resolve-undo"],
];

/// Settings that would have a look at the repository run a program.
const QUIET: &[&str] = &[
    "core.fsmonitor=false",
    "log.showSignature=false",
    "safe.bareRepository=explicit",
    "diff.submodule=short",
];

impl Cli {
    pub fn new(workdir: impl Into<PathBuf>) -> Self {
        Self {
            workdir: workdir.into(),
            trusted: true,
            refused: Arc::default(),
        }
    }

    /// Runs nothing that the repository's own settings name: what would is refused.
    pub fn untrusted(mut self) -> Self {
        self.trusted = false;
        self
    }

    pub fn trusted(&self) -> bool {
        self.trusted
    }

    /// Whether something was refused since this was last asked.
    pub fn refused(&self) -> bool {
        self.refused.swap(false, Ordering::Relaxed)
    }

    pub(crate) fn allowed(&self, args: &[OsString]) -> Result<(), GitError> {
        let reads = |r: &&[&str]| args.len() >= r.len() && r.iter().zip(args).all(|(r, a)| a == r);
        if self.trusted || READS.iter().any(reads) {
            return Ok(());
        }
        self.refused.store(true, Ordering::Relaxed);
        Err(GitError::Untrusted)
    }

    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    /// A `git` command in the work tree. Never prompts (the terminal belongs to the UI),
    /// English output for parsing, and reads don't take optional locks (so a refresh never
    /// blocks the user's own `git` in a shell).
    pub fn command<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let mut cmd = hefest_sys::process::background_command("git");
        cmd.arg("-C").arg(&self.workdir);
        if !self.trusted {
            cmd.args(QUIET.iter().flat_map(|q| ["-c", q]))
                // A missing object would be fetched the way the repository says.
                .env("GIT_NO_LAZY_FETCH", "1")
                .env("GIT_ALLOW_PROTOCOL", "none");
        }
        cmd.args(["-c", "color.ui=false", "-c", "core.quotepath=false"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("LC_ALL", "C")
            .env("LANGUAGE", "C")
            // Editors and pagers would wait for a terminal that is not there.
            .env("GIT_EDITOR", "true")
            .env("GIT_SEQUENCE_EDITOR", "true")
            .env("GIT_PAGER", "cat");
        cmd
    }

    /// Runs and returns stdout; a non-zero exit becomes an error with git's message.
    pub fn run<I, S>(&self, args: I) -> Result<String, GitError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let bytes = self.run_bytes(args, None)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Runs with `input` on stdin; returns stdout bytes.
    pub fn run_bytes<I, S>(&self, args: I, input: Option<&[u8]>) -> Result<Vec<u8>, GitError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let args = strings(args);
        self.allowed(&args)?;
        let mut cmd = self.command(args);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if input.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().map_err(spawn_error)?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            // Write on another thread: a large input could fill the pipe while git is
            // blocked writing its own output.
            let input = input.to_vec();
            std::thread::spawn(move || {
                let _ = stdin.write_all(&input);
            });
        }
        let out = child.wait_with_output().map_err(spawn_error)?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(GitError::Failed(message(&out.stderr, &out.stdout)))
        }
    }

    /// Runs a long command (fetch, pull, push, clone), calling `progress` with each line git
    /// prints on stderr (`\r`-updated lines included). Stops the process when `cancel` is
    /// set. Returns the combined output for the final message.
    pub fn run_progress<I, S>(
        &self,
        args: I,
        cancel: &AtomicBool,
        mut progress: impl FnMut(&str),
    ) -> Result<String, GitError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let args = strings(args);
        self.allowed(&args)?;
        let mut cmd = self.command(args);
        if std::env::var_os("GIT_SSH_COMMAND").is_none() && !self.has_ssh_command() {
            // ssh would otherwise ask for a password or host confirmation on the terminal.
            cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(spawn_error)?;
        let stdout = child.stdout.take();
        let out_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut s) = stdout {
                let _ = s.read_to_end(&mut buf);
            }
            buf
        });
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let stderr = child.stderr.take();
        let err_thread = std::thread::spawn(move || {
            let Some(mut s) = stderr else { return };
            let mut line = Vec::new();
            let mut chunk = [0u8; 4096];
            while let Ok(n) = s.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                for &b in &chunk[..n] {
                    if b == b'\n' || b == b'\r' {
                        if !line.is_empty() {
                            let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
                            line.clear();
                        }
                    } else {
                        line.push(b);
                    }
                }
            }
            if !line.is_empty() {
                let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
            }
        });
        let mut log = Vec::new();
        let status = loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => {
                    progress(&line);
                    log.push(line);
                }
                // stderr closed: wait for the exit without spinning.
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(GitError::Cancelled);
            }
            if let Some(status) = child.try_wait().map_err(spawn_error)? {
                break status;
            }
        };
        let _ = err_thread.join();
        for line in rx.try_iter() {
            progress(&line);
            log.push(line);
        }
        let stdout = out_thread.join().unwrap_or_default();
        // Keep the meaningful lines (not the percentage updates) for the final message.
        let summary: Vec<&str> = log
            .iter()
            .map(String::as_str)
            .filter(|l| !l.contains('%'))
            .collect();
        let mut text = String::from_utf8_lossy(&stdout).trim().to_string();
        if !summary.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&summary.join("\n"));
        }
        if status.success() {
            Ok(text)
        } else {
            Err(GitError::Failed(message(text.as_bytes(), b"")))
        }
    }

    fn has_ssh_command(&self) -> bool {
        self.run(["config", "--get", "core.sshCommand"])
            .is_ok_and(|s| !s.trim().is_empty())
    }
}

fn strings<S: AsRef<std::ffi::OsStr>>(args: impl IntoIterator<Item = S>) -> Vec<OsString> {
    args.into_iter().map(|a| a.as_ref().into()).collect()
}

fn spawn_error(e: std::io::Error) -> GitError {
    if e.kind() == std::io::ErrorKind::NotFound {
        GitError::NotInstalled
    } else {
        GitError::Io(e.to_string())
    }
}

/// git's error output without the noise: "error:"/"fatal:" prefixes and hint lines go.
fn message(stderr: &[u8], stdout: &[u8]) -> String {
    let text = String::from_utf8_lossy(if stderr.iter().all(u8::is_ascii_whitespace) {
        stdout
    } else {
        stderr
    })
    .into_owned();
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("hint:"))
        .map(|l| {
            l.strip_prefix("fatal: ")
                .or_else(|| l.strip_prefix("error: "))
                .unwrap_or(l)
        })
        .collect();
    if lines.is_empty() {
        "git failed".to_string()
    } else {
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_messages() {
        let m = message(b"hint: try this\nfatal: not a git repository\n", b"");
        assert_eq!(m, "not a git repository");
        assert_eq!(message(b"", b"nothing to commit\n"), "nothing to commit");
    }
}
