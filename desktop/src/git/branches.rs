//! Branches and stashes: choosing, making and deleting them.

use gpui::{Context, Window};
use hefest_core::model::agent::ago;
use hefest_git::Repo;

use super::*;
use crate::workspace::Workspace;
use crate::workspace::picker::{Choice, Source};

impl Workspace {
    pub fn branch_label(&self) -> Option<String> {
        self.git.status.as_ref().map(branch_label)
    }

    /// The branch, or those of all repositories, each named once.
    pub fn branches_label(&self) -> Option<String> {
        if self.repos().count() < 2 {
            return self.branch_label();
        }
        let mut all: Vec<String> = Vec::new();
        for s in self.repos().filter_map(|(_, g)| g.status.as_ref()) {
            let label = s.head.label();
            if !all.contains(&label) {
                all.push(label);
            }
        }
        (!all.is_empty()).then(|| all.join(", "))
    }

    /// Asks for a branch to switch to: with several repositories first of which one, which shows
    /// the branch of each.
    pub fn choose_branch(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.repos().count() < 2 {
            return self.pick_branch(window, cx);
        }
        let one = |(id, g): (u64, &Git)| {
            let branch = g.status.as_ref().map(branch_label);
            Choice::new("branch", self.repo_name(g), move |w, window, cx| {
                w.at_repo(id, |w| w.pick_branch(window, cx));
            })
            .hint(branch.unwrap_or_default())
        };
        let menu = self.repos().map(one).collect();
        self.open_menu(at, menu, cx);
    }

    pub fn pick_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        self.git_job(
            Repo::branches,
            |this, branches, window, cx| {
                let branches = match branches {
                    Ok(b) => b,
                    Err(e) => return this.warn(e.to_string(), cx),
                };
                let now = hefest_sys::now();
                let mut choices: Vec<Choice> = branches
                    .into_iter()
                    .map(|b| {
                        let image = match (b.head, b.remote) {
                            (true, _) => "check",
                            (_, true) => "globe",
                            _ => "branch",
                        };
                        let when = ago(u64::try_from(b.time).unwrap_or(0), now);
                        let (name, remote) = (b.name.clone(), b.remote);
                        Choice::new(image, b.name, move |w, _, cx| {
                            let to = name.clone();
                            let said = format!("Switched to {to}");
                            w.git_op(said, move |r| r.switch(&to, remote), cx);
                        })
                        .detail(b.summary)
                        .hint(when)
                    })
                    .collect();
                choices.push(Choice::new("plus", "New branch…", |w, window, cx| {
                    w.new_branch(window, cx);
                }));
                let title = match this.repos().count() {
                    0 | 1 => "Switch to a branch".to_string(),
                    _ => format!("Switch {} to a branch", this.repo_name(&this.git)),
                };
                this.open_picker(title, Source::Choices(choices), window, cx);
            },
            cx,
        );
    }

    pub fn new_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            "Name of the new branch",
            "",
            0..0,
            "It starts from the current commit, and your changes come along.",
            |this, name, _, cx| {
                let said = format!("Created {name} and switched to it");
                this.git_op(said, move |r| r.create_branch(&name), cx);
            },
            window,
            cx,
        );
    }

    pub fn delete_branch(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.git_job(
            Repo::branches,
            |this, branches, window, cx| {
                let branches = match branches {
                    Ok(b) => b,
                    Err(e) => return this.warn(e.to_string(), cx),
                };
                let choices = branches
                    .into_iter()
                    .filter(|b| !b.remote && !b.head)
                    .map(|b| {
                        let name = b.name.clone();
                        Choice::new("trash", b.name, move |w, _, cx| {
                            w.drop_branch(name.clone(), cx);
                        })
                        .detail(b.summary)
                    })
                    .collect();
                this.open_picker("Delete a branch", Source::Choices(choices), window, cx);
            },
            cx,
        );
    }

    fn drop_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let branch = name.clone();
        self.git_job(
            move |r| r.delete_branch(&branch, false),
            |this, result, window, cx| match result {
                Ok(()) => {
                    this.say(format!("Deleted {name}"), cx);
                    this.refresh_status(cx);
                }
                Err(e) if e.to_string().contains("not fully merged") => this.confirm(
                    &format!("Delete {name}?"),
                    "It has commits that are on no other branch. They will be lost.",
                    "Delete",
                    move |this, _, cx| {
                        let said = format!("Deleted {name}");
                        this.git_op(said, move |r| r.delete_branch(&name, true), cx);
                    },
                    window,
                    cx,
                ),
                Err(e) => this.warn(e.to_string(), cx),
            },
            cx,
        );
    }

    pub fn stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            "What are you putting aside?",
            "Work in progress",
            0..16,
            "All changes, new files too, are stashed. Stashes… brings them back.",
            |this, text, _, cx| {
                let op = move |r: &Repo| r.stash_push(Some(&text));
                this.git_op("Stashed all changes".into(), op, cx);
            },
            window,
            cx,
        );
    }

    pub fn pick_stash(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.git_job(
            Repo::stashes,
            |this, stashes, window, cx| {
                let stashes = match stashes {
                    Ok(s) if s.is_empty() => return this.say("Nothing is stashed".into(), cx),
                    Ok(s) => s,
                    Err(e) => return this.warn(e.to_string(), cx),
                };
                let now = hefest_sys::now();
                let choices = stashes
                    .into_iter()
                    .map(|s| {
                        let (name, message) = (s.name.clone(), s.message.clone());
                        Choice::new("history", s.message, move |w, window, cx| {
                            let choices = w.stash_choices(&name, &message);
                            let source = Source::Choices(choices);
                            w.open_picker(message.clone(), source, window, cx);
                        })
                        .hint(ago(u64::try_from(s.time).unwrap_or(0), now))
                    })
                    .collect();
                this.open_picker("Stashes", Source::Choices(choices), window, cx);
            },
            cx,
        );
    }

    fn stash_choices(&self, name: &str, message: &str) -> Vec<Choice> {
        let [pop, apply, gone] = std::array::from_fn(|_| name.to_string());
        let message = message.to_string();
        vec![
            Choice::new("undo", "Bring back", move |w, _, cx| {
                let name = pop.clone();
                w.git_op("Brought back".into(), move |r| r.stash_pop(&name), cx);
            }),
            Choice::new("copy", "Bring back and keep the stash", move |w, _, cx| {
                let name = apply.clone();
                w.git_op("Brought back".into(), move |r| r.stash_apply(&name), cx);
            }),
            Choice::new("trash", "Delete…", move |w, window, cx| {
                let name = gone.clone();
                w.confirm(
                    &format!("Delete the stash “{message}”?"),
                    "Its changes will be lost.",
                    "Delete",
                    move |w, _, cx| w.git_op("Deleted".into(), move |r| r.stash_drop(&name), cx),
                    window,
                    cx,
                );
            }),
        ]
    }
}
