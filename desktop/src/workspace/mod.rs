//! A window: an open folder with its files, panes, agents, notes and history. What each part
//! does is in its own folder or file; here is what they share.

pub mod ask;
pub mod commands;
mod draw;
mod editors;
mod folder;
pub mod kept;
pub mod picker;
pub mod session;
pub mod sessions;
pub mod settings;
mod terminals;

use draw::editor_menu;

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
use hefest_core::config::{AwakeWhen, Config, FilesShown, KeymapMode};
use hefest_core::model::each::Each;
use hefest_core::model::files::{Beside, FileIndex, Places};
use hefest_core::model::find::Hit;
use hefest_core::model::layout::Place;
use hefest_core::model::preview::Preview;
use hefest_core::model::task::What;
use hefest_core::plugin::Plugins;
use hefest_core::{Axis, Dir, Node, PaneId};
use hefest_editor::syntax::Parsed;
use hefest_editor::{DocId, SyntaxWorker};
use hefest_fs::{FsBatch, FsChange, Scans, Watcher};
use hefest_sys::Paths;
use hefest_sys::trust::Trusts;
use hefest_sys::workplaces;

use crate::agents::Agents;
use crate::base::actions::*;
use crate::base::files;
use crate::brain::BrainState;
use crate::code::lsp::Lsp;
use crate::code::nav::Nav;
use crate::git::Git;
use crate::panes::{DOCK, Edge, Group, Item, SIDE, SIDE_WIDTH};
use crate::views::editor::{EditorEvent, EditorView};

/// How large the panes are taken to be until they are drawn.
const AREA: gpui::Size<Pixels> = gpui::Size {
    width: px(1200.),
    height: px(760.),
};
use crate::base::theme::Theme;
use crate::base::tree::{self, Row};
use crate::base::ui::{button, divider, icon, popup, tip};
use crate::code::tasks::Started;
use crate::frame::side::Section;
use crate::search::Search;
use crate::tickets::TicketsState;
use crate::views::terminal::{self, TerminalEvent, TerminalView};
use crate::workspace::picker::{Answer, Choice, Picker, PickerEvent, Source, Tab};

/// Two presses of shift this close are one gesture.
const TWICE: Duration = Duration::from_millis(400);
/// What arrives from other threads.
pub enum Msg {
    Parsed(Parsed),
    Fs(FsBatch),
    Lsp(u64, String, hefest_lsp::Event),
    /// Build settings for a server, or that there are none.
    Made(hefest_lsp::make::Made),
    Hits(u64, Vec<Hit>),
    /// The latest line of a fetch, pull, push or clone.
    Progress(u64, String),
}

struct Toast {
    id: usize,
    text: String,
    bad: bool,
}

impl Toast {
    /// It fits in the line at the bottom, and needs no answer.
    fn brief(&self) -> bool {
        !self.bad && self.text.chars().count() <= 90
    }
}

/// What a question leads to.
pub type Then = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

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
    /// What is in those, if what git ignores is shown, and the last time that was asked.
    beside: Beside,
    beside_asked: usize,
    /// The file the tree went to last, and whether that is still to come: it may not be listed yet.
    pub tree_file: Option<PathBuf>,
    pub tree_due: bool,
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
    /// They were arranged with the other panes, and have no size of their own.
    pub dock_even: bool,
    pub area: Bounds<Pixels>,
    pub dragging: Option<Edge>,
    /// Where the tab or pane being dragged would go, and whether it is a pane.
    pub landing: Option<(crate::panes::arrange::Landing, bool)>,
    /// The worktrees of all repositories, once somebody looked at them.
    pub board: Option<gpui::Entity<crate::worktrees::BoardView>>,
    /// Somebody writes about a problem.
    pub reporting: Option<crate::app::report::Reporting>,
    /// Somebody talks to an agent.
    pub voice: Option<crate::agents::voice::Voice>,
    /// What was said into a prompt, and is not sent yet.
    pub said: Option<crate::agents::voice::Said>,
    /// Reads an answer aloud.
    pub speak: fn(&str) -> std::io::Result<hefest_sys::speak::Speech>,
    /// When the mouse went down on a button for it.
    pub talk_from: Option<Instant>,
    pub arranging: Option<crate::panes::arrange::ArrangeMenu>,
    /// The title bar is pressed: the next move takes the window along.
    pub moving: bool,

    pub shelf: crate::frame::shelf::Shelf,
    pub section: Section,
    /// Where the panel was, while it is hidden.
    pub side_place: Option<Place>,
    /// The size of the window when it was last drawn.
    pub viewport: Option<gpui::Size<Pixels>>,
    pub tree_scroll: UniformListScrollHandle,

    pub git: Each<Git>,
    pub git_list: crate::git::GitList,
    /// The file whose repository was shown last because it came to the front.
    pub followed: Option<PathBuf>,
    /// Of the open files, whichever repository they are in.
    pub marks: HashMap<DocId, crate::git::Marks>,
    pub search: Search,
    pub agents: Agents,
    pub brain: BrainState,
    pub tickets: TicketsState,
    pub lsp: Lsp,
    pub started: Started,
    pub nav: Nav,
    pub peek: Option<crate::code::peek::Peek>,
    /// The state last saved for this folder. None: it is not kept.
    pub saved: Option<String>,
    pub kept: crate::workspace::kept::KeptWork,
    /// How changes are shown, once somebody chose it in a diff.
    pub diff_style: Option<hefest_core::config::DiffConfig>,
    pub placed: Option<crate::workspace::session::Placed>,

    /// Keeps the computer awake.
    pub awake: hefest_sys::awake::Keeper,
    pub picker: Option<(Entity<Picker>, Subscription, Option<FocusHandle>)>,
    pub menu: Option<(Point<Pixels>, Vec<Choice>)>,
    pub comment: Option<crate::frame::chrome::Comment>,
    /// The welcome screen is open over the panes.
    pub help: bool,
    /// The chosen way to start on it.
    pub welcome_at: usize,
    pub tour: crate::panes::tour::Tour,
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
                // Nobody tells when something changes that git ignores.
                this.look_beside(cx);
            }
            cx.notify();
        });
        window.on_window_should_close(cx, crate::workspace::sessions::may_close);
        crate::workspace::sessions::join(handle, cx.weak_entity(), cx);

        // Tests leave the real ones alone.
        let paths = Paths::detect().ok().filter(|_| !cfg!(test));
        let (config, problem) = read_config(paths.as_ref());
        let mut config = config.unwrap_or_default();
        let (plugins, wrong) = read_plugins(paths.as_ref(), &mut config);
        let problem = problem.or(wrong);
        // No test may start a real agent, in no session it opens.
        #[cfg(test)]
        {
            let a = &mut config.agents;
            for command in [&mut a.claude, &mut a.copilot, &mut a.codex, &mut a.kiro] {
                *command = "/no/such/agent".into();
            }
        }
        // Every test runs in both frames: once more with this set.
        #[cfg(test)]
        if std::env::var_os("HEFEST_TEST_SHELF").is_some() {
            config.desktop.layout = hefest_core::config::desktop::AppLayout::Parallel;
        }
        let theme = Theme::of(window.appearance(), &config.desktop);
        let data = paths.as_ref().map(|p| p.data_dir.as_path());
        let tour = crate::panes::tour::Tour::new(data);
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
            beside: Beside::new(),
            beside_asked: 0,
            tree_file: None,
            tree_due: false,
            rows: Vec::new(),
            recent: crate::workspace::session::recent(paths.as_ref()),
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
            dock_even: false,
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
            shelf: Default::default(),
            section: Section::Files,
            side_place: None,
            viewport: None,
            tree_scroll: UniformListScrollHandle::new(),
            git: Each::new(Git::new(PathBuf::new(), theme, cx)),
            git_list: Default::default(),
            followed: None,
            marks: HashMap::new(),
            search: Search::new(theme, cx),
            lsp: Lsp::default(),
            started: Started::default(),
            nav: Nav::default(),
            peek: None,
            saved: None,
            kept: Default::default(),
            diff_style: None,
            placed: None,
            awake: crate::app::awake::keeper(),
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
        let updates = cx.observe_global::<crate::app::updates::Updates>(|_, cx| cx.notify());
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
            this.placed = crate::workspace::session::Placed::of(window, cx);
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
                } else {
                    // A piece of a file that is resolved by hand.
                    let mut pieces = self.items().filter_map(|i| match i {
                        Item::Diff(d) => d.read(cx).editing().cloned(),
                        _ => None,
                    });
                    if let Some(e) = pieces.find(|e| e.read(cx).doc().id == p.doc) {
                        e.update(cx, |e, cx| e.parsed(p, cx));
                    }
                }
            }
            Msg::Fs(batch) => self.on_fs(batch, cx),
            Msg::Lsp(run, server, event) => self.on_lsp(run, server, event, cx),
            Msg::Made(made) => self.on_made(made, cx),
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
}

#[cfg(test)]
mod tests;
