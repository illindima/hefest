//! Child processes and file modes, the OS-specific parts feature crates need.

use std::path::Path;
use std::process::{Command, Stdio};

/// A command for background work: no console window on Windows (a GUI-less child would
/// otherwise flash one), stdin closed so nothing can wait for keyboard input that the
/// terminal UI owns.
pub fn background_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.envs(NOT_FROM_HERE.iter().copied());
    cmd
}

/// Starts a program that goes on when Hefest ends, or the terminal Hefest is in. It should call
/// [`stand_alone`] first thing.
pub fn start_apart(cmd: &mut Command) -> std::io::Result<()> {
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = cmd.spawn()?;
    // Somebody has to take note of its end while Hefest is there.
    std::thread::Builder::new()
        .name("hefest-apart".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(())
}

/// Leaves the terminal this program was started from, which would take it along when it closes.
/// On Windows it has none (see [`background_command`]).
pub fn stand_alone() {
    #[cfg(unix)]
    let _ = nix::unistd::setsid();
}

/// Windows' own shell looks for programs in the working folder before `PATH`, and what npm
/// installs starts `node` through it: in a cloned project that may be anyone's `node.exe`.
/// This turns that off.
pub const NOT_FROM_HERE: &[(&str, &str)] = if cfg!(windows) {
    &[("NoDefaultCurrentDirectoryInExePath", "1")]
} else {
    &[]
};

/// Leaves the folder Hefest was started in, on Windows: libraries are looked for in the working
/// folder too, and a cloned project may bring its own `conpty.dll`. Relative paths have to be
/// made whole before.
pub fn leave_folder() {
    if !cfg!(windows) {
        return;
    }
    let own = std::env::current_exe().ok();
    let own = own.and_then(|e| e.parent().map(Path::to_path_buf));
    let system = std::env::var_os("SystemRoot").map(std::path::PathBuf::from);
    let mut places = [system, own].into_iter().flatten();
    if !places.any(|p| p.is_absolute() && std::env::set_current_dir(p).is_ok()) {
        tracing::warn!("the working folder stays the one Hefest was started in");
    }
}

/// A command that runs `script` with the system shell: `sh -c` on Unix, `cmd /C` on
/// Windows (the script is passed to cmd as written, since cmd does its own parsing).
pub fn shell_command(script: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new("cmd");
        cmd.arg("/D")
            .arg("/S")
            .arg("/C")
            .raw_arg(format!("\"{script}\""));
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script);
        cmd
    }
}

/// Owns a child process and whatever it starts, so closing a terminal or agent pane (or
/// Hefest itself) cannot leave orphans. Unix: the child leads its own process group (PTY
/// children start a new session) and the group gets `SIGHUP`, as when a terminal window
/// closes. Windows: a Job Object with kill-on-close.
#[derive(Debug)]
pub struct ProcessTree {
    pid: Option<u32>,
    #[cfg(windows)]
    job: Option<win32job::Job>,
}

impl ProcessTree {
    pub fn adopt(child: &dyn portable_pty::Child) -> Self {
        #[cfg(windows)]
        {
            let job = child.as_raw_handle().and_then(|handle| {
                let mut info = win32job::ExtendedLimitInfo::new();
                info.limit_kill_on_job_close();
                let job = win32job::Job::create_with_limit_info(&info).ok()?;
                job.assign_process(handle as isize).ok()?;
                Some(job)
            });
            ProcessTree {
                pid: child.process_id(),
                job,
            }
        }
        #[cfg(not(windows))]
        {
            ProcessTree {
                pid: child.process_id(),
            }
        }
    }

    /// Starts `cmd` (pipes, no terminal) owned by a new process tree: its own process group
    /// on Unix, a kill-on-close Job Object on Windows (and no console window).
    pub fn spawn(cmd: &mut Command) -> std::io::Result<(std::process::Child, ProcessTree)> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
            let child = cmd.spawn()?;
            let tree = ProcessTree {
                pid: Some(child.id()),
            };
            Ok((child, tree))
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
            let child = cmd.spawn()?;
            let job = {
                let mut info = win32job::ExtendedLimitInfo::new();
                info.limit_kill_on_job_close();
                win32job::Job::create_with_limit_info(&info)
                    .ok()
                    .filter(|job| job.assign_process(child.as_raw_handle() as isize).is_ok())
            };
            let tree = ProcessTree {
                pid: Some(child.id()),
                job,
            };
            Ok((child, tree))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let child = cmd.spawn()?;
            let tree = ProcessTree {
                pid: Some(child.id()),
            };
            Ok((child, tree))
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Ends the process and its descendants. Safe to call more than once.
    pub fn kill(&mut self) {
        let Some(pid) = self.pid.take() else { return };
        #[cfg(unix)]
        {
            use nix::sys::signal::{Signal, killpg};
            use nix::unistd::Pid;
            let group = Pid::from_raw(pid as i32);
            let _ = killpg(group, Signal::SIGHUP);
            let _ = killpg(group, Signal::SIGCONT);
        }
        #[cfg(windows)]
        {
            let _ = pid;
            // Closing the job kills every process in it.
            self.job = None;
        }
        #[cfg(not(any(unix, windows)))]
        let _ = pid;
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Whether a file has an executable bit (git's `100755`). Always false on Windows, where
/// git relies on the index mode instead.
pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Replaces the program file `exe` (possibly running) with `new`, keeping it executable.
/// Unix: `new` is copied beside `exe` and renamed over it, so a running copy keeps working.
/// Windows, where a running program cannot be overwritten: `exe` is renamed to
/// `<exe>.old` first (deleted on the next update).
pub fn replace_exe(new: &Path, exe: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        // One that still runs, such as the keeper of an agent, cannot be deleted.
        let old = |n: u32| match n {
            0 => exe.with_extension("exe.old"),
            n => exe.with_extension(format!("exe.old{n}")),
        };
        for n in 0..10 {
            let _ = std::fs::remove_file(old(n));
        }
        let old = (0..10).map(old).find(|p| !p.exists());
        let old = old.unwrap_or_else(|| exe.with_extension("exe.old"));
        if exe.exists() {
            std::fs::rename(exe, &old)?;
        }
        if let Err(e) = std::fs::copy(new, exe) {
            // Put the old program back rather than leave none.
            let _ = std::fs::rename(&old, exe);
            return Err(e);
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let staged = exe.with_file_name(".hefest.new");
        std::fs::copy(new, &staged)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&staged, exe).inspect_err(|_| {
            let _ = std::fs::remove_file(&staged);
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn replace_exe_swaps_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(if cfg!(windows) {
            "hefest.exe"
        } else {
            "hefest"
        });
        let new = dir.path().join("new");
        std::fs::write(&exe, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        replace_exe(&new, &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert!(is_executable(&exe) || cfg!(not(unix)));
    }

    #[test]
    fn runs_a_command_with_closed_stdin() {
        let out = background_command("git").arg("--version").output();
        // git is required for M2 tests; tolerate its absence here.
        if let Ok(out) = out {
            assert!(String::from_utf8_lossy(&out.stdout).starts_with("git version"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn executable_bit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hefest-exec-{}", std::process::id()));
        std::fs::write(&dir, "x").unwrap();
        assert!(!is_executable(&dir));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(is_executable(&dir));
        std::fs::remove_file(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn spawned_trees_end_with_their_children() {
        #![allow(clippy::unwrap_used)]
        let mut cmd = Command::new("/bin/sh");
        // The grandchild prints its pid, then both wait.
        cmd.args(["-c", "sleep 30 & echo $!; wait"])
            .stdout(Stdio::piped());
        let (mut child, mut tree) = ProcessTree::spawn(&mut cmd).unwrap();
        let mut line = String::new();
        let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
        std::io::BufRead::read_line(&mut out, &mut line).unwrap();
        let grandchild: i32 = line.trim().parse().unwrap();
        tree.kill();
        let _ = child.wait();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let alive = nix::sys::signal::kill(nix::unistd::Pid::from_raw(grandchild), None).is_ok();
        assert!(!alive, "grandchild {grandchild} survived");
    }
}
