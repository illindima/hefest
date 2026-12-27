//! Apps started from Finder or the Dock get a bare `PATH`, without Homebrew, npm or
//! `~/.local/bin`, so `claude` and language servers would not be found. The login shell
//! knows the real one. Asking it can take a second, so the answer is kept for next time.

use std::ffi::OsString;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use hefest_sys::Paths;

const DONE: &str = "HEFEST_MAC_PATH";
const MARK: &str = "__hefest_path__";
const PATIENCE: Duration = Duration::from_secs(3);

/// Starts this program again with the real `PATH`, unless it has it. Runs before the app
/// exists: a process that is already an app cannot be replaced.
pub fn fix(paths: Option<&Paths>) {
    if std::env::var_os("TERM").is_some() {
        return; // Started from a terminal.
    }
    let file = paths.map(|p| p.state_dir.join("mac-path"));
    if std::env::var_os(DONE).is_some() {
        // Fixed. Look again for the next start: it may have changed since it was kept.
        if let Some(file) = file {
            std::thread::spawn(move || ask().map(|p| keep(&file, &p)));
        }
        return;
    }
    let kept = file.as_ref().and_then(|f| std::fs::read(f).ok());
    let known = match kept.filter(|k| !k.is_empty()) {
        Some(path) => Some(path),
        None => ask().inspect(|p| {
            if let Some(file) = &file {
                keep(file, p);
            }
        }),
    };
    let (Some(path), Ok(me)) = (known, std::env::current_exe()) else {
        return;
    };
    // Returns only if it fails, and then the bare PATH has to do.
    let _ = Command::new(me)
        .args(std::env::args_os().skip(1))
        .env("PATH", OsString::from_vec(path))
        .env(DONE, "1")
        .exec();
}

fn keep(file: &Path, path: &[u8]) {
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let _ = crate::base::files::write(file, path);
}

/// The login shell's `PATH`.
pub fn ask() -> Option<Vec<u8>> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    let script = format!("printf '{MARK}%s{MARK}' \"$PATH\"");
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c", &script])
        // What macOS gives an app: startup files add to it, and would add twice.
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let read = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = out.read_to_end(&mut bytes);
        bytes
    });
    let start = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if start.elapsed() > PATIENCE {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    between_marks(&read.join().ok()?)
}

/// Shell startup files may print things of their own around it.
fn between_marks(out: &[u8]) -> Option<Vec<u8>> {
    let find = |from: usize| {
        let mut windows = out[from..].windows(MARK.len());
        windows.position(|w| w == MARK.as_bytes()).map(|i| from + i)
    };
    let start = find(0)? + MARK.len();
    let path = &out[start..find(start)?];
    (!path.is_empty()).then(|| path.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_is_found_among_other_output() {
        let out = format!("Welcome!\n{MARK}/opt/bin:/bin{MARK}\nbye");
        assert_eq!(
            between_marks(out.as_bytes()),
            Some(b"/opt/bin:/bin".to_vec())
        );
        assert_eq!(between_marks(b"nothing"), None);
    }
}
