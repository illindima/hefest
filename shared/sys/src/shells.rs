//! Shells for terminal panes: the profiles available on this machine, and finding programs
//! on `PATH` (with `PATHEXT` on Windows, so `.cmd` shims resolve).

use std::path::{Path, PathBuf};

/// A shell a terminal can start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellProfile {
    /// Short name shown to the user and accepted in the config (`zsh`, `pwsh`, `WSL: Ubuntu`).
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl ShellProfile {
    fn new(name: &str, program: PathBuf, args: &[&str]) -> Self {
        Self {
            name: name.to_string(),
            program,
            args: args.iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// The full path of `program` found on `PATH`, or `program` itself if it is a path to a
/// file. On Windows the `PATHEXT` extensions are tried (`claude` finds `claude.cmd`).
pub fn which(program: &str) -> Option<PathBuf> {
    let direct = Path::new(program);
    if direct.components().count() > 1 || direct.is_absolute() {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    which_on(&path, program)
}

/// The same for a tool: also where `go install`, `dotnet tool`, `uv`, `pipx` and `cargo` put what
/// they install, which is not always on `PATH`.
pub fn which_tool(program: &str) -> Option<PathBuf> {
    which(program).or_else(|| {
        let home = crate::paths::OsDirs::detect().home?;
        let dirs = ["go/bin", ".dotnet/tools", ".local/bin", ".cargo/bin"];
        let plain = Path::new(program).components().count() == 1;
        let mut dirs = dirs.iter().map(|d| home.join(d)).filter(|_| plain);
        dirs.find_map(|d| which_in(&d, program))
    })
}

/// An entry that is empty or relative means the folder Hefest was started in, which may be
/// anyone's: such entries do not count.
fn which_on(path: &std::ffi::OsStr, program: &str) -> Option<PathBuf> {
    let mut dirs = std::env::split_paths(path).filter(|dir| dir.is_absolute());
    dirs.find_map(|dir| which_in(&dir, program))
}

/// A path as a word to type into a shell; none if its name could do something there: be typed
/// as a key, or run.
pub fn quoted(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    if !cfg!(windows) {
        return Some(format!("'{}'", text.replace('\'', r"'\''")));
    }
    // One that Windows' own shell and PowerShell both take: only these mean something in it.
    let curly = |c| ('\u{2018}'..='\u{201f}').contains(&c);
    let bad = text.chars().any(|c| curly(c) || "\"%$`!".contains(c));
    (!bad).then(|| format!("\"{text}\""))
}

/// The program of that name in `dir`, with the endings Windows knows programs by.
pub fn which_in(dir: &Path, program: &str) -> Option<PathBuf> {
    let exts: Vec<String> = if cfg!(windows) {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        endings(program, &pathext)
    } else {
        vec![String::new()]
    };
    exts.iter().find_map(|ext| {
        let candidate = dir.join(format!("{program}{ext}"));
        (candidate.is_file() && (cfg!(windows) || crate::process::is_executable(&candidate)))
            .then_some(candidate)
    })
}

/// The endings to try on Windows. npm puts a script for Unix shells, without an ending, beside
/// each `.cmd`: a bare name must never find that one.
fn endings(program: &str, pathext: &str) -> Vec<String> {
    let known = pathext.split(';').filter(|e| !e.is_empty());
    let known: Vec<String> = known.map(str::to_ascii_lowercase).collect();
    let name = program.to_ascii_lowercase();
    if known.iter().any(|e| name.ends_with(e)) {
        return vec![String::new()];
    }
    known
}

/// Shells found on this machine, the preferred one first: `$SHELL` on Unix; on Windows
/// PowerShell 7, Windows PowerShell, cmd, Git Bash and each WSL distribution.
pub fn shell_profiles() -> Vec<ShellProfile> {
    let mut out: Vec<ShellProfile> = Vec::new();
    let mut push = |p: ShellProfile| {
        let canon = |x: &Path| std::fs::canonicalize(x).unwrap_or_else(|_| x.to_path_buf());
        if !out
            .iter()
            .any(|o| canon(&o.program) == canon(&p.program) && o.args == p.args)
        {
            out.push(p);
        }
    };
    if cfg!(windows) {
        for (name, args) in [("pwsh", &["-NoLogo"][..]), ("powershell", &["-NoLogo"][..])] {
            if let Some(p) = which(name) {
                push(ShellProfile::new(name, p, args));
            }
        }
        let cmd = std::env::var_os("ComSpec")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| which("cmd"));
        if let Some(p) = cmd {
            push(ShellProfile::new("cmd", p, &[]));
        }
        for base in ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"] {
            let Some(dir) = std::env::var_os(base) else {
                continue;
            };
            let dir = PathBuf::from(dir);
            for bash in [
                dir.join("Git").join("bin").join("bash.exe"),
                dir.join("Programs")
                    .join("Git")
                    .join("bin")
                    .join("bash.exe"),
            ] {
                if bash.is_file() {
                    push(ShellProfile::new("Git Bash", bash, &["--login", "-i"]));
                }
            }
        }
        if let Some(wsl) = which("wsl") {
            for distro in wsl_distros(&wsl) {
                push(ShellProfile::new(
                    &format!("WSL: {distro}"),
                    wsl.clone(),
                    &["-d", &distro],
                ));
            }
        }
    } else {
        let login = |name: &str| -> &'static [&'static str] {
            if matches!(name, "zsh" | "bash" | "fish" | "ksh") {
                &["-l"]
            } else {
                &[]
            }
        };
        if let Some(shell) = std::env::var_os("SHELL")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
        {
            let name = shell
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "shell".into());
            let args = login(&name);
            push(ShellProfile::new(&name, shell, args));
        }
        for name in ["zsh", "bash", "fish", "sh"] {
            if let Some(p) = which(name) {
                push(ShellProfile::new(name, p, login(name)));
            }
        }
    }
    out
}

/// The profile named `name` (case-insensitive), or a program given by path or name.
pub fn find_profile(profiles: &[ShellProfile], name: &str) -> Option<ShellProfile> {
    profiles
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
        .cloned()
        .or_else(|| {
            let program = which(name)?;
            Some(ShellProfile {
                name: name.to_string(),
                program,
                args: Vec::new(),
            })
        })
}

/// WSL distributions (`wsl -l -q` prints UTF-16 on most Windows versions).
fn wsl_distros(wsl: &Path) -> Vec<String> {
    let Ok(out) = crate::process::background_command(wsl)
        .args(["-l", "-q"])
        .output()
    else {
        return Vec::new();
    };
    let bytes = out.stdout;
    let text = if bytes.len() >= 2 && bytes.iter().skip(1).step_by(2).take(8).all(|b| *b == 0) {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    text.lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}' || c == '\0'))
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn windows_programs_are_known_by_their_ending() {
        let all = ".COM;.EXE;;.CMD";
        assert_eq!(endings("tsc", all), [".com", ".exe", ".cmd"]);
        assert_eq!(endings("Node.EXE", all), [""]);
        // A dot in the name is not an ending.
        assert_eq!(endings("python3.12", all).len(), 3);
    }

    #[test]
    fn finds_a_shell_and_programs_on_path() {
        let profiles = shell_profiles();
        assert!(!profiles.is_empty(), "every supported OS has a shell");
        assert!(profiles.iter().all(|p| p.program.is_file()));
        let git = which("git").unwrap();
        assert!(git.is_file());
        assert_eq!(which(git.to_str().unwrap()), Some(git));
        assert_eq!(which("hefest-no-such-program-xyz"), None);
        let first = &profiles[0];
        assert_eq!(
            find_profile(&profiles, &first.name.to_uppercase()),
            Some(first.clone())
        );
    }

    #[cfg(unix)]
    #[test]
    fn programs_are_not_looked_for_in_the_working_folder() {
        use std::os::unix::fs::PermissionsExt;
        // Tests run in the crate's folder.
        let dir = tempfile::tempdir_in(".").unwrap();
        let name = dir
            .path()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let program = dir.path().join("planted");
        std::fs::write(&program, "").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let whole = std::fs::canonicalize(dir.path()).unwrap();
        for relative in [&*name, &format!("./{name}"), &format!(":{name}:.")] {
            assert_eq!(which_on(relative.as_ref(), "planted"), None, "{relative}");
        }
        let both = format!("{name}:{}", whole.display());
        assert_eq!(
            which_on(both.as_ref(), "planted"),
            Some(whole.join("planted"))
        );
    }
}
