//! Taking Hefest off a computer: the app, the `hefest` command and, if wanted, the settings and
//! what else it keeps. Projects, their worktrees and the global brain always stay.
//!
//! The app saves its session while it ends, so it cannot delete that itself: it starts
//! [`Helper`], this program again, which goes on when the app has ended.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

use anyhow::{Context as _, bail};
use hefest_sys::Paths;
use hefest_sys::process::{self, background_command};
use serde::{Deserialize, Serialize};

use crate::app;

/// What the helper is started with.
pub const WORD: &str = "remove";
/// Hefest's own folders have this name, or are in one that has it.
const OWN: &str = "hefest";
/// Where programs are for the moment between their place and nowhere.
const ASIDE: &str = ".hefest-removed-";

/// What there is of Hefest on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The app and the `hefest` command.
    pub programs: Vec<PathBuf>,
    /// The folders with the settings and with what Hefest keeps for itself.
    pub data: Vec<PathBuf>,
    /// The global brain, which stays.
    pub brain: PathBuf,
}

/// Looks for it. `own` is this program, where it is one that is installed. Runs programs to see
/// what they are: call it off the UI thread.
pub fn look(paths: &Paths, own: Option<PathBuf>) -> Found {
    let command = hefest_sys::shells::which(OWN).filter(|p| is_command(p));
    let usual = usual_command().filter(|p| is_command(p));
    let app = app::installed().map(|a| a.path);
    Found {
        programs: distinct([own, app, command, usual].into_iter().flatten()),
        data: data(paths),
        brain: paths.brain_dir.clone(),
    }
}

/// Where `install.ps1` puts the command, if this program was started before that was in `PATH`.
fn usual_command() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let programs = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs");
    Some(programs.join(OWN).join("hefest.exe"))
}

fn is_command(program: &Path) -> bool {
    let said = crate::run(background_command(program).arg("--version"));
    program.is_file() && said.is_ok_and(|s| s.starts_with("hefest "))
}

/// Each once, however it is written. The first way is kept: a link, not what it leads to.
fn distinct(all: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<(PathBuf, PathBuf)> = Vec::new();
    for path in all {
        let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !out.iter().any(|(_, r)| *r == real) {
            out.push((path, real));
        }
    }
    out.into_iter().map(|(path, _)| path).collect()
}

/// A folder of another name was chosen by the user and may have more in it: it stays.
fn data(paths: &Paths) -> Vec<PathBuf> {
    let all = [&paths.config_dir, &paths.data_dir, &paths.state_dir].into_iter();
    let ours = all.filter(|d| is_own(d) && d.symlink_metadata().is_ok());
    distinct(ours.cloned())
}

fn is_own(folder: &Path) -> bool {
    let named = |p: &Path| p.file_name().is_some_and(|n| n == OWN);
    named(folder) || folder.parent().is_some_and(named)
}

/// What is left to do once Hefest's programs are out of their places.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rest {
    /// Where the programs are now.
    aside: Vec<PathBuf>,
    /// The folders they were in, if those are Hefest's own.
    from: Vec<PathBuf>,
    data: Vec<PathBuf>,
    brain: PathBuf,
}

impl Found {
    /// Takes the programs out of their places: all of them, or none and why. The settings and
    /// data go with [`Rest::clear`], if `data` says so.
    pub fn take(&self, data: bool) -> anyhow::Result<Rest> {
        let mut moved: Vec<(&PathBuf, PathBuf)> = Vec::new();
        let old = self.programs.iter().flat_map(|p| old_ones(p));
        let old: Vec<PathBuf> = old.collect();
        for program in self.programs.iter().chain(&old) {
            match aside(program) {
                Ok(to) => moved.push((program, to)),
                Err(e) => {
                    for (program, to) in moved {
                        let _ = std::fs::rename(&to, program);
                        let _ = to.parent().map(std::fs::remove_dir);
                    }
                    return Err(e);
                }
            }
        }
        let folder = |p: &PathBuf| p.parent().map(Path::to_path_buf);
        let mut from: Vec<PathBuf> = self.programs.iter().filter_map(folder).collect();
        from.retain(|f| cfg!(windows) && is_own(f));
        // The inner one first.
        from.sort_by_key(|f| std::cmp::Reverse(f.components().count()));
        from.dedup();
        Ok(Rest {
            aside: moved.iter().filter_map(|(_, to)| folder(to)).collect(),
            from,
            data: if data { self.data.clone() } else { Vec::new() },
            brain: self.brain.clone(),
        })
    }
}

/// What updates left beside a program on Windows, where one that runs is not overwritten.
fn old_ones(program: &Path) -> Vec<PathBuf> {
    let name = program.file_name().unwrap_or_default().to_string_lossy();
    let start = format!("{name}.old");
    let beside = program.parent().and_then(|p| std::fs::read_dir(p).ok());
    let beside = beside.filter(|_| cfg!(windows)).into_iter().flatten();
    let all = beside.flatten().map(|e| e.path());
    all.filter(|p| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(&start))
    })
    .collect()
}

/// Moves a program into a new folder beside it. One that runs can be moved on Windows, too, but
/// not deleted.
fn aside(program: &Path) -> anyhow::Result<PathBuf> {
    let cannot = || format!("cannot remove {}", program.display());
    let (Some(folder), Some(name)) = (program.parent(), program.file_name()) else {
        bail!(cannot());
    };
    let to = tempfile::Builder::new().prefix(ASIDE).tempdir_in(folder);
    let to = to.with_context(cannot)?;
    std::fs::rename(program, to.path().join(name)).with_context(cannot)?;
    Ok(to.keep().join(name))
}

impl Rest {
    /// Deletes the rest; what could not be deleted.
    pub fn clear(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        for folder in &self.data {
            if let Err(e) = delete(folder, &self.brain) {
                wrong.push(format!("{}: {e}", folder.display()));
            }
            // On Windows two of them are in one.
            if let Some(over) = folder.parent().filter(|p| p.ends_with(OWN)) {
                let _ = std::fs::remove_dir(over);
            }
        }
        if let Err(e) = process::clear_away(&self.aside, &self.from) {
            wrong.push(format!("the programs: {e}"));
        }
        wrong
    }
}

/// Deletes `path`, but not `keep`, should that be in it. Links are not followed.
fn delete(path: &Path, keep: &Path) -> std::io::Result<()> {
    let about = match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        about => about?,
    };
    if !about.is_dir() {
        return std::fs::remove_file(path);
    }
    if path == keep {
        return Ok(());
    }
    if !keep.starts_with(path) || !keep.exists() {
        return std::fs::remove_dir_all(path);
    }
    for entry in std::fs::read_dir(path)? {
        delete(&entry?.path(), keep)?;
    }
    Ok(())
}

/// Waits for this program to end, then does the [`Rest`].
#[derive(Debug)]
pub struct Helper(Child);

/// Its input stays open until this program has ended, however it does.
static OPEN: std::sync::Mutex<Option<std::process::ChildStdin>> = std::sync::Mutex::new(None);

impl Helper {
    /// Started before anything is moved: afterwards there is no program to start.
    pub fn start(program: &Path) -> anyhow::Result<Self> {
        let mut cmd = background_command(program);
        cmd.arg(WORD).stdin(Stdio::piped());
        let child = cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        child.map(Self).context("starting what cleans up")
    }

    /// Tells it what to do. It begins when this program has ended.
    pub fn go(mut self, rest: &Rest) -> anyhow::Result<()> {
        let mut input = self.0.stdin.take().context("it has no input")?;
        input.write_all(&serde_json::to_vec(rest)?)?;
        input.flush()?;
        if let Ok(mut open) = OPEN.lock() {
            *open = Some(input);
        }
        Ok(())
    }

    /// Nothing was removed after all.
    pub fn stop(mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The helper itself. Told nothing, it does nothing.
pub fn main() {
    process::stand_alone();
    process::leave_folder();
    let mut told = Vec::new();
    if std::io::stdin().read_to_end(&mut told).is_err() {
        return;
    }
    if let Ok(rest) = serde_json::from_slice::<Rest>(&told) {
        rest.clear();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// A made-up computer in a folder. Nothing here looks at the real one.
    fn computer(dir: &Path) -> (Found, Paths) {
        let at = |p: &str| dir.join(p);
        for (file, text) in [
            ("Apps/Hefest.app/Contents/Info.plist", "x"),
            ("bin/hefest", "x"),
            ("bin/other", "x"),
            ("config/hefest/config.yaml", "x"),
            ("share/hefest/data/unsaved/a", "x"),
            ("share/hefest/state/logs/a", "x"),
            ("share/other/a", "x"),
            ("home/.hefest/brain/a.md", "x"),
        ] {
            std::fs::create_dir_all(at(file).parent().unwrap()).unwrap();
            std::fs::write(at(file), text).unwrap();
        }
        let paths = Paths {
            config_dir: at("config/hefest"),
            data_dir: at("share/hefest/data"),
            state_dir: at("share/hefest/state"),
            brain_dir: at("home/.hefest/brain"),
        };
        let found = Found {
            programs: vec![at("Apps/Hefest.app"), at("bin/hefest")],
            data: data(&paths),
            brain: paths.brain_dir.clone(),
        };
        (found, paths)
    }

    /// What is in a folder, by name.
    fn names(folder: &Path) -> Vec<String> {
        let all = std::fs::read_dir(folder).unwrap();
        let name = |e: std::io::Result<std::fs::DirEntry>| e.unwrap().file_name();
        let mut all: Vec<_> = all
            .map(|e| name(e).to_string_lossy().into_owned())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn the_programs_go_and_the_rest_only_when_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().join(p);
        let (found, _) = computer(dir.path());
        let rest = found.take(false).unwrap();
        assert!(!at("bin/hefest").exists() && !at("Apps/Hefest.app").exists());
        assert_eq!(rest.clear(), Vec::<String>::new());
        assert!(at("config/hefest/config.yaml").exists() && at("share/hefest/data").exists());
        if !cfg!(windows) {
            assert_eq!(names(&at("bin")), ["other"]);
            assert_eq!(names(&at("Apps")), Vec::<String>::new());
        }

        let (found, _) = computer(dir.path());
        assert_eq!(found.data.len(), 3);
        assert_eq!(found.take(true).unwrap().clear(), Vec::<String>::new());
        assert_eq!(names(&at("config")), Vec::<String>::new());
        assert_eq!(names(&at("share")), ["other"]);
        assert!(at("home/.hefest/brain/a.md").exists());
    }

    #[test]
    fn if_one_cannot_go_all_stay() {
        let dir = tempfile::tempdir().unwrap();
        let (mut found, _) = computer(dir.path());
        found.programs.push(dir.path().join("nowhere/hefest"));
        let e = format!("{:#}", found.take(true).unwrap_err());
        assert!(e.contains("cannot remove") && e.contains("nowhere"), "{e}");
        assert!(found.programs[0].exists() && found.programs[1].exists());
        assert_eq!(names(&dir.path().join("bin")), ["hefest", "other"]);
        assert_eq!(names(&dir.path().join("Apps")), ["Hefest.app"]);
    }

    #[test]
    fn folders_of_the_users_own_and_the_brain_stay() {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut paths) = computer(dir.path());
        // Chosen with HEFEST_CONFIG_DIR: there may be anything in it.
        paths.config_dir = dir.path().join("share/other");
        paths.brain_dir = paths.data_dir.join("brain");
        std::fs::create_dir(&paths.brain_dir).unwrap();
        std::fs::write(paths.brain_dir.join("a.md"), "x").unwrap();
        let found = Found {
            programs: Vec::new(),
            data: data(&paths),
            brain: paths.brain_dir.clone(),
        };
        assert_eq!(
            found.data,
            [&paths.data_dir, &paths.state_dir].map(Clone::clone)
        );
        assert_eq!(found.take(true).unwrap().clear(), Vec::<String>::new());
        assert!(paths.config_dir.join("a").exists());
        assert_eq!(names(&paths.data_dir), ["brain"]);
        assert_eq!(names(&paths.brain_dir), ["a.md"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_goes_and_not_what_it_leads_to() {
        let dir = tempfile::tempdir().unwrap();
        let (found, paths) = computer(dir.path());
        let mine = dir.path().join("dotfiles");
        std::fs::rename(&paths.config_dir, &mine).unwrap();
        std::os::unix::fs::symlink(&mine, &paths.config_dir).unwrap();
        assert_eq!(found.take(true).unwrap().clear(), Vec::<String>::new());
        assert!(paths.config_dir.symlink_metadata().is_err());
        assert!(mine.join("config.yaml").exists());

        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&mine, &link).unwrap();
        let all = [link.clone(), mine].into_iter();
        assert_eq!(distinct(all), [link]);
    }
}
