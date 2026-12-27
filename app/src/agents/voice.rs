//! Talking to an agent with its own voice mode: the bar under its terminal presses the keys it
//! wants, and shows whether it hears. The program listens, not Hefest (`hefest_agents::voice`). Of
//! Claude Code's dictation Hefest makes a conversation (`hefest_agents::chat`).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, FontWeight, MouseButton, Task, Window, div, prelude::*, px};
use hefest_agents::chat::{self, Chat, Do, Phase, See};
use hefest_agents::voice::{self, Claude, Kind, Press, Seen};
use hefest_core::model::agent::program;
use hefest_core::{AgentStatus, Key, KeyCode, Mods};
use hefest_sys::speak::Speech;

use crate::agents::Agent;
use crate::base::platform::keys;
use crate::base::ui::{button, icon, icon_label, tip};
use crate::work::Workspace;
use crate::work::panes::Item;

/// How often a held key repeats.
const TICK: Duration = Duration::from_millis(40);
/// The screen is read once in so many ticks.
const LOOK: u32 = 4;
/// So long a program may take to show that it hears.
const PATIENCE: Duration = Duration::from_secs(4);
/// It may ask for the microphone first, and the user has to answer.
const TURN_ON: Duration = Duration::from_secs(60);
/// The mouse was held down so long: letting go ends it.
const HELD: Duration = Duration::from_millis(400);

pub struct Voice {
    pub agent: u64,
    pub kind: Kind,
    program: String,
    claude: Claude,
    /// Claude Code's settings.
    dir: Option<PathBuf>,
    /// Its voice mode is being turned on first.
    turning_on: bool,
    held: Option<Key>,
    pub seen: Seen,
    /// When it last changed.
    since: Instant,
    /// Since when it hears, and for how many seconds as they were last shown.
    hears: Option<Instant>,
    shown: u64,
    /// Answers that were on the screen before.
    before: Vec<(bool, String)>,
    /// What the user had typed there: more ends it, as letting go of the key would.
    typed: usize,
    ticks: u32,
    /// A conversation Hefest makes of its dictation.
    chat: Option<Chat>,
    /// The answer that is read aloud.
    speech: Option<Speech>,
    _tick: Task<()>,
}

/// Words that were dictated and not sent yet.
pub struct Said {
    agent: u64,
    /// What had been typed there by then: more, and the user goes on by hand.
    typed: usize,
}

impl Voice {
    /// What goes on, in a word.
    pub fn word(&self) -> &'static str {
        match (&self.seen, self.kind) {
            _ if self.turning_on => "Turning it on",
            _ if self.phase() == Some(Phase::Work) => "Thinking",
            _ if self.phase() == Some(Phase::Speak) => "Answering",
            _ if self.phase() == Some(Phase::Write) => "Writing",
            (Seen::Listening, Kind::Call) if self.chat.is_some() => "Listening",
            (Seen::Listening, Kind::Dictate) => "Listening",
            (Seen::Listening, Kind::Call) => "Voice chat",
            (Seen::Writing, _) => "Writing",
            _ => "Starting",
        }
    }

    fn phase(&self) -> Option<Phase> {
        self.chat.as_ref().map(|c| c.phase)
    }

    /// Whether the microphone is open.
    fn hears(&self) -> bool {
        let listens = self.phase().is_none_or(|p| p == Phase::Listen);
        listens && self.seen == Seen::Listening && !self.turning_on
    }

    pub fn image(&self) -> &'static str {
        match self.kind {
            Kind::Dictate => "mic",
            Kind::Call => "voice",
        }
    }

    /// Claude Code can be set to send what was said as soon as one is done.
    fn sends(&self) -> bool {
        self.program == "claude" && self.kind == Kind::Dictate && self.claude.tap
    }
}

fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Workspace {
    /// Begins or ends it with the agent in front, or the one last talked to.
    pub fn talk(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice.is_some() {
            return self.end_voice(cx);
        }
        let front = match self.current() {
            Some(crate::work::panes::Item::Terminal(v)) => self.agents.of(v).map(|a| a.id),
            _ => None,
        };
        let Some(id) = front.or_else(|| self.agents.addressee()) else {
            return self.warn("Start an agent first, then talk to it".into(), cx);
        };
        self.begin_voice(id, kind, window, cx);
    }

    pub fn begin_voice(
        &mut self,
        id: u64,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_voice(cx);
        self.said = None;
        let Some(a) = self.agents.get(id) else { return };
        let (name, program) = (a.info.name.clone(), a.info.program.clone());
        let view = a.view.clone();
        if !voice::kinds(&program).contains(&kind) {
            let what = match kind {
                Kind::Dictate => "take dictation",
                Kind::Call => "hold a conversation by voice",
            };
            return self.warn(format!("{name} cannot {what} by itself"), cx);
        }
        // Keys would answer what it asks.
        match a.info.status {
            AgentStatus::Exited => return self.warn(format!("{name} has ended"), cx),
            // The others may never report that they are there.
            AgentStatus::Starting if voice::shows(&program) => {
                return self.warn(format!("{name} is still starting"), cx);
            }
            _ if asks(a) => {
                self.show(&crate::work::panes::Item::Terminal(view), window, cx);
                return self.warn(format!("{name} asks you something. Answer that first"), cx);
            }
            _ => {}
        }
        let dir = voice::claude_dir();
        let claude = dir.as_deref().map(Claude::read).unwrap_or_default();
        let press = voice::start(&program, kind, &claude);
        let turning_on = program == "claude" && !claude.on;
        // Its command ends with Return, which would answer what comes up meanwhile.
        if matches!(press, Press::Line(_)) && !a.rests() {
            let says = "is at work. Its voice can be turned on once it is done";
            return self.warn(format!("{name} {says}"), cx);
        }
        // Two of them need an empty prompt: a command, and a tap that is no space.
        // And in a conversation all that is in it is sent.
        let bare = matches!(press, Press::Line(_)) || claude.tap || kind == Kind::Call;
        if program == "claude" && bare && !view.read(cx).prompt_is_empty() {
            self.show(&crate::work::panes::Item::Terminal(view), window, cx);
            let says =
                "Claude Code starts its voice from an empty prompt. Send or clear what is in it";
            return self.warn(says.into(), cx);
        }
        self.show(
            &crate::work::panes::Item::Terminal(view.clone()),
            window,
            cx,
        );
        let before = voice::answers(&view.read(cx).screen());
        let talks = program == "claude" && kind == Kind::Call;
        let chat = talks.then(|| self.see(id, false, cx)).flatten();
        let chat = chat.map(|s| Chat::new(&s));
        let held = view.update(cx, |v, cx| v.press(&press, cx));
        if matches!(press, Press::Line(_)) {
            self.enter_later(vec![id], cx);
        }
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let on = this.update(cx, |this, cx| this.voice_tick(Instant::now(), cx));
                if !matches!(on, Ok(true)) {
                    break;
                }
            }
        });
        let shows = voice::shows(&program);
        self.voice = Some(Voice {
            agent: id,
            kind,
            claude,
            dir,
            turning_on,
            held,
            seen: match shows {
                true => Seen::Starting,
                false => Seen::Listening,
            },
            hears: (!shows).then(Instant::now),
            shown: 0,
            program,
            since: Instant::now(),
            before,
            typed: view.read(cx).typed(),
            ticks: 0,
            chat,
            speech: None,
            _tick: tick,
        });
        cx.notify();
    }

    #[cfg(test)]
    pub fn pretend_voice(&mut self, agent: u64, kind: Kind, cx: &mut Context<Self>) {
        self.voice = Some(Voice {
            agent,
            kind,
            program: "claude".into(),
            claude: Claude::default(),
            dir: None,
            turning_on: false,
            held: None,
            seen: Seen::Listening,
            since: Instant::now(),
            hears: Some(Instant::now()),
            shown: 0,
            before: Vec::new(),
            typed: 0,
            ticks: 0,
            chat: None,
            speech: None,
            _tick: Task::ready(()),
        });
        cx.notify();
    }

    /// How things are with an agent one talks with.
    fn see(&self, id: u64, speaking: bool, cx: &gpui::App) -> Option<See> {
        let a = self.agents.get(id)?;
        let t = a.view.read(cx);
        let screen = t.screen();
        Some(See {
            now: Instant::now(),
            dictation: voice::dictation(&screen, t.cursor_row()),
            words: voice::spoken(&screen),
            prompt_empty: t.prompt_is_empty(),
            status: a.info.status,
            asks: asks(a),
            answers: a.answers().0,
            typed: t.typed(),
            speaking,
        })
    }

    /// The next step of a conversation. `false`: it is over.
    fn chat_tick(&mut self, now: Instant, cx: &mut Context<Self>) -> bool {
        let Some(v) = &mut self.voice else {
            return false;
        };
        let (id, speaking) = (v.agent, v.speech.as_mut().is_some_and(Speech::goes_on));
        let Some(see) = self.see(id, speaking, cx) else {
            return false;
        };
        let see = See { now, ..see };
        let Some((name, view, answer, rests)) = self.agents.get(id).map(|a| {
            let answer = chat::aloud(a.answers().1);
            (a.info.name.clone(), a.view.clone(), answer, a.rests())
        }) else {
            return false;
        };
        let speak = self.speak;
        let Some((v, talk)) = self.voice.as_mut().and_then(|v| {
            let talk = v.chat.as_mut()?.look(&see);
            Some((v, talk))
        }) else {
            return false;
        };
        if v.seen != see.dictation || talk != Do::Nothing {
            v.seen = see.dictation.clone();
            cx.notify();
        }
        if v.seen == Seen::Listening {
            v.hears.get_or_insert(now);
        }
        let mut aloud = None;
        match talk {
            Do::Nothing => {}
            Do::Listen => {
                (v.speech, v.hears, v.shown) = (None, None, 0);
                let press = voice::start(&v.program, v.kind, &v.claude);
                v.held = view.update(cx, |t, cx| t.press(&press, cx));
            }
            Do::Hush => {
                v.held = None;
                if v.claude.tap && see.dictation == Seen::Listening {
                    let press = voice::stop(&v.program, v.kind, &v.claude);
                    view.update(cx, |t, cx| t.press(&press, cx));
                }
            }
            // Else it stays in the prompt, for the user to send.
            Do::Send if !rests => {}
            Do::Send => view.update(cx, |t, cx| t.enter(cx)),
            Do::ReadAnswer => aloud = Some(answer),
            Do::TellThatItAsks => {
                aloud = Some("It asks you something. Answer on the screen.".into())
            }
            Do::End(why) => {
                self.end_voice(cx);
                if let Some(why) = why {
                    self.say(format!("{name} {why}"), cx);
                }
                return false;
            }
        }
        if let Some(text) = aloud.filter(|t| !t.is_empty()) {
            match speak(&text) {
                Ok(speech) => v.speech = Some(speech),
                Err(e) => self.warn(format!("Cannot read the answer aloud: {e}"), cx),
            }
        }
        true
    }

    /// Enough of that answer: it listens again.
    fn skip_answer(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.voice {
            v.speech = None;
        }
        cx.notify();
    }

    /// That was all.
    pub fn end_voice(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.voice.take() else { return };
        cx.notify();
        let agent = v.agent;
        let Some(a) = self.agents.get(agent).filter(|a| !asks(a)) else {
            return;
        };
        if v.turning_on || a.info.status == AgentStatus::Exited {
            return;
        }
        // Nothing is open any more: it works, or its answer is read.
        if matches!(v.phase(), Some(Phase::Work | Phase::Speak)) {
            return;
        }
        let heard = v.hears.is_some() && v.kind == Kind::Dictate && !v.sends();
        let typed = a.view.read(cx).typed();
        if let Some(chat) = &v.chat {
            // Letting go could send half a sentence. This throws it away. When the user types
            // it stops by itself, and the key would take what they typed.
            if v.seen == Seen::Listening && !chat.by_hand(typed) {
                let away = Press::Keys(vec![Key::new(KeyCode::Esc, Mods::NONE)]);
                a.view.clone().update(cx, |t, cx| t.press(&away, cx));
            }
            return;
        }
        let press = voice::stop(&v.program, v.kind, &v.claude);
        // A tap that comes too late would type, or start it again.
        if matches!(press, Press::Keys(_)) && voice::shows(&v.program) && v.seen != Seen::Listening
        {
            return;
        }
        let view = a.view.clone();
        let line = matches!(press, Press::Line(_));
        if line && !(a.rests() && view.read(cx).prompt_is_empty()) {
            let says = "Send or clear what is in its prompt first, then end the voice chat";
            self.voice = Some(v);
            return self.warn(says.into(), cx);
        }
        view.update(cx, |v, cx| v.press(&press, cx));
        if line {
            self.enter_later(vec![agent], cx);
        }
        self.said = heard.then_some(Said { agent, typed });
    }

    /// Sends what was dictated.
    fn send_said(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get(id).filter(|a| !asks(a)) else {
            return;
        };
        let view = a.view.clone();
        let writes = voice::shows(&a.info.program) && {
            let t = view.read(cx);
            voice::dictation(&t.screen(), t.cursor_row()) != Seen::No
        };
        if writes {
            return self.say("It still writes down what you said".into(), cx);
        }
        // At work it may ask something at any moment, and Return would say yes.
        if a.reports() && !a.rests() {
            return self.say(
                "It is at work. Press Return in its prompt yourself".into(),
                cx,
            );
        }
        self.said = None;
        view.update(cx, |v, cx| v.enter(cx));
        cx.notify();
    }

    /// Goes on holding the key, and looks whether the agent hears. `false`: it is over.
    pub fn voice_tick(&mut self, now: Instant, cx: &mut Context<Self>) -> bool {
        let Some(v) = &mut self.voice else {
            return false;
        };
        let agent = self.agents.get(v.agent);
        let gone = agent.is_none_or(|a| a.info.status == AgentStatus::Exited);
        let Some(a) = agent.filter(|_| !gone) else {
            self.voice = None;
            cx.notify();
            return false;
        };
        let (name, view) = (a.info.name.clone(), a.view.clone());
        // A question came up, or the user types: the key is let go.
        if v.kind == Kind::Dictate && (asks(a) || view.read(cx).typed() != v.typed) {
            self.voice = None;
            cx.notify();
            return false;
        }
        let talks = v.chat.is_some() && !v.turning_on;
        // A question came up: the key would answer it.
        if let Some(key) = v.held.filter(|_| !asks(a)) {
            view.update(cx, |t, cx| t.press(&Press::Keys(vec![key]), cx));
        }
        v.ticks += 1;
        let seconds = v
            .hears
            .map_or(0, |t| now.saturating_duration_since(t).as_secs());
        if seconds != v.shown {
            v.shown = seconds;
            cx.notify();
        }
        if !v.ticks.is_multiple_of(LOOK) || !voice::shows(&v.program) {
            return true;
        }
        if talks {
            return self.chat_tick(now, cx);
        }
        let waited = now.saturating_duration_since(v.since);
        let (screen, cursor) = {
            let t = view.read(cx);
            (t.screen(), t.cursor_row())
        };
        let answer = voice::newest(&v.before, &voice::answers(&screen));
        if v.turning_on {
            let on = v.dir.as_deref().map(Claude::read).filter(|c| c.on);
            if let Some(claude) = on {
                v.claude = claude;
                v.turning_on = false;
                v.since = now;
                v.before = voice::answers(&screen);
                let press = voice::start(&v.program, v.kind, &v.claude);
                v.held = view.update(cx, |t, cx| t.press(&press, cx));
                let (id, talks) = (v.agent, v.chat.is_some());
                // What it waited for the microphone does not count.
                let see = talks.then(|| self.see(id, false, cx)).flatten();
                if let (Some(v), Some(s)) = (&mut self.voice, see) {
                    v.chat = Some(Chat::new(&See { now, ..s }));
                }
                return true;
            }
            let why = answer.filter(|(on, _)| !on).map(|(_, why)| why);
            if why.is_none() && waited < TURN_ON {
                return true;
            }
            self.voice = None;
            let why = why.unwrap_or("Its answer is in the terminal".into());
            self.warn(format!("{name} did not turn its voice on. {why}"), cx);
            return false;
        }
        let seen = match v.kind {
            Kind::Dictate => voice::dictation(&screen, cursor),
            Kind::Call => match answer {
                Some((true, _)) => Seen::Listening,
                Some((false, why)) => Seen::Over(why),
                None => v.seen.clone(),
            },
        };
        let over = match &seen {
            Seen::Over(_) => true,
            // It stopped by itself, or never began.
            Seen::No => {
                waited
                    > if v.seen == Seen::Listening {
                        TICK * 20
                    } else {
                        PATIENCE
                    }
            }
            _ => false,
        };
        if over {
            let was = v.seen.clone();
            let heard = v.hears.is_some() && v.kind == Kind::Dictate && !v.sends();
            self.said = heard.then_some(Said {
                agent: v.agent,
                typed: v.typed,
            });
            self.voice = None;
            cx.notify();
            match seen {
                Seen::Over(why) => self.say(format!("{name}: {why}"), cx),
                _ if was == Seen::Starting => {
                    let says = "did not start to listen. If it says why, that is in its terminal";
                    self.warn(format!("{name} {says}"), cx);
                }
                _ => {}
            }
            return false;
        }
        if seen == Seen::Listening || (seen != Seen::No && seen != v.seen) {
            if seen != v.seen {
                cx.notify();
            }
            if seen == Seen::Listening {
                v.hears.get_or_insert(now);
            }
            v.seen = seen;
            v.since = now;
        }
        true
    }

    // ---- drawing -----------------------------------------------------------------------

    /// Under an agent's terminal, where one talks to it: what its program can do by voice, and
    /// while it listens, that it does. What it asks is in the same place (`draw_question`).
    pub fn draw_talk(
        &self,
        a: &Agent,
        width: f32,
        low: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        if a.info.status == AgentStatus::Exited || a.info.request.is_some() {
            return None;
        }
        let kinds = voice::kinds(&a.info.program);
        let bar = div()
            .debug_selector(|| format!("talk-{}", a.id))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(t.size.head))
            .px_2()
            .overflow_hidden()
            .border_t_1()
            .border_color(t.line);
        if a.info.status == AgentStatus::NeedsYou {
            // It asks where only its own keys answer.
            let bar = bar.bg(t.ask).border_color(t.ask_line);
            let text = "It asks you something. Answer it above";
            let text = div().min_w_0().truncate().child(text);
            let bar = bar.child(icon("asking", t.modified)).text_color(t.ask_text);
            return Some(bar.child(text).into_any_element());
        }
        if let Some(v) = self.voice.as_ref().filter(|v| v.agent == a.id) {
            return Some(self.draw_live(bar, v, width, cx));
        }
        let typed = a.view.read(cx).typed();
        let said = self.said.as_ref();
        if said.is_some_and(|s| s.agent == a.id && s.typed == typed) {
            let id = a.id;
            let send = button("send", "Send", true, t)
                .debug_selector(|| "voice-send".into())
                .child("↩")
                .on_click(cx.listener(move |this, _, _, cx| this.send_said(id, cx)));
            let about = div().flex_1().min_w_0().truncate().text_color(t.dim);
            let bar = bar
                .child(send)
                .child(self.talk_button(a.id, Kind::Dictate, width, cx));
            let bar = bar.child(about.child("Check it, then send"));
            return Some(bar.into_any_element());
        }
        if kinds.is_empty() || low {
            return None;
        }
        let buttons = kinds.iter().map(|k| self.talk_button(a.id, *k, width, cx));
        let buttons: Vec<_> = buttons.collect();
        Some(bar.children(buttons).into_any_element())
    }

    /// Begins it. Held down: talk, and let go. Clicked: talk, and click what is there then.
    fn talk_button(&self, id: u64, kind: Kind, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let (key, image, name, shortcut, help) = match kind {
            Kind::Dictate => (
                "voice",
                "mic",
                "Dictate",
                "⌥⌘V",
                "Speak, and your words go into its prompt",
            ),
            Kind::Call => (
                "call",
                "voice",
                "Voice chat",
                "⌥⌘B",
                "Talk with it. It answers aloud",
            ),
        };
        let named = if width > 260. { name } else { "" };
        icon_label(key, image, named, t)
            .when(named.is_empty(), |d| d.pr(px(1.)))
            .debug_selector(move || format!("{key}-{id}"))
            .when(width > 420., |d| {
                let shortcut = div().text_color(t.faint).child(keys(shortcut));
                d.child(shortcut.text_size(px(t.size.small)))
            })
            .tooltip(tip(help, shortcut, t))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.talk_from = Some(Instant::now());
                    this.begin_voice(id, kind, window, cx);
                }),
            )
            .into_any_element()
    }

    /// While it goes on. What ends it is where it was begun.
    fn draw_live(
        &self,
        bar: gpui::Div,
        v: &Voice,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let hears = v.hears();
        let phase = v.phase();
        let (image, name, help, shortcut) = match v.kind {
            Kind::Call if phase.is_some() => ("stop", "End", "End the voice chat", "⌥⌘B"),
            _ if !hears => ("close", "Cancel", "Do not listen", ""),
            Kind::Dictate if v.sends() => ("up", "Send", "Done. It sends what you said", "⌥⌘V"),
            Kind::Dictate => ("check", "Done", "Your words stay in its prompt", "⌥⌘V"),
            Kind::Call => ("stop", "End", "End the voice chat", "⌥⌘B"),
        };
        let about = match v.kind {
            _ if v.turning_on => "It may ask to use the microphone",
            _ if phase == Some(Phase::Work) => "It reads its answer aloud, then listens again",
            _ if phase == Some(Phase::Speak) => "Then it listens again",
            _ if phase == Some(Phase::Write) => "It sends what you said",
            _ if !hears => "Speak when it says that it listens",
            _ if phase.is_some() => "Just talk. A pause sends it",
            // Of the others only their own screen knows.
            _ if !voice::shows(&v.program) => "Its terminal shows what it hears",
            Kind::Dictate => "Your words go into its prompt",
            Kind::Call => "Just talk. It answers aloud",
        };
        let color = if hears { t.ember } else { t.dim };
        bar.bg(t.ember.opacity(if hears { 0.1 } else { 0. }))
            .when(hears, |d| d.border_color(t.ember.opacity(0.4)))
            .child(
                icon_label("voice-stop", image, name, t)
                    .debug_selector(|| "voice-stop".into())
                    .bg(t.plate)
                    .tooltip(tip(help, shortcut, t))
                    .on_click(cx.listener(|this, _, _, cx| this.end_voice(cx))),
            )
            .when(phase == Some(Phase::Speak), |d| {
                d.child(
                    icon_label("voice-skip", "right", "Skip", t)
                        .debug_selector(|| "voice-skip".into())
                        .tooltip(tip("Stop reading, and listen", "", t))
                        .on_click(cx.listener(|this, _, _, cx| this.skip_answer(cx))),
                )
            })
            .child(icon(v.image(), color).ml_1())
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(v.word()),
            )
            .when(hears, |d| {
                let time = div().flex_none().text_color(t.dim).child(clock(v.shown));
                d.child(time)
            })
            .when(width > 420., |d| {
                let text = div().flex_1().min_w_0().truncate().text_color(t.dim);
                d.child(text.child(about))
            })
            .into_any_element()
    }

    /// In the title bar while an agent that is not in view listens.
    pub fn voice_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let v = self.voice.as_ref()?;
        let a = self.agents.get(v.agent)?;
        if self.is_shown(&Item::Terminal(a.view.clone())) {
            return None;
        }
        let id = v.agent;
        let name = program(&a.info.program).map_or(a.info.name.as_str(), |p| p.title);
        Some(
            button("top-voice", "", false, t)
                .debug_selector(|| "top-voice".into())
                .h(px(t.size.bar_button))
                .pl(px(7.))
                .border_color(t.ember.opacity(0.5))
                .bg(t.ember.opacity(0.1))
                .child(icon(v.image(), t.ember))
                .child(format!("{name}: {}", v.word().to_lowercase()))
                .tooltip(tip("Go to it", "", t))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_agent(id, window, cx);
                })),
        )
    }

    /// The mouse button is up again.
    pub fn let_go(&mut self, cx: &mut Context<Self>) {
        let held = self.talk_from.take().is_some_and(|at| at.elapsed() > HELD);
        let dictates = |v: &Voice| v.kind == Kind::Dictate && !v.turning_on;
        if held && self.voice.as_ref().is_some_and(dictates) {
            self.end_voice(cx);
        }
    }
}

fn asks(a: &Agent) -> bool {
    // One whose tests fail needs you, too, but its screen asks nothing.
    a.info.status == AgentStatus::NeedsYou && !a.over() || a.info.request.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_counts_minutes() {
        assert_eq!(
            [0, 9, 75, 600].map(clock),
            ["0:00", "0:09", "1:15", "10:00"]
        );
    }
}
