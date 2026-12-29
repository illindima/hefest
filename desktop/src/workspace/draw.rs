//! The window as it is drawn, around what `frame` puts there.

use super::*;

impl Workspace {
    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            self.close_picker(window, cx);
        } else if let Some(item) = self.current().cloned() {
            self.close_items(vec![item], window, cx);
        } else if self.main_panes() > 1 || self.focused == DOCK {
            self.close_pane(window, cx);
        } else if self.beside(cx).is_empty() {
            crate::workspace::sessions::close_window(window, cx);
        } else {
            crate::workspace::sessions::close(cx.entity(), window, cx);
        }
    }

    pub fn choose_folder(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            // With one open, more of them come to it.
            multiple: self.root.is_some(),
            prompt: Some(if self.root.is_some() { "Add" } else { "Open" }.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                for path in paths {
                    this.open(&path, window, cx);
                }
            });
        })
        .detach();
    }

    /// The strip the window is moved by.
    pub fn titlebar(&self, id: &'static str) -> Stateful<gpui::Div> {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .h(px(self.theme.size.bar))
            .on_click(|e, window, _| {
                if e.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
    }

    fn draw_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        crate::base::ui::MENU.store(self.menu.is_some(), Ordering::Relaxed);
        let t = self.theme;
        let (at, choices) = self.menu.as_ref()?;
        let list = popup(t)
            .p_1()
            .min_w(px(200.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(choices.iter().enumerate().map(|(i, c)| {
                let run = c.run.clone();
                let two = c.on.is_some() && !c.detail.is_empty();
                let row = div()
                    .id(i)
                    .debug_selector(|| format!("menu-{i}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(t.size.row + if two { t.size.line } else { 0. }))
                    .pl_1p5()
                    .pr_2()
                    .rounded_md()
                    .hover(|d| d.bg(t.active))
                    .child(icon(c.icon, t.dim))
                    .child(div().flex_1().child(c.title.clone()).when(two, |d| {
                        let about = div().text_size(px(t.size.small)).text_color(t.dim);
                        d.child(about.child(c.detail.clone()))
                    }))
                    .child(div().text_color(t.dim).child(c.hint.clone()))
                    .when_some(c.on, |d, on| {
                        // Its place is kept, so that nothing beside it moves.
                        let mark = if on {
                            t.text
                        } else {
                            gpui::transparent_black()
                        };
                        d.child(icon("check", mark))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        run(this, window, cx);
                        cx.notify();
                    }));
                let line = c.apart && i > 0;
                div()
                    .when(line, |d| d.mt_1().pt_1().border_t_1().border_color(t.line))
                    .child(row)
            }));
        let place = anchored().position(*at).snap_to_window_with_margin(px(8.));
        Some(deferred(place.child(list)).with_priority(2))
    }

    fn draw_toasts(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        // Below a search in the file, not over it.
        let bars = self.editors().map(|e| e.read(cx).bar_high());
        let search = bars.fold(0., f32::max);
        div()
            .absolute()
            .right_3()
            // Not at the bottom: there are the buttons one answers and talks to agents with. Nor
            // over the tabs and buttons of a pane.
            .top(px(t.size.bar
                + self.above_panes()
                + 2. * t.size.head
                + 8.
                + search))
            .flex()
            .flex_col()
            .items_end()
            .gap_2()
            .children(self.toasts.iter().filter(|t| !t.brief()).map(|toast| {
                let id = toast.id;
                popup(t)
                    .id(("toast", id))
                    .flex()
                    .items_start()
                    .gap_2()
                    .max_w(px(440.))
                    .px_3()
                    .py_2()
                    .when(toast.bad, |d| {
                        d.child(icon("warning", t.modified).mt(px(1.)))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_2()
                            .child(toast.text.clone())
                            .children(toast.offer.clone().map(|task| {
                                let label = format!("Run “{}”", task.command);
                                button(("toast-run", id), label, false, t).on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.toasts.retain(|t| t.id != id);
                                        this.run_task(task.clone(), window, cx);
                                    },
                                ))
                            })),
                    )
                    .child(icon("close-small", t.dim).mt(px(2.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toasts.retain(|t| t.id != id);
                        cx.notify();
                    }))
            }))
    }

    /// A short word about what was just done, in the line at the bottom: over nothing.
    fn draw_said(&self, said: &Toast, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (t, id) = (self.theme, said.id);
        div()
            .id(("said", id))
            .debug_selector(|| "said".into())
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .max_w(gpui::relative(0.6))
            .px_1p5()
            .text_color(t.text)
            .child(icon("check", t.accent))
            .child(div().min_w_0().truncate().child(said.text.clone()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toasts.retain(|t| t.id != id);
                cx.notify();
            }))
    }

    pub fn draw_status(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        // Only an editor in front has a line and a column.
        let front = matches!(self.current(), Some(Item::Editor(_)));
        let editor = self.editor().filter(|_| front);
        let place = editor.map(|e| {
            let e = e.read(cx);
            let (line, col) = e.place();
            let mut parts = vec![format!("Ln {}, Col {}", line + 1, col + 1)];
            if e.ed.selection.len() > 1 {
                parts.push(format!("{} cursors", e.ed.selection.len()));
            }
            if let Some(vim) = &e.ed.vim {
                parts.push(vim.mode_label().to_string());
            }
            parts.push(e.doc().lang.map_or("Plain text", |l| l.name()).to_string());
            parts
        });
        let item = |id: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .h(px(t.size.row - 4.))
                .px_1p5()
                .rounded(px(4.))
                .hover(|d| d.bg(t.hover))
        };
        let (errors, warnings) = self.problem_counts();
        let small = |name, color| icon(name, color);
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(px(t.size.row))
            .px_3()
            .text_size(px(t.size.small))
            .text_color(t.dim)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .overflow_hidden()
                    .children(self.draw_path(cx)),
            )
            .children(match self.toasts.iter().rev().find(|t| t.brief()) {
                Some(said) => vec![self.draw_said(said, cx).into_any_element()],
                None => self
                    .draw_notes(cx)
                    .map(|d| d.into_any_element())
                    .into_iter()
                    .collect(),
            })
            .children(
                self.git
                    .iter()
                    .find_map(|(id, g)| Some((id, g.busy.clone()?)))
                    .map(|(of, b)| {
                        item("busy")
                            .max_w(px(360.))
                            .tooltip(tip("Click to stop", "", t))
                            .child(small("refresh", t.ember))
                            .child(div().truncate().child(b))
                            .on_click(cx.listener(move |this, _, _, _| {
                                this.at_repo(of, |this| this.git.stop());
                            }))
                    }),
            )
            .when(errors + warnings > 0, |d| {
                d.child(
                    item("problems")
                        .tooltip(tip("Problems", "⇧⌘M", t))
                        .child(small("error", if errors > 0 { t.removed } else { t.dim }))
                        .child(errors.to_string())
                        .child(small(
                            "warning",
                            if warnings > 0 { t.modified } else { t.dim },
                        ))
                        .child(warnings.to_string())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pick_problem(&ShowProblems, window, cx);
                        })),
                )
            })
            .children(
                place
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .flat_map(|(i, p)| {
                        let line = (i == 0 && self.roomy()).then(|| divider(t));
                        [line, Some(div().flex_none().px_1p5().child(p))]
                    })
                    .flatten(),
            )
    }

    /// Over an agent whose program ended.
    pub fn draw_ended(
        &self,
        agent: &crate::agents::Agent,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let id = agent.id;
        let item = Item::Terminal(agent.view.clone());
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_3()
            .flex()
            .justify_center()
            .child(
                popup(t)
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_2()
                    .py_2()
                    .child(format!("{} has ended", agent.info.name))
                    .child(button("again", "Continue", true, t).on_click(
                        cx.listener(move |this, _, window, cx| this.restart_agent(id, window, cx)),
                    ))
                    .child(button("close", "Close", false, t).on_click(
                        cx.listener(move |this, _, window, cx| this.remove(&item, window, cx)),
                    )),
            )
    }
}

/// An editor's right-click menu. A template and its component lead to each other.
pub fn editor_menu(component: bool) -> Vec<Choice> {
    pub fn act(
        a: impl gpui::Action,
    ) -> impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) {
        move |_, window, cx| window.dispatch_action(a.boxed_clone(), cx)
    }
    let mut all = vec![
        Choice::new("cut", "Cut", act(Cut)).hint("⌘X"),
        Choice::new("copy", "Copy", act(Copy)).hint("⌘C"),
        Choice::new("file", "Paste", act(Paste)).hint("⌘V"),
        Choice::new("right", "Go to definition", act(GoToDefinition))
            .hint("F12")
            .apart(),
        Choice::new("eye", "Peek at the definition", act(PeekDefinition)).hint("⌥F12"),
    ];
    if component {
        let name = "Go to the template or component";
        all.push(Choice::new("layout", name, act(GoToOtherSide)).hint("⌘F12"));
    }
    all.extend([
        Choice::new("search", "Find uses", act(FindUsages)).hint("⇧F12"),
        Choice::new("note", "What is this", act(ShowInfo)).hint("F1"),
        Choice::new("agent", "Send to an agent", act(SendToAgent))
            .hint("⌘L")
            .apart(),
        Choice::new("comment", "Comment for an agent…", act(CommentForAgent)).hint("⌥⌘L"),
        Choice::new("brain", "Note from selection", act(NoteFromSelection)),
        Choice::new("history", "Who changed this line", act(LineStory)).apart(),
        Choice::new("user", "Who wrote each line", act(Blame)),
        Choice::new("edit", "Format the file", act(FormatFile))
            .hint("⇧⌥F")
            .apart(),
    ]);
    all
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit(window.viewport_size());
        let t = self.theme;
        let this = cx.entity();
        macro_rules! on {
            ($d:expr, $($action:ident => |$this:ident, $w:ident, $c:ident| $body:expr;)*) => {
                $d$(.on_action(cx.listener(|$this: &mut Self, _: &$action, $w, $c| {
                    $this.tried(stringify!($action));
                    $body;
                })))*
            };
        }
        let root = div()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.window)
            .font_family(".SystemUIFont")
            .text_size(px(t.size.text))
            .text_color(t.text)
            .capture_any_mouse_down(|e, _, _| crate::base::ui::pressed(e.position))
            .on_mouse_move(|e, _, _| _ = crate::base::ui::rests(e.position))
            .on_action(cx.listener(Self::choose_folder))
            .on_action(cx.listener(Self::quick_open))
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::choose_shell))
            .on_action(cx.listener(Self::pick_problem))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::toggle_dock))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                let _ = this;
                crate::workspace::sessions::close_window(window, cx);
            }))
            .on_action(cx.listener(|this, to: &GoToSession, _, cx| this.go_to_session(to.0, cx)))
            .on_action(cx.listener(|this, tab: &SelectTab, window, cx| {
                this.select_tab(tab.0, window, cx);
            }))
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen());
        let root = on!(root,
            Save => |this, _w, cx| if let Some(e) = this.editor().cloned() {
                this.save(&e, cx).detach();
            };
            NewFile => |this, w, cx| this.new_file("", w, cx);
            OpenRecent => |this, w, cx| this.pick_recent(w, cx);
            Settings => |this, w, cx| this.open_settings(w, cx);
            ZoomIn => |this, w, cx| this.zoom_by(Some(true), w, cx);
            ZoomOut => |this, w, cx| this.zoom_by(Some(false), w, cx);
            ZoomReset => |this, w, cx| this.zoom_by(None, w, cx);
            EditorZoomIn => |this, w, cx| this.zoom_editor(Some(true), w, cx);
            EditorZoomOut => |this, w, cx| this.zoom_editor(Some(false), w, cx);
            AwakeOff => |this, _w, cx| this.set_awake(AwakeWhen::Off, cx);
            AwakeAgents => |this, _w, cx| this.set_awake(AwakeWhen::Agents, cx);
            AwakeOpen => |this, _w, cx| this.set_awake(AwakeWhen::Open, cx);
            AwakeScreen => |this, _w, cx| this.toggle_awake_screen(cx);
            ReportProblem => |this, w, cx| this.report(w, cx);
            CheckForUpdates => |this, w, cx| this.check_for_updates(w, cx);
            Uninstall => |this, w, cx| this.ask_uninstall(w, cx);
            ToggleSidebar => |this, w, cx| {
                if this.side_shown() {
                    this.hide_sidebar(w, cx);
                } else {
                    let section = this.section;
                    this.show_section(section, w, cx);
                }
            };
            ShowFiles => |this, w, cx| this.show_section(Section::Files, w, cx);
            ShowSearch => |this, w, cx| this.show_results(w, cx);
            FindInFiles => |this, w, cx| this.open_find(w, cx);
            SearchInTab => |this, w, cx| this.open_search_tab(w, cx);
            SearchEverywhere => |this, w, cx| this.search_everywhere(Tab::All, "", w, cx);
            ShowHelp => |this, w, cx| this.show_help(w, cx);
            ShowGit => |this, w, cx| this.show_section(Section::Git, w, cx);
            ShowAgents => |this, w, cx| this.show_section(Section::Agents, w, cx);
            NextAgent => |this, w, cx| this.show_waiting(w, cx);
            ShowResult => |this, w, cx| this.open_result(w, cx);
            TestResult => |this, w, cx| this.test_result(w, cx);
            WriteToAll => |this, w, cx| this.write_to_all(w, cx);
            NewSpec => |this, w, cx| this.new_spec(w, cx);
            OpenSpec => |this, _w, cx| this.pick_spec(cx);
            CommentOnSpec => |this, w, cx| this.comment_on_spec(w, cx);
            GoOnWithSpec => |this, w, cx| this.go_on_with_spec(w, cx);
            PastConversations => |this, w, cx| this.pick_past(w, cx);
            ShowTasks => |this, w, cx| this.show_section(Section::Tasks, w, cx);
            NewTask => |this, w, cx| this.new_ticket(None, w, cx);
            ConnectTracker => |this, w, cx| this.connect_tracker(w, cx);
            ShowBrain => |this, w, cx| this.show_section(Section::Brain, w, cx);
            NewTerminal => |this, w, cx| this.new_terminal(w, cx);
            NextTab => |this, w, cx| this.step(1, w, cx);
            PreviousTab => |this, w, cx| this.step(-1, w, cx);
            SplitRight => |this, w, cx| this.split(Axis::Horizontal, w, cx);
            SplitDown => |this, w, cx| this.split(Axis::Vertical, w, cx);
            ClosePane => |this, w, cx| this.close_pane(w, cx);
            TogglePreview => |this, w, cx| this.toggle_preview(w, cx);
            ArrangePanes => |this, w, cx| this.toggle_arrange(w, cx);
            NewSession => |this, w, cx| this.new_session(w, cx);
            SwitchSession => |this, w, cx| {
                let all = this.session_choices(cx);
                this.open_picker("Go to a session", Source::Choices(all), w, cx);
            };
            RenameSession => |this, w, cx| this.rename_session(w, cx);
            CloseSession => |this, w, cx| this.close_session(w, cx);
            SwitchLayout => |this, w, cx| this.set_layout(this.config.desktop.layout.other(), w, cx);
            ChooseTheme => |this, w, cx| this.pick_theme(w, cx);
            EvenPanes => |this, _w, cx| { this.tree.even_out(); cx.notify() };
            ZoomPane => |this, _w, cx| { this.zoomed = !this.zoomed; cx.notify() };
            FocusLeft => |this, w, cx| this.focus_dir(Dir::Left, w, cx);
            FocusRight => |this, w, cx| this.focus_dir(Dir::Right, w, cx);
            FocusUp => |this, w, cx| this.focus_dir(Dir::Up, w, cx);
            FocusDown => |this, w, cx| this.focus_dir(Dir::Down, w, cx);
            MoveLeft => |this, _w, cx| this.move_dir(Dir::Left, cx);
            MoveRight => |this, _w, cx| this.move_dir(Dir::Right, cx);
            MoveUp => |this, _w, cx| this.move_dir(Dir::Up, cx);
            MoveDown => |this, _w, cx| this.move_dir(Dir::Down, cx);
            GoBack => |this, w, cx| this.navigate(true, w, cx);
            GoForward => |this, w, cx| this.navigate(false, w, cx);
            GoToDefinition => |this, _w, cx| this.go_to_definition(false, cx);
            PeekDefinition => |this, _w, cx| this.go_to_definition(true, cx);
            GoToOtherSide => |this, _w, cx| this.go_to_other_side(cx);
            Find => |this, w, cx| this.find_here(false, w, cx);
            Replace => |this, w, cx| this.find_here(true, w, cx);
            RunProject => |this, w, cx| this.find_tasks(What::Run, w, cx);
            TestProject => |this, w, cx| this.find_tasks(What::Test, w, cx);
            BuildProject => |this, w, cx| this.find_tasks(What::Build, w, cx);
            FormatFile => |this, _w, cx| this.rewrite_file(false, cx);
            RestartServers => |this, _w, cx| {
                this.restart_lsp(cx);
                this.say("The language servers start again".into(), cx);
            };
            FixFile => |this, _w, cx| this.rewrite_file(true, cx);
            FindUsages => |this, w, cx| this.find_usages(w, cx);
            NewClaude => |this, w, cx| this.new_agent("claude", w, cx);
            NewCopilot => |this, w, cx| this.new_agent("copilot", w, cx);
            NewCodex => |this, w, cx| this.new_agent("codex", w, cx);
            NewKiro => |this, w, cx| this.new_agent("kiro", w, cx);
            AllowAgent => |this, w, cx| this.answer_here(hefest_agents::Answer::Allow, w, cx);
            DenyAgent => |this, w, cx| this.answer_here(hefest_agents::Answer::Deny, w, cx);
            AgentTests => |this, w, cx| this.ask_tests(w, cx);
            KiroReports => |this, _w, cx| this.let_kiro_report(cx);
            ChooseAgent => |this, w, cx| this.pick_agent(w, cx);
            TalkToAgent => |this, w, cx| this.talk(Kind::Dictate, w, cx);
            CallAgent => |this, w, cx| this.talk(Kind::Call, w, cx);
            SendToAgent => |this, w, cx| this.attach(w, cx);
            CommentForAgent => |this, w, cx| this.comment_here(w, cx);
            CreateBrain => |this, _w, cx| this.create_brain(cx);
            NewNote => |this, w, cx| this.ask_note(w, cx);
            NoteFromSelection => |this, w, cx| this.note_from_selection(w, cx);
            CopyBrainContext => |this, _w, cx| this.copy_context(cx);
            Commit => |this, w, cx| this.commit(w, cx);
            WriteMessage => |this, w, cx| this.write_message(w, cx);
            Amend => |this, w, cx| this.start_amend(w, cx);
            StageAll => |this, _w, cx| this.stage_all(true, cx);
            UnstageAll => |this, _w, cx| this.stage_all(false, cx);
            Fetch => |this, _w, cx| this.network("Fetch", cx);
            Pull => |this, _w, cx| this.network("Pull", cx);
            Push => |this, _w, cx| this.network("Push", cx);
            Branches => |this, w, cx| this.pick_branch(w, cx);
            NewBranch => |this, w, cx| this.new_branch(w, cx);
            DeleteBranch => |this, w, cx| this.delete_branch(w, cx);
            Stash => |this, w, cx| this.stash(w, cx);
            Stashes => |this, w, cx| this.pick_stash(w, cx);
            Worktrees => |this, w, cx| this.show_section(Section::Trees, w, cx);
            OpenBoard => |this, w, cx| this.open_board(w, cx);
            History => |this, w, cx| this.open_history(w, cx);
            CloneRepo => |this, w, cx| this.clone_repo(w, cx);
            RefreshGit => |this, _w, cx| this.refresh_git(cx);
            Blame => |this, _w, cx| this.toggle_blame(cx);
            TrustFolder => |this, w, cx| this.ask_trust_here(w, cx);
            AddFolder => |this, w, cx| this.choose_more(w, cx);
            RemoveFolder => |this, w, cx| this.pick_removal(w, cx);
            OpenSetup => |this, w, cx| this.open_setup(true, w, cx);
            CreateSetup => |this, w, cx| this.create_setup(w, cx);
        );
        // A key puts an open menu away.
        root.capture_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
            this.shift = None;
            // Wherever the keyboard is: a click beside its fields takes it from them.
            if this.reporting.is_some() && e.keystroke.key == "escape" {
                cx.stop_propagation();
                return this.drop_report(window, cx);
            }
            if this.menu.take().is_some() | this.arranging.take().is_some() {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                }
                cx.notify();
            }
        }))
        .on_any_mouse_down(cx.listener(Self::keep_focus))
        .on_key_down(cx.listener(Self::welcome_key))
        .on_modifiers_changed(cx.listener(Self::on_shift))
        .on_mouse_move(cx.listener(|this, e, _, cx| this.drag_edge(e, cx)))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.let_go(cx);
                if this.dragging.take().is_some() {
                    cx.notify();
                }
            }),
        )
        // Outside the window, too: nothing may go on listening because of that.
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.let_go(cx)),
        )
        .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
            for path in dropped.paths() {
                this.open(path, window, cx);
            }
        }))
        .child(self.draw_frame(window, cx))
        .child(self.draw_toasts(cx))
        .children(self.picker.as_ref().map(|(picker, ..)| {
            div()
                .absolute()
                .top(px(64.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(picker.clone())
        }))
        .children(self.draw_find(window, cx))
        .children(self.draw_help(window, cx))
        .children(self.draw_comment(window, cx))
        .children(self.draw_arrange(cx))
        .children(self.draw_report(window, cx))
        .children(self.draw_peek(window, cx))
        .children(self.draw_menu(cx))
        .child(
            // Before anything under the pointer scrolls.
            gpui::canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    window.on_mouse_event(move |e: &gpui::ScrollEvent, phase, window, cx| {
                        if phase == gpui::DispatchPhase::Capture {
                            this.update(cx, |w, cx| w.wheel_zoom(e, window, cx));
                        }
                    });
                },
            )
            .absolute()
            .size_0(),
        )
    }
}
