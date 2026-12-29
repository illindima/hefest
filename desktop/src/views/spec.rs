//! A spec as a page to read and to answer: its questions with their answers one click away, words
//! to mark and say something about, and, once it is built, what shows that each point works. What
//! you say is gathered here and sent at once; what a spec is, is in `hefest_core::model::spec`.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, Hsla, KeyDownEvent, MouseButton, Pixels, Point as At, ScrollHandle,
    SharedString, Subscription, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};
use hefest_agents::specs::{Comment, Notes};
use hefest_core::model::spec::{self, Ask, Point, Said, Spec};
use hefest_preview::markdown::Block;

use crate::base::input::{Input, InputEvent, field};
use crate::base::sizes::EDGE;
use crate::base::theme::Theme;
use crate::base::ui::{button, empty, icon, icon_button, icon_label, popup, tip, tool_button};
use crate::views::markdown::{Doc, Marking, Marks, Reads, draw_sized};
use crate::views::preview::Beside;
use crate::views::result::{number, still};

/// Lines longer than this are hard to read.
const LINE: f32 = 680.;
/// Comments stand beside the text where there is so much room.
const ROOMY: f32 = 800.;
const CARD: f32 = 220.;
/// What marks a point stands in front of its text.
const FRONT: f32 = 30.;

// ---- the page ----------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
enum What {
    Text,
    Point(usize),
}

/// A part of the page that is drawn, marked and commented as one.
struct Piece {
    what: What,
    /// Stands above it.
    heading: Option<String>,
    source: String,
    /// As one reads it.
    plain: String,
    doc: Arc<Doc>,
}

/// A spec, laid out.
#[derive(Default)]
pub struct Page {
    pub text: String,
    pub spec: Spec,
    pieces: Vec<Piece>,
}

fn plain(blocks: &[Block], out: &mut String) {
    for block in blocks {
        match block {
            Block::Heading { text, .. } | Block::Text(text) => {
                out.push_str(&text.text);
                out.push('\n');
            }
            Block::Quote { blocks, .. } => plain(blocks, out),
            Block::List { items, .. } => items.iter().for_each(|i| plain(&i.blocks, out)),
            _ => {}
        }
    }
}

impl Page {
    /// Takes a while.
    pub fn new(text: String) -> Page {
        let spec = Spec::parse(&text);
        let mut pieces = Vec::new();
        let mut add = |what, heading: Option<&str>, source: &str| {
            let doc = Doc::new(source);
            let mut words = String::new();
            for (_, block) in &doc.blocks {
                plain(std::slice::from_ref(block), &mut words);
            }
            pieces.push(Piece {
                what,
                heading: heading.map(str::to_string),
                source: source.to_string(),
                plain: words.trim().to_string(),
                doc: Arc::new(doc),
            });
        };
        if !spec.about.is_empty() {
            add(What::Text, None, &spec.about);
        }
        let mut n = 0;
        for part in &spec.parts {
            let mut heading = Some(part.heading.as_str());
            if !part.text.is_empty() || part.points.is_empty() {
                add(What::Text, heading.take(), &part.text);
            }
            for p in &part.points {
                add(What::Point(n), heading.take(), &p.text);
                n += 1;
            }
        }
        Page { text, spec, pieces }
    }

    fn holding(&self, words: &str) -> Option<usize> {
        let has = |p: &Piece| !words.is_empty() && p.plain.contains(words);
        self.pieces.iter().position(has)
    }

    /// It is not only planned: something was built for it.
    pub fn built(&self) -> bool {
        let any = |p: &Point| p.test.is_some() || !p.code.is_empty();
        self.spec.points().iter().any(any)
    }
}

// ---- what the workspace knows of it --------------------------------------------------------

/// How well a point is shown to work.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Mark {
    /// Nobody can say yet.
    #[default]
    Open,
    Proven,
    Seen,
    /// Files were changed after the user saw it.
    SeenBefore,
    Unshown,
    /// Its test was not run yet, or not since files were changed.
    Waits {
        old: bool,
    },
    Runs,
    /// The line that says most, and the end of the output.
    Failed(String, String),
}

#[derive(Clone, PartialEq, Default)]
pub struct Known {
    /// For each point.
    pub marks: Vec<Mark>,
    /// The program of the agent that gets what is sent.
    pub who: Option<String>,
    /// Agents whose work may change it, and those that work on something else.
    pub at_work: usize,
    pub others: usize,
    /// Those of the first that wait for a yes.
    pub asking: usize,
    /// The one that writes it is among them.
    pub own: bool,
    /// The test that runs, of how many.
    pub running: Option<(usize, usize)>,
    /// Its tests wait for those of another spec.
    pub queued: bool,
    /// Commands that nobody has allowed yet.
    pub unread: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Do {
    Build,
    /// Answers and comments, for the spec to be changed.
    Send,
    SendBack,
    Accept,
    Test,
    Stop,
}

impl Do {
    /// In a word, for the line of shortcuts.
    pub fn name(self) -> &'static str {
        match self {
            Do::Build => "Build it",
            Do::Send => "Send",
            Do::SendBack => "Send back",
            Do::Accept => "Accept",
            Do::Test => "Run its tests",
            Do::Stop => "Stop",
        }
    }
}

pub enum SpecEvent {
    /// What was said about it has changed.
    Noted,
    Do(Do),
    /// Somebody else is to look at what was built.
    Review(At<Pixels>),
    /// What was changed for this point.
    Changes(usize),
    AskNow(Said),
    /// By voice, about these words.
    Dictate(String),
    Text,
    Link(String),
}

// ---- the view ----------------------------------------------------------------------------

/// Something is being written about words of the page.
struct Saying {
    about: String,
    /// The comment that is changed by it.
    of: Option<usize>,
    input: Entity<Input>,
    at: At<Pixels>,
    _events: Subscription,
}

struct Answering {
    question: String,
    input: Entity<Input>,
    _events: Subscription,
}

pub struct SpecView {
    /// From the root of the worktree.
    pub rel: String,
    pub page: Page,
    error: Option<SharedString>,
    pub notes: Notes,
    /// What the pieces said when the user last answered.
    read: Option<HashSet<String>>,
    pub known: Known,
    pub picked: Option<usize>,
    marked: Option<Marking>,
    /// The mouse went down on words.
    fresh: bool,
    saying: Option<Saying>,
    answering: Option<Answering>,
    /// Points whose test's output is shown.
    whole: HashSet<usize>,
    width: f32,
    scroll: ScrollHandle,
    focus: FocusHandle,
    theme: Theme,
}

impl EventEmitter<SpecEvent> for SpecView {}

impl Focusable for SpecView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// `Two questions`
fn many(n: usize, one: &str, more: &str) -> String {
    let mut text = format!("{} {}", number(n), if n == 1 { one } else { more });
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

impl SpecView {
    pub fn new(rel: String, notes: Notes, theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            rel,
            page: Page::default(),
            error: None,
            notes: Notes::default(),
            read: None,
            known: Known::default(),
            picked: None,
            marked: None,
            fresh: false,
            saying: None,
            answering: None,
            whole: HashSet::new(),
            width: 0.,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            theme,
        };
        view.know_notes(notes);
        view
    }

    fn know_notes(&mut self, notes: Notes) {
        let of = |text: &String| {
            let spec = Spec::parse(text);
            let mut all = HashSet::from([spec.about]);
            for part in spec.parts {
                all.insert(part.text);
                all.extend(part.points.into_iter().map(|p| p.text));
            }
            all
        };
        self.read = notes.read.as_ref().map(of);
        self.notes = notes;
    }

    /// Another spec in the same pane.
    /// What the user said about it before, read from its file.
    pub fn take_notes(&mut self, notes: Notes, cx: &mut Context<Self>) {
        self.know_notes(notes);
        cx.notify();
    }

    /// Its title, or how its file is called.
    pub fn name(&self) -> String {
        match self.page.spec.title.clone() {
            title if title.is_empty() => {
                let file = self.rel.rsplit('/').next().unwrap_or(&self.rel);
                file.trim_end_matches(".md").into()
            }
            title => title,
        }
    }

    /// How far it is, for its tab: what waits for the user comes before what goes on.
    pub fn sign(&self) -> (&'static str, Hsla) {
        let t = self.theme;
        let marks = &self.known.marks;
        let shown = |m: &Mark| matches!(m, Mark::Proven | Mark::Seen);
        let failed = |m: &Mark| matches!(m, Mark::Failed(..));
        match self.page.built() {
            _ if self.known.at_work > 0 || self.known.running.is_some() => ("doing", t.ember),
            true if marks.iter().any(failed) => ("error", t.removed),
            true if !marks.is_empty() && marks.iter().all(shown) => ("done", t.added),
            false if self.open_asks() > 0 => ("asking", t.ask_text),
            _ => ("file-text", t.dim),
        }
    }

    pub fn show(&mut self, page: Result<Page, String>, cx: &mut Context<Self>) {
        match page {
            Ok(page) => {
                self.error = None;
                let points = page.spec.points().len();
                self.picked = self.picked.filter(|p| *p < points);
                self.whole.retain(|p| *p < points);
                if self.page.text != page.text && self.saying.is_none() {
                    self.marked = None;
                }
                // Its question may be answered in the text by now.
                let asks = |q: &str| page.spec.asks().any(|a| a.question == q);
                self.answering.take_if(|a| !asks(&a.question));
                self.page = page;
            }
            Err(e) => self.error = Some(e.into()),
        }
        cx.notify();
    }

    pub fn know(&mut self, known: Known, cx: &mut Context<Self>) {
        if self.known != known {
            self.known = known;
            cx.notify();
        }
    }

    pub fn set_theme(&mut self, t: Theme, cx: &mut Context<Self>) {
        self.theme = t;
        let inputs = self.saying.iter().map(|s| &s.input);
        for i in inputs.chain(self.answering.iter().map(|a| &a.input)) {
            i.update(cx, |i, _| i.theme = t);
        }
        cx.notify();
    }

    // ---- what the user says --------------------------------------------------------------

    /// Answers that were given and still have a question.
    pub fn answers(&self) -> Vec<(String, String)> {
        let given = |a: &Ask| {
            Some((
                a.question.clone(),
                self.notes.answers.get(&a.question)?.clone(),
            ))
        };
        self.page.spec.asks().filter_map(given).collect()
    }

    /// Questions without an answer.
    pub fn open_asks(&self) -> usize {
        let open = |a: &&Ask| !self.notes.answers.contains_key(&a.question);
        self.page.spec.asks().filter(open).count()
    }

    pub fn said(&self) -> Vec<Said> {
        let one = |c: &Comment| Said {
            about: c.about.clone(),
            text: c.text.clone(),
        };
        self.notes.comments.iter().map(one).collect()
    }

    /// It is with the agent now: what comes next is new.
    pub fn sent(&mut self, cx: &mut Context<Self>) {
        self.notes.answers.clear();
        self.notes.comments.clear();
        let mut notes = std::mem::take(&mut self.notes);
        notes.read = Some(self.page.text.clone());
        self.know_notes(notes);
        self.noted(cx);
    }

    fn noted(&mut self, cx: &mut Context<Self>) {
        cx.emit(SpecEvent::Noted);
        cx.notify();
    }

    fn answer(&mut self, question: &str, answer: &str, cx: &mut Context<Self>) {
        let answer = answer.trim().to_string();
        self.answering = None;
        if !answer.is_empty() {
            self.notes.answers.insert(question.to_string(), answer);
            self.noted(cx);
        }
        cx.notify();
    }

    fn write_answer(&mut self, question: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| Input::new("Your answer", false, self.theme, cx));
        let events = cx.subscribe_in(&input, window, |this, input, e, window, cx| match e {
            InputEvent::Enter => {
                let text = input.read(cx).text().to_string();
                if let Some(a) = this.answering.take() {
                    this.answer(&a.question, &text, cx);
                }
                window.focus(&this.focus, cx);
            }
            InputEvent::Escape => {
                this.answering = None;
                window.focus(&this.focus, cx);
                cx.notify();
            }
            InputEvent::Changed => cx.notify(),
        });
        window.focus(&input.focus_handle(cx), cx);
        self.answering = Some(Answering {
            question: question.to_string(),
            input,
            _events: events,
        });
        cx.notify();
    }

    /// Asks for a comment: about what is marked, else about the point that is picked, else about
    /// all of it.
    pub fn comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saying.is_some() {
            return;
        }
        let marked = self.marked.clone().filter(|m| !m.words.trim().is_empty());
        let (about, at) = match (marked, self.picked) {
            (Some(m), _) => (m.words, m.at),
            (None, Some(n)) => {
                let piece = self.pieces().find(|(_, p)| p.what == What::Point(n));
                let row = piece.as_ref().map(|(i, _)| *i);
                let words = piece.map(|(_, p)| p.plain.clone()).unwrap_or_default();
                (words, self.below(row))
            }
            (None, None) => (String::new(), self.below(None)),
        };
        self.say(about, "", None, at, window, cx);
    }

    fn pieces(&self) -> impl Iterator<Item = (usize, &Piece)> {
        self.page.pieces.iter().enumerate()
    }

    /// The lower edge of a piece, else of the title.
    fn below(&self, piece: Option<usize>) -> At<Pixels> {
        let row = piece.map_or(0, |i| i + 1);
        let area = self.scroll.bounds();
        let of = self.scroll.bounds_for_item(row).unwrap_or(area);
        let y =
            (of.bottom() + self.scroll.offset().y).clamp(area.top(), area.bottom().max(area.top()));
        point(area.left() + px(self.edge() + FRONT), y)
    }

    fn say(
        &mut self,
        about: String,
        text: &str,
        of: Option<usize>,
        at: At<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let input = cx.new(|cx| {
            let ask = match about.is_empty() {
                true => "What should be different on this page?",
                false => "What should be different?",
            };
            let mut i = Input::new(ask, true, theme, cx).larger(1.);
            i.sends = true;
            i.set(text, cx);
            i.select(text.len()..text.len());
            i
        });
        let events = cx.subscribe_in(&input, window, |this, _, e, window, cx| match e {
            InputEvent::Enter => {
                this.keep_said(cx);
                window.focus(&this.focus, cx);
            }
            InputEvent::Escape => {
                this.saying = None;
                this.marked = None;
                window.focus(&this.focus, cx);
                cx.notify();
            }
            InputEvent::Changed => cx.notify(),
        });
        window.focus(&input.focus_handle(cx), cx);
        self.saying = Some(Saying {
            about,
            of,
            input,
            at,
            _events: events,
        });
        cx.notify();
    }

    /// What is written becomes a comment. Nothing written: none.
    fn keep_said(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.saying.take() else { return };
        self.marked = None;
        let text = s.input.read(cx).text().trim().to_string();
        cx.notify();
        if text.is_empty() {
            return;
        }
        match s.of.and_then(|i| self.notes.comments.get_mut(i)) {
            Some(old) => old.text = text,
            None => self.notes.comments.push(Comment {
                about: s.about,
                text,
            }),
        }
        self.noted(cx);
    }

    fn ask_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.saying.take() else { return };
        self.marked = None;
        window.focus(&self.focus, cx);
        let text = s.input.read(cx).text().trim().to_string();
        if !text.is_empty() {
            if let Some(i) = s.of.filter(|i| *i < self.notes.comments.len()) {
                self.notes.comments.remove(i);
                self.noted(cx);
            }
            cx.emit(SpecEvent::AskNow(Said {
                about: s.about,
                text,
            }));
        }
        cx.notify();
    }

    fn agree(&mut self, about: &str, text: &str, cx: &mut Context<Self>) {
        let all = &mut self.notes.comments;
        match all.iter().position(|c| c.about == about && c.text == text) {
            Some(i) => drop(all.remove(i)),
            None => all.push(Comment {
                about: about.into(),
                text: text.into(),
            }),
        }
        self.noted(cx);
    }

    fn saw(&mut self, n: usize, cx: &mut Context<Self>) {
        if let Some(p) = self.page.spec.points().get(n) {
            let now = hefest_sys::now();
            self.notes.seen.insert(p.text.clone(), now);
            self.noted(cx);
        }
    }

    // ---- what to do next -----------------------------------------------------------------

    /// What is to be put right, whoever says so.
    pub fn is_lacking(&self) -> bool {
        let lacks = |m: &Mark| matches!(m, Mark::Failed(..) | Mark::Unshown | Mark::SeenBefore);
        self.known.marks.iter().any(lacks) || !self.notes.comments.is_empty()
    }

    /// The button that comes first, and the others.
    pub fn choices(&self) -> (Option<Do>, Vec<Do>) {
        let (answers, comments) = (self.answers().len(), self.notes.comments.len());
        if self.page.text.is_empty() {
            return (None, vec![]);
        }
        if !self.page.built() {
            return match (answers, comments) {
                (_, 1..) => (Some(Do::Send), vec![Do::Build]),
                (0, 0) if self.known.own => (None, vec![]),
                (1.., 0) => (Some(Do::Build), vec![Do::Send]),
                _ => (Some(Do::Build), vec![]),
            };
        }
        if self.known.running.is_some() || self.known.queued {
            return (None, vec![Do::Stop]);
        }
        let waits = |m: &Mark| matches!(m, Mark::Waits { .. });
        if self.known.marks.iter().any(waits) && self.known.at_work == 0 && comments == 0 {
            return (Some(Do::Test), vec![Do::Accept]);
        }
        match self.is_lacking() || answers > 0 {
            true => (Some(Do::SendBack), vec![Do::Accept]),
            false => (Some(Do::Accept), vec![]),
        }
    }

    pub fn label(&self, what: Do) -> String {
        let (answers, comments) = (self.answers().len(), self.notes.comments.len());
        match what {
            Do::Build => "Build it".into(),
            Do::Send => match (answers, comments) {
                (0, 1) => "Send 1 comment".into(),
                (0, n) => format!("Send {n} comments"),
                (1, 0) => "Send 1 answer".into(),
                (n, 0) => format!("Send {n} answers"),
                _ => "Send answers and comments".into(),
            },
            Do::SendBack => "Send back".into(),
            Do::Accept => "Accept…".into(),
            Do::Test if self.known.unread > 0 => "Run its tests…".into(),
            Do::Test => "Run its tests".into(),
            Do::Stop => "Stop".into(),
        }
    }

    fn who(&self) -> String {
        self.known.who.clone().unwrap_or("the agent".into())
    }

    /// The line at the bottom, and whether the green mark is explained by it.
    fn status(&self) -> (String, bool) {
        let who = self.who();
        if self.page.built() {
            if let Some((n, of)) = self.known.running {
                return (format!("Test {n} of {of} runs…"), false);
            }
            if self.known.queued {
                return ("Its tests run after those of another spec.".into(), false);
            }
            let marks = &self.known.marks;
            let shown = |m: &&Mark| matches!(m, Mark::Proven | Mark::Seen);
            let shown = marks.iter().filter(shown).count();
            let waits = |m: &Mark| matches!(m, Mark::Waits { .. });
            let of = number(marks.len());
            let text = match shown {
                _ if self.known.at_work > 0 => return (self.at_work(), false),
                n if n == marks.len() => "Every point is shown to work.".into(),
                _ if marks.iter().any(waits) => "Not all of its tests have run yet.".into(),
                0 => format!("None of {of} is shown to work."),
                1 => format!("One of {of} is shown to work."),
                n => {
                    let n = many(n, "", "");
                    format!("{} of {of} are shown to work.", n.trim())
                }
            };
            // Half of what another agent is writing can break this, too.
            let failed = marks.iter().any(|m| matches!(m, Mark::Failed(..)));
            return match self.known.others {
                1.. if failed => (format!("{} so far.", text.trim_end_matches('.')), false),
                _ => (text, false),
            };
        }
        if self.known.own {
            return (format!("{who} is at work on it."), false);
        }
        let open = self.open_asks();
        let mut asks = self.page.spec.asks();
        let suggests = asks.all(|a| a.suggested.is_some());
        let is_new = self.pieces().any(|(_, p)| self.is_new(p));
        match open {
            0 if is_new => ("New since you read it".into(), true),
            0 if self.known.at_work > 0 => (self.at_work(), false),
            0 => ("Mark any words to say something about them.".into(), false),
            n if suggests => {
                let asks = many(n, "question", "questions");
                let green = if n == 1 { "green one" } else { "green ones" };
                (
                    format!("{asks}. Unanswered, {who} takes the {green}."),
                    false,
                )
            }
            n => (many(n, "question is open.", "questions are open."), false),
        }
    }

    fn at_work(&self) -> String {
        still(self.known.at_work, self.known.asking).unwrap_or_default()
    }

    fn is_new(&self, piece: &Piece) -> bool {
        // Once it is built, the marks say what there is to look at.
        let read = self.read.as_ref().filter(|_| !self.page.built());
        read.is_some_and(|r| !r.contains(&piece.source))
    }

    // ---- going through the points ----------------------------------------------------------

    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let n = self.page.spec.points().len();
        if n == 0 {
            return;
        }
        let to = match self.picked {
            None if forward => 0,
            None => n - 1,
            Some(p) if forward => (p + 1).min(n - 1),
            Some(p) => p.saturating_sub(1),
        };
        self.pick(to, cx);
        let row = self.pieces().find(|(_, p)| p.what == What::Point(to));
        if let Some((i, _)) = row {
            self.scroll.scroll_to_item(i + 1);
        }
    }

    fn pick(&mut self, n: usize, cx: &mut Context<Self>) {
        self.picked = Some(n);
        if self.page.built() {
            cx.emit(SpecEvent::Changes(n));
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || e.keystroke.modifiers.modified() {
            return;
        }
        match e.keystroke.key.as_str() {
            "up" => self.step(false, cx),
            "down" => self.step(true, cx),
            "escape" if self.picked.is_some() || self.marked.is_some() => {
                (self.picked, self.marked) = (None, None);
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    // ---- drawing ---------------------------------------------------------------------------

    fn body(&self) -> f32 {
        self.theme.size.text + 2.
    }

    fn edge(&self) -> f32 {
        if self.width >= ROOMY { 44. } else { 26. }
    }

    fn small(&self) -> Div {
        let t = self.theme;
        div()
            .text_size(px(t.size.small))
            .line_height(px(t.size.line))
    }

    fn draw_question(
        &self,
        at: usize,
        ask: &Ask,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let t = self.theme;
        let given = self.notes.answers.get(&ask.question);
        let chosen = given.map(String::as_str).or(ask.suggestion());
        let mut choices: Vec<&str> = ask.choices.iter().map(String::as_str).collect();
        // One in the user's own words.
        if let Some(own) = given.filter(|g| !choices.contains(&g.as_str())) {
            choices.push(own);
        }
        let one = |(i, c): (usize, &&str)| {
            let on = chosen == Some(*c);
            let (question, answer) = (ask.question.clone(), c.to_string());
            button(("choice", at * 100 + i), "", on, t)
                .debug_selector(|| format!("spec-choice-{at}-{i}"))
                .max_w_full()
                .when(on, |d| d.pl(px(7.)).child(icon("check", t.on_accent)))
                .when(!on, |d| d.bg(t.plate))
                .child(div().min_w_0().truncate().child(answer.clone()))
                .when(c.chars().count() > 40, |d| {
                    d.tooltip(tip(answer.clone(), "", t))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.answer(&question, &answer, cx)))
        };
        let buttons: Vec<_> = choices.iter().enumerate().map(one).collect();
        let writes = self.answering.as_ref();
        let writes = writes.filter(|a| a.question == ask.question);
        let (own, voice) = (ask.question.clone(), ask.question.clone());
        div()
            .id(("question", at))
            // It stands in a point, which is chosen with a click.
            .on_click(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap_2()
            .p_2p5()
            .rounded(px(8.))
            .bg(t.ask)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .text_color(t.ask_text)
                    .font_weight(FontWeight::SEMIBOLD)
                    // In the middle of the first line, should there be more.
                    .child(
                        div()
                            .flex_none()
                            .mt(px(3.))
                            .child(icon("asking", t.ask_text)),
                    )
                    .child(div().flex_1().min_w_0().child(ask.question.clone())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .flex_wrap()
                            .gap_1p5()
                            .children(buttons)
                            .when(writes.is_none(), |d| {
                                let id = ("own", at);
                                d.child(
                                    button(id, "Say it…", false, t)
                                        .debug_selector(|| format!("spec-own-{at}"))
                                        .bg(t.plate)
                                        .tooltip(tip("An answer in your own words", "", t))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.write_answer(&own, window, cx);
                                        })),
                                )
                            }),
                    )
                    .child(self.mic(("mic", at), voice, t.ask_text, cx)),
            )
            .children(writes.map(|a| field(&a.input, window, t, cx)))
    }

    fn mic(
        &self,
        id: (&'static str, usize),
        about: String,
        color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        crate::base::ui::bare_button(id, t)
            .child(icon("mic", color))
            .tooltip(tip(
                "Answer by voice: the agent writes what you say into its prompt",
                "",
                t,
            ))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SpecEvent::Dictate(about.clone()))))
    }

    /// The sign in front of a point, and what is below it.
    fn draw_mark(&self, n: usize, p: &Point, cx: &mut Context<Self>) -> (AnyElement, Option<Div>) {
        let t = self.theme;
        if !self.page.built() {
            let sign = div()
                .w(px(20.))
                .text_color(t.dim)
                .child(format!("{}.", n + 1));
            return (sign.into_any_element(), None);
        }
        let mark = self.known.marks.get(n).cloned().unwrap_or_default();
        let (image, color) = match &mark {
            Mark::Proven | Mark::Seen => ("done", t.added),
            Mark::Failed(..) => ("error", t.removed),
            Mark::Runs => ("doing", t.ember),
            Mark::Open | Mark::Waits { .. } => ("todo", t.faint),
            Mark::Unshown | Mark::SeenBefore => ("todo", t.dim),
        };
        let line = |text: String, color| {
            let text = div().min_w_0().truncate().child(text);
            self.small()
                .flex()
                .items_center()
                .gap_2()
                .text_color(color)
                .child(text)
        };
        let test = p.test.clone().unwrap_or_default();
        let saw = |this: Div, cx: &mut Context<Self>| {
            this.child(
                icon_label(("saw", n), "eye", "I saw it work", t)
                    .debug_selector(|| format!("spec-saw-{n}"))
                    .tooltip(tip("Counts until files are changed again", "", t))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.saw(n, cx);
                    })),
            )
        };
        let below = match &mark {
            Mark::Open if test.is_empty() => None,
            Mark::Open | Mark::Proven | Mark::Runs | Mark::Waits { old: false } => {
                Some(line(test, t.dim))
            }
            Mark::Waits { old: true } => {
                Some(line(format!("{test}, before files were changed"), t.dim))
            }
            Mark::Seen => Some(line("You saw it work.".into(), t.dim)),
            Mark::Unshown => Some(saw(line("No test shows this.".into(), t.ask_text), cx)),
            Mark::SeenBefore => {
                let says = "Files were changed after you saw it.";
                Some(saw(line(says.into(), t.ask_text), cx))
            }
            Mark::Failed(gist, said) => {
                let whole = self.whole.contains(&n);
                let more = self
                    .small()
                    .id(("said", n))
                    .debug_selector(|| format!("spec-said-{n}"))
                    .flex_none()
                    .px_1()
                    .rounded(px(4.))
                    .text_color(t.steel)
                    .hover(|d| d.bg(t.hover))
                    .child(if whole { "Show less" } else { "Show all" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !this.whole.remove(&n) {
                            this.whole.insert(n);
                        }
                        cx.notify();
                    }));
                let lines = said.lines().map(|l| {
                    let line = if l.is_empty() { " " } else { l };
                    div().child(line.to_string())
                });
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(line(gist.clone(), t.removed).child(more))
                        .when(whole, |d| {
                            d.child(line(test, t.dim)).child(
                                self.small()
                                    .font_family(t.size.mono)
                                    .p_2()
                                    .rounded(px(6.))
                                    .bg(t.well)
                                    .children(lines),
                            )
                        }),
                )
            }
        };
        (icon(image, color).into_any_element(), below)
    }

    /// What another agent found wrong with a point.
    fn draw_remarks(&self, n: usize, p: &Point, about: &str, cx: &mut Context<Self>) -> Vec<Div> {
        let t = self.theme;
        let one = |(i, r): (usize, &spec::Remark)| {
            let (whole, about) = (r.whole(), about.to_string());
            let on = self.is_agreed(&about, &whole);
            let place = r.place.as_ref().map(|(file, line)| {
                self.small()
                    .truncate()
                    .child(format!("{file}, line {line}"))
            });
            div()
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .bg(t.ask)
                .text_color(t.ask_text)
                .child(icon("comment", t.ask_text))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(r.text.clone())
                        .children(place),
                )
                .child(
                    button(("agree", n * 100 + i), "", on, t)
                        .debug_selector(|| format!("spec-agree-{n}-{i}"))
                        .pl(px(7.))
                        .when(!on, |d| d.bg(t.plate))
                        .child(icon("check", if on { t.on_accent } else { t.dim }))
                        .child(if on { "Agreed" } else { "Agree" })
                        .tooltip(tip("It is sent back with the rest", "", t))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.agree(&about, &whole, cx);
                        })),
                )
        };
        p.remarks.iter().enumerate().map(one).collect()
    }

    /// The comment only repeats a remark that is shown already.
    fn is_agreed(&self, about: &str, text: &str) -> bool {
        let same = |c: &Comment| c.about == about && c.text == text;
        self.notes.comments.iter().any(same)
    }

    /// The comments about a piece. `None`: about words that are not there, or about all of it.
    fn comments_on(&self, piece: Option<usize>) -> Vec<usize> {
        let shown = |c: &Comment| {
            let at = self.page.holding(&c.about);
            let point = at.and_then(|i| match self.page.pieces[i].what {
                What::Point(n) => self.page.spec.points().get(n),
                What::Text => None,
            });
            let again = point.is_some_and(|p| p.remarks.iter().any(|r| r.whole() == c.text));
            at == piece && !again
        };
        let all = self.notes.comments.iter().enumerate();
        all.filter(|(_, c)| shown(c)).map(|(i, _)| i).collect()
    }

    fn draw_comment(&self, i: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = self.notes.comments.get(i)?;
        let lost = self.page.holding(&c.about).is_none() && !c.about.is_empty();
        let card = div()
            .id(("comment", i))
            .debug_selector(|| format!("spec-comment-{i}"))
            .flex()
            .items_start()
            .gap_1()
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(t.edge)
            .bg(t.well)
            .line_height(px(t.size.line + 2.))
            .hover(|d| d.border_color(t.steel))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(lost, |d| {
                        let about = format!("“{}”", c.about);
                        d.child(self.small().truncate().text_color(t.dim).child(about))
                    })
                    .child(c.text.clone()),
            )
            .child(
                icon_button(("drop", i), "close-small", t)
                    .debug_selector(|| format!("spec-drop-{i}"))
                    .size(px(18.))
                    .tooltip(tip("Take it back", "", t))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if i < this.notes.comments.len() {
                            this.notes.comments.remove(i);
                            this.noted(cx);
                        }
                    })),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if let Some(c) = this.notes.comments.get(i).cloned() {
                    this.say(c.about, &c.text, Some(i), e.position(), window, cx);
                }
            }));
        Some(card.into_any_element())
    }

    fn draw_piece(&mut self, i: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let piece = &self.page.pieces[i];
        let (what, doc, words) = (piece.what.clone(), piece.doc.clone(), piece.plain.clone());
        let (heading, is_new) = (piece.heading.clone(), self.is_new(piece));
        let size = self.body();
        let text = draw_sized(self, &doc, i, size, t, cx);
        let inner = match what {
            What::Text => div().child(text).into_any_element(),
            What::Point(n) => {
                let p = self.page.spec.points().get(n).cloned().unwrap_or_default();
                let picked = self.picked == Some(n);
                let (mark, below) = self.draw_mark(n, &p, cx);
                let base = self.page.spec.points().iter().take(n);
                let base: usize = base.map(|p| p.asks.len()).sum();
                let asks = p.asks.iter().enumerate();
                let asks: Vec<_> = asks
                    .map(|(k, a)| self.draw_question(base + k, a, window, cx))
                    .collect();
                div()
                    .id(("point", n))
                    .debug_selector(|| format!("spec-point-{n}"))
                    .flex()
                    .items_start()
                    .mx(px(-10.))
                    .px(px(9.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .when(picked, |d| {
                        d.border_color(t.accent).bg(t.accent.opacity(0.08))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .w(px(FRONT))
                            .h(px(size * 1.5))
                            .child(mark),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(text)
                            .children(below)
                            .children(asks.into_iter().map(|a| a.mt_1()))
                            .children(
                                self.draw_remarks(n, &p, &words, cx)
                                    .into_iter()
                                    .map(|r| r.mt_1()),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Words were marked instead.
                        if this.saying.is_none() && this.marked_words().is_none() {
                            this.pick(n, cx);
                        }
                    }))
                    .into_any_element()
            }
        };
        let content = div()
            .relative()
            .when(is_new, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(-16.))
                        .top(px(5.))
                        .bottom(px(5.))
                        .w(px(3.))
                        .rounded(px(2.))
                        .bg(t.added),
                )
            })
            .child(inner);
        let cards = self.comments_on(Some(i));
        let row = self.beside(content, cards, cx);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .when_some(heading, |d, h| {
                d.pt_4().child(
                    div()
                        .pb_1()
                        .text_size(px(size + 1.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(h),
                )
            })
            .child(row)
            .into_any_element()
    }

    /// A piece with what was said about it: on its right, or below where that is too narrow.
    fn beside(&self, content: Div, cards: Vec<usize>, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let cards: Vec<_> = cards
            .into_iter()
            .filter_map(|i| self.draw_comment(i, cx))
            .collect();
        let roomy = self.width >= ROOMY;
        let any = !self.notes.comments.is_empty();
        let room = self.width - 2. * self.edge();
        let wide = match roomy && any {
            true => (room - CARD - 24.).min(LINE),
            false => room.min(LINE),
        };
        let content = content.flex_none().w(px(wide.max(120.)));
        if !roomy {
            let below = div()
                .flex()
                .flex_col()
                .gap_1p5()
                .pl(px(FRONT))
                .when(!cards.is_empty(), |d| d.pb_2())
                .children(cards);
            return div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(content)
                .child(below);
        }
        div()
            .flex()
            .items_start()
            .child(content)
            .when(!cards.is_empty(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .w(px(24.))
                        .h(px(20.))
                        .border_b_1()
                        .border_color(t.edge),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap_1p5()
                        .w(px(CARD))
                        .children(cards),
                )
            })
    }

    fn marked_words(&self) -> Option<&Marking> {
        self.marked.as_ref().filter(|m| !m.words.trim().is_empty())
    }

    fn draw_saying(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let s = self.saying.as_ref()?;
        let ready = !s.input.read(cx).text().trim().is_empty();
        let about = s.about.clone();
        let panel = popup(t)
            .debug_selector(|| "spec-saying".into())
            .w(px(420.))
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(field(&s.input, window, t, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        button("say-voice", "", false, t)
                            .border_color(gpui::transparent_black())
                            .pl(px(5.))
                            .text_color(t.dim)
                            .child(icon("mic", t.dim))
                            .child("Dictate")
                            .tooltip(tip("The agent writes what you say into its prompt", "", t))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.saying = None;
                                this.marked = None;
                                cx.emit(SpecEvent::Dictate(about.clone()));
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        button("say-now", format!("Ask {} now", self.who()), false, t)
                            .debug_selector(|| "spec-ask-now".into())
                            .when(!ready, |d| d.text_color(t.faint))
                            .tooltip(tip("Only this, at once", "", t))
                            .on_click(cx.listener(|this, _, window, cx| this.ask_now(window, cx))),
                    )
                    .child(
                        button("say-keep", "Comment", ready, t)
                            .debug_selector(|| "spec-comment-keep".into())
                            .when(!ready, |d| d.text_color(t.faint))
                            .tooltip(tip("Sent with the others, when you say so", "↩", t))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.keep_said(cx);
                                window.focus(&this.focus, cx);
                            })),
                    ),
            );
        let at = s.at + point(px(-20.), px(16.));
        let place = anchored().position(at).snap_to_window_with_margin(px(8.));
        let panel = deferred(place.child(panel)).with_priority(1);
        Some(panel.into_any_element())
    }

    fn draw_end(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let (first, others) = self.choices();
        let (text, green) = self.status();
        let image = |d: Do| match d {
            Do::Build | Do::Test => "play",
            Do::Send => "comment",
            Do::SendBack => "undo",
            Do::Accept => "check",
            Do::Stop => "stop",
        };
        let selector = |d: Do| move || format!("spec-{d:?}").to_lowercase();
        let one = |d: Do, main: bool, cx: &mut Context<Self>| {
            let color = if main { t.on_accent } else { t.dim };
            let id = SharedString::from(format!("{d:?}"));
            button(id, "", main, t)
                .debug_selector(selector(d))
                .pl(px(7.))
                .child(icon(image(d), color))
                .child(self.label(d))
                .when(main, |b| b.tooltip(tip("", "⌥⌘↩", t)))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SpecEvent::Do(d))))
        };
        let built = self.page.built();
        let quiet = self.known.running.is_none() && self.known.at_work == 0;
        // They have run, and could again.
        let again = built && quiet && first != Some(Do::Test) && !self.page.spec.tests().is_empty();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(t.size.head + 6.))
            .px(px(EDGE))
            .border_t_1()
            .border_color(t.line)
            .when(green, |d| {
                d.child(
                    div()
                        .flex_none()
                        .w(px(3.))
                        .h(px(16.))
                        .rounded(px(2.))
                        .bg(t.added),
                )
            })
            .child(
                div()
                    .debug_selector(|| "spec-status".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.dim)
                    .child(text),
            )
            .when(again, |d| {
                d.child(
                    tool_button("again", "refresh", t)
                        .debug_selector(|| "spec-again".into())
                        .tooltip(tip("Run its tests again", "", t))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SpecEvent::Do(Do::Test)))),
                )
            })
            .when(built && quiet, |d| {
                d.child(
                    tool_button("review", "eye", t)
                        .debug_selector(|| "spec-review".into())
                        .tooltip(tip("Let another agent review it…", "", t))
                        .on_click(cx.listener(|_, e: &ClickEvent, _, cx| {
                            cx.emit(SpecEvent::Review(e.position()));
                        })),
                )
            })
            .child(
                tool_button("text", "edit", t)
                    .debug_selector(|| "spec-text".into())
                    .tooltip(tip("Change its text yourself", "", t))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SpecEvent::Text))),
            )
            .children(others.into_iter().map(|d| one(d, false, cx)))
            .children(first.map(|d| one(d, true, cx)))
    }
}

impl Reads for SpecView {
    /// Nothing is fetched because an agent wrote it down.
    fn picture(&mut self, _: &str, _: Option<u32>, _: &mut Context<Self>) -> Beside {
        Beside::Missing
    }

    fn follow(&mut self, to: &str, cx: &mut Context<Self>) {
        cx.emit(SpecEvent::Link(to.to_string()));
    }

    fn marking(&self) -> Marks {
        self.marked.clone().map_or(Marks::None, Marks::Words)
    }

    fn mark(&mut self, marking: Marking, cx: &mut Context<Self>) {
        // What was written about other words is not lost.
        self.keep_said(cx);
        self.fresh = true;
        self.marked = Some(marking);
        cx.notify();
    }
}

impl Render for SpecView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let view = cx.entity();
        let nothing = self.page.text.is_empty();
        let title = match self.page.spec.title.as_str() {
            "" => self.rel.rsplit('/').next().unwrap_or_default().to_string(),
            title => title.to_string(),
        };
        let pieces: Vec<_> = (0..self.page.pieces.len())
            .map(|i| self.draw_piece(i, window, cx))
            .collect();
        let rest: Vec<_> = self.comments_on(None);
        let rest: Vec<_> = rest
            .into_iter()
            .filter_map(|i| self.draw_comment(i, cx))
            .collect();
        let up = cx.listener(|this, _: &gpui::MouseUpEvent, window, cx| {
            if let Some(m) = this.marked_words().cloned()
                && this.saying.is_none()
            {
                this.say(m.words, "", None, m.at, window, cx);
            }
        });
        let out = cx.listener(|this, _: &gpui::MouseUpEvent, window, cx| {
            if let Some(m) = this.marked_words().cloned()
                && this.saying.is_none()
            {
                this.say(m.words, "", None, m.at, window, cx);
            }
        });
        let page = div()
            .id("spec-page")
            .debug_selector(|| "spec-page".into())
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(self.edge()))
            .pb_6()
            .text_size(px(self.body()))
            .child(
                div()
                    .flex_none()
                    .pt_6()
                    .pb_2()
                    .text_size(px(t.size.text * 1.75))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .children(pieces)
            .when(!rest.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap_1p5()
                        .pt_5()
                        .max_w(px(LINE))
                        .children(rest),
                )
            });
        div()
            .key_context("Spec")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.plate)
            .text_size(px(t.size.text))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !std::mem::take(&mut this.fresh) {
                        this.keep_said(cx);
                        this.marked = None;
                    }
                    if this.answering.is_none() {
                        window.focus(&this.focus, cx);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_up(MouseButton::Left, up)
            .on_mouse_up_out(MouseButton::Left, out)
            .child(
                canvas(
                    move |b: Bounds<Pixels>, _, cx| {
                        let width = f32::from(b.size.width);
                        if view.read(cx).width != width {
                            let view = view.clone();
                            cx.defer(move |cx| {
                                view.update(cx, |v, cx| {
                                    v.width = width;
                                    cx.notify();
                                });
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(self.error.clone().map(|e| {
                div()
                    .flex_none()
                    .px(px(EDGE))
                    .py_2()
                    .bg(t.ask)
                    .text_color(t.ask_text)
                    .child(e)
            }))
            .map(|d| match nothing {
                true => d.child(
                    empty(
                        "The agent writes the spec. It is shown here as soon as there is a first \
                         line of it.",
                        t,
                    )
                    .flex_1(),
                ),
                false => d.child(page).child(self.draw_end(cx)),
            })
            .children(self.draw_saying(window, cx))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const SPEC: &str = "# Quiet Fridays\n\nNobody is **disturbed**.\n\n## Done when\n\n\
        1. Messages wait until *Monday*.\n   - Ask: Whose? **The receiver's** | The sender's\n\
        2. The sender sees when.\n\n## Left out\n\n- Holidays\n";

    #[test]
    fn a_page_is_made_of_pieces_that_can_be_marked() {
        let page = Page::new(SPEC.into());
        let all: Vec<_> = page.pieces.iter().map(|p| p.plain.as_str()).collect();
        let points = ["Messages wait until Monday.", "The sender sees when."];
        assert_eq!(
            all,
            ["Nobody is disturbed.", points[0], points[1], "Holidays"]
        );
        let headings: Vec<_> = page.pieces.iter().map(|p| p.heading.as_deref()).collect();
        assert_eq!(headings, [None, Some("Done when"), None, Some("Left out")]);
        // Marked as they are read, not as they are written.
        assert_eq!(page.holding("until Monday"), Some(1));
        assert_eq!(page.holding("Tuesday"), None);
        assert!(!page.built());
        let built = SPEC.replace("sees when.\n", "sees when.\n   - Test: `cargo test`\n");
        assert!(Page::new(built).built());
    }

    #[test]
    fn numbers_begin_a_line() {
        assert_eq!(many(1, "question", "questions"), "One question");
        assert_eq!(many(2, "question", "questions"), "Two questions");
    }
}
