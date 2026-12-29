//! What Hefest can do, one thing at a time, on the welcome screen: a picture of it, a line about
//! it, and a button that does it. It begins with what you have not used yet, in every window.

mod sketch;

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui::{Action, AnyElement, Context, div, prelude::*, px};
use serde::{Deserialize, Serialize};

use crate::base::actions::*;
use crate::base::sizes::ROUND;
use crate::base::theme::Theme;
use crate::base::ui::{button, icon, tip, tool_button};
use crate::workspace::Workspace;

type Sketch = fn(&Workspace, Theme, &mut Context<Workspace>) -> AnyElement;

pub struct Feature {
    pub icon: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// What the button says, and does.
    go: &'static str,
    pub action: fn() -> Box<dyn Action>,
    /// It needs a folder to work in.
    folder: bool,
    /// Actions that count as having used it.
    pub by: &'static [&'static str],
    sketch: Sketch,
}

pub const FEATURES: [Feature; 14] = [
    Feature {
        icon: "panes",
        name: "Agents side by side",
        about: "Claude Code, Codex, Copilot and Kiro, up to six at once, each in its own pane.",
        go: "Start several…",
        action: || Box::new(ArrangePanes),
        folder: true,
        by: &["ArrangePanes", "NewClaude"],
        sketch: sketch::agents,
    },
    Feature {
        icon: "trees",
        name: "A desk for each task",
        about: "A session has its own branch and folder, so agents never overwrite each other.",
        go: "New session…",
        action: || Box::new(NewSession),
        folder: true,
        by: &["NewSession", "Worktrees", "OpenBoard"],
        sketch: sketch::worktrees,
    },
    Feature {
        icon: "asking",
        name: "Answer anywhere",
        about: "An agent's question comes to you. Allow it or say no, without looking for its pane.",
        go: "Show the agents",
        action: || Box::new(ShowAgents),
        folder: false,
        by: &["ShowAgents", "NextAgent", "AllowAgent", "DenyAgent"],
        sketch: sketch::asks,
    },
    Feature {
        icon: "layout",
        name: "Two modes",
        about: "Solo is for one project. Parallel is for several sessions at once.",
        go: "Switch mode",
        action: || Box::new(SwitchLayout),
        folder: false,
        by: &["SwitchLayout"],
        sketch: sketch::modes,
    },
    Feature {
        icon: "changes",
        name: "Read every change",
        about: "Old and new side by side. A comment on a line goes to the agent that wrote it.",
        go: "Show changes",
        action: || Box::new(ShowGit),
        folder: true,
        by: &["ShowGit", "CommentForAgent"],
        sketch: sketch::review,
    },
    Feature {
        icon: "search",
        name: "Find anything",
        about: "Press shift twice for files, commands and text.",
        go: "Search everywhere",
        action: || Box::new(SearchEverywhere),
        folder: true,
        by: &["SearchEverywhere", "FindInFiles", "SearchInTab"],
        sketch: sketch::search,
    },
    Feature {
        icon: "file-code",
        name: "An editor that knows",
        about: "Errors, suggestions and definitions, from the language servers you have.",
        go: "Open a file…",
        action: || Box::new(QuickOpen),
        folder: true,
        by: &["QuickOpen", "GoToDefinition", "FormatFile"],
        sketch: sketch::editor,
    },
    Feature {
        icon: "mic",
        name: "Say it aloud",
        about: "Dictate to Claude Code, Copilot and Kiro. Claude Code and Codex answer aloud.",
        go: "Talk to the agent",
        action: || Box::new(TalkToAgent),
        folder: true,
        by: &["TalkToAgent", "CallAgent"],
        sketch: sketch::voice,
    },
    Feature {
        icon: "cup",
        name: "They work, you sleep",
        about: "The computer stays awake for as long as an agent works.",
        go: "Stay awake for them",
        action: || Box::new(AwakeAgents),
        folder: false,
        by: &["AwakeAgents", "AwakeOpen"],
        sketch: sketch::night,
    },
    Feature {
        icon: "tasks",
        name: "Tasks from trackers",
        about: "Give an agent a task from Jira, Azure DevOps, GitHub, GitLab or Linear.",
        go: "Show tasks",
        action: || Box::new(ShowTasks),
        folder: true,
        by: &["ShowTasks", "NewTask", "ConnectTracker"],
        sketch: sketch::tasks,
    },
    Feature {
        icon: "brain",
        name: "Notes agents read",
        about: "The brain keeps what you decided and why. Claude Code reads it before it works.",
        go: "Open the brain",
        action: || Box::new(ShowBrain),
        folder: true,
        by: &["ShowBrain", "NewNote", "CreateBrain"],
        sketch: sketch::brain,
    },
    Feature {
        icon: "eye",
        name: "More than code",
        about: "Markdown, pictures, vector graphics and PDFs open in a tab.",
        go: "Open a file…",
        action: || Box::new(QuickOpen),
        folder: true,
        by: &["TogglePreview"],
        sketch: sketch::previews,
    },
    Feature {
        icon: "folder",
        name: "Several repositories",
        about: "Search, definitions and agents cover every folder you add.",
        go: "Add a folder…",
        action: || Box::new(AddFolder),
        folder: true,
        by: &["AddFolder"],
        sketch: sketch::folders,
    },
    Feature {
        icon: "theme",
        name: "Your colors",
        about: "Thirteen themes, dark and light. Click one to try it.",
        go: "All themes…",
        action: || Box::new(ChooseTheme),
        folder: false,
        by: &["ChooseTheme"],
        sketch: sketch::themes,
    },
];

/// What is kept of it, for every window.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// The names of what was used.
    tried: BTreeSet<String>,
    hidden: bool,
}

#[derive(Default)]
pub struct Tour {
    file: Option<PathBuf>,
    kept: Kept,
    /// What is shown. `None`: the first thing that was not used yet.
    at: Option<usize>,
}

fn read(file: &std::path::Path) -> Kept {
    let bytes = std::fs::read(file).unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

impl Tour {
    pub fn new(data_dir: Option<&std::path::Path>) -> Self {
        let file = data_dir.map(|d| d.join("mac").join("tour.json"));
        Self {
            kept: file.as_deref().map(read).unwrap_or_default(),
            file,
            at: None,
        }
    }

    pub fn has(&self, f: &Feature) -> bool {
        self.kept.tried.contains(f.name)
    }

    pub fn at(&self) -> usize {
        let new = || FEATURES.iter().position(|f| !self.has(f));
        // All of it is known: one of them each day.
        let day = || (hefest_sys::now() / 86_400) as usize % FEATURES.len();
        self.at.or_else(new).unwrap_or_else(day)
    }

    /// Changes what is kept, together with what other windows kept meanwhile.
    fn keep(&mut self, change: impl FnOnce(&mut Kept)) {
        change(&mut self.kept);
        let Some(file) = &self.file else {
            return;
        };
        self.kept.tried.extend(read(file).tried);
        let Ok(bytes) = serde_json::to_vec(&self.kept) else {
            return;
        };
        // It is only a tick: nothing is said if it cannot be kept.
        let folder = file.parent().map(std::fs::create_dir_all);
        if matches!(folder, Some(Ok(()))) {
            let _ = crate::base::files::write(file, &bytes);
        }
    }
}

impl Workspace {
    /// Something was used, by the name of its action.
    pub fn tried(&mut self, action: &str) {
        let of = |f: &&Feature| f.by.contains(&action) && !self.tour.has(f);
        let new: Vec<_> = FEATURES.iter().filter(of).map(|f| f.name).collect();
        if new.is_empty() {
            return;
        }
        // What is in front stays there: it is what the user is looking at.
        self.tour.at = Some(self.tour.at());
        self.tour
            .keep(|k| k.tried.extend(new.into_iter().map(str::to_string)));
    }

    pub fn show_tour(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.tour.keep(|k| k.hidden = !shown);
        cx.notify();
    }

    pub fn has_tour(&self) -> bool {
        !self.tour.kept.hidden
    }

    pub fn step_tour(&mut self, back: bool, cx: &mut Context<Self>) {
        let n = FEATURES.len();
        let by = if back { n - 1 } else { 1 };
        self.tour.at = Some((self.tour.at() + by) % n);
        cx.notify();
    }

    #[cfg(test)]
    pub fn go_in_tour(&mut self, to: usize, cx: &mut Context<Self>) {
        self.tour.at = Some(to);
        cx.notify();
    }

    /// One thing at a time: a picture, a line about it, and a button that does it.
    pub fn draw_tour(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let f = &FEATURES[self.tour.at()];
        let picture = div()
            .flex()
            .flex_none()
            .h(px(PICTURE))
            .p(px(14.))
            .bg(t.window)
            .border_b_1()
            .border_color(t.line)
            .overflow_hidden()
            .text_size(px(t.size.small))
            .line_height(px(t.size.line))
            .child((f.sketch)(self, t, cx));
        // With no folder open, that is what comes first.
        let first = f.folder && self.root.is_none();
        let (go, action) = match first {
            true => ("Open a folder…", Box::new(OpenFolder) as Box<dyn Action>),
            false => (f.go, (f.action)()),
        };
        let step = |id: &'static str, image, back, about: &'static str, keys: &str| {
            tool_button(id, image, t)
                .debug_selector(move || id.into())
                .tooltip(tip(about, keys, t))
                .on_click(cx.listener(move |this, _, _, cx| this.step_tour(back, cx)))
        };
        let words = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(f.name),
                    )
                    .when(self.tour.has(f), |d| {
                        d.child(
                            div()
                                .id("tour-used")
                                .child(icon("check-small", t.added))
                                .tooltip(tip("You have used this", "", t)),
                        )
                    }),
            )
            .child(
                div()
                    // As high for the short ones: the card stays as it is.
                    .h(px(t.size.line * 2.))
                    .line_height(px(t.size.line))
                    .text_color(t.dim)
                    .child(f.about),
            );
        let row = div()
            .flex()
            .items_center()
            .gap(px(16.))
            .py(px(12.))
            .pl(px(16.))
            .pr(px(12.))
            .child(words)
            .child(
                button("tour-go", go, false, t)
                    .flex_none()
                    .debug_selector(|| "tour-go".into())
                    .on_click(move |_, window, cx| {
                        window.dispatch_action(action.boxed_clone(), cx);
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .child(step("tour-back", "left", true, "Before this", "⇧ space"))
                    .child(step("tour-next", "right", false, "Next", "space"))
                    .child(
                        tool_button("hide-tour", "close", t)
                            .debug_selector(|| "hide-tour".into())
                            .tooltip(tip("Hide these. Help has them, too", "", t))
                            .on_click(cx.listener(|this, _, _, cx| this.show_tour(false, cx))),
                    ),
            );
        div()
            .debug_selector(|| "tour".into())
            .flex()
            .flex_col()
            .flex_none()
            .rounded(px(ROUND + 4.))
            .border_1()
            .border_color(t.line)
            .bg(t.well)
            .overflow_hidden()
            .child(picture)
            .child(row)
            .into_any_element()
    }
}

/// How high the picture is, and all of it.
const PICTURE: f32 = 184.;
pub const HIGH: f32 = PICTURE + 88.;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn each_thing_is_told_in_a_few_words() {
        for f in &FEATURES {
            assert!(f.name.chars().count() <= 24, "{}", f.name);
            let about = f.about.chars().count();
            // Two lines at most.
            assert!((40..=90).contains(&about), "{}: {about}", f.name);
            assert!(!f.by.is_empty() && !f.about.contains("  "), "{}", f.name);
        }
        let themes = hefest_core::config::ThemeName::ALL.len();
        assert_eq!(themes, 13, "“Your colors” says how many there are");
    }

    #[test]
    fn what_was_used_is_known_to_every_window() {
        let dir = tempfile::tempdir().unwrap();
        let new = || Tour::new(Some(dir.path()));
        let (mut one, mut two) = (new(), new());
        assert_eq!(one.at(), 0);
        one.keep(|k| k.tried.extend([FEATURES[0].name.to_string()]));
        two.keep(|k| k.tried.extend([FEATURES[2].name.to_string()]));
        let three = new();
        assert!(three.has(&FEATURES[0]) && three.has(&FEATURES[2]));
        assert_eq!(three.at(), 1);
        let mut all = new();
        all.keep(|k| k.tried.extend(FEATURES.iter().map(|f| f.name.to_string())));
        assert!(new().at() < FEATURES.len());
        // A file that makes no sense is as good as none.
        std::fs::write(dir.path().join("mac").join("tour.json"), "[1").unwrap();
        assert_eq!(new().at(), 0);
    }
}
