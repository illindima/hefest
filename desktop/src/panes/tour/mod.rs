//! What Hefest can do, one thing at a time, on the welcome screen: a picture of it, what it is
//! good for, and a button that does it. What you have used is ticked off, in every window.

mod sketch;

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui::{Action, AnyElement, Context, SharedString, Window, div, prelude::*, px};
use serde::{Deserialize, Serialize};

use crate::base::actions::*;
use crate::base::sizes::ROUND;
use crate::base::theme::Theme;
use crate::base::ui::{button, icon, key_cap, tip, tool_button};
use crate::workspace::Workspace;
use crate::workspace::commands::keys_of;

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

pub const FEATURES: [Feature; 16] = [
    Feature {
        icon: "panes",
        name: "Agents side by side",
        about: "Claude Code, Codex, Copilot and Kiro run here as themselves, with your account. \
                Start up to six at once, each in a pane that you can drag where you want it.",
        go: "Start several…",
        action: || Box::new(ArrangePanes),
        folder: true,
        by: &["ArrangePanes", "NewClaude"],
        sketch: sketch::agents,
    },
    Feature {
        icon: "trees",
        name: "A desk for each task",
        about: "A new session gets a branch and a folder of its own, a git worktree. Agents never \
                write over each other, and you hear of a conflict while they work, not at the end.",
        go: "New session…",
        action: || Box::new(NewSession),
        folder: true,
        by: &["NewSession", "Worktrees", "OpenBoard"],
        sketch: sketch::worktrees,
    },
    Feature {
        icon: "asking",
        name: "Answer from anywhere",
        about: "When an agent asks, its question comes to you word for word, here or in a \
                notification. Allow it once or say no, without looking for the right pane.",
        go: "Show the agents",
        action: || Box::new(ShowAgents),
        folder: false,
        by: &["ShowAgents", "NextAgent", "AllowAgent", "DenyAgent"],
        sketch: sketch::asks,
    },
    Feature {
        icon: "file-text",
        name: "Agree on it first",
        about: "Say what you want, and an agent writes one page about it, with its questions. \
                Comment on any line, then have it built. Each point shows whether its test passes.",
        go: "New spec…",
        action: || Box::new(NewSpec),
        folder: true,
        by: &["NewSpec", "OpenSpec", "GoOnWithSpec"],
        sketch: sketch::spec,
    },
    Feature {
        icon: "done",
        name: "See what they made",
        about: "The result puts together what you asked, what they answered, who changed which \
                file, and whether the tests pass. Accept all of it with one button.",
        go: "Open the result",
        action: || Box::new(ShowResult),
        folder: true,
        by: &["ShowResult", "TestResult", "AgentTests"],
        sketch: sketch::result,
    },
    Feature {
        icon: "layout",
        name: "Three modes",
        about: "Solo is one project, with its files, panes and agents. Parallel is several sessions \
                at once. Crew puts several agents on one task. All of them can do everything.",
        go: "Next mode",
        action: || Box::new(SwitchLayout),
        folder: false,
        by: &["SwitchLayout"],
        sketch: sketch::modes,
    },
    Feature {
        icon: "changes",
        name: "Read every change",
        about: "Old and new side by side, or the whole file. Stage a file or a part of it, and \
                write a comment on some lines: it goes to the agent that changed them.",
        go: "Show changes",
        action: || Box::new(ShowGit),
        folder: true,
        by: &["ShowGit", "CommentForAgent"],
        sketch: sketch::review,
    },
    Feature {
        icon: "search",
        name: "Find anything",
        about: "Shift twice looks through files, commands and text at once. For longer research, \
                a search in a tab stays open with the file beside its hits.",
        go: "Search everywhere",
        action: || Box::new(SearchEverywhere),
        folder: true,
        by: &["SearchEverywhere", "FindInFiles", "SearchInTab"],
        sketch: sketch::search,
    },
    Feature {
        icon: "file-code",
        name: "An editor that knows",
        about: "Errors, suggestions, definitions and formatting for Rust, TypeScript, C#, Python, \
                Go and more, from the language servers you have. They run once you trust a folder.",
        go: "Open a file…",
        action: || Box::new(QuickOpen),
        folder: true,
        by: &["QuickOpen", "GoToDefinition", "FormatFile"],
        sketch: sketch::editor,
    },
    Feature {
        icon: "mic",
        name: "Say it aloud",
        about: "The voice modes of the agents, on two buttons above each. Dictate into the prompt \
                of Claude Code, Copilot and Kiro; Claude Code and Codex also answer aloud.",
        go: "Talk to the agent",
        action: || Box::new(TalkToAgent),
        folder: true,
        by: &["TalkToAgent", "CallAgent"],
        sketch: sketch::voice,
    },
    Feature {
        icon: "cup",
        name: "They work, you sleep",
        about: "The computer stays awake for as long as an agent works. Close the window, and \
                they go on: open the folder again, and you see where they are.",
        go: "Stay awake for them",
        action: || Box::new(AwakeAgents),
        folder: false,
        by: &["AwakeAgents", "AwakeOpen"],
        sketch: sketch::night,
    },
    Feature {
        icon: "tasks",
        name: "Tasks from your tracker",
        about: "Jira, Azure DevOps, GitHub, GitLab and Linear, or Markdown files in this project. \
                Give one to an agent: it waits in the prompt until you send it.",
        go: "Show tasks",
        action: || Box::new(ShowTasks),
        folder: true,
        by: &["ShowTasks", "NewTask", "ConnectTracker"],
        sketch: sketch::tasks,
    },
    Feature {
        icon: "brain",
        name: "Notes agents read",
        about: "The brain keeps what you decided and why, for this project and for all of them. \
                Claude Code looks things up there before it works, and adds what it learns.",
        go: "Open the brain",
        action: || Box::new(ShowBrain),
        folder: true,
        by: &["ShowBrain", "NewNote", "CreateBrain"],
        sketch: sketch::brain,
    },
    Feature {
        icon: "eye",
        name: "More than code",
        about: "Markdown as its readers see it, pictures, vector graphics and PDFs open in a tab. \
                A Markdown file is shown beside its text, and follows what you type.",
        go: "Open a file…",
        action: || Box::new(QuickOpen),
        folder: true,
        by: &["TogglePreview"],
        sketch: sketch::previews,
    },
    Feature {
        icon: "folder",
        name: "Several repositories",
        about: "Add a second folder to this window, such as the API beside the front end. Search, \
                definitions and agents cover both, and each keeps its own git.",
        go: "Add a folder…",
        action: || Box::new(AddFolder),
        folder: true,
        by: &["AddFolder"],
        sketch: sketch::folders,
    },
    Feature {
        icon: "theme",
        name: "Your colors",
        about: "Thirteen themes, dark and light, for the window, code and terminals. Choose one \
                in the picture, or let Hefest follow the system.",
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
        self.at.or_else(new).unwrap_or(0)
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

    pub fn go_in_tour(&mut self, to: usize, cx: &mut Context<Self>) {
        self.tour.at = Some(to);
        cx.notify();
    }

    /// `width` is what there is for it.
    pub fn draw_tour(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let at = self.tour.at();
        let f = &FEATURES[at];
        let small = || div().text_size(px(t.size.small));
        let tried = FEATURES.iter().filter(|f| self.tour.has(f)).count();
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(t.size.button))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Get to know Hefest"),
            )
            .child(small().flex_1().text_color(t.faint).child(match tried {
                0 => "Try something, and it is ticked off".to_string(),
                n if n == FEATURES.len() => "You have used all of it".into(),
                n => format!("{n} of {} used", FEATURES.len()),
            }))
            .child(
                tool_button("hide-tour", "close", t)
                    .debug_selector(|| "hide-tour".into())
                    .tooltip(tip("Hide this. Help has it, too", "", t))
                    .on_click(cx.listener(|this, _, _, cx| this.show_tour(false, cx))),
            );
        let picture = div()
            .flex()
            .flex_none()
            .h(px(212.))
            .p(px(18.))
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
            true => (
                "Open a folder first…",
                Box::new(OpenFolder) as Box<dyn Action>,
            ),
            false => (f.go, (f.action)()),
        };
        let keys = keys_of(action.as_ref(), window);
        let step = |id: &'static str, image, back, about: &'static str, keys: &str| {
            tool_button(id, image, t)
                .debug_selector(move || id.into())
                .tooltip(tip(about, keys, t))
                .on_click(cx.listener(move |this, _, _, cx| this.step_tour(back, cx)))
        };
        let text = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(crate::base::icons::big(f.icon), t.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.title))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(f.name),
                    )
                    .child(step("tour-back", "left", true, "Before this", "⇧ space"))
                    .child(step("tour-next", "right", false, "Next", "space")),
            )
            .child(
                div()
                    // As high for the short ones: the button stays where it is.
                    .min_h(px(t.size.line * if width < 560. { 4. } else { 3. }))
                    .line_height(px(t.size.line))
                    .text_color(t.dim)
                    .child(f.about),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button("tour-go", go, true, t)
                            .debug_selector(|| "tour-go".into())
                            .on_click(move |_, window, cx| {
                                window.dispatch_action(action.boxed_clone(), cx);
                            }),
                    )
                    .when(!keys.is_empty(), |d| d.child(key_cap(&keys, t)))
                    .child(div().flex_1())
                    .when(self.tour.has(f), |d| {
                        d.child(icon("check", t.added))
                            .child(small().text_color(t.dim).child("Used"))
                    }),
            );
        let card = div()
            .flex()
            .flex_col()
            .rounded(px(ROUND + 4.))
            .border_1()
            .border_color(t.line)
            .bg(t.well)
            .overflow_hidden()
            .child(picture)
            .child(text);
        let columns: usize = if width < 480. { 2 } else { 3 };
        let one = |i: usize| {
            let f = &FEATURES[i];
            let on = i == at;
            div()
                .id(SharedString::from(f.name))
                .debug_selector(move || format!("tour-{i}"))
                .flex()
                .flex_1()
                .flex_basis(px(0.))
                .min_w_0()
                .items_center()
                .gap_2()
                .h(px(t.size.control))
                .px(px(8.))
                .rounded(px(ROUND))
                .when(on, |d| d.bg(t.active))
                .when(!on, |d| d.text_color(t.dim).hover(|d| d.bg(t.hover)))
                .child(icon(f.icon, if on { t.accent } else { t.dim }))
                .child(div().flex_1().min_w_0().truncate().child(f.name))
                .when(self.tour.has(f), |d| d.child(icon("check-small", t.added)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.go_in_tour(i, cx);
                }))
        };
        let all: Vec<_> = (0..FEATURES.len()).collect();
        let rows = all.chunks(columns).map(|row| {
            let empty = columns - row.len();
            div()
                .flex()
                .gap_1()
                .children(row.iter().map(|i| one(*i)))
                .children((0..empty).map(|_| div().flex_1().flex_basis(px(0.)).px(px(8.))))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .debug_selector(|| "tour".into())
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(10.))
            .child(head)
            .child(card)
            .child(div().flex().flex_col().gap(px(2.)).children(rows))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn each_thing_is_told_in_a_few_words() {
        for f in &FEATURES {
            assert!(f.name.chars().count() <= 24, "{}", f.name);
            let about = f.about.chars().count();
            assert!((100..=190).contains(&about), "{}: {about}", f.name);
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
        // A file that makes no sense is as good as none.
        std::fs::write(dir.path().join("mac").join("tour.json"), "[1").unwrap();
        assert_eq!(new().at(), 0);
    }
}
