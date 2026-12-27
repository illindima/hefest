//! Running, testing and building the folder's projects in a terminal.

use hefest_core::PaneId;
use hefest_core::model::task::{STARTING, STOPPING, Task, What};
use hefest_core::plugin::TestQuery;
use hefest_editor::test_at::test_at;
use hefest_sys::files::{SMALL, read_text};
use hefest_tui_state::{Action, Choice, Choose, StatusLevel};
use hefest_tui_view::{PaneMsg, PaneOutcome};

use super::App;
use crate::services::AppMsg;

impl App {
    /// Finds what can be run, tested or built; the answer is [`Self::on_tasks`].
    pub(super) fn find_tasks(&mut self, what: What) {
        let pane = self.panes.get(self.state.focused());
        let place = pane.and_then(|p| p.location());
        let here = place.as_ref().and_then(|(path, _, _)| self.index.rel(path));
        let here = here.map(|h| h.replace('\\', "/"));
        let doc = pane.and_then(|p| p.doc());
        let text = doc.and_then(|d| {
            let d = d.borrow();
            Some((d.lang?, d.text().clone()))
        });
        let last = self.last_run.clone();
        let (index, tx) = (self.index.clone(), self.msg_tx.clone());
        let plugins = self.state.plugins.clone();
        tokio::task::spawn_blocking(move || {
            let read = |rel: &str| read_text(&index.abs(rel), SMALL).ok();
            let at = |query: &TestQuery| {
                let ((lang, text), (_, line, col)) = (text.as_ref()?, place.as_ref()?);
                test_at(query, *lang, text, (*line, *col))
            };
            let files = index.files();
            let tasks = plugins.tasks_in(
                index.places(),
                what,
                files,
                &read,
                here.as_deref(),
                &at,
                last.as_deref(),
            );
            let _ = tx.send(AppMsg::Tasks(what, tasks));
        });
    }

    pub(super) fn on_tasks(&mut self, what: What, mut tasks: Vec<Task>) {
        match tasks.len() {
            0 => self.set_status(what.nothing(), StatusLevel::Info),
            1 => self.start_task(tasks.remove(0)),
            _ => {
                let items = tasks.into_iter().map(|task| Choice {
                    title: task.title.clone(),
                    detail: task.detail.clone(),
                    action: Action::StartTask(task),
                });
                let choose = Choose::new(what.question(), items.collect());
                self.dispatch(Action::Choose(choose));
            }
        }
    }

    /// Saves what is edited; the task runs once it is on disk.
    pub(super) fn start_task(&mut self, task: Task) {
        if task.what == Some(What::Run) {
            self.last_run = Some(task.slot.clone());
        }
        let edited: Vec<_> = self
            .docs
            .all()
            .filter(|d| d.borrow().is_dirty() && d.borrow().path.is_some())
            .map(|d| d.borrow().id)
            .collect();
        for id in edited {
            self.save_now(id, None);
        }
        self.waiting_task = Some(task);
        self.run_saved();
    }

    /// Runs the task that waits for files to be saved, if they are.
    pub(super) fn run_saved(&mut self) {
        if self.saving.is_empty()
            && let Some(task) = self.waiting_task.take()
        {
            self.dispatch(Action::RunTask(task));
        }
    }

    /// Runs a task again in its terminal: what runs there is stopped first, as ctrl+c does.
    pub(super) fn run_again(&mut self, id: PaneId) {
        let Some(task) = self.state.terminal_tasks.get(&id).cloned() else {
            return;
        };
        self.send_to(id, PaneMsg::Task(task.title));
        let since = self.terminals_since.get(&id);
        let starting = since.is_some_and(|s| s.elapsed() < STARTING);
        if starting || !self.type_into(id, b"\x03") {
            // The shell is not up yet, or has ended.
            self.start_terminal(id);
            return;
        }
        let tx = self.msg_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(STOPPING).await;
            let _ = tx.send(AppMsg::TypeInto(id, format!("{}\r", task.command)));
        });
    }

    /// `false` when no program is there to read it.
    pub(super) fn type_into(&mut self, id: PaneId, keys: &[u8]) -> bool {
        let pane = self.panes.get_mut(id);
        let out = pane.map(|p| p.on_message(PaneMsg::Type(keys.to_vec())));
        out == Some(PaneOutcome::Consumed)
    }
}
