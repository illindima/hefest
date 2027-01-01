//! The file tree: the workspace index shown as collapsible directories.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use hefest_core::config::{FilesConfig, FilesShown};
use hefest_core::model::files::{Beside, FileIndex};
use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_tui_state::{Action, PromptKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::pane::{Pane, PaneMsg, PaneOutcome, RenderCtx, Request};

#[derive(Debug, Default)]
struct DirNode {
    dirs: BTreeMap<String, DirNode>,
    files: Vec<String>,
}

impl DirNode {
    fn build(files: &[&str]) -> Self {
        let mut root = DirNode::default();
        for f in files {
            let mut node = &mut root;
            let mut parts = f.split('/').peekable();
            while let Some(part) = parts.next() {
                if parts.peek().is_some() {
                    node = node.dirs.entry(part.to_string()).or_default();
                } else if !part.is_empty() {
                    // Of a folder whose files are not known, only its name is there.
                    node.files.push(part.to_string());
                }
            }
        }
        root
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    depth: usize,
    name: String,
    rel: String,
    is_dir: bool,
    expanded: bool,
    /// Git ignores it.
    ignored: bool,
}

#[derive(Debug, Default)]
pub struct FileTreePane {
    index: Option<Arc<FileIndex>>,
    root: DirNode,
    built_version: u64,
    expanded: HashSet<String>,
    rows: Vec<Row>,
    selected: usize,
    scroll: usize,
    height: usize,
    /// Where the rows were drawn last frame, for mouse hits.
    area: Rect,
    /// Scroll to the selection at the next render (after keyboard moves, not the wheel).
    reveal: bool,
    /// The file to go to; it may not be listed yet.
    wanted: Option<PathBuf>,
    shown: FilesConfig,
    /// What is in the unfolded folders, if what git ignores is shown.
    beside: Beside,
    /// Other folders are unfolded since that was asked.
    due: bool,
}

impl FileTreePane {
    pub fn new() -> Self {
        Self::default()
    }

    fn rebuild_rows(&mut self) {
        let keep = self.rows.get(self.selected).map(|r| r.rel.clone());
        let mut rows = Vec::new();
        flatten(&self.root, "", 0, &self.expanded, &mut rows);
        if let Some(index) = self.index.as_ref().filter(|_| self.shown.looks()) {
            for row in &mut rows {
                let place = index.places().many() && row.depth == 0;
                row.ignored = !place && !index.knows(&row.rel);
            }
        }
        self.rows = rows;
        if let Some(keep) = keep
            && let Some(i) = self.rows.iter().position(|r| r.rel == keep)
        {
            self.selected = i;
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        self.reveal = true;
    }

    fn set_index(&mut self, index: Arc<FileIndex>) {
        if self.index.as_ref().is_some_and(|i| Arc::ptr_eq(i, &index))
            && self.built_version == index.version()
        {
            return;
        }
        let places = index.places();
        let before = self.index.as_ref().map(|i| i.places());
        if before != Some(places) {
            // Other folders are open: what was unfolded stays so under its new name.
            if let Some(before) = before {
                let old = std::mem::take(&mut self.expanded);
                let new = old.iter().filter_map(|rel| places.renamed(before, rel));
                self.expanded = new.collect();
            }
            if places.many() {
                let names = places.all().iter().map(|p| p.name.clone());
                self.expanded.extend(names);
            }
        }
        self.built_version = index.version();
        self.index = Some(index);
        self.rebuild();
        self.go_to_wanted();
    }

    fn rebuild(&mut self) {
        let Some(index) = &self.index else {
            return;
        };
        self.root = DirNode::build(&index.shown(&self.beside, self.shown));
        // One without files is there too.
        let places = index.places();
        for place in places.all().iter().filter(|_| places.many()) {
            self.root.dirs.entry(place.name.clone()).or_default();
        }
        self.due = true;
        self.rebuild_rows();
    }

    /// `outcome`, or a question about the folders that are unfolded now.
    fn ask(&mut self, outcome: PaneOutcome) -> PaneOutcome {
        let free = outcome == PaneOutcome::Consumed && self.index.is_some();
        if !free || !std::mem::take(&mut self.due) || !self.shown.looks() {
            return outcome;
        }
        let folders = self.expanded.iter().cloned().collect();
        PaneOutcome::Request(Request::LookBeside(folders))
    }

    /// Opens the folders the wanted file is in, and selects it.
    fn go_to_wanted(&mut self) {
        let (Some(path), Some(index)) = (&self.wanted, &self.index) else {
            return;
        };
        let Some(rel) = index.rel(path).filter(|rel| index.contains(rel)) else {
            return;
        };
        self.wanted = None;
        let folders = rel.match_indices('/').map(|(i, _)| rel[..i].to_string());
        self.expanded.extend(folders);
        self.due = true;
        self.rebuild_rows();
        if let Some(i) = self.rows.iter().position(|r| r.rel == rel) {
            self.selected = i;
        }
    }

    fn toggle(&mut self, i: usize) {
        let Some(row) = self.rows.get(i) else { return };
        if !self.expanded.remove(&row.rel) {
            self.expanded.insert(row.rel.clone());
        }
        self.due = true;
        self.rebuild_rows();
    }

    fn activate(&mut self) -> PaneOutcome {
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return PaneOutcome::Consumed;
        };
        if row.is_dir {
            self.toggle(self.selected);
            PaneOutcome::Consumed
        } else if let Some(index) = &self.index {
            // The file opens beside the tree; the tree keeps focus, so browsing goes on.
            PaneOutcome::Action(Action::ShowFile(index.abs(&row.rel)))
        } else {
            PaneOutcome::Consumed
        }
    }

    /// The folder new files go in: the selected folder, or the selected file's folder,
    /// as a workspace-relative prefix ending in `/` (empty for the workspace itself).
    fn target_dir(&self) -> String {
        match self.rows.get(self.selected) {
            Some(r) if r.is_dir => format!("{}/", r.rel),
            Some(r) => r
                .rel
                .rsplit_once('/')
                .map_or_else(String::new, |(dir, _)| format!("{dir}/")),
            None => String::new(),
        }
    }

    /// Opens the prompt for a file operation on the selected row.
    fn file_op(&self, key: char) -> PaneOutcome {
        if key == 'a' {
            return PaneOutcome::Action(Action::OpenPrompt {
                kind: PromptKind::NewFile,
                text: self.target_dir(),
            });
        }
        let Some(row) = self.rows.get(self.selected) else {
            return PaneOutcome::Consumed;
        };
        let rel = row.rel.clone();
        let (kind, text) = match key {
            'r' => (PromptKind::MovePath { from: rel.clone() }, rel),
            'c' => (PromptKind::CopyPath { from: rel.clone() }, rel),
            _ => (PromptKind::DeletePath { rel }, String::new()),
        };
        PaneOutcome::Action(Action::OpenPrompt { kind, text })
    }

    fn collapse_or_parent(&mut self) {
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        if row.is_dir && row.expanded {
            self.toggle(self.selected);
        } else if let Some((parent, _)) = row.rel.rsplit_once('/')
            && let Some(i) = self.rows.iter().position(|r| r.rel == parent)
        {
            self.selected = i;
        }
    }
}

fn flatten(
    node: &DirNode,
    prefix: &str,
    depth: usize,
    expanded: &HashSet<String>,
    out: &mut Vec<Row>,
) {
    for (name, child) in &node.dirs {
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let open = expanded.contains(&rel);
        out.push(Row {
            depth,
            name: name.clone(),
            rel: rel.clone(),
            is_dir: true,
            expanded: open,
            ignored: false,
        });
        if open {
            flatten(child, &rel, depth + 1, expanded, out);
        }
    }
    for name in &node.files {
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        out.push(Row {
            depth,
            name: name.clone(),
            rel,
            is_dir: false,
            expanded: false,
            ignored: false,
        });
    }
}

impl Pane for FileTreePane {
    fn kind(&self) -> PaneKind {
        PaneKind::FileTree
    }

    fn title(&self) -> String {
        match &self.index {
            Some(i) => {
                format!("Files: {}", i.places().title())
            }
            None => "Files".to_string(),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        self.height = usize::from(area.height);
        if self.index.is_none() {
            Line::styled("Indexing…", t.dimmed()).render(area, buf);
            return;
        }
        if self.rows.is_empty() {
            Line::styled("No files", t.dimmed()).render(area, buf);
            return;
        }
        let h = self.height.max(1);
        self.area = area;
        if self.reveal {
            if self.selected < self.scroll {
                self.scroll = self.selected;
            } else if self.selected >= self.scroll + h {
                self.scroll = self.selected + 1 - h;
            }
            self.reveal = false;
        }
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(h));
        let (open, closed) = if ctx.glyphs.unicode {
            ("▾ ", "▸ ")
        } else {
            ("- ", "+ ")
        };
        for (row_i, row) in self.rows.iter().enumerate().skip(self.scroll).take(h) {
            let y = area.y + (row_i - self.scroll) as u16;
            let line_area = Rect::new(area.x, y, area.width, 1);
            let selected = row_i == self.selected;
            let base = if selected && ctx.focused {
                Style::new()
                    .bg(t.selection_bg)
                    .fg(t.fg)
                    .add_modifier(Modifier::BOLD)
            } else if selected {
                Style::new().bg(t.selection_bg).fg(t.fg)
            } else {
                t.text()
            };
            buf.set_style(line_area, base);
            let indent = "  ".repeat(row.depth);
            let (icon, name_style) = if row.is_dir {
                (if row.expanded { open } else { closed }, base.fg(t.accent))
            } else {
                ("  ", base)
            };
            let name_style = match row.ignored {
                true => name_style.fg(t.dim),
                false => name_style,
            };
            Line::from(vec![
                Span::styled(indent, base),
                Span::styled(icon, base.fg(t.dim)),
                Span::styled(row.name.as_str(), name_style),
            ])
            .render(line_area, buf);
        }
    }

    fn handle_mouse(&mut self, mouse: Mouse, _clicks: u8) -> PaneOutcome {
        match mouse.kind {
            MouseKind::ScrollDown => self.scroll += 3,
            MouseKind::ScrollUp => self.scroll = self.scroll.saturating_sub(3),
            MouseKind::Down(MouseButton::Left) => {
                if !self.area.contains((mouse.x, mouse.y).into()) {
                    return PaneOutcome::Consumed;
                }
                let i = self.scroll + usize::from(mouse.y - self.area.y);
                if i < self.rows.len() {
                    // One click opens a file or toggles a folder.
                    self.selected = i;
                    let outcome = self.activate();
                    return self.ask(outcome);
                }
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if key.mods.ctrl || key.mods.alt {
            return PaneOutcome::Ignored;
        }
        self.reveal = true;
        let last = self.rows.len().saturating_sub(1);
        let page = self.height.max(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::PageDown => self.selected = (self.selected + page).min(last),
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.selected = last,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l' | 'o') => {
                let outcome = self.activate();
                return self.ask(outcome);
            }
            KeyCode::Char(c @ ('.' | 'i')) => {
                let what = match c {
                    '.' => FilesShown::Hidden,
                    _ => FilesShown::Ignored,
                };
                return PaneOutcome::Action(Action::SwitchFilesShown(what));
            }
            KeyCode::Char(' ') => {
                if self.rows.get(self.selected).is_some_and(|r| r.is_dir) {
                    self.toggle(self.selected);
                } else {
                    return self.activate();
                }
            }
            KeyCode::Left | KeyCode::Char('h') => self.collapse_or_parent(),
            KeyCode::Char(c @ ('a' | 'r' | 'c' | 'd')) => return self.file_op(c),
            KeyCode::Delete => return self.file_op('d'),
            _ => return PaneOutcome::Ignored,
        }
        self.ask(PaneOutcome::Consumed)
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::Index(index) => {
                self.set_index(index);
                self.ask(PaneOutcome::Consumed)
            }
            PaneMsg::Shown(shown) => {
                if self.shown != shown {
                    self.shown = shown;
                    self.beside.clear();
                    self.rebuild();
                }
                self.ask(PaneOutcome::Consumed)
            }
            PaneMsg::Beside(beside) => {
                if self.shown.looks() && self.beside != beside {
                    self.beside = beside;
                    self.rebuild();
                    self.due = false;
                }
                PaneOutcome::Consumed
            }
            PaneMsg::Front(path) => {
                self.wanted = Some(path);
                self.go_to_wanted();
                self.ask(PaneOutcome::Consumed)
            }
            _ => PaneOutcome::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> FileTreePane {
        let mut idx = FileIndex::empty(PathBuf::from("/w"));
        for f in ["src/main.rs", "src/ui/view.rs", "Cargo.toml", "README.md"] {
            idx.insert(f.to_string());
        }
        let mut p = FileTreePane::new();
        p.on_message(PaneMsg::Index(Arc::new(idx)));
        p
    }

    fn names(p: &FileTreePane) -> Vec<String> {
        p.rows
            .iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.name))
            .collect()
    }

    #[test]
    fn hidden_and_ignored_files_show_when_asked() {
        let mut idx = FileIndex::empty(PathBuf::from("/w"));
        for f in ["src/main.rs", ".github/ci.yml", "Cargo.toml"] {
            idx.insert(f.to_string());
        }
        let mut p = FileTreePane::new();
        let folders = |all: &[&str]| all.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let look = |f: &[&str]| PaneOutcome::Request(Request::LookBeside(folders(f)));
        assert_eq!(p.on_message(PaneMsg::Index(Arc::new(idx))), look(&[]));
        assert_eq!(names(&p), [".github", "src", "Cargo.toml"]);
        // Hidden folders are there though git ignores them.
        let root = (String::new(), folders(&[".venv/", "src/", "target/"]));
        p.on_message(PaneMsg::Beside(Beside::from([root])));
        assert_eq!(names(&p), [".github", ".venv", "src", "Cargo.toml"]);
        assert!(p.rows[1].ignored && !p.rows[0].ignored);
        let out = p.handle_key(Key::plain(KeyCode::Char('.')));
        let asked = Action::SwitchFilesShown(FilesShown::Hidden);
        assert_eq!(out, PaneOutcome::Action(asked));
        let shown = FilesConfig {
            hidden: false,
            ignored: true,
        };
        assert_eq!(p.on_message(PaneMsg::Shown(shown)), look(&[]));
        let root = (String::new(), folders(&["src/", "target/", "Cargo.toml"]));
        p.on_message(PaneMsg::Beside(Beside::from([root.clone()])));
        assert_eq!(names(&p), ["src", "target", "Cargo.toml"]);
        assert!(p.rows[1].ignored && !p.rows[0].ignored);
        // Unfolded, it is read.
        p.handle_key(Key::plain(KeyCode::Down));
        assert_eq!(p.handle_key(Key::plain(KeyCode::Enter)), look(&["target"]));
        let inside = (
            "target".to_string(),
            folders(&["target/debug/", "target/a"]),
        );
        p.on_message(PaneMsg::Beside(Beside::from([root, inside])));
        assert_eq!(names(&p), ["src", "target", "  debug", "  a", "Cargo.toml"]);
        assert_eq!(
            p.handle_key(Key::plain(KeyCode::Down)),
            PaneOutcome::Consumed
        );
    }

    #[test]
    fn dirs_first_then_expand_and_open() {
        let mut p = tree();
        assert_eq!(names(&p), vec!["src", "Cargo.toml", "README.md"]);
        assert_eq!(
            p.handle_key(Key::plain(KeyCode::Enter)),
            PaneOutcome::Request(Request::LookBeside(vec!["src".into()]))
        );
        assert_eq!(
            names(&p),
            vec!["src", "  ui", "  main.rs", "Cargo.toml", "README.md"]
        );
        p.handle_key(Key::char('j'));
        p.handle_key(Key::char('l'));
        p.handle_key(Key::char('j'));
        assert_eq!(
            p.handle_key(Key::plain(KeyCode::Enter)),
            PaneOutcome::Action(Action::ShowFile(
                PathBuf::from("/w").join("src").join("ui").join("view.rs")
            ))
        );
        // h on a file goes to its parent, h on an open dir collapses it.
        p.handle_key(Key::char('h'));
        assert_eq!(p.rows[p.selected].rel, "src/ui");
        p.handle_key(Key::char('h'));
        assert_eq!(
            names(&p),
            vec!["src", "  ui", "  main.rs", "Cargo.toml", "README.md"]
        );
    }

    #[test]
    fn mouse_click_toggles_and_opens_wheel_scrolls() {
        let mut p = tree();
        p.area = Rect::new(10, 5, 20, 3);
        let click = |y| Mouse {
            kind: MouseKind::Down(MouseButton::Left),
            x: 12,
            y,
            mods: Default::default(),
        };
        p.handle_mouse(click(5), 1); // "src"
        assert_eq!(
            names(&p),
            vec!["src", "  ui", "  main.rs", "Cargo.toml", "README.md"]
        );
        let out = p.handle_mouse(click(7), 1); // "  main.rs"
        assert_eq!(
            out,
            PaneOutcome::Action(Action::ShowFile(
                PathBuf::from("/w").join("src").join("main.rs")
            ))
        );
        p.handle_mouse(
            Mouse {
                kind: MouseKind::ScrollDown,
                x: 12,
                y: 6,
                mods: Default::default(),
            },
            1,
        );
        assert_eq!(p.scroll, 3);
        // The next click maps through the scroll offset: row 0 of the view is "Cargo.toml".
        let out = p.handle_mouse(click(5), 1);
        assert!(
            matches!(out, PaneOutcome::Action(Action::ShowFile(ref path)) if path.ends_with("Cargo.toml"))
        );
    }

    #[test]
    fn selection_survives_index_updates() {
        let mut p = tree();
        p.handle_key(Key::plain(KeyCode::End));
        assert_eq!(p.rows[p.selected].rel, "README.md");
        let mut idx = (**p.index.as_ref().unwrap()).clone();
        idx.insert("AAA.txt".to_string());
        p.on_message(PaneMsg::Index(Arc::new(idx)));
        assert_eq!(p.rows[p.selected].rel, "README.md");
    }

    #[test]
    fn it_goes_to_the_file_in_front() {
        let front = |p: &mut FileTreePane, rel: &str| {
            p.on_message(PaneMsg::Front(PathBuf::from("/w").join(rel)));
            p.rows[p.selected].rel.clone()
        };
        let mut p = tree();
        assert_eq!(front(&mut p, "src/ui/view.rs"), "src/ui/view.rs");
        assert_eq!(names(&p)[..3], ["src", "  ui", "    view.rs"]);
        // One that is not listed changes nothing, until it is.
        assert_eq!(front(&mut p, "docs/new.md"), "src/ui/view.rs");
        let mut idx = (**p.index.as_ref().unwrap()).clone();
        idx.insert("docs/new.md".to_string());
        p.on_message(PaneMsg::Index(Arc::new(idx)));
        assert_eq!(p.rows[p.selected].rel, "docs/new.md");
        // Only once: then the selection is the user's.
        p.handle_key(Key::plain(KeyCode::Home));
        let idx = (**p.index.as_ref().unwrap()).clone();
        p.on_message(PaneMsg::Index(Arc::new(idx)));
        assert_eq!(p.rows[p.selected].rel, "docs");
    }

    fn prompt(out: PaneOutcome) -> (PromptKind, String) {
        match out {
            PaneOutcome::Action(Action::OpenPrompt { kind, text }) => (kind, text),
            other => panic!("not a prompt: {other:?}"),
        }
    }

    #[test]
    fn file_operations_start_from_the_selection() {
        let mut p = tree();
        let key = |c| Key::plain(KeyCode::Char(c));
        // On a folder, new files go inside it.
        assert_eq!(
            prompt(p.handle_key(key('a'))),
            (PromptKind::NewFile, "src/".into())
        );
        // On a file inside it, too.
        p.handle_key(Key::plain(KeyCode::Enter));
        p.handle_key(key('j'));
        p.handle_key(key('j'));
        assert_eq!(p.rows[p.selected].rel, "src/main.rs");
        assert_eq!(
            prompt(p.handle_key(key('a'))),
            (PromptKind::NewFile, "src/".into())
        );
        // At the top level, in the workspace itself.
        p.handle_key(Key::plain(KeyCode::End));
        assert_eq!(
            prompt(p.handle_key(key('a'))),
            (PromptKind::NewFile, String::new())
        );
        assert_eq!(
            prompt(p.handle_key(key('r'))),
            (
                PromptKind::MovePath {
                    from: "README.md".into()
                },
                "README.md".into()
            )
        );
        assert_eq!(
            prompt(p.handle_key(key('c'))),
            (
                PromptKind::CopyPath {
                    from: "README.md".into()
                },
                "README.md".into()
            )
        );
        let delete = (
            PromptKind::DeletePath {
                rel: "README.md".into(),
            },
            String::new(),
        );
        assert_eq!(prompt(p.handle_key(key('d'))), delete);
        assert_eq!(prompt(p.handle_key(Key::plain(KeyCode::Delete))), delete);
    }
}
