//! `hefest update` and `hefest ui`: what [`hefest_update`] finds and installs, told to a
//! person in a terminal.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use hefest_core::model::files::Places;
use hefest_sys::workplaces;
use hefest_update::{app, asset, install, is_newer, latest};

/// This program's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// What a terminal runs to update this program, when releases exist for this platform.
pub fn command() -> Option<String> {
    asset()?;
    this("update")
}

/// This program with a word after it, as a shell takes it.
pub fn this(word: &str) -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let exe = exe.to_string_lossy();
    Some(if !exe.contains(char::is_whitespace) {
        format!("{exe} {word}")
    } else if std::env::consts::OS == "windows" {
        // PowerShell, the usual Windows shell, runs a quoted path with `&`.
        format!("& \"{exe}\" {word}")
    } else {
        format!("'{}' {word}", exe.replace('\'', r"'\''"))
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
pub fn ui(path: Option<&Path>, more: &[PathBuf]) -> anyhow::Result<()> {
    if app::asset().is_none() {
        bail!("the app is for macOS and Windows; here, `hefest` opens in the terminal");
    }
    let path = match path {
        Some(p) => dunce::canonicalize(p).with_context(|| format!("opening {}", p.display()))?,
        None => std::env::current_dir().context("finding the current folder")?,
    };
    if !more.is_empty() {
        let paths = hefest_sys::Paths::detect()?;
        join(&workplaces::file(&paths.data_dir), &path, more)?;
    }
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

/// `more` are open with `main` from now on: the app looks there when it opens that.
fn join(list: &Path, main: &Path, more: &[PathBuf]) -> anyhow::Result<()> {
    let folder = |p: &PathBuf| {
        let path = dunce::canonicalize(p).with_context(|| format!("opening {}", p.display()))?;
        match path.is_dir() {
            true => Ok(path),
            false => bail!("{} is not a folder", p.display()),
        }
    };
    folder(&main.to_path_buf())?;
    let mut others = workplaces::others(list, main);
    for path in more {
        others.push(folder(path)?);
    }
    let places = Places::new(main.to_path_buf(), others);
    let others: Vec<PathBuf> = places.all()[1..].iter().map(|p| p.path.clone()).collect();
    workplaces::keep(list, main, &others).context("keeping which folders are open together")
}

fn get(version: &str, at: &Path) -> anyhow::Result<()> {
    if !app::in_release(version).context("looking for the app")? {
        bail!(
            "release {version} has no app; desktop/README.md in Hefest's source says how \
             to build it"
        );
    }
    app::install(version, at)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn folders_named_together_open_together() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let [web, api, docs] = ["web", "api", "docs"].map(|n| root.join(n));
        for p in [&web, &api, &docs] {
            std::fs::create_dir(p).unwrap();
        }
        let list = workplaces::file(&root.join("data"));
        join(&list, &web, std::slice::from_ref(&api)).unwrap();
        // One is there already, one is in it.
        let inner = web.clone();
        join(&list, &web, &[api.clone(), docs.clone(), inner]).unwrap();
        assert_eq!(workplaces::others(&list, &web), [api, docs]);
        let file = root.join("a.txt");
        std::fs::write(&file, "").unwrap();
        assert!(join(&list, &web, std::slice::from_ref(&file)).is_err());
        assert!(join(&list, &file, &[web]).is_err());
    }
}
