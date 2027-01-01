//! Language servers for the open files: one per program, started when the first file it
//! checks opens; a file may have several (`hefest_lsp::servers`). Editors get the problems
//! they report, formatting, fixes and definitions.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures::channel::oneshot;
use gpui::{Context, Entity, Task, Window};
use hefest_core::config::lsp::{language_id, language_key};
use hefest_core::model::diagnostic::{Diagnostic, Severity, counts};
use hefest_core::model::offer::Offers;
use hefest_core::model::task;
use hefest_editor::complete::{Accepted, Ask};
use hefest_editor::document::Indent;
use hefest_lsp::client::OnEvent;
use hefest_lsp::make::{Made, Makers, Making};
#[cfg(test)]
use hefest_lsp::missing::Finds;
use hefest_lsp::missing::{Installs, Missing};
use hefest_lsp::needs::{self, Unready, Watch};
use hefest_lsp::position::unit_col;
use hefest_lsp::servers::{self, Fix, Folder, Launch};
use hefest_lsp::{Answer, Client, Encoding, Event, Pos, Rewrite};

use crate::base::actions::ShowProblems;
use crate::code::nav::Place;
use crate::views::editor::EditorView;
use crate::workspace::picker::{Choice, Source};
use crate::workspace::{Msg, Workspace};

/// Larger files are not checked.
const MAX_BYTES: usize = 8 * 1024 * 1024;

/// How long a server has to say where a name is defined, if the files do not say it.
const DEFINITION_TIME: Duration = Duration::from_secs(5);
/// How long formatting may hold up a save, and how long it may take when asked for.
const SAVE_TIME: Duration = Duration::from_secs(3);
const REWRITE_TIME: Duration = Duration::from_secs(20);

/// An open file.
struct Open {
    /// The servers it went to, and the version they have.
    servers: Vec<String>,
    version: u64,
    formatter: Option<String>,
    fixer: Option<(String, Fix)>,
    /// By the server that found them.
    problems: BTreeMap<String, Vec<Diagnostic>>,
    /// Its project is not set up: not all its problems are real.
    unready: Option<Unready>,
}

/// A request a server has not answered yet.
pub enum Asked {
    /// Where a name is defined, by the number of the lookup (`nav.rs`).
    Definition(u64),
    Rewrite {
        editor: Entity<EditorView>,
        version: u64,
        fix: bool,
        /// A save that waits for it.
        then: Option<oneshot::Sender<()>>,
    },
    Suggestions {
        editor: Entity<EditorView>,
        server: String,
        ask: Ask,
        /// The line it was asked in, as it was.
        line: String,
    },
    /// About a suggestion of a list (`Lsp::offered`), which may be in the text already.
    More {
        editor: Entity<EditorView>,
        of: Of,
        id: usize,
        done: Option<Accepted>,
    },
    Info {
        editor: Entity<EditorView>,
        at: usize,
        by_key: bool,
        left: Rc<Cell<usize>>,
    },
}

/// The list a suggestion is on: the editor and the question it answers.
pub type Of = (gpui::EntityId, u64);

/// What the servers suggested last.
#[derive(Default)]
pub struct Offered {
    pub of: Option<Of>,
    /// The suggestions by their number: which server knows them, and as what.
    pub items: Vec<(String, serde_json::Value)>,
    /// One of them is being asked about.
    pub telling: bool,
}

#[derive(Default)]
pub struct Lsp {
    /// By program and arguments: the program's name and its client.
    pub servers: HashMap<String, (String, Client)>,
    /// What has no server, and servers that failed: told once.
    skipped: HashSet<String>,
    /// The projects of which was said that they are not set up.
    told: HashSet<String>,
    /// What a command could put right, for the user to say so.
    pub offers: Offers,
    pub installs: Installs,
    open: HashMap<PathBuf, Open>,
    problems: HashMap<PathBuf, Arc<Vec<Diagnostic>>>,
    asked: HashMap<u64, Asked>,
    token: u64,
    pub offered: Offered,
    /// The folders something was not started for because they are not trusted.
    pub held: BTreeSet<PathBuf>,
    /// Gets the build settings some projects lack.
    makers: Makers,
    watch: Watch,
    /// The next look at what the projects have is due.
    looking: bool,
    /// Counts the resets: what servers from before one still say is dropped.
    pub run: u64,
    /// Tests start servers with this instead.
    #[cfg(test)]
    pub fake: Option<hefest_lsp::fake::Server>,
    /// What programs there are in a test.
    #[cfg(test)]
    pub there: Option<Finds>,
    /// What they said: a test's window cannot be woken from another thread.
    #[cfg(test)]
    pub heard: Arc<std::sync::Mutex<Vec<(u64, String, Event)>>>,
}

impl Lsp {
    /// The running servers of an open file.
    pub fn of(&self, path: &Path) -> impl Iterator<Item = (&String, &Client)> {
        let ids = self.open.get(path).into_iter().flat_map(|o| &o.servers);
        ids.filter_map(|id| Some((id, &self.servers.get(id)?.1)))
    }

    /// Whether a file has servers, none of which can tell anything yet.
    pub fn starts(&self, path: &Path) -> bool {
        let mut all = self.of(path).peekable();
        all.peek().is_some() && all.all(|(_, c)| !c.is_ready())
    }

    /// Forgets everything; servers stop as their clients drop.
    fn reset(&mut self) {
        self.servers.clear();
        self.skipped.clear();
        self.installs.look_again();
        self.offers.look_again();
        self.open.clear();
        self.problems.clear();
        self.asked.clear();
        self.offered = Offered::default();
        self.held.clear();
        self.watch.clear();
        self.run += 1;
    }

    /// Starts it, unless it runs or has failed. Whether it runs.
    fn start(&self, server: &Launch, root: &Path, on_event: OnEvent) -> std::io::Result<Client> {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            let (heard, id, run) = (self.heard.clone(), server.id.clone(), self.run);
            let hear = move |event| heard.lock().unwrap().push((run, id.clone(), event));
            return Ok(fake.connect(root, Box::new(hear)));
        }
        Client::spawn(server, root, on_event)
    }

    /// Finds a program.
    fn finds(&self) -> hefest_lsp::missing::Finds {
        #[cfg(test)]
        {
            let fake = self.fake.is_some();
            let all = move |program: &str| fake.then(|| PathBuf::from(program));
            self.there.clone().unwrap_or_else(|| Arc::new(all))
        }
        #[cfg(not(test))]
        Arc::new(hefest_sys::shells::which_tool)
    }
}

impl Workspace {
    /// Keeps servers in step with the open files. Runs after every edit.
    pub fn sync_lsp(&mut self, cx: &mut Context<Self>) {
        if self.root.is_none() || !self.config.lsp.enabled {
            return;
        }
        let mut seen = HashSet::new();
        let editors: Vec<_> = self.editors().cloned().collect();
        for e in editors {
            let (path, lang, version, text) = {
                let doc = e.read(cx).doc();
                (
                    doc.path.clone(),
                    doc.lang,
                    doc.version(),
                    doc.text().clone(),
                )
            };
            let (Some(path), Some(lang)) = (path, lang) else {
                continue;
            };
            // Each folder has servers of its own.
            let root = match self.index.places().of(&path) {
                Some(place) if text.len_bytes() <= MAX_BYTES => place.path.clone(),
                _ => continue,
            };
            seen.insert(path.clone());
            let sent = i64::try_from(version).unwrap_or(i64::MAX);
            if let Some(open) = self.lsp.open.get_mut(&path) {
                if open.version != version {
                    open.version = version;
                    let text = text.to_string();
                    for (_, client) in self.lsp.of(&path) {
                        client.change(&path, sent, &text);
                    }
                }
                continue;
            }
            let key = language_key(lang.name());
            let which = self.lsp.finds();
            let made = self.paths.as_ref().map(|p| p.state_dir.join("made"));
            let folder = Folder {
                root: &root,
                trusted: self.trusts.yes(&root),
                made: made.as_deref(),
            };
            let plan = servers::plan(
                &self.config.lsp,
                &self.plugins,
                &key,
                &path,
                &*which,
                folder,
            );
            let plan = match self.root.as_ref() == Some(&root) {
                true => plan,
                false => plan.for_folder(&root),
            };
            if plan.held {
                self.lsp.held.insert(root.clone());
            }
            for m in plan.missing {
                if self.lsp.skipped.insert(m.what.clone()) {
                    self.tell_missing(m, lang.name(), cx);
                }
            }
            if let Some(said) = plan.making.and_then(|m| self.want_settings(&m, &path)) {
                self.say(said, cx);
            }
            self.lsp.watch.opened(&self.plugins, &key, &path, &root);
            let text = text.to_string();
            let mut ids = Vec::new();
            for server in plan.servers {
                if self.start_server(&server, &root, lang.name(), cx)
                    && let Some((_, client)) = self.lsp.servers.get(&server.id)
                {
                    client.open(&path, language_id(&key), sent, &text);
                    ids.push(server.id);
                }
            }
            let open = Open {
                servers: ids,
                version,
                formatter: plan.formatter,
                fixer: plan.fixer,
                problems: BTreeMap::new(),
                unready: plan.unready,
            };
            self.lsp.open.insert(path, open);
        }
        let gone = self.lsp.open.keys().filter(|p| !seen.contains(*p));
        for path in gone.cloned().collect::<Vec<_>>() {
            for (_, client) in self.lsp.of(&path) {
                client.close(&path);
            }
            self.lsp.open.remove(&path);
            self.lsp.problems.remove(&path);
            self.lsp.watch.closed(&path);
        }
        self.look_soon(cx);
        self.ask_trust_if_needed(cx);
    }

    fn want_settings(&mut self, making: &Making, file: &Path) -> Option<String> {
        if !self.lsp.makers.ready() {
            let send = self.send.clone();
            self.lsp.makers = Makers::new(move |made| {
                let _ = send.unbounded_send(Msg::Made(made));
            });
        }
        self.lsp.makers.want(making, file)
    }

    pub fn on_made(&mut self, made: Made, cx: &mut Context<Self>) {
        let then = self.lsp.makers.on_made(made);
        if let Some(said) = then.say {
            self.warn(said, cx);
        }
        if then.restart {
            self.start_lsp_again(cx);
        }
    }

    /// A file was changed, here or by a program.
    pub fn lsp_file_changed(&mut self, path: &Path) {
        self.lsp.makers.saved(path);
    }

    /// Looks every now and then whether the projects are set up now.
    fn look_soon(&mut self, cx: &mut Context<Self>) {
        let files = self.lsp.watch.files();
        let waits = self.lsp.installs.waits() || self.lsp.makers.any();
        if self.lsp.looking || (files.is_empty() && !waits) {
            return;
        }
        self.lsp.looking = true;
        let timer = cx.background_executor().timer(needs::LOOK);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                let (plugins, run) = (this.plugins.clone(), this.lsp.run);
                let files = this.lsp.watch.files();
                let finds = this.lsp.finds();
                let there = this.lsp.installs.look(finds);
                this.job(
                    move || (needs::look_at_all(&plugins, files), there()),
                    move |this, (looks, there), _, cx| {
                        this.lsp.looking = false;
                        this.lsp.makers.look();
                        if let Some(said) = this.lsp.installs.there(&there) {
                            this.say(said, cx);
                            this.start_lsp_again(cx);
                        }
                        // What was looked at may be another folder's by now.
                        if this.lsp.run == run && this.lsp.watch.changed(looks) {
                            this.start_lsp_again(cx);
                        }
                        this.look_soon(cx);
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// What the user can run so that the open files are checked, once for each project.
    pub fn installs(&self) -> Vec<task::Task> {
        let open = self.lsp.open.values();
        let all = open.filter_map(|o| Some(o.unready.as_ref()?.install.as_ref()?.task()));
        let all = all.chain(self.lsp.installs.tasks());
        let all = all.map(|t| (t.slot.clone(), t));
        let all: BTreeMap<String, task::Task> = all.collect();
        all.into_values().collect()
    }

    /// Ends every server, and what gets settings for them, and starts those that may run.
    pub fn restart_lsp(&mut self, cx: &mut Context<Self>) {
        self.lsp.makers = Makers::default();
        self.lsp.told.clear();
        self.lsp.offers = Offers::default();
        self.lsp.installs = Installs::default();
        self.start_lsp_again(cx);
    }

    fn start_lsp_again(&mut self, cx: &mut Context<Self>) {
        self.lsp.reset();
        for e in self.editors().cloned().collect::<Vec<_>>() {
            e.update(cx, |e, cx| {
                e.problems = Arc::default();
                e.assist.problems_changed();
                cx.notify();
            });
        }
        self.sync_lsp(cx);
    }

    /// Asks once, when something waits for the answer.
    fn ask_trust_if_needed(&mut self, cx: &mut Context<Self>) {
        let mut held = self.lsp.held.iter();
        let open = |f: &&PathBuf| self.trusts.answer(f).is_none() && !self.trust_asked.contains(*f);
        let Some(folder) = held.find(open).cloned() else {
            return;
        };
        self.trust_asked.insert(folder.clone());
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| this.ask_trust(folder, window, cx))
            });
        })
        .detach();
    }

    /// Whether the server runs, now if not before.
    fn start_server(
        &mut self,
        server: &Launch,
        root: &Path,
        language: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.lsp.servers.contains_key(&server.id) {
            return true;
        }
        if self.lsp.skipped.contains(&server.id) {
            return false;
        }
        let (send, id, run) = (self.send.clone(), server.id.clone(), self.lsp.run);
        let on_event: OnEvent = Box::new(move |event| {
            let _ = send.unbounded_send(Msg::Lsp(run, id.clone(), event));
        });
        match self.lsp.start(server, root, on_event) {
            Ok(client) => {
                if let Some(p) = &self.paths {
                    client.keep_sources(p.state_dir.join("sources"));
                }
                let known = (server.name.clone(), client);
                self.lsp.servers.insert(server.id.clone(), known);
                self.lsp.installs.started(server, root, language);
                true
            }
            Err(e) => {
                self.lsp.skipped.insert(server.id.clone());
                self.warn(format!("Could not start {}: {e}", server.name), cx);
                false
            }
        }
    }

    pub fn lsp_saved(&self, path: &Path) {
        for (_, client) in self.lsp.of(path) {
            client.save(path);
        }
    }

    pub fn on_lsp(&mut self, run: u64, server: String, event: Event, cx: &mut Context<Self>) {
        if run != self.lsp.run {
            return;
        }
        match event {
            Event::Answered { token, answer } => {
                self.on_answer(token, answer, cx);
                return;
            }
            Event::Diagnostics {
                path,
                encoding,
                items,
                ..
            } => {
                let unready = self.lsp.open.get(&path).and_then(|o| o.unready.clone());
                let (items, hidden) = match &unready {
                    Some(u) => u.real(&server, items),
                    None => (items, false),
                };
                let mut all = self.editors();
                let Some(first) = all.find(|e| e.read(cx).path() == Some(&path)) else {
                    return;
                };
                let found = hefest_lsp::problems(first.read(cx).doc().text(), encoding, &items);
                drop(all);
                if let Some(open) = self.lsp.open.get_mut(&path) {
                    open.problems.insert(server, found);
                    self.show_problems(&path, cx);
                }
                if let Some(unready) = unready.filter(|_| hidden) {
                    self.tell_unready(&unready, cx);
                }
            }
            Event::Exited(why) => {
                let Some((name, _)) = self.lsp.servers.remove(&server) else {
                    return;
                };
                match self.lsp.installs.stopped(&server, &why) {
                    Some((missing, language)) => self.tell_missing(missing, &language, cx),
                    None => self.warn(format!("{name} stopped: {why}"), cx),
                }
                let mut files = Vec::new();
                for (path, open) in &mut self.lsp.open {
                    if open.problems.remove(&server).is_some() {
                        files.push(path.clone());
                    }
                }
                self.lsp.skipped.insert(server);
                for path in files {
                    self.show_problems(&path, cx);
                }
            }
        }
        // It may have just started: what it can do is known now.
        let editors: Vec<_> = self.editors().cloned().collect();
        for e in &editors {
            self.tune_typing(e, cx);
        }
        cx.notify();
    }

    /// Says once for a project why not all is shown.
    fn tell_unready(&mut self, unready: &Unready, cx: &mut Context<Self>) {
        if self.lsp.makers.busy(&unready.folder) {
            return;
        }
        match unready.offer() {
            Some(offer) => self.offer(offer, cx),
            None if self.lsp.told.insert(unready.what()) => self.warn(unready.text.clone(), cx),
            None => {}
        }
    }

    fn tell_missing(&mut self, missing: Missing, language: &str, cx: &mut Context<Self>) {
        let text = missing.text.clone();
        match self.lsp.installs.missing(missing, language) {
            Some(offer) => self.offer(offer, cx),
            None => self.say(text, cx),
        }
    }

    /// From now on they are looked for every now and then: installing takes as long as it takes.
    pub fn await_installs(&mut self, cx: &mut Context<Self>) {
        self.lsp.installs.wait();
        self.look_soon(cx);
    }

    /// Gives a file's editors what all its servers found.
    fn show_problems(&mut self, path: &PathBuf, cx: &mut Context<Self>) {
        let Some(open) = self.lsp.open.get(path) else {
            return;
        };
        let mut all: Vec<Diagnostic> = open.problems.values().flatten().cloned().collect();
        all.sort_by_key(|d| (d.start, d.severity));
        let all = Arc::new(all);
        self.lsp.problems.insert(path.clone(), all.clone());
        let editors: Vec<_> = self.editors().cloned().collect();
        for e in editors {
            e.update(cx, |e, cx| {
                if e.path() == Some(path) {
                    e.problems = all.clone();
                    e.assist.problems_changed();
                    cx.notify();
                }
            });
        }
    }

    // ---- requests ----------------------------------------------------------------------

    /// Remembers a request; it counts as failed after `time`.
    pub fn asking(&mut self, asked: Asked, time: Duration, cx: &mut Context<Self>) -> u64 {
        self.lsp.token += 1;
        let token = self.lsp.token;
        self.lsp.asked.insert(token, asked);
        let timer = cx.background_executor().timer(time);
        cx.spawn(async move |this, cx| {
            timer.await;
            let late = Answer::Failed("it takes too long".into());
            let _ = this.update(cx, |this, cx| this.on_answer(token, late, cx));
        })
        .detach();
        token
    }

    /// Asks the servers where the name at `here` is defined. How many were asked.
    pub fn ask_definition(&mut self, here: &Place, cx: &mut Context<Self>) -> usize {
        self.sync_lsp(cx);
        let (path, line, col) = here;
        let text = self.editor().map(|e| e.read(cx).doc().text().clone());
        let Some(text) = text.filter(|t| *line < t.len_lines()) else {
            return 0;
        };
        let text = text.line(*line).to_string();
        let able = self.lsp.of(path).filter(|(_, c)| c.can_define());
        let ids: Vec<String> = able.map(|(id, _)| id.clone()).collect();
        for id in &ids {
            let asked = Asked::Definition(self.lookup());
            let token = self.asking(asked, DEFINITION_TIME, cx);
            if let Some((_, client)) = self.lsp.servers.get(id) {
                let at = Pos {
                    line: u32::try_from(*line).unwrap_or(u32::MAX),
                    character: unit_col(&text, *col, client.encoding()),
                };
                client.define(token, path, at);
            }
        }
        ids.len()
    }

    /// The commands: format the file in front, or fix it.
    pub fn rewrite_file(&mut self, fix: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().cloned() else {
            self.say("Open a file first".into(), cx);
            return;
        };
        if !self.ask_rewrite(&editor, fix, None, cx) {
            let text = if fix {
                "No linter here fixes this file. ESLint and Ruff do, where a project has them."
            } else {
                "Nothing here formats this file: the project has no Prettier or Ruff, and no \
                 language server that does is running."
            };
            self.say(text.into(), cx);
        }
    }

    /// Saves a file, formatted first if the settings say so.
    pub fn save(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) -> Task<bool> {
        if self.config.editor.format_on_save {
            let (done, wait) = oneshot::channel();
            if self.ask_rewrite(editor, false, Some(done), cx) {
                let editor = editor.clone();
                return cx.spawn(async move |_, cx| {
                    // Half-written code cannot be formatted, and is saved as it is.
                    let _ = wait.await;
                    editor.update(cx, |e, cx| e.save(cx)).await
                });
            }
        }
        editor.update(cx, |e, cx| e.save(cx))
    }

    /// Asks for the file formatted or fixed. `false` when nothing does that.
    fn ask_rewrite(
        &mut self,
        editor: &Entity<EditorView>,
        fix: bool,
        then: Option<oneshot::Sender<()>>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_lsp(cx);
        let (path, version, indent, lines) = {
            let doc = editor.read(cx).doc();
            let Some(path) = doc.path.clone() else {
                return false;
            };
            (path, doc.version(), doc.indent, doc.text().len_lines())
        };
        let Some(open) = self.lsp.open.get(&path) else {
            return false;
        };
        let how = open.fixer.as_ref().filter(|_| fix);
        let named = match how {
            Some((id, _)) => Some(id),
            None => open.formatter.as_ref().filter(|_| !fix),
        };
        let how = how.map(|(_, how)| how.clone());
        let runs = |id: &&String| self.lsp.servers.contains_key(*id);
        let server = named.filter(runs).or_else(|| {
            let mut able = self.lsp.of(&path).filter(|(_, c)| c.can_format());
            able.next().map(|(id, _)| id).filter(|_| !fix)
        });
        let Some(server) = server.cloned() else {
            return false;
        };
        let time = if then.is_some() {
            SAVE_TIME
        } else {
            REWRITE_TIME
        };
        let asked = Asked::Rewrite {
            editor: editor.clone(),
            version,
            fix,
            then,
        };
        let token = self.asking(asked, time, cx);
        if let Some((_, client)) = self.lsp.servers.get(&server) {
            if let Some(how) = &how {
                client.fix(token, &path, how, lines);
            } else {
                let (size, spaces) = match indent {
                    Indent::Tabs => (4, false),
                    Indent::Spaces(n) => (usize::from(n), true),
                };
                client.format(token, &path, size, spaces);
            }
        }
        true
    }

    fn on_answer(&mut self, token: u64, answer: Answer, cx: &mut Context<Self>) {
        match self.lsp.asked.remove(&token) {
            // The first place anyone names is taken.
            Some(Asked::Definition(lookup)) => match answer {
                Answer::Places(encoding, places) if !places.is_empty() => {
                    if let Some((word, here)) = self.server_knows(lookup) {
                        self.show_places(word, here, encoding, places, cx);
                    }
                }
                _ => {
                    let window = self.window;
                    cx.spawn(async move |this, cx| {
                        let _ = window.update(cx, |_, window, cx| {
                            this.update(cx, |this, cx| this.server_gave_up(lookup, window, cx))
                        });
                    })
                    .detach();
                }
            },
            Some(Asked::Rewrite {
                editor,
                version,
                fix,
                then,
            }) => {
                let done = self.rewrite(&editor, version, answer, fix, cx);
                match (then, done) {
                    // The save says what there is to say.
                    (Some(then), _) => drop(then.send(())),
                    (None, Ok(text)) => self.say(text, cx),
                    (None, Err(text)) => self.warn(text, cx),
                }
            }
            Some(Asked::Suggestions {
                editor,
                server,
                ask,
                line,
            }) => self.on_suggestions(&editor, server, ask, &line, answer, cx),
            Some(Asked::More {
                editor,
                of,
                id,
                done,
            }) => self.on_more(&editor, of, id, done, answer, cx),
            Some(Asked::Info {
                editor,
                at,
                by_key,
                left,
            }) => self.on_info(&editor, at, by_key, &left, answer, cx),
            None => {}
        }
    }

    /// Puts a server's edits into the file. What to tell.
    fn rewrite(
        &mut self,
        editor: &Entity<EditorView>,
        version: u64,
        answer: Answer,
        fix: bool,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let (old, now, name) = {
            let doc = editor.read(cx).doc();
            (doc.text().to_string(), doc.version(), doc.display_name())
        };
        let Rewrite { changes, said } =
            hefest_lsp::rewrite(&name, fix, &old, now != version, answer)?;
        if !changes.is_empty() {
            editor.update(cx, |e, cx| e.rewrite(changes, cx));
        }
        Ok(said)
    }

    /// Definitions a server named, with the lines they are on.
    fn show_places(
        &mut self,
        word: String,
        here: Place,
        encoding: Encoding,
        mut places: Vec<(PathBuf, Pos)>,
        cx: &mut Context<Self>,
    ) {
        let folders = self.index.places().clone();
        let all = folders.all();
        places.retain(|(p, _)| all.iter().any(|f| !hefest_lsp::uri::elsewhere(p, &f.path)));
        // Open files as they are now; the rest from disk.
        let open: HashMap<PathBuf, String> = self
            .editors()
            .filter_map(|e| {
                let doc = e.read(cx).doc();
                Some((doc.path.clone()?, doc.text().to_string()))
            })
            .collect();
        let (name, lookup) = (word.clone(), self.lookup());
        self.job(
            move || hefest_lsp::places(places, encoding, &name, &folders, &open),
            move |this, found, window, cx| {
                if this.lookup() == lookup {
                    this.on_definitions(word, here, found, window, cx);
                }
            },
            cx,
        );
    }

    /// Errors and warnings in the open files.
    pub fn problem_counts(&self) -> (usize, usize) {
        self.lsp.problems.values().fold((0, 0), |(e, w), d| {
            let (a, b, _) = counts(d);
            (e + a, w + b)
        })
    }

    pub fn pick_problem(&mut self, _: &ShowProblems, window: &mut Window, cx: &mut Context<Self>) {
        let mut all: Vec<(&PathBuf, &Diagnostic)> = self
            .lsp
            .problems
            .iter()
            .flat_map(|(p, d)| d.iter().map(move |d| (p, d)))
            .collect();
        all.sort_by_key(|(p, d)| (d.severity, *p, d.start));
        if all.is_empty() {
            self.say("No problems in the open files".into(), cx);
            return;
        }
        let choices = all
            .into_iter()
            .map(|(path, d)| {
                let image = if d.severity == Severity::Error {
                    "error"
                } else {
                    "warning"
                };
                let (to, (line, col)) = (path.clone(), d.start);
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                Choice::new(image, d.summary(), move |w, window, cx| {
                    w.push_nav(cx);
                    w.open_at(&to, line, col, window, cx);
                })
                .hint(format!("{name}:{}", line + 1))
            })
            .collect();
        self.open_picker("Problems", Source::Choices(choices), window, cx);
    }
}
