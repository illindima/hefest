//! New versions of the app. Hefest looks when a window opens, once a day while it stays open
//! (`ui.check_updates`) and when asked, and says so in the title bar. Updating also updates the `hefest` command, which is the same
//! product; `hefest update` does the same from a terminal.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{App, BorrowAppContext, Context, Global, PromptLevel, Window, div, prelude::*, px};
use hefest_update::app;

use crate::base::ui::icon;
use crate::workspace::Workspace;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The answer is remembered for a day, so most of these ask nobody.
const LOOK: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    /// Nothing new, as far as known.
    None,
    Available(String),
    Installing(String),
    /// Installed: the next start runs it.
    Ready(String),
}

pub struct Updates {
    pub state: Update,
    /// The bundle this runs from. A program started otherwise is not updated.
    bundle: Option<PathBuf>,
    /// Where the last answer is kept; none when Hefest is not to look by itself.
    file: Option<PathBuf>,
    /// It is looking by itself.
    looking: bool,
    /// The user asked, and waits for the answer.
    asked: bool,
}

impl Global for Updates {}

pub fn start(paths: Option<&hefest_sys::Paths>, look: bool, cx: &mut App) {
    let bundle = app::own();
    let file = paths.map(|p| p.state_dir.join("update.json"));
    let file = file.filter(|_| look && bundle.is_some());
    let on = file.is_some();
    cx.set_global(Updates {
        state: Update::None,
        bundle,
        file,
        looking: false,
        asked: false,
    });
    if !on {
        return;
    }
    // The app may stay open for weeks.
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(LOOK).await;
            cx.update(|cx| look_quietly(hefest_update::CHECK_EVERY, cx));
        }
    })
    .detach();
}

/// A window opens, the first one or another: a good moment to look.
pub fn opened(cx: &mut App) {
    look_quietly(Duration::ZERO, cx);
}

/// Looks in the background, unless the last answer is younger than `keep`. Only a new version
/// is told. Windows that open together look once.
fn look_quietly(keep: Duration, cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>().filter(|u| !u.looking) else {
        return;
    };
    let Some(file) = updates.file.clone() else {
        return;
    };
    cx.update_global::<Updates, _>(|u, _| u.looking = true);
    let look = cx.background_executor().spawn(async move {
        let new = hefest_update::newer_release(&file, VERSION, keep)?;
        // Releases up to 0.3.0 came without the app.
        app::in_release(&new).ok()?.then_some(new)
    });
    cx.spawn(async move |cx| {
        let new = look.await;
        cx.update(|cx| {
            cx.update_global::<Updates, _>(|u, _| {
                u.looking = false;
                if let (Some(new), Update::None | Update::Available(_)) = (new, &u.state) {
                    u.state = Update::Available(new);
                }
            });
        });
    })
    .detach();
}

/// The newest version with an app in it, if that is newer than this.
fn look() -> anyhow::Result<Option<String>> {
    let new = hefest_update::latest()?;
    let good = hefest_update::is_newer(&new, VERSION) && app::in_release(&new)?;
    Ok(good.then_some(new))
}

impl Workspace {
    pub fn update_state(&self, cx: &App) -> Update {
        cx.try_global::<Updates>()
            .map_or(Update::None, |u| u.state.clone())
    }

    /// The menu's “Check for Updates…”, and the button once there is one.
    pub fn check_for_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.update_state(cx) {
            Update::Available(new) => return self.install_update(new, cx),
            Update::Installing(_) => return,
            Update::Ready(_) => return crate::restart(cx),
            Update::None => {}
        }
        let Some(updates) = cx.try_global::<Updates>().filter(|u| !u.asked) else {
            return;
        };
        if updates.bundle.is_none() {
            let text = "This Hefest was not installed from a release, so it cannot update itself.";
            return self.say(text.into(), cx);
        }
        cx.update_global::<Updates, _>(|u, _| u.asked = true);
        self.say("Looking for a new version…".into(), cx);
        let found = cx.background_executor().spawn(async move { look() });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = cx.update_global::<Updates, _>(|u, _, _| u.asked = false);
            let _ = this.update_in(cx, |this, window, cx| match found {
                Ok(Some(new)) => {
                    cx.update_global::<Updates, _>(|u, _| {
                        u.state = Update::Available(new.clone());
                    });
                    this.offer_update(new, window, cx);
                }
                Ok(None) => this.say(format!("Hefest {VERSION} is the newest version"), cx),
                Err(e) => this.warn(format!("Cannot look for a new version: {e:#}"), cx),
            });
        })
        .detach();
    }

    fn offer_update(&mut self, new: String, window: &mut Window, cx: &mut Context<Self>) {
        let question = format!("Hefest {new} is available");
        let detail = format!("You have {VERSION}. It is installed while you go on working.");
        let answers = ["Update", "Later"];
        let answer = window.prompt(PromptLevel::Info, &question, Some(&detail), &answers, cx);
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.install_update(new, cx));
            }
        })
        .detach();
    }

    fn install_update(&mut self, new: String, cx: &mut Context<Self>) {
        let Some(bundle) = cx.try_global::<Updates>().and_then(|u| u.bundle.clone()) else {
            return;
        };
        cx.update_global::<Updates, _>(|u, _| u.state = Update::Installing(new.clone()));
        let version = new.clone();
        let install = cx.background_executor().spawn(async move {
            app::install(&version, &bundle)?;
            Ok::<_, anyhow::Error>(update_command(&bundle))
        });
        cx.spawn(async move |this, cx| {
            let done = install.await;
            let ok = done.is_ok();
            cx.update_global::<Updates, _>(|u, _| {
                u.state = if ok {
                    Update::Ready(new.clone())
                } else {
                    Update::Available(new.clone())
                };
            });
            let _ = this.update(cx, |this, cx| match done {
                Ok(None) => this.say(format!("Hefest {new} is installed. Restart to use it."), cx),
                Ok(Some(problem)) => this.warn(
                    format!("Hefest {new} is installed, but not the hefest command: {problem}"),
                    cx,
                ),
                Err(e) => this.warn(format!("The update did not work: {e:#}"), cx),
            });
        })
        .detach();
    }

    /// In the title bar, when there is something to do.
    pub fn update_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let (text, busy) = match self.update_state(cx) {
            Update::None => return None,
            Update::Available(new) => (format!("Update to {new}"), false),
            Update::Installing(new) => (format!("Installing {new}…"), true),
            Update::Ready(_) => ("Restart to update".to_string(), false),
        };
        let button = div()
            .id("update")
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(t.size.bar_button))
            .px_2()
            .mr_2()
            .rounded_md()
            .child(icon("pull-small", if busy { t.dim } else { t.on_accent }))
            .child(text);
        Some(if busy {
            button.text_color(t.dim)
        } else {
            button
                .bg(t.accent)
                .text_color(t.on_accent)
                .hover(|d| d.opacity(0.9))
                .active(|d| d.opacity(0.8))
                .on_click(cx.listener(|this, _, window, cx| this.check_for_updates(window, cx)))
        })
    }
}

/// Updates the `hefest` command too, if there is one: it knows how. Returns what went wrong.
fn update_command(bundle: &std::path::Path) -> Option<String> {
    let hefest = hefest_sys::shells::which("hefest")?;
    let out = hefest_sys::process::background_command(hefest)
        .arg("update")
        // This app is the one it is about, wherever it is.
        .env("HEFEST_APP", bundle)
        .output();
    match out {
        Ok(out) if out.status.success() => None,
        Ok(out) => Some(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Err(e) => Some(e.to_string()),
    }
}
