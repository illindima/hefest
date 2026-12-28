//! `hefest uninstall`: says what would go, asks, and takes Hefest off this computer.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use hefest_agents::{Keepers, kiro};
use hefest_sys::Paths;
use hefest_update::uninstall::{self, Found};

use crate::plugins::seen;

pub fn run(paths: &Paths) -> anyhow::Result<()> {
    // The folder this was started in may be one that goes.
    hefest_sys::process::leave_folder();
    let own = std::env::current_exe().ok();
    let keepers = Keepers::new(&paths.state_dir, own.clone().unwrap_or_default());
    let found = uninstall::look(paths, own);
    let (input, mut out) = (std::io::stdin().lock(), std::io::stdout().lock());
    let Some(data) = ask(input, &mut out, &found, keepers.list().len())? else {
        writeln!(out, "Nothing is removed.")?;
        return Ok(());
    };
    keepers.stop_all().map_err(anyhow::Error::msg)?;
    let wrong = found.take(data)?.clear();
    if let Some(hook) = kiro::file() {
        let _ = std::fs::remove_file(hook);
    }
    anyhow::ensure!(wrong.is_empty(), "this stays: {}", wrong.join("; "));
    writeln!(out, "Hefest is uninstalled.")?;
    Ok(())
}

/// Whether to go on, and if so, whether the settings and data go as well.
fn ask(
    mut input: impl BufRead,
    out: &mut impl Write,
    found: &Found,
    running: usize,
) -> anyhow::Result<Option<bool>> {
    let mut yes = |out: &mut dyn Write, question: &str| -> std::io::Result<bool> {
        write!(out, "\n{question} [y/N] ")?;
        out.flush()?;
        let mut s = String::new();
        input.read_line(&mut s)?;
        Ok(matches!(s.trim(), "y" | "Y" | "yes"))
    };
    let list = |out: &mut dyn Write, all: &[PathBuf]| {
        let mut all = all.iter();
        all.try_for_each(|p: &PathBuf| writeln!(out, "  {}", shown(p)))
    };
    writeln!(out, "This is deleted:")?;
    list(out, &found.programs)?;
    match running {
        0 => {}
        1 => writeln!(out, "1 agent that is still running is ended.")?,
        n => writeln!(out, "{n} agents that are still running are ended.")?,
    }
    writeln!(
        out,
        "Your projects, their worktrees and your global brain ({}) stay.\n\
         If the app is open, quit it first.",
        shown(&found.brain)
    )?;
    if !yes(out, "Uninstall Hefest?")? {
        return Ok(None);
    }
    if found.data.is_empty() {
        return Ok(Some(false));
    }
    writeln!(
        out,
        "\nYour settings, sessions, unsaved work and tracker tokens are in:"
    )?;
    list(out, &found.data)?;
    let data = yes(out, "Delete them, too? This cannot be undone.")?;
    Ok(Some(data))
}

fn shown(path: &Path) -> String {
    seen(&path.display().to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn nothing_goes_without_a_yes_and_data_needs_its_own() {
        let found = Found {
            programs: vec!["/bin/hefest".into()],
            data: vec!["/config/hefest".into()],
            brain: "/home/.hefest/brain".into(),
        };
        let answer = |typed: &str| {
            let mut out = Vec::new();
            let said = ask(typed.as_bytes(), &mut out, &found, 2).unwrap();
            (said, String::from_utf8(out).unwrap())
        };
        assert_eq!(answer("").0, None);
        assert_eq!(answer("\ny\n").0, None);
        assert_eq!(answer("y\n").0, Some(false));
        assert_eq!(answer("y\nn\n").0, Some(false));
        let (said, text) = answer("y\ny\n");
        assert_eq!(said, Some(true));
        for part in [
            "/bin/hefest",
            "2 agents",
            "/home/.hefest/brain",
            "/config/hefest",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
    }
}
