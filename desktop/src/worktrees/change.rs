//! What is done to worktrees and repositories: adding, making, merging, removing.

use super::*;

impl Workspace {
    /// Opens a worktree or a repository: beside this one, or in a window of its own.
    pub fn go_to_folder(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match self.has_shelf() {
            true => crate::workspace::sessions::open(path, |_, _, _| (), window, cx),
            false => cx.defer(move |cx| crate::open_path(path, cx)),
        }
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
