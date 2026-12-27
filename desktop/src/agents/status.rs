//! What agents are doing: from what they report, or else from their screen.

use super::*;

impl Workspace {
    pub fn set_status(
        &mut self,
        id: u64,
        status: AgentStatus,
        detail: Option<String>,
        at: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(a) = self.agents.get(id) else {
            return;
        };
        let item = Item::Terminal(a.view.clone());
        let shown = self.is_shown(&item);
        let looking = window.is_window_active() && shown;
        let notify = self.config.agents.notify;
        let Some(a) = self.agents.get_mut(id) else {
            return;
        };
        if let Some(d) = detail {
            a.info.detail = d;
        }
        cx.notify();
        if a.info.status == status {
            return;
        }
        a.info.status = status;
        a.info.since = at;
        if status == AgentStatus::NeedsYou {
            // What it reports may be read before its question was looked for.
            let request = a.track.asks(&asks::look(true, cx));
            if a.info.request != request {
                a.info.request = request;
                a.asked = gpui::ScrollHandle::new();
            }
        }
        if status == AgentStatus::Idle
            && let Some(text) = a.pending.take()
        {
            // Its prompt is drawn just after it reports that it started.
            let (view, timer) = (a.view.clone(), cx.background_executor().timer(BUSY / 2));
            let sends = std::mem::take(&mut a.sends);
            cx.spawn(async move |this, cx| {
                timer.await;
                // Not with what somebody typed there meanwhile.
                let empty = view.read_with(cx, |v, _| v.prompt_is_empty());
                view.update(cx, |v, cx| v.add_line(&text, cx));
                if sends && empty {
                    let _ = this.update(cx, |this, cx| this.enter_later(vec![id], cx));
                }
            })
            .detach();
        }
        if !status.wants_you() {
            return;
        }
        a.info.seen = looking;
        if looking {
            return;
        }
        let what = match (status, a.info.detail.trim()) {
            (AgentStatus::NeedsYou, "") => "needs you".to_string(),
            (AgentStatus::NeedsYou, d) => format!("needs you: {d}"),
            _ => "finished".to_string(),
        };
        let (name, request) = (a.info.name.clone(), a.info.request.clone());
        // macOS only takes notifications from an app bundle.
        if !window.is_window_active() && notify && cx.app_path().is_ok() {
            let tag = format!("agent-{id}");
            cx.show_system_notification(asks::notification(tag, &name, &what, request.as_ref()));
        }
        // In front of the question itself it would only be in the way.
        if !shown {
            self.say(format!("“{name}” {what}"), cx);
        }
    }

    pub fn poll_agents(&mut self, cx: &mut Context<Self>) {
        if self.agents.poll.is_some() {
            return;
        }
        let window = self.window;
        self.agents.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let looked = window.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| this.look_at_agents(window, cx))
                });
                if !matches!(looked, Ok(Ok(()))) {
                    break;
                }
            }
        }));
    }

    /// What the boards show of the agents here.
    pub fn tell_board(&self, cx: &mut Context<Self>) {
        let one = |a: &Agent| Running {
            id: a.id,
            name: a.info.name.clone(),
            status: a.info.status,
            seen: a.info.seen,
            detail: match a.starts_later(cx) {
                true => LATER.to_string(),
                false => a.info.detail.clone(),
            },
            since: a.info.since,
            folder: a.info.folder.clone().unwrap_or_else(|| self.home()),
            session: a.info.session.clone(),
            live: a.info.live.clone(),
            also: None,
        };
        let all = self.agents.list.iter().map(one).collect();
        AllRunning::tell(cx.entity_id(), all, cx);
    }

    pub fn look_at_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<u64> = self.agents.list.iter().map(|a| a.id).collect();
        let asked = asks::look(false, cx);
        for a in &mut self.agents.list {
            let request = a.track.asks(&asked);
            if a.info.request != request {
                if request.is_none() && cx.app_path().is_ok() {
                    // Answered elsewhere: its buttons would do nothing.
                    let tag = format!("agent-{}", a.id);
                    cx.dismiss_system_notification(&tag).detach();
                }
                a.info.request = request;
                // Read from its start.
                a.asked = gpui::ScrollHandle::new();
                cx.notify();
            }
        }
        for id in ids {
            let Some(a) = self.agents.get_mut(id) else {
                continue;
            };
            let view = a.view.read(cx);
            // In tests no program runs, whatever its agent is said to do.
            let ended = view.ended() && !cfg!(test);
            let failed = view.terminal().and_then(|t| t.failed());
            let mut lost = None;
            if ended && a.info.status != AgentStatus::Exited {
                let name = a.info.name.clone();
                let again = match &failed {
                    Some(why) if a.track.stay_here() => {
                        // Better one that ends with Hefest than none.
                        lost = Some(format!("“{name}” ends when Hefest is closed: {why}"));
                        true
                    }
                    Some(why) => {
                        lost = Some(format!("“{name}”: {why}"));
                        false
                    }
                    None => a.track.try_again(&mut a.info),
                };
                if again {
                    self.begin_agent(id, cx);
                }
                if let Some(text) = lost {
                    self.warn(text, cx);
                }
                if again {
                    continue;
                }
            }
            let Some(a) = self.agents.get_mut(id) else {
                continue;
            };
            let news = a.track.look(&a.info, ended);
            if let Some(name) = a.track.name(&a.info).map(str::to_string) {
                if let Some(t) = a.view.read(cx).terminal() {
                    live::rename(t, &name);
                }
                a.info.name = name;
                cx.notify();
            }
            for change in news {
                self.agent_changed(id, change, window, cx);
            }
        }
        self.look_at_result(window, cx);
        self.know_specs(cx);
        // One of them ended, or began again.
        if self.team().len() != self.together.fitted {
            self.fit_result(window, cx);
        }
        self.tell_board(cx);
    }

    fn agent_changed(
        &mut self,
        id: u64,
        change: Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(a) = self.agents.get_mut(id)
            && change.session.is_some()
        {
            a.info.session = change.session;
        }
        self.set_status(id, change.status, change.detail, change.at, window, cx);
    }

    pub fn on_agent_terminal(
        &mut self,
        view: &Entity<TerminalView>,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(a) = self.agents.list.iter_mut().find(|a| a.view == *view) else {
            return;
        };
        let id = a.id;
        let change = match event {
            TerminalEvent::Output => a.track.output(&a.info),
            TerminalEvent::Bell => a.track.bell(&a.info),
            // Its last words may be unread, and say whether it had started.
            TerminalEvent::Closed => return self.look_at_agents(window, cx),
            TerminalEvent::Again => return self.restart_agent(id, window, cx),
            TerminalEvent::Begin => return self.begin_agent(id, cx),
            _ => None,
        };
        if let Some(change) = change {
            self.agent_changed(id, change, window, cx);
        }
    }

    /// The agent being looked at has nothing new to show any more.
    pub fn seen(&mut self, cx: &mut Context<Self>) {
        let Some(Item::Terminal(view)) = self.current().filter(|_| !self.behind) else {
            return;
        };
        let view = view.clone();
        if let Some(a) = self.agents.list.iter_mut().find(|a| a.view == view) {
            a.info.seen = true;
            if let Some(t) = view.read(cx).terminal() {
                t.claim();
            }
            self.agents.last = Some(a.id);
            cx.notify();
        }
    }

    pub fn show_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.agents.get(id).map(|a| a.view.clone()) {
            self.show(&Item::Terminal(view), window, cx);
        }
    }

    /// The agent that has waited longest, in any window or none: one that asks before one that
    /// is done. Without one, an agent that works.
    pub fn show_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tell_board(cx);
        let front = match self.current() {
            Some(Item::Terminal(v)) => self.agents.of(v).map(|a| a.id),
            _ => None,
        };
        let all = AllRunning::all(cx).into_iter();
        let all: Vec<Running> = all.filter(|a| Some(a.id) != front).collect();
        let asks = |a: &Running| a.status == AgentStatus::NeedsYou;
        let waits = |a: &&Running| asks(a) || a.status == AgentStatus::Done && !a.seen;
        let works = |a: &&Running| a.status == AgentStatus::Working && a.also.is_none();
        let next = all.iter().filter(waits).min_by_key(|a| (!asks(a), a.since));
        let next = next.or_else(|| all.iter().filter(works).min_by_key(|a| a.since));
        let Some(next) = next else {
            return self.say("No other agent is waiting for you".into(), cx);
        };
        let id = next.id;
        match &next.also {
            Some(saved) => self.go_to_agent(saved.clone(), window, cx),
            None if self.agents.get(id).is_some() => self.show_agent(id, window, cx),
            None => cx.defer(move |cx| crate::show_agent(id, cx)),
        }
    }
}
