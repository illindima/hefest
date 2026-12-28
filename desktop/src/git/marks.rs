//! What git knows about the lines of an open file: change marks, and who wrote them.

use std::sync::Arc;

use gpui::{Context, Entity};
use hefest_core::model::git::{BlameLine, Change};
use hefest_editor::document::DocId;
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
        self.load_blame(id, &rel, new, cx);
        self.git_job(
            move |r| {
                if new {
                    Some(Arc::new(String::new()))
                } else {
                    let bytes = r.read(&rel, Version::Index).ok().flatten();
                    let text = bytes.filter(|b| !hefest_diff::is_binary(b));
                    let text = text.and_then(|b| String::from_utf8(b).ok());
                    // Line ends are git's business.
                    text.map(|b| Arc::new(b.replace("\r\n", "\n")))
                }
            },
            move |this, base, _, cx| {
                // It may have been closed, or only this view of it.
                let views = this.views(id, cx);
                let Some(editor) = views.first() else {
                    return;
                };
                let m = this.marks.entry(id).or_default();
                if m.base != base {
                    m.base = base;
                    m.done = None;
                    m.news += 1;
                }
                this.mark_changes(editor, cx);
            },
            cx,
        );
    }

    /// Asks who wrote the lines, for the note beside the cursor's line and for the column.
    /// Again only when there is a new commit. A long history takes git a while: other work with
    /// it does not wait for this.
    fn load_blame(&mut self, id: DocId, rel: &str, new: bool, cx: &mut Context<Self>) {
        let wanted = self.config.editor.blame && !new;
        let large = |e: &Entity<EditorView>| e.read(cx).doc().text().len_bytes() > MARKED;
        let large = self.views(id, cx).first().is_none_or(large);
        let Some(repo) = self.git.repo.clone() else {
            return;
        };
        let m = self.marks.entry(id).or_default();
        if large || !(wanted || m.blame) || m.asking {
            return;
        }
        m.asking = true;
        let known = m.blamed.as_ref().map(|b| b.commit.clone());
        let rel = rel.to_string();
        self.job(
            move || {
                let new = known.is_none_or(|k| k != repo.head_commit());
                new.then(|| repo.blame(&rel))
            },
            move |this, blame, _, cx| {
                let views = this.views(id, cx);
                let Some(m) = this.marks.get_mut(&id) else {
                    return;
                };
                m.asking = false;
                match blame {
                    Some(Ok(blame)) => {
                        m.blamed = Some(Arc::new(blame));
                        m.done = None;
                        m.news += 1;
                        if let Some(editor) = views.first() {
                            this.mark_changes(editor, cx);
                        }
                    }
                    // Nobody asked for the note.
                    Some(Err(e)) if m.blame && m.blamed.is_none() => {
                        m.blame = false;
                        this.warn(format!("Git cannot say who wrote this: {e}"), cx);
                    }
                    _ => {}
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
        let news = m.news;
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
                    // Not if there was news while this was worked out.
                    m.done = (m.news == news).then_some(version);
                    let who = m.blame;
                    let marks = Arc::new(marks);
                    let views = this.views(id, cx);
                    for e in &views {
                        e.update(cx, |e, cx| {
                            e.marks = marks.clone();
                            e.blame = blame.clone();
                            e.who = who;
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
    pub fn set_blame(&mut self, blame: hefest_core::model::git::Blame, cx: &mut Context<Self>) {
        let editor = self.editor().cloned().unwrap();
        let id = editor.read(cx).doc().id;
        let m = self.marks.entry(id).or_default();
        (m.blame, m.blamed, m.done) = (true, Some(Arc::new(blame)), None);
        m.news += 1;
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
        let on = m.blame;
        for e in self.views(id, cx) {
            e.update(cx, |e, cx| {
                e.who = on;
                cx.notify();
            });
        }
        if on {
            self.load_base_of(&editor, cx);
        }
    }

    /// Asks for more about the commit that wrote a line.
    pub fn ask_story(
        &mut self,
        editor: &Entity<EditorView>,
        of: BlameLine,
        cx: &mut Context<Self>,
    ) {
        let path = editor.read(cx).path().cloned();
        let Some(id) = path.and_then(|p| self.repo_of(&p)) else {
            return;
        };
        let repo = self.repos().find(|r| r.0 == id);
        let Some(repo) = repo.and_then(|(_, g)| g.repo.clone()) else {
            return;
        };
        let (editor, line) = (editor.clone(), of.clone());
        self.job(
            move || repo.story(&line).map_err(|e| e.to_string()),
            move |_, story, _, cx| editor.update(cx, |e, cx| e.story(&of, story, cx)),
            cx,
        );
    }
}
