//! Language servers for the open files: one per server program in the workspace, started
//! when the first file it checks opens; a file may have several (`hefest_lsp::servers`). Documents are kept in step after every update
//! (full text), saves are announced (rust-analyzer runs `cargo check` then), and the
//! problems servers publish go to the editors showing those files.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use hefest_core::PaneId;
use hefest_core::config::lsp::{language_id, language_key};
use hefest_core::model::diagnostic::Diagnostic;
use hefest_core::model::find::Hit;
use hefest_core::model::task::Task;
use hefest_editor::complete::{Accepted, Ask};
use hefest_editor::document::Indent;
use hefest_editor::{DocId, Selection};
use hefest_lsp::client::OnEvent;
use hefest_lsp::make::{Made, Makers, Making};
use hefest_lsp::missing::{Finds, Installs, Missing};
use hefest_lsp::needs::{self, Unready, Watch};
use hefest_lsp::position::unit_col;
use hefest_lsp::servers::{self, Fix, Folder, Launch};
use hefest_lsp::{Answer, Client, Encoding, Event, Pos, RawDiagnostic, Rewrite};
use hefest_tui_state::StatusLevel;
use hefest_tui_view::PaneMsg;

use super::App;
use super::assist::{Of, Offered};
use super::nav::{Definition, Location};
use crate::services::AppMsg;

/// Larger documents are not sent to servers.
const MAX_BYTES: usize = 8 * 1024 * 1024;

/// How long a server has to say where a name is defined, if the files do not say it.
const DEFINITION_TIME: Duration = Duration::from_secs(5);
/// How long formatting may hold up a save, and how long it may take when asked for.
const SAVE_TIME: Duration = Duration::from_secs(3);
const REWRITE_TIME: Duration = Duration::from_secs(20);

/// Starts a server: the real one runs a program; tests connect a fake.
pub type Connect = Box<dyn Fn(&Launch, &Path, OnEvent) -> io::Result<Client>>;

/// An open document.
struct Open {
    /// The servers it went to, and the version they have.
    servers: Vec<String>,
    version: u64,
    formatter: Option<String>,
    fixer: Option<(String, Fix)>,
    /// Its project is not set up: not all its problems are real.
    unready: Option<Unready>,
}

#[derive(Default)]
struct Problems {
    /// As each server sent them.
    by_server: BTreeMap<String, (Encoding, Vec<RawDiagnostic>)>,
    /// When they changed.
    generation: u64,
}

/// What to do once a file is rewritten.
pub(super) enum Then {
    Tell,
    /// Save it, then close this pane.
    Save {
        close: Option<PaneId>,
    },
}

/// A request a server has not answered yet.
pub(super) enum Asked {
    /// Where a name is defined, by the number of the lookup (`nav.rs`).
    Definition(u64),
    Rewrite {
        id: DocId,
        version: u64,
        then: Then,
        fix: bool,
    },
    Suggestions {
        pane: PaneId,
        server: String,
        ask: Ask,
        /// The line it was asked in, as it was.
        line: String,
    },
    /// About a suggestion of a list, which may be in the text already.
    More {
        of: Of,
        id: usize,
        done: Option<Accepted>,
    },
    Info {
        pane: PaneId,
        at: usize,
        by_key: bool,
        left: Rc<Cell<usize>>,
    },
}

struct Server {
    client: Client,
    /// The program's name, for messages.
    name: String,
}

#[derive(Default)]
pub struct Lsp {
    /// Running servers by program and arguments (several languages may share one).
    servers: HashMap<String, Server>,
    /// What has no server to run (told once), and servers that failed.
    skipped: HashSet<String>,
    /// The projects of which was said that they are not set up.
    told: HashSet<String>,
    pub(super) installs: Installs,
    /// What programs there are in a test.
    #[cfg(test)]
    pub there: Option<Finds>,
    /// Gets the build settings some projects lack, and where they are kept.
    pub(super) makers: Makers,
    pub(super) made: Option<PathBuf>,
    watch: Watch,
    /// The next look at what the projects have is due.
    looking: bool,
    open: HashMap<PathBuf, Open>,
    problems: HashMap<PathBuf, Problems>,
    generation: u64,
    asked: HashMap<u64, Asked>,
    token: u64,
    /// What each editor pane was last sent: its file and that file's generation.
    sent: HashMap<PaneId, (PathBuf, u64)>,
    /// What each editor pane knows of its servers: whether to suggest, and their signs.
    tuned: HashMap<PaneId, (bool, String)>,
    pub(super) offered: Offered,
    /// The folders something was not started for because they are not trusted.
    pub(super) held: BTreeSet<PathBuf>,
    /// Counts the resets: what servers from before one still say is dropped.
    run: u64,
    connect: Option<Connect>,
    /// Where the source is kept that only a server has.
    pub(super) sources: Option<PathBuf>,
}

impl std::fmt::Debug for Lsp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lsp")
            .field("servers", &self.servers.keys().collect::<Vec<_>>())
            .field("open", &self.open.len())
            .finish_non_exhaustive()
    }
}

impl Lsp {
    /// Tests start servers through `connect` (without it, tests start none).
    #[cfg(test)]
    pub fn with_connect(connect: Connect) -> Self {
        Lsp {
            connect: Some(connect),
            ..Lsp::default()
        }
    }

    /// Finds a program.
    fn finds(&self) -> Finds {
        #[cfg(test)]
        if let Some(there) = &self.there {
            return there.clone();
        }
        match self.connect.is_some() {
            true => Arc::new(|program: &str| Some(PathBuf::from(program))),
            false => Arc::new(hefest_sys::shells::which_tool),
        }
    }

    /// How many problems of a file are known, once a server has said so.
    #[cfg(test)]
    pub fn shown(&self, path: &Path) -> Option<usize> {
        let all = &self.problems.get(path)?.by_server;
        Some(all.values().map(|(_, items)| items.len()).sum())
    }

    /// Whether a file has servers, none of which can tell anything yet.
    pub(super) fn starts(&self, path: &Path) -> bool {
        let mut all = self.of(path).peekable();
        all.peek().is_some() && all.all(|s| !s.client.is_ready())
    }

    /// The running servers of an open file.
    fn of(&self, path: &Path) -> impl Iterator<Item = &Server> {
        let ids = self.open.get(path).into_iter().flat_map(|o| &o.servers);
        ids.filter_map(|id| self.servers.get(id))
    }

    /// The ids of a file's servers that can do something.
    pub(super) fn ids(&self, path: &Path, can: impl Fn(&Client) -> bool) -> Vec<String> {
        let ids = self.open.get(path).into_iter().flat_map(|o| &o.servers);
        let able = ids.filter(|id| self.client(id).is_some_and(&can));
        able.cloned().collect()
    }

    /// A pane is gone; another one may get its id.
    pub(super) fn forget_pane(&mut self, pane: PaneId) {
        self.tuned.remove(&pane);
        self.sent.remove(&pane);
    }

    pub(super) fn client(&self, id: &str) -> Option<&Client> {
        self.servers.get(id).map(|s| &s.client)
    }

    /// Forgets everything (a new workspace); servers stop as their clients drop.
    pub fn reset(&mut self) {
        self.makers = Makers::default();
        self.told.clear();
        self.installs = Installs::default();
        self.start_again();
    }

    /// Ends the servers; those that are needed start with the next update.
    fn start_again(&mut self) {
        self.installs.look_again();
        *self = Lsp {
            connect: self.connect.take(),
            sources: self.sources.take(),
            made: self.made.take(),
            makers: std::mem::take(&mut self.makers),
            told: std::mem::take(&mut self.told),
            installs: std::mem::take(&mut self.installs),
            #[cfg(test)]
            there: self.there.take(),
            looking: self.looking,
            // Late answers must not be taken for new ones.
            token: self.token,
            run: self.run + 1,
            ..Lsp::default()
        };
    }
}

impl App {
    /// Keeps servers in step with the open documents. Runs after every update.
    pub(super) fn sync_lsp(&mut self) {
        if !self.state.config.lsp.enabled || (cfg!(test) && self.lsp.connect.is_none()) {
            return;
        }
        let mut seen = HashSet::new();
        let docs: Vec<_> = self.docs.all().cloned().collect();
        for doc in docs {
            let d = doc.borrow();
            let (Some(path), Some(lang)) = (d.path.clone(), d.lang) else {
                continue;
            };
            // Each folder has servers of its own.
            let root = match self.index.places().of(&path) {
                Some(place) if d.text().len_bytes() <= MAX_BYTES => place.path.clone(),
                _ => continue,
            };
            seen.insert(path.clone());
            let version = d.version();
            let lsp_version = i64::try_from(version).unwrap_or(i64::MAX);
            if let Some(open) = self.lsp.open.get_mut(&path) {
                if open.version != version {
                    open.version = version;
                    let text = d.text().to_string();
                    for s in open
                        .servers
                        .iter()
                        .filter_map(|id| self.lsp.servers.get(id))
                    {
                        s.client.change(&path, lsp_version, &text);
                    }
                }
                continue;
            }
            let key = language_key(lang.name());
            let text = d.text().to_string();
            drop(d);
            let finds = self.lsp.finds();
            let made = self.lsp.made.clone();
            let folder = Folder {
                root: &root,
                trusted: self.trusts.yes(&root),
                made: made.as_deref(),
            };
            let plan = servers::plan(
                &self.state.config.lsp,
                &self.state.plugins,
                &key,
                &path,
                &*finds,
                folder,
            );
            let plan = match root == self.index.root() {
                true => plan,
                false => plan.for_folder(&root),
            };
            if plan.held {
                self.lsp.held.insert(root.clone());
            }
            for m in plan.missing {
                if self.lsp.skipped.insert(m.what.clone()) {
                    self.tell_missing(m, lang.name());
                }
            }
            if let Some(said) = plan.making.and_then(|m| self.want_settings(&m, &path)) {
                self.set_status(said, StatusLevel::Info);
            }
            let plugins = &self.state.plugins;
            self.lsp.watch.opened(plugins, &key, &path, &root);
            let mut ids = Vec::new();
            for launch in plan.servers {
                if self.start_server(&launch, &root, lang.name())
                    && let Some(s) = self.lsp.servers.get(&launch.id)
                {
                    s.client.open(&path, language_id(&key), lsp_version, &text);
                    ids.push(launch.id);
                }
            }
            let open = Open {
                servers: ids,
                version,
                formatter: plan.formatter,
                fixer: plan.fixer,
                unready: plan.unready,
            };
            self.lsp.open.insert(path, open);
        }
        // Closed documents.
        let closed: Vec<PathBuf> = self
            .lsp
            .open
            .keys()
            .filter(|p| !seen.contains(*p))
            .cloned()
            .collect();
        for path in closed {
            if let Some(open) = self.lsp.open.remove(&path) {
                for s in open
                    .servers
                    .iter()
                    .filter_map(|id| self.lsp.servers.get(id))
                {
                    s.client.close(&path);
                }
            }
            self.lsp.problems.remove(&path);
            self.lsp.watch.closed(&path);
        }
        self.state.installs = self.installs();
        self.look_soon();
        self.push_problems();
        self.tune_typing();
        self.ask_trust_if_needed();
    }

    fn want_settings(&mut self, making: &Making, file: &Path) -> Option<String> {
        if !self.lsp.makers.ready() {
            let tx = self.msg_tx.clone();
            self.lsp.makers = Makers::new(move |made| {
                let _ = tx.send(AppMsg::Made(made));
            });
        }
        self.lsp.makers.want(making, file)
    }

    pub(super) fn on_made(&mut self, made: Made) {
        let then = self.lsp.makers.on_made(made);
        if let Some(said) = then.say {
            self.set_status(said, StatusLevel::Warn);
        }
        if then.restart {
            self.start_lsp_again();
        }
    }

    /// Looks every now and then whether the projects are set up now.
    fn look_soon(&mut self) {
        let files = self.lsp.watch.files();
        if self.lsp.looking
            || (files.is_empty() && !self.lsp.makers.any() && !self.lsp.installs.waits())
        {
            return;
        }
        self.lsp.looking = true;
        let (tx, run) = (self.msg_tx.clone(), self.lsp.run);
        let plugins = self.state.plugins.clone();
        let there = self.lsp.installs.look(self.lsp.finds());
        tokio::spawn(async move {
            tokio::time::sleep(needs::LOOK).await;
            tokio::task::spawn_blocking(move || {
                let looks = needs::look_at_all(&plugins, files);
                let _ = tx.send(AppMsg::LspLooked(run, looks, there()));
            });
        });
    }

    pub(super) fn on_looked(&mut self, run: u64, looks: Vec<(PathBuf, u64)>, there: &[String]) {
        self.lsp.looking = false;
        self.lsp.makers.look();
        if let Some(said) = self.lsp.installs.there(there) {
            self.set_status(said, StatusLevel::Info);
            self.start_lsp_again();
            return;
        }
        // What was looked at may be another folder's by now.
        if self.lsp.run == run && self.lsp.watch.changed(looks) {
            self.start_lsp_again();
        }
    }

    /// What the user can run so that the open files are checked, once for each project.
    fn installs(&self) -> Vec<Task> {
        let open = self.lsp.open.values();
        let all = open.filter_map(|o| Some(o.unready.as_ref()?.install.as_ref()?.task()));
        let all = all.chain(self.lsp.installs.tasks());
        let all: BTreeMap<String, Task> = all.map(|t| (t.slot.clone(), t)).collect();
        all.into_values().collect()
    }

    /// Says once for a project why not all is shown.
    fn tell_unready(&mut self, unready: &Unready) {
        if self.lsp.makers.busy(&unready.folder) {
            return;
        }
        match unready.offer() {
            Some(offer) => self.offer_install(offer),
            None if self.lsp.told.insert(unready.what()) => {
                self.set_status(unready.text.clone(), StatusLevel::Info);
            }
            None => {}
        }
    }

    fn tell_missing(&mut self, missing: Missing, language: &str) {
        let text = missing.text.clone();
        match self.lsp.installs.missing(missing, language) {
            Some(offer) => self.offer_install(offer),
            None => self.set_status(text, StatusLevel::Info),
        }
    }

    fn start_lsp_again(&mut self) {
        self.lsp.start_again();
        self.state.offers.look_again();
    }

    /// Lets editors know what their files' servers can do.
    fn tune_typing(&mut self) {
        let auto = self.state.config.editor.suggest;
        let panes: Vec<_> = self.state.paths.clone().into_iter().collect();
        self.lsp
            .tuned
            .retain(|id, _| self.state.paths.contains_key(id));
        for (pane, path) in panes {
            let able = self.lsp.of(&path).filter(|s| s.client.can_complete());
            let signs: String = able.map(|s| s.client.triggers()).collect();
            let now = (auto, signs);
            if self.lsp.tuned.get(&pane) != Some(&now) {
                self.lsp.tuned.insert(pane, now.clone());
                let (auto, signs) = now;
                self.send_to(pane, PaneMsg::Typing { auto, signs });
            }
        }
    }

    /// Whether the server runs, now if not before.
    fn start_server(&mut self, launch: &Launch, root: &Path, language: &str) -> bool {
        if self.lsp.servers.contains_key(&launch.id) {
            return true;
        }
        if self.lsp.skipped.contains(&launch.id) {
            return false;
        }
        let tx = self.msg_tx.clone();
        let (server_id, run) = (launch.id.clone(), self.lsp.run);
        let on_event: OnEvent = Box::new(move |event| {
            let _ = tx.send(AppMsg::Lsp {
                run,
                server: server_id.clone(),
                event,
            });
        });
        let started = match &self.lsp.connect {
            Some(connect) => connect(launch, root, on_event),
            None => Client::spawn(launch, root, on_event),
        };
        match started {
            Ok(client) => {
                if let Some(dir) = &self.lsp.sources {
                    client.keep_sources(dir.clone());
                }
                self.lsp.installs.started(launch, root, language);
                let name = launch.name.clone();
                self.lsp
                    .servers
                    .insert(launch.id.clone(), Server { client, name });
                true
            }
            Err(e) => {
                self.lsp.skipped.insert(launch.id.clone());
                self.set_status(
                    format!("Could not start {}: {e}", launch.name),
                    StatusLevel::Warn,
                );
                false
            }
        }
    }

    /// A save reached the disk: servers that check on save (rust-analyzer) do it now.
    pub(super) fn lsp_saved(&mut self, path: &Path) {
        for s in self.lsp.of(path) {
            s.client.save(path);
        }
    }

    pub(super) fn on_lsp(&mut self, run: u64, server: String, event: Event) {
        if run != self.lsp.run {
            return;
        }
        match event {
            Event::Answered { token, answer } => self.on_answer(token, answer),
            Event::Diagnostics {
                path,
                encoding,
                items,
                ..
            } => {
                let unready = self.lsp.open.get(&path).and_then(|o| o.unready.clone());
                let mut items = items;
                if let Some(unready) = unready {
                    let hidden;
                    (items, hidden) = unready.real(&server, items);
                    if hidden {
                        self.tell_unready(&unready);
                    }
                }
                self.lsp.generation += 1;
                // An empty list is kept too: editors showing the file clear it.
                let problems = self.lsp.problems.entry(path).or_default();
                problems.generation = self.lsp.generation;
                problems.by_server.insert(server, (encoding, items));
                self.push_problems();
            }
            Event::Exited(why) => {
                let Some(s) = self.lsp.servers.remove(&server) else {
                    return;
                };
                for problems in self.lsp.problems.values_mut() {
                    if problems.by_server.remove(&server).is_some() {
                        self.lsp.generation += 1;
                        problems.generation = self.lsp.generation;
                    }
                }
                let stopped = server.clone();
                self.lsp.skipped.insert(server);
                match self.lsp.installs.stopped(&stopped, &why) {
                    Some((missing, language)) => self.tell_missing(missing, &language),
                    None => self.set_status(format!("{}: {why}", s.name), StatusLevel::Warn),
                }
                self.push_problems();
            }
        }
    }

    // ---- requests ----------------------------------------------------------------------

    /// Remembers a request; it counts as failed after `time`.
    pub(super) fn asking(&mut self, asked: Asked, time: Duration) -> u64 {
        self.lsp.token += 1;
        let token = self.lsp.token;
        self.lsp.asked.insert(token, asked);
        let tx = self.msg_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(time).await;
            let _ = tx.send(AppMsg::LspLate(token));
        });
        token
    }

    pub(super) fn lsp_late(&mut self, token: u64) {
        self.on_answer(token, Answer::Failed("it takes too long".into()));
    }

    /// Asks the servers where the name at `here` is defined. How many were asked.
    pub(super) fn ask_definition(&mut self, here: &Location) -> usize {
        self.sync_lsp();
        let Some(doc) = self.docs.get(&here.path) else {
            return 0;
        };
        let line = {
            let doc = doc.borrow();
            let text = doc.text();
            (here.line < text.len_lines()).then(|| text.line(here.line).to_string())
        };
        let ids: Vec<String> = self.lsp.open.get(&here.path).map_or(Vec::new(), |o| {
            let can = |id: &&String| {
                self.lsp
                    .servers
                    .get(*id)
                    .is_some_and(|s| s.client.can_define())
            };
            o.servers.iter().filter(can).cloned().collect()
        });
        let Some(line) = line else {
            return 0;
        };
        let lookup = self.current_lookup();
        let asked = ids.len();
        for id in ids {
            let token = self.asking(Asked::Definition(lookup), DEFINITION_TIME);
            if let Some(s) = self.lsp.servers.get(&id) {
                let at = Pos {
                    line: u32::try_from(here.line).unwrap_or(u32::MAX),
                    character: unit_col(&line, here.col, s.client.encoding()),
                };
                s.client.define(token, &here.path, at);
            }
        }
        asked
    }

    /// The command: format the focused file, or fix it.
    pub(super) fn rewrite_file(&mut self, fix: bool) {
        let pane = self.panes.get(self.state.focused());
        let doc = pane.and_then(|p| p.doc()).map(|d| d.borrow().id);
        let Some(id) = doc else {
            self.set_status("Open a file first", StatusLevel::Info);
            return;
        };
        if !self.ask_rewrite(id, fix, Then::Tell) {
            let text = if fix {
                "No linter here fixes this file (ESLint, Ruff)"
            } else {
                "Nothing here formats this file: no Prettier or Ruff in the project, and no \
                 language server that does (or it is still starting)"
            };
            self.set_status(text, StatusLevel::Info);
        }
    }

    /// Asks for the file formatted or fixed. `false` when nothing does that.
    pub(super) fn ask_rewrite(&mut self, id: DocId, fix: bool, then: Then) -> bool {
        self.sync_lsp();
        let Some(doc) = self.docs.by_id(id) else {
            return false;
        };
        let (path, version, indent, lines) = {
            let d = doc.borrow();
            let Some(path) = d.path.clone() else {
                return false;
            };
            (path, d.version(), d.indent, d.text().len_lines())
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
        let server = named
            .filter(|id| self.lsp.servers.contains_key(*id))
            .or_else(|| {
                let can = |id: &&String| {
                    let server = self.lsp.servers.get(*id);
                    server.is_some_and(|s| s.client.can_format())
                };
                open.servers.iter().find(can).filter(|_| !fix)
            });
        let Some(server) = server.cloned() else {
            return false;
        };
        let time = match then {
            Then::Tell => REWRITE_TIME,
            Then::Save { .. } => SAVE_TIME,
        };
        let token = self.asking(
            Asked::Rewrite {
                id,
                version,
                then,
                fix,
            },
            time,
        );
        if let Some(s) = self.lsp.servers.get(&server) {
            if let Some(how) = &how {
                s.client.fix(token, &path, how, lines);
            } else {
                let (size, spaces) = match indent {
                    Indent::Tabs => (4, false),
                    Indent::Spaces(n) => (usize::from(n), true),
                };
                s.client.format(token, &path, size, spaces);
            }
        }
        true
    }

    fn on_answer(&mut self, token: u64, answer: Answer) {
        match self.lsp.asked.remove(&token) {
            // The first place anyone names is taken.
            Some(Asked::Definition(lookup)) => match answer {
                Answer::Places(encoding, places) if !places.is_empty() => {
                    if let Some((word, here)) = self.server_knows(lookup) {
                        self.show_places(word, here, encoding, places);
                    }
                }
                _ => self.server_gave_up(lookup),
            },
            Some(Asked::Rewrite {
                id,
                version,
                then,
                fix,
            }) => {
                let done = self.rewrite(id, version, answer, fix);
                match then {
                    Then::Tell => {
                        let (text, level) = match done {
                            Ok(text) => (text, StatusLevel::Info),
                            Err(text) => (text, StatusLevel::Warn),
                        };
                        self.set_status(text, level);
                    }
                    // What cannot be formatted (half-written code) is still saved.
                    Then::Save { close } => self.save_now(id, close),
                }
            }
            Some(Asked::Suggestions {
                pane,
                server,
                ask,
                line,
            }) => self.on_suggestions(pane, server, ask, &line, answer),
            Some(Asked::More { of, id, done }) => self.on_more(of, id, done, answer),
            Some(Asked::Info {
                pane,
                at,
                by_key,
                left,
            }) => self.on_info(pane, at, by_key, &left, answer),
            None => {}
        }
    }

    /// Puts a server's edits into the document. What to tell.
    fn rewrite(
        &mut self,
        id: DocId,
        version: u64,
        answer: Answer,
        fix: bool,
    ) -> Result<String, String> {
        let verb = if fix { "fix" } else { "format" };
        let gone = || format!("Could not {verb}: the file was closed");
        let doc = self.docs.by_id(id).ok_or_else(gone)?;
        let mut doc = doc.borrow_mut();
        let (name, edited) = (doc.display_name(), doc.version() != version);
        let old = doc.text().to_string();
        let Rewrite { changes, said } = hefest_lsp::rewrite(&name, fix, &old, edited, answer)?;
        if let Some(first) = changes.first().map(|(chars, _)| chars.start) {
            doc.rewrite(changes, Selection::point(first));
        }
        Ok(said)
    }

    /// Definitions a server named, with the lines they are on.
    fn show_places(
        &mut self,
        word: String,
        here: Option<Location>,
        encoding: Encoding,
        mut places: Vec<(PathBuf, Pos)>,
    ) {
        let folders = self.index.places().clone();
        let all = folders.all();
        places.retain(|(p, _)| all.iter().any(|f| !hefest_lsp::uri::elsewhere(p, &f.path)));
        // Open files as they are now; the rest from disk.
        let open: HashMap<PathBuf, String> = places
            .iter()
            .filter_map(|(p, _)| Some((p.clone(), self.docs.get(p)?.borrow().text().to_string())))
            .collect();
        let (tx, generation) = (self.msg_tx.clone(), self.current_lookup());
        tokio::task::spawn_blocking(move || {
            let found = hefest_lsp::places(places, encoding, &word, &folders, &open);
            let definition = |(path, hit): (PathBuf, Hit)| Definition {
                at: Location {
                    path,
                    line: hit.line - 1,
                    col: hit.col,
                },
                rel: hit.rel,
                text: hit.text,
                name: hit.ranges.into_iter().next().unwrap_or_default(),
            };
            let defs = found.into_iter().map(definition).collect();
            let _ = tx.send(AppMsg::Definitions {
                generation,
                word,
                from: here,
                defs,
            });
        });
    }

    /// Sends each editor the problems of its file, when they changed.
    fn push_problems(&mut self) {
        let panes: Vec<(PaneId, PathBuf)> = self
            .state
            .paths
            .iter()
            .map(|(id, p)| (*id, p.clone()))
            .collect();
        self.lsp
            .sent
            .retain(|id, _| self.state.paths.contains_key(id));
        for (pane, path) in panes {
            let generation = self.lsp.problems.get(&path).map_or(0, |p| p.generation);
            if self.lsp.sent.get(&pane) == Some(&(path.clone(), generation)) {
                continue;
            }
            // The pane must show the document before positions can be converted.
            let Some(doc) = self.docs.get(&path) else {
                continue;
            };
            if !self
                .panes
                .get(pane)
                .and_then(|p| p.doc())
                .is_some_and(|d| Rc::ptr_eq(d, &doc))
            {
                continue;
            }
            let diags = self.lsp.problems.get(&path).map_or(Vec::new(), |p| {
                let doc = doc.borrow();
                let each = p.by_server.values();
                let mut all: Vec<Diagnostic> = each
                    .flat_map(|(enc, raw)| hefest_lsp::problems(doc.text(), *enc, raw))
                    .collect();
                all.sort_by_key(|d| (d.start, d.severity));
                all
            });
            self.send_to(pane, PaneMsg::Diagnostics(Arc::new(diags)));
            self.lsp.sent.insert(pane, (path, generation));
        }
    }
}
