//! What git knows about the lines of an open file: change marks, and who wrote them.

use std::sync::Arc;

use gpui::{Context, Entity};
use hefest_core::model::git::{Blame, Change};
use hefest_git::Version;

use super::*;
use crate::views::editor::EditorView;
use crate::workspace::Workspace;

impl Workspace {
    /// From the repository its file is in.
    fn load_base_of(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let path = editor.read(cx).path().cloned();
        if let Some(id) = path.and_then(|p| self.repo_of(&p)) {
            self.at_repo(id, |this| this.load_base(editor, cx));
        }
    }

    pub(super) fn load_base(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let (Some(repo), Some(status)) = (&self.git.repo, &self.git.status) else {
            return;
        };
        let Some(rel) = editor.read(cx).path().and_then(|p| repo.rel(p)) else {
            return;
        };
        let id = editor.read(cx).doc().id;
        let new = |e: &&hefest_core::model::git::Entry| {
            e.path == rel && e.unstaged == Some(Change::Untracked)
        };
        let new = status.entries.iter().find(new).is_some();
        let marks = self.marks.get(&id).filter(|m| m.blame);
        // Asked again only when there is a new commit.
        let blame = marks.map(|m| m.blamed.clone());
        self.git_job(
            move |r| {
                let base = if new {
                    Some(String::new())
                } else {
                    let bytes = r.read(&rel, Version::Index).ok().flatten();
                    let text = bytes.filter(|b| !hefest_diff::is_binary(b));
                    text.and_then(|b| String::from_utf8(b).ok())
                };
                // Line ends are git's business.
                let base = base.map(|b| Arc::new(b.replace("\r\n", "\n")));
                let news = |known: &Option<Arc<Blame>>| {
                    known.as_ref().is_none_or(|b| b.commit != r.head_commit())
                };
                let blame = blame.filter(news).map(|_| r.blame(&rel));
                (base, blame)
            },
            move |this, (base, blame), _, cx| {
                // It may have been closed, or only this view of it.
                let views = this.views(id, cx);
                let Some(editor) = views.first() else {
                    return;
                };
                let m = this.marks.entry(id).or_default();
                if m.base != base {
                    m.base = base;
                    m.done = None;
                }
                let mut failed = None;
                match blame {
                    Some(Ok(blame)) if m.blame => {
                        m.blamed = Some(Arc::new(blame));
                        m.done = None;
                    }
                    Some(Err(e)) if m.blamed.is_none() => {
                        m.blame = false;
                        failed = Some(format!("Git cannot say who wrote this: {e}"));
                    }
                    _ => {}
                }
                this.mark_changes(editor, cx);
                if let Some(failed) = failed {
                    this.warn(failed, cx);
                }
            },
            cx,
        );
    }

    /// Brings an editor's change marks up to date with its text.
    pub fn mark_changes(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let (id, version, text) = {
            let doc = editor.read(cx).doc();
            (doc.id, doc.version(), doc.text().clone())
        };
        let views = self.views(id, cx);
        let Some(m) = self.marks.get_mut(&id) else {
            // Opened just now.
            self.load_base_of(editor, cx);
            return;
        };
        if m.running || m.done == Some(version) || text.len_bytes() > MARKED {
            return;
        }
        let (base, blame) = (m.base.clone(), m.blamed.clone());
        if base.is_none() && blame.is_none() {
            for e in views {
                e.update(cx, |e, _| e.marks = Arc::default());
            }
            return;
        }
        m.running = true;
        self.job(
            move || {
                let text = text.to_string().replace("\r\n", "\n");
                let marks = base.map(|b| hefest_diff::line_marks(&b, &text));
                let blame = blame.map(|b| Arc::new(b.of(&text)));
                (marks.unwrap_or_default(), blame)
            },
            move |this, (marks, blame), _, cx| {
                if let Some(m) = this.marks.get_mut(&id) {
                    m.running = false;
                    m.done = Some(version);
                    // It may have been turned off meanwhile.
                    let blame = blame.filter(|_| m.blame);
                    let marks = Arc::new(marks);
                    let views = this.views(id, cx);
                    for e in &views {
                        e.update(cx, |e, cx| {
                            e.marks = marks.clone();
                            e.blame = blame.clone();
                            cx.notify();
                        });
                    }
                    // It may have been edited meanwhile.
                    if let Some(e) = views.first() {
                        this.mark_changes(e, cx);
                    }
                }
            },
            cx,
        );
    }

    /// As if git had said who wrote the file in front.
    #[cfg(test)]
    pub fn set_blame(&mut self, blame: Blame, cx: &mut Context<Self>) {
        let editor = self.editor().cloned().unwrap();
        let id = editor.read(cx).doc().id;
        let m = self.marks.entry(id).or_default();
        (m.blame, m.blamed, m.done) = (true, Some(Arc::new(blame)), None);
        self.mark_changes(&editor, cx);
    }

    /// Shows who wrote each line, and when, or stops showing it.
    pub fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().cloned() else {
            return;
        };
        let path = editor.read(cx).path().cloned();
        if path.and_then(|p| self.repo_of(&p)).is_none() {
            self.say("This file is not in a git repository".into(), cx);
            return;
        }
        if editor.read(cx).doc().text().len_bytes() > MARKED {
            self.say("This file is too large to show who wrote it".into(), cx);
            return;
        }
        let id = editor.read(cx).doc().id;
        let m = self.marks.entry(id).or_default();
        m.blame = !m.blame;
        if m.blame {
            self.load_base_of(&editor, cx);
        } else {
            m.blamed = None;
            for e in self.views(id, cx) {
                e.update(cx, |e, cx| {
                    e.blame = None;
                    cx.notify();
                });
            }
        }
    }
}
