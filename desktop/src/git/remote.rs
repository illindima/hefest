//! Fetching, pulling, pushing and cloning.

use hefest_sys::files::expand_home;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{Context, Window};

use crate::workspace::{Msg, Workspace};

impl Workspace {
    fn start_network(&mut self, what: &str, cx: &mut Context<Self>) -> bool {
        if self.git.busy.is_some() {
            self.say("Wait for the running git command first".into(), cx);
            return false;
        }
        self.git.busy = Some(format!("{what}…"));
        self.git.cancel = Arc::default();
        cx.notify();
        true
    }

    pub fn network(&mut self, what: &'static str, cx: &mut Context<Self>) {
        let Some(repo) = self.git.repo.clone() else {
            self.say("This folder is not a git repository".into(), cx);
            return;
        };
        if !self.start_network(what, cx) {
            return;
        }
        let (send, cancel, id) = (self.send.clone(), self.git.cancel.clone(), self.git.id());
        self.job(
            move || {
                let progress = |line: &str| {
                    let _ = send.unbounded_send(Msg::Progress(id, format!("{what}: {line}")));
                };
                match what {
                    "Fetch" => repo.fetch(&cancel, progress),
                    "Pull" => repo.pull(&cancel, progress),
                    _ => repo.push(&cancel, progress),
                }
            },
            move |this, result, _, cx| {
                this.at_repo(id, |this| {
                    this.git.busy = None;
                    let of = match this.repos().count() {
                        0 | 1 => what.to_string(),
                        _ => format!("{what} of {}", this.repo_name(&this.git)),
                    };
                    match result {
                        Ok(_) => this.say(format!("{of} finished"), cx),
                        Err(e) => this.warn(format!("{of} failed: {e}"), cx),
                    }
                    this.refresh_status(cx);
                });
                cx.notify();
            },
            cx,
        );
    }

    pub fn clone_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            "Address of the repository",
            "",
            0..0,
            "Such as https://github.com/owner/name or git@host:owner/name",
            |this, url, window, cx| this.ask_clone_folder(url, window, cx),
            window,
            cx,
        );
    }

    fn ask_clone_folder(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.root.as_ref().and_then(|r| r.parent());
        let parent = parent.map(Path::to_path_buf).or_else(std::env::home_dir);
        let folder = parent.unwrap_or_default();
        let folder = folder.join(hefest_git::clone_dir_name(&url));
        let folder = folder.display().to_string();
        let end = folder.len();
        self.ask_text(
            "Folder to clone into",
            &folder,
            end..end,
            "",
            move |this, folder, _, cx| this.start_clone(url.clone(), expand_home(&folder), cx),
            window,
            cx,
        );
    }

    fn start_clone(&mut self, url: String, folder: PathBuf, cx: &mut Context<Self>) {
        if folder.exists() {
            self.warn(format!("{} already exists", folder.display()), cx);
            return;
        }
        if !self.start_network("Clone", cx) {
            return;
        }
        let (send, cancel, id) = (self.send.clone(), self.git.cancel.clone(), self.git.id());
        self.job(
            move || {
                let progress = |line: &str| {
                    let _ = send.unbounded_send(Msg::Progress(id, format!("Clone: {line}")));
                };
                hefest_git::clone(&url, &folder, &cancel, progress).map(|()| folder)
            },
            move |this, result, window, cx| {
                this.at_repo(id, |this| this.git.busy = None);
                match result {
                    Ok(folder) => this.open(&folder, window, cx),
                    Err(e) => this.warn(format!("Clone failed: {e}"), cx),
                }
                cx.notify();
            },
            cx,
        );
    }
}
