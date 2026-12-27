//! The board: every worktree of every repository the user works with, side by side. A card
//! says what its branch changed, how it stands to the base branch, and which agents work
//! there; from it one gets to the diff, the agent, a merge.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
use crate::panels::side::Section;
use crate::work::Workspace;
use crate::work::panes::Item;
use crate::work::picker::{Choice, Source};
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
        let open = crate::work::sessions::all(cx).into_iter();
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

pub enum BoardEvent {
    Diff(PathBuf, Option<String>),
    Open(PathBuf),
    Agent(u64),
    /// One that runs in no window.
    Also(AgentSaved),
    /// Start one in this folder.
    Start(PathBuf, Point<Pixels>),
    More(PathBuf, Point<Pixels>),
    New(PathBuf),
    /// All of them, side by side.
    Large,
    RepoMenu(PathBuf, Point<Pixels>),
    AddRepo,
}

pub struct Shown {
    pub root: PathBuf,
    /// None: not looked at yet.
    pub trees: Option<Result<RepoTrees, String>>,
    busy: bool,
    memory: Arc<Mutex<Trees>>,
}

pub struct BoardView {
    pub repos: Vec<Shown>,
    /// The folder of the window it is in.
    /// The folders that are open in this window, and the repositories they are in.
    pub here: Vec<PathBuf>,
    own: Vec<PathBuf>,
    /// Others open beside it, not in windows of their own.
    pub beside: bool,
    /// The folders of the other sessions of this window.
    pub others: Vec<PathBuf>,
    picked: Option<PathBuf>,
    /// Of the panel: those whose agents and files are listed, and repositories folded up.
    pub open: HashSet<PathBuf>,
    pub folded: HashSet<PathBuf>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    pub theme: Theme,
    _agents: [Subscription; 2],
}

impl EventEmitter<BoardEvent> for BoardView {}

impl Focusable for BoardView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BoardView {
    pub fn new(here: Vec<PathBuf>, theme: Theme, cx: &mut Context<Self>) -> Self {
        cx.default_global::<AllRunning>();
        Self {
            repos: Vec::new(),
            here,
            own: Vec::new(),
            beside: false,
            others: Vec::new(),
            picked: None,
            open: HashSet::new(),
            folded: HashSet::new(),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            theme,
            _agents: [
                cx.observe_global::<AllRunning>(|_, cx| cx.notify()),
                crate::agents::others::observe(cx),
            ],
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// The repositories there are, in this order. Those known already keep what is known.
    fn set_repos(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        let same = self.repos.iter().map(|r| &r.root).eq(roots.iter());
        if same {
            return;
        }
        let mut old = std::mem::take(&mut self.repos);
        for root in roots {
            let known = old.iter().position(|r| r.root == root);
            self.repos.push(match known {
                Some(i) => old.swap_remove(i),
                None => Shown {
                    root,
                    trees: None,
                    busy: false,
                    memory: Arc::default(),
                },
            });
        }
        cx.notify();
    }

    /// Returns the worktrees that are not as they were.
    fn looked(
        &mut self,
        root: &Path,
        trees: Result<RepoTrees, String>,
        cx: &mut Context<Self>,
    ) -> Vec<PathBuf> {
        let Some(repo) = self.repos.iter_mut().find(|r| r.root == root) else {
            return Vec::new();
        };
        repo.busy = false;
        if repo.trees.as_ref() == Some(&trees) {
            return Vec::new();
        }
        let old = repo.trees.replace(trees);
        let states = |r: &Option<Result<RepoTrees, String>>| match r {
            Some(Ok(r)) => r.trees.clone(),
            _ => Vec::new(),
        };
        let old = states(&old);
        let new = states(&repo.trees);
        cx.notify();
        new.into_iter()
            .filter(|t| !old.contains(t))
            .map(|t| t.tree.path)
            .collect()
    }

    fn trees(&self) -> impl Iterator<Item = (&RepoTrees, &TreeState)> {
        self.repos.iter().flat_map(|r| {
            let known = r.trees.as_ref().and_then(|t| t.as_ref().ok());
            known
                .into_iter()
                .flat_map(|r| r.trees.iter().map(move |t| (r, t)))
        })
    }

    pub fn find(&self, path: &Path) -> Option<(&RepoTrees, &TreeState)> {
        self.trees().find(|(_, t)| t.tree.path == path)
    }

    /// The agents in a worktree.
    pub fn at_work(&self, path: &Path, all: &[Running]) -> Vec<Running> {
        let trees = || self.trees().map(|(_, t)| t.tree.path.as_path());
        all.iter()
            .filter(|a| home_of(&a.folder, trees()) == Some(path))
            .cloned()
            .collect()
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let all: Vec<PathBuf> = self.trees().map(|(_, t)| t.tree.path.clone()).collect();
        let at = self
            .picked
            .as_ref()
            .and_then(|p| all.iter().position(|a| a == p));
        let last = all.len().saturating_sub(1);
        match e.keystroke.key.as_str() {
            "left" | "up" => {
                self.picked = all.get(at.map_or(0, |i| i.saturating_sub(1))).cloned();
            }
            "right" | "down" => {
                self.picked = all.get(at.map_or(0, |i| (i + 1).min(last))).cloned();
            }
            "enter" => {
                if let Some(path) = at.and_then(|i| all.get(i)) {
                    cx.emit(BoardEvent::Diff(path.clone(), None));
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ---- drawing -----------------------------------------------------------------------

    /// How wide a row of cards can be; 0 before it is known.
    fn room(&self) -> f32 {
        (f32::from(self.scroll.bounds().size.width) - 2. * MARGIN).max(0.)
    }

    fn draw_repo(
        &self,
        i: usize,
        all: &[Running],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let repo = &self.repos[i];
        let known = repo.trees.as_ref().and_then(|r| r.as_ref().ok());
        let name = known.map(|r| r.name.clone()).unwrap_or_else(|| {
            let name = repo.root.file_name().unwrap_or(repo.root.as_os_str());
            name.to_string_lossy().into_owned()
        });
        let note = match &repo.trees {
            None => Some("Reading the repository…".to_string()),
            Some(Err(e)) => Some(format!("It cannot be read: {e}")),
            Some(Ok(_)) => None,
        };
        let (new, menu) = (repo.root.clone(), repo.root.clone());
        let cards: Vec<AnyElement> = known
            .into_iter()
            .flat_map(|r| r.trees.iter().map(move |t| (r, t)))
            .map(|(r, s)| self.draw_card(r, s, all, cx).into_any_element())
            .collect();
        // Places left in the last row, so that its cards are as wide as those above.
        let room = self.room();
        let columns = (((room + GAP) / (CARD + GAP)) as usize).max(1);
        let blank = (columns - cards.len() % columns) % columns;
        div()
            .id(("repo", i))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("folder", t.dim))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(t.size.title))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .text_color(t.faint)
                            .child(crate::work::welcome::tilde(&repo.root)),
                    )
                    .child(
                        icon_label("new", "plus", "New worktree", t).on_click(cx.listener(
                            move |_, _, _, cx| {
                                cx.emit(BoardEvent::New(new.clone()));
                            },
                        )),
                    )
                    .child(
                        icon_button("repo-menu", "more", t)
                            .tooltip(tip("More", "", t))
                            .on_click(cx.listener(move |_, e: &gpui::ClickEvent, _, cx| {
                                cx.emit(BoardEvent::RepoMenu(menu.clone(), e.position()));
                            })),
                    ),
            )
            .children(note.map(|n| div().pl(px(26.)).text_color(t.dim).child(n)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(GAP))
                    .children(cards)
                    .children((0..blank).map(|_| width(div(), room))),
            )
    }

    fn draw_card(
        &self,
        repo: &RepoTrees,
        s: &TreeState,
        all: &[Running],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let path = s.tree.path.clone();
        let agents = self.at_work(&path, all);
        let picked = self.picked.as_ref() == Some(&path);
        let here = self.here.contains(&path);
        let word = self.word(s, &agents);
        let border = if picked { t.steel } else { t.edge };
        let (select, right) = (path.clone(), path.clone());
        width(div(), self.room())
            .id(gpui::SharedString::from(format!("card-{}", path.display())))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(t.field)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(t.size.control + 6.))
                    .px_3()
                    .child(icon("branch", t.dim))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(s.name()),
                    )
                    .children(word.map(|(w, c)| chip(w, c, t)))
                    .when(s.tree.locked, |d| d.child(chip("Locked", t.dim, t)))
                    .child(div().flex_1())
                    .when(here, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(t.size.small))
                                .text_color(t.dim)
                                .child("This window"),
                        )
                    }),
            )
            .children(agents.iter().map(|a| self.draw_agent(a, cx)))
            .child(self.draw_state(repo, s))
            .children(self.draw_files(s, cx))
            // Cards in a row are as tall as the tallest: the buttons stay at the bottom.
            .child(div().flex_1())
            .child(self.draw_buttons(s, here, cx))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                this.picked = Some(select.clone());
                window.focus(&this.focus, cx);
                if e.click_count() == 2 {
                    cx.emit(BoardEvent::Diff(select.clone(), None));
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.picked = Some(right.clone());
                    cx.emit(BoardEvent::More(right.clone(), e.position));
                    cx.notify();
                }),
            )
    }

    /// What matters most about it, in one word.
    pub fn word(&self, s: &TreeState, agents: &[Running]) -> Option<(&'static str, gpui::Hsla)> {
        let t = self.theme;
        if s.gone.is_some() {
            Some(("Missing", t.removed))
        } else if s.conflicts > 0 {
            Some(("Conflicts", t.removed))
        } else if let Some(o) = s.operation {
            Some((title_case(o.label()), t.modified))
        } else if agents.iter().any(|a| a.status == AgentStatus::NeedsYou) {
            Some(("Needs you", t.modified))
        } else if !s.main && s.merged() {
            Some(("No changes", t.dim))
        } else {
            None
        }
    }

    pub fn draw_agent(&self, a: &Running, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let (id, also) = (a.id, a.also.clone());
        let doing = match a.status {
            AgentStatus::Starting | AgentStatus::Working | AgentStatus::NeedsYou
                if !a.detail.trim().is_empty() =>
            {
                a.detail.trim().to_string()
            }
            s => title_case(s.label()).to_string(),
        };
        div()
            .id(("agent", id as usize))
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(t.size.row))
            .mx_1p5()
            .px_1p5()
            .rounded(px(5.))
            .hover(|d| d.bg(t.hover))
            .child(heat(a.status, a.seen, t))
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .max_w(relative(0.5))
                    .truncate()
                    .child(a.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(doing),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(t.size.small))
                    .text_color(t.faint)
                    .child(ago(a.since, now())),
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(match &also {
                    Some(saved) => BoardEvent::Also(saved.clone()),
                    None => BoardEvent::Agent(id),
                });
            }))
    }

    /// Its last commit, how it stands to the base, and how much it changed.
    fn draw_state(&self, repo: &RepoTrees, s: &TreeState) -> impl IntoElement + use<> {
        let t = self.theme;
        let small = || {
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(t.size.small))
                .text_color(t.dim)
        };
        let time = u64::try_from(s.time).unwrap_or(0);
        let (added, removed) = s.lines();
        let on_base = repo.on_base(s);
        let named = s.earlier.len().min(EARLIER);
        let earlier = (s.ahead as usize).saturating_sub(1 + named);
        let said = |text: String| {
            let line = small().text_color(t.faint).pl_2();
            line.child(div().min_w_0().truncate().child(text))
        };
        let merging = s.merging().map(|(text, well)| {
            let color = if well { t.added } else { t.removed };
            div().text_color(color).child(text)
        });
        let published = repo.published(s);
        let stands = repo.stands(s);
        // Beside the main one, as `shop.worktrees/fix-login`.
        let folder = (!s.main).then(|| {
            let beside = repo.root.parent().unwrap_or(&repo.root);
            let path = s.tree.path.strip_prefix(beside).unwrap_or(&s.tree.path);
            path.display().to_string()
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .pb_2()
            .children(s.gone.as_ref().map(|why| {
                small()
                    .text_color(t.removed)
                    .child(format!("Not shown: {why}"))
            }))
            .when(!s.summary.is_empty(), |d| {
                d.child(
                    small()
                        .child(div().flex_1().min_w_0().truncate().child(s.summary.clone()))
                        .when(time > 0, |d| {
                            let at = div().flex_none().max_w(relative(0.5)).truncate();
                            let when = ago(time, now());
                            let by = match s.author.is_empty() {
                                true => when,
                                false => format!("{}, {when}", s.author),
                            };
                            d.child(at.text_color(t.faint).child(by))
                        }),
                )
            })
            .children(s.earlier.iter().take(named).cloned().map(said))
            .when(earlier > 0, |d| {
                let s = if earlier == 1 { "" } else { "s" };
                d.child(said(format!("and {earlier} earlier commit{s}")))
            })
            .when(stands.is_some() || published.is_some(), |d| {
                d.child(
                    small()
                        .flex_wrap()
                        .gap_y_0()
                        // Alone, it begins the line.
                        .when(stands.is_some(), |d| {
                            d.children(stands).children(merging).child(div().flex_1())
                        })
                        .children(published.map(|p| div().text_color(t.faint).child(p))),
                )
            })
            .when(!s.files.is_empty(), |d| {
                let n = s.files.len();
                d.child(
                    small()
                        .child(balance(added, removed, t))
                        .when(added > 0, |d| {
                            d.child(div().text_color(t.added).child(format!("+{added}")))
                        })
                        .when(removed > 0, |d| {
                            d.child(div().text_color(t.removed).child(format!("−{removed}")))
                        })
                        .child(if n == 1 {
                            "in 1 file".to_string()
                        } else {
                            format!("in {n} files")
                        })
                        .when(s.uncommitted > 0 && !on_base, |d| {
                            d.child(
                                div()
                                    .text_color(t.modified)
                                    .child(format!("{} not committed", s.uncommitted)),
                            )
                        })
                        .children(s.edited.map(|at| {
                            let at = ago(u64::try_from(at).unwrap_or(0), now());
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_right()
                                .text_color(t.faint)
                                .child(format!("{at} ago"))
                        })),
                )
            })
            .children(
                repo.overlaps(s)
                    .into_iter()
                    .take(OVERLAPS)
                    .enumerate()
                    .map(|(i, o)| {
                        small()
                            .id(("overlap", i))
                            .text_color(t.modified)
                            .tooltip(tip(o.files.join("\n"), "", t))
                            .child(div().min_w_0().truncate().child(o.says()))
                    }),
            )
            .when(s.files.is_empty() && s.gone.is_none() && on_base, |d| {
                d.child(small().child("Nothing changed"))
            })
            .children(folder.map(|f| {
                small()
                    .id("folder")
                    .text_color(t.faint)
                    .tooltip(tip(s.tree.path.display().to_string(), "", t))
                    .child(div().min_w_0().truncate().child(f))
            }))
    }

    fn draw_files(&self, s: &TreeState, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        if s.files.is_empty() {
            return None;
        }
        // The largest changes say most.
        let mut files: Vec<&TreeFile> = s.files.iter().collect();
        files.sort_by_key(|f| std::cmp::Reverse(f.added + f.removed));
        let more = files.len().saturating_sub(NAMED);
        let rows = files.into_iter().take(NAMED).enumerate();
        let rows = rows.map(|(i, f)| self.draw_file(s, i, f, cx));
        let list = div()
            .flex()
            .flex_col()
            .px_1p5()
            .py_1()
            .border_t_1()
            .border_color(t.line)
            .children(rows)
            .when(more > 0, |d| {
                d.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .text_size(px(t.size.small))
                        .text_color(t.dim)
                        .child(format!("and {more} more")),
                )
            });
        Some(list.into_any_element())
    }

    /// A changed file. A click shows what changed in it.
    pub fn draw_file(
        &self,
        s: &TreeState,
        i: usize,
        f: &TreeFile,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let (dir, name) = match f.path.rsplit_once('/') {
            Some((dir, name)) => (dir.to_string(), name.to_string()),
            None => (String::new(), f.path.clone()),
        };
        let (letter, color) = match f.status {
            FileStatus::Added | FileStatus::Copied => ("A", t.added),
            FileStatus::Deleted => ("D", t.removed),
            FileStatus::Renamed => ("R", t.steel),
            FileStatus::Modified => ("M", t.modified),
        };
        let (tree, file) = (s.tree.path.clone(), f.path.clone());
        div()
            .id(("file", i))
            .flex()
            .items_center()
            .gap_2()
            .h(px(t.size.files_row))
            .px_1p5()
            .rounded(px(5.))
            .hover(|d| d.bg(t.hover))
            .child(div().flex_none().w(px(12.)).text_color(color).child(letter))
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.6))
                    .truncate()
                    .child(name),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(t.faint)
                    .child(dir),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_1()
                    .text_size(px(t.size.small))
                    .when(f.added > 0, |d| {
                        d.child(div().text_color(t.added).child(format!("+{}", f.added)))
                    })
                    .when(f.removed > 0, |d| {
                        d.child(div().text_color(t.removed).child(format!("−{}", f.removed)))
                    }),
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(BoardEvent::Diff(tree.clone(), Some(file.clone())));
            }))
            .into_any_element()
    }

    /// What its button does.
    pub fn opens(&self) -> &'static str {
        match self.beside {
            true => "Switch this window to it. What is open here goes on",
            false => "Open it in its own window",
        }
    }

    fn draw_buttons(
        &self,
        s: &TreeState,
        here: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let [diff, open, start, menu] = std::array::from_fn(|_| s.tree.path.clone());
        let there = s.gone.is_none();
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(t.line)
            .when(there && !s.files.is_empty(), |d| {
                d.child(button("diff", "Changes", false, t).on_click(cx.listener(
                    move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(BoardEvent::Diff(diff.clone(), None));
                    },
                )))
            })
            .when(there && !here, |d| {
                d.child(
                    button("open", "Open", false, t)
                        .tooltip(tip(self.opens(), "", t))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(BoardEvent::Open(open.clone()));
                        })),
                )
            })
            .child(div().flex_1())
            .when(there, |d| {
                d.child(
                    icon_button("start", "agent", t)
                        .tooltip(tip("Start an agent here", "", t))
                        .on_click(cx.listener(move |_, e: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(BoardEvent::Start(start.clone(), e.position()));
                        })),
                )
            })
            .child(
                icon_button("more", "more", t)
                    .tooltip(tip("More", "", t))
                    .on_click(cx.listener(move |_, e: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(BoardEvent::More(menu.clone(), e.position()));
                    })),
            )
    }
}

/// As wide as a card, and never wider than there is room.
fn width(d: gpui::Div, room: f32) -> gpui::Div {
    // Nothing is known of the room before the first time it is drawn.
    let least = if room > 0. { room.min(280.) } else { 280. };
    d.flex_grow(1.)
        .flex_basis(px(CARD))
        .min_w(px(least))
        .max_w(px(CARD_MOST))
}

/// `needs you` begins a line like any other sentence.
pub fn title_case(label: &'static str) -> &'static str {
    match label {
        "starting" => "Starting",
        "ready" => "Ready",
        "working" => "Working",
        "needs you" => "Needs you",
        "done" => "Done",
        "exited" => "Ended",
        "merging" => "Merging",
        "rebasing" => "Rebasing",
        "cherry-picking" => "Cherry-picking",
        "reverting" => "Reverting",
        "bisecting" => "Bisecting",
        other => other,
    }
}

/// How much was added and removed, as five squares.
pub fn balance(added: u32, removed: u32, t: Theme) -> impl IntoElement {
    let green = squares(added, removed);
    div()
        .flex()
        .flex_none()
        .gap(px(2.))
        .children((0..5).map(move |i| {
            let color = match green {
                None => t.active,
                Some(n) if i < n => t.added,
                Some(_) => t.removed,
            };
            div().size(px(8.)).rounded(px(2.)).bg(color)
        }))
}

/// How many of the five are green. What there is of either has at least one.
fn squares(added: u32, removed: u32) -> Option<u32> {
    match (added, removed) {
        (0, 0) => None,
        (_, 0) => Some(5),
        (0, _) => Some(0),
        (a, r) => {
            let part = f64::from(a) / (f64::from(a) + f64::from(r));
            Some(((part * 5.).round() as u32).clamp(1, 4))
        }
    }
}

impl Render for BoardView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let all = AllRunning::all(cx);
        let (trees, repos) = (self.trees().count(), self.repos.len());
        let count = |n: usize, one: &str, many: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{n} {many}"),
        };
        let what = format!(
            "{} in {}",
            count(trees, "worktree", "worktrees"),
            count(repos, "repository", "repositories")
        );
        let drawn: Vec<AnyElement> = (0..self.repos.len())
            .map(|i| self.draw_repo(i, &all, cx).into_any_element())
            .collect();
        div()
            .key_context("Board")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(t.plate)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(t.size.head))
                    .pl_4()
                    .pr_3()
                    .border_b_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.dim)
                            .child(what),
                    )
                    .child(
                        icon_label("add-repo", "folder", "Add repository", t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(BoardEvent::AddRepo))),
                    ),
            )
            .when(self.repos.is_empty(), |d| {
                d.child(div().p_4().text_color(t.dim).child(
                    "Add a repository to see its worktrees here: what each one changed, and \
                     which agents work in it.",
                ))
            })
            .child(
                div()
                    .id("board")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_6()
                    .p(px(MARGIN))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(drawn),
            )
    }
}

impl Workspace {
    pub fn open_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                            this.look_at_board(&view, cx);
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
                    let free = v.repos.iter_mut().filter(|r| !r.busy);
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
                            look(&root, trusted == Some(true), &memory)
                        },
                        move |this, trees, _, cx| {
                            let changed = view.update(cx, |v, cx| v.looked(&of, trees, cx));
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
                    d.update(cx, |d, cx| d.go_to_file(file, cx));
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

    /// Opens a worktree or a repository: beside this one, or in a window of its own.
    fn go_to_folder(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match self.has_shelf() {
            true => crate::work::sessions::open(path, |_, _, _| (), window, cx),
            false => cx.defer(move |cx| crate::open_path(path, cx)),
        }
    }

    fn tree_menu(&self, view: &Entity<BoardView>, path: &Path, cx: &App) -> Vec<Choice> {
        let view = view.read(cx);
        let Some((repo, s)) = view.find(path) else {
            return vec![];
        };
        let mut menu = Vec::new();
        let root = repo.root.clone();
        if s.gone.is_none() {
            if self.has_shelf() && !self.folders().iter().any(|f| f == path) {
                let there = path.to_path_buf();
                menu.push(Choice::new(
                    "window",
                    "Open in a new window",
                    move |_, _, cx| {
                        let there = there.clone();
                        cx.defer(move |cx| crate::open_path(there, cx));
                    },
                ));
            }
            let there = path.to_path_buf();
            menu.push(Choice::new(
                "terminal",
                "Open a terminal here",
                move |w, window, cx| {
                    w.terminal_in(there.clone(), window, cx);
                },
            ));
        }
        let base = repo
            .base
            .clone()
            .filter(|b| Some(b) != s.tree.branch.as_ref());
        if let (Some(base), Some(branch)) = (base.clone(), s.tree.branch.clone())
            && s.gone.is_none()
            && s.ahead > 0
        {
            let (root, path, ahead) = (root.clone(), path.to_path_buf(), s.ahead);
            menu.push(Choice::new(
                "branch",
                format!("Merge into {base}…"),
                move |w, window, cx| {
                    w.merge_tree(&root, &path, (&branch, &base, ahead), window, cx);
                },
            ));
        }
        if !s.main {
            let (path, name) = (path.to_path_buf(), s.name());
            let removing = s.removing(repo.base.as_deref());
            menu.push(Choice::new("trash", "Remove…", move |w, window, cx| {
                w.remove_tree(&root, &path, &name, removing.clone(), window, cx);
            }));
        }
        menu
    }

    fn repo_menu(&self, root: &Path, own: bool) -> Vec<Choice> {
        let (open, gone) = (root.to_path_buf(), root.to_path_buf());
        let mut menu = vec![Choice::new("folder", "Open", move |w, window, cx| {
            w.go_to_folder(open.clone(), window, cx);
        })];
        if own {
            return menu;
        }
        if self.root.is_some() {
            let more = root.to_path_buf();
            menu.push(Choice::new(
                "plus",
                "Open with this folder",
                move |w, window, cx| {
                    w.add_folder(&more, window, cx);
                },
            ));
        }
        menu.push(Choice::new(
            "close",
            "Take off this board",
            move |w, _, cx| {
                let Some(file) = w.repos_file() else { return };
                if let Err(e) = repos::remove(&file, &gone) {
                    w.warn(format!("It stays: {e}"), cx);
                }
                w.look_now(cx);
            },
        ));
        menu
    }

    fn add_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            let _ = this.update_in(cx, |this, _, cx| this.add_repos(paths, cx));
        })
        .detach();
    }

    fn add_repos(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(file) = self.repos_file() else {
            return;
        };
        self.job(
            move || {
                for path in paths {
                    // Only looked at: nothing it says is run.
                    let repo = Repo::discover_as(&path, false).map_err(|e| e.to_string())?;
                    let shown = path.display();
                    let repo = repo.ok_or(format!("{shown} is not in a git repository"))?;
                    let root = repo.main_tree().map_err(|e| e.to_string())?;
                    repos::add(&file, &root).map_err(|e| e.to_string())?;
                }
                Ok(())
            },
            |this, added: Result<(), String>, _, cx| {
                if let Err(e) = added {
                    this.warn(e, cx);
                }
                this.look_now(cx);
            },
            cx,
        );
    }

    // ---- changing them -----------------------------------------------------------------

    /// Runs `work` in a repository on the board, which the user has to trust: git runs its
    /// hooks when it checks out or merges.
    pub fn in_repo<T: Send + 'static>(
        &mut self,
        root: &Path,
        work: impl FnOnce(&Repo) -> Result<T, hefest_git::GitError> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let trusts = self.paths.as_ref().map(|p| trust::file(&p.data_dir));
        let known = self.trusts.answer(root);
        let root = root.to_path_buf();
        self.job(
            move || {
                let trusted = known.or_else(|| trust::answer(trusts.as_ref()?, &root));
                let repo = Repo::discover_as(&root, trusted == Some(true));
                let repo = repo.map_err(|e| e.to_string())?;
                let repo = repo.ok_or("The repository is not there any more")?;
                work(&repo).map_err(|e| match e {
                    hefest_git::GitError::Untrusted => format!(
                        "Open {} and trust it first: git could run programs its settings name",
                        root.display()
                    ),
                    e => e.to_string(),
                })
            },
            move |this, out: Result<T, String>, window, cx| {
                match out {
                    Ok(out) => done(this, out, window, cx),
                    Err(e) => this.warn(e, cx),
                }
                this.look_now(cx);
                this.refresh_git(cx);
            },
            cx,
        );
    }

    pub fn new_tree(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            "Branch for the new worktree",
            "",
            0..0,
            "Such as fix-login. It starts at the main branch, in a folder of its own beside the \
             repository",
            move |this, branch, window, cx| {
                // Who works there? Asked first, so that nobody waits for git.
                let make = |image, title: String, agent: Option<String>| {
                    let (root, branch) = (root.clone(), branch.clone());
                    Choice::new(image, title, move |w, _, cx| {
                        w.make_tree(&root, branch.clone(), agent.clone(), cx);
                    })
                };
                let all = this.programs().into_iter();
                let mut choices: Vec<Choice> = all
                    .map(|(name, image, title)| {
                        make(image, format!("Start {title} in it"), Some(name))
                    })
                    .collect();
                choices.push(make("folder", "Only make the worktree".into(), None));
                let ask = format!("Worktree for {branch}");
                this.open_picker(ask, Source::Choices(choices), window, cx);
            },
            window,
            cx,
        );
    }

    fn make_tree(
        &mut self,
        root: &Path,
        branch: String,
        agent: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.say(format!("Making a worktree for {branch}…"), cx);
        self.in_new_tree(
            root,
            branch,
            false,
            move |this, path, window, cx| match agent {
                Some(agent) => this.start_agent_in(&agent, path, window, cx),
                None if this.has_shelf() => this.go_to_folder(path, window, cx),
                None => this.say(format!("Made {}", path.display()), cx),
            },
            cx,
        );
    }

    /// Makes a worktree and goes on in it. `free`: the branch has to be a new one, and gets a
    /// number if there is one of that name.
    pub fn in_new_tree(
        &mut self,
        root: &Path,
        branch: String,
        free: bool,
        then: impl FnOnce(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let trusts = self.paths.as_ref().map(|p| trust::file(&p.data_dir));
        self.in_repo(
            root,
            move |repo| {
                let branch = match free {
                    true => repo.free_branch(&branch)?,
                    false => branch,
                };
                let path = repo.add_tree(&branch)?;
                // The same repository, by the same authors: git would have refused otherwise.
                if let Some(file) = trusts
                    && let Err(e) = trust::keep(&file, &path, true)
                {
                    return Err(hefest_git::GitError::Io(e.to_string()));
                }
                Ok(path)
            },
            then,
            cx,
        );
    }

    /// `(branch, base, commits)`
    fn merge_tree(
        &mut self,
        root: &Path,
        path: &Path,
        (branch, base, ahead): (&str, &str, u32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (root, path) = (root.to_path_buf(), path.to_path_buf());
        let commits = if ahead == 1 {
            "Its commit goes".to_string()
        } else {
            format!("Its {ahead} commits go")
        };
        self.confirm(
            &format!("Merge {branch} into {base}?"),
            &format!(
                "{commits} into {base} on this computer. If there are conflicts, nothing changes."
            ),
            "Merge",
            move |this, _, cx| {
                this.in_repo(
                    &root,
                    move |repo| repo.merge_tree(&path),
                    |this, said, _, cx| this.say(said, cx),
                    cx,
                );
            },
            window,
            cx,
        );
    }

    /// `lost`: commits and files that are nowhere else.
    fn remove_tree(
        &mut self,
        root: &Path,
        path: &Path,
        name: &str,
        removing: (String, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let live = |a: &Running| a.status != AgentStatus::Exited && a.folder.starts_with(path);
        if let Some(a) = AllRunning::all(cx).iter().find(|a| live(a)) {
            let what = if a.also.is_some() {
                "works there in the background. Stop it first"
            } else {
                "works there. Close it first"
            };
            return self.warn(format!("“{}” {what}", a.name), cx);
        }
        // This one is busy with the choice, and cannot be asked like the others.
        let open = crate::work::sessions::all(cx)
            .into_iter()
            .any(|(_, v)| v.entity_id() != self.id && v.read(cx).root.as_deref() == Some(path));
        if open || self.root.as_deref() == Some(path) {
            return self.warn(format!("“{name}” is open. Close its session first"), cx);
        }
        let (detail, force) = removing;
        let (root, path, said) = (root.to_path_buf(), path.to_path_buf(), name.to_string());
        self.confirm(
            &format!("Remove the worktree {name}?"),
            &detail,
            "Remove",
            move |this, _, cx| {
                this.in_repo(
                    &root,
                    move |repo| repo.remove_tree(&path, force),
                    move |this, (), _, cx| this.say(format!("Removed {said}"), cx),
                    cx,
                );
            },
            window,
            cx,
        );
    }
}

fn look(root: &Path, trusted: bool, memory: &Mutex<Trees>) -> Result<RepoTrees, String> {
    let repo = Repo::discover_as(root, trusted).map_err(|e| e.to_string())?;
    let repo = repo.ok_or("there is no repository any more")?;
    let mut memory = memory.lock().unwrap_or_else(|e| e.into_inner());
    memory.look(&repo).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_squares_show_the_balance() {
        assert_eq!(squares(0, 0), None);
        assert_eq!(squares(9, 0), Some(5));
        assert_eq!(squares(0, 9), Some(0));
        assert_eq!(squares(1, 900), Some(1));
        assert_eq!(squares(900, 1), Some(4));
        assert_eq!(squares(50, 50), Some(3));
    }
}
