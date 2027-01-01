//! The folder a window is about, and those beside it: opening, scanning, following what changes.

use super::*;

impl Workspace {
    /// Opens a folder in this window, or a file (with its folder, in an empty window). With one
    /// open already, another folder comes to it, and a worktree gets a session.
    pub fn open(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if path.is_dir() {
            if self.root.is_some() {
                self.go_to_folder(path, window, cx);
            } else {
                self.open_folder(path, true, window, cx);
            }
        } else {
            if self.root.is_none()
                && let Some(folder) = path.parent()
            {
                self.open_folder(folder.to_path_buf(), false, window, cx);
            }
            self.open_file(&path, window, cx);
        }
    }

    pub fn open_folder(
        &mut self,
        root: PathBuf,
        restore: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.root = Some(root.clone());
        self.trust_asked.clear();
        let file = self.workplaces_file();
        let others = file.map(|f| workplaces::others(&f, &root));
        let places = Places::new(root.clone(), others.unwrap_or_default());
        let trusts = self.paths.as_ref();
        let trusts = trusts.map(|p| hefest_sys::trust::file(&p.data_dir));
        self.trusts = Trusts::of(trusts, places.all().iter().map(|p| p.path.as_path()));
        if places.many() {
            let names = places.all().iter().map(|p| p.name.clone());
            self.open_folders.extend(names);
        }
        self.watch(places, cx);
        self.find_repos(cx);
        // A folder opened only for one of its files keeps the state it had.
        if restore {
            let root_of = root.clone();
            self.remember(root, cx);
            self.session_opened(&root_of, window, cx);
            if !self.restore(window, cx) && !self.behind {
                self.open_setup(false, window, cx);
            }
            self.keep_saving(cx);
        }
        self.retitle(window, cx);
        cx.notify();
    }

    /// Reads and watches these folders from now on.
    fn watch(&mut self, places: Places, cx: &mut Context<Self>) {
        self.index = FileIndex::of(places.clone());
        self.scans = Scans::default();
        self.watcher = None;
        self.scan(cx);
        self.load_brain(cx);
        // Its threads would wake a test's window.
        if cfg!(test) {
            return;
        }
        let (of, send) = (places.clone(), self.send.clone());
        self.job(
            move || {
                Watcher::start(&places, move |batch| {
                    let _ = send.unbounded_send(Msg::Fs(batch));
                })
            },
            move |this, watcher, _, cx| match watcher {
                _ if *this.index.places() != of => {}
                Ok(w) => {
                    this.watcher = Some(w);
                    // What came before it watched.
                    this.scan(cx);
                }
                Err(e) => this.warn(format!("Changes on disk will not show: {e}"), cx),
            },
            cx,
        );
    }

    /// The open folders, the main one first.
    pub fn folders(&self) -> Vec<PathBuf> {
        if self.root.is_none() {
            return Vec::new();
        }
        let all = self.index.places().all().iter();
        all.map(|p| p.path.clone()).collect()
    }

    /// The folder the file in front is in, else the main one.
    pub fn folder_here(&self, cx: &App) -> Option<PathBuf> {
        let main = self.root.clone()?;
        let place = self.file_in_front(cx);
        let place = place.and_then(|p| Some(self.index.places().of(&p)?.path.clone()));
        Some(place.unwrap_or(main))
    }

    fn workplaces_file(&self) -> Option<PathBuf> {
        let paths = self.paths.as_ref();
        paths.map(|p| workplaces::file(&p.data_dir))
    }

    /// Opens another folder with those that are open.
    pub fn add_folder(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if self.root.is_none() {
            return self.open(&path, window, cx);
        }
        let before = self.index.places().clone();
        if let Some(place) = before.of(&path) {
            let said = match place.path == path {
                true => format!("{} is open already", place.name),
                false => format!("That is in {}, which is open", place.name),
            };
            return self.say(said, cx);
        }
        if before.all().iter().any(|p| p.path.starts_with(&path)) {
            let said = "That folder has an open one inside. Open it in a window of its own";
            return self.warn(said.into(), cx);
        }
        let others = before.all()[1..].iter().map(|p| p.path.clone());
        let others: Vec<PathBuf> = others.chain([path.clone()]).collect();
        let known = self.paths.as_ref();
        let known = known.map(|p| hefest_sys::trust::file(&p.data_dir));
        if let Some(yes) = known.and_then(|f| hefest_sys::trust::answer(&f, &path)) {
            // It was said before, and is kept already.
            let _ = self.trusts.say(&path, yes);
        }
        self.set_places(Places::new(before.main().to_path_buf(), others), cx);
        self.find_repo_of(&path, cx);
        self.retitle(window, cx);
        self.say(
            format!("Open together: {}", self.index.places().title()),
            cx,
        );
        if self.trusts.answer(&path).is_none() {
            self.ask_trust(path, window, cx);
        }
    }

    /// Folders that were added to this one elsewhere, as by `hefest ui web api`.
    pub fn add_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(root), Some(file)) = (self.root.clone(), self.workplaces_file()) else {
            return;
        };
        let here = self.folders();
        let new = workplaces::others(&file, &root).into_iter();
        for folder in new.filter(|f| !here.contains(f)).collect::<Vec<_>>() {
            self.add_folder(&folder, window, cx);
        }
    }

    /// Takes a folder out of the workplace; nothing happens to its files.
    pub fn remove_folder(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let places = self.index.places().clone();
        let dirty = self.unsaved(cx).into_iter().find_map(|e| {
            let doc = e.read(cx).doc();
            let inside = doc.path.as_ref().is_some_and(|p| p.starts_with(path));
            inside.then(|| doc.display_name())
        });
        if let Some(name) = dirty {
            let said = format!("{name} has unsaved changes. Save or close it first");
            return self.warn(said, cx);
        }
        let others = places.all()[1..].iter().map(|p| p.path.clone());
        let others: Vec<PathBuf> = others.filter(|p| p != path).collect();
        if others.len() + 1 == places.all().len() {
            return;
        }
        self.set_places(Places::new(places.main().to_path_buf(), others), cx);
        self.forget_repo_of(path, cx);
        // Its servers have nothing left to do.
        self.restart_lsp(cx);
        self.retitle(window, cx);
        self.say(format!("Open now: {}", self.index.places().title()), cx);
    }

    fn set_places(&mut self, places: Places, cx: &mut Context<Self>) {
        if let Some(file) = self.workplaces_file() {
            let others = places.all()[1..].iter().map(|p| p.path.clone());
            let others: Vec<PathBuf> = others.collect();
            if let Err(e) = workplaces::keep(&file, places.main(), &others) {
                self.warn(format!("Only until this window closes: {e}"), cx);
            }
        }
        // What is found or unfolded is called differently now.
        self.stop_search();
        let before = self.index.places().clone();
        let folders = std::mem::take(&mut self.open_folders);
        let folders = folders.iter().filter_map(|f| places.renamed(&before, f));
        self.open_folders = folders.collect();
        if places.many() {
            let new = places.all().iter();
            let new = new.filter(|p| !before.many() || !before.all().contains(p));
            self.open_folders.extend(new.map(|p| p.name.clone()));
        }
        self.watch(places, cx);
        self.search_soon(cx);
        self.search_tabs_again(true, cx);
    }

    /// Chooses folders to open with this one.
    pub fn choose_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                for path in paths {
                    this.add_folder(&path, window, cx);
                }
            });
        })
        .detach();
    }

    /// The ways to take a folder out again: all but the main one.
    pub fn removals(&self) -> Vec<Choice> {
        let added = self.index.places().all().iter().skip(1);
        let one = |p: &hefest_core::model::files::Place| {
            let path = p.path.clone();
            Choice::new(
                "close",
                format!("Take {} out", p.name),
                move |w, window, cx| {
                    w.remove_folder(&path, window, cx);
                },
            )
        };
        added.map(one).collect()
    }

    pub fn pick_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choices = self.removals();
        if choices.is_empty() {
            let said = "Only one folder is open here. “Workplace: Add a folder…” adds another";
            return self.say(said.into(), cx);
        }
        self.open_picker(
            "Take which folder out? Its files stay",
            Source::Choices(choices),
            window,
            cx,
        );
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        if self.root.is_some() {
            let places = self.index.places().clone();
            self.scans.begin();
            self.job(
                move || hefest_fs::scan(&places),
                |this, index, _, cx| {
                    // Other folders may be open by now.
                    if this.index.places() != index.places() {
                        return;
                    }
                    this.index.replace_all(index);
                    if !this.scans.end(&mut this.index).is_empty() {
                        this.scan(cx);
                    }
                    this.relist(cx);
                    this.search_tabs_again(false, cx);
                },
                cx,
            );
        }
    }

    pub fn relist(&mut self, cx: &mut Context<Self>) {
        let file = self.tree_file.as_ref().filter(|_| self.tree_due);
        let file = file.and_then(|p| self.index.rel(p));
        let file = file.filter(|rel| self.index.contains(rel));
        if let Some(file) = &file {
            self.tree_due = false;
            self.open_folders.extend(tree::folders_of(file).skip(1));
        }
        self.list_rows();
        if let Some(file) = file {
            self.scroll_tree_to(&file);
        }
        self.look_beside(cx);
        cx.notify();
    }

    fn list_rows(&mut self) {
        let shown = self.config.files;
        let files = self.index.shown(&self.beside, shown);
        self.rows = tree::rows(self.index.places(), &files, &self.open_folders);
        if shown.looks() {
            for row in &mut self.rows {
                row.ignored = !row.place && !self.index.knows(&row.path);
            }
        }
    }

    /// Reads the folders that are unfolded, for what the list of files does not have.
    pub fn look_beside(&mut self, cx: &mut Context<Self>) {
        self.beside_asked += 1;
        if !self.config.files.looks() || self.root.is_none() {
            self.beside.clear();
            return;
        }
        let (places, asked) = (self.index.places().clone(), self.beside_asked);
        let folders = self.open_folders.iter().cloned().collect();
        self.job(
            move || hefest_fs::beside(&places, folders),
            move |this, beside, _, cx| {
                // Something else may be unfolded by now.
                if this.beside_asked == asked && this.beside != beside {
                    this.beside = beside;
                    this.list_rows();
                    cx.notify();
                }
            },
            cx,
        );
    }

    /// Shows hidden files, or those git ignores, in the explorer; or no longer.
    pub fn switch_shown(&mut self, what: FilesShown, cx: &mut Context<Self>) {
        self.config.files.switch(what);
        self.beside.clear();
        self.relist(cx);
        let files = self.config.files;
        let by_hand = format!("files.{}", what.key());
        let new = |text: &str| files.with(text, what);
        self.keep_in_file("What the explorer shows", &by_hand, new, cx);
    }

    /// The tree goes along when another file comes to the front: its folders open, and it is
    /// scrolled to. Folders one closes after that stay closed.
    pub fn follow_file(&mut self, cx: &mut Context<Self>) {
        let front = self.file_in_front(cx);
        if front.is_some() && front != self.tree_file {
            self.tree_file = front;
            self.tree_due = true;
            self.relist(cx);
        }
    }

    pub fn scroll_tree_to(&self, path: &str) {
        if let Some(i) = self.rows.iter().position(|r| r.path == path) {
            self.tree_scroll
                .scroll_to_item(i, gpui::ScrollStrategy::Center);
        }
    }

    pub fn on_fs(&mut self, batch: FsBatch, cx: &mut Context<Self>) {
        let mut changes = match batch {
            FsBatch::Rescan => {
                self.scan(cx);
                self.git_unsure(cx);
                return;
            }
            FsBatch::Error(e) => {
                self.warn(format!("Changes on disk may not show: {e}"), cx);
                return;
            }
            FsBatch::Changes(c) => c,
        };
        let own = hefest_sys::files::TMP_SUFFIX;
        changes.retain(|c| !matches!(c, FsChange::File(rel) if rel.ends_with(own)));
        self.scans.changed(&changes);
        let before = self.index.version();
        let mut notes = false;
        let places = self.index.places().clone();
        let of_notes = |rel: &str| {
            let inner = places.split(rel).map_or(rel, |(_, inner)| inner);
            inner.starts_with(".hefest/brain")
        };
        let of_git = |c: &FsChange| match c {
            FsChange::File(rel) | FsChange::Dir(rel) | FsChange::Removed(rel) => {
                Some(self.index.abs(rel))
            }
            FsChange::GitMeta => None,
        };
        let of_git: Vec<_> = changes.iter().map(of_git).collect();
        for change in changes {
            match change {
                FsChange::File(rel) => {
                    notes |= of_notes(&rel);
                    self.reload(&self.index.abs(&rel), cx);
                    self.lsp_file_changed(&self.index.abs(&rel));
                    self.preview_changes(&self.index.abs(&rel), cx);
                    self.index.insert(rel);
                }
                FsChange::Removed(rel) => {
                    notes |= of_notes(&rel);
                    self.index.remove(&rel);
                }
                FsChange::Dir(_) => self.scan(cx),
                FsChange::GitMeta => {}
            }
        }
        if self.index.version() != before {
            self.relist(cx);
        }
        if notes {
            self.load_brain(cx);
        }
        self.git_changed(&of_git, cx);
    }

    fn reload(&self, path: &Path, cx: &mut Context<Self>) {
        let is_it = |e: &&Entity<EditorView>| e.read(cx).path().is_some_and(|p| p == path);
        let Some(editor) = self.editors().find(is_it).cloned() else {
            return;
        };
        let path = path.to_path_buf();
        self.job(
            move || hefest_sys::files::read(&path, hefest_sys::files::LARGE),
            move |_, bytes, _, cx| {
                if let Ok(bytes) = bytes {
                    editor.update(cx, |e, cx| e.on_disk(&bytes, cx));
                }
            },
            cx,
        );
    }
}
