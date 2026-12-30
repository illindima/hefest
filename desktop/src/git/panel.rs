//! The panel with the changes and the message.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, ListAlignment, ListState, MouseButton, MouseDownEvent, Window, div,
    prelude::*, px, uniform_list,
};
use hefest_core::DiffTarget;
use hefest_core::model::git::{Change, Operation, Taken};
use hefest_git::Repo;

use super::commit::first_resolve;
use super::merge::goes_on;
use super::*;
use crate::base::input::field;
use crate::base::sizes::{EDGE, INSET, ROUND};
use crate::base::ui::{
    bare_button, button, empty, icon, icon_button, icon_label, lines_changed, panel_head,
    row_button, section_head, tip, tool_button,
};
use crate::panes::Item;
use crate::workspace::Workspace;
use crate::workspace::picker::Choice;

impl Workspace {
    fn open_change(&mut self, part: Part, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.to_string();
        let target = match part {
            Part::Conflicts => DiffTarget::Conflicts(path),
            _ => DiffTarget::File {
                path,
                staged: part == Part::Staged,
            },
        };
        self.open_diff(target, window, cx);
    }

    fn change_menu(&self, part: Part, path: &str) -> Vec<Choice> {
        let [moved, gone, opened] = std::array::from_fn(|_| path.to_string());
        let mut menu = Vec::new();
        if part == Part::Conflicts {
            return self.conflict_menu(path);
        }
        if part == Part::Staged {
            menu.push(Choice::new("minus", "Unstage", move |w, _, cx| {
                let path = moved.clone();
                w.git_op(String::new(), move |r| r.unstage(&[&path]), cx);
            }));
        } else {
            menu.push(Choice::new("plus", "Stage", move |w, _, cx| {
                let path = moved.clone();
                w.git_op(String::new(), move |r| r.stage(&[&path]), cx);
            }));
        }
        let status = self.git.status.as_ref();
        let merging = status.and_then(|s| s.merging.as_ref());
        if merging.is_some_and(|m| m.is_resolved(path)) {
            let path = path.to_string();
            let back = move |w: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                w.unresolve(path.clone(), cx);
            };
            menu.push(Choice::new("undo", "Bring the conflicts back", back));
        }
        menu.push(Choice::new(
            "edit",
            "Open the file",
            move |w, window, cx| {
                if let Some(repo) = &w.git.repo {
                    let path = repo.abs(&opened);
                    w.open_file(&path, window, cx);
                }
            },
        ));
        if let Some(repo) = &self.git.repo {
            menu.extend(self.path_menu(&repo.abs(path)));
        }
        if part == Part::Changes {
            menu.push(Choice::new(
                "undo",
                "Discard changes…",
                move |w, window, cx| {
                    w.discard(vec![gone.clone()], window, cx);
                },
            ));
        }
        menu
    }

    fn conflict_menu(&self, path: &str) -> Vec<Choice> {
        let (Some(repo), Some(status)) = (&self.git.repo, &self.git.status) else {
            return Vec::new();
        };
        let (Some(names), Some(clash)) = (&status.merging, status.clash(path)) else {
            return Vec::new();
        };
        let [shown, asked] = std::array::from_fn(|_| path.to_string());
        let mut menu = vec![Choice::new("branch", "Resolve…", move |w, window, cx| {
            w.open_diff(DiffTarget::Conflicts(shown.clone()), window, cx);
        })];
        for (side, image) in [(Taken::Ours, "left"), (Taken::Theirs, "right")] {
            let label = match clash.has(side) {
                true => format!("Take it from {}", names.name(side)),
                false => format!("Delete it, as {} did", names.name(side)),
            };
            let path = path.to_string();
            menu.push(Choice::new(image, label, move |w, _, cx| {
                w.git.decided.remove(&path);
                let path = path.clone();
                w.git_op(String::new(), move |r| r.take(&path, side), cx);
            }));
        }
        menu.push(Choice::new(
            "agent",
            "Ask an agent",
            move |w, window, cx| {
                w.ask_to_resolve(vec![asked.clone()], window, cx);
            },
        ));
        let abs = repo.abs(path);
        let file = abs.clone();
        let open = Choice::new("edit", "Open the file", move |w, window, cx| {
            w.open_file(&file, window, cx);
        });
        menu.push(open.apart());
        menu.extend(self.path_menu(&abs));
        menu
    }

    /// `id`: the repository it is of.
    fn change_row(&self, i: usize, row: &Row, id: u64, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let line = div()
            .id(i)
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(t.size.row))
            .w_full()
            .rounded_md();
        let line =
            match row {
                Row::Gap => {
                    let line = div().w_full().h(px(1.)).bg(t.line);
                    return div()
                        .flex()
                        .items_center()
                        .w_full()
                        .h(px(t.size.row))
                        .px(px(EDGE))
                        .child(line)
                        .into_any_element();
                }
                Row::NoneStaged => line
                    .pl(px(INSET))
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child("Nothing yet: + puts a file in"),
                Row::Head(part, n) => {
                    let part = *part;
                    let name = match part {
                        Part::Conflicts => "In conflict",
                        Part::Staged => "Staged for the commit",
                        Part::Changes => "Not staged",
                    };
                    // In words, and always there: what one looks for first.
                    let all = |label: &'static str, stage: bool, cx: &mut Context<Self>| {
                        bare_button("all", t)
                            .w_auto()
                            .h(px(t.size.row_button))
                            .px_1p5()
                            .text_size(px(t.size.small))
                            .text_color(t.dim)
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.at_repo(id, |this| this.stage_all(stage, cx));
                            }))
                    };
                    line.pl(px(INSET))
                        .pr_1()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(t.size.small))
                                .text_color(t.dim)
                                .child(n.to_string()),
                        )
                        .when(part == Part::Staged && *n > 0, |d| {
                            d.child(all("Unstage all", false, cx))
                        })
                        .when(part == Part::Changes, |d| {
                            d.child(
                                row_button("none", "undo-small", t)
                                    .tooltip(tip("Discard all…", "", t))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let Some(g) = this.git_of(id) else { return };
                                        let files = g.rows().into_iter();
                                        let files = files.filter_map(|r| match r {
                                            Row::File(Part::Changes, path, _) => Some(path),
                                            _ => None,
                                        });
                                        let files = files.collect();
                                        this.at_repo(id, |this| this.discard(files, window, cx));
                                    })),
                            )
                            .child(all("Stage all", true, cx))
                        })
                }
                Row::File(part, path, change) => {
                    let part = *part;
                    let in_front = match self.current() {
                        Some(Item::Diff(d)) if d.read(cx).repo != id => false,
                        Some(Item::Diff(d)) => match &d.read(cx).target {
                            DiffTarget::File { path: p, staged } => {
                                p == path && *staged == (part == Part::Staged)
                            }
                            DiffTarget::Conflicts(p) => p == path && part == Part::Conflicts,
                            DiffTarget::Commit(_) | DiffTarget::Tree(_) => false,
                        },
                        _ => false,
                    };
                    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
                    let color = if part == Part::Conflicts {
                        t.removed
                    } else {
                        t.change(change)
                    };
                    let name = name.to_string();
                    let [shown, menu, moved, gone] = std::array::from_fn(|_| path.clone());
                    let git = self.git_of(id);
                    let status = git.and_then(|g| g.status.as_ref());
                    let merging = status.and_then(|s| s.merging.as_ref());
                    let clash = merging.zip(status.and_then(|s| s.clash(path)));
                    let resolved =
                        part == Part::Staged && merging.is_some_and(|m| m.is_resolved(path));
                    let lines = git.and_then(|g| g.counts.of(path, part == Part::Staged));
                    let letter = if part == Part::Conflicts {
                        '!'
                    } else {
                        change.letter()
                    };
                    line.pl(px(INSET))
                        .pr_1()
                        .when(in_front, |d| d.bg(t.active))
                        .hover(|d| d.bg(t.hover))
                        .child(
                            div()
                                .flex_none()
                                .w(px(12.))
                                .text_size(px(t.size.small))
                                .text_color(color)
                                .child(letter.to_string()),
                        )
                        .child(
                            div()
                                // Only as much as is left beside what is on the right.
                                .flex_initial()
                                .min_w_0()
                                .truncate()
                                .when(*change == Change::Deleted, |d| d.line_through())
                                .child(name.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(t.size.small))
                                .text_color(t.dim)
                                .child(dir.to_string()),
                        )
                        .children(clash.map(|(m, c)| {
                            div()
                                .flex_none()
                                .max_w(px(150.))
                                .truncate()
                                .pr_1()
                                .text_size(px(t.size.small))
                                .text_color(t.modified)
                                .child(c.says(m))
                        }))
                        .when(resolved, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_size(px(t.size.small))
                                    .text_color(t.added)
                                    .child("resolved"),
                            )
                        })
                        .children(lines.filter(|l| !resolved && *l != (0, 0)).map(
                            |(added, removed)| lines_changed(added as usize, removed as usize, t),
                        ))
                        .when(part == Part::Changes, |d| {
                            d.child(
                                row_button("discard", "undo-small", t)
                                    // Close to the one that stages: the two are a pair.
                                    .mr(px(-4.))
                                    .debug_selector(|| format!("discard-{name}"))
                                    .tooltip(tip("Discard…", "", t))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        let gone = vec![gone.clone()];
                                        this.at_repo(id, |this| this.discard(gone, window, cx));
                                    })),
                            )
                        })
                        .when(part != Part::Conflicts, |d| {
                            let staged = part == Part::Staged;
                            let (image, what) = if staged {
                                ("minus-small", "Unstage")
                            } else {
                                ("plus-small", "Stage")
                            };
                            d.child(
                                row_button("stage", image, t)
                                    .debug_selector(|| format!("stage-{name}"))
                                    .tooltip(tip(what, "", t))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let path = moved.clone();
                                        let op = move |r: &Repo| {
                                            if staged {
                                                r.unstage(&[&path])
                                            } else {
                                                r.stage(&[&path])
                                            }
                                        };
                                        this.at_repo(id, |this| this.git_op(String::new(), op, cx));
                                    })),
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.at_repo(id, |this| this.open_change(part, &shown, window, cx));
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                this.at_repo(id, |this| {
                                    let choices = this.change_menu(part, &menu);
                                    this.open_menu(e.position, choices, cx);
                                });
                            }),
                        )
                }
            };
        div().w_full().px_2().child(line).into_any_element()
    }

    fn git_menu(&self) -> Vec<Choice> {
        vec![
            Choice::new("refresh", "Fetch", |w, _, cx| w.network("Fetch", cx)),
            Choice::new("history", "History", |w, window, cx| {
                w.open_history(window, cx)
            }),
            Choice::new("edit", "Change the last commit", |w, window, cx| {
                w.start_amend(window, cx);
            }),
            Choice::new("branch", "New branch…", |w, window, cx| {
                w.new_branch(window, cx)
            })
            .apart(),
            Choice::new("trash", "Delete a branch…", |w, window, cx| {
                w.delete_branch(window, cx);
            }),
            Choice::new("down", "Stash all changes…", |w, window, cx| {
                w.stash(window, cx)
            })
            .apart(),
            Choice::new("up", "Stashes…", |w, window, cx| w.pick_stash(window, cx)),
            Choice::new("trees", "Worktrees", |w, window, cx| {
                w.open_board(window, cx)
            })
            .hint("⌥⌘W")
            .apart(),
        ]
    }

    /// Every repository that is open, one below the other: nobody switches between them.
    pub fn draw_git(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let whole = div().flex().flex_col().flex_1().min_h_0();
        if self.repos().count() > 1 {
            return whole.child(self.draw_all_head(cx)).child(self.draw_all(cx));
        }
        let (id, g) = (self.git.shown_id(), &*self.git);
        let Some(status) = &g.status else {
            let text = if g.repo.is_some() {
                "Reading the repository…"
            } else {
                "This folder is not a git repository."
            };
            let whole = whole.child(panel_head("Changes", t));
            return whole.child(empty(text, t));
        };
        let rows = Arc::new(g.rows());
        let clean = rows.is_empty();
        whole
            .child(panel_head("Changes", t).children(self.repo_buttons(id, cx)))
            .children(self.merge_card(id, status, cx))
            .when(goes_on(status).is_none(), |d| {
                d.child(self.draw_message(id, g, window, cx).px(px(EDGE)).pb_3())
            })
            .when(clean, |d| {
                d.child(empty("Nothing has changed since the last commit.", t))
            })
            .child(
                uniform_list(
                    "changes",
                    rows.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .map(|i| this.change_row(i, &rows[i], id, cx))
                            .collect()
                    }),
                )
                .flex_1()
                .pb_2(),
            )
    }

    fn git_of(&self, id: u64) -> Option<&Git> {
        self.git.iter().find(|(i, _)| *i == id).map(|(_, g)| g)
    }

    /// Fetching, pulling, pushing, and what else there is for one repository.
    fn repo_buttons(&self, id: u64, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let network = |name: &'static str, image, what: &'static str| {
            tool_button(name, image, t)
                .tooltip(tip(what, "", t))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.at_repo(id, |this| this.network(what, cx));
                }))
                .into_any_element()
        };
        let more = tool_button("more-git", "more", t)
            .tooltip(tip("More", "", t))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                let menu = this.git_menu();
                this.at_repo(id, |this| this.open_menu(e.position(), menu, cx));
            }));
        vec![
            network("pull", "pull", "Pull"),
            network("push", "push", "Push"),
            more.into_any_element(),
        ]
    }

    /// The message, and the buttons to commit with it.
    fn draw_message(&self, id: u64, g: &Git, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let status = g.status.as_ref();
        let clean = status.is_none_or(|s| s.entries.is_empty());
        let staged = status.map_or(0, |s| s.staged().count());
        let conflicts = status.map_or(0, |s| s.conflicts().count());
        let merges = status.is_some_and(|s| s.operation == Some(Operation::Merge));
        let files = |n: usize| if n == 1 { "file" } else { "files" };
        let writing = g.writing.is_some();
        let label = match (g.committing, g.amend, staged) {
            (true, ..) => "Committing…".to_string(),
            _ if conflicts > 0 => first_resolve(conflicts),
            _ if writing => "An agent is writing…".into(),
            (_, true, _) => "Change the last commit".into(),
            _ if merges => "Finish the merge".into(),
            (_, _, 0) => match status.map_or(0, |s| s.entries.len()) {
                0 => "Commit".into(),
                1 => "Commit the change".into(),
                n => format!("Commit all {n} files"),
            },
            (_, _, n) => format!("Commit {n} staged {}", files(n)),
        };
        let written = !g.message.read(cx).text().trim().is_empty();
        let ready = written && conflicts == 0 && (g.amend || merges || !clean);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .child(field(&g.message, window, t, cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("commit", label, ready, t)
                            .flex_1()
                            .when(!ready, |d| d.text_color(t.dim))
                            .tooltip(tip("Commit", "⌘↩ in the message", t))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.at_repo(id, |this| this.commit(window, cx));
                            })),
                    )
                    .when(conflicts == 0 && (g.amend || !clean), |d| {
                        let (image, what) = if writing {
                            ("close", "Stop writing")
                        } else {
                            ("agent", "Have an agent write the message")
                        };
                        d.child(
                            icon_button("write-message", image, t)
                                .tooltip(tip(what, "", t))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.at_repo(id, |this| this.write_message(window, cx));
                                })),
                        )
                    })
                    .when(g.amend, |d| {
                        d.child(
                            icon_button("no-amend", "close", t)
                                .tooltip(tip("Make a new commit instead", "", t))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.at_repo(id, |this| {
                                        this.stop_writing(cx);
                                        this.git.amend = false;
                                        this.git.message.update(cx, |i, cx| i.set("", cx));
                                    });
                                })),
                        )
                    }),
            )
    }

    /// What is being put together, how far that is, and what to do about it.
    fn merge_card(&self, id: u64, status: &Status, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.theme;
        let names = status.merging.as_ref()?;
        let op = status.operation;
        let steps = goes_on(status);
        let (done, all) = status.resolved();
        let left = all - done;
        let color = if left > 0 { t.modified } else { t.added };
        let busy = self.git_of(id).is_some_and(|g| g.committing);
        let says = match (left, all) {
            (_, 0) => "Nothing is in conflict".to_string(),
            (0, _) => "Every conflict is resolved".into(),
            (_, 1) => "1 file is in conflict".into(),
            _ => format!("{done} of {all} files resolved"),
        };
        let step = names.step.map(|(n, of)| format!("Commit {n} of {of}"));
        let act = |b: gpui::Stateful<Div>,
                   what: fn(&mut Self, &mut Window, &mut Context<Self>),
                   cx: &mut Context<Self>| {
            b.on_click(cx.listener(move |this, _, window, cx| {
                this.at_repo(id, |this| what(this, window, cx));
            }))
        };
        let bar = div().h(px(4.)).w_full().rounded_full().bg(t.active).child(
            div()
                .h_full()
                .rounded_full()
                .bg(color)
                .w(gpui::relative(done as f32 / all.max(1) as f32)),
        );
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .pt_1()
            .when_some(steps.filter(|_| left == 0), |d, op| {
                let label = match busy {
                    true => "Going on…".to_string(),
                    false => format!("Continue the {}", op.name()),
                };
                d.child(act(
                    button("go-on", label, true, t).debug_selector(|| "go-on".into()),
                    |this, _, cx| this.continue_operation(false, cx),
                    cx,
                ))
            })
            .when(left > 0, |d| {
                let b = icon_label("ask", "agent", "Ask an agent", t).tooltip(tip(
                    "Have an agent resolve what is left",
                    "",
                    t,
                ));
                d.child(act(b, |this, w, cx| this.ask_to_resolve_all(w, cx), cx))
            })
            .when(steps.is_some(), |d| {
                let b = button("skip", "Skip this commit…", false, t).tooltip(tip(
                    "Leave it out, and go on with the next",
                    "",
                    t,
                ));
                d.child(act(b, |this, w, cx| this.skip_commit(w, cx), cx))
            })
            .when_some(op, |d, op| {
                let b = button("give-up", format!("Stop the {}…", op.name()), false, t)
                    .debug_selector(|| "give-up".into())
                    .tooltip(tip("Everything as it was before", "", t));
                d.child(act(b, |this, w, cx| this.stop_operation(w, cx), cx))
            });
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_2()
                .mx(px(EDGE - 4.))
                .mb_3()
                .p_3()
                .rounded(px(8.))
                .border_1()
                .border_color(color.opacity(0.35))
                .bg(color.opacity(0.06))
                .child(
                    div().flex().gap_2().child(icon("branch", color)).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(names.title(op)),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .text_size(px(t.size.small))
                        .text_color(t.dim)
                        .child(div().flex_1().child(says))
                        .children(step),
                )
                .when(all > 0, |d| d.child(bar))
                .child(buttons),
        )
    }

    // ---- several repositories --------------------------------------------------------------

    fn draw_all_head(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        panel_head("Changes", t).child(
            tool_button("fetch-all", "refresh", t)
                .tooltip(tip("Fetch all repositories", "", t))
                .on_click(cx.listener(|this, _, _, cx| {
                    let all: Vec<u64> = this.repos().map(|(id, _)| id).collect();
                    for id in all {
                        this.at_repo(id, |this| this.network("Fetch", cx));
                    }
                })),
        )
    }

    fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        for (id, g) in self.repos() {
            out.push(Line::Repo(id));
            if g.folded || g.status.is_none() {
                continue;
            }
            let rows = g.rows();
            let goes_on = g.status.as_ref().is_some_and(|s| s.operation.is_some());
            if g.amend || goes_on || !rows.is_empty() {
                out.push(Line::Message(id));
            }
            out.extend(
                rows.into_iter()
                    .enumerate()
                    .map(|(i, r)| Line::Row(id, i, r)),
            );
        }
        out
    }

    fn draw_all(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lines = self.lines();
        // Where one scrolled to stays, whatever comes and goes below.
        let shape: Vec<Kind> = lines.iter().map(Line::kind).collect();
        let list = &self.git_list;
        let before = list.shape.take();
        if before != shape {
            let same = before.iter().zip(&shape);
            let same = same.take_while(|(a, b)| a == b).count();
            let top = list.state.logical_scroll_top();
            let focus = |kind: &Kind| match kind {
                Kind::Message(id) => self.git_of(*id).map(|g| g.message_focus(cx)),
                _ => None,
            };
            let new: Vec<_> = shape[same..].iter().map(focus).collect();
            list.state
                .splice_focusable(same..list.state.item_count(), new);
            list.state.scroll_to(top);
        }
        list.shape.replace(shape);
        let draw = cx.processor(move |this: &mut Self, i: usize, window, cx| {
            let Some(line) = lines.get(i) else {
                return div().into_any_element();
            };
            let (Line::Repo(id) | Line::Message(id) | Line::Row(id, ..)) = line;
            let Some(g) = this.git_of(*id) else {
                return div().into_any_element();
            };
            let id = *id;
            let line = match line {
                Line::Repo(_) => this.draw_repo_head(id, g, i == 0, cx).into_any_element(),
                Line::Message(_) => {
                    let status = g.status.as_ref();
                    let steps = status.is_some_and(|s| goes_on(s).is_some());
                    let card = status.and_then(|s| this.merge_card(id, s, cx));
                    let message = (!steps).then(|| this.draw_message(id, g, window, cx));
                    div()
                        .children(card)
                        .children(message.map(|m| m.px(px(EDGE)).pt_1().pb_2()))
                        .into_any_element()
                }
                Line::Row(_, n, row) => this.change_row(*n, row, id, cx),
            };
            div()
                .id(("of-repo", id as usize))
                .w_full()
                // What has no place of its own, as a shortcut, is done here from now on.
                .capture_any_mouse_down(cx.listener(move |this, _, _, cx| this.show_repo(id, cx)))
                .child(line)
                .into_any_element()
        });
        gpui::list(list.state.clone(), draw).flex_1().min_h_0()
    }

    /// Its name and how much changed in it, and below its branch, which one can switch.
    fn draw_repo_head(&self, id: u64, g: &Git, first: bool, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let changes = g.status.as_ref().map(|s| s.entries.len());
        let about = match changes {
            None => "Reading…".to_string(),
            Some(0) => String::new(),
            Some(n) => n.to_string(),
        };
        let path = g.repo.as_ref().map(|r| r.workdir().display().to_string());
        let branch = g.status.as_ref().map(branch_label);
        let name = self.repo_name(g);
        div()
            .flex()
            .flex_col()
            .px_2()
            .pb_1()
            .when(!first, |d| {
                d.mt_2().pt_2().border_t_1().border_color(t.edge)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        section_head("fold", g.folded, "folder", name.clone(), about, t)
                            .debug_selector(|| format!("repo-{name}"))
                            .flex_1()
                            .min_w_0()
                            .tooltip(tip(path.unwrap_or_default(), "", t))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.at_repo(id, |this| this.git.folded = !this.git.folded);
                                cx.notify();
                            })),
                    )
                    .children(self.repo_buttons(id, cx)),
            )
            .children(branch.map(|b| {
                div()
                    .id("branch")
                    .debug_selector(|| format!("branch-{name}"))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(t.size.row))
                    // Under the icon of the folder.
                    .pl(px(INSET + 20.))
                    .pr_1()
                    .rounded(px(ROUND))
                    .text_color(t.dim)
                    .hover(|d| d.bg(t.hover))
                    .tooltip(tip("Switch branch", "", t))
                    .child(icon("branch", t.dim))
                    .child(div().min_w_0().truncate().child(b))
                    .child(icon("down-small", t.dim))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.at_repo(id, |this| this.pick_branch(window, cx));
                    }))
            }))
    }
}

/// A line of the panel with several repositories. Rows have their place in their own.
enum Line {
    Repo(u64),
    Message(u64),
    Row(u64, usize, Row),
}

/// What says how high a line is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Repo(u64),
    Message(u64),
    Row,
}

impl Line {
    fn kind(&self) -> Kind {
        match self {
            Line::Repo(id) => Kind::Repo(*id),
            Line::Message(id) => Kind::Message(*id),
            Line::Row(..) => Kind::Row,
        }
    }
}

/// Where the panel with several repositories is scrolled to.
pub struct GitList {
    state: ListState,
    shape: std::cell::RefCell<Vec<Kind>>,
}

impl Default for GitList {
    fn default() -> Self {
        Self {
            state: ListState::new(0, ListAlignment::Top, px(200.)),
            shape: Default::default(),
        }
    }
}
