//! Sending agents code, words and keys.

use super::*;

impl Workspace {
    /// Sends the selection (or the file and line) to the agent last used, starting Claude
    /// Code if there is none. It lands in the prompt, ready to add a question to.
    pub fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = match self.current() {
            Some(Item::Terminal(v)) if self.agents.of(v).is_none() => v.read(cx).selected(),
            Some(Item::Diff(d)) => match &d.read(cx).target {
                hefest_core::DiffTarget::File { path, .. }
                | hefest_core::DiffTarget::Conflicts(path) => {
                    Some(format!("@{} ", self.mention_of_diff(d.read(cx), path)))
                }
                hefest_core::DiffTarget::Commit(oid) => Some(format!("commit {oid} ")),
                hefest_core::DiffTarget::Tree(folder) => Some(format!("@{} ", folder.display())),
            },
            _ => self.reference(cx),
        };
        match text {
            Some(text) => self.send_text(text, window, cx),
            None => self.say(
                "Select text in an editor or terminal to send it to an agent".into(),
                cx,
            ),
        }
    }

    /// `@path#L1-9`, which Claude Code reads itself.
    pub fn reference(&self, cx: &App) -> Option<String> {
        let e = self.editor()?.read(cx);
        let path = e.path()?;
        let rel = self.index.places().mention(path);
        let (from, to) = e.selected_lines();
        Some(if from == to {
            format!("@{rel}#L{} ", from + 1)
        } else {
            format!("@{rel}#L{}-{} ", from + 1, to + 1)
        })
    }

    pub fn send_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.agents.addressee().and_then(|id| self.agents.get(id));
        let Some(a) = to else {
            self.start_new_agent("claude", Some(text), window, cx);
            return;
        };
        let view = a.view.clone();
        view.update(cx, |v, cx| v.paste_text(&text, cx));
        self.show(&Item::Terminal(view), window, cx);
    }

    /// Types into an agent's prompt without going there.
    pub fn add_to_prompt(&mut self, id: u64, text: &str, cx: &mut Context<Self>) {
        self.type_to(id, text, cx);
        if let Some(name) = self.agents.get(id).map(|a| a.info.name.clone()) {
            self.say(format!("Added to the prompt of “{name}”"), cx);
        }
    }

    /// Presses Return there in a moment: text and Return that arrive together are taken for a
    /// paste. Only for those still at rest by then, as it would say yes to a question.
    pub fn enter_later(&self, ids: Vec<u64>, cx: &mut Context<Self>) {
        let (window, timer) = (self.window, cx.background_executor().timer(ENTER));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    // What was reported since the last look.
                    this.look_at_agents(window, cx);
                    for id in ids {
                        if let Some(a) = this.agents.get(id).filter(|a| a.rests()) {
                            a.view.clone().update(cx, |v, cx| v.enter(cx));
                        }
                    }
                })
            });
        })
        .detach();
    }

    /// The same without a word about it.
    pub fn type_to(&mut self, id: u64, text: &str, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get_mut(id) else {
            return;
        };
        if a.info.status == AgentStatus::Starting {
            let pending = a.pending.get_or_insert_default();
            pending.push_str(text);
            pending.push('\n');
        } else {
            let view = a.view.clone();
            view.update(cx, |v, cx| v.add_line(text, cx));
        }
    }

    /// The agent that changed this file: a comment on it is for that one.
    pub fn author_of(&self, rel: &str) -> Option<u64> {
        let all = self.agents.all();
        let team: Vec<&Agent> = all.filter(|a| !a.gone()).collect();
        let own: Vec<&[(String, usize, usize)]> = team.iter().map(|a| a.files()).collect();
        let all = hefest_agents::together::authors(&self.home(), rel, &own);
        all.last().map(|i| team[*i].id)
    }
}
