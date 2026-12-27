//! What is open in each folder (layout, terminals, agents and their Claude conversations)
//! is saved automatically and comes back when the folder is opened again. There is
//! nothing to manage: one saved state per folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hefest_core::LayoutSnapshot;
use hefest_core::config::{ProjectConfig, Setup};
use hefest_core::model::agent::PROGRAMS;
use hefest_tui_state::action::SetupAnswer;
use hefest_tui_state::{Action, Choice, Choose, Folder, StatusLevel};
use hefest_tui_store::{SessionId, SessionState, Store};

use super::App;

/// How often the layout is compared with the saved one.
pub(super) const AUTOSAVE: Duration = Duration::from_secs(5);

/// The database and this folder's saved state.
#[derive(Debug, Default)]
pub(crate) struct Sessions {
    pub store: Option<Arc<Store>>,
    pub current: Option<SessionId>,
    /// The layout as last saved, to skip saving when nothing changed.
    pub saved_layout: Option<String>,
    pub next_autosave: Option<Instant>,
    /// The user is asked about what this one starts. Until then the saved one stays as it is.
    /// As it is, and without them.
    pub asked: Option<(LayoutSnapshot, LayoutSnapshot)>,
}

impl App {
    /// Uses the database at `path` to remember layouts (none: nothing is remembered).
    pub fn set_store(&mut self, path: &Path) {
        match Store::open(path) {
            Ok(store) => {
                self.sessions.store = Some(Arc::new(store));
                self.sessions.next_autosave = Some(Instant::now() + AUTOSAVE);
            }
            Err(e) => {
                tracing::warn!(
                    "layouts are not remembered: cannot open {}: {e}",
                    path.display()
                );
                self.set_status(
                    format!("Layouts are not remembered: cannot open the database ({e})"),
                    StatusLevel::Warn,
                );
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_store_in_memory(&mut self) {
        self.sessions.store = Store::open_in_memory().ok().map(Arc::new);
    }

    /// Restores what was open in `workspace` last time. Returns whether a layout was
    /// restored.
    pub fn resume_session(&mut self, workspace: &Path) -> bool {
        let Some(store) = self.sessions.store.clone() else {
            return false;
        };
        let id = match store.latest_for(workspace) {
            Ok(Some(id)) => id,
            Ok(None) => {
                match store.create_session(&folder_name(workspace), workspace) {
                    Ok(id) => self.sessions.current = Some(id),
                    Err(e) => tracing::warn!("remembering the layout: {e}"),
                }
                self.sessions.saved_layout = None;
                return false;
            }
            Err(e) => {
                tracing::warn!("reading the saved layout: {e}");
                return false;
            }
        };
        self.sessions.current = Some(id);
        self.sessions.saved_layout = None;
        let _ = store.touch(id);
        let Some(layout) = store.load_state(id).ok().flatten().and_then(|s| s.layout) else {
            return false;
        };
        match serde_json::from_str::<LayoutSnapshot>(&layout) {
            Ok(snap) => {
                self.sessions.saved_layout = Some(layout);
                // Agent panes start again here, continuing their Claude conversations.
                // Versions before 0.4.0 saved what a folder's setup starts without asking.
                // Its agents are those the user had open.
                let names = self.shell_names();
                let agents = PROGRAMS.map(|p| p.name.to_string());
                let names: Vec<String> = names.into_iter().chain(agents).collect();
                let starts = match self.trusts.answer(self.index.root()) {
                    Some(true) => Vec::new(),
                    _ => snap.starts(&names),
                };
                let without = snap.clone().without_starts(&names);
                self.open_layout(snap, without, starts);
                true
            }
            Err(e) => {
                tracing::warn!("the saved layout is unreadable: {e}");
                false
            }
        }
    }

    fn session_state(&self) -> SessionState {
        SessionState {
            layout: serde_json::to_string(&self.state.snapshot()).ok(),
            branch: self
                .state
                .git
                .as_ref()
                .map(|g| g.branch.clone())
                .filter(|b| !b.is_empty()),
        }
    }

    /// Saves now (switching folders, quitting).
    pub fn save_session_now(&mut self) {
        if self.sessions.asked.is_some() {
            return;
        }
        let (Some(store), Some(id)) = (self.sessions.store.clone(), self.sessions.current) else {
            return;
        };
        let state = self.session_state();
        if let Err(e) = store.save_state(id, &state) {
            tracing::warn!("saving the layout: {e}");
        }
        self.sessions.saved_layout = state.layout;
    }

    /// Saves in the background if the layout changed since the last save.
    pub(super) fn autosave(&mut self) {
        self.sessions.next_autosave = Some(Instant::now() + AUTOSAVE);
        if self.sessions.asked.is_some() {
            return;
        }
        let (Some(store), Some(id)) = (self.sessions.store.clone(), self.sessions.current) else {
            return;
        };
        let state = self.session_state();
        if state.layout == self.sessions.saved_layout {
            return;
        }
        self.sessions.saved_layout = state.layout.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = store.save_state(id, &state) {
                tracing::warn!("saving the layout: {e}");
            }
        });
    }
}

fn folder_name(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The default database location.
pub fn database_path(data_dir: &Path) -> PathBuf {
    data_dir.join("hefest.db")
}

pub(super) fn save_layout(path: &std::path::Path, snapshot: &LayoutSnapshot) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_vec_pretty(snapshot)?;
    // Write-then-rename so a crash never leaves a half-written file. `rename` replaces an
    // existing file on every supported OS (MoveFileExW with REPLACE_EXISTING on Windows).
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub(super) fn load_layout(path: &std::path::Path) -> Action {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<LayoutSnapshot>(&bytes) {
            Ok(snapshot) => Action::ApplyLayout(snapshot),
            Err(e) => super::status(format!("Saved layout is corrupt: {e}"), StatusLevel::Error),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            super::status("No saved layout yet".to_string(), StatusLevel::Info)
        }
        Err(e) => super::status(format!("Could not read layout: {e}"), StatusLevel::Error),
    }
}

impl App {
    /// The setup for `workspace`: its own `.hefest.yaml`, else `setup:` in `config.yaml`.
    /// With whether it is its own. Problems with the file become a status message.
    fn setup_for(&mut self, workspace: &Path) -> Option<(Setup, bool)> {
        let file = workspace.join(ProjectConfig::FILE);
        match hefest_sys::files::read_text(&file, hefest_sys::files::SMALL) {
            Ok(text) => match ProjectConfig::from_yaml(&text) {
                Ok((project, warnings)) => {
                    if let Some(w) = warnings.first() {
                        self.set_status(w.clone(), StatusLevel::Warn);
                    }
                    if !project.setup.is_empty() {
                        return Some((project.setup, true));
                    }
                }
                Err(e) => {
                    self.set_status(format!("{}: {e}", ProjectConfig::FILE), StatusLevel::Error);
                    return None;
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("reading {}: {e}", file.display()),
        }
        let global = &self.state.config.setup;
        (!global.is_empty()).then(|| (global.clone(), false))
    }

    /// `Setup: write a .hefest.yaml`: a starter file (unless the folder has one), opened in
    /// an editor.
    pub(super) fn create_setup(&mut self) {
        let path = self.index.root().join(ProjectConfig::FILE);
        if !path.exists() {
            if let Err(e) = std::fs::write(&path, ProjectConfig::TEMPLATE) {
                self.set_status(format!("{}: {e}", path.display()), StatusLevel::Error);
                return;
            }
            self.set_status(
                "Wrote .hefest.yaml: edit it, then \"Setup: open\" applies it",
                StatusLevel::Info,
            );
        }
        self.refresh_folder();
        self.dispatch(Action::OpenFile { path, line: None });
    }

    /// Tells the state what the open folder has (a brain, a setup), if that changed.
    pub(super) fn refresh_folder(&mut self) {
        let root = self.index.root().to_path_buf();
        let folder = Folder {
            brain: root.join(".hefest").join("brain").is_dir(),
            setup: root.join(ProjectConfig::FILE).is_file(),
            root,
        };
        if self.state.folder.as_ref() != Some(&folder) {
            self.dispatch(Action::SetFolder(folder));
        }
    }

    /// Opens the tabs of the folder's setup, replacing the current ones, after asking about the
    /// programs its own `.hefest.yaml` starts: that may come from someone else. Returns whether
    /// there was a setup to open.
    pub fn open_setup(&mut self, workspace: &Path) -> bool {
        let Some((setup, own)) = self.setup_for(workspace) else {
            return false;
        };
        match setup.layout(workspace) {
            Ok(l) if own && !l.stays_in(workspace) => {
                let file = ProjectConfig::FILE;
                let why = format!("{file} opens a file outside this folder: it is not used");
                self.set_status(why, StatusLevel::Error);
                false
            }
            Ok(layout) => {
                let names = self.shell_names();
                let (mut starts, mut without) = (Vec::new(), layout.clone());
                if own {
                    starts = layout.starts(&names);
                    without = without.without_starts(&names);
                    if !self.trusts.yes(self.index.root()) {
                        starts.extend(layout.agents());
                        without = without.without_agents();
                    }
                }
                self.open_layout(layout, without, starts);
                true
            }
            Err(e) => {
                self.set_status(format!("The setup is not valid: {e}"), StatusLevel::Error);
                false
            }
        }
    }

    /// Opens a layout, after a question if it `starts` programs that may not be the user's
    /// choice. `without`: the same without them.
    fn open_layout(
        &mut self,
        layout: LayoutSnapshot,
        without: LayoutSnapshot,
        starts: Vec<String>,
    ) {
        if starts.is_empty() {
            self.dispatch(Action::ApplyLayout(layout));
            return;
        }
        let choice = |title: &str, answer| Choice {
            title: title.into(),
            detail: String::new(),
            action: Action::AnswerSetup(answer),
        };
        let mut items = vec![choice("Open it without them", SetupAnswer::Without)];
        if self.index.root().join(ProjectConfig::FILE).is_file() {
            items.push(choice("Read .hefest.yaml first", SetupAnswer::Read));
        }
        items.push(choice("Start them", SetupAnswer::With));
        let mut choose = Choose::new("This folder starts these programs", items).careful();
        choose.about = starts.iter().map(|s| format!("› {s}")).collect();
        choose.about.push(String::new());
        choose.cancel = Some(Box::new(Action::AnswerSetup(SetupAnswer::Without)));
        self.sessions.asked = Some((layout, without));
        self.dispatch(Action::Choose(choose));
    }

    pub(super) fn shell_names(&mut self) -> Vec<String> {
        self.shells().iter().map(|s| s.name.clone()).collect()
    }

    /// Opens what was asked about, as it was then.
    pub(super) fn answer_setup(&mut self, answer: SetupAnswer) {
        let Some((layout, without)) = self.sessions.asked.take() else {
            return;
        };
        let layout = match answer {
            SetupAnswer::With => layout,
            SetupAnswer::Without | SetupAnswer::Read => without,
        };
        self.dispatch(Action::ApplyLayout(layout));
        if answer == SetupAnswer::Read {
            let path = self.index.root().join(ProjectConfig::FILE);
            self.dispatch(Action::OpenFile { path, line: None });
        }
    }
}
