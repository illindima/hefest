//! “Uninstall Hefest…”: what would go is said first, and unsaved work is asked about as when
//! quitting. The app ends with it, and a helper deletes what it still uses until then.

use std::path::PathBuf;

use gpui::{App, Context, Window};
use hefest_agents::{Keepers, kiro};
use hefest_update::app;
use hefest_update::uninstall::{Found, Helper, look};

use crate::panes::welcome::tilde;
use crate::workspace::{Workspace, sessions};

/// What is taken along when the app ends.
#[derive(Debug, Clone)]
pub struct Leaving {
    pub found: Found,
    /// The settings, and what Hefest keeps for itself.
    pub data: bool,
    pub keepers: Option<Keepers>,
    /// The file that tells Hefest what Kiro does.
    pub hook: Option<PathBuf>,
    /// The program that does the rest after this one. Without it, that is done at once.
    pub helper: Option<PathBuf>,
}

impl Leaving {
    fn leave(&self) -> anyhow::Result<()> {
        let helper = self.helper.as_deref().map(Helper::start).transpose()?;
        let ended = self.keepers.as_ref().map_or(Ok(()), Keepers::stop_all);
        let ended = ended.map_err(anyhow::Error::msg);
        let rest = match ended.and_then(|()| self.found.take(self.data)) {
            Ok(rest) => rest,
            Err(e) => {
                if let Some(helper) = helper {
                    helper.stop();
                }
                return Err(e);
            }
        };
        if let Some(hook) = &self.hook {
            let _ = std::fs::remove_file(hook);
        }
        // The programs are gone already: it is finished here if it cannot be there.
        if helper.is_none_or(|h| h.go(&rest).is_err()) {
            rest.clear();
        }
        Ok(())
    }
}

/// Uninstalls Hefest and ends the app, or says why that did not work.
pub fn leave(leaving: Leaving, cx: &mut App) {
    // A driven run answers every question with yes. It never deletes anything.
    if cfg!(feature = "drive") {
        println!("not uninstalled: {leaving:?}");
        return;
    }
    let left = cx
        .background_executor()
        .spawn(async move { leaving.leave() });
    cx.spawn(async move |cx| {
        let left = left.await;
        cx.update(|cx| match left {
            Ok(()) => cx.quit(),
            Err(e) => {
                // Those with unsaved work were closed on the way.
                if sessions::fronts(cx).is_empty() {
                    crate::open_window(None, cx);
                }
                let text = format!("Hefest is not uninstalled: {e:#}");
                if let Some(first) = sessions::fronts(cx).first() {
                    sessions::within(first, cx, |w, _, cx| w.warn(text, cx));
                }
            }
        });
    })
    .detach();
}

impl Workspace {
    /// The menu's “Uninstall Hefest…”.
    pub fn ask_uninstall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        let keepers = crate::agents::host(Some(&paths)).keepers;
        let found = cx.background_executor().spawn(async move {
            let found = look(&paths, app::own());
            // A driven run is for a home that is made up.
            #[cfg(feature = "drive")]
            let found = Found {
                programs: found
                    .programs
                    .into_iter()
                    .filter(|p| std::env::home_dir().is_some_and(|h| p.starts_with(h)))
                    .collect(),
                ..found
            };
            let running = keepers.as_ref().map_or(0, |k| k.list().len());
            let leaving = Leaving {
                found,
                data: false,
                keepers,
                hook: kiro::file(),
                helper: std::env::current_exe().ok(),
            };
            (leaving, running)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (leaving, running) = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.offer_uninstall(leaving, running, window, cx);
            });
        })
        .detach();
    }

    pub fn offer_uninstall(
        &mut self,
        leaving: Leaving,
        running: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = &leaving.found;
        if found.programs.is_empty() {
            let text = "This Hefest was not installed from a release: there is nothing to remove.";
            return self.say(text.into(), cx);
        }
        let list = |all: &[PathBuf]| {
            let all: Vec<String> = all.iter().map(|p| tilde(p)).collect();
            all.join("\n")
        };
        let agents = match running {
            0 => String::new(),
            1 => " 1 agent that is still running is ended.".into(),
            n => format!(" {n} agents that are still running are ended."),
        };
        let mut detail = format!(
            "Hefest closes, and this is deleted:\n{}\n\nYour projects, their worktrees and your \
             global brain stay.{agents}",
            list(&found.programs)
        );
        let go = |leaving: Leaving| -> crate::workspace::Then {
            Box::new(move |w, _, cx| {
                w.say("Uninstalling Hefest…".into(), cx);
                crate::uninstall(leaving, cx);
            })
        };
        let mut answers = vec![("Uninstall", go(leaving.clone()))];
        if !found.data.is_empty() {
            detail += &format!(
                "\n\nWith its data, your settings, sessions, unsaved work and tracker tokens go, \
                 too. That cannot be undone:\n{}",
                list(&found.data)
            );
            let all = Leaving {
                data: true,
                ..leaving
            };
            answers.push(("Uninstall and Delete Data", go(all)));
        }
        self.ask("Uninstall Hefest?", &detail, answers, window, cx);
    }
}
