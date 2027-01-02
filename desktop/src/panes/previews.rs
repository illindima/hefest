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
    pub fn previews(&self) -> impl Iterator<Item = &Entity<PreviewView>> {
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
        let trust = self.trust_in(&root);
        let view = cx.new(|cx| PreviewView::new(path.to_path_buf(), kind, root, theme, cx));
        let events = cx.subscribe_in(&view, window, |this, view, event, window, cx| match event {
            PreviewEvent::Text => this.edit_text_of(view, window, cx),
            PreviewEvent::Web(url) => cx.open_url(url),
            PreviewEvent::Open(path, heading) => {
                this.follow_link(view, path, heading, window, cx);
            }
            PreviewEvent::Trust => {
                let root = view.read(cx).root().to_path_buf();
                this.ask_trust(root, window, cx);
            }
            // The click went to the page, and not to the pane it is in.
            PreviewEvent::Focused => {
                let pane = this.pane_of(&Item::Preview(view.clone()));
                if let Some(pane) = pane.filter(|p| *p != this.focused) {
                    this.set_focused(pane);
                    this.seen(cx);
                    cx.notify();
                }
            }
        });
        self.subscriptions.push(events);
        self.add(Item::Preview(view.clone()), pane, window, cx);
        let text = self.text_of(path, cx);
        view.update(cx, |v, cx| {
            v.open_web(trust.0, trust.1, cx);
            v.load(text, cx);
        });
        Some(view)
    }

    /// Whether pages of this folder may do what they like, and whether one can be asked about it.
    fn trust_in(&self, root: &Path) -> (bool, bool) {
        let known = self.folders().iter().any(|f| f == root);
        (self.trusts.yes(root), known)
    }

    /// A folder is trusted, or is not any more.
    pub fn preview_trust(&self, cx: &mut Context<Self>) {
        for p in self.previews().cloned().collect::<Vec<_>>() {
            let trust = self.trust_in(p.read(cx).root());
            p.update(cx, |p, cx| p.open_web(trust.0, trust.1, cx));
        }
    }

    /// Where a page lies over what the app draws (on Windows), it makes way for what would be
    /// under it. After every frame.
    pub fn settle_previews(&self, cx: &App) {
        let over =
            self.toasts_shown() || !self.lsp.offers.is_empty() || self.search.popup.is_some();
        let asks = self.picker.is_some() || self.menu.is_some() || self.comment.is_some();
        let asks = asks || self.help || self.reporting.is_some() || self.peek.is_some();
        let moves = self.arranging.is_some() || self.dragging.is_some() || cx.has_active_drag();
        let covered = self.behind || over || asks || moves;
        for p in self.previews() {
            p.read(cx).settle(covered);
        }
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
                    return self.say("Only Markdown, HTML and SVG have a preview".into(), cx);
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
        if let Some(id) = right.filter(|id| !self.only_agents(*id)) {
            return id;
        }
        let id = self.new_pane();
        self.tree.split(from, Axis::Horizontal, id);
        self.zoomed = false;
        id
    }
}
