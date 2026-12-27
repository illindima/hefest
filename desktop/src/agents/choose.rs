//! Choosing an agent, a program to start, or a conversation to go on with.

use super::*;

impl Workspace {
    /// The programs that can be started: name in the settings, icon, title.
    pub fn programs(&self) -> Vec<(String, &'static str, String)> {
        let all = self.config.agents.choices().into_iter();
        all.map(|(name, known)| {
            let title = known.map_or(name.clone(), |p| p.title.to_string());
            (name.clone(), program_icon(&name), title)
        })
        .collect()
    }

    /// Every agent that can be started.
    pub fn agent_choices(&self) -> Vec<Choice> {
        let all = self.programs().into_iter();
        all.map(|(name, image, title)| {
            Choice::new(image, title, move |w, window, cx| {
                w.new_agent(&name, window, cx);
            })
        })
        .collect()
    }

    pub fn pick_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choices = Source::Choices(self.agent_choices());
        self.open_picker("Start an agent", choices, window, cx);
    }

    pub fn rename_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.agents.get(id).map(|a| a.info.name.clone()) else {
            return;
        };
        self.ask_text(
            "Name",
            &name,
            0..name.len(),
            "",
            move |this, name, _, cx| {
                let history = this.agents.host.history.clone();
                if let Some(a) = this.agents.get_mut(id) {
                    if let Some(t) = a.view.read(cx).terminal() {
                        live::rename(t, &name);
                    }
                    if let Some((file, session)) = history.zip(a.info.session.as_ref()) {
                        history::rename(&file, session, &name);
                    }
                    a.info.name = name;
                    cx.notify();
                }
            },
            window,
            cx,
        );
    }

    pub fn agent_menu(&self, id: u64) -> Vec<Choice> {
        let Some(a) = self.agents.get(id) else {
            return vec![];
        };
        let item = Item::Terminal(a.view.clone());
        let mut menu = vec![
            Choice::new("edit", "Rename…", move |w, window, cx| {
                w.rename_agent(id, window, cx);
            }),
            Choice::new("refresh", "Start again", move |w, window, cx| {
                w.restart_agent(id, window, cx);
            }),
            Choice::new("close", "Close", move |w, window, cx| {
                w.close_items(vec![item.clone()], window, cx);
            }),
        ];
        if a.stays() {
            menu.insert(2, Self::leaving(id));
        }
        menu
    }

    pub fn leaving(id: u64) -> Choice {
        Choice::new("minus", "Leave in the background", move |w, window, cx| {
            w.leave_agent(id, window, cx);
        })
    }

    pub fn continue_past(&mut self, p: &Past, window: &mut Window, cx: &mut Context<Self>) {
        if p.folder.is_dir() {
            return self.go_to_agent(p.saved(), window, cx);
        }
        self.warn(
            format!("It was in {}, which is gone", p.folder.display()),
            cx,
        );
    }

    /// Searches the conversations of all folders, to continue one.
    pub fn pick_past(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = now();
        let one = |p: Past| {
            let place = place_of(&p);
            let words = format!("{} {place} {} {}", p.first, p.program, p.folder.display());
            Choice::new(program_icon(&p.program), p.title.clone(), {
                let p = p.clone();
                move |w, window, cx| w.continue_past(&p, window, cx)
            })
            .detail(place)
            .hint(ago(p.last, now))
            .help(p.first)
            .words(&words)
        };
        let all: Vec<Choice> = others::past(cx).into_iter().map(one).collect();
        if all.is_empty() {
            let text = "No past conversations yet. Those you have with agents from now on are kept";
            return self.say(text.into(), cx);
        }
        let from = Source::Choices(all);
        self.open_picker("Continue a conversation", from, window, cx);
    }

    fn rename_past(&mut self, p: &Past, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(file), session) = (self.agents.host.history.clone(), p.session.clone()) else {
            return;
        };
        self.ask_text(
            "Name",
            &p.title,
            0..p.title.len(),
            "",
            move |_, name, _, cx| {
                history::rename(&file, &session, &name);
                others::look(cx).detach();
            },
            window,
            cx,
        );
    }

    pub fn past_menu(&self, p: &Past) -> Vec<Choice> {
        let (one, other, third) = (p.clone(), p.clone(), p.session.clone());
        vec![
            Choice::new("play", "Continue", move |w, window, cx| {
                w.continue_past(&one, window, cx);
            }),
            Choice::new("edit", "Rename…", move |w, window, cx| {
                w.rename_past(&other, window, cx);
            }),
            Choice::new("close", "Take off the list", move |w, _, cx| {
                if let Some(file) = &w.agents.host.history {
                    history::remove(file, &third);
                    others::look(cx).detach();
                }
            }),
        ]
    }

    pub fn background_menu(&self, b: &Background) -> Vec<Choice> {
        let (saved, live, name) = (b.saved(), b.id.clone(), b.name.clone());
        vec![
            Choice::new("right", "Show", move |w, window, cx| {
                w.go_to_agent(saved.clone(), window, cx);
            }),
            Choice::new("close", "Stop…", move |w, window, cx| {
                let (live, said) = (live.clone(), name.clone());
                w.confirm(
                    &format!("Stop “{name}”?"),
                    "Its program ends. The conversation can be continued.",
                    "Stop",
                    move |w, _, cx| w.stop_agent(live, Some(said), cx),
                    window,
                    cx,
                );
            }),
        ]
    }
}
