//! What is done to worktrees and repositories: adding, making, merging, removing.

use super::*;
use crate::frame::side::Section;
use hefest_git::GitError;
use hefest_sys::workplaces;

fn untrusted(root: &Path) -> String {
    let root = root.display();
    format!("Open {root} and trust it first: git could run programs its settings name")
}

impl Workspace {
    /// Whether a folder is a worktree one switches to: it was made beside a repository, or is the
    /// main one of a repository that is open here.
    pub fn is_tree(&self, folder: &Path) -> bool {
        if hefest_git::is_linked(folder) {
            return true;
        }
        let dir = folder.join(".git");
        let Some(dir) = dir
            .is_dir()
            .then(|| dunce::canonicalize(dir).ok())
            .flatten()
        else {
            return false;
        };
        let mut all = self.repos().filter_map(|(_, g)| g.repo.as_ref());
        all.any(|r| r.shared_dir() == dir)
    }

    /// Opens a folder. A worktree has a session, or a window, of its own. Any other folder or
    /// repository is open together with those that are here, and nobody has to switch.
    pub fn go_to_folder(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = dunce::canonicalize(&path).unwrap_or(path);
        if self.folders().contains(&path) {
            self.say("It is open here already".into(), cx);
            return self.show_section(Section::Files, window, cx);
        }
        let (own, view) = (!self.is_tree(&path), cx.weak_entity());
        let shelf = self.has_shelf();
        window.defer(cx, move |window, cx| {
            use crate::workspace::sessions;
            let there = sessions::find(cx, |w| w.root.as_ref() == Some(&path)).is_some();
            if own && !there {
                let _ = view.update(cx, |w, cx| w.add_folder(&path, window, cx));
            } else if shelf {
                sessions::open(path, |_, _, _| (), window, cx);
            } else {
                // It may be this window that shows it.
                cx.defer(move |cx| crate::open_path(path, cx));
            }
        });
    }

    pub fn tree_menu(&self, view: &Entity<BoardView>, path: &Path, cx: &App) -> Vec<Choice> {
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

    pub fn repo_menu(&self, root: &Path, own: bool) -> Vec<Choice> {
        let (open, gone) = (root.to_path_buf(), root.to_path_buf());
        let title = match self.root {
            Some(_) if !own => "Open it here, too",
            _ => "Open",
        };
        let mut menu = vec![Choice::new("folder", title, move |w, window, cx| {
            w.go_to_folder(open.clone(), window, cx);
        })];
        if own {
            return menu;
        }
        let there = root.to_path_buf();
        let alone = "Open in a new window";
        menu.push(Choice::new("window", alone, move |_, _, cx| {
            let there = there.clone();
            cx.defer(move |cx| crate::open_path(there, cx));
        }));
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

    pub fn add_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                    GitError::Untrusted => untrusted(&root),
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

    /// The same in several repositories at once, on a branch of one name. The first worktree is
    /// where it goes on, and the others are open with it, as are the folders in `more`. If one
    /// cannot be made, none is.
    pub fn in_new_trees(
        &mut self,
        roots: Vec<PathBuf>,
        more: Vec<PathBuf>,
        branch: String,
        free: bool,
        then: impl FnOnce(&mut Self, PathBuf, Vec<PathBuf>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let paths = self.paths.as_ref();
        let trusts = paths.map(|p| trust::file(&p.data_dir));
        let kept = paths.map(|p| workplaces::file(&p.data_dir));
        let roots: Vec<_> = roots
            .into_iter()
            .map(|r| (self.trusts.answer(&r), r))
            .collect();
        self.job(
            move || {
                let mut all = Vec::new();
                for (known, root) in &roots {
                    let known = known.or_else(|| trust::answer(trusts.as_ref()?, root));
                    let repo = Repo::discover_as(root, known == Some(true));
                    let repo = repo.map_err(|e| e.to_string())?;
                    let gone = || format!("{} is not there any more", root.display());
                    all.push((repo.ok_or_else(gone)?, root));
                }
                let mut branch = branch;
                // A name that is free in all of them.
                let mut free = free;
                while free {
                    let before = branch.clone();
                    for (repo, _) in &all {
                        branch = repo.free_branch(&branch).map_err(|e| e.to_string())?;
                    }
                    free = branch != before;
                }
                let mut made: Vec<(&Repo, hefest_git::TreeFor)> = Vec::new();
                let one = |repo: &Repo| {
                    let tree = repo.tree_for(&branch, |b| b == branch)?;
                    // One that was there keeps the answer it has, or is asked about.
                    if let Some(file) = trusts.as_ref().filter(|_| tree.begun) {
                        let kept = trust::keep(file, &tree.path, true);
                        kept.map_err(|e| GitError::Io(e.to_string()))?;
                    }
                    Ok(tree)
                };
                for (repo, root) in &all {
                    match one(repo) {
                        Ok(tree) => made.push((repo, tree)),
                        Err(e) => {
                            for (repo, tree) in made.iter().filter(|(_, t)| t.begun) {
                                let _ = repo.remove_tree(&tree.path, false);
                            }
                            return Err(match e {
                                GitError::Untrusted => untrusted(root),
                                e => format!("{}: {e}", root.display()),
                            });
                        }
                    }
                }
                let mut trees = made.into_iter().map(|(_, t)| t.path);
                let first = trees.next().ok_or("No repository is open")?;
                let others: Vec<PathBuf> = trees.chain(more).collect();
                if let Some(file) = kept
                    && workplaces::others(&file, &first).is_empty()
                {
                    let kept = workplaces::keep(&file, &first, &others);
                    kept.map_err(|e| e.to_string())?;
                }
                Ok((first, others))
            },
            move |this, out: Result<(PathBuf, Vec<PathBuf>), String>, window, cx| {
                match out {
                    Ok((first, others)) => then(this, first, others, window, cx),
                    Err(e) => this.warn(e, cx),
                }
                this.look_now(cx);
            },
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
        let open = crate::workspace::sessions::all(cx)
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
