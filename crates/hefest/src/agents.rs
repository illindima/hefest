//! `hefest agents`: the agents that run on their own, seen and ended from any shell.

use std::path::PathBuf;

use hefest_agents::{Host, Keepers, Watch, history};
use hefest_core::AgentStatus;
use hefest_core::model::agent::ago;
use hefest_sys::Paths;

use crate::plugins::seen;

/// Where agents keep their things. `dir`: a folder of this run.
pub fn host(paths: &Paths, dir: Option<PathBuf>) -> Host {
    let hefest = std::env::current_exe().unwrap_or_default();
    Host {
        dir,
        keepers: Some(Keepers::new(&paths.state_dir, hefest.clone())),
        state_dir: Some(paths.state_dir.clone()),
        history: Some(history::file(&paths.data_dir)),
        data_dir: Some(paths.data_dir.clone()),
        hefest,
        env: Vec::new(),
    }
}

/// Said when Hefest closes.
pub fn left(n: usize) -> String {
    let them = if n == 1 {
        "1 agent goes on"
    } else {
        &format!("{n} agents go on")
    };
    format!("{them} in the background. `hefest agents` lists them, and `hefest` shows them again.")
}

#[allow(clippy::print_stdout)]
pub fn run(words: &[String], host: &Host) -> anyhow::Result<()> {
    let Some(keepers) = &host.keepers else {
        return Ok(());
    };
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let running = || {
        Watch::new(Some(keepers.clone()), None)
            .look()
            .running
            .into_iter()
    };
    match words[..] {
        [] => {
            let all: Vec<_> = running().collect();
            if all.is_empty() {
                println!("No agents are running in the background.");
                return Ok(());
            }
            for b in all {
                let status = b.status.map_or("running", AgentStatus::label);
                let since = ago(b.since, hefest_agents::now());
                let folder = b.folder.display().to_string();
                println!(
                    "{}  {}  {status} {since}  {}",
                    b.id,
                    seen(&b.name),
                    seen(&folder)
                );
                if !b.detail.is_empty() {
                    println!("              {}", seen(&b.detail));
                }
            }
            println!("\nEnd one with `hefest agents stop <id>`, or all with `stop all`.");
            Ok(())
        }
        ["stop", which] => {
            let wanted = |b: &hefest_core::model::agent::Background| {
                which == "all" || b.id == which || b.name == which
            };
            let ones: Vec<_> = running().filter(wanted).collect();
            if ones.is_empty() && which != "all" {
                anyhow::bail!("there is no agent {which}: see `hefest agents`");
            }
            let mut failed = 0;
            for b in ones {
                match keepers.stop(&b.id) {
                    Ok(()) => println!("{} has ended", seen(&b.name)),
                    Err(e) => {
                        failed += 1;
                        println!("{} could not be ended: {}", seen(&b.name), seen(&e));
                    }
                }
            }
            anyhow::ensure!(failed == 0, "not all of them have ended");
            Ok(())
        }
        _ => anyhow::bail!("use `hefest agents`, or `hefest agents stop <id>|all`"),
    }
}
