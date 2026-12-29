//! One popup for every choice: commands, files, branches, shells, definitions. It also asks
//! for a line of text (a branch name, an address to clone). Files and commands share it with
//! the text of files, a tab for each; the tab for text alone is drawn by `find.rs`.

use std::rc::Rc;

use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle, KeyDownEvent,
    ScrollStrategy, SharedString, StyledText, Subscription, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};
use hefest_core::config::ThemeName;
use hefest_core::model::files::{Places, split_line};
use hefest_core::model::find::Hit;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::base::input::{Input, InputEvent};
use crate::base::platform::keys;
use crate::base::theme::Theme;
use crate::base::ui::{icon, keys_hint, popup, swatch, tip, tool_button};
use crate::search::{FAR, hit_text};
use crate::workspace::Workspace;

const LIMIT: usize = 200;
/// What is shown when everything is searched: some of each, most of it text, which is what
/// is left when no name fits.
const OPEN: usize = 8;
const FILES: usize = 5;
const COMMANDS: usize = 3;
pub const TEXTS: usize = 12;
/// So many names one core goes through at once.
const ALONE: usize = 4000;
/// Rows seen without scrolling.
const ROWS: usize = 22;

pub type Run = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;
pub type Answer = Rc<dyn Fn(String, &mut Workspace, &mut Window, &mut Context<Workspace>)>;

#[derive(Clone)]
pub struct Choice {
    pub icon: &'static str,
    pub title: String,
    pub detail: String,
    /// On the right: a shortcut, a count.
    pub hint: String,
    /// What it does, in the bottom line while it is selected.
    pub help: SharedString,
    /// Words it is also found by, in lower case.
    pub words: String,
    /// One of a few, of which one is on: a menu marks it, and shows `detail` below each.
    pub on: Option<bool>,
    /// Its colors stand where the icon would.
    pub theme: Option<ThemeName>,
    /// A menu draws a line above it: what follows is of another kind.
    pub apart: bool,
    /// Shows what it would be like, while it is selected.
    pub look: Option<Run>,
    pub run: Run,
}

impl Choice {
    pub fn new(
        icon: &'static str,
        title: impl Into<String>,
        run: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        Self {
            icon,
            title: title.into(),
            detail: String::new(),
            hint: String::new(),
            help: SharedString::default(),
            words: String::new(),
            on: None,
            theme: None,
            apart: false,
            look: None,
            run: Rc::new(run),
        }
    }

    pub fn apart(mut self) -> Self {
        self.apart = true;
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn help(mut self, help: impl Into<SharedString>) -> Self {
        self.help = help.into();
        self
    }

    pub fn words(mut self, words: &str) -> Self {
        self.words = words.to_lowercase();
        self
    }

    pub fn on(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }

    pub fn theme(mut self, theme: ThemeName) -> Self {
        self.theme = Some(theme);
        self
    }

    pub fn look(
        mut self,
        look: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        self.look = Some(Rc::new(look));
        self
    }

    pub fn hint(mut self, hint: impl AsRef<str>) -> Self {
        self.hint = keys(hint.as_ref());
        self
    }
}

pub enum Source {
    Choices(Vec<Choice>),
    Everywhere {
        /// The first `opened` are open.
        files: Vec<String>,
        opened: usize,
        commands: Vec<Choice>,
        tab: Tab,
    },
    /// Any text: what happens with it, and an explanation under the field.
    Text(Answer, String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    All,
    Files,
    Commands,
    /// Find in Files, which has a preview of what it finds.
    Text,
}

impl Tab {
    const EACH: [(Tab, &'static str, &'static str); 4] = [
        (Tab::All, "All", "Search files, commands and text"),
        (Tab::Files, "Files", "Open a file by name"),
        (Tab::Commands, "Commands", "What do you want to do?"),
        (Tab::Text, "Text", ""),
    ];

    pub fn next(self, back: bool) -> Tab {
        let at = Tab::EACH.iter().position(|t| t.0 == self).unwrap_or(0);
        Tab::EACH[(at + if back { 3 } else { 1 }) % 4].0
    }
}

/// The tabs on top of the search. They stay where they are, whichever of them is open.
pub fn tab_strip<V: 'static>(
    now: Tab,
    t: Theme,
    cx: &mut Context<V>,
    go: impl Fn(&mut V, Tab, &mut Window, &mut Context<V>) + Copy + 'static,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .children(Tab::EACH.map(|(each, name, _)| {
            let on = each == now;
            div()
                .id(name)
                .debug_selector(|| format!("search-{name}"))
                .flex()
                .items_center()
                .h(px(t.size.control))
                .px_2p5()
                .rounded_md()
                .text_color(if on { t.text } else { t.dim })
                .when(on, |d| d.bg(t.active))
                .when(!on, |d| d.hover(|d| d.bg(t.hover)))
                .child(name)
                .on_click(cx.listener(move |this, _, window, cx| go(this, each, window, cx)))
        }))
}

/// How wide the search is, with any of its tabs.
pub fn search_width(window: &Window) -> f32 {
    (f32::from(window.viewport_size().width) - 80.).min(1200.)
}

pub enum PickerEvent {
    Run(Run),
    /// Another one is selected: what it would be like. It stays open.
    Look(Run),
    /// A file, and the line to go to.
    Open(String, Option<usize>),
    /// Go to the search for text alone, with this text.
    Find(String),
    /// Look for this text in files and hand over what is found; it stays open. Empty: stop.
    Peek(String),
    Hit(Hit),
    Text(Answer, String),
    Close,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Choice(usize),
    File(usize),
    Hit(usize),
    /// Everything found in the text of files.
    Text,
}

struct Found {
    what: What,
    /// Letters that matched, as char positions in the title.
    letters: Vec<u32>,
}

pub struct Picker {
    input: Entity<Input>,
    from: Source,
    found: Vec<Found>,
    /// Lines of files with the query in them, and how many there are; `None` until known.
    texts: Vec<Hit>,
    /// The folders they are in.
    places: Option<Places>,
    total: Option<String>,
    selected: usize,
    scroll: UniformListScrollHandle,
    theme: Theme,
    _events: Subscription,
}

impl EventEmitter<PickerEvent> for Picker {}

impl Focusable for Picker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

/// The best matches, best first: index and matched letters.
pub fn best<'a>(
    names: impl Iterator<Item = &'a str>,
    query: &str,
    paths: bool,
    limit: usize,
) -> Vec<(usize, Vec<u32>)> {
    if query.trim().is_empty() {
        return (0..names.count().min(limit)).map(|i| (i, vec![])).collect();
    }
    let config = if paths {
        Config::DEFAULT.match_paths()
    } else {
        Config::DEFAULT
    };
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let names: Vec<&str> = names.collect();
    let part = |from: usize, names: &[&str]| -> Vec<(u32, usize)> {
        let (mut matcher, mut buf) = (Matcher::new(config.clone()), Vec::new());
        let score = |(i, n): (usize, &&str)| {
            let score = pattern.score(Utf32Str::new(n, &mut buf), &mut matcher)?;
            Some((score, from + i))
        };
        names.iter().enumerate().filter_map(score).collect()
    };
    // Someone is typing: with very many names, several cores share them.
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let share = names.len().div_ceil(cores).max(ALONE);
    let mut scored: Vec<(u32, usize)> = if names.len() <= share {
        part(0, &names)
    } else {
        std::thread::scope(|s| {
            let parts = names.chunks(share).enumerate();
            let parts: Vec<_> = parts
                .map(|(i, names)| {
                    let part = &part;
                    s.spawn(move || part(i * share, names))
                })
                .collect();
            parts
                .into_iter()
                .flat_map(|p| p.join().unwrap_or_default())
                .collect()
        })
    };
    let order = |(score, i): &(u32, usize)| (std::cmp::Reverse(*score), names[*i].len(), *i);
    if scored.len() > limit && limit > 0 {
        scored.select_nth_unstable_by_key(limit - 1, order);
        scored.truncate(limit);
    }
    scored.sort_by_key(order);
    let (mut matcher, mut buf) = (Matcher::new(config.clone()), Vec::new());
    scored
        .into_iter()
        .take(limit)
        .map(|(_, i)| {
            let mut letters = Vec::new();
            pattern.indices(
                Utf32Str::new(names[i], &mut buf),
                &mut matcher,
                &mut letters,
            );
            letters.sort_unstable();
            letters.dedup();
            (i, letters)
        })
        .collect()
}

impl Picker {
    #[cfg(test)]
    pub fn titles(&self) -> Vec<String> {
        match &self.from {
            Source::Choices(all) => all.iter().map(|c| c.title.to_string()).collect(),
            _ => Vec::new(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.input.update(cx, |i, _| i.theme = theme);
        cx.notify();
    }

    pub fn new(
        placeholder: impl Into<SharedString>,
        from: Source,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| Input::new(placeholder, false, theme, cx).larger(2.));
        let events = cx.subscribe(&input, |this, _, e, cx| match e {
            InputEvent::Changed => this.search(cx),
            InputEvent::Enter => this.accept(this.selected, cx),
            InputEvent::Escape => cx.emit(PickerEvent::Close),
        });
        let mut p = Self {
            input,
            from,
            found: Vec::new(),
            texts: Vec::new(),
            places: None,
            total: None,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            theme,
            _events: events,
        };
        p.search(cx);
        p
    }

    /// Starts with text in the field, `select`ed.
    pub fn with_text(
        self,
        text: &str,
        select: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Self {
        self.input.update(cx, |i, cx| {
            i.set(text, cx);
            i.select(select);
        });
        self
    }

    /// What is typed is not shown.
    pub fn secret(self, cx: &mut Context<Self>) -> Self {
        self.input.update(cx, |i, _| i.secret = true);
        self
    }

    fn go_to(&mut self, to: Tab, cx: &mut Context<Self>) {
        if to == Tab::Text {
            let query = self.input.read(cx).text().to_string();
            cx.emit(PickerEvent::Find(query));
        } else if let Source::Everywhere { tab, .. } = &mut self.from {
            *tab = to;
            self.search(cx);
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        if let Source::Everywhere { tab, .. } = &self.from {
            let query = self.input.read(cx).text().trim().to_string();
            // One letter is in every line.
            let peek = *tab == Tab::All && query.chars().count() > 1;
            // What still fits stays until the answer comes, so that the list does not jump.
            let exact = query.chars().any(char::is_uppercase);
            self.texts.retain(|h| {
                peek && match exact {
                    true => h.text.contains(&query),
                    false => h.text.to_lowercase().contains(&query),
                }
            });
            self.total = None;
            cx.emit(PickerEvent::Peek(if peek { query } else { String::new() }));
        }
        self.lay_out(cx);
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.look(cx);
        cx.notify();
    }

    /// What was found in files for the query as it is now.
    pub fn show_texts(
        &mut self,
        texts: Vec<Hit>,
        total: String,
        places: Places,
        cx: &mut Context<Self>,
    ) {
        self.places = Some(places);
        // Rows move; whoever has gone to one stays on it.
        let on = self.found.get(self.selected).map(|f| f.what);
        let on = on.filter(|_| self.selected > 0);
        self.texts = texts;
        self.total = Some(total);
        self.lay_out(cx);
        let end = self.found.len().saturating_sub(1);
        let same = self.found.iter().position(|f| Some(f.what) == on);
        self.selected = same.unwrap_or(self.selected.min(end));
        cx.notify();
    }

    pub fn lay_out(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().to_string();
        let some = |of: Vec<(usize, Vec<u32>)>, what: fn(usize) -> What| {
            of.into_iter().map(move |(i, letters)| Found {
                what: what(i),
                letters,
            })
        };
        let choices = |c: &[Choice], limit| {
            let titles = c.iter().map(|c| c.title.as_str());
            let mut found = best(titles, &query, false, limit);
            // Then those that are found by their other words.
            let asked = query.to_lowercase();
            let asked: Vec<&str> = asked.split_whitespace().collect();
            let has = |c: &Choice| {
                let title = c.title.to_lowercase();
                !c.words.is_empty()
                    && asked
                        .iter()
                        .all(|a| c.words.contains(a) || title.contains(a))
            };
            if !asked.is_empty() {
                let first: std::collections::HashSet<usize> = found.iter().map(|f| f.0).collect();
                let others = c
                    .iter()
                    .enumerate()
                    .filter(|(i, c)| !first.contains(i) && has(c));
                let room = limit.saturating_sub(found.len());
                found.extend(others.map(|(i, _)| (i, Vec::new())).take(room));
            }
            some(found, What::Choice)
        };
        self.found = match &self.from {
            Source::Text(..) => vec![],
            Source::Choices(c) => choices(c, LIMIT).collect(),
            Source::Everywhere {
                files,
                opened,
                commands,
                tab,
            } => {
                let name = split_line(&query).0;
                // With nothing typed: what is open, not the first names of the alphabet.
                let limit = match (tab, query.trim().is_empty()) {
                    (Tab::All, true) => (*opened).min(OPEN),
                    (Tab::All, false) => FILES,
                    _ => LIMIT,
                };
                let names = files;
                let files = || {
                    let names = names.iter().map(String::as_str);
                    some(best(names, name, true, limit), What::File)
                };
                match tab {
                    Tab::Files => files().collect(),
                    Tab::Commands => choices(commands, LIMIT).collect(),
                    Tab::All | Tab::Text => {
                        let text = (!query.trim().is_empty()).then_some(Found {
                            what: What::Text,
                            letters: vec![],
                        });
                        let few = if query.trim().is_empty() {
                            OPEN
                        } else {
                            COMMANDS
                        };
                        let hits = (0..self.texts.len()).map(|i| Found {
                            what: What::Hit(i),
                            letters: vec![],
                        });
                        // Letters scattered over a name are a guess: lines with the text itself
                        // go before it.
                        let query = name.trim().to_lowercase();
                        let (sure, guess): (Vec<_>, Vec<_>) =
                            files().chain(choices(commands, few)).partition(|f| {
                                let title = match f.what {
                                    What::File(at) => &names[at],
                                    What::Choice(at) => &commands[at].title,
                                    _ => return false,
                                };
                                title.to_lowercase().contains(&query)
                            });
                        let sure = sure.into_iter().chain(hits);
                        sure.chain(guess).chain(text).collect()
                    }
                }
            }
        };
    }

    /// Begins with this one selected.
    pub fn at(mut self, i: usize) -> Self {
        self.selected = i.min(self.found.len().saturating_sub(1));
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Center);
        self
    }

    fn look(&self, cx: &mut Context<Self>) {
        let what = self.found.get(self.selected).map(|f| f.what);
        if let (Source::Choices(all), Some(What::Choice(at))) = (&self.from, what)
            && let Some(look) = &all[at].look
        {
            cx.emit(PickerEvent::Look(look.clone()));
        }
    }

    fn accept(&mut self, i: usize, cx: &mut Context<Self>) {
        match &self.from {
            Source::Text(answer, _) => {
                let text = self.input.read(cx).text().trim().to_string();
                cx.emit(PickerEvent::Text(answer.clone(), text));
            }
            Source::Choices(c) => {
                if let Some(What::Choice(at)) = self.found.get(i).map(|f| f.what) {
                    cx.emit(PickerEvent::Run(c[at].run.clone()));
                }
            }
            Source::Everywhere {
                files, commands, ..
            } => {
                let query = self.input.read(cx).text();
                match self.found.get(i).map(|f| f.what) {
                    Some(What::File(at)) => {
                        cx.emit(PickerEvent::Open(files[at].clone(), split_line(query).1));
                    }
                    Some(What::Choice(at)) => {
                        cx.emit(PickerEvent::Run(commands[at].run.clone()));
                    }
                    Some(What::Hit(at)) => cx.emit(PickerEvent::Hit(self.texts[at].clone())),
                    Some(What::Text) => cx.emit(PickerEvent::Find(query.to_string())),
                    None => {}
                }
            }
        }
    }

    /// ⇥ goes to the next tab, before the field sees it.
    fn on_tab(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Source::Everywhere { tab, .. } = &self.from else {
            return;
        };
        if e.keystroke.key == "tab" {
            self.go_to(tab.next(e.keystroke.modifiers.shift), cx);
            cx.stop_propagation();
        }
    }

    pub fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.found.len().max(1);
        let m = e.keystroke.modifiers;
        self.selected = match e.keystroke.key.as_str() {
            "up" => (self.selected + n - 1) % n,
            "down" => (self.selected + 1) % n,
            "p" if m.control => (self.selected + n - 1) % n,
            "n" if m.control => (self.selected + 1) % n,
            "pageup" => self.selected.saturating_sub(10),
            "pagedown" => (self.selected + 10).min(n - 1),
            _ => return,
        };
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        self.look(cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&self, i: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let f = &self.found[i];
        let line = div()
            .id(i)
            .flex()
            .items_center()
            .gap_2()
            .h(px(t.size.row))
            .w_full()
            .px_2()
            .rounded_md()
            .when(i == self.selected, |d| d.bg(t.accent.opacity(0.32)))
            .when(i != self.selected, |d| d.hover(|d| d.bg(t.hover)))
            .on_click(cx.listener(move |this, _, _, cx| this.accept(i, cx)));
        if let What::Hit(at) = f.what {
            let hit = &self.texts[at];
            let places = self.places.as_ref();
            let name = places.map_or_else(|| hit.rel.clone(), |p| p.short(&hit.rel));
            let (image, tint) = t.file(&hit.rel);
            let line = line
                .child(icon(image, tint))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(t.size.mono)
                        .text_size(px(t.size.quote))
                        .child(hit_text(hit, t, FAR)),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap_1()
                        .max_w(px(280.))
                        .text_color(t.dim)
                        .child(div().min_w_0().truncate().child(name))
                        .child(div().text_color(t.faint).child(hit.line.to_string())),
                );
            return div().px_2().w_full().child(line);
        }
        let mut tint = t.dim;
        let theme = match (&self.from, f.what) {
            (Source::Choices(c), What::Choice(at)) => c[at].theme,
            _ => None,
        };
        let (image, title, detail, hint, letters) = match (&self.from, f.what) {
            (Source::Everywhere { files, .. }, What::File(at)) => {
                let path = &files[at];
                let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
                let skip = path.chars().count() - name.chars().count();
                let letters = f
                    .letters
                    .iter()
                    .filter_map(|l| (*l as usize).checked_sub(skip));
                let (image, color) = t.file(name);
                tint = color;
                (
                    image,
                    name.to_string(),
                    dir.to_string(),
                    String::new(),
                    letters.collect::<Vec<_>>(),
                )
            }
            (Source::Choices(c) | Source::Everywhere { commands: c, .. }, What::Choice(at)) => {
                let c = &c[at];
                (
                    c.icon,
                    c.title.clone(),
                    c.detail.clone(),
                    c.hint.clone(),
                    f.letters.iter().map(|l| *l as usize).collect(),
                )
            }
            (Source::Everywhere { .. }, What::Text) => {
                let query = self.input.read(cx).text().trim().to_string();
                let title = format!("Find “{query}” in files");
                let total = self.total.clone().unwrap_or_default();
                ("search", title, total, keys("⇧⌘F"), vec![])
            }
            _ => Default::default(),
        };
        let bold = HighlightStyle {
            // Its own color would be hard to read on the selected row's.
            color: (i != self.selected).then_some(t.steel),
            font_weight: Some(gpui::FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let marks: Vec<_> = title
            .char_indices()
            .enumerate()
            .filter(|(n, _)| letters.contains(n))
            .map(|(_, (at, c))| (at..at + c.len_utf8(), bold))
            .collect();
        div().px_2().w_full().child(
            line.map(|d| match theme {
                Some(theme) => d.child(swatch(theme)),
                None => d.child(icon(image, tint)),
            })
            .child(
                div()
                    .flex_none()
                    .max_w(px(420.))
                    .truncate()
                    .child(StyledText::new(title).with_highlights(marks)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(detail),
            )
            .child(div().flex_none().text_color(t.dim).child(hint)),
        )
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let count = self.found.len();
        let note = match &self.from {
            Source::Text(_, note) => (!note.is_empty()).then(|| note.clone()),
            _ if count == 0 => Some("Nothing matches".to_string()),
            _ => None,
        };
        let mut hints = vec![("↩", "open"), ("↑↓", "choose")];
        let mut help = None;
        let tabs = match &self.from {
            Source::Everywhere { tab, commands, .. } => {
                hints.push(("⇥", "next tab"));
                if let Some(What::Choice(at)) = self.found.get(self.selected).map(|f| f.what) {
                    help = Some(commands[at].help.clone());
                }
                Some(tab_strip(*tab, t, cx, |this: &mut Self, to, _, cx| {
                    this.go_to(to, cx);
                }))
            }
            _ => None,
        };
        let empty = match &self.from {
            Source::Everywhere { tab, .. } if self.input.read(cx).text().is_empty() => {
                Tab::EACH.iter().find(|e| e.0 == *tab).map(|e| e.2)
            }
            _ => None,
        };
        let everywhere = tabs.is_some();
        let all = window.viewport_size();
        let (width, rows) = if everywhere {
            // Below its top, both strips on it and the hints under it.
            let room = f32::from(all.height) - 64. - 2. * t.size.head - 90.;
            let room = (room / t.size.row).floor().max(3.) as usize;
            (search_width(window), room.min(ROWS))
        } else {
            ((f32::from(all.width) - 80.).min(680.), 14)
        };
        popup(t)
            .key_context("Picker")
            .capture_key_down(cx.listener(Self::on_tab))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Close)))
            .w(px(width))
            .overflow_hidden()
            .children(tabs.map(|tabs| {
                div()
                    .flex()
                    .items_center()
                    .h(px(t.size.head))
                    .px_2()
                    .child(tabs)
                    .child(div().flex_1())
                    .child(
                        tool_button("close-search", "close", t)
                            .tooltip(tip("Close", "esc", t))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Close))),
                    )
            }))
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(t.size.head))
                    .px_4()
                    // The line is beside the height, which keeps the middle on whole pixels.
                    .when(everywhere, |d| {
                        d.h(px(t.size.head + 1.))
                            .border_t_1()
                            .border_color(t.line)
                            .child(icon("search", t.dim))
                    })
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            // Changes with the tab, which a field's own hint cannot.
                            .children(empty.map(|e| {
                                div().absolute().left(px(4.)).text_color(t.faint).child(e)
                            }))
                            .child(self.input.clone()),
                    ),
            )
            .children(note.map(|n| div().px_4().pb_3().text_color(t.dim).child(n)))
            .when(count > 0, |d| {
                d.child(
                    uniform_list(
                        "choices",
                        count,
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            range.map(|i| this.row(i, cx)).collect()
                        }),
                    )
                    .track_scroll(&self.scroll)
                    .h(px(t.size.row * count.min(rows) as f32 + 9.))
                    .border_t_1()
                    .border_color(t.line)
                    .py_1(),
                )
            })
            .when(everywhere, |d| {
                d.child(match help {
                    Some(help) => keys_hint(&[], t).child(help),
                    None => keys_hint(&hints, t),
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::best;

    #[test]
    fn finds_by_scattered_letters_best_first() {
        let files = ["src/main.rs", "docs/remains.txt", "src/editor/mod.rs"];
        let names = |q| -> Vec<&str> {
            best(files.into_iter(), q, true, 5)
                .into_iter()
                .map(|(i, _)| files[i])
                .collect()
        };
        assert_eq!(names("main.rs"), ["src/main.rs"]);
        assert_eq!(names("edmod"), ["src/editor/mod.rs"]);
        assert_eq!(names("").len(), 3);
        assert!(names("zzz").is_empty());
        let letters = &best(["git push"].into_iter(), "gp", false, 1)[0].1;
        assert_eq!(letters, &[0, 4]);
    }

    #[test]
    fn many_names_are_found_as_few_are() {
        let all: Vec<String> = (0..30_000)
            .map(|i| format!("drivers/net/d{}/part{i}.c", i % 97))
            .collect();
        let names = |all: &[String], q| best(all.iter().map(String::as_str), q, true, 5);
        let found = names(&all, "part2999");
        let titles: Vec<&str> = found.iter().map(|(i, _)| all[*i].as_str()).collect();
        assert_eq!(titles[0], "drivers/net/d89/part2999.c");
        assert_eq!(titles.len(), 5);
        // The one found alone has the same letters.
        assert_eq!(names(&all[2999..3000], "part2999")[0].1, found[0].1);
        assert!(names(&all, "zzz").is_empty());
    }
}
