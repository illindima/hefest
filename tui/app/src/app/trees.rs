//! The worktrees view: which repositories it shows, looking at them while it is seen, and
//! making, merging and removing worktrees.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hefest_core::model::git::{RepoTrees, TreeState};
use hefest_core::{AgentStatus, DiffTarget, PaneId, PaneKind};
use hefest_git::{GitError, Repo, Trees};
use hefest_sys::files::expand_home;
use hefest_sys::{repos, trust};
use hefest_tui_state::{Action, Choice, Choose, StatusLevel, TreeCommand};
use hefest_tui_view::{DiffContent, PaneMsg, RepoView};

use super::App;
use super::git::GitReply;
use crate::services::AppMsg;

/// How often the worktrees are looked at while they are seen.
const LOOK: Duration = Duration::from_millis(2500);

#[derive(Debug)]
pub enum TreesReply {
    /// The repositories there are to show.
    Repos(Vec<PathBuf>),
    Looked {
        root: PathBuf,
        trees: Result<RepoTrees, String>,
        took: Duration,
    },
    /// A worktree was made; the agent to start in it.
    Made {
        path: PathBuf,
        agent: Option<String>,
        /// What to type for the user once it listens.
        ask: Option<String>,
    },
    /// The same for an agent that asked for it, and waits to hear of it.
    Begun {
        path: PathBuf,
        agent: String,
        ask: Option<String>,
        taken: hefest_agents::control::Taken,
    },
    Done(Result<String, String>),
}

#[derive(Debug)]
struct Known {
    view: RepoView,
    busy: bool,
    /// Looking at it takes long, so until then it is only done if somebody asks.
    rests: Option<Instant>,
    memory: Arc<Mutex<Trees>>,
}

#[derive(Debug, Default)]
pub struct TreesState {
    known: Vec<Known>,
    /// The list of repositories (none in tests that do not set it).
    file: Option<PathBuf>,
    pub next_look: Option<Instant>,
}

impl App {
    /// Keeps the list of repositories in `path`. Before a folder is opened.
    pub fn set_repos_file(&mut self, path: PathBuf) {
        self.trees.file = Some(path);
    }

    fn tree_panes(&self) -> Vec<PaneId> {
        let panes = self.state.panes.iter();
        let ours = panes.filter(|(_, k)| **k == PaneKind::Worktrees);
        ours.map(|(id, _)| *id).collect()
    }

    /// Runs `job` off the UI thread.
    fn trees_job(&self, job: impl FnOnce() -> TreesReply + Send + 'static) {
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(AppMsg::Trees(job()));
        });
    }

    /// The open repository joins those that are shown.
    pub(super) fn remember_repo(&self) {
        let (Some(repo), Some(file)) = (self.git.repo.clone(), self.trees.file.clone()) else {
            return;
        };
        tokio::task::spawn_blocking(move || {
            let kept = repo.main_tree().map(|root| repos::add(&file, &root));
            if let Ok(Err(e)) = kept {
                tracing::warn!("repositories: {e}");
            }
        });
    }

    /// Looks at all worktrees if a pane shows them, and says when to do so again.
    pub(super) fn look_at_trees(&mut self) {
        for known in &mut self.trees.known {
            known.rests = None;
        }
        self.look_at_trees_again();
    }

    pub(super) fn look_at_trees_again(&mut self) {
        self.trees.next_look = None;
        let panes = self.tree_panes();
        if panes.is_empty() {
            return;
        }
        self.trees.next_look = Some(Instant::now() + LOOK);
        let shown = self.state.tab().root.leaves();
        if !panes.iter().any(|id| shown.contains(id)) {
            return;
        }
        let own: Vec<_> = self
            .git
            .iter()
            .filter_map(|(_, g)| g.repo.clone())
            .collect();
        let file = self.trees.file.clone();
        self.trees_job(move || {
            let mut all = file.map(|f| repos::all(&f)).unwrap_or_default();
            // Those that are open are always there, and first.
            for root in own.iter().rev().filter_map(|r| r.main_tree().ok()) {
                all.retain(|p| *p != root);
                all.insert(0, root);
            }
            TreesReply::Repos(all)
        });
    }

    /// Whether the user trusts a repository, as told here or before.
    fn trusts(&self, root: &Path) -> bool {
        let file = self.trust_file.as_ref();
        let said = self.trusts.answer(root);
        said.or_else(|| trust::answer(file?, root)) == Some(true)
    }

    pub(super) fn show_trees(&mut self) {
        let views = self.trees.known.iter().map(|k| k.view.clone()).collect();
        let repos = Arc::new(views);
        let here: Vec<PathBuf> = self.folders().cloned().collect();
        for id in self.tree_panes() {
            let (repos, here) = (Arc::clone(&repos), here.clone());
            self.send_to(id, PaneMsg::Trees { repos, here });
        }
    }

    /// Returns whether anything on the screen changed.
    pub(super) fn on_trees(&mut self, reply: TreesReply) -> bool {
        match reply {
            TreesReply::Repos(roots) => {
                let before = self.trees.known.iter().map(|k| &k.view.root);
                let same = before.eq(roots.iter());
                let mut old = std::mem::take(&mut self.trees.known);
                for root in roots {
                    let known = old.iter().position(|k| k.view.root == root);
                    self.trees.known.push(match known {
                        Some(i) => old.swap_remove(i),
                        None => Known {
                            view: RepoView { root, trees: None },
                            busy: false,
                            rests: None,
                            memory: Arc::default(),
                        },
                    });
                }
                for i in 0..self.trees.known.len() {
                    // A large one that is still being read does not pile up.
                    let known = &mut self.trees.known[i];
                    if known.busy || known.rests.is_some_and(|t| t > Instant::now()) {
                        continue;
                    }
                    known.busy = true;
                    let (root, memory) = (known.view.root.clone(), known.memory.clone());
                    let trusted = self.trusts(&root);
                    self.trees_job(move || {
                        let start = Instant::now();
                        let trees = Trees::look_at(&root, trusted, &memory);
                        let took = start.elapsed();
                        TreesReply::Looked { root, trees, took }
                    });
                }
                if !same {
                    self.show_trees();
                }
                !same
            }
            TreesReply::Looked { root, trees, took } => {
                let mut known = self.trees.known.iter_mut();
                let Some(known) = known.find(|k| k.view.root == root) else {
                    return false;
                };
                known.busy = false;
                known.rests = Some(Instant::now() + hefest_git::rest(took));
                if known.view.trees.as_ref() == Some(&trees) {
                    return false;
                }
                let old = known.view.trees.replace(trees.clone());
                let was = old.and_then(Result::ok).unwrap_or_default().trees;
                let now = trees.unwrap_or_default().trees;
                let changed: Vec<PathBuf> = now
                    .into_iter()
                    .filter(|t| !was.contains(t))
                    .map(|t| t.tree.path)
                    .collect();
                self.show_trees();
                self.refresh_tree_diffs(&changed);
                true
            }
            TreesReply::Made { path, agent, ask } => {
                self.look_at_trees();
                match agent {
                    Some(program) => self.agent_with(program, path, ask),
                    None => {
                        self.set_status(format!("Made {}", path.display()), StatusLevel::Info);
                    }
                }
                true
            }
            TreesReply::Begun {
                path,
                agent,
                ask,
                taken,
            } => {
                self.look_at_trees();
                self.session_begun(path, agent, ask, taken);
                true
            }
            TreesReply::Done(result) => {
                self.look_at_trees();
                self.refresh_git();
                match result {
                    Ok(said) => self.set_status(said, StatusLevel::Info),
                    Err(e) => self.set_status(e, StatusLevel::Error),
                }
                true
            }
        }
    }

    fn tree(&self, path: &Path) -> Option<(RepoTrees, TreeState)> {
        let known = self.trees.known.iter();
        let mut repos = known.filter_map(|k| k.view.trees.as_ref()?.as_ref().ok());
        repos.find_map(|r| {
            let tree = r.trees.iter().find(|t| t.tree.path == path)?;
            Some((r.clone(), tree.clone()))
        })
    }

    /// Works in a repository, which has to be trusted: git runs its hooks when it checks out
    /// or merges.
    pub(super) fn in_repo(
        &mut self,
        root: PathBuf,
        work: impl FnOnce(&Repo) -> Result<TreesReply, GitError> + Send + 'static,
    ) {
        let trusted = self.trusts(&root);
        self.trees_job(move || {
            let done = || {
                let repo = Repo::discover_as(&root, trusted).map_err(|e| e.to_string())?;
                let repo = repo.ok_or("The repository is not there any more")?;
                work(&repo).map_err(|e| match e {
                    GitError::Untrusted => format!(
                        "Open {} and trust it first: git could run programs its settings name",
                        root.display()
                    ),
                    e => e.to_string(),
                })
            };
            done().unwrap_or_else(|e| TreesReply::Done(Err(e)))
        });
    }

    /// The programs of the agents there are, and what they are called.
    pub(super) fn agent_programs(&self) -> Vec<(String, String)> {
        let all = self.state.config.agents.choices().into_iter();
        all.map(|(name, known)| {
            let title = known.map_or(name.clone(), |p| p.full.to_string());
            (name, title)
        })
        .collect()
    }

    fn choose_agent(&mut self, title: String, action: impl Fn(Option<String>) -> Action) {
        let mut items: Vec<Choice> = self
            .agent_programs()
            .into_iter()
            .map(|(name, title)| Choice {
                title,
                detail: "starts there".into(),
                action: action(Some(name)),
            })
            .collect();
        let none = action(None);
        if none != Action::CloseChoose {
            items.push(Choice {
                title: "No agent".into(),
                detail: "only the worktree".into(),
                action: none,
            });
        }
        self.dispatch(Action::Choose(Choose::new(title, items)));
    }

    pub(super) fn confirm(&mut self, title: String, about: String, yes: &str, action: Action) {
        let choice = |title: &str, action| Choice {
            title: title.into(),
            detail: String::new(),
            action,
        };
        // First the one that a key pressed by accident may take.
        let items = vec![choice("Cancel", Action::CloseChoose), choice(yes, action)];
        let mut choose = Choose::new(title, items).careful();
        choose.about = vec![about, String::new()];
        self.dispatch(Action::Choose(choose));
    }

    /// The branch for a new worktree was typed: who works there?
    pub(super) fn new_tree(&mut self, root: PathBuf, branch: String) {
        self.choose_agent(format!("Who works on {branch}?"), move |agent| {
            Action::Tree(TreeCommand::New {
                root: root.clone(),
                branch: branch.clone(),
                agent,
            })
        });
    }

    pub(super) fn add_repo(&mut self, text: &str) {
        let Some(file) = self.trees.file.clone() else {
            return;
        };
        let path = self.index.root().join(expand_home(text));
        self.trees_job(move || {
            let added = || {
                // Only looked at: nothing it says is run.
                let repo = Repo::discover_as(&path, false).map_err(|e| e.to_string())?;
                let shown = path.display();
                let repo = repo.ok_or(format!("{shown} is not in a git repository"))?;
                let root = repo.main_tree().map_err(|e| e.to_string())?;
                repos::add(&file, &root).map_err(|e| e.to_string())?;
                Ok(format!("Added {}", root.display()))
            };
            TreesReply::Done(added())
        });
    }

    pub(super) fn tree_command(&mut self, command: TreeCommand) {
        match command {
            TreeCommand::AskAgent(folder) => {
                self.choose_agent("Start an agent there".into(), move |agent| match agent {
                    Some(program) => Action::AgentIn {
                        program,
                        folder: folder.clone(),
                    },
                    None => Action::CloseChoose,
                });
            }
            TreeCommand::AskMerge(root, path) => self.ask_merge(root, path),
            TreeCommand::AskRemove(root, path) => self.ask_remove(root, path),
            TreeCommand::DropRepo(root) => {
                let Some(file) = self.trees.file.clone() else {
                    return;
                };
                self.trees_job(move || {
                    let gone = repos::remove(&file, &root).map_err(|e| e.to_string());
                    let said = format!(
                        "{} is not shown any more, unless it is open",
                        root.display()
                    );
                    TreesReply::Done(gone.map(|()| said))
                });
            }
            TreeCommand::New {
                root,
                branch,
                agent,
            } => {
                self.set_status(
                    format!("Making a worktree for {branch}…"),
                    StatusLevel::Info,
                );
                let trusts = self.trust_file.clone();
                self.in_repo(root, move |repo| {
                    let path = repo.add_tree(&branch)?;
                    // The same repository, by the same authors: git would have refused.
                    if let Some(file) = trusts {
                        let kept = trust::keep(&file, &path, true);
                        kept.map_err(|e| GitError::Io(e.to_string()))?;
                    }
                    Ok(TreesReply::Made {
                        path,
                        agent,
                        ask: None,
                    })
                });
            }
            TreeCommand::Merge { root, path } => self.in_repo(root, move |repo| {
                Ok(TreesReply::Done(Ok(repo.merge_tree(&path)?)))
            }),
            TreeCommand::Remove { root, path, force } => self.in_repo(root, move |repo| {
                repo.remove_tree(&path, force)?;
                let said = format!("Removed {}", path.display());
                Ok(TreesReply::Done(Ok(said)))
            }),
        }
    }

    fn ask_merge(&mut self, root: PathBuf, path: PathBuf) {
        let Some((repo, s)) = self.tree(&path) else {
            return;
        };
        let (Some(base), Some(branch)) = (repo.base, s.tree.branch.clone()) else {
            return self.set_status("It is on no branch", StatusLevel::Info);
        };
        if base == branch || s.ahead == 0 {
            let text = format!("{branch} has no commits that {base} does not have");
            return self.set_status(text, StatusLevel::Info);
        }
        let commits = if s.ahead == 1 { "commit" } else { "commits" };
        self.confirm(
            format!("Merge {branch} into {base}?"),
            format!(
                "{} {commits}. If there are conflicts, nothing changes.",
                s.ahead
            ),
            "Merge",
            Action::Tree(TreeCommand::Merge { root, path }),
        );
    }

    fn ask_remove(&mut self, root: PathBuf, path: PathBuf) {
        let Some((repo, s)) = self.tree(&path) else {
            return;
        };
        if s.main {
            let text = "This is the repository itself, not a worktree of it";
            return self.set_status(text, StatusLevel::Info);
        }
        let here = self.index.root();
        let works = self.state.agents.values().find(|a| {
            a.status != AgentStatus::Exited
                && a.folder.as_deref().unwrap_or(here).starts_with(&path)
        });
        if let Some(a) = works {
            let text = format!("{} works there: close it first", a.name);
            return self.set_status(text, StatusLevel::Warn);
        }
        let mut others = self.state.background.iter();
        if let Some(b) = others.find(|b| b.folder.starts_with(&path)) {
            let text = format!("{} works there in the background: stop it first", b.name);
            return self.set_status(text, StatusLevel::Warn);
        }
        if self.folders().any(|f| f.starts_with(&path)) {
            let text = "It is open here: open another folder first";
            return self.set_status(text, StatusLevel::Warn);
        }
        let (about, force) = s.removing(repo.base.as_deref());
        self.confirm(
            format!("Remove the worktree {}?", s.name()),
            about,
            "Remove",
            Action::Tree(TreeCommand::Remove { root, path, force }),
        );
    }

    // ---- diffs -------------------------------------------------------------------------

    /// All a worktree changed. It need not be of the repository that is open.
    pub(super) fn show_tree_diff(&mut self, pane: PaneId, folder: PathBuf) {
        let (tx, id) = (self.msg_tx.clone(), self.git.id());
        tokio::task::spawn_blocking(move || {
            // Looking is all this does, for which nobody has to be trusted.
            let found = Repo::discover_as(&folder, false).map(|r| r.map(|r| r.tree_diff()));
            let content = match found {
                Ok(Some(Ok(d))) if d.files.is_empty() => {
                    DiffContent::Error(format!("{}: nothing has changed", d.title))
                }
                Ok(Some(Ok(d))) => DiffContent::Tree {
                    folder,
                    title: d.title,
                    files: hefest_editor::review::ReviewFile::of_commit(d.files),
                },
                Ok(Some(Err(e))) | Err(e) => DiffContent::Error(e.to_string()),
                Ok(None) => DiffContent::Error("The worktree is not there any more".into()),
            };
            let _ = tx.send(AppMsg::Git(id, GitReply::Diff { pane, content }));
        });
    }

    fn refresh_tree_diffs(&mut self, changed: &[PathBuf]) {
        let all: Vec<_> = self.git.iter().flat_map(|(_, g)| g.diffs()).collect();
        for (pane, target) in all {
            if let DiffTarget::Tree(folder) = target
                && changed.contains(&folder)
                && self.state.panes.contains_key(&pane)
            {
                self.show_tree_diff(pane, folder);
            }
        }
    }
}
