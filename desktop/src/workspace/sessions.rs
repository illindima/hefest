//! Work that goes on side by side in one window. A session is a `Workspace` of its own: a folder,
//! mostly a worktree, with its files, panes, shells and agents. One is in front; the others work
//! on behind it, and each has a card on the shelf (`frame_shelf`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui::{
    AnyWindowHandle, App, Context, Entity, Global, Task, WeakEntity, Window, div, prelude::*,
};
use hefest_agents::names::branch_of;
use hefest_core::AgentStatus;
use hefest_sys::Paths;
use serde::{Deserialize, Serialize};

use crate::workspace::Workspace;
use crate::workspace::picker::{Choice, Source};

/// What is in a window: its sessions, one of them in front.
pub struct Host {
    all: Vec<Entity<Workspace>>,
    front: Entity<Workspace>,
}

impl Host {
    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // It has given the keyboard to what it opened.
        let front = cx.new(|cx| Workspace::new(path, window, cx));
        Self {
            all: vec![front.clone()],
            front,
        }
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let all = div().size_full().child(self.front.clone());
        #[cfg(feature = "drive")]
        let all = crate::drive::shifted(all);
        all
    }
}

// ---- which there are -------------------------------------------------------------------

/// Every session of every window, in the order they were opened.
#[derive(Default)]
struct Known(Vec<(AnyWindowHandle, WeakEntity<Workspace>)>);

impl Global for Known {}

pub fn join(window: AnyWindowHandle, view: WeakEntity<Workspace>, cx: &mut App) {
    let known = &mut cx.default_global::<Known>().0;
    known.retain(|(_, v)| v.upgrade().is_some());
    known.push((window, view));
}

/// Those of the windows that are open.
pub fn all(cx: &App) -> Vec<(AnyWindowHandle, Entity<Workspace>)> {
    let open = cx.windows();
    let known = cx.try_global::<Known>().into_iter().flat_map(|k| &k.0);
    known
        .filter(|(w, _)| open.iter().any(|o| o.window_id() == w.window_id()))
        .filter_map(|(w, v)| Some((*w, v.upgrade()?)))
        .collect()
}

pub fn in_window(window: AnyWindowHandle, cx: &App) -> Vec<Entity<Workspace>> {
    let all = all(cx).into_iter();
    all.filter(|(w, _)| w.window_id() == window.window_id())
        .map(|(_, v)| v)
        .collect()
}

/// The session in front of each window. None of them may be busy.
pub fn fronts(cx: &App) -> Vec<(AnyWindowHandle, Entity<Workspace>)> {
    let mut all = all(cx);
    all.retain(|(_, v)| !v.read(cx).behind);
    all
}

/// Runs `f` in a session's window.
pub fn within<R>(
    (window, view): &(AnyWindowHandle, Entity<Workspace>),
    cx: &mut App,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
) -> Option<R> {
    let (window, view) = (*window, view.clone());
    let done = window.update(cx, |_, window, cx| {
        view.update(cx, |w, cx| f(w, window, cx))
    });
    done.ok()
}

/// The first that is so.
pub fn find(
    cx: &App,
    is_it: impl Fn(&Workspace) -> bool,
) -> Option<(AnyWindowHandle, Entity<Workspace>)> {
    all(cx).into_iter().find(|(_, v)| is_it(v.read(cx)))
}

fn host(window: &Window) -> Option<Entity<Host>> {
    window.root::<Host>().flatten()
}

// ---- going to one ----------------------------------------------------------------------

/// Brings a session to the front of its window. Nothing may be busy with any of them.
pub fn bring(view: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let Some(host) = host(window) else { return };
    let old = host.read(cx).front.clone();
    if old == *view || !host.read(cx).all.contains(view) {
        return;
    }
    let looks = old.update(cx, |w, cx| w.step_back(cx));
    host.update(cx, |h, cx| {
        h.front = view.clone();
        cx.notify();
    });
    view.update(cx, |w, cx| w.step_front(looks, window, cx));
}

/// Goes to a session, in whatever window it is, and does something there.
pub fn go(
    to: (AnyWindowHandle, Entity<Workspace>),
    then: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    cx: &mut App,
) {
    // What asks for it is busy itself.
    cx.defer(move |cx| {
        let (window, view) = to;
        let _ = window.update(cx, |_, window, cx| {
            if !window.is_window_active() && cfg!(not(feature = "drive")) {
                window.activate_window();
            }
            bring(&view, window, cx);
            view.update(cx, |w, cx| then(w, window, cx));
        });
    });
}

/// Opens a folder as a session of this window, or goes to the one it has.
pub fn open(
    path: PathBuf,
    then: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    window.defer(cx, move |window, cx| {
        let path = dunce::canonicalize(&path).unwrap_or(path);
        let is_it = |w: &Workspace| w.root.as_ref() == Some(&path);
        let here = window.window_handle();
        let mut mine = in_window(here, cx).into_iter();
        if let Some(view) = mine.find(|v| is_it(v.read(cx))) {
            bring(&view, window, cx);
            return view.update(cx, |w, cx| then(w, window, cx));
        }
        if let Some(other) = find(cx, is_it) {
            return go(other, then, cx);
        }
        let Some(host) = host(window) else {
            return crate::open_window(Some(path), cx);
        };
        let view = cx.new(|cx| Workspace::new(Some(path), window, cx));
        host.update(cx, |h, _| h.all.push(view.clone()));
        bring(&view, window, cx);
        view.update(cx, |w, cx| then(w, window, cx));
        keep(window, cx);
    });
}

/// Opens a folder as a session of this window, behind the one in front.
fn open_behind(
    path: PathBuf,
    then: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    window.defer(cx, move |window, cx| {
        let path = dunce::canonicalize(&path).unwrap_or(path);
        if let Some(there) = find(cx, |w| w.root.as_ref() == Some(&path)) {
            if there.0.window_id() == window.window_handle().window_id() {
                return there.1.update(cx, |w, cx| then(w, window, cx));
            }
            within(&there, cx, then);
            return;
        }
        let Some(host) = host(window) else { return };
        let view = cx.new(|cx| Workspace::new_behind(path, window, cx));
        host.update(cx, |h, cx| {
            h.all.push(view.clone());
            cx.notify();
        });
        view.update(cx, |w, cx| then(w, window, cx));
        keep(window, cx);
    });
}

/// The first session of a window has opened its folder: those that were beside it come, too.
pub fn opened(window: &mut Window, cx: &mut App) {
    window.defer(cx, |window, cx| {
        let Some(host) = host(window) else { return };
        let first = host.read(cx).all.clone();
        let [first] = first.as_slice() else {
            return keep(window, cx);
        };
        let w = first.read(cx);
        let (Some(root), Some(paths)) = (w.root.clone(), w.paths.as_ref()) else {
            return;
        };
        let others = read(paths).beside.remove(&root).unwrap_or_default();
        // One after the other, so that the first can be used meanwhile.
        let add = async move |cx: &mut gpui::AsyncWindowContext| {
            for path in others {
                let _ = cx.update(|window, cx| {
                    let open = find(cx, |w| w.root.as_ref() == Some(&path)).is_some();
                    if open || !path.is_dir() {
                        return;
                    }
                    let view = cx.new(|cx| Workspace::new_behind(path, window, cx));
                    host.update(cx, |h, cx| {
                        h.all.push(view);
                        cx.notify();
                    });
                });
                cx.background_executor().timer(BETWEEN).await;
            }
        };
        window.spawn(cx, add).detach();
    });
}

// ---- closing ---------------------------------------------------------------------------

/// Asks about unsaved work, one session after the other. Whether to go on.
pub fn settle(views: Vec<Entity<Workspace>>, window: &mut Window, cx: &mut App) -> Task<bool> {
    window.spawn(cx, async move |cx| {
        for view in views {
            let asked = cx.update(|window, cx| {
                let unsaved = view.read(cx).unsettled(cx);
                if unsaved.is_empty() {
                    return Task::ready(true);
                }
                // One sees what is asked about.
                bring(&view, window, cx);
                view.update(cx, |w, cx| w.settle(unsaved, window, cx))
            });
            let Ok(asked) = asked else { return false };
            if !asked.await {
                return false;
            }
        }
        true
    })
}

/// Whether the window can close now. If not, it asks, and closes then.
pub fn may_close(window: &mut Window, cx: &mut App) -> bool {
    let all = in_window(window.window_handle(), cx);
    for view in &all {
        view.update(cx, |w, cx| w.save_session(cx));
    }
    if all.iter().all(|v| v.read(cx).unsettled(cx).is_empty()) {
        return true;
    }
    let settled = settle(all, window, cx);
    window
        .spawn(cx, async move |cx| {
            if settled.await {
                let _ = cx.update(|window, _| window.remove_window());
            }
        })
        .detach();
    false
}

/// The same from inside a session, which is busy until this is over.
pub fn close_window(window: &Window, cx: &mut App) {
    window.defer(cx, |window, cx| {
        if may_close(window, cx) {
            window.remove_window();
        }
    });
}

/// Ends one session; its folder stays, and what was open in it comes back with it. Agents that can
/// go on without a window do; one that would end is asked about.
pub fn close(view: Entity<Workspace>, window: &Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let busy = |a: &&crate::agents::Agent| {
            matches!(a.info.status, AgentStatus::Working | AgentStatus::NeedsYou)
        };
        let all = view.read(cx).agents.all().filter(busy);
        let (stay, end): (Vec<_>, Vec<_>) = all.partition(|a| a.stays());
        let name = |a: &crate::agents::Agent| format!("“{}”", a.info.name);
        let stay = stay.into_iter().map(name).collect::<Vec<_>>().join(", ");
        let end = end.into_iter().map(name).collect::<Vec<_>>().join(", ");
        if end.is_empty() {
            return close_now(view, stay, window, cx);
        }
        view.clone().update(cx, |w, cx| {
            let ask = format!("Stop {end}?");
            let why = "It is at work, and ends with its session.";
            let then =
                move |_: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                    close_now(view, stay, window, cx);
                };
            w.confirm(&ask, why, "Stop", then, window, cx);
        });
    });
}

/// `stay`: the agents that go on.
fn close_now(view: Entity<Workspace>, stay: String, window: &Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let settled = settle(vec![view.clone()], window, cx);
        window
            .spawn(cx, async move |cx| {
                if settled.await {
                    let _ = cx.update(|window, cx| {
                        take_out(&view, window, cx);
                        let front = in_window(window.window_handle(), cx).into_iter();
                        let front = front.filter(|v| !v.read(cx).behind).last();
                        if let Some(front) = front.filter(|_| !stay.is_empty()) {
                            let said = format!("Still at work in the background: {stay}");
                            front.update(cx, |w, cx| w.say(said, cx));
                        }
                    });
                }
            })
            .detach();
    });
}

/// Between two sessions that come back.
const BETWEEN: std::time::Duration = std::time::Duration::from_millis(5);

fn take_out(view: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let Some(host) = host(window) else { return };
    let all = host.read(cx).all.clone();
    let Some(at) = all.iter().position(|v| v == view) else {
        return;
    };
    let Some(next) = all
        .get(at + 1)
        .or(at.checked_sub(1).and_then(|i| all.get(i)))
    else {
        return;
    };
    view.update(cx, |w, cx| w.save_session(cx));
    // Opened alone the next time, it does not bring the others along.
    let w = view.read(cx);
    if let (Some(root), Some(paths)) = (w.root.clone(), w.paths.clone())
        && let Err(e) = change(&paths, |l| _ = l.beside.remove(&root))
    {
        log(&e);
    }
    if host.read(cx).front == *view {
        bring(next, window, cx);
    }
    host.update(cx, |h, cx| {
        h.all.retain(|v| v != view);
        cx.notify();
    });
    // It may be held for a moment longer.
    cx.default_global::<Known>().0.retain(|(_, v)| *v != *view);
    keep(window, cx);
}

// ---- the list that is kept -------------------------------------------------------------

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default)]
struct List {
    /// The folder a window began with, and those beside it.
    beside: BTreeMap<PathBuf, Vec<PathBuf>>,
    /// What the user calls them.
    names: BTreeMap<PathBuf, String>,
}

impl List {
    /// The folders of a window as they are now.
    fn set(&mut self, roots: &[PathBuf]) {
        self.beside.retain(|first, _| !roots.contains(first));
        if let [first, others @ ..] = roots
            && !others.is_empty()
        {
            self.beside.insert(first.clone(), others.to_vec());
        }
    }
}

fn file(paths: &Paths) -> PathBuf {
    paths.data_dir.join("mac").join("sessions.json")
}

fn read(paths: &Paths) -> List {
    let bytes = std::fs::read(file(paths)).ok();
    bytes
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn change(paths: &Paths, f: impl FnOnce(&mut List)) -> std::io::Result<()> {
    let mut list = read(paths);
    f(&mut list);
    list.names.retain(|path, _| path.is_dir());
    let file = file(paths);
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    crate::base::files::write(&file, &serde_json::to_vec_pretty(&list)?)
}

fn keep(window: &Window, cx: &mut App) {
    let all = in_window(window.window_handle(), cx);
    let Some(paths) = all.first().and_then(|v| v.read(cx).paths.clone()) else {
        return;
    };
    let roots = all.iter().filter_map(|v| v.read(cx).root.clone());
    let roots: Vec<PathBuf> = roots.collect();
    if let Err(e) = change(&paths, |l| l.set(&roots)) {
        log(&e);
    }
}

fn log(e: &std::io::Error) {
    eprintln!("the open sessions are not kept: {e}");
}

/// What all sessions of a window have in common.
struct Looks {
    desktop: hefest_core::config::DesktopConfig,
    /// The shelf shows names only.
    low: bool,
    /// How wide the side panel is, if it is shown.
    side: Option<f32>,
}

// ---- in a session ----------------------------------------------------------------------

impl Workspace {
    /// The others in this window.
    pub fn beside(&self, cx: &App) -> Vec<Entity<Workspace>> {
        let mut all = in_window(self.window, cx);
        all.retain(|v| v.entity_id() != self.id);
        all
    }

    /// All in this window, in order. `None` is this one.
    pub fn sessions(&self, cx: &App) -> Vec<Option<Entity<Workspace>>> {
        let all = in_window(self.window, cx).into_iter();
        all.map(|v| Some(v).filter(|v| v.entity_id() != self.id))
            .collect()
    }

    /// What it is called: what the user said it is for, a worktree's branch, or the folder.
    pub fn session_name(&self) -> String {
        if let Some(name) = &self.called {
            return name.clone();
        }
        // Of the main folder: it is not called otherwise because of the file in front.
        let main = self.repos().next();
        let branch = main.and_then(|(_, g)| Some(g.status.as_ref()?.head.label()));
        let branch = branch.filter(|_| self.linked);
        branch
            .or_else(|| self.project())
            .unwrap_or("No folder".into())
    }

    /// It has opened its folder.
    pub fn session_opened(&mut self, root: &Path, window: &mut Window, cx: &mut App) {
        self.linked = hefest_git::is_linked(root);
        self.called = self.paths.as_ref().and_then(|p| read(p).names.remove(root));
        if !self.behind {
            opened(window, cx);
        }
    }

    /// Another session comes to the front. What this looked like goes on there.
    fn step_back(&mut self, cx: &mut Context<Self>) -> Looks {
        // Nobody would see that it listens.
        self.end_voice(cx);
        self.close_find(cx);
        self.help = false;
        self.behind = true;
        self.picker = None;
        self.menu = None;
        self.arranging = None;
        self.landing = None;
        self.dragging = None;
        self.moving = false;
        self.settle_previews(cx);
        cx.notify();
        Looks {
            desktop: self.config.desktop.clone(),
            low: self.shelf.low,
            side: self.side_width(),
        }
    }

    fn step_front(&mut self, looks: Looks, window: &mut Window, cx: &mut Context<Self>) {
        self.behind = false;
        self.shelf.low = looks.low;
        if self.config.desktop != looks.desktop {
            let other = self.config.desktop.layout != looks.desktop.layout;
            self.config.desktop = looks.desktop;
            if other {
                self.layout_changed(window, cx);
            }
            self.restyle(window, cx);
        }
        // The panel stays exactly where it is on the screen.
        self.fit(window.viewport_size());
        match looks.side {
            Some(wide) => {
                self.show_side();
                self.set_side_width(wide);
            }
            None => self.hide_side(),
        }
        self.focus_pane(self.focused, window, cx);
        self.focus_box(window, cx);
        self.look_now(cx);
        cx.notify();
    }

    /// Whether work in this folder belongs into a session of its own: another worktree, or a
    /// folder that is open in one already. Any other folder is opened here with the rest.
    pub fn is_apart(&self, folder: &Path, window: &Window, cx: &App) -> bool {
        let own = self.folders();
        if !self.has_shelf() || host(window).is_none() || own.iter().any(|f| f == folder) {
            return false;
        }
        self.is_tree(folder)
            || !own.iter().any(|f| folder.starts_with(f))
                && self
                    .beside(cx)
                    .iter()
                    .any(|v| v.read(cx).root.as_deref() == Some(folder))
    }

    pub fn call_session(&mut self, name: String, cx: &mut Context<Self>) {
        let name = Some(name.trim().to_string()).filter(|n| !n.is_empty());
        self.called.clone_from(&name);
        if let (Some(root), Some(paths)) = (self.root.clone(), &self.paths) {
            let kept = change(paths, |l| {
                match name {
                    Some(name) => l.names.insert(root, name),
                    None => l.names.remove(&root),
                };
            });
            if let Err(e) = kept {
                self.warn(format!("Only until this window closes: {e}"), cx);
            }
        }
        cx.notify();
    }

    /// The folders of the open repositories, that of the main folder first.
    pub fn repo_folders(&self) -> Vec<PathBuf> {
        let main = self.repo_of(&self.home());
        let mut all: Vec<_> = self.repos().map(|(id, g)| (id, g.folder.clone())).collect();
        all.sort_by_key(|(id, _)| Some(*id) != main);
        all.into_iter().map(|(_, folder)| folder).collect()
    }

    /// A branch and a worktree of its own, with an agent if one is wanted. With several
    /// repositories open, in each of them.
    pub fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repos = self.repos().count();
        if repos == 0 {
            let what = match self.root {
                Some(_) => "This folder is in no git repository. Open one that is, beside it",
                None => "Open a folder first",
            };
            self.warn(what.into(), cx);
            return self.choose_folder(&crate::base::actions::OpenFolder, window, cx);
        }
        self.ask_text(
            "New session: what is it for?",
            "",
            0..0,
            match repos {
                1 => {
                    "Such as: Discounts in the cart. It gets a branch and a worktree of its own, \
                     with its own files, panes, terminals and agents"
                }
                _ => {
                    "Such as: Discounts in the cart. It gets a branch and a worktree in each \
                     repository you choose next, with its own panes, terminals and agents"
                }
            },
            |this, text, window, cx| this.ask_session(text, Vec::new(), None, window, cx),
            window,
            cx,
        );
    }

    /// Asks who works in a new session and, with several repositories, which of them get a
    /// worktree: all but those that are `out`. `at`: the one that was just changed.
    fn ask_session(
        &mut self,
        text: String,
        out: Vec<PathBuf>,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let make = |image, title: String, agent: Option<String>| {
            let (text, out) = (text.clone(), out.clone());
            Choice::new(image, title, move |w, _, cx| {
                w.make_session(text.clone(), &out, agent.clone(), cx);
            })
        };
        let mut choices = Vec::new();
        let roots = self.repo_folders();
        let left = roots.iter().filter(|r| !out.contains(r)).count();
        for (i, root) in roots.iter().enumerate().filter(|_| roots.len() > 1) {
            let on = !out.contains(root);
            let mut other = out.clone();
            match on {
                true if left > 1 => other.push(root.clone()),
                // One has to stay.
                true => {}
                false => other.retain(|r| r != root),
            }
            let place = self.index.places().of(root);
            let name = place.map_or_else(|| root.display().to_string(), |p| p.name.clone());
            let (image, about) = match on {
                true if left == 1 => ("done", "Gets a worktree. One is needed"),
                true => ("done", "Gets a worktree"),
                false => ("todo", "Not in this session"),
            };
            let again = text.clone();
            let turn = Choice::new(image, name, move |w, window, cx| {
                w.ask_session(again.clone(), other.clone(), Some(i), window, cx);
            });
            choices.push(turn.detail(about));
        }
        let first = choices.len();
        let all = self.programs().into_iter();
        choices.extend(
            all.map(|(name, image, title)| make(image, format!("With {title}"), Some(name))),
        );
        choices.push(make("folder", "Without an agent".into(), None));
        let ask = match first {
            0 => format!("Session for “{text}”"),
            _ => format!("“{text}”: in which repositories, and who works there?"),
        };
        let at = at.unwrap_or(first);
        self.open_picker_at(at, ask, Source::Choices(choices), window, cx);
    }

    fn make_session(
        &mut self,
        text: String,
        out: &[PathBuf],
        agent: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let named = branch_of(&text) != text.trim();
        self.session_for(
            text,
            out,
            move |w, text, window, cx| {
                if let Some(agent) = agent {
                    // It reads what it is for; the user sends it.
                    w.agents.program.clone_from(&agent);
                    w.start_new_agent(&agent, named.then_some(text), window, cx);
                }
            },
            cx,
        );
    }

    /// A branch, a worktree and a session that are called after a text; `then` is done in it.
    /// Repositories that are `out` have no part in it.
    pub fn session_for(
        &mut self,
        text: String,
        out: &[PathBuf],
        then: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.session_at(text, out, false, then, cx);
    }

    /// The same, but the user stays where they are.
    pub fn session_behind(
        &mut self,
        text: String,
        then: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.session_at(text, &[], true, then, cx);
    }

    fn session_at(
        &mut self,
        text: String,
        out: &[PathBuf],
        behind: bool,
        then: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let branch = branch_of(&text);
        if branch.is_empty() {
            return self.warn("Say in a word or two what it is for".into(), cx);
        }
        let named = branch != text.trim();
        self.say(format!("Making a worktree for {branch}…"), cx);
        let begin = move |path, others: Vec<PathBuf>, window: &mut Window, cx: &mut App| {
            let begin = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                // They are kept with it already, unless nothing can be kept.
                let here = w.folders();
                for other in others.iter().filter(|f| !here.contains(f)) {
                    w.add_folder(other, window, cx);
                }
                if named {
                    w.call_session(text.clone(), cx);
                }
                then(w, text, window, cx);
            };
            match behind {
                true => open_behind(path, begin, window, cx),
                false => open(path, begin, window, cx),
            }
        };
        let mut roots = self.repo_folders();
        roots.retain(|r| !out.contains(r));
        let mut more = self.folders();
        more.retain(|f| self.repo_of(f).is_none());
        match roots.as_slice() {
            [one] if more.is_empty() => self.in_new_tree(
                one,
                branch,
                named,
                |_, path, window, cx| begin(path, Vec::new(), window, cx),
                cx,
            ),
            _ => self.in_new_trees(
                roots,
                more,
                branch,
                named,
                |_, path, others, window, cx| begin(path, others, window, cx),
                cx,
            ),
        }
    }

    /// The sessions of this window by name, in order; a click goes there.
    pub fn session_choices(&self, cx: &App) -> Vec<Choice> {
        let all = self.sessions(cx).into_iter().enumerate();
        all.map(|(i, of)| {
            let w = of.as_ref().map_or(self, |v| v.read(cx));
            let image = if w.linked { "branch" } else { "folder" };
            let hint = match i {
                0..9 => format!("⌥⌘{}", i + 1),
                _ => String::new(),
            };
            let choice = Choice::new(image, w.session_name(), move |w, _, cx| {
                w.go_to_session(i, cx);
            });
            choice.hint(hint)
        })
        .collect()
    }

    /// The one with this number.
    pub fn go_to_session(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(Some(view)) = self.sessions(cx).into_iter().nth(i) {
            go((self.window, view), |_, _, _| (), cx);
        }
    }

    /// Asks for another name. No text takes the one it would have by itself.
    pub fn rename_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.session_name();
        let all = 0..name.len();
        self.ask_text(
            "Name of this session",
            &name,
            all,
            "Only what it is called here. Its folder and branch stay as they are",
            |this, text, _, cx| this.call_session(text, cx),
            window,
            cx,
        );
    }

    /// The folder of another session is open here from now on, and that session ends, unless its
    /// user keeps it for what is unsaved or at work there.
    pub fn take_in(
        &mut self,
        view: &Entity<Workspace>,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_folder(&root, window, cx);
        close(view.clone(), window, cx);
    }

    pub fn close_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.beside(cx).is_empty() {
            return self.say("It is the only session of this window".into(), cx);
        }
        close(cx.entity(), window, cx);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn what_is_beside_a_folder_comes_back_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            config_dir: dir.path().join("config"),
            data_dir: dir.path().join("data"),
            state_dir: dir.path().join("state"),
            brain_dir: dir.path().join("brain"),
        };
        let [a, b, c] = ["a", "b", "c"].map(|n| dir.path().join(n));
        for path in [&a, &b, &c] {
            std::fs::create_dir(path).unwrap();
        }
        assert_eq!(read(&paths), List::default());
        change(&paths, |l| l.set(&[a.clone(), b.clone(), c.clone()])).unwrap();
        change(&paths, |l| _ = l.names.insert(b.clone(), "Cart".into())).unwrap();
        assert_eq!(read(&paths).beside[&a], [b.clone(), c.clone()]);
        // The first one was closed: the next is what the others are beside.
        change(&paths, |l| {
            l.beside.remove(&a);
            l.set(&[b.clone(), c.clone()]);
        })
        .unwrap();
        assert_eq!(read(&paths).beside.keys().collect::<Vec<_>>(), [&b]);
        change(&paths, |l| l.set(std::slice::from_ref(&b))).unwrap();
        assert!(read(&paths).beside.is_empty());
        // A name goes with its folder.
        assert_eq!(read(&paths).names[&b], "Cart");
        std::fs::remove_dir(&b).unwrap();
        change(&paths, |_| ()).unwrap();
        assert!(read(&paths).names.is_empty());
    }
}
