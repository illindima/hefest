//! A window: an open folder with its files, panes, agents, notes and history. What each part
//! does is in its own file; here is what they share.

pub mod arrange;
pub mod awake;
pub mod commands;
pub mod kept;
pub mod nav;
pub mod panes;
pub mod picker;
pub mod previews;
pub mod report;
pub mod session;
pub mod sessions;
pub mod settings;
pub mod tasks;
pub mod tour;
pub mod updates;
pub mod welcome;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Point,
    PromptLevel, SharedString, Stateful, Subscription, Task, UniformListScrollHandle, Window,
    anchored, deferred, div, prelude::*, px,
};
use hefest_agents::voice::Kind;
use hefest_core::AgentStatus;
use hefest_core::config::{AwakeWhen, Config, KeymapMode};
use hefest_core::model::each::Each;
use hefest_core::model::files::{FileIndex, Places};
use hefest_core::model::find::Hit;
use hefest_core::model::layout::Place;
use hefest_core::model::preview::Preview;
use hefest_core::model::task::What;
use hefest_core::plugin::Plugins;
use hefest_core::{Action, Axis, Dir, Node, PaneCommand, PaneId};
use hefest_editor::syntax::Parsed;
use hefest_editor::{DocId, SyntaxWorker};
use hefest_fs::{FsBatch, FsChange, Scans, Watcher};
use hefest_sys::Paths;
use hefest_sys::trust::Trusts;
use hefest_sys::workplaces;

use crate::agents::Agents;
use crate::base::actions::*;
use crate::base::files;
use crate::code::git::Git;
use crate::code::lsp::Lsp;
use crate::panels::brain::BrainState;
use crate::views::editor_view::{EditorEvent, EditorView};
use crate::work::nav::Nav;
use crate::work::panes::{DOCK, Edge, Group, Item, SIDE, SIDE_WIDTH};

/// How large the panes are taken to be until they are drawn.
const AREA: gpui::Size<Pixels> = gpui::Size {
    width: px(1200.),
    height: px(760.),
};
use crate::base::theme::Theme;
use crate::base::tree::{self, Row};
use crate::base::ui::{button, divider, icon, popup, tip};
use crate::code::search::Search;
use crate::panels::side::Section;
use crate::panels::tickets::TicketsState;
use crate::views::terminal_view::{self, TerminalEvent, TerminalView};
use crate::work::picker::{Answer, Choice, Picker, PickerEvent, Source, Tab};
use crate::work::tasks::Started;

/// Two presses of shift this close are one gesture.
const TWICE: Duration = Duration::from_millis(400);
/// What arrives from other threads.
pub enum Msg {
    Parsed(Parsed),
    Fs(FsBatch),
    Lsp(u64, String, hefest_lsp::Event),
    Hits(u64, Vec<Hit>),
    /// The latest line of a fetch, pull, push or clone.
    Progress(u64, String),
}

struct Toast {
    id: usize,
    text: String,
    bad: bool,
}

/// What a question leads to.
type Then = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub struct Workspace {
    /// Reads `Msg`s. First, so it is gone before the threads that send them.
    _inbox: Task<()>,
    pub send: mpsc::UnboundedSender<Msg>,
    pub window: AnyWindowHandle,
    pub id: gpui::EntityId,
    /// Another session of the window is in front of it.
    pub behind: bool,
    /// What the user calls this session, and whether its folder is a worktree.
    pub called: Option<String>,
    pub linked: bool,

    /// The open folder: the main one, if others were added to it (`folders`).
    pub root: Option<PathBuf>,
    pub index: FileIndex,
    scans: Scans,
    pub open_folders: HashSet<String>,
    pub rows: Vec<Row>,
    pub recent: Vec<PathBuf>,
    pub config: Config,
    pub plugins: Plugins,
    /// Which of the folders may run programs of their own, and which this was asked about.
    pub trusts: Trusts,
    pub trust_asked: HashSet<PathBuf>,
    pub paths: Option<Paths>,

    pub tree: Node,
    pub groups: HashMap<PaneId, Group>,
    pub focused: PaneId,
    /// The pane last used for files.
    pub last_main: PaneId,
    pub next_pane: u64,
    pub zoomed: bool,
    /// Where the pane for shells was, while it is hidden.
    pub dock_place: Option<Place>,
    pub area: Bounds<Pixels>,
    pub dragging: Option<Edge>,
    /// Where the tab or pane being dragged would go, and whether it is a pane.
    pub landing: Option<(crate::work::arrange::Landing, bool)>,
    /// The worktrees of all repositories, once somebody looked at them.
    pub board: Option<gpui::Entity<crate::panels::board::BoardView>>,
    /// Somebody writes about a problem.
    pub reporting: Option<crate::work::report::Reporting>,
    /// Somebody talks to an agent.
    pub voice: Option<crate::agents::voice::Voice>,
    /// What was said into a prompt, and is not sent yet.
    pub said: Option<crate::agents::voice::Said>,
    /// Reads an answer aloud.
    pub speak: fn(&str) -> std::io::Result<hefest_sys::speak::Speech>,
    /// When the mouse went down on a button for it.
    pub talk_from: Option<Instant>,
    pub arranging: Option<crate::work::arrange::ArrangeMenu>,
    /// The title bar is pressed: the next move takes the window along.
    pub moving: bool,

    pub shelf: crate::frame::shelf::Shelf,
    pub together: crate::agents::result::Together,
    pub section: Section,
    /// Where the panel was, while it is hidden.
    pub side_place: Option<Place>,
    /// The size of the window when it was last drawn.
    pub viewport: Option<gpui::Size<Pixels>>,
    pub tree_scroll: UniformListScrollHandle,

    pub git: Each<Git>,
    /// The file whose repository was shown last because it came to the front.
    pub followed: Option<PathBuf>,
    /// Of the open files, whichever repository they are in.
    pub marks: HashMap<DocId, crate::code::git::Marks>,
    pub search: Search,
    pub agents: Agents,
    pub brain: BrainState,
    pub tickets: TicketsState,
    pub lsp: Lsp,
    pub started: Started,
    pub nav: Nav,
    /// The state last saved for this folder. None: it is not kept.
    pub saved: Option<String>,
    pub kept: crate::work::kept::KeptWork,
    /// How changes are shown, once somebody chose it in a diff.
    pub diff_style: Option<hefest_core::config::DiffConfig>,
    pub placed: Option<crate::work::session::Placed>,

    /// Keeps the computer awake.
    pub awake: hefest_sys::awake::Keeper,
    pub picker: Option<(Entity<Picker>, Subscription, Option<FocusHandle>)>,
    pub menu: Option<(Point<Pixels>, Vec<Choice>)>,
    pub comment: Option<crate::frame::chrome::Comment>,
    /// The welcome screen is open over the panes.
    pub help: bool,
    /// The chosen way to start on it.
    pub welcome_at: usize,
    pub tour: crate::work::tour::Tour,
    /// A theme is only being looked at.
    pub looking: bool,
    /// When shift was last pressed alone.
    shift: Option<Instant>,
    toasts: Vec<Toast>,
    next_toast: usize,

    next_doc: u64,
    worker: SyntaxWorker,
    watcher: Option<Watcher>,
    pub focus: FocusHandle,
    pub theme: Theme,
    pub subscriptions: Vec<Subscription>,
    /// The zoom has just changed, and is about to be written to `config.yaml`.
    pub keeping_zoom: Option<Task<()>>,
    /// The wheel, with `⌘` held.
    pub turns: crate::base::wheel::Turns,
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Whether to look for new versions.
pub fn checks_updates(paths: Option<&Paths>) -> bool {
    read_config(paths).0.unwrap_or_default().ui.check_updates
}

/// The plugins in use, and what is wrong with one. Their agents are added to the settings.
pub fn read_plugins(paths: Option<&Paths>, config: &mut Config) -> (Plugins, Option<String>) {
    let folder = paths.map(|p| hefest_plugins::folder(&p.data_dir));
    let (installed, problems) = folder.map(|f| hefest_plugins::load(&f)).unwrap_or_default();
    let plugins = Plugins::new(installed, &config.plugins);
    plugins.add_agents(&mut config.agents);
    (plugins, problems.into_iter().next())
}

/// The settings (`None`: the file is broken), and what is wrong with them.
pub fn read_config(paths: Option<&Paths>) -> (Option<Config>, Option<String>) {
    let file = paths.map(Paths::config_file);
    let Some(text) = file.and_then(|f| std::fs::read_to_string(f).ok()) else {
        return (Some(Config::default()), None);
    };
    match Config::from_yaml(&text) {
        Ok((config, warnings)) => (Some(config), warnings.into_iter().next()),
        Err(e) => (
            None,
            Some(format!("config.yaml is not used until this is fixed: {e}")),
        ),
    }
}

/// A question whose answer is a line of text. No text is no answer.
fn asked(
    note: &str,
    then: impl Fn(&mut Workspace, String, &mut Window, &mut Context<Workspace>) + 'static,
) -> Source {
    let answer: Answer = std::rc::Rc::new(move |text, this, window, cx| {
        if !text.is_empty() {
            then(this, text, window, cx);
        }
    });
    Source::Text(answer, note.into())
}

impl Workspace {
    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::made(path, false, window, cx)
    }

    /// Behind the one that is in front.
    pub fn new_behind(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::made(Some(path), true, window, cx)
    }

    fn made(
        path: Option<PathBuf>,
        behind: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (send, mut inbox) = mpsc::unbounded();
        // GPUI's tests allow nothing to arrive from a thread of our own.
        let parsed = (!cfg!(test)).then(|| send.clone());
        let worker = match SyntaxWorker::spawn(move |p| {
            if let Some(send) = &parsed {
                let _ = send.unbounded_send(Msg::Parsed(p));
            }
        }) {
            Ok(w) => w,
            Err(e) => panic!("cannot start a thread: {e}"),
        };
        let handle = window.window_handle();
        let inbox = cx.spawn(async move |this, cx| {
            while let Some(msg) = inbox.next().await {
                let sent = handle.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| this.on_msg(msg, window, cx))
                });
                if !matches!(sent, Ok(Ok(()))) {
                    break;
                }
            }
        });

        let look = cx.observe_window_appearance(window, |this, window, cx| {
            this.restyle(window, cx);
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.seen(cx);
            }
            cx.notify();
        });
        window.on_window_should_close(cx, crate::work::sessions::may_close);
        crate::work::sessions::join(handle, cx.weak_entity(), cx);

        // Tests leave the real ones alone.
        let paths = Paths::detect().ok().filter(|_| !cfg!(test));
        let (config, problem) = read_config(paths.as_ref());
        let mut config = config.unwrap_or_default();
        let (plugins, wrong) = read_plugins(paths.as_ref(), &mut config);
        let problem = problem.or(wrong);
        // Every test runs in all frames: once with this set, and once with `agents`.
        #[cfg(test)]
        if let Some(which) = std::env::var_os("HEFEST_TEST_SHELF") {
            use hefest_core::config::mac::AppLayout;
            config.mac.layout = match which == "agents" {
                true => AppLayout::Agents,
                false => AppLayout::Shelf,
            };
        }
        let theme = Theme::of(window.appearance(), &config.mac);
        let data = paths.as_ref().map(|p| p.data_dir.as_path());
        let tour = crate::work::tour::Tour::new(data);
        let first = PaneId(1);
        let mut tree = Node::leaf(first);
        let wide = SIDE_WIDTH / f32::from(AREA.width);
        tree.put_back(SIDE, &Place::at_left(wide));
        let mut this = Self {
            _inbox: inbox,
            send,
            window: handle,
            id: cx.entity_id(),
            behind,
            called: None,
            linked: false,
            root: None,
            index: FileIndex::empty(PathBuf::new()),
            scans: Scans::default(),
            open_folders: HashSet::new(),
            rows: Vec::new(),
            recent: crate::work::session::recent(paths.as_ref()),
            brain: BrainState::new(paths.as_ref(), theme, cx),
            tickets: TicketsState::new(paths.as_ref(), theme, cx),
            agents: Agents::new(paths.as_ref()),
            config,
            plugins,
            trusts: Trusts::default(),
            trust_asked: HashSet::new(),
            paths,
            tree,
            groups: HashMap::from([(first, Group::default()), (DOCK, Group::default())]),
            focused: first,
            last_main: first,
            next_pane: 1,
            zoomed: false,
            dock_place: None,
            area: Bounds::new(Point::default(), AREA),
            dragging: None,
            landing: None,
            arranging: None,
            voice: None,
            // Runs that nobody watches make no sound.
            speak: match cfg!(any(test, feature = "drive")) {
                true => hefest_sys::speak::Speech::pretend,
                false => hefest_sys::speak::Speech::start,
            },
            said: None,
            talk_from: None,
            reporting: None,
            board: None,
            moving: false,
            together: Default::default(),
            shelf: Default::default(),
            section: Section::Files,
            side_place: None,
            viewport: None,
            tree_scroll: UniformListScrollHandle::new(),
            git: Each::new(Git::new(PathBuf::new(), theme, cx)),
            followed: None,
            marks: HashMap::new(),
            search: Search::new(theme, cx),
            lsp: Lsp::default(),
            started: Started::default(),
            nav: Nav::default(),
            saved: None,
            kept: Default::default(),
            diff_style: None,
            placed: None,
            awake: crate::work::awake::keeper(),
            picker: None,
            menu: None,
            comment: None,
            help: false,
            welcome_at: 0,
            tour,
            looking: false,
            shift: None,
            toasts: Vec::new(),
            next_toast: 0,
            next_doc: 1,
            worker,
            watcher: None,
            focus: cx.focus_handle(),
            theme,
            subscriptions: vec![look, activation],
            keeping_zoom: None,
            turns: Default::default(),
        };
        this.keep_keeping(cx);
        this.stay_awake(cx);
        // Whatever changes, drawn or not: agents at work, the settings.
        let changes = cx.observe_self(Self::stay_awake);
        this.subscriptions.push(changes);
        this.follow_settings(window, cx);
        let updates = cx.observe_global::<crate::work::updates::Updates>(|_, cx| cx.notify());
        this.subscriptions.push(updates);
        this.subscriptions.push(crate::agents::others::observe(cx));
        // What had the keyboard is gone, or was never drawn: no key would work until a click.
        let lost = cx.on_focus_lost(window, |this, window, cx| {
            if !this.behind {
                this.focus_pane(this.focused, window, cx);
            }
        });
        this.subscriptions.push(lost);
        let placed = cx.observe_window_bounds(window, |this, window, cx| {
            this.placed = crate::work::session::Placed::of(window, cx);
        });
        this.subscriptions.push(placed);
        if !behind {
            window.focus(&this.focus, cx);
        }
        if let Some(problem) = problem.filter(|_| !behind) {
            this.warn(problem, cx);
        }
        if let Some(path) = path {
            this.open(&path, window, cx);
        }
        this
    }

    fn on_msg(&mut self, msg: Msg, window: &mut Window, cx: &mut Context<Self>) {
        match msg {
            Msg::Parsed(p) => {
                let views = self.views(p.doc, cx);
                if let Some((first, others)) = views.split_first() {
                    first.update(cx, |e, cx| e.parsed(p, cx));
                    for e in others {
                        e.update(cx, |_, cx| cx.notify());
                    }
                }
            }
            Msg::Fs(batch) => self.on_fs(batch, cx),
            Msg::Lsp(run, server, event) => self.on_lsp(run, server, event, cx),
            Msg::Hits(generation, hits) => self.on_hits(generation, hits, window, cx),
            Msg::Progress(of, line) => {
                self.at_repo(of, |this| {
                    // The last lines may come after the end.
                    if this.git.busy.is_some() {
                        this.git.busy = Some(line);
                    }
                });
                cx.notify();
            }
        }
    }

    /// Runs `work` off the main thread, then `done` in this window.
    pub fn job<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let task = cx.background_executor().spawn(async move { work() });
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let out = task.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| done(this, out, window, cx))
            });
        })
        .detach();
    }

    /// As if the folder was open, without reading or watching it.
    #[cfg(test)]
    pub fn be_in(&mut self, dir: &Path) {
        self.root = Some(dir.to_path_buf());
        self.index = FileIndex::empty(dir.to_path_buf());
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none() && self.items().next().is_none()
    }

    // ---- the folder --------------------------------------------------------------------

    /// Opens a folder in this window, or a file (with its folder, in an empty window).
    pub fn open(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if path.is_dir() {
            if self.root.is_some() && self.has_shelf() {
                crate::work::sessions::open(path, |_, _, _| (), window, cx);
            } else if self.root.is_some() {
                crate::open_window(Some(path), cx);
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

    fn open_folder(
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

    fn pick_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        self.rows = tree::rows(self.index.places(), self.index.files(), &self.open_folders);
        cx.notify();
    }

    pub fn on_fs(&mut self, batch: FsBatch, cx: &mut Context<Self>) {
        let mut changes = match batch {
            FsBatch::Rescan => {
                self.scan(cx);
                self.refresh_git(cx);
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
        for change in changes {
            match change {
                FsChange::File(rel) => {
                    notes |= of_notes(&rel);
                    self.reload(&self.index.abs(&rel), cx);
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
        self.refresh_git(cx);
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

    // ---- telling and asking ------------------------------------------------------------

    fn toast(&mut self, text: String, bad: bool, cx: &mut Context<Self>) {
        if self.behind {
            // Said where it is read, and by whom.
            let text = format!("{}: {text}", self.session_name());
            let window = self.window;
            return cx.defer(move |cx| {
                let front = crate::work::sessions::in_window(window, cx).into_iter();
                if let Some(front) = front.filter(|v| !v.read(cx).behind).last() {
                    front.update(cx, |w, cx| w.toast(text, bad, cx));
                }
            });
        }
        self.next_toast += 1;
        let id = self.next_toast;
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast { id, text, bad });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        let stay = Duration::from_secs(if bad { 12 } else { 4 });
        let timer = cx.background_executor().timer(stay);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Says something that takes the place of what began the same way.
    pub fn say_only(&mut self, start: &str, text: String, cx: &mut Context<Self>) {
        self.toasts.retain(|t| !t.text.starts_with(start));
        self.say(text, cx);
    }

    pub fn say(&mut self, text: String, cx: &mut Context<Self>) {
        self.toast(text, false, cx);
    }

    /// Something went wrong, or cannot be done.
    pub fn warn(&mut self, text: String, cx: &mut Context<Self>) {
        self.toast(text, true, cx);
    }

    fn ask_trust_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.folder_here(cx) {
            Some(folder) => self.ask_trust(folder, window, cx),
            None => self.say("Open a folder first".into(), cx),
        }
    }

    /// Asks whether one of the open folders may run programs of its own.
    pub fn ask_trust(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.trust_asked.insert(root.clone());
        let name = root.file_name().unwrap_or(root.as_os_str());
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Do you trust the authors of “{}”?", name.to_string_lossy()),
            Some(
                "Checking its code, and git, run tools, settings and scripts that came with this \
                 folder. They could do anything you can. Without your trust they stay off.",
            ),
            // The first one is what the return key takes.
            &["Don’t Trust", "Trust"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(answer) = answer.await {
                let _ = this.update_in(cx, |this, _, cx| this.set_trust(&root, answer == 1, cx));
            }
        })
        .detach();
    }

    fn set_trust(&mut self, root: &Path, yes: bool, cx: &mut Context<Self>) {
        if !self.folders().iter().any(|f| f == root) {
            return;
        }
        let kept = self.trusts.say(root, yes);
        self.restart_lsp(cx);
        self.find_repo_of(root, cx);
        match kept {
            Err(e) => self.warn(format!("Only until this window closes: {e}"), cx),
            Ok(()) if yes => self.say("This folder is trusted".into(), cx),
            Ok(()) => self.say(
                "This folder’s tools stay off. “Folder: Trust” in the commands turns them on"
                    .into(),
                cx,
            ),
        }
    }

    /// Asks before something that cannot be undone.
    pub fn confirm(
        &self,
        question: &str,
        detail: &str,
        yes: &str,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Done to the repository that this is asked about.
        let of = self.asked_of();
        let then = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.answered(of, |this| then(this, window, cx));
        };
        self.ask(question, detail, vec![(yes, Box::new(then))], window, cx);
    }

    /// Asks which of these to do, or nothing.
    fn ask(
        &self,
        question: &str,
        detail: &str,
        mut then: Vec<(&str, Then)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The system's own dialog, which a script cannot press.
        #[cfg(feature = "drive")]
        if crate::drive::says_yes(question, detail) {
            cx.defer_in(window, then.remove(0).1);
            return;
        }
        let answers = then.iter().map(|t| t.0).chain(["Cancel"]);
        let answers: Vec<&str> = answers.collect();
        let answer = window.prompt(PromptLevel::Warning, question, Some(detail), &answers, cx);
        let mut then: Vec<Then> = then.drain(..).map(|t| t.1).collect();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(i) = answer.await
                && i < then.len()
            {
                let _ = this.update_in(cx, then.swap_remove(i));
            }
        })
        .detach();
    }

    pub fn open_picker(
        &mut self,
        placeholder: impl Into<SharedString>,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let picker = cx.new(|cx| Picker::new(placeholder, source, theme, cx));
        self.show_picker(picker, window, cx);
    }

    /// Asks for a line of text, starting with `text` and `select`ing part of it.
    #[allow(clippy::too_many_arguments)]
    pub fn ask_text(
        &mut self,
        placeholder: impl Into<SharedString>,
        text: &str,
        select: std::ops::Range<usize>,
        note: &str,
        then: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let picker = cx.new(|cx| {
            Picker::new(placeholder, asked(note, then), theme, cx).with_text(text, select, cx)
        });
        self.show_picker(picker, window, cx);
    }

    /// Asks for something nobody else may read, such as a token.
    pub fn ask_secret(
        &mut self,
        placeholder: impl Into<SharedString>,
        note: &str,
        then: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let picker = cx.new(|cx| Picker::new(placeholder, asked(note, then), theme, cx).secret(cx));
        self.show_picker(picker, window, cx);
    }

    pub fn show_picker(
        &mut self,
        picker: Entity<Picker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What is chosen is done to the repository that is worked on now.
        let of = self.asked_of();
        // One picker may lead to another: focus still goes back to where it all began.
        let back = match self.picker.take() {
            Some((_, _, back)) => back,
            None => window.focused(cx),
        };
        let events = cx.subscribe_in(&picker, window, move |this, _, event, window, cx| {
            match event {
                PickerEvent::Peek(text) => return this.peek(text.clone(), cx),
                PickerEvent::Look(look) => return look(this, window, cx),
                _ => {}
            }
            this.peek(String::new(), cx);
            this.close_picker(window, cx);
            this.end_look(window, cx);
            match event {
                PickerEvent::Close | PickerEvent::Peek(_) | PickerEvent::Look(_) => {}
                PickerEvent::Run(run) => {
                    this.answered(of, |this| run(this, window, cx));
                }
                PickerEvent::Open(rel, line) => {
                    this.push_nav(cx);
                    let path = this.index.abs(rel);
                    match line {
                        Some(line) => this.open_at(&path, *line, 0, window, cx),
                        None => this.open_file(&path, window, cx),
                    }
                }
                PickerEvent::Hit(hit) => {
                    this.push_nav(cx);
                    let path = this.index.abs(&hit.rel);
                    this.open_at(&path, hit.line.saturating_sub(1), hit.col, window, cx);
                }
                PickerEvent::Find(text) => {
                    this.open_find(window, cx);
                    if !text.trim().is_empty() {
                        let input = this.search.input.clone();
                        input.update(cx, |i, cx| {
                            i.set(text.trim(), cx);
                            // To go on typing, not to start again.
                            i.select(i.text().len()..i.text().len());
                        });
                    }
                }
                PickerEvent::Text(answer, text) => {
                    this.answered(of, |this| answer(text.clone(), this, window, cx));
                }
            }
        });
        window.focus(&picker.focus_handle(cx), cx);
        self.menu = None;
        self.help = false;
        self.close_find(cx);
        self.picker = Some((picker, events, back));
        cx.notify();
    }

    /// A click on the frame would take the keyboard, which only the welcome screen has a use
    /// for. What is open keeps it.
    fn keep_focus(&mut self, _: &MouseDownEvent, window: &mut Window, _: &mut Context<Self>) {
        let busy = self.picker.is_some()
            || self.comment.is_some()
            || self.search.popup.is_some()
            || self.current().is_some();
        if busy && !self.help {
            window.prevent_default();
        }
    }

    /// Shift pressed twice, with nothing in between, searches everywhere.
    fn on_shift(&mut self, e: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.modifiers;
        if m.control || m.alt || m.platform || m.function {
            self.shift = None;
        } else if m.shift {
            let last = self.shift.replace(Instant::now());
            if last.is_some_and(|l| l.elapsed() < TWICE) {
                self.shift = None;
                self.search_everywhere(Tab::All, "", window, cx);
            }
        }
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, _, back)) = self.picker.take() {
            match back {
                Some(focus) => window.focus(&focus, cx),
                None => self.focus_pane(self.focused, window, cx),
            }
            cx.notify();
        }
    }

    pub fn open_menu(&mut self, at: Point<Pixels>, choices: Vec<Choice>, cx: &mut Context<Self>) {
        self.menu = Some((at, choices));
        cx.notify();
    }

    // ---- editors -----------------------------------------------------------------------

    /// The window's title follows what is in front, and so does the repository that is shown.
    pub fn retitle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_repo(cx);
        if self.behind {
            return;
        }
        let folder = self.project();
        let editor = self.editor().map(|e| e.read(cx));
        let shown = self.file_in_front(cx);
        let name = shown.as_ref().and_then(|p| p.file_name());
        let name = name.map(|n| n.to_string_lossy().into_owned());
        let file = name.or_else(|| editor.map(|e| e.doc().display_name()));
        let title: Vec<String> = [file, folder].into_iter().flatten().collect();
        let title = title.join(" — ");
        window.set_window_title(if title.is_empty() { "Hefest" } else { &title });
        window.set_document_path(shown.as_deref());
        window.set_window_edited(!self.unsaved(cx).is_empty());
    }

    /// Opens a file as what it is: a picture as a picture, all else as text.
    pub fn open_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if !Preview::of(path).is_some_and(Preview::comes_first) {
            return self.open_text(path, window, cx);
        }
        if let Some(open) = self.preview_of(path, cx) {
            return self.show(&open, window, cx);
        }
        let pane = self.main_pane();
        self.open_preview_in(path, pane, window, cx);
    }

    pub fn open_text(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let is_it = |i: &&Item| match i {
            Item::Editor(e) => e.read(cx).path().is_some_and(|p| p == path),
            _ => false,
        };
        // The view in this pane, else any: a file is not opened again and again on the way.
        let group = self.groups.get(&self.focused);
        let here = group.and_then(|g| g.items.iter().find(is_it));
        let empty = self.focused != DOCK && group.is_some_and(|g| g.items.is_empty());
        let there = || self.items().find(is_it).filter(|_| !empty);
        if let Some(open) = here.or_else(there).cloned() {
            self.show(&open, window, cx);
            return;
        }
        let pane = self.main_pane();
        self.open_file_in(path, pane, window, cx);
    }

    /// The open views of a file.
    pub fn views(&self, doc: DocId, cx: &App) -> Vec<Entity<EditorView>> {
        let all = self.editors().filter(|e| e.read(cx).doc().id == doc);
        all.cloned().collect()
    }

    /// A second view of an open file in `pane`. Both show every edit.
    pub fn add_view(
        &mut self,
        of: &Entity<EditorView>,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let twin = of.read(cx).twin(cx.focus_handle());
        let twin = cx.new(|_| twin);
        self.add_editor(twin, pane, window, cx);
    }

    pub fn open_file_in(
        &mut self,
        path: &Path,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .editors()
            .find(|e| e.read(cx).path().is_some_and(|p| p == path));
        if let Some(open) = open.cloned() {
            self.add_view(&open, pane, window, cx);
            return;
        }
        let id = DocId(self.next_doc);
        let (worker, theme) = (self.worker.clone(), self.theme);
        let vim = self.config.keymap.mode == KeymapMode::Vim;
        let auto_close = self.config.editor.auto_close;
        let mut doc = match files::open(id, path) {
            Ok(doc) => doc,
            Err(e) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.warn(format!("Cannot open {name}: {e}"), cx);
                return;
            }
        };
        self.next_doc += 1;
        self.bring_back(&mut doc, cx);
        let editor = cx.new(|cx| EditorView::new(doc, worker, vim, auto_close, theme, cx));
        self.add_editor(editor, pane, window, cx);
    }

    fn add_editor(
        &mut self,
        editor: Entity<EditorView>,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let events = cx.subscribe_in(&editor, window, |this, editor, event, window, cx| {
            match event {
                EditorEvent::Changed => this.edited(editor, cx),
                EditorEvent::Saved => {
                    if let Some(path) = editor.read(cx).path().cloned() {
                        this.lsp_saved(&path);
                    }
                    this.refresh_git(cx);
                }
                EditorEvent::Message(m) => this.say(m.clone(), cx),
                EditorEvent::Definition => this.go_to_definition(cx),
                EditorEvent::Ask(ask) => this.ask_suggestions(editor, *ask, cx),
                EditorEvent::Tell(id) => return this.ask_more(editor, *id, None, cx),
                EditorEvent::Accepted(done) => {
                    this.ask_more(editor, done.id, Some(done.clone()), cx);
                }
                EditorEvent::Info(at, by_key) => return this.ask_info(editor, *at, *by_key, cx),
                EditorEvent::Save => this.save(editor, cx).detach(),
                EditorEvent::Menu(at) => this.open_menu(*at, editor_menu(), cx),
                EditorEvent::Action(a) => this.on_editor_action(a, window, cx),
            }
            this.retitle(window, cx);
            cx.notify();
        });
        self.subscriptions.push(events);
        self.add(Item::Editor(editor.clone()), pane, window, cx);
        self.edited(&editor, cx);
    }

    /// An editor's text may have changed: other views of the file, language servers and
    /// change marks follow it.
    fn edited(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let id = editor.read(cx).doc().id;
        for e in self.views(id, cx) {
            if e != *editor {
                e.update(cx, |e, cx| e.follow(cx));
            }
        }
        if let Some(path) = editor.read(cx).path().cloned() {
            self.preview_edits(&path, cx);
        }
        self.sync_lsp(cx);
        self.tune_typing(editor, cx);
        self.mark_changes(editor, cx);
    }

    /// Things typed in an editor that concern the whole window (`:q`, find in files).
    fn on_editor_action(&mut self, a: &Action, window: &mut Window, cx: &mut Context<Self>) {
        match a {
            Action::ClosePane => {
                let item = self.current().cloned();
                self.close_items(item.into_iter().collect(), window, cx);
            }
            Action::FindInFiles(req) => self.find_in_files(req.clone(), window, cx),
            Action::PaneCommand(PaneCommand::Info) => {
                window.dispatch_action(Box::new(ShowInfo), cx);
            }
            Action::Quit => window.dispatch_action(Box::new(Quit), cx),
            _ => {}
        }
    }

    // ---- unsaved work ------------------------------------------------------------------

    /// The files with unsaved work, each by one of its views.
    pub fn unsaved(&self, cx: &App) -> Vec<Entity<EditorView>> {
        let mut seen = HashSet::new();
        let dirty = self.editors().filter(|e| e.read(cx).doc().is_dirty());
        dirty
            .filter(|e| seen.insert(e.read(cx).doc().id))
            .cloned()
            .collect()
    }

    /// Asks about unsaved files. The task ends with whether to go on: they were saved, or
    /// the user gave them up.
    pub fn settle(
        &mut self,
        editors: Vec<Entity<EditorView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let question = match editors.as_slice() {
            [] => return Task::ready(true),
            [one] => format!("Save changes to {}?", one.read(cx).doc().display_name()),
            many => format!("Save changes to {} files?", many.len()),
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &question,
            Some("Your changes will be lost if you don't save them."),
            &["Save", "Don't Save", "Cancel"],
            cx,
        );
        let docs = editors.iter().map(|e| e.read(cx).doc().id).collect();
        cx.spawn(async move |this, cx| match answer.await {
            Ok(0) => {
                for e in editors {
                    let save = this.update(cx, |this, cx| this.save(&e, cx));
                    let Ok(save) = save else {
                        return false;
                    };
                    if !save.await {
                        return false;
                    }
                }
                let _ = this.update(cx, |this, cx| this.keep_unsaved(false, cx));
                true
            }
            Ok(1) => {
                let _ = this.update(cx, |this, cx| this.give_up(docs, cx));
                true
            }
            _ => false,
        })
    }

    /// Closes tabs, asking first about agents that are busy, then about unsaved files.
    pub fn close_items(&mut self, items: Vec<Item>, window: &mut Window, cx: &mut Context<Self>) {
        let busy: Vec<String> = items.iter().filter_map(|i| self.busy_agent(i)).collect();
        let question = match busy.as_slice() {
            [] => return self.close_idle(items, window, cx),
            [one] => format!("Stop “{one}”?"),
            many => format!("Stop {} agents?", many.len()),
        };
        let agent = |i: &Item| match i {
            Item::Terminal(v) => self.agents.of(v).filter(|a| a.stays()).map(|a| a.id),
            _ => None,
        };
        let agents: Vec<u64> = items.iter().filter_map(agent).collect();
        let stop = items.clone();
        let mut then = vec![(
            "Stop and Close",
            Box::new(
                move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.close_idle(stop, window, cx);
                },
            ) as Then,
        )];
        if agents.len() == busy.len() {
            let leave = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                for id in agents {
                    this.leave_agent(id, window, cx);
                }
                let open: Vec<Item> = this.items().cloned().collect();
                let left = items.into_iter().filter(|i| open.contains(i));
                this.close_idle(left.collect(), window, cx);
            };
            then.push(("Leave in the Background", Box::new(leave)));
        }
        let detail = "It has not finished. Closing its tab ends its program.";
        self.ask(&question, detail, then, window, cx);
    }

    /// The name of the agent in a tab, if it is in the middle of something.
    fn busy_agent(&self, item: &Item) -> Option<String> {
        let Item::Terminal(v) = item else {
            return None;
        };
        let info = &self.agents.of(v)?.info;
        let busy = matches!(info.status, AgentStatus::Working | AgentStatus::NeedsYou);
        busy.then(|| info.name.clone())
    }

    fn close_idle(&mut self, items: Vec<Item>, window: &mut Window, cx: &mut Context<Self>) {
        // Work that stays open in another pane is not lost.
        let goes = |e: &Entity<EditorView>| {
            let views = self.views(e.read(cx).doc().id, cx);
            views.into_iter().all(|v| items.contains(&Item::Editor(v)))
        };
        let mut unsaved = self.unsaved(cx);
        unsaved.retain(goes);
        let settled = self.settle(unsaved, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if settled.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    for i in &items {
                        this.remove(i, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// A tab is going: stops what works for it.
    pub fn forget(&mut self, item: &Item, cx: &mut Context<Self>) {
        match item {
            Item::Editor(e) => {
                let id = e.read(cx).doc().id;
                if self.views(id, cx).len() <= 1 {
                    self.worker.forget(id);
                    self.marks.remove(&id);
                }
            }
            Item::Terminal(v) => {
                self.end_agent(v, cx);
                self.agents.forget(v);
                self.tell_board(cx);
                // Those that are left may have more room.
                let (window, this) = (self.window, cx.weak_entity());
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| this.fit_result(window, cx))
                    });
                });
            }
            Item::Diff(_) | Item::Log(_) | Item::Board(_) | Item::Preview(_) => {}
            // Closed by hand: it does not come back by itself.
            Item::Result(_) => self.together.wish = Some(false),
            Item::Ticket(_) => {}
            Item::Search(v) => v.update(cx, |v, _| v.search.stop()),
        }
    }

    // ---- terminals ---------------------------------------------------------------------

    pub fn home(&self) -> PathBuf {
        let root = self.root.clone().or_else(std::env::home_dir);
        root.unwrap_or_else(|| "/".into())
    }

    /// A terminal running what `spawn` says, in `pane`.
    pub fn add_terminal(
        &mut self,
        spawn: hefest_term::Spawn,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let theme = self.theme;
        let term = cx.new(|cx| TerminalView::new(spawn, theme, cx));
        let events = cx.subscribe_in(&term, window, |this, term, event, window, cx| {
            let agent = this.agents.of(term).is_some();
            match event {
                TerminalEvent::Title => cx.notify(),
                TerminalEvent::Said(what) => this.warn(what.clone(), cx),
                TerminalEvent::Copied => this.say("A terminal changed the clipboard".into(), cx),
                TerminalEvent::Closed if !agent => {
                    this.remove(&Item::Terminal(term.clone()), window, cx);
                }
                _ if agent => this.on_agent_terminal(term, event, window, cx),
                _ => {}
            }
        });
        self.subscriptions.push(events);
        self.add(Item::Terminal(term.clone()), pane, window, cx);
        term
    }

    pub fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal_in(DOCK, window, cx);
    }

    pub fn terminal_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal_in(self.focused, window, cx);
    }

    fn new_terminal_in(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.folder_here(cx).unwrap_or_else(|| self.home());
        self.shell_in(folder, pane, window, cx);
    }

    pub fn terminal_at(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal_in(pane, window, cx);
    }

    pub fn terminal_in(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.shell_in(folder, DOCK, window, cx);
    }

    fn shell_in(
        &mut self,
        folder: PathBuf,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shells = hefest_sys::shells::shell_profiles();
        let wanted = hefest_sys::shells::find_profile(&shells, &self.config.terminal.shell);
        let spawn = terminal_view::shell(wanted, folder);
        self.add_terminal(spawn, pane, window, cx);
    }

    fn choose_shell(&mut self, _: &ChooseShell, window: &mut Window, cx: &mut Context<Self>) {
        let choices = hefest_sys::shells::shell_profiles()
            .into_iter()
            .map(|p| {
                let program = p.program.display().to_string();
                Choice::new("terminal", p.name.clone(), move |this, window, cx| {
                    let folder = this.folder_here(cx).unwrap_or_else(|| this.home());
                    let spawn = terminal_view::shell(Some(p.clone()), folder);
                    this.add_terminal(spawn, DOCK, window, cx);
                })
                .detail(program)
            })
            .collect();
        self.open_picker("New terminal with", Source::Choices(choices), window, cx);
    }

    /// The text of the terminal in the focused pane, or in the dock.
    #[cfg(feature = "drive")]
    pub fn screen(&self, cx: &App) -> String {
        let of = |id| match self.groups.get(&id)?.current()? {
            Item::Terminal(t) => Some(t.read(cx).screen()),
            _ => None,
        };
        of(self.focused).or_else(|| of(DOCK)).unwrap_or_default()
    }

    pub fn toggle_dock(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if self.dock_shown() {
            let front = self.focused == DOCK;
            self.hide_dock();
            if front {
                self.focus_pane(self.focused, window, cx);
            }
        } else if self.groups.get(&DOCK).is_none_or(|g| g.items.is_empty()) {
            self.new_terminal(window, cx);
        } else {
            self.show_dock();
            self.focus_pane(DOCK, window, cx);
        }
        cx.notify();
    }

    // ---- actions -----------------------------------------------------------------------

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            self.close_picker(window, cx);
        } else if let Some(item) = self.current().cloned() {
            self.close_items(vec![item], window, cx);
        } else if self.main_panes() > 1 || self.focused == DOCK {
            self.close_pane(window, cx);
        } else if self.beside(cx).is_empty() {
            crate::work::sessions::close_window(window, cx);
        } else {
            crate::work::sessions::close(cx.entity(), window, cx);
        }
    }

    pub fn choose_folder(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                for path in paths {
                    this.open(&path, window, cx);
                }
            });
        })
        .detach();
    }

    // ---- drawing -----------------------------------------------------------------------

    /// The strip the window is moved by.
    pub fn titlebar(&self, id: &'static str) -> Stateful<gpui::Div> {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .h(px(self.theme.size.bar))
            .on_click(|e, window, _| {
                if e.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
    }

    fn draw_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        crate::base::ui::MENU.store(self.menu.is_some(), Ordering::Relaxed);
        let t = self.theme;
        let (at, choices) = self.menu.as_ref()?;
        let list = popup(t)
            .p_1()
            .min_w(px(200.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(choices.iter().enumerate().map(|(i, c)| {
                let run = c.run.clone();
                let two = c.on.is_some() && !c.detail.is_empty();
                div()
                    .id(i)
                    .debug_selector(|| format!("menu-{i}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(t.size.row + if two { t.size.line } else { 0. }))
                    .pl_1p5()
                    .pr_2()
                    .rounded_md()
                    .hover(|d| d.bg(t.active))
                    .child(icon(c.icon, t.dim))
                    .child(div().flex_1().child(c.title.clone()).when(two, |d| {
                        let about = div().text_size(px(t.size.small)).text_color(t.dim);
                        d.child(about.child(c.detail.clone()))
                    }))
                    .child(div().text_color(t.dim).child(c.hint.clone()))
                    .when_some(c.on, |d, on| {
                        // Its place is kept, so that nothing beside it moves.
                        let mark = if on {
                            t.text
                        } else {
                            gpui::transparent_black()
                        };
                        d.child(icon("check", mark))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        run(this, window, cx);
                        cx.notify();
                    }))
            }));
        let place = anchored().position(*at).snap_to_window_with_margin(px(8.));
        Some(deferred(place.child(list)).with_priority(2))
    }

    fn draw_toasts(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        div()
            .absolute()
            .right_3()
            // Not at the bottom: there are the buttons one answers and talks to agents with.
            .top(px(t.size.bar + t.size.head + 12.))
            .flex()
            .flex_col()
            .items_end()
            .gap_2()
            .children(self.toasts.iter().map(|toast| {
                let id = toast.id;
                popup(t)
                    .id(("toast", id))
                    .flex()
                    .items_start()
                    .gap_2()
                    .max_w(px(440.))
                    .px_3()
                    .py_2()
                    .when(toast.bad, |d| {
                        d.child(icon("warning", t.modified).mt(px(1.)))
                    })
                    .child(div().min_w_0().child(toast.text.clone()))
                    .child(icon("close-small", t.dim).mt(px(2.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toasts.retain(|t| t.id != id);
                        cx.notify();
                    }))
            }))
    }

    pub fn draw_status(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        // Only an editor in front has a line and a column.
        let front = matches!(self.current(), Some(Item::Editor(_)));
        let editor = self.editor().filter(|_| front);
        let place = editor.map(|e| {
            let e = e.read(cx);
            let (line, col) = e.place();
            let mut parts = vec![format!("Ln {}, Col {}", line + 1, col + 1)];
            if e.ed.selection.len() > 1 {
                parts.push(format!("{} cursors", e.ed.selection.len()));
            }
            if let Some(vim) = &e.ed.vim {
                parts.push(vim.mode_label().to_string());
            }
            parts.push(e.doc().lang.map_or("Plain text", |l| l.name()).to_string());
            parts
        });
        let item = |id: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .h(px(t.size.row - 4.))
                .px_1p5()
                .rounded(px(4.))
                .hover(|d| d.bg(t.hover))
        };
        let (errors, warnings) = self.problem_counts();
        let small = |name, color| icon(name, color);
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(px(t.size.row))
            .px_3()
            .text_size(px(t.size.small))
            .text_color(t.dim)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .overflow_hidden()
                    .children(self.draw_path(cx)),
            )
            .children(self.draw_notes(cx))
            .children(
                self.git
                    .iter()
                    .find_map(|(id, g)| Some((id, g.busy.clone()?)))
                    .map(|(of, b)| {
                        item("busy")
                            .max_w(px(360.))
                            .tooltip(tip("Click to stop", "", t))
                            .child(small("refresh", t.ember))
                            .child(div().truncate().child(b))
                            .on_click(cx.listener(move |this, _, _, _| {
                                this.at_repo(of, |this| this.git.stop());
                            }))
                    }),
            )
            .when(errors + warnings > 0, |d| {
                d.child(
                    item("problems")
                        .tooltip(tip("Problems", "⇧⌘M", t))
                        .child(small("error", if errors > 0 { t.removed } else { t.dim }))
                        .child(errors.to_string())
                        .child(small(
                            "warning",
                            if warnings > 0 { t.modified } else { t.dim },
                        ))
                        .child(warnings.to_string())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pick_problem(&ShowProblems, window, cx);
                        })),
                )
            })
            .children(
                place
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .flat_map(|(i, p)| {
                        let line = (i == 0 && self.roomy()).then(|| divider(t));
                        [line, Some(div().flex_none().px_1p5().child(p))]
                    })
                    .flatten(),
            )
    }

    /// Over an agent whose program ended.
    pub fn draw_ended(
        &self,
        agent: &crate::agents::Agent,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let id = agent.id;
        let item = Item::Terminal(agent.view.clone());
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_3()
            .flex()
            .justify_center()
            .child(
                popup(t)
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_2()
                    .py_2()
                    .child(format!("{} has ended", agent.info.name))
                    .child(button("again", "Continue", true, t).on_click(
                        cx.listener(move |this, _, window, cx| this.restart_agent(id, window, cx)),
                    ))
                    .child(button("close", "Close", false, t).on_click(
                        cx.listener(move |this, _, window, cx| this.remove(&item, window, cx)),
                    )),
            )
    }
}

/// An editor's right-click menu.
fn editor_menu() -> Vec<Choice> {
    fn act(a: impl gpui::Action) -> impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) {
        move |_, window, cx| window.dispatch_action(a.boxed_clone(), cx)
    }
    vec![
        Choice::new("right", "Go to definition", act(GoToDefinition)).hint("F12"),
        Choice::new("search", "Find uses", act(FindUsages)).hint("⇧F12"),
        Choice::new("note", "What is this", act(ShowInfo)).hint("F1"),
        Choice::new("edit", "Format the file", act(FormatFile)).hint("⇧⌥F"),
        Choice::new("comment", "Comment for an agent…", act(CommentForAgent)).hint("⌥⌘L"),
        Choice::new("agent", "Send to an agent", act(SendToAgent)).hint("⌘L"),
        Choice::new("note", "Note from selection", act(NoteFromSelection)),
        Choice::new("history", "Who wrote this", act(Blame)),
        Choice::new("minus", "Cut", act(Cut)).hint("⌘X"),
        Choice::new("copy", "Copy", act(Copy)).hint("⌘C"),
        Choice::new("file", "Paste", act(Paste)).hint("⌘V"),
    ]
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit(window.viewport_size());
        let t = self.theme;
        let this = cx.entity();
        macro_rules! on {
            ($d:expr, $($action:ident => |$this:ident, $w:ident, $c:ident| $body:expr;)*) => {
                $d$(.on_action(cx.listener(|$this: &mut Self, _: &$action, $w, $c| {
                    $this.tried(stringify!($action));
                    $body;
                })))*
            };
        }
        let root = div()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.window)
            .font_family(".SystemUIFont")
            .text_size(px(t.size.text))
            .text_color(t.text)
            .on_action(cx.listener(Self::choose_folder))
            .on_action(cx.listener(Self::quick_open))
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::choose_shell))
            .on_action(cx.listener(Self::pick_problem))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::toggle_dock))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                let _ = this;
                crate::work::sessions::close_window(window, cx);
            }))
            .on_action(cx.listener(|this, to: &GoToSession, _, cx| this.go_to_session(to.0, cx)))
            .on_action(cx.listener(|this, tab: &SelectTab, window, cx| {
                this.select_tab(tab.0, window, cx);
            }))
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen());
        let root = on!(root,
            Save => |this, _w, cx| if let Some(e) = this.editor().cloned() {
                this.save(&e, cx).detach();
            };
            NewFile => |this, w, cx| this.new_file("", w, cx);
            OpenRecent => |this, w, cx| this.pick_recent(w, cx);
            Settings => |this, w, cx| this.open_settings(w, cx);
            ZoomIn => |this, w, cx| this.zoom_by(Some(true), w, cx);
            ZoomOut => |this, w, cx| this.zoom_by(Some(false), w, cx);
            ZoomReset => |this, w, cx| this.zoom_by(None, w, cx);
            EditorZoomIn => |this, w, cx| this.zoom_editor(Some(true), w, cx);
            EditorZoomOut => |this, w, cx| this.zoom_editor(Some(false), w, cx);
            AwakeOff => |this, _w, cx| this.set_awake(AwakeWhen::Off, cx);
            AwakeAgents => |this, _w, cx| this.set_awake(AwakeWhen::Agents, cx);
            AwakeOpen => |this, _w, cx| this.set_awake(AwakeWhen::Open, cx);
            AwakeScreen => |this, _w, cx| this.toggle_awake_screen(cx);
            ReportProblem => |this, w, cx| this.report(w, cx);
            CheckForUpdates => |this, w, cx| this.check_for_updates(w, cx);
            ToggleSidebar => |this, w, cx| {
                if this.side_shown() {
                    this.hide_sidebar(w, cx);
                } else {
                    let section = this.section;
                    this.show_section(section, w, cx);
                }
            };
            ShowFiles => |this, w, cx| this.show_section(Section::Files, w, cx);
            ShowSearch => |this, w, cx| this.show_results(w, cx);
            FindInFiles => |this, w, cx| this.open_find(w, cx);
            SearchInTab => |this, w, cx| this.open_search_tab(w, cx);
            SearchEverywhere => |this, w, cx| this.search_everywhere(Tab::All, "", w, cx);
            ShowHelp => |this, w, cx| this.show_help(w, cx);
            ShowGit => |this, w, cx| this.show_section(Section::Git, w, cx);
            ShowAgents => |this, w, cx| this.show_section(Section::Agents, w, cx);
            NextAgent => |this, w, cx| this.show_waiting(w, cx);
            ShowResult => |this, w, cx| this.open_result(w, cx);
            TestResult => |this, w, cx| this.test_result(w, cx);
            WriteToAll => |this, w, cx| this.write_to_all(w, cx);
            PastConversations => |this, w, cx| this.pick_past(w, cx);
            ShowTasks => |this, w, cx| this.show_section(Section::Tasks, w, cx);
            NewTask => |this, w, cx| this.new_ticket(None, w, cx);
            ConnectTracker => |this, w, cx| this.connect_tracker(w, cx);
            ShowBrain => |this, w, cx| this.show_section(Section::Brain, w, cx);
            NewTerminal => |this, w, cx| this.new_terminal(w, cx);
            NextTab => |this, w, cx| this.step(1, w, cx);
            PreviousTab => |this, w, cx| this.step(-1, w, cx);
            SplitRight => |this, w, cx| this.split(Axis::Horizontal, w, cx);
            SplitDown => |this, w, cx| this.split(Axis::Vertical, w, cx);
            ClosePane => |this, w, cx| this.close_pane(w, cx);
            TogglePreview => |this, w, cx| this.toggle_preview(w, cx);
            ArrangePanes => |this, w, cx| this.toggle_arrange(w, cx);
            NewSession => |this, w, cx| this.new_session(w, cx);
            SwitchSession => |this, w, cx| {
                let all = this.session_choices(cx);
                this.open_picker("Go to a session", Source::Choices(all), w, cx);
            };
            RenameSession => |this, w, cx| this.rename_session(w, cx);
            CloseSession => |this, w, cx| this.close_session(w, cx);
            SwitchLayout => |this, w, cx| this.set_layout(this.config.mac.layout.other(), w, cx);
            ChooseTheme => |this, w, cx| this.pick_theme(w, cx);
            EvenPanes => |this, _w, cx| { this.tree.even_out(); cx.notify() };
            ZoomPane => |this, _w, cx| { this.zoomed = !this.zoomed; cx.notify() };
            FocusLeft => |this, w, cx| this.focus_dir(Dir::Left, w, cx);
            FocusRight => |this, w, cx| this.focus_dir(Dir::Right, w, cx);
            FocusUp => |this, w, cx| this.focus_dir(Dir::Up, w, cx);
            FocusDown => |this, w, cx| this.focus_dir(Dir::Down, w, cx);
            MoveLeft => |this, _w, cx| this.move_dir(Dir::Left, cx);
            MoveRight => |this, _w, cx| this.move_dir(Dir::Right, cx);
            MoveUp => |this, _w, cx| this.move_dir(Dir::Up, cx);
            MoveDown => |this, _w, cx| this.move_dir(Dir::Down, cx);
            GoBack => |this, w, cx| this.navigate(true, w, cx);
            GoForward => |this, w, cx| this.navigate(false, w, cx);
            GoToDefinition => |this, _w, cx| this.go_to_definition(cx);
            RunProject => |this, w, cx| this.find_tasks(What::Run, w, cx);
            TestProject => |this, w, cx| this.find_tasks(What::Test, w, cx);
            BuildProject => |this, w, cx| this.find_tasks(What::Build, w, cx);
            FormatFile => |this, _w, cx| this.rewrite_file(false, cx);
            FixFile => |this, _w, cx| this.rewrite_file(true, cx);
            FindUsages => |this, w, cx| this.find_usages(w, cx);
            NewClaude => |this, w, cx| this.new_agent("claude", w, cx);
            NewCopilot => |this, w, cx| this.new_agent("copilot", w, cx);
            NewCodex => |this, w, cx| this.new_agent("codex", w, cx);
            NewKiro => |this, w, cx| this.new_agent("kiro", w, cx);
            AllowAgent => |this, w, cx| this.answer_here(hefest_agents::Answer::Allow, w, cx);
            DenyAgent => |this, w, cx| this.answer_here(hefest_agents::Answer::Deny, w, cx);
            AgentTests => |this, w, cx| this.ask_tests(w, cx);
            KiroReports => |this, _w, cx| this.let_kiro_report(cx);
            ChooseAgent => |this, w, cx| this.pick_agent(w, cx);
            TalkToAgent => |this, w, cx| this.talk(Kind::Dictate, w, cx);
            CallAgent => |this, w, cx| this.talk(Kind::Call, w, cx);
            SendToAgent => |this, w, cx| this.attach(w, cx);
            CommentForAgent => |this, w, cx| this.comment_here(w, cx);
            CreateBrain => |this, _w, cx| this.create_brain(cx);
            NewNote => |this, w, cx| this.ask_note(w, cx);
            NoteFromSelection => |this, w, cx| this.note_from_selection(w, cx);
            CopyBrainContext => |this, _w, cx| this.copy_context(cx);
            Commit => |this, w, cx| this.commit(w, cx);
            WriteMessage => |this, w, cx| this.write_message(w, cx);
            Amend => |this, w, cx| this.start_amend(w, cx);
            StageAll => |this, _w, cx| this.stage_all(true, cx);
            UnstageAll => |this, _w, cx| this.stage_all(false, cx);
            Fetch => |this, _w, cx| this.network("Fetch", cx);
            Pull => |this, _w, cx| this.network("Pull", cx);
            Push => |this, _w, cx| this.network("Push", cx);
            Branches => |this, w, cx| this.pick_branch(w, cx);
            NewBranch => |this, w, cx| this.new_branch(w, cx);
            DeleteBranch => |this, w, cx| this.delete_branch(w, cx);
            Stash => |this, w, cx| this.stash(w, cx);
            Stashes => |this, w, cx| this.pick_stash(w, cx);
            Worktrees => |this, w, cx| this.show_section(Section::Trees, w, cx);
            OpenBoard => |this, w, cx| this.open_board(w, cx);
            History => |this, w, cx| this.open_history(w, cx);
            CloneRepo => |this, w, cx| this.clone_repo(w, cx);
            RefreshGit => |this, _w, cx| this.refresh_git(cx);
            Blame => |this, _w, cx| this.toggle_blame(cx);
            TrustFolder => |this, w, cx| this.ask_trust_here(w, cx);
            AddFolder => |this, w, cx| this.choose_more(w, cx);
            RemoveFolder => |this, w, cx| this.pick_removal(w, cx);
            OpenSetup => |this, w, cx| this.open_setup(true, w, cx);
            CreateSetup => |this, w, cx| this.create_setup(w, cx);
        );
        // A key puts an open menu away.
        root.capture_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
            this.shift = None;
            // Wherever the keyboard is: a click beside its fields takes it from them.
            if this.reporting.is_some() && e.keystroke.key == "escape" {
                cx.stop_propagation();
                return this.drop_report(window, cx);
            }
            if this.menu.take().is_some() | this.arranging.take().is_some() {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                }
                cx.notify();
            }
        }))
        .on_any_mouse_down(cx.listener(Self::keep_focus))
        .on_key_down(cx.listener(Self::welcome_key))
        .on_modifiers_changed(cx.listener(Self::on_shift))
        .on_mouse_move(cx.listener(|this, e, _, cx| this.drag_edge(e, cx)))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.let_go(cx);
                if this.dragging.take().is_some() {
                    cx.notify();
                }
            }),
        )
        // Outside the window, too: nothing may go on listening because of that.
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.let_go(cx)),
        )
        .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
            for path in dropped.paths() {
                this.open(path, window, cx);
            }
        }))
        .child(self.draw_frame(window, cx))
        .child(self.draw_toasts(cx))
        .children(self.picker.as_ref().map(|(picker, ..)| {
            div()
                .absolute()
                .top(px(64.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(picker.clone())
        }))
        .children(self.draw_find(window, cx))
        .children(self.draw_help(window, cx))
        .children(self.draw_comment(window, cx))
        .children(self.draw_arrange(cx))
        .children(self.draw_report(window, cx))
        .children(self.draw_menu(cx))
        .child(
            // Before anything under the pointer scrolls.
            gpui::canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    window.on_mouse_event(move |e: &gpui::ScrollEvent, phase, window, cx| {
                        if phase == gpui::DispatchPhase::Capture {
                            this.update(cx, |w, cx| w.wheel_zoom(e, window, cx));
                        }
                    });
                },
            )
            .absolute()
            .size_0(),
        )
    }
}

#[cfg(test)]
mod tests;
