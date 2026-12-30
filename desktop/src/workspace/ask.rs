//! Telling the user something, and asking: messages that go away, questions, menus, pickers.

use hefest_core::model::task::Task;

use super::*;

impl Workspace {
    fn toast(&mut self, text: String, bad: bool, offer: Option<Task>, cx: &mut Context<Self>) {
        if self.behind {
            // Said where it is read, and by whom.
            let text = format!("{}: {text}", self.session_name());
            let window = self.window;
            return cx.defer(move |cx| {
                let front = crate::workspace::sessions::in_window(window, cx).into_iter();
                if let Some(front) = front.filter(|v| !v.read(cx).behind).last() {
                    front.update(cx, |w, cx| w.toast(text, bad, None, cx));
                }
            });
        }
        self.next_toast += 1;
        // Longer to read, or to decide.
        let long = bad || offer.is_some();
        let id = self.next_toast;
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast {
            id,
            text,
            bad,
            offer,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        let stay = Duration::from_secs(if long { 12 } else { 6 });
        let timer = cx.background_executor().timer(stay);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Says something that takes the place of what began the same way.
    pub fn say_only(&mut self, start: &str, text: String, cx: &mut Context<Self>) {
        self.toasts.retain(|t| !t.text.starts_with(start));
        self.say(text, cx);
    }

    pub fn say(&mut self, text: String, cx: &mut Context<Self>) {
        self.toast(text, false, None, cx);
    }

    /// It is no longer so.
    pub fn unsay(&mut self, text: &str) {
        self.toasts.retain(|t| t.text != text);
    }

    /// Something went wrong, or cannot be done.
    pub fn warn(&mut self, text: String, cx: &mut Context<Self>) {
        self.toast(text, true, None, cx);
    }

    /// Says something with a button that does something about it.
    pub fn offer(&mut self, text: String, task: Task, cx: &mut Context<Self>) {
        self.toast(text, false, Some(task), cx);
    }

    pub fn ask_trust_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.folder_here(cx) {
            Some(folder) => self.ask_trust(folder, window, cx),
            None => self.say("Open a folder first".into(), cx),
        }
    }

    /// Asks whether one of the open folders may run programs of its own.
    pub fn ask_trust(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.trust_asked.insert(root.clone());
        let name = root.file_name().unwrap_or(root.as_os_str());
        #[cfg(feature = "drive")]
        if crate::drive::says_yes("Do you trust the authors?", "") {
            return self.set_trust(&root, true, cx);
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Do you trust the authors of “{}”?", name.to_string_lossy()),
            Some(
                "Checking its code, and git, run tools, settings and scripts that came with this \
                 folder. They could do anything you can. Without your trust they stay off.",
            ),
            // The first one is what the return key takes.
            &["Don’t Trust", "Trust"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(answer) = answer.await {
                let _ = this.update_in(cx, |this, _, cx| this.set_trust(&root, answer == 1, cx));
            }
        })
        .detach();
    }

    fn set_trust(&mut self, root: &Path, yes: bool, cx: &mut Context<Self>) {
        if !self.folders().iter().any(|f| f == root) {
            return;
        }
        let kept = self.trusts.say(root, yes);
        self.restart_lsp(cx);
        self.find_repo_of(root, cx);
        match kept {
            Err(e) => self.warn(format!("Only until this window closes: {e}"), cx),
            Ok(()) if yes => self.say("This folder is trusted".into(), cx),
            Ok(()) => self.say(
                "This folder’s tools stay off. “Folder: Trust” in the commands turns them on"
                    .into(),
                cx,
            ),
        }
    }

    /// Asks before something that cannot be undone.
    pub fn confirm(
        &self,
        question: &str,
        detail: &str,
        yes: &str,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Done to the repository that this is asked about.
        let of = self.asked_of();
        let then = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.answered(of, |this| then(this, window, cx));
        };
        self.ask(question, detail, vec![(yes, Box::new(then))], window, cx);
    }

    /// Asks which of these to do, or nothing.
    pub fn ask(
        &self,
        question: &str,
        detail: &str,
        mut then: Vec<(&str, Then)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The system's own dialog, which a script cannot press.
        #[cfg(feature = "drive")]
        if crate::drive::says_yes(question, detail) {
            cx.defer_in(window, then.remove(0).1);
            return;
        }
        let answers = then.iter().map(|t| t.0).chain(["Cancel"]);
        let answers: Vec<&str> = answers.collect();
        let answer = window.prompt(PromptLevel::Warning, question, Some(detail), &answers, cx);
        let mut then: Vec<Then> = then.drain(..).map(|t| t.1).collect();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(i) = answer.await
                && i < then.len()
            {
                let _ = this.update_in(cx, then.swap_remove(i));
            }
        })
        .detach();
    }

    pub fn open_picker(
        &mut self,
        placeholder: impl Into<SharedString>,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let picker = cx.new(|cx| Picker::new(placeholder, source, theme, cx));
        self.show_picker(picker, window, cx);
    }

    /// The same with the choice at `at` selected.
    pub fn open_picker_at(
        &mut self,
        at: usize,
        placeholder: impl Into<SharedString>,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let picker = cx.new(|cx| Picker::new(placeholder, source, theme, cx).at(at));
        self.show_picker(picker, window, cx);
    }

    /// Asks for a line of text, starting with `text` and `select`ing part of it.
    #[allow(clippy::too_many_arguments)]
    pub fn ask_text(
        &mut self,
        placeholder: impl Into<SharedString>,
        text: &str,
        select: std::ops::Range<usize>,
        note: &str,
        then: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let picker = cx.new(|cx| {
            Picker::new(placeholder, asked(note, then), theme, cx).with_text(text, select, cx)
        });
        self.show_picker(picker, window, cx);
    }

    /// Asks for something nobody else may read, such as a token.
    pub fn ask_secret(
        &mut self,
        placeholder: impl Into<SharedString>,
        note: &str,
        then: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let picker = cx.new(|cx| Picker::new(placeholder, asked(note, then), theme, cx).secret(cx));
        self.show_picker(picker, window, cx);
    }

    pub fn show_picker(
        &mut self,
        picker: Entity<Picker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What is chosen is done to the repository that is worked on now.
        let of = self.asked_of();
        // One picker may lead to another: focus still goes back to where it all began.
        let back = match self.picker.take() {
            Some((_, _, back)) => back,
            None => window.focused(cx),
        };
        let events = cx.subscribe_in(&picker, window, move |this, _, event, window, cx| {
            match event {
                PickerEvent::Peek(text) => return this.peek(text.clone(), cx),
                PickerEvent::Look(look) => return look(this, window, cx),
                _ => {}
            }
            this.peek(String::new(), cx);
            this.close_picker(window, cx);
            this.end_look(window, cx);
            match event {
                PickerEvent::Close | PickerEvent::Peek(_) | PickerEvent::Look(_) => {}
                PickerEvent::Run(run) => {
                    this.answered(of, |this| run(this, window, cx));
                }
                PickerEvent::Open(rel, line) => {
                    this.push_nav(cx);
                    let path = this.index.abs(rel);
                    match line {
                        Some(line) => this.open_at(&path, *line, 0, window, cx),
                        None => this.open_file(&path, window, cx),
                    }
                }
                PickerEvent::Hit(hit) => {
                    this.push_nav(cx);
                    let path = this.index.abs(&hit.rel);
                    this.open_at(&path, hit.line.saturating_sub(1), hit.col, window, cx);
                }
                PickerEvent::Find(text) => {
                    this.open_find(window, cx);
                    if !text.trim().is_empty() {
                        let input = this.search.input.clone();
                        input.update(cx, |i, cx| {
                            i.set(text.trim(), cx);
                            // To go on typing, not to start again.
                            i.select(i.text().len()..i.text().len());
                        });
                    }
                }
                PickerEvent::Text(answer, text) => {
                    this.answered(of, |this| answer(text.clone(), this, window, cx));
                }
            }
        });
        window.focus(&picker.focus_handle(cx), cx);
        self.menu = None;
        self.help = false;
        self.close_find(cx);
        self.picker = Some((picker, events, back));
        cx.notify();
    }

    /// A click on the frame would take the keyboard, which only the welcome screen has a use
    /// for. What is open keeps it.
    pub fn keep_focus(&mut self, _: &MouseDownEvent, window: &mut Window, _: &mut Context<Self>) {
        let busy = self.picker.is_some()
            || self.comment.is_some()
            || self.search.popup.is_some()
            || self.current().is_some();
        if busy && !self.help {
            window.prevent_default();
        }
    }

    /// Shift pressed twice, with nothing in between, searches everywhere.
    pub fn on_shift(
        &mut self,
        e: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = e.modifiers;
        if m.control || m.alt || m.platform || m.function {
            self.shift = None;
        } else if m.shift {
            let last = self.shift.replace(Instant::now());
            if last.is_some_and(|l| l.elapsed() < TWICE) {
                self.shift = None;
                self.search_everywhere(Tab::All, "", window, cx);
            }
        }
    }

    /// Something else was asked for: what floats over the window goes, or it would hide that.
    pub fn put_away(&mut self, cx: &mut Context<Self>) {
        self.close_find(cx);
        (self.picker, self.help) = (None, false);
    }

    pub fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, _, back)) = self.picker.take() {
            match back {
                Some(focus) => window.focus(&focus, cx),
                None => self.focus_pane(self.focused, window, cx),
            }
            cx.notify();
        }
    }

    pub fn open_menu(
        &mut self,
        at: Point<Pixels>,
        mut choices: Vec<Choice>,
        cx: &mut Context<Self>,
    ) {
        // Asked about one of several repositories: it is done to that one.
        if !self.git.is_shown() {
            let id = self.git.id();
            for choice in &mut choices {
                let run = choice.run.clone();
                choice.run = std::rc::Rc::new(move |w, window, cx| {
                    w.at_repo(id, |w| run(w, window, cx));
                });
            }
        }
        self.menu = Some((at, choices));
        cx.notify();
    }
}
