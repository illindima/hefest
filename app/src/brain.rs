//! The second brain: the project's notes (`.hefest/brain/`) and the global ones, searched by
//! meaning, written from code, moved, and handed to agents.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, MouseButton,
    MouseDownEvent, SharedString, Subscription, Window, div, prelude::*, px,
};
use hefest_brain::store::{self, Dirs};
use hefest_brain::{Brain, Embedder, Query};
use hefest_core::model::note::{Kind, Note, Scope, slug};
use hefest_sys::Paths;

use crate::input::{Input, InputEvent, field};
use crate::panes::Item;
use crate::picker::Choice;
use crate::theme::Theme;
use crate::ui::{button, chip, empty, icon, icon_button, tip};
use crate::workspace::Workspace;

/// Notes drawn at once; searching finds the others.
const SHOWN: usize = 200;

pub struct BrainState {
    global: Option<PathBuf>,
    /// Where models are kept.
    data: PathBuf,
    brain: Option<Arc<Brain>>,
    embedder: Arc<OnceLock<Arc<dyn Embedder>>>,
    /// Notes whose files changed since: what changed, by id.
    stale: HashMap<String, Vec<String>>,
    error: Option<String>,
    loading: bool,
    again: bool,
    input: Entity<Input>,
    /// The sections that are folded up.
    folded: Vec<Scope>,
    /// Notes found for the text in the field, and why.
    hits: Option<Vec<(usize, String)>>,
    _events: Subscription,
}

impl BrainState {
    pub fn new(paths: Option<&Paths>, t: Theme, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| Input::new("Search both brains", false, t, cx));
        let events = cx.subscribe(&input, |this, _, e, cx| {
            if matches!(e, InputEvent::Changed) {
                this.search_brain(cx);
            }
        });
        Self {
            global: paths.map(|p| p.brain_dir.clone()),
            data: paths.map(|p| p.data_dir.clone()).unwrap_or_default(),
            brain: None,
            embedder: Arc::default(),
            stale: HashMap::new(),
            error: None,
            loading: false,
            again: false,
            input,
            folded: Vec::new(),
            hits: None,
            _events: events,
        }
    }

    pub fn set_theme(&self, t: Theme, cx: &mut App) {
        self.input.update(cx, |i, _| i.theme = t);
    }

    pub fn input_focus(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

/// `gotcha: Do not mock the clock` is a gotcha with that title.
fn parse_new(text: &str) -> (Kind, String) {
    if let Some((k, rest)) = text.split_once(':') {
        let k = k.trim().to_lowercase();
        if Kind::ALL.iter().any(|x| x.label() == k) {
            return (Kind::parse(&k), rest.trim().to_string());
        }
    }
    (Kind::Note, text.trim().to_string())
}

impl Workspace {
    pub fn brain_dirs(&self) -> Option<Dirs> {
        let global = self.brain.global.as_ref()?;
        let others = self.folders();
        let others = others.iter().skip(1).map(PathBuf::as_path);
        Some(Dirs::new(self.root.as_deref(), global).and(others))
    }

    /// For work in `root`, which may be another worktree or repository.
    pub fn brain_dirs_of(&self, root: &Path) -> Option<Dirs> {
        let global = self.brain.global.as_ref()?;
        Some(Dirs::new(Some(root), global))
    }

    /// What notes call a file: its path in the folder it belongs to.
    fn name_in_folder(&self, path: &Path) -> Option<String> {
        let place = self.index.places().of(path)?;
        hefest_core::model::files::to_rel(&place.path, path)
    }

    /// Reads and indexes the notes again, off the main thread.
    pub fn load_brain(&mut self, cx: &mut Context<Self>) {
        let Some(dirs) = self.brain_dirs() else {
            return;
        };
        if self.brain.loading {
            self.brain.again = true;
            return;
        }
        self.brain.loading = true;
        let (data, embedder) = (self.brain.data.clone(), self.brain.embedder.clone());
        let root = self.root.clone();
        self.job(
            move || {
                let e = embedder.get_or_init(|| hefest_brain::default_embedder(&data));
                let brain = hefest_brain::load(&dirs, e.clone())?;
                let stale = root.map(|r| brain.staleness(&r)).unwrap_or_default();
                Ok::<_, String>((Arc::new(brain), stale))
            },
            |this, loaded, _, cx| {
                this.brain.loading = false;
                match loaded {
                    Ok((brain, stale)) => {
                        this.brain.brain = Some(brain);
                        this.brain.stale = stale;
                        this.brain.error = None;
                    }
                    Err(e) => this.brain.error = Some(format!("The notes cannot be read: {e}")),
                }
                if std::mem::take(&mut this.brain.again) {
                    this.load_brain(cx);
                }
                this.search_brain(cx);
            },
            cx,
        );
    }

    /// Notes about the open and changed files come first.
    fn query(&self, text: &str, limit: usize, cx: &App) -> Query {
        let open = self
            .editors()
            .filter_map(|e| self.name_in_folder(e.read(cx).path()?));
        Query {
            text: text.to_string(),
            open_files: open.collect(),
            changed_files: self.changed_files(),
            limit,
            ..Query::default()
        }
    }

    fn search_brain(&mut self, cx: &mut Context<Self>) {
        let text = self.brain.input.read(cx).text().trim().to_string();
        self.brain.hits = self
            .brain
            .brain
            .clone()
            .filter(|_| !text.is_empty())
            .map(|b| {
                let found = b.retrieve(&self.query(&text, 30, cx));
                let hits = found.into_iter().map(|h| (h.ix, h.why.join(", ")));
                hits.collect()
            });
        cx.notify();
    }

    // ---- writing -----------------------------------------------------------------------

    /// Asks for a note's title, then opens the note to write.
    pub fn ask_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.brain_dirs().is_some_and(|d| d.project().is_some());
        let scope = if project { Scope::Repo } else { Scope::Global };
        self.ask_note_in(scope, window, cx);
    }

    fn ask_note_in(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        let kinds: Vec<&str> = Kind::ALL.iter().map(|k| k.label()).collect();
        let note = format!(
            "A kind in front is kept, as in “gotcha: The clock is mocked”. Kinds: {}.",
            kinds.join(", ")
        );
        self.ask_text(
            match scope {
                Scope::Repo => "Title of the new project note",
                _ => "Title of the new global note",
            },
            "",
            0..0,
            &note,
            move |this, text, window, cx| {
                let (kind, title) = parse_new(&text);
                this.new_note(Some(scope), kind, &title, "", vec![], window, cx);
            },
            window,
            cx,
        );
    }

    /// `scope`: none is the project's notes if it has a brain, else the global ones.
    #[allow(clippy::too_many_arguments)]
    fn new_note(
        &mut self,
        scope: Option<Scope>,
        kind: Kind,
        title: &str,
        body: &str,
        links: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // In the brain of the folder it is about.
        let dirs = match self.folder_here(cx) {
            Some(folder) => self.brain_dirs_of(&folder),
            None => self.brain_dirs(),
        };
        let Some(dirs) = dirs else {
            self.warn("There is no home folder to keep notes in".into(), cx);
            return;
        };
        let project = dirs.project().is_some() && scope != Some(Scope::Global);
        let (scope, place) = if project {
            (Scope::Repo, "this project's brain")
        } else {
            (Scope::Global, "your global brain")
        };
        let mut note = Note::new(&slug(title), kind, scope, title, body);
        note.created = Some(hefest_brain::clock::today());
        note.links = links;
        note.author = Some("you".into());
        match store::save(&dirs, &mut note) {
            Ok(()) => {
                self.open_file(&note.path, window, cx);
                self.say(format!("Added to {place}"), cx);
                self.load_brain(cx);
            }
            Err(e) => self.warn(e, cx),
        }
    }

    /// A note about the selected code, linked to where it is.
    pub fn note_from_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let terminal = match self.current() {
            Some(Item::Terminal(v)) => v.read(cx).selected(),
            _ => None,
        };
        let (mut links, mut name, mut lang) = (vec![], "this output".to_string(), String::new());
        let mut code = terminal;
        if code.is_none()
            && let Some(e) = self.editor()
        {
            let e = e.read(cx);
            name = e.doc().display_name();
            code = e.selected_text();
            if let Some(path) = e.path() {
                let ext = path.extension().unwrap_or_default();
                lang = ext.to_string_lossy().into_owned();
                let line = e.selected_lines().0 + 1;
                links.extend(self.name_in_folder(path).map(|rel| format!("{rel}:{line}")));
            }
        }
        if code.is_none() && links.is_empty() {
            self.ask_note(window, cx);
            return;
        }
        let mut body = "What to know, and why:\n".to_string();
        if let Some(code) = code {
            body += &format!("\n```{lang}\n{}\n```\n", code.trim_end_matches('\n'));
        }
        self.new_note(
            None,
            Kind::Note,
            &format!("About {name}"),
            &body,
            links,
            window,
            cx,
        );
    }

    /// `.hefest/brain/`, plus `.mcp.json` and a `CLAUDE.md` section, so every Claude Code in
    /// this folder uses it.
    pub fn create_brain(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.folder_here(cx) else {
            self.warn("Open a folder first".into(), cx);
            return;
        };
        // These files are shared with the team, so prefer a command everyone has.
        let command = if hefest_sys::shells::which("hefest").is_some() {
            Some("hefest".to_string())
        } else {
            std::env::current_exe()
                .ok()
                .map(|e| e.display().to_string())
        };
        match store::create_project_brain(&root, &command.unwrap_or("hefest".into())) {
            Ok(c) if c.changed.is_empty() => self.say("This folder already has a brain".into(), cx),
            Ok(c) => {
                let files = c.changed.join(", ");
                self.say(
                    format!("Created the brain. Changed: {files}. Claude here now uses it."),
                    cx,
                );
                self.load_brain(cx);
            }
            Err(e) => self.warn(e, cx),
        }
    }

    /// Copies the notes that matter for the current file or selection.
    pub fn copy_context(&mut self, cx: &mut Context<Self>) {
        let mut text = self.brain.input.read(cx).text().to_string();
        if text.trim().is_empty()
            && let Some(e) = self.editor()
        {
            let e = e.read(cx);
            if let Some(rel) = e.path().and_then(|p| self.name_in_folder(p)) {
                text = rel.replace(['/', '.', '_', '-'], " ") + " ";
            }
            let code = e.selected_text().unwrap_or_default();
            text.extend(code.chars().take(2000));
        }
        if text.trim().is_empty() {
            text = self.changed_files().join(" ");
        }
        let Some(brain) = self.brain.brain.clone() else {
            self.say("The notes are still loading".into(), cx);
            return;
        };
        let budget = self.config.brain.budget_tokens.max(200);
        let pack = brain.pack(&self.query(&text, 8, cx), budget);
        if pack.notes.is_empty() {
            self.say("No notes matter here".into(), cx);
            return;
        }
        let n = pack.notes.len();
        cx.write_to_clipboard(ClipboardItem::new_string(pack.text));
        self.say(format!("Copied {n} notes. Paste them into an agent."), cx);
    }

    fn note_menu(&self, note: &Note) -> Vec<Choice> {
        let [gone, sent] = std::array::from_fn(|_| note.clone());
        let project = self.brain_dirs().is_some_and(|d| d.project().is_some());
        let mut menu = vec![Choice::new(
            "agent",
            "Send to an agent",
            move |w, window, cx| {
                let text = format!("{}\n\n{}", sent.title(), sent.text().trim());
                w.send_text(text, window, cx);
            },
        )];
        for (to, image, label) in [
            (Scope::Repo, "folder", "Move to the project brain"),
            (Scope::Global, "globe", "Move to the global brain"),
        ] {
            if note.scope == to || (to == Scope::Repo && !project) {
                continue;
            }
            let moved = note.clone();
            menu.push(Choice::new(image, label, move |w, _, cx| {
                let Some(dirs) = w.brain_dirs() else { return };
                match store::move_to(&dirs, &moved, to) {
                    Ok(_) => w.load_brain(cx),
                    Err(e) => w.warn(e, cx),
                }
            }));
        }
        menu.push(Choice::new("trash", "Delete…", move |w, window, cx| {
            let note = gone.clone();
            w.confirm(
                &format!("Delete “{}”?", note.title()),
                "This cannot be undone.",
                "Delete",
                move |w, _, cx| match store::delete(&note) {
                    Ok(()) => w.load_brain(cx),
                    Err(e) => w.warn(e, cx),
                },
                window,
                cx,
            );
        }));
        menu
    }

    // ---- drawing -----------------------------------------------------------------------

    fn note_row(&self, i: usize, note: &Note, why: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let stale = self.brain.stale.get(&note.id);
        let (path, menu) = (note.path.clone(), note.clone());
        let color = match note.kind {
            Kind::Note => t.dim,
            _ => t.steel,
        };
        let under = if why.is_empty() {
            hefest_brain::one_line(note.text(), 90)
        } else {
            why.to_string()
        };
        div()
            .id(("note", i))
            .flex()
            .flex_col()
            .flex_none()
            .justify_center()
            .h(px(t.size.tall_row))
            .px_2()
            .rounded_md()
            .hover(|d| d.bg(t.hover))
            .active(|d| d.bg(t.active))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(note.title().to_string()),
                    )
                    .when(stale.is_some(), |d| d.child(icon("warning", t.modified)))
                    .when(note.kind != Kind::Note, |d| {
                        d.child(chip(note.kind.label(), color, t))
                    }),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(under),
            )
            .when_some(stale, |d, why| {
                let why = format!("May be out of date: {}", why.join(", "));
                d.tooltip(tip(why, "", t))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_file(&path, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let menu = this.note_menu(&menu);
                    this.open_menu(e.position, menu, cx);
                }),
            )
            .into_any_element()
    }

    /// One brain: its name, how many notes it has, and the notes (or those found in it).
    fn brain_section(&self, scope: Scope, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let b = &self.brain;
        let notes = b.brain.as_ref().map_or(&[][..], |b| &b.notes);
        let dirs = self.brain_dirs();
        let exists = scope != Scope::Repo || dirs.as_ref().is_some_and(|d| d.project().is_some());
        let here = |i: &usize| notes.get(*i).is_some_and(|n| n.scope == scope);
        let of: Vec<(usize, &str)> = match &b.hits {
            Some(hits) => {
                let hits = hits.iter().filter(|(i, _)| here(i));
                hits.map(|(i, why)| (*i, why.as_str())).collect()
            }
            None => (0..notes.len()).filter(here).map(|i| (i, "")).collect(),
        };
        // Older versions of Hefest let agents propose notes. There is nothing new in it.
        if scope == Scope::Inbox && of.is_empty() {
            return Vec::new();
        }
        let (image, name, about) = match scope {
            Scope::Repo => (
                "folder",
                "Project brain",
                "For this folder, shared through git",
            ),
            Scope::Global => ("globe", "Global brain", "For every project on this Mac"),
            Scope::Inbox => ("note", "Proposed by agents", "Not used until you move them"),
        };
        let place = dirs.as_ref().and_then(|d| d.dir(scope)).map(|p| {
            let home = std::env::home_dir();
            match home.and_then(|h| p.strip_prefix(h).ok().map(|p| p.to_path_buf())) {
                Some(rest) => format!("~/{}", rest.display()),
                None => p.display().to_string(),
            }
        });
        let folded = b.folded.contains(&scope);
        let head = div()
            .id(SharedString::from(name))
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(px(t.size.row + 4.))
            .pl_1()
            .rounded_md()
            .hover(|d| d.bg(t.hover))
            .child(icon(if folded { "right" } else { "down" }, t.dim))
            .child(icon(image, t.dim))
            .child(
                div()
                    .flex_none()
                    .ml_0p5()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(
                div()
                    .flex_1()
                    .ml_1()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .when(exists, |d| d.child(of.len().to_string())),
            )
            .tooltip(tip(about, &place.unwrap_or_default(), t))
            .when(exists && scope != Scope::Inbox, |d| {
                let what = if scope == Scope::Repo {
                    "New project note"
                } else {
                    "New global note"
                };
                d.child(
                    icon_button("new-note", "plus", t)
                        .tooltip(tip(what, "", t))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.ask_note_in(scope, window, cx);
                        })),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let all = &mut this.brain.folded;
                match all.iter().position(|s| *s == scope) {
                    Some(i) => drop(all.remove(i)),
                    None => all.push(scope),
                }
                cx.notify();
            }));
        let mut rows = vec![head.into_any_element()];
        if folded {
            return rows;
        }
        let say = |text: &'static str| {
            div()
                .px_2()
                .pt_1()
                .pb_2()
                .text_color(t.dim)
                .child(text)
                .into_any_element()
        };
        let found = b.hits.is_some();
        match scope {
            _ if b.loading && notes.is_empty() => rows.push(say("Reading the notes…")),
            Scope::Repo if self.root.is_none() => {
                rows.push(say("Open a folder to see its brain."));
            }
            Scope::Repo if !exists => {
                rows.push(say(
                    "This folder has none yet. It keeps what the code does not say: decisions, \
                     traps, how things are done here. Claude reads it and adds to it.",
                ));
                rows.push(
                    div()
                        .flex()
                        .px_2()
                        .pb_2()
                        .child(
                            button("create-brain", "Create project brain", true, t)
                                .on_click(cx.listener(|this, _, _, cx| this.create_brain(cx))),
                        )
                        .into_any_element(),
                );
            }
            _ if of.is_empty() && found => rows.push(say("Nothing about this.")),
            Scope::Global if of.is_empty() => rows.push(say(
                "Nothing yet. Put here what holds in every project: your habits, your tools, how \
                 you like code written.",
            )),
            _ if of.is_empty() => rows.push(say("No notes yet. Add one with +.")),
            _ => {
                let rest = of.len().saturating_sub(SHOWN);
                for (i, why) in of.into_iter().take(SHOWN) {
                    rows.push(self.note_row(i, &notes[i], why, cx));
                }
                if rest > 0 {
                    let text = format!("{rest} more. Search to find them.");
                    rows.push(empty(text, t).px_2().into_any_element());
                }
            }
        }
        rows
    }

    pub fn draw_brain(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let b = &self.brain;
        let sections: Vec<_> = [Scope::Repo, Scope::Global, Scope::Inbox]
            .into_iter()
            .map(|s| self.brain_section(s, cx))
            .filter(|rows| !rows.is_empty())
            .map(|rows| div().flex().flex_col().flex_none().pb_3().children(rows))
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                crate::ui::panel_head("Brain", t).child(
                    icon_button("copy-notes", "copy", t)
                        .tooltip(tip("Copy the notes that matter here", "", t))
                        .on_click(cx.listener(|this, _, _, cx| this.copy_context(cx))),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .pb_2()
                    .child(field(&b.input, window, t, cx)),
            )
            .children(b.error.clone().map(|e| empty(e, t).text_color(t.removed)))
            .child(
                div()
                    .id("notes")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .overflow_y_scroll()
                    .children(sections),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_in_front_of_a_title() {
        assert_eq!(
            parse_new("Gotcha: No clock"),
            (Kind::Gotcha, "No clock".into())
        );
        assert_eq!(
            parse_new("API: how it works"),
            (Kind::Note, "API: how it works".into())
        );
    }
}
