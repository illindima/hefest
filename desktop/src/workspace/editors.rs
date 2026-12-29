//! Files in editors: opening, following what is typed in them, and not losing unsaved work.

use super::*;
use crate::tickets::TicketView;

/// What would be lost if it was closed.
pub struct Unsaved {
    /// Each by one of its views.
    files: Vec<Entity<EditorView>>,
    tasks: Vec<Entity<TicketView>>,
}

impl Unsaved {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.tasks.is_empty()
    }
}

impl Workspace {
    /// The window's title follows what is in front, and so does the repository that is shown.
    pub fn retitle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_repo(cx);
        self.follow_file(cx);
        if self.behind {
            return;
        }
        let folder = self.project();
        let editor = self.editor().map(|e| e.read(cx));
        let shown = self.file_in_front(cx);
        let name = shown.as_ref().and_then(|p| p.file_name());
        let name = name.map(|n| n.to_string_lossy().into_owned());
        let file = name.or_else(|| editor.map(|e| e.doc().display_name()));
        let title: Vec<String> = [file, folder].into_iter().flatten().collect();
        let title = title.join(" — ");
        window.set_window_title(if title.is_empty() { "Hefest" } else { &title });
        window.set_document_path(shown.as_deref());
        window.set_window_edited(!self.unsettled(cx).is_empty());
    }

    /// Opens a file as what it is: a picture as a picture, all else as text.
    pub fn open_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        // The tree shows it again, even if it was in front already.
        self.tree_file = None;
        if !Preview::of(path).is_some_and(Preview::comes_first) {
            return self.open_text(path, window, cx);
        }
        if let Some(open) = self.preview_of(path, cx) {
            return self.show(&open, window, cx);
        }
        let pane = self.main_pane();
        self.open_preview_in(path, pane, window, cx);
    }

    pub fn open_text(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_file = None;
        let is_it = |i: &&Item| match i {
            Item::Editor(e) => e.read(cx).path().is_some_and(|p| p == path),
            _ => false,
        };
        // The view in this pane, else any: a file is not opened again and again on the way.
        let group = self.groups.get(&self.focused);
        let here = group.and_then(|g| g.items.iter().find(is_it));
        let empty = self.focused != DOCK && group.is_some_and(|g| g.items.is_empty());
        let there = || self.items().find(is_it).filter(|_| !empty);
        if let Some(open) = here.or_else(there).cloned() {
            self.show(&open, window, cx);
            return;
        }
        let pane = self.main_pane();
        self.open_file_in(path, pane, window, cx);
    }

    /// The open views of a file.
    pub fn views(&self, doc: DocId, cx: &App) -> Vec<Entity<EditorView>> {
        let all = self.editors().filter(|e| e.read(cx).doc().id == doc);
        all.cloned().collect()
    }

    /// A second view of an open file in `pane`. Both show every edit.
    pub fn add_view(
        &mut self,
        of: &Entity<EditorView>,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let twin = of.read(cx).twin(cx.focus_handle());
        let twin = cx.new(|_| twin);
        self.add_editor(twin, pane, window, cx);
    }

    pub fn open_file_in(
        &mut self,
        path: &Path,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .editors()
            .find(|e| e.read(cx).path().is_some_and(|p| p == path));
        if let Some(open) = open.cloned() {
            self.add_view(&open, pane, window, cx);
            return;
        }
        let id = DocId(self.next_doc);
        let (worker, theme) = (self.worker.clone(), self.theme);
        let vim = self.config.keymap.mode == KeymapMode::Vim;
        let auto_close = self.config.editor.auto_close;
        let mut doc = match files::open(id, path) {
            Ok(doc) => doc,
            Err(e) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.warn(format!("Cannot open {name}: {e}"), cx);
                return;
            }
        };
        self.next_doc += 1;
        self.bring_back(&mut doc, cx);
        let inline = self.config.editor.blame;
        let editor = cx.new(|cx| EditorView::new(doc, worker, vim, auto_close, theme, cx));
        editor.update(cx, |e, _| e.inline = inline);
        self.add_editor(editor, pane, window, cx);
    }

    /// Searches in the file in front, wherever the keyboard is.
    pub fn find_here(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.current().is_some_and(|i| matches!(i, Item::Editor(_)));
        match self.editor().cloned().filter(|_| front) {
            Some(editor) => editor.update(cx, |e, cx| e.open_find(replace, window, cx)),
            // A terminal may have a use for the key.
            None => cx.propagate(),
        }
    }

    fn add_editor(
        &mut self,
        editor: Entity<EditorView>,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let events = cx.subscribe_in(&editor, window, |this, editor, event, window, cx| {
            match event {
                EditorEvent::Changed => this.edited(editor, cx),
                EditorEvent::Saved => {
                    if let Some(path) = editor.read(cx).path().cloned() {
                        this.lsp_saved(&path);
                    }
                    this.refresh_git(cx);
                }
                EditorEvent::Message(m) => this.say(m.clone(), cx),
                EditorEvent::Definition => this.go_to_definition(false, cx),
                EditorEvent::Story(of) => return this.ask_story(editor, of.clone(), cx),
                EditorEvent::Commit(oid) => {
                    let path = editor.read(cx).path().cloned();
                    if let Some(id) = path.and_then(|p| this.repo_of(&p)) {
                        let commit = hefest_core::DiffTarget::Commit(oid.clone());
                        this.at_repo(id, |this| this.open_diff(commit, window, cx));
                    }
                }
                EditorEvent::WhoWrote => this.toggle_blame(cx),
                EditorEvent::Ask(ask) => this.ask_suggestions(editor, *ask, cx),
                EditorEvent::Tell(id) => return this.ask_more(editor, *id, None, cx),
                EditorEvent::Accepted(done) => {
                    this.ask_more(editor, done.id, Some(done.clone()), cx);
                }
                EditorEvent::Info(at, by_key) => return this.ask_info(editor, *at, *by_key, cx),
                EditorEvent::Save => this.save(editor, cx).detach(),
                EditorEvent::Menu(at) => {
                    let two = is_component(&editor.read(cx).doc());
                    this.open_menu(*at, editor_menu(two), cx);
                }
                EditorEvent::Close => {
                    let item = this.current().cloned();
                    this.close_items(item.into_iter().collect(), window, cx);
                }
                EditorEvent::Find(req) => this.find_in_files(req.clone(), window, cx),
            }
            this.retitle(window, cx);
            cx.notify();
        });
        self.subscriptions.push(events);
        self.add(Item::Editor(editor.clone()), pane, window, cx);
        self.edited(&editor, cx);
    }

    /// An editor's text may have changed: other views of the file, language servers and
    /// change marks follow it.
    fn edited(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let id = editor.read(cx).doc().id;
        for e in self.views(id, cx) {
            if e != *editor {
                e.update(cx, |e, cx| e.follow(cx));
            }
        }
        if let Some(path) = editor.read(cx).path().cloned() {
            self.preview_edits(&path, cx);
        }
        self.sync_lsp(cx);
        self.tune_typing(editor, cx);
        self.mark_changes(editor, cx);
    }

    /// The files with unsaved work, each by one of its views.
    pub fn unsaved(&self, cx: &App) -> Vec<Entity<EditorView>> {
        let mut seen = HashSet::new();
        let dirty = self.editors().filter(|e| e.read(cx).doc().is_dirty());
        dirty
            .filter(|e| seen.insert(e.read(cx).doc().id))
            .cloned()
            .collect()
    }

    /// All that is written and not saved.
    pub fn unsettled(&self, cx: &App) -> Unsaved {
        let mut tasks = self.ticket_views();
        tasks.retain(|v| v.read(cx).is_unsaved(cx));
        Unsaved {
            files: self.unsaved(cx),
            tasks,
        }
    }

    /// Asks about unsaved work. The task ends with whether to go on: they were saved, or
    /// the user gave them up.
    pub fn settle(
        &mut self,
        unsaved: Unsaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Unsaved { files, tasks } = unsaved;
        let question = match (files.as_slice(), tasks.as_slice()) {
            ([], []) => return Task::ready(true),
            ([one], []) => format!("Save changes to {}?", one.read(cx).doc().display_name()),
            ([], [one]) => format!("Save changes to “{}”?", one.read(cx).at.ticket.title),
            (files, []) => format!("Save changes to {} files?", files.len()),
            ([], tasks) => format!("Save changes to {} tasks?", tasks.len()),
            _ => "Save changes to files and tasks?".into(),
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &question,
            Some("Your changes will be lost if you don't save them."),
            &["Save", "Don't Save", "Cancel"],
            cx,
        );
        let docs = files.iter().map(|e| e.read(cx).doc().id).collect();
        cx.spawn(async move |this, cx| match answer.await {
            Ok(0) => {
                for e in files {
                    let save = this.update(cx, |this, cx| this.save(&e, cx));
                    let Ok(save) = save else {
                        return false;
                    };
                    if !save.await {
                        return false;
                    }
                }
                for v in tasks {
                    let save = this.update(cx, |this, cx| this.save_ticket(&v, cx));
                    let Ok(save) = save else {
                        return false;
                    };
                    if !save.await {
                        return false;
                    }
                }
                let _ = this.update(cx, |this, cx| this.keep_unsaved(false, cx));
                true
            }
            Ok(1) => {
                let _ = this.update(cx, |this, cx| this.give_up(docs, cx));
                true
            }
            _ => false,
        })
    }

    /// Closes tabs, asking first about agents that are busy, then about unsaved files.
    pub fn close_items(&mut self, items: Vec<Item>, window: &mut Window, cx: &mut Context<Self>) {
        let busy: Vec<String> = items.iter().filter_map(|i| self.busy_agent(i)).collect();
        let question = match busy.as_slice() {
            [] => return self.close_idle(items, window, cx),
            [one] => format!("Stop “{one}”?"),
            many => format!("Stop {} agents?", many.len()),
        };
        let agent = |i: &Item| match i {
            Item::Terminal(v) => self.agents.of(v).filter(|a| a.stays()).map(|a| a.id),
            _ => None,
        };
        let agents: Vec<u64> = items.iter().filter_map(agent).collect();
        let stop = items.clone();
        let mut then = vec![(
            "Stop and Close",
            Box::new(
                move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.close_idle(stop, window, cx);
                },
            ) as Then,
        )];
        if agents.len() == busy.len() {
            let leave = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                for id in agents {
                    this.leave_agent(id, window, cx);
                }
                let open: Vec<Item> = this.items().cloned().collect();
                let left = items.into_iter().filter(|i| open.contains(i));
                this.close_idle(left.collect(), window, cx);
            };
            then.push(("Leave in the Background", Box::new(leave)));
        }
        let detail = "It has not finished. Closing its tab ends its program.";
        self.ask(&question, detail, then, window, cx);
    }

    /// The name of the agent in a tab, if it is in the middle of something.
    fn busy_agent(&self, item: &Item) -> Option<String> {
        let Item::Terminal(v) = item else {
            return None;
        };
        let info = &self.agents.of(v)?.info;
        let busy = matches!(info.status, AgentStatus::Working | AgentStatus::NeedsYou);
        busy.then(|| info.name.clone())
    }

    fn close_idle(&mut self, items: Vec<Item>, window: &mut Window, cx: &mut Context<Self>) {
        // Work that stays open in another pane is not lost.
        let goes = |e: &Entity<EditorView>| {
            let views = self.views(e.read(cx).doc().id, cx);
            views.into_iter().all(|v| items.contains(&Item::Editor(v)))
        };
        let mut unsaved = self.unsettled(cx);
        unsaved.files.retain(goes);
        let goes = |v: &Entity<TicketView>| items.contains(&Item::Ticket(v.clone()));
        unsaved.tasks.retain(goes);
        let settled = self.settle(unsaved, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if settled.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    for i in &items {
                        this.remove(i, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// A tab is going: stops what works for it.
    pub fn forget(&mut self, item: &Item, cx: &mut Context<Self>) {
        match item {
            Item::Editor(e) => {
                let id = e.read(cx).doc().id;
                if self.views(id, cx).len() <= 1 {
                    self.worker.forget(id);
                    self.marks.remove(&id);
                }
            }
            Item::Terminal(v) => {
                self.end_agent(v, cx);
                self.agents.forget(v);
                self.tell_board(cx);
                // Those that are left may have more room.
                let (window, this) = (self.window, cx.weak_entity());
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| this.fit_result(window, cx))
                    });
                });
            }
            Item::Diff(_) | Item::Log(_) | Item::Board(_) | Item::Preview(_) => {}
            // Closed by hand: it does not come back by itself.
            Item::Result(_) => self.together.wish = Some(false),
            Item::Spec(v) => self.forget_spec(v, cx),
            Item::Ticket(_) => {}
            Item::Search(v) => v.update(cx, |v, _| v.search.stop()),
        }
    }
}

/// Whether a file has a template or a component on its other side.
fn is_component(doc: &hefest_editor::Document) -> bool {
    let path = doc.path.as_deref();
    match path.and_then(|p| p.extension()?.to_str()) {
        Some("html" | "htm") => true,
        Some("ts") => doc.text().to_string().contains("@Component"),
        _ => false,
    }
}
