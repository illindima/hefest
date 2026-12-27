//! What each folder had open comes back with it, agents' conversations too. A folder opened
//! for the first time follows its setup (`.hefest.yaml`, or `setup:` in `config.yaml`).

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, Bounds, Context, Entity, Pixels, Window, point, px, size};
use hefest_core::config::ProjectConfig;
use hefest_core::model::agent::AgentSaved;
use hefest_core::model::layout::{PaneKind, Place};
use hefest_core::{Node, PaneId};
use hefest_sys::Paths;
use hefest_sys::files::{SMALL, read_text};
use hefest_sys::shells::shell_profiles;
use serde::{Deserialize, Serialize};

use crate::frame::side::Section;
use crate::panes::{DOCK, Group, Item, SHELF, SIDE};
use crate::views::terminal::{self, TerminalView};
use crate::workspace::Workspace;
use crate::workspace::picker::{Choice, Source};

const EVERY: Duration = Duration::from_secs(5);
/// As many as the terminal app keeps in the same list.
const RECENT: usize = 20;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum SavedItem {
    Editor {
        path: PathBuf,
        line: usize,
        col: usize,
    },
    /// The shell's name.
    Terminal(String),
    Agent(AgentSaved),
    History,
    Board,
    /// Shown as what it is, not as text.
    Preview(PathBuf),
    Search(crate::search::tab::Asked),
    Result,
    /// Its file, from the root.
    Spec(String),
}

#[derive(Serialize, Deserialize)]
struct Saved {
    tree: Node,
    groups: Vec<(PaneId, usize, Vec<SavedItem>)>,
    focused: PaneId,
    /// Before 0.11 the shells were not in the tree: whether they were shown, and how high.
    #[serde(default)]
    dock: bool,
    #[serde(default)]
    dock_height: f32,
    /// Where they were while they are hidden.
    #[serde(default)]
    dock_place: Option<Place>,
    /// The same of the panel.
    sidebar: bool,
    sidebar_width: f32,
    #[serde(default)]
    side_place: Option<Place>,
    /// How large all of it was. Without it the two are not in the tree.
    #[serde(default)]
    area: Option<(f32, f32)>,
    section: Section,
    folders: Vec<String>,
    #[serde(default)]
    shelf_low: bool,
    /// Whether the result of the agents is to be seen, if somebody said so.
    #[serde(default)]
    result: Option<bool>,
    /// Which agent writes which spec.
    #[serde(default)]
    writers: Vec<(String, AgentSaved)>,
}

fn recent_file(paths: &Paths) -> PathBuf {
    paths.data_dir.join("recent.json")
}

/// Folders opened lately, here or in the terminal app.
pub fn recent(paths: Option<&Paths>) -> Vec<PathBuf> {
    let bytes = paths.and_then(|p| std::fs::read(recent_file(p)).ok());
    let all: Vec<PathBuf> = bytes
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    all.into_iter().filter(|p| p.is_dir()).collect()
}

/// Where a window was, on which display.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Placed {
    display: Option<String>,
    /// Left, top, width and height, from the display's corner.
    at: [f32; 4],
}

impl Placed {
    pub fn of(window: &Window, cx: &App) -> Option<Self> {
        let b = window.window_bounds().get_bounds();
        let display = window.display(cx).and_then(|d| d.uuid().ok());
        Some(Self {
            display: display.map(|id| id.to_string()),
            at: [b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from),
        })
    }

    /// The same place on a display of this size, all of it on the display.
    fn on(&self, wide: f32, high: f32) -> Bounds<Pixels> {
        let [x, y, w, h] = self.at;
        let (w, h) = (w.clamp(560., wide.max(560.)), h.clamp(360., high.max(360.)));
        let x = x.clamp(0., (wide - w).max(0.));
        let y = y.clamp(0., (high - h).max(0.));
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }
}

fn window_file(paths: &Paths) -> PathBuf {
    paths.data_dir.join("mac").join("window.json")
}

/// Where the next window goes: where the last one was, beside those that are open.
pub fn window_place(cx: &App) -> (Option<gpui::DisplayId>, Bounds<Pixels>) {
    let fresh = || Bounds::centered(None, size(px(1280.), px(820.)), cx);
    let bytes = Paths::detect()
        .ok()
        .filter(|_| !cfg!(test))
        .and_then(|p| std::fs::read(window_file(&p)).ok());
    let Some(mut last) = bytes.and_then(|b| serde_json::from_slice::<Placed>(&b).ok()) else {
        return (None, fresh());
    };
    let is_it = |d: &std::rc::Rc<dyn gpui::PlatformDisplay>| {
        d.uuid().ok().map(|id| id.to_string()) == last.display
    };
    // Without that display, the main one.
    let displays = cx.displays();
    let Some(display) = displays.into_iter().find(is_it).or(cx.primary_display()) else {
        return (None, fresh());
    };
    let step = 28. * (cx.windows().len() % 8) as f32;
    last.at[0] += step;
    last.at[1] += step;
    let all = display.bounds().size;
    (
        Some(display.id()),
        last.on(all.width.into(), all.height.into()),
    )
}

fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    crate::base::files::write(path, bytes)
}

impl Workspace {
    pub fn remember(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        // Another window or the terminal app may have changed the list.
        let mut recent = recent(self.paths.as_ref());
        recent.retain(|p| *p != root);
        recent.insert(0, root);
        recent.truncate(RECENT);
        self.recent = recent.clone();
        if let Some(file) = self.paths.as_ref().map(recent_file) {
            let save = async move {
                if let Ok(json) = serde_json::to_vec_pretty(&recent) {
                    let _ = write(&file, &json);
                }
            };
            cx.background_executor().spawn(save).detach();
        }
    }

    pub fn pick_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recent = recent(self.paths.as_ref());
        let choices = self
            .recent
            .iter()
            .filter(|p| Some(*p) != self.root.as_ref())
            .map(|p| {
                let path = p.clone();
                let name = p.file_name().unwrap_or_default().to_string_lossy();
                Choice::new("folder", name, move |w, window, cx| {
                    w.open(&path, window, cx)
                })
                .detail(p.display().to_string())
            })
            .collect();
        self.open_picker("Open a recent folder", Source::Choices(choices), window, cx);
    }

    // ---- saving ------------------------------------------------------------------------

    fn session_file(&self) -> Option<PathBuf> {
        let key = hefest_brain::store::project_key(self.root.as_ref()?);
        let data = &self.paths.as_ref()?.data_dir;
        Some(data.join("mac").join(format!("{key}.json")))
    }

    fn snapshot(&self, cx: &Context<Self>) -> Saved {
        let item = |i: &Item| match i {
            Item::Editor(e) => {
                let e = e.read(cx);
                let (line, col) = e.place();
                Some(SavedItem::Editor {
                    path: e.path()?.clone(),
                    line,
                    col,
                })
            }
            // What ran in it is over; an empty shell in its place helps nobody.
            Item::Terminal(v) if v.read(cx).task.is_some() => None,
            Item::Terminal(v) => Some(match self.agents.saved(v) {
                Some(agent) => SavedItem::Agent(agent),
                None => SavedItem::Terminal(v.read(cx).program().to_string()),
            }),
            Item::Log(_) => Some(SavedItem::History),
            Item::Board(_) => Some(SavedItem::Board),
            Item::Preview(p) => Some(SavedItem::Preview(p.read(cx).path().to_path_buf())),
            Item::Search(v) => {
                let asked = crate::search::tab::Asked::of(&v.read(cx).search, cx);
                (!asked.text.is_empty()).then_some(SavedItem::Search(asked))
            }
            Item::Result(_) => Some(SavedItem::Result),
            Item::Spec(v) => Some(SavedItem::Spec(v.read(cx).rel.clone())),
            Item::Diff(_) | Item::Ticket(_) => None,
        };
        let mut groups: Vec<_> = self
            .groups
            .iter()
            .map(|(id, g)| (*id, g.active, g.items.iter().filter_map(item).collect()))
            .collect();
        groups.sort_by_key(|g| g.0.0);
        let mut folders: Vec<String> = self.open_folders.iter().cloned().collect();
        folders.sort_unstable();
        Saved {
            tree: self.tree.clone(),
            groups,
            focused: self.focused,
            dock: false,
            dock_height: 240.,
            dock_place: self.dock_place.clone(),
            sidebar: self.side_shown(),
            sidebar_width: 300.,
            side_place: self.side_place.clone(),
            area: Some((self.area.size.width.into(), self.area.size.height.into())),
            section: self.section,
            folders,
            shelf_low: self.shelf.low,
            result: self.together.wish,
            writers: self.spec_writers(),
        }
    }

    pub fn save_session(&mut self, cx: &mut Context<Self>) {
        self.keep_unsaved(false, cx);
        if let (Some(placed), Some(paths)) = (self.placed.take(), &self.paths)
            && let Ok(json) = serde_json::to_vec(&placed)
        {
            let _ = write(&window_file(paths), &json);
        }
        let (Some(saved), Some(file)) = (&self.saved, self.session_file()) else {
            return;
        };
        let Ok(json) = serde_json::to_string(&self.snapshot(cx)) else {
            return;
        };
        if *saved != json && write(&file, json.as_bytes()).is_ok() {
            self.saved = Some(json);
        }
    }

    pub fn keep_saving(&mut self, cx: &mut Context<Self>) {
        self.saved = Some(String::new());
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EVERY).await;
                if this.update(cx, |this, cx| this.save_session(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Opens what was open here last time. Returns whether there was anything.
    pub fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.session_file().map(std::fs::read_to_string);
        let Some(Ok(text)) = text else {
            return false;
        };
        let Ok(saved) = serde_json::from_str::<Saved>(&text) else {
            return false;
        };
        let mut leaves = saved.tree.leaves();
        leaves.retain(|id| *id != SIDE);
        self.groups = leaves.iter().map(|id| (*id, Group::default())).collect();
        self.groups.insert(DOCK, Group::default());
        if saved.groups.iter().any(|g| g.0 == SHELF) {
            self.groups.insert(SHELF, Group::default());
        }
        self.next_pane = leaves.iter().map(|id| id.0).max().unwrap_or(1).max(1);
        self.tree = saved.tree;
        self.dock_place = None;
        self.dock_even = false;
        self.shelf.low = saved.shelf_low;
        self.together.wish = saved.result;
        self.together.hold = true;
        if saved.dock && !self.dock_shown() {
            let high = f32::from(self.area.size.height).max(480.);
            let share = 1. - saved.dock_height / high;
            self.dock_place = Some(Place::below(share));
            self.show_dock();
        }
        match saved.area {
            Some((w, h)) => {
                self.area.size = size(px(w), px(h));
                self.viewport = None;
                self.side_place = saved.side_place;
            }
            None => {
                let share = self.side_share(saved.sidebar_width);
                self.side_place = Some(Place::at_left(share));
                if saved.sidebar {
                    self.show_side();
                }
            }
        }
        // Before 0.11 it could be anywhere.
        self.pin_side();
        let below = self.dock_shown();
        self.last_main = self.main_leaf();
        self.focused = self.last_main;
        // One from before the others were added does not name them: they stay unfolded.
        let places = self.index.places();
        let names = || places.all().iter().map(|p| &p.name);
        let known = !places.many() || saved.folders.iter().any(|f| names().any(|n| n == f));
        if known {
            self.open_folders.clear();
        }
        self.open_folders.extend(saved.folders);
        let shells = hefest_sys::shells::shell_profiles();
        for (pane, active, items) in saved.groups {
            if !self.groups.contains_key(&pane) {
                continue;
            }
            for item in items {
                match item {
                    SavedItem::Editor { path, line, col } => {
                        // Files deleted since then are not worth a word.
                        if !path.is_file() {
                            continue;
                        }
                        self.open_file_in(&path, pane, window, cx);
                        let current = self.groups.get(&pane).and_then(Group::current);
                        if let Some(Item::Editor(e)) = current.cloned() {
                            e.update(cx, |e, cx| e.go(line, col, cx));
                        }
                    }
                    SavedItem::Terminal(shell) => {
                        let shell = hefest_sys::shells::find_profile(&shells, &shell);
                        let spawn = terminal::shell(shell, self.home());
                        self.add_terminal(spawn, pane, window, cx);
                    }
                    SavedItem::Agent(a) => self.open_agent(a, pane, None, window, cx),
                    SavedItem::History => self.add_history(pane, window, cx),
                    SavedItem::Board => self.add_board(pane, window, cx),
                    SavedItem::Result => self.add_result(pane, window, cx),
                    SavedItem::Spec(rel) => self.restore_spec(rel, pane, window, cx),
                    SavedItem::Search(asked) => {
                        self.add_search_tab(asked, pane, window, cx);
                    }
                    SavedItem::Preview(path) => {
                        if path.is_file() {
                            self.open_preview_in(&path, pane, window, cx);
                        }
                    }
                }
            }
            if let Some(g) = self.groups.get_mut(&pane) {
                g.active = active.min(g.items.len().saturating_sub(1));
            }
        }
        for pane in self.tree.leaves() {
            self.drop_if_empty(pane, window, cx);
        }
        self.restore_writers(saved.writers);
        self.together.hold = false;
        self.fit_result(window, cx);
        if !self.has_shelf() {
            self.clear_shelf();
        }
        // A shell that opened there showed them.
        if !below {
            self.hide_dock();
            self.dock_place = saved.dock_place;
        }
        // Results are not kept, and without any the panel has nothing to show.
        self.section = match saved.section {
            Section::Search => Section::Files,
            section => section,
        };
        if self.section == Section::Tasks {
            self.watch_tickets(cx);
        }
        let here = self.groups.contains_key(&saved.focused)
            && (saved.focused != DOCK || self.dock_shown());
        let to = if here {
            saved.focused
        } else {
            self.main_leaf()
        };
        self.focus_pane(to, window, cx);
        true
    }

    // ---- the setup ---------------------------------------------------------------------

    /// Opens what the folder's setup lists. `asked`: from a menu, so say if there is none.
    pub fn open_setup(&mut self, asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let mut setup = self.config.setup.clone();
        let mut own = false;
        match read_text(&root.join(ProjectConfig::FILE), SMALL) {
            Ok(text) => match ProjectConfig::from_yaml(&text) {
                Ok((project, warnings)) => {
                    if let Some(w) = warnings.into_iter().next() {
                        self.warn(w, cx);
                    }
                    if !project.setup.is_empty() {
                        setup = project.setup;
                        own = true;
                    }
                }
                Err(e) => return self.warn(format!("{}: {e}", ProjectConfig::FILE), cx),
            },
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return self.warn(format!("{}: {e}", ProjectConfig::FILE), cx),
        }
        if setup.is_empty() {
            if asked {
                self.say(
                    "This folder has no setup. Create one from the commands.".into(),
                    cx,
                );
            }
            return;
        }
        let layout = match setup.layout(&root) {
            Ok(l) => l,
            Err(e) => return self.warn(format!("The setup is not valid: {e}"), cx),
        };
        if own && !layout.stays_in(&root) {
            let file = ProjectConfig::FILE;
            let why = format!("{file} opens a file outside this folder, so it is not used.");
            return self.warn(why, cx);
        }
        // The file came with the folder, maybe from someone else.
        let shells: Vec<String> = shell_profiles().into_iter().map(|s| s.name).collect();
        let mut starts = Vec::new();
        let mut agents_wait = false;
        if own {
            starts = layout.starts(&shells);
            if !self.trusts.yes(&root) {
                let agents = layout.agents();
                agents_wait = !agents.is_empty();
                starts.extend(agents);
            }
        }
        let mut agents = Vec::new();
        let mut runs = Vec::new();
        let mut section = None;
        for tab in &layout.tabs {
            for (id, kind) in &tab.panes {
                let of = |list: &[(PaneId, String)]| {
                    let mut all = list.iter();
                    all.find(|(p, _)| p == id).map(|(_, s)| s.clone())
                };
                match kind {
                    PaneKind::Editor => {
                        let path = tab.paths.iter().find(|(p, _)| p == id);
                        if let Some((_, path)) = path {
                            self.open_file(path, window, cx);
                        }
                    }
                    PaneKind::Terminal => {
                        let shell = of(&tab.shells).unwrap_or_default();
                        runs.push((shell, of(&tab.runs)));
                    }
                    PaneKind::Agent => {
                        let agent = tab.agent_panes.iter().find(|(p, _)| p == id);
                        let Some((_, agent)) = agent.cloned() else {
                            continue;
                        };
                        if agents_wait {
                            agents.push(agent);
                        } else {
                            let pane = self.agent_pane();
                            self.open_agent(agent, pane, None, window, cx);
                        }
                    }
                    PaneKind::Log => self.open_history(window, cx),
                    // The search is a popup here; results come to the side panel later.
                    PaneKind::FileTree | PaneKind::Search => {
                        section = section.or(Some(Section::Files));
                    }
                    PaneKind::Git => section = section.or(Some(Section::Git)),
                    PaneKind::Agents => section = section.or(Some(Section::Agents)),
                    PaneKind::Brain => section = section.or(Some(Section::Brain)),
                    PaneKind::Tickets => section = section.or(Some(Section::Tasks)),
                    _ => {}
                }
            }
        }
        if let Some(section) = section {
            self.section = section;
            if section == Section::Tasks {
                self.watch_tickets(cx);
            }
        }
        if runs.is_empty() && agents.is_empty() {
            return;
        }
        let start = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            for agent in agents {
                let pane = this.agent_pane();
                this.open_agent(agent, pane, None, window, cx);
            }
            for (shell, run) in runs {
                this.setup_terminal(&shell, run, this.home(), window, cx);
            }
        };
        if !starts.is_empty() {
            self.confirm(
                "Start this folder’s programs?",
                &format!(
                    "Its {} starts these programs:\n{}",
                    ProjectConfig::FILE,
                    starts.join("\n")
                ),
                "Start",
                start,
                window,
                cx,
            );
        } else {
            start(self, window, cx);
        }
    }

    pub fn setup_terminal(
        &mut self,
        shell: &str,
        run: Option<String>,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let shells = hefest_sys::shells::shell_profiles();
        let shell = if shell.is_empty() {
            &self.config.terminal.shell
        } else {
            shell
        };
        let shell = hefest_sys::shells::find_profile(&shells, shell);
        let view = self.add_terminal(terminal::shell(shell, folder), DOCK, window, cx);
        if let Some(run) = run {
            view.update(cx, |v, _| v.run(run));
        }
        view
    }

    /// Writes a starter `.hefest.yaml` (unless there is one) and opens it.
    pub fn create_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = &self.root else {
            self.warn("Open a folder first".into(), cx);
            return;
        };
        let path = root.join(ProjectConfig::FILE);
        let new = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        let written = new.and_then(|mut f| {
            std::io::Write::write_all(&mut f, ProjectConfig::TEMPLATE.as_bytes())
        });
        match written {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => {
                self.warn(format!("{}: {e}", ProjectConfig::FILE), cx);
            }
            _ => self.open_file(&path, window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_comes_back_whole_on_the_display_there_is() {
        let at = |at: [f32; 4], wide, high| {
            let b = Placed { display: None, at }.on(wide, high);
            [b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from)
        };
        let was = [1900., 200., 1400., 1100.];
        assert_eq!(at(was, 3440., 1440.), was);
        // A laptop's display is smaller.
        assert_eq!(at(was, 1512., 982.), [112., 0., 1400., 982.]);
        assert_eq!(
            at([-300., -50., 10., 10.], 1512., 982.),
            [0., 0., 560., 360.]
        );
    }
}
