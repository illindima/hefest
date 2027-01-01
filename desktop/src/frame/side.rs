//! The sidebar: five sections, and the files.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, ClipboardItem, Context, MouseButton, MouseDownEvent, SharedString, Window, div,
    prelude::*, px, uniform_list,
};
use hefest_core::config::FilesShown;
use hefest_core::model::files::Places;
use hefest_fs::FsBatch;
use hefest_fs::ops::{self, Done};

use crate::base::actions::*;
use crate::base::platform::{FILE_MANAGER, keys};
use crate::base::tree::Row;
use crate::base::ui::{empty, icon, panel_head, tip, tool_button};
use crate::panes::CORNER;
use crate::workspace::Workspace;
use crate::workspace::picker::Choice;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Debug)]
pub enum Section {
    Files,
    Search,
    Git,
    Trees,
    Agents,
    Brain,
    Tasks,
}

impl Section {
    /// Its icon, name and shortcut.
    pub fn look(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Section::Files => ("folder-big", "Files", "⇧⌘E"),
            Section::Search => ("search-big", "Search", "⌥⇧⌘F"),
            Section::Git => ("changes-big", "Changes", "⌃⇧G"),
            Section::Trees => ("trees-big", "Worktrees", "⌥⌘W"),
            Section::Agents => ("agent-big", "Agents", "⇧⌘A"),
            Section::Brain => ("brain-big", "Brain", "⇧⌘B"),
            Section::Tasks => ("tasks-big", "Tasks", "⌥⌘T"),
        }
    }
}

impl Workspace {
    pub fn show_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.put_away(cx);
        self.show_side();
        self.section = section;
        self.tried(match section {
            Section::Search => "SearchInTab",
            Section::Brain => "ShowBrain",
            Section::Tasks => "ShowTasks",
            Section::Git => "ShowGit",
            Section::Trees => "Worktrees",
            Section::Agents => "ShowAgents",
            Section::Files => "",
        });
        match section {
            Section::Search => self.focus_search(window, cx),
            Section::Brain => {
                self.load_brain(cx);
                window.focus(&self.brain.input_focus(cx), cx);
            }
            Section::Tasks => {
                self.watch_tickets(cx);
                window.focus(&self.tickets.input_focus(cx), cx);
            }
            Section::Git => {
                self.refresh_git(cx);
                window.focus(&self.git.message_focus(cx), cx);
            }
            Section::Trees => {
                let view = self.board(window, cx);
                self.look_at_board(&view, cx);
                self.focus_back(window, cx);
            }
            // The field that had the keyboard may be gone, and no key would work without it.
            Section::Files | Section::Agents => self.focus_back(window, cx),
        }
        cx.notify();
    }

    /// Gives the keyboard to the pane in front, unless it is there already.
    fn focus_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.current().map(|i| i.focus(cx));
        if !front.is_some_and(|f| f.contains_focused(window, cx)) {
            self.focus_pane(self.focused, window, cx);
        }
    }

    // ---- file operations ---------------------------------------------------------------

    fn file_op(
        &mut self,
        op: impl FnOnce(&Places) -> std::io::Result<Done> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.root.is_none() {
            return;
        }
        let places = self.index.places().clone();
        self.job(
            move || op(&places),
            |this, result, window, cx| match result {
                Ok(done) => {
                    this.on_fs(FsBatch::Changes(done.changes), cx);
                    this.look_beside(cx);
                    if let Some((from, to)) = &done.moved {
                        this.follow(from, to, cx);
                    }
                    if let Some(path) = &done.open {
                        this.open_file(path, window, cx);
                    }
                    this.say(done.message, cx);
                }
                Err(e) => this.warn(e.to_string(), cx),
            },
            cx,
        );
    }

    /// Open editors go along when their file moves.
    fn follow(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let editors: Vec<_> = self.editors().cloned().collect();
        for e in editors {
            e.update(cx, |e, cx| {
                if let Some(rest) = e.path().and_then(|p| p.strip_prefix(from).ok()) {
                    let new = if rest.as_os_str().is_empty() {
                        to.to_path_buf()
                    } else {
                        to.join(rest)
                    };
                    e.set_path(new, cx);
                }
            });
        }
    }

    /// Unsaved edits under `path` would be lost, or saved back to the old place.
    fn has_unsaved(&mut self, path: &Path, doing: &str, cx: &mut Context<Self>) -> bool {
        let name = self.unsaved(cx).iter().find_map(|e| {
            let doc = &e.read(cx).doc();
            let inside = doc.path.as_ref().is_some_and(|p| p.starts_with(path));
            inside.then(|| doc.display_name())
        });
        if let Some(name) = &name {
            self.warn(
                format!("{name} has unsaved changes. Save or undo them before {doing}."),
                cx,
            );
        }
        name.is_some()
    }

    /// Asks for a new file's path; ending it with `/` makes a folder.
    pub fn new_file(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.root.is_none() {
            self.warn("Open a folder first".into(), cx);
            return;
        }
        let start = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        let end = start.len();
        self.ask_text(
            "Path of the new file",
            &start,
            end..end,
            "Missing folders are created. End with / to create a folder.",
            |this, text, _, cx| this.file_op(move |root| ops::create(root, &text), cx),
            window,
            cx,
        );
    }

    fn rename_path(
        &mut self,
        rel: String,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = rel.rfind('/').map_or(0, |i| i + 1);
        let end = rel[name..].rfind('.').filter(|i| *i > 0);
        let end = end.map_or(rel.len(), |i| name + i);
        let from = rel.clone();
        self.ask_text(
            if copy { "Copy to" } else { "Move or rename to" },
            &rel,
            name..end,
            "",
            move |this, to, _, cx| {
                let from = from.clone();
                if to == from
                    || (!copy && this.has_unsaved(&this.index.abs(&from), "moving it", cx))
                {
                    return;
                }
                if copy {
                    this.file_op(move |root| ops::copy(root, &from, &to), cx);
                } else {
                    this.file_op(move |root| ops::rename(root, &from, &to), cx);
                }
            },
            window,
            cx,
        );
    }

    fn delete_path(&mut self, rel: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_unsaved(&self.index.abs(&rel), "deleting it", cx) {
            return;
        }
        let folder = self.index.abs(&rel).is_dir();
        let detail = if folder {
            "Everything in the folder is deleted. This cannot be undone."
        } else {
            "This cannot be undone."
        };
        self.confirm(
            &format!("Delete {rel}?"),
            detail,
            "Delete",
            move |this, _, cx| this.file_op(move |root| ops::delete(root, &rel), cx),
            window,
            cx,
        );
    }

    /// Menu entries for any file or folder.
    pub fn path_menu(&self, path: &Path) -> Vec<Choice> {
        let (abs, shown): (PathBuf, PathBuf) = (path.into(), path.into());
        let rel = self.index.rel(path);
        let mut menu = vec![
            Choice::new(
                "folder",
                format!("Show in {FILE_MANAGER}"),
                move |_, _, cx| {
                    cx.reveal_path(&shown);
                },
            )
            .apart(),
        ];
        if let Some(rel) = rel {
            menu.push(Choice::new(
                "copy",
                "Copy relative path",
                move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(rel.clone()));
                },
            ));
        }
        menu.push(Choice::new("copy", "Copy full path", move |_, _, cx| {
            let text = abs.to_string_lossy().into_owned();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }));
        menu
    }

    fn row_menu(&self, row: &Row) -> Vec<Choice> {
        let rel = row.path.clone();
        let folder = if row.folder.is_some() {
            rel.clone()
        } else {
            rel.rsplit_once('/').map_or("", |p| p.0).to_string()
        };
        let new = Choice::new("plus", "New file or folder…", move |w, window, cx| {
            w.new_file(&folder, window, cx);
        });
        if row.place {
            return self.place_menu(&rel, new);
        }
        let [moved, copied, gone] = std::array::from_fn(|_| rel.clone());
        let sent = self.index.places().mention(&self.index.abs(&rel));
        let mut menu = vec![
            new,
            Choice::new("edit", "Move or rename…", move |w, window, cx| {
                w.rename_path(moved.clone(), false, window, cx);
            }),
            Choice::new("copy", "Copy…", move |w, window, cx| {
                w.rename_path(copied.clone(), true, window, cx);
            }),
            Choice::new("agent", "Send to an agent", move |w, window, cx| {
                w.send_text(format!("@{sent} "), window, cx);
            }),
        ];
        menu.extend(self.path_menu(&self.index.abs(&row.path)));
        menu.push(
            Choice::new("trash", "Delete…", move |w, window, cx| {
                w.delete_path(gone.clone(), window, cx);
            })
            .apart(),
        );
        menu
    }

    /// Of one of the folders that are open together.
    fn place_menu(&self, name: &str, new: Choice) -> Vec<Choice> {
        let path = self.index.abs(name);
        let mut menu = vec![new];
        let here = path.clone();
        menu.push(Choice::new(
            "terminal",
            "Open a terminal here",
            move |w, window, cx| w.terminal_in(here.clone(), window, cx),
        ));
        menu.extend(self.path_menu(&path));
        if self.root.as_ref() != Some(&path) {
            let title = format!("Take {name} out");
            menu.push(Choice::new("close", title, move |w, window, cx| {
                w.remove_folder(&path, window, cx);
            }));
        }
        menu
    }

    /// What the explorer shows beside the project's own files.
    fn shown_menu(&self) -> Vec<Choice> {
        let all = [
            (
                FilesShown::Hidden,
                "Hidden files and folders",
                "Names that begin with a dot, such as .github and .venv",
            ),
            (
                FilesShown::Ignored,
                "Files and folders git ignores",
                "Such as node_modules. Search leaves them out",
            ),
        ];
        let one = |(what, title, about): (FilesShown, &str, &str)| {
            let mut choice = Choice::new("eye", title, move |w, _, cx| w.switch_shown(what, cx));
            choice.detail = about.into();
            choice.on = Some(self.config.files.get(what));
            if what == FilesShown::Hidden {
                choice.hint = keys("⇧⌘.");
            }
            choice
        };
        all.map(one).into()
    }

    // ---- drawing -----------------------------------------------------------------------

    fn file_row(&self, row: &Row, shown: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let change = self.change_of(&row.path);
        let color = match change {
            Some(c) => t.change(c),
            // Its repository is in the panel of changes.
            None if row.place => t.text,
            None if row.ignored => t.dim,
            None if row.folder.is_some() && self.has_changes(&row.path) => t.modified,
            None => t.text,
        };
        let (image, tint) = match row.folder {
            Some(_) => ("folder", t.dim),
            None => t.file(&row.path),
        };
        let (path, menu, is_folder) = (row.path.clone(), row.clone(), row.folder.is_some());
        let line = div()
            .id(SharedString::from(row.path.clone()))
            .flex()
            .items_center()
            .gap_1()
            .h(px(t.size.files_row))
            .w_full()
            .text_size(px(t.size.files))
            .pl(px(1. + 18. * row.depth as f32))
            .pr_2()
            .rounded_md()
            .hover(|d| d.bg(t.hover))
            .when(shown == Some(&row.path), |d| d.bg(t.active))
            .child(match row.folder {
                Some(true) => icon("down", t.dim),
                Some(false) => icon("right", t.dim),
                None => icon("right", gpui::transparent_black()),
            })
            .child(icon(image, tint))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .when(row.place, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .child(SharedString::from(row.name().to_string())),
            )
            .children(change.map(|c| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(t.change(c))
                    .child(c.letter().to_string())
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if is_folder {
                    if !this.open_folders.remove(&path) {
                        this.open_folders.insert(path.clone());
                    }
                    this.relist(cx);
                } else {
                    this.open_file(&this.index.abs(&path), window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let choices = this.row_menu(&menu);
                    this.open_menu(e.position, choices, cx);
                }),
            );
        div().w_full().px_2().child(line).into_any_element()
    }

    fn draw_files(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let rows = self.rows.clone();
        let shown = self.file_in_front(cx).and_then(|p| self.index.rel(&p));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                panel_head("Files", t)
                    .child(
                        tool_button("new-file", "plus", t)
                            .tooltip(tip("New file or folder", "⌘N", t))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_file("", window, cx);
                            })),
                    )
                    .child(
                        tool_button("shown", "eye", t)
                            .debug_selector(|| "files-shown".into())
                            .when(self.menu.is_none(), |d| {
                                d.tooltip(tip("Hidden and ignored files and folders", "", t))
                            })
                            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                                let menu = this.shown_menu();
                                let size = this.theme.size;
                                let below = px(size.bar + size.head - 4.);
                                let at = gpui::point(e.position().x, below);
                                this.open_menu(at, menu, cx);
                            })),
                    )
                    .child(
                        tool_button("fold", "fold", t)
                            .tooltip(tip("Close all folders", "", t))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_folders.clear();
                                this.relist(cx);
                            })),
                    ),
            )
            .when(rows.is_empty(), |d| {
                d.child(empty(
                    if self.root.is_some() {
                        keys("No files yet. ⌘N makes one.")
                    } else {
                        keys("Open a folder to see its files. ⌘O chooses one.")
                    },
                    t,
                ))
            })
            .child(
                uniform_list(
                    "tree",
                    rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        rows[range]
                            .iter()
                            .map(|r| this.file_row(r, shown.as_deref(), cx))
                            .collect()
                    }),
                )
                .track_scroll(&self.tree_scroll)
                .flex_1()
                .pb_2(),
            )
    }

    /// The keyboard goes back to the panes if it was in the panel.
    pub fn hide_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_side();
        self.focus_back(window, cx);
        cx.notify();
    }

    pub fn draw_side(
        &self,
        corner: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let section = match self.section {
            Section::Files => self.draw_files(cx).into_any_element(),
            Section::Search => self.draw_search(window, cx).into_any_element(),
            Section::Git => self.draw_git(window, cx).into_any_element(),
            Section::Trees => self.draw_trees(cx),
            Section::Agents => self.draw_agents(cx).into_any_element(),
            Section::Brain => self.draw_brain(window, cx).into_any_element(),
            Section::Tasks => self.draw_tickets(window, cx).into_any_element(),
        };
        // On top of whatever the section has in its head.
        let hide = tool_button("hide-side", "close", t)
            .debug_selector(|| "hide-side".into())
            .absolute()
            .top(px((t.size.head - t.size.button) / 2.))
            .right_2()
            .tooltip(tip("Hide this panel", "⌘B", t))
            .on_click(cx.listener(|this, _, window, cx| this.hide_sidebar(window, cx)));
        div()
            .overflow_hidden()
            .bg(t.well)
            .when(corner, |d| d.rounded_tl(px(CORNER)))
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(section)
                    .child(hide),
            )
    }

    /// Opens any file of the folder by name.
    pub fn quick_open(&mut self, _: &QuickOpen, window: &mut Window, cx: &mut Context<Self>) {
        self.tried("QuickOpen");
        self.search_everywhere(crate::workspace::picker::Tab::Files, "", window, cx);
    }
}
