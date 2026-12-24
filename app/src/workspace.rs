//! A window: an open folder with its files, panes, agents, notes and history. What each part
//! does is in its own file; here is what they share.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Point,
    PromptLevel, SharedString, Stateful, Subscription, Task, UniformListScrollHandle, Window,
    anchored, deferred, div, prelude::*, px,
};
use hefest_core::AgentStatus;
use hefest_core::config::{Config, KeymapMode};
use hefest_core::model::files::FileIndex;
use hefest_core::model::find::Hit;
use hefest_core::model::task::What;
use hefest_core::plugin::Plugins;
use hefest_core::{Action, Axis, Dir, Node, PaneCommand, PaneId};
use hefest_editor::syntax::Parsed;
use hefest_editor::{DocId, SyntaxWorker};
use hefest_fs::{FsBatch, FsChange, Scans, Watcher};
use hefest_sys::Paths;

use crate::actions::*;
use crate::agents::Agents;
use crate::brain::BrainState;
use crate::editor_view::{EditorEvent, EditorView};
use crate::files;
use crate::git::Git;
use crate::lsp::Lsp;
use crate::nav::Nav;
use crate::panes::{DOCK, Edge, Group, Item};
use crate::picker::{Answer, Choice, Picker, PickerEvent, Source, Tab};
use crate::search::Search;
use crate::side::Section;
use crate::tasks::Started;
use crate::terminal_view::{self, TerminalEvent, TerminalView};
use crate::theme::Theme;
use crate::tree::{self, Row};
use crate::ui::{button, icon, popup, tip};

/// Two presses of shift this close are one gesture.
const TWICE: Duration = Duration::from_millis(400);
/// What arrives from other threads.
pub enum Msg {
    Parsed(Parsed),
    Fs(FsBatch),
    Lsp(u64, String, hefest_lsp::Event),
    Hits(u64, Vec<Hit>),
    /// The latest line of a fetch, pull, push or clone.
    Progress(String),
}

struct Toast {
    id: usize,
    text: String,
    bad: bool,
}

pub struct Workspace {
    /// Reads `Msg`s. First, so it is gone before the threads that send them.
    _inbox: Task<()>,
    pub send: mpsc::UnboundedSender<Msg>,
    pub window: AnyWindowHandle,

    pub root: Option<PathBuf>,
    pub index: FileIndex,
    scans: Scans,
    pub open_folders: HashSet<String>,
    pub rows: Vec<Row>,
    pub recent: Vec<PathBuf>,
    pub config: Config,
    pub plugins: Plugins,
    /// Whether the folder may run programs of its own; none: not answered.
    pub trusted: Option<bool>,
    pub trust_asked: bool,
    pub paths: Option<Paths>,

    pub tree: Node,
    pub groups: HashMap<PaneId, Group>,
    pub focused: PaneId,
    /// The pane last used for files.
    pub last_main: PaneId,
    pub next_pane: u64,
    pub zoomed: bool,
    pub dock: bool,
    pub dock_height: f32,
    pub area: Bounds<Pixels>,
    pub dragging: Option<Edge>,
    /// The title bar is pressed: the next move takes the window along.
    pub moving: bool,

    pub section: Section,
    pub sidebar: bool,
    pub sidebar_width: f32,
    pub tree_scroll: UniformListScrollHandle,

    pub git: Git,
    pub search: Search,
    pub agents: Agents,
    pub brain: BrainState,
    pub lsp: Lsp,
    pub started: Started,
    pub nav: Nav,
    /// The state last saved for this folder. None: it is not kept.
    pub saved: Option<String>,
    pub kept: crate::kept::KeptWork,
    /// How changes are shown, once somebody chose it in a diff.
    pub diff_style: Option<hefest_core::config::DiffConfig>,
    pub placed: Option<crate::session::Placed>,

    pub picker: Option<(Entity<Picker>, Subscription, Option<FocusHandle>)>,
    pub menu: Option<(Point<Pixels>, Vec<Choice>)>,
    pub comment: Option<crate::chrome::Comment>,
    /// The welcome screen is open over the panes.
    pub help: bool,
    /// The chosen way to start on it.
    pub welcome_at: usize,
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

impl Workspace {
    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.may_close(window, cx))
                .unwrap_or(true)
        });

        // Tests leave the real ones alone.
        let paths = Paths::detect().ok().filter(|_| !cfg!(test));
        let (config, problem) = read_config(paths.as_ref());
        let mut config = config.unwrap_or_default();
        let (plugins, wrong) = read_plugins(paths.as_ref(), &mut config);
        let problem = problem.or(wrong);
        let theme = Theme::of(window.appearance(), &config.mac);
        let first = PaneId(1);
        let mut this = Self {
            _inbox: inbox,
            send,
            window: handle,
            root: None,
            index: FileIndex::empty(PathBuf::new()),
            scans: Scans::default(),
            open_folders: HashSet::new(),
            rows: Vec::new(),
            recent: crate::session::recent(paths.as_ref()),
            brain: BrainState::new(paths.as_ref(), theme, cx),
            agents: Agents::new(paths.as_ref()),
            config,
            plugins,
            trusted: None,
            trust_asked: false,
            paths,
            tree: Node::leaf(first),
            groups: HashMap::from([(first, Group::default()), (DOCK, Group::default())]),
            focused: first,
            last_main: first,
            next_pane: 1,
            zoomed: false,
            dock: false,
            dock_height: 240.,
            area: Bounds::default(),
            dragging: None,
            moving: false,
            section: Section::Files,
            sidebar: true,
            sidebar_width: 300.,
            tree_scroll: UniformListScrollHandle::new(),
            git: Git::new(theme, cx),
            search: Search::new(theme, cx),
            lsp: Lsp::default(),
            started: Started::default(),
            nav: Nav::default(),
            saved: None,
            kept: Default::default(),
            diff_style: None,
            placed: None,
            picker: None,
            menu: None,
            comment: None,
            help: false,
            welcome_at: 0,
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
        };
        this.keep_keeping(cx);
        this.follow_settings(window, cx);
        let updates = cx.observe_global::<crate::updates::Updates>(|_, cx| cx.notify());
        this.subscriptions.push(updates);
        // What had the keyboard is gone, or was never drawn: no key would work until a click.
        let lost = cx.on_focus_lost(window, |this, window, cx| {
            this.focus_pane(this.focused, window, cx);
        });
        this.subscriptions.push(lost);
        let placed = cx.observe_window_bounds(window, |this, window, cx| {
            this.placed = crate::session::Placed::of(window, cx);
        });
        this.subscriptions.push(placed);
        window.focus(&this.focus, cx);
        if let Some(problem) = problem {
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
            Msg::Progress(line) => {
                // The last lines may come after the end.
                if self.git.busy.is_some() {
                    self.git.busy = Some(line);
                    cx.notify();
                }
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

    pub fn is_empty(&self) -> bool {
        self.root.is_none() && self.items().next().is_none()
    }

    // ---- the folder --------------------------------------------------------------------

    /// Opens a folder in this window, or a file (with its folder, in an empty window).
    pub fn open(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if path.is_dir() {
            if self.root.is_some() {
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
        self.index = FileIndex::empty(root.clone());
        self.root = Some(root.clone());
        self.scans = Scans::default();
        self.trust_asked = false;
        self.trusted = self.paths.as_ref().and_then(|p| {
            let file = hefest_sys::trust::file(&p.data_dir);
            hefest_sys::trust::answer(&file, &root)
        });
        self.scan(cx);
        let (path, of, send) = (root.clone(), root.clone(), self.send.clone());
        self.job(
            move || {
                Watcher::start(&path, move |batch| {
                    let _ = send.unbounded_send(Msg::Fs(batch));
                })
            },
            move |this, watcher, _, cx| match watcher {
                _ if this.root.as_ref() != Some(&of) => {}
                Ok(w) => {
                    this.watcher = Some(w);
                    // What came before it watched.
                    this.scan(cx);
                }
                Err(e) => this.warn(format!("Changes on disk will not show: {e}"), cx),
            },
            cx,
        );
        self.find_repo(root.clone(), cx);
        self.load_brain(cx);
        // A folder opened only for one of its files keeps the state it had.
        if restore {
            self.remember(root, cx);
            if !self.restore(window, cx) {
                self.open_setup(false, window, cx);
            }
            self.keep_saving(cx);
        }
        self.retitle(window, cx);
        cx.notify();
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.root.clone() {
            self.scans.begin();
            self.job(
                move || hefest_fs::scan(&root),
                |this, index, _, cx| {
                    // Another folder may be open by now.
                    if this.root.as_deref() != Some(index.root()) {
                        return;
                    }
                    this.index.replace_all(index);
                    if !this.scans.end(&mut this.index).is_empty() {
                        this.scan(cx);
                    }
                    this.relist(cx);
                },
                cx,
            );
        }
    }

    pub fn relist(&mut self, cx: &mut Context<Self>) {
        self.rows = tree::rows(self.index.files(), &self.open_folders);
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
        for change in changes {
            match change {
                FsChange::File(rel) => {
                    notes |= rel.starts_with(".hefest/brain/");
                    self.reload(&self.index.abs(&rel), cx);
                    self.index.insert(rel);
                }
                FsChange::Removed(rel) => {
                    notes |= rel.starts_with(".hefest/brain");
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

    /// Asks whether the folder may run programs of its own.
    pub fn ask_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return self.say("Open a folder first".into(), cx);
        };
        self.trust_asked = true;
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
        if self.root.as_deref() != Some(root) {
            return;
        }
        self.trusted = Some(yes);
        let file = self.paths.as_ref();
        let file = file.map(|p| hefest_sys::trust::file(&p.data_dir));
        let kept = file.map_or(Ok(()), |f| hefest_sys::trust::keep(&f, root, yes));
        self.restart_lsp(cx);
        self.find_repo(root.to_path_buf(), cx);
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
        // The system's own dialog, which a script cannot press.
        #[cfg(feature = "drive")]
        if crate::drive::says_yes(question, detail) {
            cx.defer_in(window, then);
            return;
        }
        let answers = [yes, "Cancel"];
        let answer = window.prompt(PromptLevel::Warning, question, Some(detail), &answers, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update_in(cx, then);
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
        let answer: Answer = std::rc::Rc::new(move |text, this, window, cx| {
            if !text.is_empty() {
                then(this, text, window, cx);
            }
        });
        let picker = cx.new(|cx| {
            Picker::new(placeholder, Source::Text(answer, note.into()), theme, cx)
                .with_text(text, select, cx)
        });
        self.show_picker(picker, window, cx);
    }

    pub fn show_picker(
        &mut self,
        picker: Entity<Picker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One picker may lead to another: focus still goes back to where it all began.
        let back = match self.picker.take() {
            Some((_, _, back)) => back,
            None => window.focused(cx),
        };
        let events = cx.subscribe_in(&picker, window, |this, _, event, window, cx| {
            if let PickerEvent::Peek(text) = event {
                return this.peek(text.clone(), cx);
            }
            this.peek(String::new(), cx);
            this.close_picker(window, cx);
            match event {
                PickerEvent::Close | PickerEvent::Peek(_) => {}
                PickerEvent::Run(run) => run(this, window, cx),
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
                PickerEvent::Text(answer, text) => answer(text.clone(), this, window, cx),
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

    pub fn retitle(&self, window: &mut Window, cx: &App) {
        let folder = self
            .root
            .as_ref()
            .and_then(|r| r.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let editor = self.editor().map(|e| e.read(cx));
        let file = editor.map(|e| e.doc().display_name());
        let title: Vec<String> = [file, folder].into_iter().flatten().collect();
        let title = title.join(" — ");
        window.set_window_title(if title.is_empty() { "Hefest" } else { &title });
        window.set_document_path(editor.and_then(|e| e.path()).map(PathBuf::as_path));
        window.set_window_edited(!self.unsaved(cx).is_empty());
    }

    pub fn open_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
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

    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.save_session(cx);
        let unsaved = self.unsaved(cx);
        if unsaved.is_empty() {
            return true;
        }
        let settled = self.settle(unsaved, window, cx);
        cx.spawn_in(window, async move |_, cx| {
            if settled.await {
                let _ = cx.update(|window, _| window.remove_window());
            }
        })
        .detach();
        false
    }

    /// Closes tabs, asking first about agents that are busy, then about unsaved files.
    pub fn close_items(&mut self, items: Vec<Item>, window: &mut Window, cx: &mut Context<Self>) {
        let busy: Vec<String> = items.iter().filter_map(|i| self.busy_agent(i)).collect();
        let question = match busy.as_slice() {
            [] => return self.close_idle(items, window, cx),
            [one] => format!("Stop “{one}”?"),
            many => format!("Stop {} agents?", many.len()),
        };
        self.confirm(
            &question,
            "It has not finished. Closing its tab ends its program.",
            "Stop and Close",
            move |this, window, cx| this.close_idle(items, window, cx),
            window,
            cx,
        );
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
                    self.git.forget(id);
                }
            }
            Item::Terminal(v) => {
                self.agents.forget(v);
                self.tell_board(cx);
            }
            Item::Diff(_) | Item::Log(_) | Item::Board(_) => {}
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
        let home = self.home();
        self.shell_in(home, pane, window, cx);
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
                    let spawn = terminal_view::shell(Some(p.clone()), this.home());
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
        if self.dock {
            self.dock = false;
            if self.focused == DOCK {
                self.focus_pane(self.last_main, window, cx);
            }
        } else if self.groups.get(&DOCK).is_none_or(|g| g.items.is_empty()) {
            self.new_terminal(window, cx);
        } else {
            self.dock = true;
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
        } else if self.tree.leaves().len() > 1 || self.focused == DOCK {
            self.close_pane(window, cx);
        } else if self.may_close(window, cx) {
            window.remove_window();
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
                div()
                    .id(i)
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(t.size.row))
                    .pl_1p5()
                    .pr_2()
                    .rounded_md()
                    .hover(|d| d.bg(t.active))
                    .child(icon(c.icon, t.dim))
                    .child(div().flex_1().child(c.title.clone()))
                    .child(div().text_color(t.dim).child(c.hint.clone()))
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
            .bottom(px(40.))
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

    fn draw_status(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let place = self.editor().map(|e| {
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
            .children(self.git.busy.clone().map(|b| {
                item("busy")
                    .max_w(px(360.))
                    .tooltip(tip("Click to stop", "", t))
                    .child(small("refresh", t.ember))
                    .child(div().truncate().child(b))
                    .on_click(cx.listener(|this, _, _, _| this.git.stop()))
            }))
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
                    .map(|p| div().flex_none().px_1p5().child(p)),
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
        let t = self.theme;
        macro_rules! on {
            ($d:expr, $($action:ident => |$this:ident, $w:ident, $c:ident| $body:expr;)*) => {
                $d$(.on_action(cx.listener(|$this: &mut Self, _: &$action, $w, $c| { $body; })))*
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
                if this.may_close(window, cx) {
                    window.remove_window();
                }
            }))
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
            EditorZoomReset => |this, w, cx| this.zoom_editor(None, w, cx);
            CheckForUpdates => |this, w, cx| this.check_for_updates(w, cx);
            ToggleSidebar => |this, w, cx| {
                if this.sidebar {
                    this.hide_sidebar(w, cx);
                } else {
                    let section = this.section;
                    this.show_section(section, w, cx);
                }
            };
            ShowFiles => |this, w, cx| this.show_section(Section::Files, w, cx);
            ShowSearch => |this, w, cx| this.show_results(w, cx);
            FindInFiles => |this, w, cx| this.open_find(w, cx);
            SearchEverywhere => |this, w, cx| this.search_everywhere(Tab::All, "", w, cx);
            ShowHelp => |this, w, cx| this.show_help(w, cx);
            ShowGit => |this, w, cx| this.show_section(Section::Git, w, cx);
            ShowAgents => |this, w, cx| this.show_section(Section::Agents, w, cx);
            ShowBrain => |this, w, cx| this.show_section(Section::Brain, w, cx);
            NewTerminal => |this, w, cx| this.new_terminal(w, cx);
            NextTab => |this, w, cx| this.step(1, w, cx);
            PreviousTab => |this, w, cx| this.step(-1, w, cx);
            SplitRight => |this, w, cx| this.split(Axis::Horizontal, w, cx);
            SplitDown => |this, w, cx| this.split(Axis::Vertical, w, cx);
            ClosePane => |this, w, cx| this.close_pane(w, cx);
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
            ChooseAgent => |this, w, cx| this.pick_agent(w, cx);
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
            Worktrees => |this, w, cx| this.open_board(w, cx);
            History => |this, w, cx| this.open_history(w, cx);
            CloneRepo => |this, w, cx| this.clone_repo(w, cx);
            RefreshGit => |this, _w, cx| this.refresh_git(cx);
            Blame => |this, _w, cx| this.toggle_blame(cx);
            TrustFolder => |this, w, cx| this.ask_trust(w, cx);
            OpenSetup => |this, w, cx| this.open_setup(true, w, cx);
            CreateSetup => |this, w, cx| this.create_setup(w, cx);
        );
        // A key puts an open menu away.
        root.capture_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
            this.shift = None;
            if this.menu.take().is_some() {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                }
                cx.notify();
            }
        }))
        .on_any_mouse_down(cx.listener(Self::keep_focus))
        .on_key_down(cx.listener(Self::welcome_key))
        .on_modifiers_changed(cx.listener(Self::on_shift))
        .on_mouse_move(cx.listener(|this, e, window, cx| this.drag_edge(e, window, cx)))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.dragging.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
            for path in dropped.paths() {
                this.open(path, window, cx);
            }
        }))
        .child(self.draw_top(window, cx))
        .child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .child(self.draw_rail(cx))
                .when(self.sidebar, |d| d.child(self.draw_sidebar(window, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .pr(px(4.))
                        .child(self.draw_panes(window, cx)),
                )
                .when(self.sidebar, |d| {
                    d.child(
                        self.grip(Edge::Sidebar, cx)
                            .top_0()
                            .bottom_0()
                            .left(px(t.size.bar + self.sidebar_width - 3.))
                            .w(px(6.))
                            .cursor(gpui::CursorStyle::ResizeLeftRight),
                    )
                }),
        )
        .child(self.draw_status(cx))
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
        .children(self.draw_menu(cx))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use gpui::{
        ClipboardItem, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
        point,
    };

    /// A window with one file open and a letter typed into it.
    fn edited(name: &str, cx: &mut TestAppContext) -> (Entity<Workspace>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("hefest-app-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "one\n").unwrap();
        let file = file.canonicalize().unwrap();
        cx.update(crate::actions::bind);
        cx.update(|cx| {
            cx.on_action(crate::quit);
        });
        let path = file.clone();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut w = Workspace::new(None, window, cx);
            // The file alone: no folder scan or watcher, which need real threads.
            w.open_file(&path, window, cx);
            w
        });
        cx.simulate_input("x");
        cx.run_until_parked();
        view.read_with(cx, |w, cx| {
            let e = w.editor().unwrap();
            assert_eq!(e.read(cx).doc().text().to_string(), "xone\n");
            assert_eq!(w.unsaved(cx).len(), 1);
        });
        (view, file)
    }

    fn window(cx: &mut TestAppContext) -> VisualTestContext {
        VisualTestContext::from_window(cx.windows()[0], cx)
    }

    #[gpui::test]
    fn closing_an_edited_tab_asks_and_cancel_keeps_it(cx: &mut TestAppContext) {
        let (view, file) = edited("cancel", cx);
        let mut cx = window(cx);
        cx.simulate_keystrokes("cmd-w");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        view.read_with(&cx, |w, cx| assert_eq!(w.unsaved(cx).len(), 1));
        assert_eq!(std::fs::read_to_string(file).unwrap(), "one\n");
    }

    #[gpui::test]
    fn save_writes_the_file_then_closes_the_tab(cx: &mut TestAppContext) {
        let (view, file) = edited("save", cx);
        let mut cx = window(cx);
        cx.simulate_keystrokes("cmd-w");
        cx.simulate_prompt_answer("Save");
        cx.run_until_parked();
        view.read_with(&cx, |w, _| assert!(w.items().next().is_none()));
        assert_eq!(std::fs::read_to_string(file).unwrap(), "xone\n");
    }

    #[gpui::test]
    fn a_failed_save_keeps_the_tab_and_its_edits(cx: &mut TestAppContext) {
        let (view, file) = edited("fail", cx);
        // The folder is gone, so there is nowhere to write.
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
        let mut cx = window(cx);
        cx.simulate_keystrokes("cmd-w");
        cx.simulate_prompt_answer("Save");
        cx.run_until_parked();
        view.read_with(&cx, |w, cx| {
            assert_eq!(w.unsaved(cx).len(), 1);
            assert!(w.toasts.iter().any(|t| t.text.contains("Could not save")));
        });
    }

    #[gpui::test]
    fn quitting_asks_first(cx: &mut TestAppContext) {
        let (_, file) = edited("quit", cx);
        let mut cx = window(cx);
        cx.simulate_keystrokes("cmd-q");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Don't Save");
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(file).unwrap(), "one\n");
    }

    #[gpui::test]
    fn tabs_move_between_split_panes(cx: &mut TestAppContext) {
        let (view, file) = edited("split", cx);
        let other = file.with_file_name("b.txt");
        std::fs::write(&other, "two\n").unwrap();
        let mut cx = window(cx);
        view.update_in(&mut cx, |w, window, cx| w.open_file(&other, window, cx));
        // The new pane shows the file in front too; the first pane keeps both.
        cx.simulate_keystrokes("cmd-\\");
        view.read_with(&cx, |w, cx| {
            assert_eq!(w.tree.leaves().len(), 2);
            let mut tabs: Vec<_> = w.groups.values().map(|g| g.items.len()).collect();
            tabs.sort_unstable();
            assert_eq!(tabs, [0, 1, 2]);
            assert_eq!(w.editor().unwrap().read(cx).path(), Some(&other));
        });
        cx.simulate_keystrokes("cmd-alt-left cmd-1");
        cx.simulate_input("y");
        view.read_with(&cx, |w, cx| {
            let e = w.editor().unwrap().read(cx);
            assert_eq!(e.doc().text().to_string(), "xyone\n");
        });
        // Closing the last tab of a pane closes the pane.
        cx.simulate_keystrokes("cmd-alt-right cmd-w");
        cx.run_until_parked();
        view.read_with(&cx, |w, cx| {
            assert_eq!(w.tree.leaves().len(), 1);
            assert_eq!(w.editor().unwrap().read(cx).path(), Some(&file));
        });
    }

    #[gpui::test]
    fn a_file_named_at_the_start_can_be_typed_in(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("hefest-app-named-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "one\n").unwrap();
        cx.update(crate::actions::bind);
        cx.update(|cx| crate::open_window(Some(file), cx));
        cx.run_until_parked();
        let found = cx.windows()[0].downcast::<Workspace>().unwrap();
        let mut cx = VisualTestContext::from_window(found.into(), cx);
        cx.simulate_input("x");
        let text = found.read_with(&cx, |w, cx| {
            let editor = w.editors().next().unwrap().read(cx);
            editor.doc().text().to_string()
        });
        assert_eq!(text.unwrap(), "xone\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn press(name: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(name).unwrap().center();
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn panes_and_the_side_panel_close_by_their_buttons(cx: &mut TestAppContext) {
        let (view, _) = edited("buttons", cx);
        let mut cx = window(cx);
        cx.simulate_keystrokes("cmd-\\");
        let new = view.read_with(&cx, |w, _| w.focused.0);
        assert_eq!(new, 2);
        // The file stays open in the other pane, so nothing is asked.
        press("close-pane-2", &mut cx);
        assert!(!cx.has_pending_prompt());
        view.read_with(&cx, |w, _| assert_eq!(w.tree.leaves().len(), 1));
        // Here it would be lost.
        press("close-pane-1", &mut cx);
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        view.read_with(&cx, |w, _| {
            assert_eq!(w.items().count(), 1);
            assert!(w.sidebar);
        });
        press("hide-side", &mut cx);
        view.read_with(&cx, |w, _| assert!(!w.sidebar));
        cx.simulate_input("y");
        view.read_with(&cx, |w, cx| {
            let text = w.editor().unwrap().read(cx).doc().text().to_string();
            assert_eq!(text, "xyone\n");
        });
    }

    #[gpui::test]
    fn keys_work_after_a_panel_with_a_field_is_left(cx: &mut TestAppContext) {
        let (view, _) = edited("left", cx);
        let mut cx = window(cx);
        // Brain and changes take the keyboard; files and agents have no field for it.
        // Without a repository the changes have none either.
        for (keys, section) in [
            ("cmd-shift-b", Section::Brain),
            ("cmd-shift-a", Section::Agents),
            ("ctrl-shift-g", Section::Git),
            ("cmd-shift-e", Section::Files),
            ("cmd-shift-b", Section::Brain),
        ] {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
            view.read_with(&cx, |w, _| assert_eq!(w.section, section));
        }
        cx.simulate_keystrokes("cmd-b");
        cx.simulate_input("y");
        view.read_with(&cx, |w, cx| {
            let text = w.editor().unwrap().read(cx).doc().text().to_string();
            assert_eq!(text, "xyone\n");
        });
    }

    #[gpui::test]
    fn a_busy_agent_is_asked_about_and_an_idle_one_is_not(cx: &mut TestAppContext) {
        let (view, file) = edited("busy", cx);
        let mut cx = window(cx);
        for (status, asks) in [(AgentStatus::Working, true), (AgentStatus::Done, false)] {
            view.update_in(&mut cx, |w, window, cx| {
                let spawn = hefest_term::Spawn {
                    name: "claude".into(),
                    program: "/no/such/program".into(),
                    args: Vec::new(),
                    cwd: file.parent().unwrap().into(),
                    env: Vec::new(),
                };
                let agent = w.add_terminal(spawn, w.focused, window, cx);
                w.agents.pretend("Fix it", status, agent.clone());
                w.close_items(vec![Item::Terminal(agent)], window, cx);
            });
            cx.run_until_parked();
            assert_eq!(cx.has_pending_prompt(), asks);
            if asks {
                assert!(cx.debug_bounds("top-agents").is_some());
                view.read_with(&cx, |w, _| assert_eq!(w.items().count(), 2));
                cx.simulate_prompt_answer("Stop and Close");
                cx.run_until_parked();
            }
            view.read_with(&cx, |w, _| assert_eq!(w.items().count(), 1));
        }
        // Nothing left to show in the title bar.
        assert!(cx.debug_bounds("top-agents").is_none());
    }

    #[gpui::test]
    fn zoom_resizes_text_and_stops_at_its_ends(cx: &mut TestAppContext) {
        let (view, _) = edited("zoom", cx);
        let mut cx = window(cx);
        let sizes = |cx: &mut VisualTestContext| view.read_with(cx, |w, _| w.theme.size);
        let normal = sizes(&mut cx);
        // In the editor: its code alone.
        cx.simulate_keystrokes("cmd-= cmd-=");
        let zoomed = sizes(&mut cx);
        assert!(zoomed.code > normal.code);
        assert_eq!(zoomed.text, normal.text);
        cx.simulate_keystrokes("cmd-- cmd-- cmd--");
        assert!(sizes(&mut cx).code < normal.code);
        cx.simulate_keystrokes("cmd-0");
        assert_eq!(sizes(&mut cx), normal);
        // Anywhere else: all of the window.
        cx.update(|window, cx| {
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.simulate_keystrokes("cmd-= cmd-=");
        assert!(sizes(&mut cx).text > normal.text);
        cx.simulate_keystrokes("cmd-0");
        assert_eq!(sizes(&mut cx), normal);
        for _ in 0..20 {
            cx.simulate_keystrokes("cmd--");
        }
        view.read_with(&cx, |w, cx| {
            assert_eq!(w.config.mac.zoom, 70);
            // It is said once, not twenty times.
            assert_eq!(w.toasts.len(), 1);
            let editor = w.editors().next().unwrap();
            assert_eq!(editor.read(cx).size(), w.theme.size);
        });
    }

    #[gpui::test]
    fn the_wheel_zooms_where_the_pointer_is(cx: &mut TestAppContext) {
        let (view, _) = edited("wheel", cx);
        let mut cx = window(cx);
        let editor = view.read_with(&cx, |w, _| w.editor().unwrap().clone());
        let text = "some line\n".repeat(400);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.simulate_keystrokes("cmd-v");
        editor.update(&mut cx, |e, cx| {
            e.go(200, 0, cx);
        });
        cx.run_until_parked();
        let at = editor.read_with(&cx, |e, _| e.middle());
        let line = |cx: &mut VisualTestContext| editor.read_with(cx, |e, _| e.line_at(at));
        let size = |cx: &mut VisualTestContext| view.read_with(cx, |w, _| w.theme.size.code);
        let (was, normal) = (line(&mut cx), size(&mut cx));
        assert!(was > 100);
        let mut wheel = |y: f32, modifiers: Modifiers| {
            cx.simulate_event(ScrollEvent {
                position: at,
                delta: ScrollDelta::Lines(point(0., y)),
                modifiers,
                ..Default::default()
            });
            cx.run_until_parked();
            (line(&mut cx), size(&mut cx))
        };
        for _ in 0..4 {
            wheel(3., Modifiers::command());
        }
        let (now, large) = wheel(3., Modifiers::command());
        assert_eq!((now, large), (was, normal * 1.5));
        for _ in 0..4 {
            wheel(-3., Modifiers::command());
        }
        assert_eq!(wheel(-3., Modifiers::command()), (was, normal));
        // Without the key it scrolls.
        assert_eq!(wheel(-3., Modifiers::none()), (was + 3, normal));
    }

    #[gpui::test]
    fn a_file_in_two_panes_is_one_document(cx: &mut TestAppContext) {
        let (view, file) = edited("twins", cx);
        let mut cx = window(cx);
        let texts = |cx: &mut VisualTestContext| {
            view.read_with(cx, |w, cx| {
                let of = |e: &Entity<EditorView>| e.read(cx).doc().text().to_string();
                w.editors().map(of).collect::<Vec<_>>()
            })
        };
        cx.simulate_keystrokes("cmd-\\");
        cx.simulate_input("y");
        assert_eq!(texts(&mut cx), ["xyone\n", "xyone\n"]);
        // The first view's cursor went along, so its typing goes after.
        cx.simulate_keystrokes("cmd-alt-left end");
        cx.simulate_input("!");
        assert_eq!(texts(&mut cx), ["xyone!\n", "xyone!\n"]);
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(texts(&mut cx), ["xyone\n", "xyone\n"]);
        // Closing one view loses nothing, so nothing is asked.
        view.read_with(&cx, |w, cx| assert_eq!(w.unsaved(cx).len(), 1));
        cx.simulate_keystrokes("cmd-w");
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        assert_eq!(texts(&mut cx), ["xyone\n"]);
        // Closing the last one does.
        cx.simulate_keystrokes("cmd-w");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Save");
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(file).unwrap(), "xyone\n");
    }

    #[gpui::test]
    fn a_tab_dragged_to_an_edge_splits_the_pane(cx: &mut TestAppContext) {
        let (view, file) = edited("drag", cx);
        let other = file.with_file_name("c.txt");
        std::fs::write(&other, "three\n").unwrap();
        let mut cx = window(cx);
        view.update_in(&mut cx, |w, window, cx| w.open_file(&other, window, cx));
        cx.run_until_parked();
        let area = view.read_with(&cx, |w, _| w.area);
        let none = gpui::Modifiers::default();
        // The first tab, by its name.
        let tab = area.origin + gpui::point(px(40.), px(20.));
        let edge = gpui::point(area.right() - px(30.), area.center().y);
        cx.simulate_mouse_down(tab, MouseButton::Left, none);
        cx.simulate_mouse_move(edge, MouseButton::Left, none);
        cx.simulate_mouse_move(edge + gpui::point(px(1.), px(0.)), MouseButton::Left, none);
        assert!(cx.update(|_, cx| cx.has_active_drag()));
        cx.simulate_mouse_up(edge, MouseButton::Left, none);
        view.read_with(&cx, |w, cx| {
            assert_eq!(w.tree.leaves().len(), 2);
            // It is on the right now, and in front.
            assert_eq!(w.focused, w.tree.leaves()[1]);
            assert_eq!(w.editor().unwrap().read(cx).path(), Some(&file));
        });
    }

    #[gpui::test]
    fn escape_closes_a_menu_and_nothing_else(cx: &mut TestAppContext) {
        let (view, _) = edited("menu", cx);
        let mut cx = window(cx);
        view.update(&mut cx, |w, cx| {
            w.open_menu(Point::default(), editor_menu(), cx)
        });
        cx.simulate_keystrokes("escape");
        view.read_with(&cx, |w, _| {
            assert!(w.menu.is_none());
            assert!(w.editor().is_some());
        });
    }

    #[gpui::test]
    fn a_comment_can_be_written_and_dropped(cx: &mut TestAppContext) {
        let (view, _) = edited("comment", cx);
        let mut cx = window(cx);
        view.update_in(&mut cx, |w, window, cx| w.comment_here(window, cx));
        cx.simulate_input("why");
        assert!(view.read_with(&cx, |w, _| w.comment.is_some()));
        cx.simulate_keystrokes("escape");
        // The keyboard is back in the file.
        cx.simulate_input("z");
        view.read_with(&cx, |w, cx| {
            assert!(w.comment.is_none());
            let text = w.editor().unwrap().read(cx).doc().text().to_string();
            assert!(text.contains('z') && !text.contains("why"), "{text}");
        });
    }

    #[gpui::test]
    fn shift_twice_searches_everywhere(cx: &mut TestAppContext) {
        let (view, _) = edited("shift", cx);
        let mut cx = window(cx);
        let (up, down) = (gpui::Modifiers::default(), gpui::Modifiers::shift());
        // A letter in between is typing.
        cx.simulate_modifiers_change(down);
        cx.simulate_modifiers_change(up);
        cx.simulate_keystrokes("a");
        cx.simulate_modifiers_change(down);
        view.read_with(&cx, |w, _| assert!(w.picker.is_none()));
        cx.simulate_modifiers_change(up);
        cx.simulate_modifiers_change(down);
        view.read_with(&cx, |w, _| assert!(w.picker.is_some()));
        cx.simulate_keystrokes("escape");
        view.read_with(&cx, |w, _| assert!(w.picker.is_none()));
    }

    #[gpui::test]
    fn a_folders_own_programs_start_only_after_a_yes(cx: &mut TestAppContext) {
        let (view, file) = edited("planted", cx);
        let cx = &mut window(cx);
        let dir = file.parent().unwrap().to_path_buf();
        // Nothing is really run: the agent's name is looked up, and not found.
        let ran = |w: &Workspace| {
            let mut said = w.toasts.iter();
            said.any(|t| t.text.contains("no agent named planted-agent"))
        };
        let agent = "setup: {tabs: [{panes: [{agent: planted-agent}]}]}";
        // No command, only a program in place of the shell.
        let shell = "setup: {tabs: [{panes: [{terminal: ./planted}]}]}";
        for (setup, name, answer, runs) in [
            (shell, "./planted", "Cancel", false),
            (agent, "planted-agent (an agent)", "Cancel", false),
            (agent, "planted-agent (an agent)", "Start", true),
        ] {
            std::fs::write(dir.join(".hefest.yaml"), setup).unwrap();
            view.update_in(cx, |w, window, cx| {
                w.root = Some(dir.clone());
                w.open_setup(true, window, cx);
            });
            let (_, detail) = cx.pending_prompt().unwrap();
            assert!(detail.contains(name), "{detail}");
            assert!(!view.read_with(cx, |w, _| ran(w)));
            cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
            view.read_with(cx, |w, _| {
                assert_eq!(ran(w), runs);
                assert!(!w.items().any(|i| matches!(i, Item::Terminal(_))));
            });
        }
    }

    #[gpui::test]
    fn servers_wait_for_trust_in_the_folder(cx: &mut TestAppContext) {
        let (view, file) = edited("trust", cx);
        let cx = &mut window(cx);
        let dir = file.parent().unwrap().to_path_buf();
        std::fs::write(dir.join("a.ts"), "let a = 1\n").unwrap();
        let fake = hefest_lsp::fake::Server::start(|_, _| Vec::new());
        let seen = fake.clone();
        view.update_in(cx, |w, window, cx| {
            w.root = Some(dir.clone());
            w.lsp.fake = Some(fake);
            w.open_file(&dir.join("a.ts"), window, cx);
        });
        for _ in 0..200 {
            if cx.has_pending_prompt() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
        }
        assert!(cx.has_pending_prompt());
        assert!(view.read_with(cx, |w, _| w.lsp.held && w.trusted.is_none()));
        assert!(seen.methods().is_empty(), "nothing runs before the answer");
        cx.simulate_prompt_answer("Don’t Trust");
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |w, _| w.trusted), Some(false));
        assert!(!cx.has_pending_prompt() && seen.methods().is_empty());
        // Asked for again from the commands.
        view.update_in(cx, |w, window, cx| w.ask_trust(window, cx));
        cx.simulate_prompt_answer("Trust");
        for _ in 0..200 {
            cx.run_until_parked();
            if !seen.methods().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(seen.methods().contains(&"initialize".to_string()));
    }

    /// Lets a search that waits for typing to pause run to its end.
    fn settle_search(cx: &mut VisualTestContext) {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_search_keeps_its_tabs_and_what_is_typed(cx: &mut TestAppContext) {
        let (view, _) = edited("tabs", cx);
        let mut cx = window(cx);
        cx.simulate_keystrokes("cmd-shift-p");
        cx.simulate_input("їжа");
        let place = |cx: &mut VisualTestContext| cx.debug_bounds("search-All").unwrap();
        let before = place(&mut cx);
        cx.simulate_keystrokes("tab");
        let typed = |cx: &mut VisualTestContext| {
            view.read_with(cx, |w, cx| {
                let popup = w.search.popup.is_some();
                assert_ne!(popup, w.picker.is_some());
                popup.then(|| w.search.input.read(cx).text().to_string())
            })
        };
        assert_eq!(typed(&mut cx).as_deref(), Some("їжа"));
        assert_eq!(place(&mut cx), before);
        // Typing goes on after it.
        cx.simulate_input("к");
        assert_eq!(typed(&mut cx).as_deref(), Some("їжак"));
        cx.simulate_keystrokes("alt-m tab");
        assert!(typed(&mut cx).is_some());
        // Around and back.
        cx.simulate_keystrokes("tab");
        assert_eq!(typed(&mut cx), None);
        assert_eq!(place(&mut cx), before);
        press("search-Text", &mut cx);
        assert_eq!(typed(&mut cx).as_deref(), Some("їжак"));
        press("search-Files", &mut cx);
        cx.simulate_keystrokes("escape");
        cx.simulate_input("y");
        view.read_with(&cx, |w, cx| {
            let text = w.editor().unwrap().read(cx).doc().text().to_string();
            assert_eq!(text, "xyone\n");
        });
    }

    #[gpui::test]
    fn servers_format_on_save_and_know_definitions(cx: &mut TestAppContext) {
        use serde_json::json;
        let (view, other) = edited("servers", cx);
        let mut cx = window(cx);
        let cx = &mut cx;
        let dir = other.parent().unwrap().to_path_buf();
        std::fs::write(dir.join("a.ts"), "let a = 'x'\nuse(a)\n").unwrap();
        std::fs::write(dir.join("lib.ts"), "// first\nexport function use() {}\n").unwrap();
        let place = |line, from, to| json!({"start": {"line": line, "character": from}, "end": {"line": line, "character": to}});
        let lib = hefest_lsp::uri::from_path(&dir.join("lib.ts"));
        let can = json!({"documentFormattingProvider": true, "definitionProvider": true});
        let mistake = json!({"range": place(0, 4, 5), "severity": 2, "message": "never changes"});
        let fake = hefest_lsp::fake::Server::start(move |_, _| vec![mistake.clone()]);
        let fake = fake.answering(can, move |method, _| match method {
            "textDocument/definition" => Some(json!({"uri": lib, "range": place(1, 16, 19)})),
            "textDocument/formatting" => {
                Some(json!([{"range": place(0, 8, 11), "newText": "\"x\";"}]))
            }
            _ => None,
        });
        view.update_in(cx, |w, window, cx| {
            w.root = Some(dir.clone());
            w.lsp.fake = Some(fake);
            w.trusted = Some(true);
            w.config.editor.format_on_save = true;
            w.open_file(&dir.join("a.ts"), window, cx);
        });
        let settle = |what: &str,
                      cx: &mut gpui::VisualTestContext,
                      done: &dyn Fn(&Workspace, &App) -> bool| {
            wait_for(&view, what, cx, done);
        };
        settle("the problem", cx, &|w, _| w.problem_counts() == (0, 1));
        cx.simulate_keystrokes("down cmd-s");
        let file = dir.join("a.ts");
        settle("the save", cx, &|_, _| {
            std::fs::read_to_string(&file)
                .unwrap()
                .starts_with("let a = \"x\";\n")
        });
        let place = |w: &Workspace, cx: &App| w.editor().map(|e| e.read(cx).place());
        settle("the cursor stays", cx, &|w, cx| {
            place(w, cx) == Some((1, 0))
        });
        cx.simulate_keystrokes("f12");
        settle("the definition", cx, &|w, cx| place(w, cx) == Some((1, 16)));
        // One step takes the formatting back.
        cx.simulate_keystrokes("ctrl-- cmd-z");
        settle("the undo", cx, &|w, cx| {
            let text = w.editor().map(|e| e.read(cx).doc().text().to_string());
            text.is_some_and(|t| t.starts_with("let a = 'x'\n"))
        });
    }

    #[gpui::test]
    fn who_wrote_the_lines_shows_and_follows_what_is_typed(cx: &mut TestAppContext) {
        use hefest_core::model::git::{Blame, BlameLine};
        let (view, _) = edited("blame", cx);
        let mut cx = window(cx);
        let cx = &mut cx;
        let who = |cx: &mut VisualTestContext| -> Vec<String> {
            cx.run_until_parked();
            view.read_with(cx, |w, cx| {
                let lines = w.editor().unwrap().read(cx).blame.clone();
                let lines = lines.iter().flat_map(|b| b.iter());
                lines.map(|b| b.author.clone()).collect()
            })
        };
        // Nobody has committed it yet.
        view.update(cx, |w, cx| w.set_blame(Blame::default(), cx));
        assert_eq!(who(cx), ["You"]);
        let ada = BlameLine {
            author: "Ada".into(),
            uncommitted: false,
            ..BlameLine::uncommitted()
        };
        let blame = Blame {
            commit: None,
            text: "one\n".into(),
            lines: vec![ada],
        };
        // It is `one` there, and `xone` here.
        view.update(cx, |w, cx| w.set_blame(blame, cx));
        assert_eq!(who(cx), ["You"]);
        cx.simulate_keystrokes("backspace");
        assert_eq!(who(cx), ["Ada"]);
        cx.simulate_keystrokes("enter");
        assert_eq!(who(cx), ["You", "Ada"]);
    }

    /// Until a fake server, which answers on a thread of its own, has said what it takes.
    fn wait_for(
        view: &Entity<Workspace>,
        what: &str,
        cx: &mut VisualTestContext,
        done: &dyn Fn(&Workspace, &App) -> bool,
    ) {
        for _ in 0..500 {
            view.update(cx, |w, cx| {
                let heard = std::mem::take(&mut *w.lsp.heard.lock().unwrap());
                for (server, event) in heard {
                    w.on_lsp(w.lsp.run, server, event, cx);
                }
            });
            cx.run_until_parked();
            if view.read_with(cx, |w, cx| done(w, cx)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never happened: {what}");
    }

    #[gpui::test]
    fn servers_suggest_and_explain(cx: &mut TestAppContext) {
        use serde_json::json;
        let (view, other) = edited("suggests", cx);
        let mut cx = window(cx);
        let cx = &mut cx;
        let dir = other.parent().unwrap().to_path_buf();
        std::fs::write(dir.join("a.ts"), "let anvil = 1\n").unwrap();
        let can = json!({
            "hoverProvider": true,
            "completionProvider": {"triggerCharacters": ["."], "resolveProvider": true},
        });
        let import = json!({
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
            "newText": "import { forge } from './f'\n",
        });
        let fake = hefest_lsp::fake::Server::start(|_, _| Vec::new());
        let fake = fake.answering(can, move |method, params| match method {
            "textDocument/completion" => Some(json!([
                {"label": "forge", "kind": 3}, {"label": "forget", "kind": 6}, {"label": "anvil", "kind": 6},
            ])),
            "completionItem/resolve" => {
                let mut item = params.clone();
                item["documentation"] = json!(format!("About {}.", params["label"].as_str()?));
                if params["label"] == "forge" {
                    item["additionalTextEdits"] = json!([import]);
                }
                Some(item)
            }
            "textDocument/hover" => Some(json!({"contents": "What an anvil is"})),
            _ => None,
        });
        view.update_in(cx, |w, window, cx| {
            w.root = Some(dir.clone());
            w.lsp.fake = Some(fake);
            w.trusted = Some(true);
            w.open_file(&dir.join("a.ts"), window, cx);
        });
        let text = |w: &Workspace, cx: &App| w.editor().unwrap().read(cx).doc().text().to_string();
        let labels = |w: &Workspace, cx: &App| {
            let e = w.editor().unwrap().read(cx);
            let list = e.assist.typing.list.as_ref();
            list.map(|l| l.shown().map(|s| s.label.clone()).collect::<Vec<_>>())
        };
        wait_for(&view, "the server", cx, &|w, _| {
            let file = dir.join("a.ts");
            w.lsp.of(&file).any(|(_, c)| c.can_complete())
        });
        cx.simulate_keystrokes("down");
        cx.simulate_input("fo");
        wait_for(&view, "the list", cx, &|w, cx| {
            labels(w, cx) == Some(vec!["forge".into(), "forget".into()])
        });
        // The selected one is explained, then the other.
        let docs = |w: &Workspace, cx: &App| {
            let e = w.editor().unwrap().read(cx);
            let list = e
                .assist
                .typing
                .list
                .as_ref()
                .and_then(|l| l.current().cloned());
            list.map_or(0, |s| s.more.docs.len())
        };
        wait_for(&view, "the docs", cx, &|w, cx| docs(w, cx) == 1);
        cx.simulate_keystrokes("down");
        wait_for(&view, "the other docs", cx, &|w, cx| docs(w, cx) == 1);
        assert!(cx.debug_bounds("suggestions").is_some());
        // More letters, then one is taken, with the import it needs.
        cx.simulate_keystrokes("up enter");
        wait_for(&view, "the import", cx, &|w, cx| {
            text(w, cx) == "import { forge } from './f'\nlet anvil = 1\nforge"
        });
        assert_eq!(view.read_with(cx, |w, cx| labels(w, cx)), None);
        // Esc puts the list away, and typing on in the word leaves it away.
        cx.simulate_input(" fo");
        wait_for(&view, "the list again", cx, &|w, cx| {
            labels(w, cx).is_some()
        });
        cx.simulate_keystrokes("escape");
        cx.simulate_input("r");
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |w, cx| labels(w, cx)), None);
        // By hand it comes back, for nothing typed too.
        cx.simulate_keystrokes("ctrl-space");
        wait_for(&view, "the list by hand", cx, &|w, cx| {
            labels(w, cx).is_some()
        });
        // What a name is; any key puts it away.
        cx.simulate_keystrokes("escape up right right right right right f1");
        let info = |w: &Workspace, cx: &App| w.editor().unwrap().read(cx).assist.info.is_some();
        wait_for(&view, "the popup", cx, &|w, cx| info(w, cx));
        assert!(cx.debug_bounds("info").is_some());
        cx.simulate_keystrokes("escape");
        assert!(!view.read_with(cx, |w, cx| info(w, cx)));
    }

    #[gpui::test]
    fn projects_are_run_and_tested(cx: &mut TestAppContext) {
        let (view, other) = edited("dotnet", cx);
        let mut cx = window(cx);
        let cx = &mut cx;
        let dir = other.parent().unwrap().to_path_buf();
        cx.simulate_keystrokes("f5");
        cx.run_until_parked();
        view.read_with(cx, |w, _| assert!(!w.has_projects() && w.picker.is_none()));
        let exe = "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType></PropertyGroup></Project>";
        let tests = "<Project Sdk=\"Microsoft.NET.Sdk\"><ItemGroup><PackageReference Include=\"Microsoft.NET.Test.Sdk\" /></ItemGroup></Project>";
        for (name, text) in [("A", exe), ("B", exe), ("T", tests)] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::write(dir.join(format!("{name}/{name}.csproj")), text).unwrap();
        }
        let code = "namespace N;\nclass C {\n  [Fact] void M() { }\n}\n";
        std::fs::write(dir.join("T/C.cs"), code).unwrap();
        view.update_in(cx, |w, _, _| w.index = hefest_fs::index::scan(&dir));
        let choices = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            view.read_with(cx, |w, cx| {
                w.picker
                    .as_ref()
                    .map(|p| p.0.read(cx).titles())
                    .unwrap_or_default()
            })
        };
        cx.simulate_keystrokes("f5");
        assert_eq!(choices(cx), ["Run A", "Run B"]);
        cx.simulate_keystrokes("escape");
        view.update_in(cx, |w, window, cx| {
            w.open_file(&dir.join("T/C.cs"), window, cx)
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("down down shift-f5");
        assert_eq!(choices(cx)[..2], ["Test M", "Test C"]);
    }

    #[gpui::test]
    fn the_rail_opens_the_large_search(cx: &mut TestAppContext) {
        let (view, _) = edited("rail", cx);
        let mut cx = window(cx);
        let at = cx.debug_bounds("rail-search").unwrap().center();
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
        view.read_with(&cx, |w, _| {
            assert!(w.search.popup.is_some());
            assert_ne!(w.section, crate::side::Section::Search);
        });
    }

    #[gpui::test]
    fn everything_includes_the_text_of_files(cx: &mut TestAppContext) {
        let (view, file) = edited("texts", cx);
        let mut cx = window(cx);
        let dir = file.parent().unwrap();
        std::fs::write(dir.join("b.txt"), "zero\n  the anvil rings\n").unwrap();
        // Has the letters in its name, but not the word.
        std::fs::write(dir.join("a-n-v-i-l.txt"), "").unwrap();
        view.update_in(&mut cx, |w, _, _| w.index = hefest_fs::index::scan(dir));
        cx.simulate_modifiers_change(gpui::Modifiers::shift());
        cx.simulate_modifiers_change(gpui::Modifiers::default());
        cx.simulate_modifiers_change(gpui::Modifiers::shift());
        cx.simulate_input("anvil");
        settle_search(&mut cx);
        // No file or command is called just that: the line is first.
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(&cx, |w, cx| {
            assert!(w.picker.is_none());
            let e = w.editor().unwrap().read(cx);
            assert_eq!(e.path(), Some(&dir.join("b.txt")));
            assert_eq!(e.place(), (1, 6));
        });
    }

    #[gpui::test]
    fn find_shows_hits_and_goes_to_one(cx: &mut TestAppContext) {
        let (view, _) = edited("find", cx);
        let mut cx = window(cx);
        cx.simulate_keystrokes("end enter");
        cx.simulate_input("two one");
        cx.simulate_keystrokes("cmd-shift-f alt-f");
        cx.simulate_input("ONe");
        let rows = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            view.read_with(cx, |w, _| w.search.rows.len())
        };
        // A capital makes case matter.
        assert_eq!(rows(&mut cx), 0);
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("one");
        // The file as edited, not as saved.
        assert_eq!(rows(&mut cx), 2);
        cx.simulate_keystrokes("down enter");
        view.read_with(&cx, |w, cx| {
            assert!(w.search.popup.is_none());
            assert_eq!(w.editor().unwrap().read(cx).place(), (1, 4));
        });
        // The results stay for the side panel, each file above its hits.
        assert_eq!(rows(&mut cx), 3);
    }

    #[gpui::test]
    fn shortcuts_work_as_a_keyboard_sends_them(cx: &mut TestAppContext) {
        let (view, _) = edited("signs", cx);
        let mut cx = window(cx);
        // Shift, command and the backslash; then the slash.
        cx.simulate_keystrokes("cmd-|");
        view.read_with(&cx, |w, _| assert_eq!(w.tree.leaves().len(), 2));
        cx.simulate_keystrokes("cmd-alt-up cmd-?");
        view.read_with(&cx, |w, _| assert!(w.help));
        cx.simulate_keystrokes("down down escape");
        view.read_with(&cx, |w, _| {
            assert!(!w.help);
            assert_eq!(w.welcome_at, 2);
        });
    }

    #[gpui::test]
    fn a_click_on_the_frame_leaves_the_keyboard_where_it_was(cx: &mut TestAppContext) {
        let (view, _) = edited("frame", cx);
        let mut cx = window(cx);
        let click = |x: f32, y: f32, cx: &mut VisualTestContext| {
            cx.simulate_click(gpui::point(px(x), px(y)), gpui::Modifiers::default());
            cx.run_until_parked();
        };
        // The title bar, between its buttons.
        click(600., 10., &mut cx);
        cx.simulate_input("y");
        view.read_with(&cx, |w, cx| {
            let e = w.editor().unwrap().read(cx);
            assert_eq!(e.doc().text().to_string(), "xyone\n");
        });
        // The head of the search popup.
        cx.simulate_keystrokes("cmd-shift-f");
        cx.simulate_input("on");
        let middle = cx.update(|window, _| f32::from(window.viewport_size().width) / 2.);
        click(middle - 100., 64. + 20., &mut cx);
        cx.simulate_input("e");
        view.read_with(&cx, |w, cx| {
            assert!(w.search.popup.is_some());
            assert_eq!(w.search.input.read(cx).text(), "one");
        });
    }
}
