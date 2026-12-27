//! Files shown as what they are, in the panes: which one opens, and where. The view is
//! `views::preview`.

use std::path::{Path, PathBuf};

use gpui::{App, Context, Entity, Window, prelude::*};
use hefest_core::model::preview::Preview;
use hefest_core::{Axis, PaneId};

use crate::panes::Item;
use crate::views::preview::*;
use crate::workspace::Workspace;
impl Workspace {
    fn previews(&self) -> impl Iterator<Item = &Entity<PreviewView>> {
        self.items().filter_map(|i| match i {
            Item::Preview(p) => Some(p),
            _ => None,
        })
    }

    fn add_preview(
        &mut self,
        path: &Path,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PreviewView>> {
        let kind = Preview::of(path)?;
        let folder = path.parent().unwrap_or(path).to_path_buf();
        let root = self.index.places().of(path).map(|p| p.path.clone());
        let root = root.filter(|_| self.root.is_some());
        let (root, theme) = (root.unwrap_or(folder), self.theme);
        let view = cx.new(|cx| PreviewView::new(path.to_path_buf(), kind, root, theme, cx));
        let events = cx.subscribe_in(&view, window, |this, view, event, window, cx| match event {
            PreviewEvent::Text => this.edit_text_of(view, window, cx),
            PreviewEvent::Web(url) => cx.open_url(url),
            PreviewEvent::Open(path, heading) => {
                this.follow_link(view, path, heading, window, cx);
            }
        });
        self.subscriptions.push(events);
        self.add(Item::Preview(view.clone()), pane, window, cx);
        let text = self.text_of(path, cx);
        view.update(cx, |v, cx| v.load(text, cx));
        Some(view)
    }

    /// The preview that has the focus.
    fn preview(&self) -> Option<&Entity<PreviewView>> {
        match self.current()? {
            Item::Preview(p) => Some(p),
            _ => None,
        }
    }

    /// The file in front, as text or as what it is.
    pub fn file_in_front(&self, cx: &App) -> Option<PathBuf> {
        if let Some(p) = self.preview() {
            return Some(p.read(cx).path().to_path_buf());
        }
        self.editor()?.read(cx).path().cloned()
    }

    /// What an editor has of the file.
    fn text_of(&self, path: &Path, cx: &App) -> Option<String> {
        let is_it = |e: &&Entity<crate::views::editor::EditorView>| {
            e.read(cx).path().is_some_and(|p| p == path)
        };
        let editor = self.editors().find(is_it)?;
        Some(editor.read(cx).doc().text().to_string())
    }

    /// Shows a file in `pane` as what it is. Returns whether there is a way to.
    pub fn open_preview_in(
        &mut self,
        path: &Path,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.add_preview(path, pane, window, cx).is_some()
    }

    /// The tab that shows a file as what it is, if there is one.
    pub fn preview_of(&self, path: &Path, cx: &App) -> Option<Item> {
        let mut all = self.previews();
        let open = all.find(|p| p.read(cx).path() == path)?;
        Some(Item::Preview(open.clone()))
    }

    /// From the text to what it shows, beside it, and back.
    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current().cloned() {
            Some(Item::Preview(p)) if p.read(cx).kind().is_text() => {
                self.edit_text_of(&p, window, cx);
            }
            Some(Item::Editor(e)) => {
                let (path, line) = (e.read(cx).path().cloned(), e.read(cx).place().0);
                let path = path.filter(|p| Preview::of(p).is_some());
                let Some(path) = path else {
                    return self.say("Only Markdown and SVG have a preview".into(), cx);
                };
                if let Some(open) = self.preview_of(&path, cx) {
                    self.show(&open, window, cx);
                } else {
                    let pane = self.pane_beside(window, cx);
                    self.add_preview(&path, pane, window, cx);
                }
                if let Some(Item::Preview(p)) = self.preview_of(&path, cx) {
                    p.update(cx, |p, cx| p.go(Go::Line(line), cx));
                }
            }
            _ => self.say("There is no text to preview here".into(), cx),
        }
    }

    fn edit_text_of(
        &mut self,
        view: &Entity<PreviewView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = view.read(cx).path().to_path_buf();
        self.open_text(&path, window, cx);
    }

    /// Markdown as its readers see it, anything else as it opens.
    pub fn read_text(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if Preview::of(path) != Some(Preview::Markdown) {
            return self.open_file(path, window, cx);
        }
        match self.preview_of(path, cx) {
            Some(open) => self.show(&open, window, cx),
            None => {
                let pane = self.main_pane();
                self.add_preview(path, pane, window, cx);
            }
        }
    }

    fn follow_link(
        &mut self,
        from: &Entity<PreviewView>,
        path: &Path,
        heading: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let heading = || Go::Heading(heading.to_string());
        if path == from.read(cx).path() {
            return from.update(cx, |p, cx| p.go(heading(), cx));
        }
        if path.is_dir() {
            return cx.reveal_path(path);
        }
        if !path.is_file() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            return self.warn(format!("There is no {name}"), cx);
        }
        // From one text to the next, as in a browser.
        if Preview::of(path) != Some(Preview::Markdown) {
            return self.open_file(path, window, cx);
        }
        match self.preview_of(path, cx) {
            Some(open) => self.show(&open, window, cx),
            None => {
                let pane = self.pane_of(&Item::Preview(from.clone()));
                let pane = pane.unwrap_or(self.focused);
                self.add_preview(path, pane, window, cx);
            }
        }
        if let Some(Item::Preview(p)) = self.preview_of(path, cx) {
            p.update(cx, |p, cx| p.go(heading(), cx));
        }
    }

    /// Previews follow what is typed.
    pub fn preview_edits(&self, path: &Path, cx: &mut Context<Self>) {
        let showing = |p: &&Entity<PreviewView>| p.read(cx).path() == path;
        let all: Vec<_> = self.previews().filter(showing).cloned().collect();
        if all.is_empty() {
            return;
        }
        let text = self.text_of(path, cx);
        for p in all {
            p.update(cx, |p, cx| p.load(text.clone(), cx));
        }
    }

    /// A file changed on disk.
    pub fn preview_changes(&self, path: &Path, cx: &mut Context<Self>) {
        // What an editor has is newer, and it tells itself.
        let edited = self.text_of(path, cx).is_some();
        for p in self.previews().cloned().collect::<Vec<_>>() {
            if !edited || p.read(cx).path() != path {
                p.update(cx, |p, cx| p.changed(path, cx));
            }
        }
    }

    /// The pane to the right of this one, or a new one there.
    fn pane_beside(&mut self, _: &mut Window, _: &mut Context<Self>) -> PaneId {
        let from = self.main_pane();
        let all = hefest_core::Rect::new(0, 0, 1000, 1000);
        let right = hefest_core::model::layout::neighbor(
            &self.tree.rects(all),
            from,
            hefest_core::Dir::Right,
        );
        let result = self.result_pane().filter(|_| self.lays_agents());
        let right = right.filter(|id| Some(*id) != result);
        if let Some(id) = right.filter(|id| !self.only_agents(*id)) {
            return id;
        }
        let id = self.new_pane();
        self.tree.split(from, Axis::Horizontal, id);
        self.zoomed = false;
        id
    }
}
