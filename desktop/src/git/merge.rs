//! Resolving conflicts, and going on with a merge or a rebase, or stopping it.

use gpui::{Context, Entity, Window};
use hefest_core::DiffTarget;
use hefest_core::model::git::{Operation, Status};
use hefest_editor::{DocId, Document};
use hefest_git::{GitError, Repo, Went};

use crate::panes::Item;
use crate::views::diff::DiffView;
use crate::views::editor::EditorView;
use crate::workspace::Workspace;

/// Whether the message is git's own there, and one goes on instead of committing.
pub fn goes_on(status: &Status) -> Option<Operation> {
    status.operation.filter(|o| o.has_steps())
}

impl Workspace {
    /// Does what resolves a file, and shows the next one in conflict.
    pub(super) fn resolve(
        &mut self,
        view: &Entity<DiffView>,
        path: &str,
        op: impl FnOnce(&Repo) -> Result<(), GitError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let (view, path) = (view.clone(), path.to_string());
        self.git_job(
            move |r| {
                op(r)?;
                r.status()
            },
            move |this, result, window, cx| {
                let status = match result {
                    Ok(s) => s,
                    // Asked about by itself.
                    Err(GitError::Untrusted) => return,
                    Err(e) => {
                        this.warn(format!("{path} is not resolved: {e}"), cx);
                        return this.refresh_status(cx);
                    }
                };
                this.git.decided.remove(&path);
                let from = DiffTarget::Conflicts(path);
                let next = status.next_diff(&from, true);
                this.on_status(status, cx);
                let shown = this.current() == Some(&Item::Diff(view.clone()));
                match next {
                    Some(next) if shown => this.open_diff(next, window, cx),
                    Some(_) => {}
                    None => {
                        this.load_diff(&view, cx);
                        this.say("Every conflict is resolved".into(), cx);
                    }
                }
            },
            cx,
        );
    }

    pub(super) fn unresolve(&mut self, path: String, cx: &mut Context<Self>) {
        self.git.decided.remove(&path);
        self.git_op(String::new(), move |r| r.unresolve(&path), cx);
    }

    /// Types what is to be done into an agent's prompt: it is read before it is sent.
    pub(super) fn ask_to_resolve(
        &mut self,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(repo), Some(status)) = (&self.git.repo, &self.git.status) else {
            return;
        };
        let Some(merging) = &status.merging else {
            return;
        };
        let places = self.index.places();
        let files: Vec<String> = paths
            .iter()
            .map(|p| format!("@{}", places.mention(&repo.abs(p))))
            .collect();
        let what = merging.title(status.operation);
        let text = format!(
            "{what} left conflicts in {}. Resolve them: keep what each side meant to do, and take \
             the conflict markers out. Tell me where the two do not go together. Do not commit. ",
            files.join(" ")
        );
        // Names come from the repository: a line break in one must not end the sentence.
        let text = text.replace(char::is_control, " ");
        self.send_text(text, window, cx);
    }

    pub fn ask_to_resolve_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.git.status.as_ref();
        let paths = status.map(|s| s.conflicts().map(|e| e.path.clone()).collect());
        self.ask_to_resolve(paths.unwrap_or_default(), window, cx);
    }

    /// An editor for a piece of a file, which is in no tab.
    pub(super) fn scratch_editor(
        &mut self,
        path: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorView>> {
        let path = self.git.repo.as_ref()?.abs(path);
        let id = DocId(self.next_doc());
        let doc = match Document::from_bytes(id, Some(path), text.as_bytes()) {
            Ok(doc) => doc,
            Err(e) => {
                self.warn(e.to_string(), cx);
                return None;
            }
        };
        Some(self.editor_of(doc, cx))
    }

    // ---- going on, and stopping -------------------------------------------------------

    /// The next commit of a rebase, or `skip` this one.
    pub fn continue_operation(&mut self, skip: bool, cx: &mut Context<Self>) {
        let Some(op) = self.git.status.as_ref().and_then(goes_on) else {
            return;
        };
        self.git.committing = true;
        self.git_job(
            move |r| match skip {
                true => r.leave_out(op),
                false => r.go_on(op),
            },
            move |this, went, _, cx| {
                this.git.committing = false;
                this.git.decided.clear();
                match went {
                    Ok(Went::Done) => this.say(format!("The {} is finished", op.name()), cx),
                    Ok(Went::On) => this.say("The next commit has conflicts, too".into(), cx),
                    Err(e) => this.warn(format!("The {} did not go on: {e}", op.name()), cx),
                }
                this.refresh_status(cx);
            },
            cx,
        );
        cx.notify();
    }

    pub fn skip_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(
            "Skip this commit?",
            "What it changed is left out, with what you resolved in it, and the next one follows.",
            "Skip It",
            |this, _, cx| this.continue_operation(true, cx),
            window,
            cx,
        );
    }

    pub fn stop_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.git.status.as_ref();
        let Some(op) = status.and_then(|s| s.operation) else {
            return;
        };
        let name = op.name();
        self.confirm(
            &format!("Stop the {name}?"),
            "Everything is as it was before it began. What you resolved so far is lost.",
            "Stop It",
            move |this, _, cx| {
                this.git.decided.clear();
                this.git_op(format!("The {name} is stopped"), move |r| r.give_up(op), cx);
            },
            window,
            cx,
        );
    }

    /// Git has a message for a merge: it is put into the box while that is empty.
    pub(super) fn prepare_message(&mut self, cx: &mut Context<Self>) {
        let status = self.git.status.as_ref();
        let merges = status.is_some_and(|s| s.operation == Some(Operation::Merge));
        if !merges {
            // It is over, one way or the other.
            if let Some(was) = self.git.prepared.take()
                && *self.git.message.read(cx).text() == was
            {
                self.git.message.update(cx, |i, cx| i.set("", cx));
            }
            return;
        }
        if self.git.prepared.is_some() {
            return;
        }
        self.git.prepared = Some(String::new());
        self.git_job(
            Repo::prepared_message,
            |this, text, _, cx| {
                let Some(text) = text else { return };
                if this.git.message.read(cx).text().trim().is_empty() {
                    this.git.prepared = Some(text.clone());
                    this.git.message.update(cx, |i, cx| {
                        i.set(text, cx);
                        i.select(0..0);
                    });
                }
            },
            cx,
        );
    }
}
