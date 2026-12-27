//! `hefest plugin`: which plugins there are, and adding, updating and removing them.
#![allow(clippy::print_stdout)]

use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::bail;
use hefest_core::plugin::{FILE, Plugin, Plugins, PluginsConfig};
use hefest_plugins::{Fetched, Installed};

pub const USAGE: &str = "\
hefest plugin                     List the plugins
hefest plugin add ADDRESS         Install one, after showing what it runs: owner/repository on
                                 GitHub, any https:// address of a repository, or a folder
hefest plugin update [NAME]       Get the newest version of one, or of all
hefest plugin remove NAME         Delete one

    -y, --yes                    Do not ask
";

/// From when a change counts.
const WHEN: &str = "The app uses it at once, a terminal Hefest from its next start.";

pub fn run(args: &[String], plugins: &Path, config: &PluginsConfig) -> anyhow::Result<()> {
    let yes = args.iter().any(|a| a == "-y" || a == "--yes");
    let rest: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !matches!(*a, "-y" | "--yes"))
        .collect();
    match rest[..] {
        [] | ["list"] => list(plugins, config),
        ["add", address] => add(plugins, address, yes)?,
        ["update"] => {
            let all = hefest_plugins::installed(plugins);
            if all.is_empty() {
                println!("No plugins are installed.");
            }
            for p in &all {
                // One that cannot be reached does not keep the others from it.
                if let Err(e) = update(plugins, p, yes) {
                    println!("{}: {}", p.name, seen(&format!("{e:#}")));
                }
            }
        }
        ["update", name] => {
            let all = hefest_plugins::installed(plugins);
            let Some(p) = all.iter().find(|p| p.name == name) else {
                bail!("no plugin {name} is installed");
            };
            update(plugins, p, yes)?;
        }
        ["remove", name] => {
            hefest_plugins::remove(plugins, name)?;
            println!("Removed {name}.");
        }
        ["help" | "-h" | "--help"] => print!("{USAGE}"),
        _ => bail!("not a way to use it\n\n{USAGE}"),
    }
    Ok(())
}

/// Without what a terminal would act on.
pub fn seen(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

fn list(plugins: &Path, config: &PluginsConfig) {
    let state = |name: &str| {
        let off = config.off.iter().any(|o| o == name);
        if off { "  (off)" } else { "" }
    };
    let installed = hefest_plugins::installed(plugins);
    if !installed.is_empty() {
        println!("Installed:");
        for p in &installed {
            let about = match &p.plugin {
                Ok(plugin) => plugin.description.clone(),
                Err(e) => format!("not used: {e}"),
            };
            println!("  {:<16} {}{}", p.name, seen(&about), state(&p.name));
            println!("  {:<16} from {}", "", seen(&p.origin.address));
        }
        println!();
    }
    println!("Built in:");
    for p in Plugins::built_in() {
        let replaced = installed.iter().any(|i| i.name == p.name);
        let state = if replaced {
            "  (the installed one is used)"
        } else {
            state(&p.name)
        };
        println!("  {:<16} {}{state}", p.name, p.description);
    }
}

/// Shows what a plugin runs; what `known` ran already is marked as such.
fn show(new: &Fetched, old: Option<&Installed>) {
    let known = old.and_then(|p| p.plugin.as_ref().ok());
    let p = &new.plugin;
    println!("{}: {}", p.name, seen(&p.description));
    println!("  From:   {}", seen(&new.origin.address));
    if !new.origin.commit.is_empty() {
        println!("  Commit: {}", seen(&new.origin.commit));
    }
    println!("  Offers: {}", seen(&p.offers()));
    if known.is_none() && Plugins::built_in().iter().any(|b| b.name == p.name) {
        println!("  It takes the place of the built-in plugin {}.", p.name);
    }
    let before: BTreeSet<String> = known
        .map(Plugin::runs)
        .unwrap_or_default()
        .into_iter()
        .collect();
    let runs = p.runs();
    if runs.is_empty() {
        println!("\nIt runs no programs.");
    } else {
        println!("\nIt may run these on your computer:");
        for r in &runs {
            let new = known.is_some() && !before.contains(r);
            println!("  {}{r}", if new { "(new) " } else { "" });
        }
    }
    let settings = p.settings();
    if !settings.is_empty() {
        let same = known.is_some_and(|k| k.settings() == settings);
        let changed = known.is_some() && !same;
        let what = if changed { " (changed)" } else { "" };
        println!("\nIt gives its servers these settings, which may name more to run{what}:");
        for line in settings.iter().flat_map(|s| s.lines()) {
            println!("  {}", seen(line));
        }
    }
    let files: Vec<&str> = new
        .files
        .keys()
        .map(String::as_str)
        .filter(|f| *f != FILE)
        .collect();
    if !files.is_empty() {
        println!("\nIts own code is in: {}", files.join(", "));
        let changed = |f: &&str| old.is_some_and(|p| p.files.get(*f) != new.files.get(*f));
        let changed: Vec<&str> = files.into_iter().filter(changed).collect();
        if !changed.is_empty() {
            println!("Changed there: {}", changed.join(", "));
        }
    }
    for q in p.projects.iter().filter_map(|p| p.tests.as_ref()) {
        if let Err(e) = hefest_editor::test_at::check(q) {
            println!("\nIt cannot find the test at the cursor: {}", seen(&e));
        }
    }
    for w in &new.warnings {
        println!("\nNote: {}", seen(w));
    }
    println!();
}

/// Only a clear yes is one.
fn agreed(question: &str, yes: bool) -> anyhow::Result<bool> {
    if yes {
        return Ok(true);
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn add(plugins: &Path, address: &str, yes: bool) -> anyhow::Result<()> {
    let new = hefest_plugins::fetch(address)?;
    let name = &new.plugin.name;
    let all = hefest_plugins::installed(plugins);
    let old = all.iter().find(|p| p.name == *name);
    show(&new, old);
    if let Some(old) = old {
        println!("It replaces the one from {}.\n", seen(&old.origin.address));
    }
    if !agreed("Install it?", yes)? {
        println!("Nothing was installed.");
        return Ok(());
    }
    hefest_plugins::install(plugins, &new)?;
    println!("Installed {name}. {WHEN}");
    Ok(())
}

fn update(plugins: &Path, old: &Installed, yes: bool) -> anyhow::Result<()> {
    if old.origin.address.is_empty() {
        println!("{}: it is not known where it came from.", old.name);
        return Ok(());
    }
    let new = hefest_plugins::fetch(&old.origin.address)?;
    if new.plugin.name != old.name {
        bail!("what is there now is another plugin, {}", new.plugin.name);
    }
    if new.files == old.files {
        println!("{} is up to date.", old.name);
        return Ok(());
    }
    show(&new, Some(old));
    if !agreed("Update to this version?", yes)? {
        println!("{} stays as it was.", old.name);
        return Ok(());
    }
    hefest_plugins::install(plugins, &new)?;
    println!("Updated {}. {WHEN}", old.name);
    Ok(())
}
