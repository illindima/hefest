//! Running, testing and building the folder's projects in a terminal below the code.

use gpui::{Context, Entity, Window};
use hefest_core::model::task::{Task, What};
use hefest_core::plugin::TestQuery;
use hefest_editor::test_at::test_at;
use hefest_sys::files::{SMALL, read_text};

use crate::panes::Item;
use crate::views::terminal::TerminalView;
use crate::workspace::Workspace;
use crate::workspace::picker::{Choice, Source};

/// What was started from here.
#[derive(Default)]
pub struct Started {
    /// The terminals, by what runs in them again.
    terminals: Vec<(String, Entity<TerminalView>)>,
    /// The program run last: the first choice next time.
    last: Option<String>,
    /// Whether the folder has projects to run, as of this version of its list of files.
    pub any: std::cell::Cell<Option<(u64, bool)>>,
}

impl Workspace {
    /// Whether the folder has something to run here.
    pub fn has_projects(&self) -> bool {
        let version = self.index.version();
        match self.started.any.get() {
            Some((v, any)) if v == version => any,
            _ => {
                let any = self.plugins.has_projects(self.index.files());
                self.started.any.set(Some((version, any)));
                any
            }
        }
    }

    pub fn run_menu(&self) -> Vec<Choice> {
        let act = |what| {
            move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                w.find_tasks(what, window, cx);
            }
        };
        vec![
            Choice::new("play", "Run…", act(What::Run)).hint("F5"),
            Choice::new("check", "Test…", act(What::Test)).hint("⇧F5"),
            Choice::new("command", "Build", act(What::Build)),
        ]
    }

    /// Finds what can be run, tested or built, and does it: at once if there is one thing,
    /// else after asking which.
    pub fn find_tasks(&mut self, what: What, _: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor().map(|e| e.read(cx));
        let here = editor.and_then(|e| self.index.rel(e.path()?));
        let text = editor.and_then(|e| Some((e.doc().lang?, e.rope(), e.place())));
        let last = self.started.last.clone();
        let (index, plugins) = (self.index.clone(), self.plugins.clone());
        let find = move || {
            let read = |rel: &str| read_text(&index.abs(rel), SMALL).ok();
            let at = |query: &TestQuery| {
                let (lang, text, at) = text.as_ref()?;
                test_at(query, *lang, text, *at)
            };
            let files = index.files();
            plugins.tasks_in(
                index.places(),
                what,
                files,
                &read,
                here.as_deref(),
                &at,
                last.as_deref(),
            )
        };
        let done = move |this: &mut Self,
                         mut tasks: Vec<Task>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            match tasks.len() {
                0 => return this.say(what.nothing().into(), cx),
                1 => return this.run_task(tasks.remove(0), window, cx),
                _ => {}
            }
            let choices = tasks.into_iter().map(|task| {
                let image = if what == What::Run { "play" } else { "check" };
                let detail = task.detail.clone();
                Choice::new(image, task.title.clone(), move |w, window, cx| {
                    w.run_task(task.clone(), window, cx);
                })
                .detail(detail)
            });
            this.open_picker(
                what.question(),
                Source::Choices(choices.collect()),
                window,
                cx,
            );
        };
        self.job(find, done, cx);
    }

    /// Saves what is edited, then runs it: in the terminal it ran in before, if that is still
    /// open.
    pub fn run_task(&mut self, task: Task, window: &mut Window, cx: &mut Context<Self>) {
        if task.what == Some(What::Run) {
            self.started.last = Some(task.slot.clone());
        }
        let saves: Vec<_> = self
            .unsaved(cx)
            .into_iter()
            .map(|e| self.save(&e, cx))
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            for save in saves {
                // One that fails has said so; what is on disk can still be run.
                save.await;
            }
            let _ = this.update_in(cx, |this, window, cx| this.start_task(task, window, cx));
        })
        .detach();
    }

    pub(super) fn start_task(&mut self, task: Task, window: &mut Window, cx: &mut Context<Self>) {
        let open: Vec<Item> = self.items().cloned().collect();
        self.started.terminals.retain(|(_, view)| {
            open.contains(&Item::Terminal(view.clone())) && !view.read(cx).ended()
        });
        let same = self.started.terminals.iter().find(|t| t.0 == task.slot);
        if let Some(view) = same.map(|t| t.1.clone()) {
            self.show(&Item::Terminal(view.clone()), window, cx);
            view.update(cx, |v, cx| {
                v.task = Some(task.title);
                v.run_instead(task.command, cx);
                v.start_soon(cx);
            });
            return;
        }
        let folder = task.folder.unwrap_or_else(|| self.home());
        let view = self.setup_terminal("", Some(task.command), folder, window, cx);
        view.update(cx, |v, cx| v.start_soon(cx));
        view.update(cx, |v, _| v.task = Some(task.title));
        self.started.terminals.push((task.slot, view));
    }
}
