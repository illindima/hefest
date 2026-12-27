//! The worktrees in the side panel: a line or two for each, with its agents and files below
//! once it is opened. What is known of them, and what a click does, is the board's
//! (`board.rs`), which shows the same as cards.

use gpui::{AnyElement, Context, MouseButton, MouseDownEvent, div, prelude::*, px};
use hefest_core::AgentStatus;
use hefest_core::model::git::{RepoTrees, TreeState};

use crate::base::sizes::{EDGE, INSET, ROUND};
use crate::base::ui::{
    chip, empty, heat, icon, icon_button, icon_label, panel_head, section_head, tip, tool_button,
};
use crate::workspace::Workspace;
use crate::worktrees::{AllRunning, BoardEvent, BoardView, Running, balance};

/// Files listed below a worktree. Its changes have them all.
const FILES: usize = 12;

impl Workspace {
    pub fn draw_trees(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(board) = self.board.clone() else {
            // Restored with this panel in front: it is made once the window is there.
            let (window, this) = (self.window, cx.weak_entity());
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |w, cx| {
                        w.board(window, cx);
                        cx.notify();
                    });
                });
            });
            return div().into_any_element();
        };
        board.update(cx, |b, cx| b.draw_panel(cx))
    }
}

impl BoardView {
    fn draw_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let all = AllRunning::all(cx);
        let repos: Vec<AnyElement> = (0..self.repos.len())
            .map(|i| self.draw_repo_rows(i, &all, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                panel_head("Worktrees", t)
                    .child(
                        tool_button("add-repo", "plus", t)
                            .tooltip(tip("Add a repository", "", t))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(BoardEvent::AddRepo))),
                    )
                    .child(
                        tool_button("large", "layout", t)
                            .debug_selector(|| "trees-large".into())
                            .tooltip(tip("Show them side by side", "", t))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(BoardEvent::Large))),
                    ),
            )
            .when(self.repos.is_empty(), |d| {
                d.child(empty(
                    "Open or add a repository to see its worktrees: what each one changed, and \
                     which agents work in it.",
                    t,
                ))
            })
            .child(
                div()
                    .id("trees")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .px(px(EDGE - INSET))
                    .pb_3()
                    .overflow_y_scroll()
                    .children(repos),
            )
            .into_any_element()
    }

    fn draw_repo_rows(&self, i: usize, all: &[Running], cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let repo = &self.repos[i];
        let known = repo.trees.as_ref().and_then(|r| r.as_ref().ok());
        let name = known.map(|r| r.name.clone()).unwrap_or_else(|| {
            let name = repo.root.file_name().unwrap_or(repo.root.as_os_str());
            name.to_string_lossy().into_owned()
        });
        let about = match &repo.trees {
            None => "Reading…".to_string(),
            Some(Err(e)) => e.clone(),
            Some(Ok(r)) => r.trees.len().to_string(),
        };
        let folded = self.folded.contains(&repo.root);
        let [new, menu, fold] = std::array::from_fn(|_| repo.root.clone());
        let rows: Vec<AnyElement> = known
            .filter(|_| !folded)
            .into_iter()
            .flat_map(|r| r.trees.iter().map(move |s| (r, s)))
            .map(|(r, s)| self.draw_tree(r, s, all, cx))
            .collect();
        div()
            .id(("trees-of", i))
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        section_head("fold", folded, "folder", name, about, t)
                            .flex_1()
                            .min_w_0()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.folded.remove(&fold) {
                                    this.folded.insert(fold.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button("new-tree", "plus", t)
                            .tooltip(tip("New worktree", "", t))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(BoardEvent::New(new.clone()));
                            })),
                    )
                    .child(
                        icon_button("repo-more", "more", t)
                            .tooltip(tip("More", "", t))
                            .on_click(cx.listener(move |_, e: &gpui::ClickEvent, _, cx| {
                                cx.emit(BoardEvent::RepoMenu(menu.clone(), e.position()));
                            })),
                    ),
            )
            .children(rows)
            .into_any_element()
    }

    /// What a line has no room for is in its second one: how it stands, and how much changed.
    fn draw_tree(
        &self,
        repo: &RepoTrees,
        s: &TreeState,
        all: &[Running],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let path = s.tree.path.clone();
        let agents = self.at_work(&path, all);
        let here = self.here.contains(&path);
        let open = self.open.contains(&path);
        let (added, removed) = s.lines();
        // The agent that matters most: one that asks, else one that works.
        let rank = |a: &&Running| match a.status {
            AgentStatus::NeedsYou => 0,
            AgentStatus::Working => 1,
            AgentStatus::Done if !a.seen => 2,
            _ => 3,
        };
        let front = agents.iter().min_by_key(rank).filter(|a| rank(a) < 3);
        let mark = match front {
            Some(a) => heat(a.status, a.seen, t),
            None => icon("branch", if here { t.text } else { t.dim }).into_any_element(),
        };
        let stands = match (repo.stands(s), s.files.len()) {
            (Some(stands), _) => stands,
            (None, 0) => "nothing changed".into(),
            (None, 1) => "1 file changed".into(),
            (None, n) => format!("{n} files changed"),
        };
        let count = match agents.len() {
            0 => None,
            1 => Some("1 agent".to_string()),
            n => Some(format!("{n} agents")),
        };
        let about: Vec<String> = here
            .then(|| {
                if self.beside {
                    "In front"
                } else {
                    "This window"
                }
                .to_string()
            })
            .into_iter()
            .chain(
                self.others
                    .contains(&path)
                    .then(|| "Open beside".to_string()),
            )
            .chain([stands])
            .chain(count)
            .collect();
        let mut about = about.join(", ");
        if let Some(first) = about.get(..1).map(str::to_uppercase) {
            about.replace_range(..1, &first);
        }
        let there = s.gone.is_none();
        let [toggle, more, start, menu] = std::array::from_fn(|_| path.clone());
        let row = div()
            .id("row")
            .debug_selector(|| format!("tree-{}", s.name()))
            .group("tree")
            .relative()
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(t.size.tall_row))
            .pl(px(INSET))
            .pr(px(INSET))
            .rounded(px(ROUND))
            .when(open, |d| d.bg(t.field))
            .hover(|d| d.bg(t.hover))
            .child(icon(
                if open { "down-small" } else { "right-small" },
                t.faint,
            ))
            .child(mark)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .when(here, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                                    .child(s.name()),
                            )
                            .children(self.word(s, &agents).map(|(w, c)| chip(w, c, t)))
                            .child(div().flex_1())
                            .when(added > 0, |d| {
                                d.child(small(t).text_color(t.added).child(format!("+{added}")))
                            })
                            .when(removed > 0, |d| {
                                d.child(small(t).text_color(t.removed).child(format!("−{removed}")))
                            }),
                    )
                    .child(small(t).min_w_0().truncate().text_color(t.dim).child(about)),
            )
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                if e.click_count() == 2 {
                    cx.emit(BoardEvent::Diff(toggle.clone(), None));
                    return;
                }
                if !this.open.remove(&toggle) {
                    this.open.insert(toggle.clone());
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                    cx.emit(BoardEvent::More(more.clone(), e.position));
                }),
            )
            // Over the numbers, while the pointer is on the row.
            .child(
                div()
                    .absolute()
                    .right(px(4.))
                    .top(px(3.))
                    .flex()
                    .gap_1()
                    .rounded(px(ROUND))
                    .bg(t.popup)
                    .invisible()
                    .group_hover("tree", |d| d.visible())
                    .when(there, |d| {
                        d.child(
                            icon_button("start", "agent", t)
                                .tooltip(tip("Start an agent here", "", t))
                                .on_click(cx.listener(move |_, e: &gpui::ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(BoardEvent::Start(start.clone(), e.position()));
                                })),
                        )
                    })
                    .child(
                        icon_button("more", "more", t)
                            .tooltip(tip("More", "", t))
                            .on_click(cx.listener(move |_, e: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                cx.emit(BoardEvent::More(menu.clone(), e.position()));
                            })),
                    ),
            );
        div()
            .id(gpui::SharedString::from(format!("tree-{}", path.display())))
            .flex()
            .flex_col()
            .child(row)
            .when(open, |d| {
                d.child(self.draw_inside(repo, s, &agents, here, cx))
            })
            .into_any_element()
    }

    /// Its agents, what it says of itself, its files, and what can be done with it.
    fn draw_inside(
        &self,
        repo: &RepoTrees,
        s: &TreeState,
        agents: &[Running],
        here: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let (added, removed) = s.lines();
        let [diff, open] = std::array::from_fn(|_| s.tree.path.clone());
        let there = s.gone.is_none();
        let line = |text: String| {
            small(t)
                .px(px(INSET))
                .text_color(t.dim)
                .child(div().truncate().child(text))
        };
        let more = s.files.len().saturating_sub(FILES);
        let agents: Vec<AnyElement> = agents
            .iter()
            .map(|a| self.draw_agent(a, cx).into_any_element())
            .collect();
        let files: Vec<AnyElement> = s
            .files
            .iter()
            .take(FILES)
            .enumerate()
            .map(|(i, f)| self.draw_file(s, i, f, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .ml(px(20.))
            .pl(px(6.))
            .py_1()
            .mb_1()
            .border_l_1()
            .border_color(t.line)
            .children(s.gone.as_ref().map(|why| line(format!("Not shown: {why}"))))
            .children(agents)
            .when(!s.summary.is_empty(), |d| d.child(line(s.summary.clone())))
            .children(s.merging().map(|(text, well)| {
                line(text.to_string()).text_color(if well { t.added } else { t.removed })
            }))
            .children(
                repo.overlaps(s)
                    .into_iter()
                    .take(3)
                    .map(|o| line(o.says()).text_color(t.modified)),
            )
            .when(added + removed > 0, |d| {
                d.child(
                    small(t)
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(INSET))
                        .text_color(t.dim)
                        .child(balance(added, removed, t))
                        .when(s.uncommitted > 0, |d| {
                            d.child(format!("{} not committed", s.uncommitted))
                        }),
                )
            })
            .children(files)
            .when(more > 0, |d| d.child(line(format!("and {more} more"))))
            .when(there && (!s.files.is_empty() || !here), |d| {
                d.child(
                    div()
                        .flex()
                        .gap_2()
                        .px(px(INSET))
                        .pt_1()
                        .when(!s.files.is_empty(), |d| {
                            d.child(icon_label("diff", "split", "Changes", t).on_click(
                                cx.listener(move |_, _, _, cx| {
                                    cx.emit(BoardEvent::Diff(diff.clone(), None));
                                }),
                            ))
                        })
                        .when(!here, |d| {
                            d.child(
                                icon_label("open", "folder", "Open", t)
                                    .tooltip(tip(self.opens(), "", t))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(BoardEvent::Open(open.clone()));
                                    })),
                            )
                        }),
                )
            })
            .into_any_element()
    }
}

fn small(t: crate::base::theme::Theme) -> gpui::Div {
    div().flex_none().text_size(px(t.size.small))
}
