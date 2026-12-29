//! The board as it is drawn: a card for each worktree.

use super::*;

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
    pub busy: bool,
    /// Until then it is only looked at if somebody asks.
    pub rests: Option<Instant>,
    pub memory: Arc<Mutex<Trees>>,
}

pub struct BoardView {
    pub repos: Vec<Shown>,
    /// The folder of the window it is in.
    /// The folders that are open in this window, and the repositories they are in.
    pub here: Vec<PathBuf>,
    pub own: Vec<PathBuf>,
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
    pub fn set_repos(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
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
                    rests: None,
                    memory: Arc::default(),
                },
            });
        }
        cx.notify();
    }

    /// Returns the worktrees that are not as they were.
    pub fn looked(
        &mut self,
        root: &Path,
        trees: Result<RepoTrees, String>,
        took: Duration,
        cx: &mut Context<Self>,
    ) -> Vec<PathBuf> {
        let Some(repo) = self.repos.iter_mut().find(|r| r.root == root) else {
            return Vec::new();
        };
        repo.busy = false;
        repo.rests = Some(Instant::now() + hefest_git::rest(took));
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

    pub fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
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
                            .child(crate::panes::welcome::tilde(&repo.root)),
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

    pub fn draw_card(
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
pub fn width(d: gpui::Div, room: f32) -> gpui::Div {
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
pub fn squares(added: u32, removed: u32) -> Option<u32> {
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
