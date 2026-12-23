//! `hefest update` and `hefest ui`: what [`hefest_update`] finds and installs, told to a
//! person in a terminal.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use hefest_update::{app, asset, install, is_newer, latest};

/// This program's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// What a terminal runs to update this program, when releases exist for this platform.
pub fn command() -> Option<String> {
    asset()?;
    let exe = std::env::current_exe().ok()?;
    let exe = exe.to_string_lossy();
    Some(if !exe.contains(char::is_whitespace) {
        format!("{exe} update")
    } else if std::env::consts::OS == "windows" {
        // PowerShell, the usual Windows shell, runs a quoted path with `&`.
        format!("& \"{exe}\" update")
    } else {
        format!("'{}' update", exe.replace('\'', r"'\''"))
    })
}

/// `hefest update`: installs the newest release over this program, and the app of the
/// same release.
#[allow(clippy::print_stdout)]
pub fn run() -> anyhow::Result<()> {
    let latest = latest().context("finding the newest release")?;
    if is_newer(&latest, CURRENT) {
        println!("hefest {CURRENT} → {latest}: downloading");
        let exe = std::env::current_exe().context("finding this program")?;
        let at = dunce::canonicalize(&exe).unwrap_or(exe);
        install(&latest, &at)?;
        println!("installed hefest {latest} at {}", at.display());
    } else {
        println!("hefest {CURRENT} is the newest version");
    }
    if app::asset().is_none() {
        return Ok(());
    }
    let installed = app::installed();
    match &installed {
        Some(a) if !is_newer(&latest, &a.version) => {
            println!("{} {} is the newest version", app::NAME, a.version);
        }
        // Releases up to 0.3.0 came without the app.
        _ if app::in_release(&latest).context("looking for the app")? => {
            let old = installed.as_ref().map(|a| a.version.as_str());
            println!("{}: downloading", step(app::NAME, old, &latest));
            let at = app::place(installed.as_ref())?;
            app::install(&latest, &at).context("the app was not updated")?;
            println!("installed {} {latest} at {}", app::NAME, at.display());
            if installed.is_some() {
                println!("if it is open, restart it to use the new version");
            } else {
                println!("open it with: hefest ui");
            }
        }
        _ => {}
    }
    Ok(())
}

/// `hefest 0.3.0 → 0.4.0`, or only the new version when there was none.
fn step(what: &str, old: Option<&str>, new: &str) -> String {
    match old {
        Some(old) => format!("{what} {old} → {new}"),
        None => format!("{what} {new}"),
    }
}

/// `hefest ui`: opens `path` (else the current folder) in the app with its own window. Installs the app the
/// first time, and when it is older than this program.
#[allow(clippy::print_stdout, clippy::print_stderr)]
pub fn ui(path: Option<&Path>) -> anyhow::Result<()> {
    if app::asset().is_none() {
        bail!("the app is for macOS and Windows; here, `hefest` opens in the terminal");
    }
    let path = match path {
        Some(p) => dunce::canonicalize(p).with_context(|| format!("opening {}", p.display()))?,
        None => std::env::current_dir().context("finding the current folder")?,
    };
    let installed = app::installed();
    let at: PathBuf = match installed {
        Some(a) if !is_newer(CURRENT, &a.version) => a.path,
        old => {
            let version = old.as_ref().map(|a| a.version.as_str());
            println!("{}: downloading", step(app::NAME, version, CURRENT));
            let at = app::place(old.as_ref())?;
            match (get(CURRENT, &at), old) {
                (Ok(()), _) => {
                    println!("installed {} {CURRENT} at {}", app::NAME, at.display());
                    at
                }
                // The old one still works.
                (Err(e), Some(old)) => {
                    eprintln!("hefest: {e:#}; opening {} instead", old.version);
                    old.path
                }
                (Err(e), None) => return Err(e),
            }
        }
    };
    app::open(&at, &path)
}

fn get(version: &str, at: &Path) -> anyhow::Result<()> {
    if !app::in_release(version).context("looking for the app")? {
        bail!(
            "release {version} has no app; app/README.md in Hefest's source says how \
             to build it"
        );
    }
    app::install(version, at)
}
