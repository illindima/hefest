//! Starting agents, going to them, and ending them.

use super::*;

impl Workspace {
    pub fn new_agent(&mut self, program: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.put_away(cx);
        self.tried("NewClaude");
        self.agents.program = program.into();
        self.start_new_agent(program, None, window, cx);
    }

    pub fn start_new_agent(
        &mut self,
        program: &str,
        pending: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_agent_with(program, pending, None, window, cx);
    }

    /// In another worktree or repository.
    pub fn start_agent_in(
        &mut self,
        program: &str,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_agent_on(program, folder, None, window, cx);
    }

    /// Starts one, and types `ask` for it, which the user reads and sends.
    pub fn start_agent_on(
        &mut self,
        program: &str,
        folder: PathBuf,
        ask: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_apart(&folder, window, cx) {
            let program = program.to_string();
            let start = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                w.agents.program.clone_from(&program);
                w.start_new_agent(&program, ask, window, cx);
            };
            return crate::workspace::sessions::open(folder, start, window, cx);
        }
        // Another repository: its files are open here, too, while an agent works on them.
        let own = self.index.places().of(&folder).is_some();
        if self.root.is_some() && !own && folder.join(".git").exists() {
            self.add_folder(&folder, window, cx);
        }
        self.agents.program = program.into();
        let folder = Some(folder).filter(|f| self.root.as_ref() != Some(f));
        self.start_agent_with(program, ask, folder, window, cx);
    }

    /// In another folder, but in a pane of this session.
    pub fn start_agent_here(
        &mut self,
        program: &str,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agents.program = program.into();
        self.start_agent_with(program, None, Some(folder), window, cx);
    }

    fn start_agent_with(
        &mut self,
        program: &str,
        pending: Option<String>,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.agent_pane();
        self.start_in_pane(program, pending, folder, pane, window, cx);
    }

    pub fn start_agent_at(
        &mut self,
        program: &str,
        pane: hefest_core::PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_in_pane(program, None, None, pane, window, cx);
    }

    fn start_in_pane(
        &mut self,
        program: &str,
        pending: Option<String>,
        folder: Option<PathBuf>,
        pane: hefest_core::PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = AgentSaved {
            program: program.into(),
            name: format!("{program} 1"),
            folder,
            ..AgentSaved::default()
        };
        let before = self.agents.last;
        self.open_agent(saved, pane, pending, window, cx);
        if self.agents.last != before
            && let Some(a) = self.agents.last.and_then(|id| self.agents.get(id))
        {
            let view = a.view.clone();
            let mut others = self.agents.list.iter().rev().filter(|b| b.id != a.id);
            let near = others.find(|b| b.view.read(cx).was_shown());
            let near = near.map(|b| b.view.clone());
            view.update(cx, |v, cx| {
                if let Some(near) = near {
                    v.sized_like(near.read(cx));
                }
                v.start_soon(cx);
            });
        }
    }

    /// Opens an agent, continuing its conversation if it has one.
    pub fn open_agent(
        &mut self,
        saved: AgentSaved,
        pane: hefest_core::PaneId,
        pending: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new = saved.session.is_none() && saved.live.is_none();
        let kiro = saved.program == "kiro";
        let mut info = AgentInfo::restored(saved);
        // One that is gone would keep the agent from starting at all.
        info.folder = info.folder.filter(|f| f.is_dir());
        let folder = info.folder.clone().unwrap_or_else(|| self.home());
        if new && names::stand_in(&info.program, &info.name) {
            let others = self.agents.list.iter().map(|a| &a.info);
            info.name = names::first(&info.program, &folder, others);
        }
        let mut track = Track::default();
        if self.agents.host.find(&mut info, &mut track).is_none() {
            info.since = now();
            if let Err(e) = start::program(&info.program, &self.config.agents) {
                self.drop_if_empty(pane, window, cx);
                self.warn(e, cx);
                return;
            }
        }
        let spawn = Spawn {
            name: info.name.clone(),
            program: PathBuf::new(),
            args: Vec::new(),
            cwd: folder,
            env: Vec::new(),
        };
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let view = self.add_terminal(spawn, pane, window, cx);
        view.update(cx, |v, _| v.wait());
        self.agents.last = Some(id);
        self.agents.list.push(Agent {
            id,
            info,
            view,
            track,
            asked: gpui::ScrollHandle::new(),
            asked_id: Default::default(),
            pending,
            sends: false,
            open: false,
        });
        self.poll_agents(cx);
        self.tell_board(cx);
        self.fit_result(window, cx);
        if kiro {
            self.ask_about_kiro(window, cx);
        }
        cx.notify();
    }

    /// Shows an agent that runs in the background, or continues a past conversation. One that
    /// is in a window already is gone to.
    pub fn go_to_agent(&mut self, saved: AgentSaved, window: &mut Window, cx: &mut Context<Self>) {
        self.tell_board(cx);
        let open = AllRunning::all(cx).into_iter().find(|a| {
            let talks = saved.session.is_some() && a.session == saved.session;
            a.also.is_none()
                && a.status != AgentStatus::Exited
                && (talks || saved.live.is_some() && a.live == saved.live)
        });
        match open.map(|a| a.id) {
            Some(id) if self.agents.get(id).is_some() => self.show_agent(id, window, cx),
            Some(id) => cx.defer(move |cx| crate::show_agent(id, cx)),
            None => {
                let mut saved = saved;
                // As sessions name theirs: through a link it would never be the same.
                let real = saved
                    .folder
                    .as_ref()
                    .and_then(|f| dunce::canonicalize(f).ok());
                saved.folder = real.or(saved.folder);
                let apart = saved.folder.clone();
                let apart = apart.filter(|f| f.is_dir() && self.is_apart(f, window, cx));
                if let Some(folder) = apart {
                    let show = move |w: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        w.go_to_agent(saved, window, cx);
                    };
                    return crate::workspace::sessions::open(folder, show, window, cx);
                }
                saved.folder = saved.folder.filter(|f| self.root.as_ref() != Some(f));
                let pane = self.agent_pane();
                self.open_agent(saved, pane, None, window, cx);
            }
        }
    }

    /// Its terminal is shown: finds the agent if it is running, or starts it.
    pub fn begin_agent(&mut self, id: u64, cx: &mut Context<Self>) {
        let home = self.home();
        let Some(a) = self.agents.get(id) else {
            return;
        };
        // The project's brain is of the folder it works in.
        let root = a.info.folder.as_ref().or(self.root.as_ref());
        let brain = root.and_then(|r| self.brain_dirs_of(r));
        let brain = brain.filter(|_| self.config.brain.mcp);
        let folder = a.info.folder.clone().unwrap_or(home);
        // One in the main folder works in the others too, if the user trusts them.
        let main = self.root.as_ref() == Some(&folder);
        let more = self.folders().into_iter().skip(1);
        let more: Vec<PathBuf> = more.filter(|f| main && self.trusts.yes(f)).collect();
        let with = With {
            id,
            folder: &folder,
            more: &more,
            config: &self.config.agents,
            brain: brain.as_ref(),
        };
        let host = self.agents.host.clone();
        let Some(a) = self.agents.list.iter_mut().find(|a| a.id == id) else {
            return;
        };
        let begun = host.begin(&mut a.info, &mut a.track, with);
        a.view.update(cx, |v, cx| match begun {
            Ok(b) => v.begin(b.spawn, b.open, cx),
            Err(e) => v.fail(e, cx),
        });
        self.tell_board(cx);
        cx.notify();
    }

    /// The tab of an agent is closed. That ends it, unless another window shows it too.
    pub fn end_agent(&mut self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        let Some(a) = self.agents.of(view) else {
            return;
        };
        // One that runs but was not looked at here has no terminal yet.
        let unseen = view.read(cx).terminal().is_none() && a.track.joined();
        match a.info.live.clone().filter(|_| unseen) {
            Some(live) => self.stop_agent(live, None, cx),
            None => view.update(cx, |v, _| v.close()),
        }
    }

    /// Closes an agent's tab and lets it go on.
    pub fn leave_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get(id) else {
            return;
        };
        if !a.stays() {
            return self.say("This agent cannot go on without its tab".into(), cx);
        }
        let (view, name) = (a.view.clone(), a.info.name.clone());
        // It is not this window's any more when the tab goes.
        self.agents.forget(&view);
        self.remove(&Item::Terminal(view), window, cx);
        self.say(format!("“{name}” goes on in the background"), cx);
        others::look(cx).detach();
    }

    /// Ends an agent that runs without a window. `name`: say so.
    pub fn stop_agent(&mut self, live: String, name: Option<String>, cx: &mut Context<Self>) {
        let Some(keepers) = self.agents.host.keepers.clone() else {
            return;
        };
        self.job(
            move || keepers.stop(&live),
            move |this, ended, _, cx| {
                match (ended, name) {
                    (Ok(()), Some(name)) => this.say(format!("“{name}” has ended"), cx),
                    (Err(e), Some(name)) => this.warn(format!("Cannot stop “{name}”: {e}"), cx),
                    _ => {}
                }
                others::look(cx).detach();
            },
            cx,
        );
    }

    /// Some got another name, here, in another window or in the terminal version.
    pub fn agents_renamed(&mut self, names: &[(String, String)], cx: &mut Context<Self>) {
        for a in &mut self.agents.list {
            let new = names.iter().find(|n| a.info.live.as_ref() == Some(&n.0));
            if let Some((_, name)) = new {
                a.info.name.clone_from(name);
                cx.notify();
            }
        }
    }

    /// Starts an agent again after its program ended. It continues its conversation, unless
    /// it ended within seconds (a conversation that cannot be continued): then it is new.
    pub fn restart_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get_mut(id) else {
            return;
        };
        a.track.again(&mut a.info);
        let view = a.view.clone();
        self.set_status(
            id,
            AgentStatus::Starting,
            Some(String::new()),
            now(),
            window,
            cx,
        );
        self.begin_agent(id, cx);
        self.show(&Item::Terminal(view), window, cx);
    }
}
