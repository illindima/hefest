//! Committing: staging, the message (also written by an agent), amending, discarding.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::channel::oneshot;
use gpui::{Context, Window};
use hefest_git::{GitError, Repo, Writer};

use super::*;
use crate::workspace::Workspace;

pub fn first_resolve(conflicts: usize) -> String {
    match conflicts {
        1 => "Resolve the conflict first".into(),
        n => format!("Resolve {n} conflicts first"),
    }
}

impl Workspace {
    pub fn stage_all(&mut self, stage: bool, cx: &mut Context<Self>) {
        let op = if stage {
            Repo::stage_all
        } else {
            Repo::unstage_all
        };
        self.git_op(String::new(), op, cx);
    }

    /// Commits, or goes to the message if there is none yet.
    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git.folded = false;
        let empty = self.git.message.read(cx).text().trim().is_empty();
        if empty || self.section != crate::frame::side::Section::Git {
            self.show_section(crate::frame::side::Section::Git, window, cx);
        } else {
            self.commit_now(cx);
        }
    }

    pub fn commit_now(&mut self, cx: &mut Context<Self>) {
        let message = self.git.message.read(cx).text().trim().to_string();
        if message.is_empty() || self.git.committing {
            if message.is_empty() {
                self.say("Write what you changed first".into(), cx);
            }
            return;
        }
        let status = self.git.status.as_ref();
        let conflicts = status.map_or(0, |s| s.conflicts().count());
        if conflicts > 0 {
            self.say(first_resolve(conflicts), cx);
            return;
        }
        let amend = self.git.amend;
        // A merge is what git has put together, also if that changes nothing.
        let merges = status.is_some_and(|s| s.operation.is_some());
        let all = !amend && !merges && self.nothing_staged();
        self.git.committing = true;
        self.git_job(
            move |repo| {
                if all {
                    repo.stage_all()?;
                }
                repo.commit(&message, amend)
            },
            |this, result, _, cx| {
                this.git.committing = false;
                match result {
                    Ok(c) => {
                        this.stop_writing(cx);
                        this.git.amend = false;
                        this.git.message.update(cx, |i, cx| i.set("", cx));
                        this.say(format!("Committed {} {}", c.short, c.summary), cx);
                    }
                    Err(e) => this.warn(format!("Not committed: {e}"), cx),
                }
                this.refresh_status(cx);
            },
            cx,
        );
        cx.notify();
    }

    /// Has an agent write the message into the box, to be read and committed. What is there
    /// already is a note for it. Again: stops it.
    pub fn write_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git.writing.is_some() {
            return self.stop_writing(cx);
        }
        self.show_section(crate::frame::side::Section::Git, window, cx);
        let state = self.paths.as_ref().map(|p| p.state_dir.clone());
        let state = state.unwrap_or_else(std::env::temp_dir);
        let writer = match Writer::find(&self.config.agents, &state) {
            Ok(w) => w,
            Err(e) => return self.warn(e, cx),
        };
        if self.git.repo.is_none() {
            return self.say("This folder is not a git repository".into(), cx);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.git.writing = Some(cancel.clone());
        let was = self.git.message.read(cx).text().to_string();
        let (amend, note, id) = (self.git.amend, was.clone(), self.git.id());
        self.git_job(
            move |repo| repo.changes_to_describe(amend, &note),
            move |this, changes, _, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let changes = match changes {
                    Ok(Some(changes)) => changes,
                    other => {
                        this.git.writing = None;
                        return match other {
                            Err(e) => this.warn(e.to_string(), cx),
                            _ => this.say("Nothing has changed".into(), cx),
                        };
                    }
                };
                // Its own thread: this takes long, and other git work goes on.
                let (send, answer) = oneshot::channel();
                let stop = cancel.clone();
                std::thread::spawn(move || {
                    let _ = send.send(writer.write(&changes, &stop));
                });
                cx.spawn(async move |this, cx| {
                    let Ok(answer) = answer.await else { return };
                    let _ = this.update(cx, |this, cx| {
                        if !cancel.load(Ordering::Relaxed) {
                            this.at_repo(id, |this| this.written(answer, &was, cx));
                        }
                    });
                })
                .detach();
            },
            cx,
        );
        cx.notify();
    }

    /// `was`: what was in the box when the agent began.
    pub(super) fn written(
        &mut self,
        answer: Result<String, GitError>,
        was: &str,
        cx: &mut Context<Self>,
    ) {
        self.git.writing = None;
        match answer {
            Ok(_) if self.git.message.read(cx).text() != was => self.say(
                "Kept what you wrote meanwhile; the agent's message is dropped".into(),
                cx,
            ),
            Ok(message) => self.git.message.update(cx, |i, cx| {
                i.set(message, cx);
                i.select(0..0);
            }),
            Err(e) => self.warn(format!("No message: {e}"), cx),
        }
        cx.notify();
    }

    pub(super) fn stop_writing(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.git.writing.take() {
            cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    pub(super) fn nothing_staged(&self) -> bool {
        let s = self.git.status.as_ref();
        s.is_none_or(|s| s.staged().next().is_none())
    }

    /// Changes the last commit: its message comes back to edit.
    pub fn start_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_section(crate::frame::side::Section::Git, window, cx);
        self.git_job(
            Repo::head_message,
            |this, message, _, cx| match message {
                Ok(Some(m)) => {
                    this.git.amend = true;
                    this.git
                        .message
                        .update(cx, |i, cx| i.set(m.trim_end().to_string(), cx));
                    cx.notify();
                }
                Ok(None) => this.say("There is no commit to change yet".into(), cx),
                Err(e) => this.warn(e.to_string(), cx),
            },
            cx,
        );
    }

    pub(super) fn discard(
        &mut self,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = match paths.as_slice() {
            [one] => format!("Discard the changes to {one}?"),
            many => format!("Discard the changes to {} files?", many.len()),
        };
        self.confirm(
            &what,
            "New files are deleted. This cannot be undone.",
            "Discard",
            move |this, _, cx| {
                this.git_op(String::new(), move |r| r.discard(&refs(&paths)), cx);
            },
            window,
            cx,
        );
    }
}
