//! The `Pane` trait implemented by every window in the tiling layout, and the registry
//! that owns pane objects.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use hefest_core::config::{FilesConfig, KeymapMode};
use hefest_core::model::assist::{More, Part, Suggestion};
use hefest_core::model::files::{Beside, FileIndex};
use hefest_core::model::find::{Hit, SearchQuery, SearchStats};
use hefest_core::model::git::{BlameLine, Branch, Stash, Worktree};
use hefest_core::model::git::{Commit, LineCounts, PickedLine, Side, Status, Taken};
use hefest_core::{Key, Mouse, PaneId, PaneKind};
use hefest_diff::Mark;
use hefest_editor::complete::{Accepted, Ask};
use hefest_editor::merge::InMerge;
use hefest_editor::review::ReviewFile;
use hefest_editor::{Clipboard, DocId, Document, MemoryClipboard};
use hefest_tui_state::{Action, AppState, PaneCommand};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use crate::panes::{
    AgentsPane, BrainPane, DiffPane, EditorPane, FileTreePane, GitPane, HelpPane, LogPane,
    PreviewPane, ScratchPane, SearchPane, TerminalPane, TicketsPane, WelcomePane, WorktreesPane,
};
use crate::theme::{Glyphs, Theme};

/// What a pane did with an input.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneOutcome {
    Consumed,
    Ignored,
    /// The pane wants the app to run an action (e.g. a button that opens the palette).
    Action(Action),
    /// The pane needs I/O or background work from the app.
    Request(Request),
}

/// Work a pane asks the app to do. Panes never do I/O themselves.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Save(DocId),
    /// Save, then close the pane (vim `:wq`).
    SaveAndClose(DocId),
    /// Run a project search; results arrive as [`PaneMsg::SearchHits`].
    Search(SearchQuery),
    /// What is in these folders, ignored or not (`PaneMsg::Beside`).
    LookBeside(Vec<String>),
    CancelSearch,
    Git(GitRequest),
    /// Put text on the clipboard.
    Copy(String),
    /// Close this pane (`esc` in a view).
    Close,
    /// Start the terminal's program again (after it exited).
    RestartTerminal,
    /// The terminal's program rang the bell (agents: it wants you).
    Bell,
    Brain(crate::panes::BrainRequest),
    /// A link in a preview was chosen.
    Follow(String),
    /// Show the preview's file in the program the system has for it.
    OpenOutside,
}

/// Git work a pane asks for. Paths are repo-relative. The app runs these off the UI thread,
/// one at a time, then refreshes the status.
#[derive(Debug, Clone, PartialEq)]
pub enum GitRequest {
    Stage(Vec<String>),
    Unstage(Vec<String>),
    Discard(Vec<String>),
    StageAll,
    UnstageAll,
    StageLines {
        path: String,
        lines: Vec<PickedLine>,
    },
    UnstageLines {
        path: String,
        lines: Vec<PickedLine>,
    },
    DiscardLines {
        path: String,
        lines: Vec<PickedLine>,
    },
    Commit {
        message: String,
        amend: bool,
    },
    /// Has an agent write the message (answered with [`PaneMsg::GitWritten`]). `note`: what is
    /// in the box already.
    WriteMessage {
        amend: bool,
        note: String,
    },
    StopWriting,
    /// The `HEAD` message, for amending (answered with [`PaneMsg::GitCompose`]).
    LoadHeadMessage,
    /// The message git has for a merge (answered the same way).
    LoadMergeMessage,
    /// Resolves a file by one side of it.
    Take {
        path: String,
        side: Taken,
    },
    /// The file as it is has no conflicts any more.
    MarkResolved(String),
    /// Brings its conflicts back.
    Unresolve(String),
    /// The next commit of a rebase, a cherry-pick or a revert; `skip`: without this one.
    GoOn {
        skip: bool,
    },
    /// Everything as it was before the merge or the rebase.
    GiveUp,
    Switch {
        name: String,
        remote: bool,
    },
    DeleteBranch {
        name: String,
        force: bool,
    },
    StashPop(String),
    StashApply(String),
    StashDrop(String),
    LoadRefs,
    /// Shows another of the open repositories.
    ShowRepo(u64),
    /// The next page of history (answered with [`PaneMsg::LogPage`]).
    LoadLog {
        skip: usize,
        all: bool,
    },
    /// Writes a resolved conflicted file; stages it when nothing is left unresolved.
    Resolve {
        path: String,
        text: String,
        done: bool,
    },
    /// Show the next (or previous) changed file in this diff pane.
    NextDiff {
        forward: bool,
    },
    /// Blame annotations for an editor's file (answered with [`PaneMsg::Blame`]).
    Blame(PathBuf),
    /// More about the commit that wrote a line, for the char `at` (answered with
    /// [`PaneMsg::Story`]).
    Story {
        path: PathBuf,
        line: BlameLine,
        at: usize,
    },
    Command(hefest_tui_state::GitCommand),
}

/// Gutter change marks: 0-based line ranges of the document and their kind.
pub type LineMarks = Arc<Vec<(std::ops::Range<u32>, Mark)>>;

/// One of several open repositories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoTab {
    pub id: u64,
    pub name: String,
    pub branch: String,
    pub changes: usize,
    pub conflicts: usize,
    pub ahead: u32,
    pub behind: u32,
    /// Nothing until it was read.
    pub status: Option<Arc<Status>>,
    pub lines: Arc<LineCounts>,
}

/// A repository's status and where its work tree is (to open files by absolute path).
#[derive(Debug, Clone, PartialEq)]
pub struct GitInfo {
    /// Which of the open repositories it is.
    pub repo: u64,
    /// All of them, if there are several.
    pub repos: Arc<Vec<RepoTab>>,
    pub workdir: PathBuf,
    pub status: Arc<Status>,
    pub lines: Arc<LineCounts>,
}

impl GitInfo {
    pub fn abs(&self, rel: &str) -> PathBuf {
        rel.split('/').fold(self.workdir.clone(), |p, c| p.join(c))
    }
}

/// What a diff pane shows.
#[derive(Debug, Clone, PartialEq)]
pub enum DiffContent {
    File {
        file: Box<ReviewFile>,
        side: Side,
    },
    Commit {
        oid: String,
        message: String,
        files: Vec<ReviewFile>,
    },
    /// All that the worktree in `folder` changed.
    Tree {
        folder: PathBuf,
        title: String,
        files: Vec<ReviewFile>,
    },
    Conflicts(InMerge),
    /// Its conflicts are resolved.
    Resolved(String),
    Error(String),
}

/// Context sent to an agent from a pane (see [`Pane::attachment`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attachment {
    pub path: Option<std::path::PathBuf>,
    /// First and last line (0-based) of `text`, or the cursor line without text.
    pub lines: Option<(usize, usize)>,
    pub text: Option<String>,
}

/// What a preview gets.
#[derive(Debug)]
pub enum PreviewMsg {
    /// It shows another file from now on. Its content follows.
    Open {
        path: PathBuf,
        kind: hefest_core::model::preview::Preview,
    },
    Text(Arc<crate::panes::PreviewDoc>),
    /// The sizes of its pages: in points, or in pixels.
    Pages(Vec<(f32, f32)>),
    /// A page, `width` pixels of which were asked for.
    Painted {
        page: usize,
        width: u32,
        picture: hefest_preview::Picture,
    },
    Go(crate::panes::Go),
}

/// Data the app delivers to a pane.
#[derive(Debug)]
pub enum PaneMsg {
    /// A started terminal for a terminal pane.
    Terminal(Box<hefest_term::Terminal>),
    TerminalFailed(String),
    /// The terminal has new output or events.
    TerminalActivity,
    /// Brain pane: every note (inbox included), why some may be out of date, and an error
    /// loading them.
    Brain {
        notes: Vec<hefest_core::model::note::Note>,
        stale: std::collections::HashMap<String, Vec<String>>,
        error: Option<String>,
    },
    /// Brain pane: retrieval results for `query`: (id, why).
    BrainHits {
        query: String,
        hits: Vec<(String, Vec<String>)>,
    },
    /// The document the editor shows (shared between editors of the same file).
    Doc {
        doc: Rc<RefCell<Document>>,
        line: Option<usize>,
        /// Char column on `line` (0 = line start).
        col: usize,
    },
    LoadFailed {
        path: PathBuf,
        error: String,
    },
    Preview(PreviewMsg),
    /// Editor: every problem the language server reports in the shown file.
    Diagnostics(Arc<Vec<hefest_core::model::diagnostic::Diagnostic>>),
    /// The workspace file index changed.
    Index(Arc<FileIndex>),
    /// File tree: what it shows beside the project's own files, and what that is.
    Shown(FilesConfig),
    Beside(Beside),
    /// File tree: this file came to the front, or was opened once more.
    Front(PathBuf),
    /// A search started; later messages carry this generation.
    SearchStarted(u64),
    SearchHits(u64, Vec<Hit>),
    SearchDone(u64, Result<SearchStats, String>),
    /// Results found elsewhere (the Find in Files popup), kept in the Find window.
    ShowResults {
        query: SearchQuery,
        hits: Vec<Hit>,
    },
    /// New repository status; `None` when the workspace is not in a git repository.
    GitStatus(Option<GitInfo>),
    GitRefs {
        branches: Vec<Branch>,
        stashes: Vec<Stash>,
        worktrees: Vec<Worktree>,
    },
    /// Open the commit message box (prefilled when amending).
    GitCompose {
        amend: bool,
        message: String,
    },
    GitShowBranches,
    /// Ask for a message by an agent, or stop the one that is asked for.
    GitWrite,
    /// The agent's message for this repository; `None`: there is none.
    GitWritten(u64, Option<String>),
    /// The worktrees view: every repository, and the folder that is open.
    Trees {
        repos: Arc<Vec<crate::panes::RepoView>>,
        here: Vec<PathBuf>,
    },
    /// The tickets of every source, and the branches that are checked out somewhere.
    Tickets {
        listed: Arc<Vec<hefest_core::config::Listed>>,
        branches: Arc<Vec<String>>,
    },
    /// All about one, or why it cannot be read.
    Ticket(
        hefest_core::TicketAt,
        Result<Arc<crate::panes::TicketPage>, String>,
    ),
    /// A git operation finished (successfully or not): clears "working" state.
    GitDone,
    /// A commit went through in this repository: its message box closes.
    GitCommitted(u64),
    Diff {
        workdir: PathBuf,
        content: DiffContent,
        /// Which one it is of all the changes, and how many there are.
        place: Option<(usize, usize)>,
    },
    LogPage {
        skip: usize,
        commits: Vec<Commit>,
        /// No more history after this page.
        end: bool,
    },
    /// Gutter change marks for the editor's document at `version` (0-based new lines).
    Marks {
        version: u64,
        marks: LineMarks,
    },
    Blame(Option<Arc<Vec<BlameLine>>>),
    Story {
        at: usize,
        said: Vec<hefest_core::model::assist::Part>,
    },
    /// Editor: whether to suggest while typing, and after which signs its servers do.
    Typing {
        auto: bool,
        signs: String,
    },
    /// Editor: answers to question `number`, from one of the servers.
    Suggestions {
        number: u64,
        items: Vec<Suggestion>,
        incomplete: bool,
    },
    /// Editor: all there is to say about a suggestion of its list (none: about one of a list
    /// that is gone).
    More(Option<(usize, More)>),
    /// Editor: the rest of a suggestion that is in the text.
    Finish(Accepted, More),
    /// Editor: what a server says about the name at char `at`.
    Info {
        at: usize,
        by_key: bool,
        said: Vec<Part>,
    },
    /// Terminal: what it was started for, as its title.
    Task(String),
    /// Terminal: keys for its program (ignored when that has ended).
    Type(Vec<u8>),
}

/// What an editor would like to know from language servers. The app takes these after each
/// input ([`Pane::take_wishes`]) and answers with a [`PaneMsg`].
#[derive(Debug, Clone)]
pub enum Wish {
    /// What could be typed here (answered with [`PaneMsg::Suggestions`]).
    Suggest(Ask),
    /// More about the selected suggestion ([`PaneMsg::More`]).
    Tell(usize),
    /// A suggestion is in, but its server may have more to change ([`PaneMsg::Finish`]).
    Accepted(Accepted),
    /// What the name at a char is, and whether a key asked ([`PaneMsg::Info`]).
    Info { at: usize, by_key: bool },
}

/// Extra status-bar information from the focused pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneStatus {
    /// Replaces the NORMAL badge (e.g. vim INSERT).
    pub mode: Option<String>,
    /// Shown on the right (e.g. `Ln 3, Col 7 · UTF-8 · LF · rust`).
    pub info: String,
}

/// Everything a pane may read while rendering.
#[derive(Debug, Clone, Copy)]
pub struct RenderCtx<'a> {
    pub focused: bool,
    pub theme: &'a Theme,
    pub glyphs: &'a Glyphs,
    pub state: &'a AppState,
}

/// The clipboard shared by all panes. The app installs the system clipboard; tests and
/// headless runs use an in-memory one.
#[derive(Clone)]
pub struct SharedClipboard(pub Rc<RefCell<Box<dyn Clipboard>>>);

impl SharedClipboard {
    pub fn new(clipboard: Box<dyn Clipboard>) -> Self {
        Self(Rc::new(RefCell::new(clipboard)))
    }
}

impl Default for SharedClipboard {
    fn default() -> Self {
        Self::new(Box::new(MemoryClipboard::default()))
    }
}

impl std::fmt::Debug for SharedClipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedClipboard")
    }
}

pub trait Pane: std::fmt::Debug {
    fn kind(&self) -> PaneKind;

    fn title(&self) -> String {
        self.kind().title().to_string()
    }

    /// Renders into `area`, which is already inside the pane's border. Must only touch
    /// cells inside `area` and should do work proportional to the visible size only.
    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>);

    fn handle_key(&mut self, _key: Key) -> PaneOutcome {
        PaneOutcome::Ignored
    }

    fn handle_paste(&mut self, _text: &str) -> PaneOutcome {
        PaneOutcome::Ignored
    }

    /// A mouse event at absolute screen coordinates. `clicks` counts rapid presses on the
    /// same cell (1 single, 2 double, 3 triple). The pane compares the position with the
    /// area it last rendered into.
    fn handle_mouse(&mut self, _mouse: Mouse, _clicks: u8) -> PaneOutcome {
        PaneOutcome::Ignored
    }

    fn on_message(&mut self, _msg: PaneMsg) -> PaneOutcome {
        PaneOutcome::Ignored
    }

    fn command(&mut self, _cmd: PaneCommand) -> PaneOutcome {
        PaneOutcome::Ignored
    }

    /// Where the terminal cursor goes when this pane has focus (absolute, from the last
    /// render).
    fn cursor(&self) -> Option<Position> {
        None
    }

    fn status(&self) -> Option<PaneStatus> {
        None
    }

    /// The document shown, for editor panes.
    fn doc(&self) -> Option<&Rc<RefCell<Document>>> {
        None
    }

    /// What an editor wants to ask since it was last taken.
    fn take_wishes(&mut self) -> Vec<Wish> {
        Vec::new()
    }

    /// Whether an editor still waits for the answer to question `number`.
    fn waits_for(&self, _number: u64) -> bool {
        false
    }

    /// Whether an editor shows what a name is.
    fn shows_info(&self) -> bool {
        false
    }

    /// Preview: the page it has to show and does not have yet, and how wide in pixels.
    fn wants_page(&self) -> Option<(usize, u32)> {
        None
    }

    /// The pointer is over this cell with no button held: just now, or resting there.
    /// Returns whether the screen changes.
    fn pointed(&mut self, _x: u16, _y: u16, _rests: bool) -> bool {
        false
    }

    /// What a search started from this pane looks for: the selection or the word under
    /// the cursor (`word_only`: just the word, for usages).
    fn search_seed(&self, _word_only: bool) -> Option<String> {
        None
    }

    /// The name at the cursor as it is defined somewhere: a tag, a path in quotes, a word.
    fn name_here(&self) -> Option<String> {
        None
    }

    /// A terminal whose program ended.
    fn exited(&self) -> bool {
        false
    }

    /// Why there is no connection to the process that keeps this pane's program.
    fn failed(&self) -> Option<String> {
        None
    }

    /// The user closes the pane for good.
    fn close(&mut self) {}

    /// The terminal in it.
    fn as_terminal(&self) -> Option<&hefest_term::Terminal> {
        None
    }

    fn attachment(&self) -> Option<Attachment> {
        None
    }

    /// The file and 0-based line and column of the cursor, for editor panes.
    fn location(&self) -> Option<(std::path::PathBuf, usize, usize)> {
        None
    }
}

/// Owns all live pane objects, keyed by id. Kept in sync with `AppState::panes` by the app
/// through `SpawnPane` / `DropPane` effects.
#[derive(Debug, Default)]
pub struct Panes {
    map: HashMap<PaneId, Box<dyn Pane>>,
    vim: bool,
    auto_close: bool,
    copy_on_select: bool,
    clipboard: SharedClipboard,
    /// What agents ask that was on the screen in full, by id.
    showed: Vec<String>,
}

impl Panes {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates pane objects for every pane in `state` (used at startup and in tests).
    pub fn from_state(state: &AppState) -> Self {
        let mut panes = Self {
            vim: state.config.keymap.mode == KeymapMode::Vim,
            auto_close: state.config.editor.auto_close,
            copy_on_select: state.config.terminal.copy_on_select.0,
            ..Self::default()
        };
        for (id, kind) in &state.panes {
            panes.spawn(*id, *kind);
        }
        panes
    }

    pub fn set_clipboard(&mut self, clipboard: SharedClipboard) {
        self.clipboard = clipboard;
    }

    fn create(&self, kind: PaneKind, id: PaneId) -> Box<dyn Pane> {
        match kind {
            PaneKind::Welcome => Box::new(WelcomePane::new()),
            PaneKind::Help => Box::new(HelpPane::new()),
            PaneKind::Scratch => Box::new(ScratchPane::new(id)),
            PaneKind::Editor => Box::new(EditorPane::new(
                self.vim,
                self.auto_close,
                self.clipboard.clone(),
            )),
            PaneKind::Preview => Box::new(PreviewPane::new()),
            PaneKind::FileTree => Box::new(FileTreePane::new()),
            PaneKind::Search => Box::new(SearchPane::new()),
            PaneKind::Git => Box::new(GitPane::new()),
            PaneKind::Diff => Box::new(DiffPane::new()),
            PaneKind::Log => Box::new(LogPane::new()),
            PaneKind::Terminal => Box::new(TerminalPane::new(self.copy_on_select)),
            PaneKind::Agent => Box::new(TerminalPane::agent(self.copy_on_select)),
            PaneKind::Agents => Box::new(AgentsPane::new()),
            PaneKind::Worktrees => Box::new(WorktreesPane::new()),
            PaneKind::Tickets => Box::new(TicketsPane::new()),
            PaneKind::Brain => Box::new(BrainPane::new()),
        }
    }

    pub fn spawn(&mut self, id: PaneId, kind: PaneKind) {
        let pane = self.create(kind, id);
        self.map.insert(id, pane);
    }

    /// The user closed the pane: what runs in it ends.
    pub fn close_pane(&mut self, id: PaneId) {
        if let Some(mut pane) = self.map.remove(&id) {
            pane.close();
        }
    }

    /// The pane goes. A program that has a process of its own to keep it goes on.
    pub fn drop_pane(&mut self, id: PaneId) {
        self.map.remove(&id);
    }

    pub fn get(&self, id: PaneId) -> Option<&dyn Pane> {
        self.map.get(&id).map(|p| p.as_ref())
    }

    pub fn get_mut(&mut self, id: PaneId) -> Option<&mut (dyn Pane + 'static)> {
        self.map.get_mut(&id).map(|p| p.as_mut())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (PaneId, &mut (dyn Pane + 'static))> {
        self.map.iter_mut().map(|(id, p)| (*id, p.as_mut()))
    }

    pub fn iter(&self) -> impl Iterator<Item = (PaneId, &dyn Pane)> {
        self.map.iter().map(|(id, p)| (*id, p.as_ref()))
    }

    /// Whether all of what an agent asks was on the screen, in its own pane.
    pub fn showed(&self, request: &str) -> bool {
        self.showed.iter().any(|id| id == request)
    }

    pub(crate) fn show(&mut self, request: &str) {
        if !self.showed(request) {
            // Old ones never come back.
            self.showed.truncate(50);
            self.showed.insert(0, request.to_string());
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}
