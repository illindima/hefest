//! The panel with the changes and the message.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, MouseButton, MouseDownEvent, Window, div, prelude::*, px, uniform_list,
};
use hefest_core::DiffTarget;
use hefest_core::model::git::Change;
use hefest_git::Repo;

use super::*;
use crate::base::actions::{Fetch, Pull, Push};
use crate::base::input::field;
use crate::base::sizes::{EDGE, INSET};
use crate::base::ui::{button, empty, icon_button, panel_head, tip, tool_button};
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

    fn change_row(&self, i: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let line = div()
            .id(i)
            .group("change")
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(t.size.row))
            .w_full()
            .rounded_md();
        // Buttons that show under the pointer.
        let quiet =
            |d: gpui::Stateful<gpui::Div>| d.invisible().group_hover("change", |d| d.visible());
        let line = match row {
            Row::Head(part, n) => {
                let part = *part;
                let name = match part {
                    Part::Conflicts => "Conflicts",
                    Part::Staged => "Staged",
                    Part::Changes => "Changes",
                };
                line.pl(px(INSET))
                    .pr_1()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(format!("{name} {n}")),
                    )
                    .when(part == Part::Staged, |d| {
                        d.child(
                            quiet(icon_button("all", "minus", t))
                                .tooltip(tip("Unstage all", "", t))
                                .on_click(cx.listener(|this, _, _, cx| this.stage_all(false, cx))),
                        )
                    })
                    .when(part == Part::Changes, |d| {
                        d.child(
                            quiet(icon_button("none", "undo", t))
                                .tooltip(tip("Discard all…", "", t))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let files = this.git.rows().into_iter();
                                    let files = files.filter_map(|r| match r {
                                        Row::File(Part::Changes, path, _) => Some(path),
                                        _ => None,
                                    });
                                    this.discard(files.collect(), window, cx);
                                })),
                        )
                        .child(
                            quiet(icon_button("all", "plus", t))
                                .tooltip(tip("Stage all", "", t))
                                .on_click(cx.listener(|this, _, _, cx| this.stage_all(true, cx))),
                        )
                    })
            }
            Row::File(part, path, change) => {
                let part = *part;
                let in_front = match self.current() {
                    Some(Item::Diff(d)) if d.read(cx).repo != self.git.id() => false,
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
                let [shown, menu, moved, gone] = std::array::from_fn(|_| path.clone());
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
                            .flex_none()
                            .max_w(px(180.))
                            .truncate()
                            .when(*change == Change::Deleted, |d| d.line_through())
                            .child(name.to_string()),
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
                    .when(part == Part::Changes, |d| {
                        d.child(
                            quiet(icon_button("discard", "undo", t))
                                .tooltip(tip("Discard…", "", t))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.discard(vec![gone.clone()], window, cx);
                                })),
                        )
                    })
                    .when(part != Part::Conflicts, |d| {
                        let staged = part == Part::Staged;
                        let (image, what) = if staged {
                            ("minus", "Unstage")
                        } else {
                            ("plus", "Stage")
                        };
                        d.child(
                            quiet(icon_button("stage", image, t))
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
                                    this.git_op(String::new(), op, cx);
                                })),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_change(part, &shown, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            let choices = this.change_menu(part, &menu);
                            this.open_menu(e.position, choices, cx);
                        }),
                    )
            }
        };
        div().w_full().px_2().child(line).into_any_element()
    }

    fn git_menu(&self) -> Vec<Choice> {
        vec![
            Choice::new("history", "History", |w, window, cx| {
                w.open_history(window, cx)
            }),
            Choice::new("edit", "Change the last commit", |w, window, cx| {
                w.start_amend(window, cx);
            }),
            Choice::new("branch", "New branch…", |w, window, cx| {
                w.new_branch(window, cx)
            }),
            Choice::new("trash", "Delete a branch…", |w, window, cx| {
                w.delete_branch(window, cx);
            }),
            Choice::new("down", "Stash all changes…", |w, window, cx| {
                w.stash(window, cx)
            }),
            Choice::new("up", "Stashes…", |w, window, cx| w.pick_stash(window, cx)),
            Choice::new("trees", "Worktrees", |w, window, cx| {
                w.open_board(window, cx)
            })
            .hint("⌥⌘W"),
        ]
    }

    /// The repositories, if there are several: a click shows another one below.
    fn draw_repos(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let several = self.repos().count() > 1;
        let one = |(id, g): (u64, &Git)| {
            let on = id == self.git.shown_id();
            let changes = g.status.as_ref().map_or(0, |s| s.entries.len());
            let conflicts = g
                .status
                .as_ref()
                .is_some_and(|s| s.conflicts().next().is_some());
            let mut about = g.repo.as_ref()?.workdir().display().to_string();
            if let Some(b) = g.status.as_ref().map(branch_label) {
                about = format!("{b}, {about}");
            }
            let count = match conflicts {
                true => t.removed,
                false => t.modified,
            };
            Some(
                div()
                    .id(("repo", id as usize))
                    .debug_selector(|| format!("repo-{}", g.name()))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .max_w_full()
                    .h(px(t.size.button))
                    .px_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if on {
                        t.edge
                    } else {
                        gpui::transparent_black()
                    })
                    .when(on, |d| d.bg(t.active))
                    .when(!on, |d| d.text_color(t.dim).hover(|d| d.bg(t.hover)))
                    .tooltip(tip(about, "", t))
                    .child(div().min_w_0().truncate().child(g.name()))
                    .when(changes > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(t.size.small))
                                .text_color(count)
                                .child(changes.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.show_repo(id, cx))),
            )
        };
        several.then(|| {
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .gap_1()
                .px(px(EDGE))
                .pb_2()
                .children(self.repos().filter_map(one))
        })
    }

    pub fn draw_git(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let g = &self.git;
        let whole = div().flex().flex_col().flex_1().min_h_0();
        let repos = self.draw_repos(cx);
        let Some(status) = &g.status else {
            let text = if g.repo.is_some() {
                "Reading the repository…"
            } else {
                "This folder is not a git repository."
            };
            let whole = whole.child(panel_head("Changes", t)).children(repos);
            return whole.child(empty(text, t));
        };
        let rows = Arc::new(g.rows());
        let network = |id: &'static str, image, what: &'static str, a: Box<dyn gpui::Action>| {
            tool_button(id, image, t)
                .tooltip(tip(what, "", t))
                .on_click(move |_, window, cx| window.dispatch_action(a.boxed_clone(), cx))
        };
        let clean = rows.is_empty();
        let writing = g.writing.is_some();
        let label = match (g.committing, g.amend, self.nothing_staged()) {
            (true, ..) => "Committing…",
            _ if writing => "An agent is writing…",
            (_, true, _) => "Change the last commit",
            (_, _, true) => "Commit all changes",
            _ => "Commit staged",
        };
        let ready = !g.message.read(cx).text().trim().is_empty() && (g.amend || !clean);
        whole
            .child(
                panel_head("Changes", t)
                    .child(network("fetch", "refresh", "Fetch", Box::new(Fetch)))
                    .child(network("pull", "pull", "Pull", Box::new(Pull)))
                    .child(network("push", "up", "Push", Box::new(Push)))
                    .child(
                        tool_button("more-git", "more", t)
                            .tooltip(tip("More", "", t))
                            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                                let menu = this.git_menu();
                                this.open_menu(e.position(), menu, cx);
                            })),
                    ),
            )
            .children(repos)
            .children(status.operation.map(|op| {
                let text = format!(
                    "You are {}. Resolve the conflicts, then finish in a terminal or commit.",
                    op.label()
                );
                empty(text, t).text_color(t.modified)
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_2()
                    .px(px(EDGE))
                    .pb_3()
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
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.commit(window, cx);
                                    })),
                            )
                            .when(g.amend || !clean, |d| {
                                let (image, what) = if writing {
                                    ("close", "Stop writing")
                                } else {
                                    ("agent", "Have an agent write the message")
                                };
                                d.child(
                                    icon_button("write-message", image, t)
                                        .tooltip(tip(what, "", t))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.write_message(window, cx);
                                        })),
                                )
                            })
                            .when(g.amend, |d| {
                                d.child(
                                    icon_button("no-amend", "close", t)
                                        .tooltip(tip("Make a new commit instead", "", t))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.stop_writing(cx);
                                            this.git.amend = false;
                                            this.git.message.update(cx, |i, cx| i.set("", cx));
                                        })),
                                )
                            }),
                    ),
            )
            .when(clean, |d| {
                d.child(empty("Nothing has changed since the last commit.", t))
            })
            .child(
                uniform_list(
                    "changes",
                    rows.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range.map(|i| this.change_row(i, &rows[i], cx)).collect()
                    }),
                )
                .flex_1()
                .pb_2(),
            )
    }
}
