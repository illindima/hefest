//! The board: every worktree of every repository the user works with, side by side. A card
//! says what its branch changed, how it stands to the base branch, and which agents work
//! there; from it one gets to the diff, the agent, a merge.

mod board;
mod change;
pub mod panel;

pub use board::{BoardEvent, BoardView, balance};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable, Global,
    KeyDownEvent, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Point, ScrollHandle,
    Subscription, Window, div, prelude::*, px, relative,
};
use hefest_core::model::agent::{AgentSaved, ago};
use hefest_core::model::git::{RepoTrees, TreeFile, TreeState, home_of};
use hefest_core::{AgentStatus, DiffTarget};
use hefest_diff::FileStatus;
use hefest_git::{Repo, Trees};
use hefest_sys::{repos, trust};

use crate::base::sizes::{CARD, CARD_MOST};
use crate::base::theme::Theme;
use crate::base::ui::{button, chip, heat, icon, icon_button, icon_label, tip};
use crate::frame::side::Section;
use crate::panes::Item;
use crate::workspace::Workspace;
use crate::workspace::picker::{Choice, Source};
use hefest_sys::now;

/// How often the worktrees are looked at while the board is seen, and while the window is
/// behind others.
const LOOK: Duration = Duration::from_millis(2500);
const LOOK_BEHIND: Duration = Duration::from_secs(10);
/// Files named on a card. The diff has them all.
const NAMED: usize = 4;
/// Commits before the last one that are named on it, and other worktrees with the same files.
const EARLIER: usize = 2;
const OVERLAPS: usize = 2;
/// Around the cards, and between them.
const MARGIN: f32 = 16.;
const GAP: f32 = 12.;

/// An agent, as the board of any window shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Running {
    pub id: u64,
    pub name: String,
    pub status: AgentStatus,
    pub seen: bool,
    pub detail: String,
    pub since: u64,
    pub folder: PathBuf,
    pub session: Option<String>,
    /// The process it runs in, if that is its own.
    pub live: Option<String>,
    /// It runs in no window, and this shows it.
    pub also: Option<AgentSaved>,
}

/// The agents of every session.
#[derive(Default)]
pub struct AllRunning(HashMap<EntityId, Vec<Running>>);

impl Global for AllRunning {}

impl AllRunning {
    /// What the agents of a session do now. Boards are only drawn again if it is something else.
    pub fn tell(session: EntityId, agents: Vec<Running>, cx: &mut App) {
        let old = cx.try_global::<Self>().and_then(|a| a.0.get(&session));
        if old.map_or(agents.is_empty(), |old| *old == agents) {
            return;
        }
        cx.default_global::<Self>().0.insert(session, agents);
    }

    fn windows(cx: &App) -> impl Iterator<Item = &Running> {
        let open = crate::workspace::sessions::all(cx).into_iter();
        let open: HashSet<EntityId> = open.map(|(_, v)| v.entity_id()).collect();
        let all = cx.try_global::<Self>().into_iter();
        all.flat_map(|a| a.0.iter())
            .filter(move |(w, _)| open.contains(w))
            .flat_map(|(_, a)| a)
    }

    /// The processes of those that are in a window.
    pub fn shown(cx: &App) -> HashSet<String> {
        Self::windows(cx).filter_map(|a| a.live.clone()).collect()
    }

    /// The conversations that are open in a window.
    pub fn sessions(cx: &App) -> HashSet<String> {
        let live = Self::windows(cx).filter(|a| a.status != AgentStatus::Exited);
        live.filter_map(|a| a.session.clone()).collect()
    }

    /// Those without a window come last.
    pub fn all(cx: &App) -> Vec<Running> {
        let mut out: Vec<Running> = Self::windows(cx).cloned().collect();
        out.sort_by_key(|a| a.id);
        out.extend(
            crate::agents::others::background(cx)
                .iter()
                .map(|b| Running {
                    // As good a number as any, and far from the others.
                    id: u64::from_str_radix(&b.id, 16).unwrap_or(u64::MAX),
                    name: b.name.clone(),
                    status: b.status.unwrap_or(AgentStatus::Idle),
                    seen: true,
                    detail: b.detail.clone(),
                    since: b.since,
                    folder: b.folder.clone(),
                    session: b.session.clone(),
                    live: Some(b.id.clone()),
                    also: Some(b.saved()),
                }),
        );
        out
    }
}

impl Workspace {
    pub fn open_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.put_away(cx);
        let board = |i: &&Item| matches!(i, Item::Board(_));
        let open = self.items().find(board).cloned();
        if let Some(open) = open {
            return self.show(&open, window, cx);
        }
        let pane = self.main_pane();
        self.add_board(pane, window, cx);
    }

    pub fn add_board(
        &mut self,
        pane: hefest_core::PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = self.board(window, cx);
        self.look_at_board(&view, cx);
        self.add(Item::Board(view), pane, window, cx);
    }

    /// What is known of the worktrees: the panel and the large view show the same.
    pub fn board(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<BoardView> {
        if let Some(view) = &self.board {
            return view.clone();
        }
        let (theme, here) = (self.theme, self.folders());
        let view = cx.new(|cx| BoardView::new(here, theme, cx));
        let events = cx.subscribe_in(&view, window, Self::on_board);
        // The panel is drawn with the window.
        let news = cx.observe(&view, |this, _, cx| {
            if this.side_shown() && this.section == Section::Trees {
                cx.notify();
            }
        });
        self.subscriptions.extend([events, news]);
        self.board = Some(view.clone());
        self.look_at_board(&view, cx);
        let (weak, handle) = (view.downgrade(), self.window);
        // As long as somebody sees it.
        cx.spawn(async move |this, cx| {
            let mut wait = LOOK;
            loop {
                cx.background_executor().timer(wait).await;
                let Some(view) = weak.upgrade() else { break };
                let looked = handle.update(cx, |_, window, cx| {
                    let front = window.is_window_active()
                        && !this.read_with(cx, |w, _| w.behind).unwrap_or(false);
                    this.update(cx, |this, cx| {
                        let panel = this.side_shown() && this.section == Section::Trees;
                        if panel || this.is_shown(&Item::Board(view.clone())) {
                            this.look_at_repos(&view, false, cx);
                        }
                    })
                    .map(|()| front)
                });
                wait = match looked {
                    Ok(Ok(true)) => LOOK,
                    Ok(Ok(false)) => LOOK_BEHIND,
                    _ => break,
                };
            }
        })
        .detach();
        view
    }

    fn repos_file(&self) -> Option<PathBuf> {
        self.paths.as_ref().map(|p| repos::file(&p.data_dir))
    }

    /// The open repository joins those on the board.
    pub fn remember_repo(&mut self, cx: &mut Context<Self>) {
        let (Some(repo), Some(file)) = (self.git.repo.clone(), self.repos_file()) else {
            return;
        };
        self.job(
            move || repo.main_tree().map(|root| repos::add(&file, &root)),
            |_, _, _, _| {},
            cx,
        );
    }

    /// Looks at every repository, each on its own: a large one does not hold up the others.
    pub fn look_at_board(&mut self, view: &Entity<BoardView>, cx: &mut Context<Self>) {
        self.look_at_repos(view, true, cx);
    }

    /// `asked`: also at those that rest because looking at them takes long.
    fn look_at_repos(&mut self, view: &Entity<BoardView>, asked: bool, cx: &mut Context<Self>) {
        let now = Instant::now();
        let list = self.repos_file();
        let trusts = self.paths.as_ref().map(|p| trust::file(&p.data_dir));
        let own: Vec<_> = self.repos().filter_map(|(_, g)| g.repo.clone()).collect();
        let (here, beside) = (self.folders(), self.has_shelf());
        let others = self.beside(cx).into_iter();
        let others: Vec<PathBuf> = others.flat_map(|v| v.read(cx).folders()).collect();
        let view = view.clone();
        self.job(
            move || {
                let mut all = list.map(|f| repos::all(&f)).unwrap_or_default();
                // Those that are open are always there, and first.
                let mut own: Vec<PathBuf> = own.iter().filter_map(|r| r.main_tree().ok()).collect();
                let mut seen = std::collections::HashSet::new();
                own.retain(|p| seen.insert(p.clone()));
                all.retain(|p| !own.contains(p));
                all.splice(0..0, own.iter().cloned());
                (all, own)
            },
            move |this, (all, own), _, cx| {
                view.update(cx, |v, cx| {
                    (v.here, v.own, v.beside) = (here, own, beside);
                    v.others = others;
                    v.set_repos(all, cx);
                });
                let due: Vec<(PathBuf, Arc<Mutex<Trees>>)> = view.update(cx, |v, _| {
                    let free = v
                        .repos
                        .iter_mut()
                        .filter(|r| !r.busy && (asked || r.rests.is_none_or(|t| t <= now)));
                    free.map(|r| {
                        r.busy = true;
                        (r.root.clone(), r.memory.clone())
                    })
                    .collect()
                });
                for (root, memory) in due {
                    let (trusts, of, view) = (trusts.clone(), root.clone(), view.clone());
                    // What this window was told holds here even if it could not be kept.
                    let known = this.trusts.answer(&root);
                    this.job(
                        move || {
                            let trusted = known.or_else(|| trust::answer(trusts.as_ref()?, &root));
                            let start = Instant::now();
                            let trees = Trees::look_at(&root, trusted == Some(true), &memory);
                            (trees, start.elapsed())
                        },
                        move |this, (trees, took), _, cx| {
                            let changed = view.update(cx, |v, cx| v.looked(&of, trees, took, cx));
                            this.reload_tree_diffs(&changed, cx);
                        },
                        cx,
                    );
                }
            },
            cx,
        );
    }

    pub fn look_now(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.board.clone() {
            self.look_at_board(&view, cx);
        }
    }

    fn on_board(
        &mut self,
        view: &Entity<BoardView>,
        e: &BoardEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            BoardEvent::Diff(path, file) => {
                self.open_diff(DiffTarget::Tree(path.clone()), window, cx);
                if let (Some(Item::Diff(d)), Some(file)) = (self.current().cloned(), file) {
                    let file = match self.all_repos(path) {
                        Some((_, places)) => places.show(&path.join(file)),
                        None => file.clone(),
                    };
                    d.update(cx, |d, cx| d.go_to_file(&file, cx));
                }
            }
            BoardEvent::Open(path) => self.go_to_folder(path.clone(), window, cx),
            BoardEvent::Agent(id) => {
                let id = *id;
                if self.agents.get(id).is_some() {
                    self.show_agent(id, window, cx);
                } else {
                    cx.defer(move |cx| crate::show_agent(id, cx));
                }
            }
            BoardEvent::Also(saved) => self.go_to_agent(saved.clone(), window, cx),
            BoardEvent::Start(path, at) => {
                let menu = self.agent_choices_in(path);
                self.open_menu(*at, menu, cx);
            }
            BoardEvent::More(path, at) => {
                let menu = self.tree_menu(view, path, cx);
                self.open_menu(*at, menu, cx);
            }
            BoardEvent::Large => self.open_board(window, cx),
            BoardEvent::New(root) => self.new_tree(root.clone(), window, cx),
            BoardEvent::RepoMenu(root, at) => {
                // Those that are open are always shown.
                let own = view.read(cx).own.contains(root);
                let menu = self.repo_menu(root, own);
                self.open_menu(*at, menu, cx);
            }
            BoardEvent::AddRepo => self.add_repo(window, cx),
        }
    }

    fn agent_choices_in(&self, folder: &Path) -> Vec<Choice> {
        let one = |(name, image, title): (String, &'static str, String)| {
            let folder = folder.to_path_buf();
            Choice::new(image, title, move |w, window, cx| {
                w.start_agent_in(&name, folder.clone(), window, cx);
            })
        };
        let mut out: Vec<Choice> = self.programs().into_iter().map(one).collect();
        // Beside what is open here, to see them together.
        if self.has_shelf() && !self.folders().iter().any(|f| f == folder) {
            out.extend(self.programs().into_iter().map(|(name, image, title)| {
                let folder = folder.to_path_buf();
                let title = format!("{title}, in a pane here");
                Choice::new(image, title, move |w, window, cx| {
                    w.start_agent_here(&name, folder.clone(), window, cx);
                })
            }));
        }
        out
    }
}
