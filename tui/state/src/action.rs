//! Actions (the only way to change state) and effects (side effects for the app to run).

use std::path::PathBuf;
use std::sync::Arc;

use crate::PromptKind;
use crate::choose::Choose;
use crate::state::StatusLevel;
use hefest_core::config::Connection;
use hefest_core::model::find::FindRequest;
use hefest_core::model::key::Key;
use hefest_core::model::layout::{Arrange, Axis, Dir, LayoutSnapshot, PaneId, PaneKind};
use hefest_core::model::task::{Task, What};
use hefest_core::model::ticket::{Move, TicketAt};
use hefest_core::{DiffTarget, GitSummary};

/// What to do about something that is missing (`AppState::offers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferAnswer {
    Install,
    NotNow,
    Never,
}

/// Whether the programs a folder's setup names are started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupAnswer {
    Without,
    /// Without them, and the file that names them is opened.
    Read,
    With,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Quit,

    OpenPalette,
    ClosePalette,
    /// A key typed while the palette is open.
    PaletteKey(Key),
    /// Text pasted while the palette is open.
    PalettePaste(String),
    /// A click on palette row `n`: run that command.
    PaletteRun(usize),

    Split {
        axis: Axis,
        kind: PaneKind,
    },
    /// Splits the focused pane with the new (empty) pane before it: left or above.
    SplitBefore {
        axis: Axis,
    },
    /// Focuses an existing pane of this kind in the active tab, or opens one in a split.
    OpenOrFocus {
        kind: PaneKind,
        axis: Axis,
    },
    ClosePane,
    /// Closes a view (`esc` in it, or its close button): sidebar panes go away and focus
    /// returns to the main pane; the last content pane becomes the welcome pane instead of
    /// leaving only the sidebar.
    Dismiss(PaneId),
    FocusNext,
    FocusPrev,
    FocusDir(Dir),
    /// Moves the focused pane: it trades places with its neighbour that way, or takes that
    /// edge of the tab.
    MovePane(Dir),
    /// Starts move mode: arrows keep moving the focused pane until another key.
    StartMovePane,
    FocusPane(PaneId),
    /// Focus the n-th pane (0-based) of the active tab, in layout order.
    FocusIndex(usize),
    /// Mouse resize: set the ratio of the split at `path` (see `Divider`).
    SetSplitRatio {
        path: Vec<bool>,
        ratio: f32,
    },
    /// Grows (`grow = true`) or shrinks the focused pane along `axis`.
    ResizePane {
        axis: Axis,
        grow: bool,
    },
    ToggleZoom,
    /// Every pane of the tab in this order.
    Arrange(Arrange),
    /// Every pane as large as those beside it.
    EvenOut,

    /// Replaces the tabs with the folder's setup (`.hefest.yaml`, else `config.yaml`).
    OpenSetup,
    /// What to do about the programs the folder's own setup starts.
    AnswerSetup(SetupAnswer),
    /// Asks whether the folder of the file in front may run programs of its own.
    AskTrust,
    Trust(PathBuf, bool),
    /// Writes a starter `.hefest.yaml` (if there is none) and opens it.
    CreateSetup,
    /// What the open folder has.
    SetFolder(crate::state::Folder),
    /// A newer Hefest release is out.
    NewRelease(String),
    /// Runs the update command in a new terminal.
    UpdateHefest,
    /// Tell those who make Hefest about a problem, in a terminal.
    ReportProblem,
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    /// Zero-based tab index.
    GotoTab(usize),

    /// Opens `path` (absolute) in an editor, optionally at a 0-based line.
    OpenFile {
        path: PathBuf,
        line: Option<usize>,
    },
    /// Opens a file like `OpenFile`, but focus stays where it is (the file tree).
    ShowFile(PathBuf),
    /// Opens `path` (absolute) as what it is, not as text.
    OpenPreview(PathBuf),
    /// From the text of a file to what it shows, beside it, and back.
    TogglePreview,
    OpenFinder,
    CloseFinder,
    /// Opens/focuses the file tree, or closes it if it has focus.
    ToggleFileTree,
    /// Opens/focuses the Find tool window (search results kept in a pane).
    OpenSearch,
    /// Opens the Find in Files popup.
    FindInFiles(FindRequest),
    CloseFindInFiles,
    /// The app already built the popup (a list of definitions): just show it.
    ShowFindPopup,
    /// Finds whole-word uses of the identifier under the cursor, in the project.
    FindUsages,
    /// Jumps to where the name under the cursor is defined.
    GotoDefinition,
    /// Shows it here instead; from a template to its component, or back.
    PeekDefinition,
    GotoOtherSide,
    /// Ends the language servers and starts them again.
    RestartServers,
    AnswerOffer(OfferAnswer),
    /// Format the focused file, or make the linter's fixes in it.
    RewriteFile {
        fix: bool,
    },
    /// Opens a terminal below the focused pane: the named shell, or the configured one.
    NewTerminal {
        shell: Option<String>,
    },
    ShellsDetected(Vec<String>),
    /// Opens an agent pane: `claude` (none), `copilot`, or a custom agent by name.
    NewAgent {
        program: Option<std::borrow::Cow<'static, str>>,
    },
    /// An agent's status changed (from its hooks or its terminal activity).
    AgentStatus {
        pane: PaneId,
        status: hefest_core::model::agent::AgentStatus,
        /// What it is doing or asking (none: keep the last).
        detail: Option<String>,
        /// Claude Code's conversation id, when reported.
        session: Option<String>,
        /// Seconds since the Unix epoch.
        at: u64,
    },
    RenameAgent {
        pane: PaneId,
        name: String,
    },
    /// Starts an agent in another worktree or repository.
    AgentIn {
        program: String,
        folder: PathBuf,
    },
    /// Shows the agents overview.
    OpenAgents,
    /// Your answer to what an agent asks to be allowed.
    AnswerAgent(
        hefest_core::model::agent::Request,
        hefest_core::model::agent::Answer,
    ),
    /// The same for the agent in front.
    AnswerHere(hefest_core::model::agent::Answer),
    /// Asks for the tests agents have to pass here, and keeps them.
    AskTests,
    /// The file is written that lets Kiro report.
    LetKiroReport,
    /// Shows it with the past conversations, ready to search.
    OpenHistory,
    /// Goes to an agent that runs in the background, or continues a past conversation.
    OpenAgent(hefest_core::model::agent::AgentSaved),
    /// Closes an agent's pane (the focused one, if none is named) and lets it go on.
    LeaveAgent(Option<PaneId>),
    /// Goes to the agent that has waited for you longest.
    NextWaiting,
    /// The agents that run on their own, those shown here too, and the past conversations if
    /// those changed.
    SetAgents {
        background: Vec<hefest_core::model::agent::Background>,
        past: Option<Vec<hefest_core::model::agent::Past>>,
    },
    /// Ends an agent that runs in the background, once the user is `sure`.
    StopAgent {
        id: String,
        name: String,
        sure: bool,
    },
    RenamePast {
        session: String,
        name: String,
    },
    /// Takes a conversation off the list.
    ForgetPast(String),
    /// Shows every worktree of the repositories the user works with.
    OpenWorktrees,
    Tree(TreeCommand),
    /// Shows what there is to do.
    OpenTickets,
    Ticket(TicketCommand),
    /// Sends the focused pane's selection (or file and line) to an agent pane.
    AttachToAgent,
    /// Changes when the computer is kept awake.
    KeepAwake(KeepAwake),
    /// Shows everything in these colors from now on.
    SetTheme(hefest_core::config::ThemeName),
    /// Shows hidden files, or those git ignores, in the file tree; or no longer.
    SwitchFilesShown(hefest_core::config::FilesShown),
    /// Shows the brain pane.
    OpenBrain,
    /// Makes a brain for the open folder (`.hefest/brain/`) and tells Claude Code about it.
    CreateBrain,
    /// Makes a note from the selection (or the file and line) and opens it.
    NoteFromSelection,
    /// Copies the notes relevant to the focused file or selection (for any agent).
    CopyBrainContext,
    /// Back / forward through the places jumped from.
    NavBack,
    NavForward,
    /// A command for the focused pane (e.g. save, find), from the palette.
    PaneCommand(PaneCommand),

    /// Opens/focuses the source control pane, or closes it if it has focus.
    ToggleGit,
    /// Shows a diff in the diff pane of this tab (opening one in the main area if needed).
    OpenDiff(DiffTarget),
    /// Opens/focuses the history pane.
    OpenLog,
    Git(GitCommand),
    SetGitSummary(Option<GitSummary>),

    OpenPrompt {
        kind: PromptKind,
        text: String,
    },
    PromptKey(Key),
    PromptPaste(String),
    ClosePrompt,

    /// Asks which of several things to do.
    Choose(Choose),
    ChooseKey(Key),
    /// A click on choice `n`.
    ChooseRun(usize),
    CloseChoose,

    /// Runs, tests or builds a project of the folder.
    Task(What),
    /// The one to run is known: saves what is edited first.
    StartTask(Task),
    /// Runs it in a terminal: the one it ran in before, or a new one.
    RunTask(Task),

    /// Switches the window to another folder (fresh layout with its file tree).
    OpenWorkspace(PathBuf),
    /// Opens a folder with the ones that are open: search, files and git work across them.
    AddFolder(PathBuf),
    /// Asks which of the added folders to take out, or takes this one out.
    RemoveFolder(Option<PathBuf>),
    /// A file or folder moved from `from` to `to` (absolute paths): editors showing it,
    /// or anything inside it, follow it.
    FilesMoved {
        from: PathBuf,
        to: PathBuf,
    },
    SetRecent(Vec<PathBuf>),
    /// Another folder was opened: start over with one tab, a welcome pane and the file tree.
    WorkspaceOpened,

    SaveLayout,
    LoadLayout,
    ApplyLayout(LayoutSnapshot),

    SetStatus {
        text: String,
        level: StatusLevel,
    },
    /// Clears the status message if it is still message `seq`.
    ClearStatus(u64),
}

/// Commands that a pane implements itself; the palette routes them to the focused pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneCommand {
    Save,
    Find,
    Replace,
    GotoLine,
    Undo,
    Redo,
    SelectAll,
    /// Editor: move the selected lines up / down, copy them below, comment them.
    MoveLinesUp,
    MoveLinesDown,
    DuplicateLines,
    ToggleComment,
    /// Toggle git blame annotations (editor).
    Blame,
    /// Editor: more about the commit that last changed the cursor's line.
    LineStory,
    /// Editor: go to the next / previous problem a language server reported.
    NextProblem,
    PrevProblem,
    /// Editor: what the name at the cursor is (type, documentation), and what could be typed.
    Info,
    Suggest,
    /// Terminal: keyboard selection and search in the scrollback.
    CopyMode,
    /// Terminal: send the leader key itself (ctrl+], byte 0x1d) to the program.
    SendPrefix,
    /// Terminal: clear the screen and scrollback.
    Clear,
    /// Brain pane: show the notes.
    ListNotes,
    /// Agents overview: search the past conversations.
    SearchPast,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// `awake:` in the settings has changed: keep that.
    KeepAwake,
    /// So has `ui.theme`: draw with it, and keep it.
    Theme,
    /// And what the file tree shows.
    FilesShown(hefest_core::config::FilesShown),
    /// Read the folder's setup and apply it.
    OpenSetup,
    AnswerSetup(SetupAnswer),
    AskTrust,
    Trust(PathBuf, bool),
    CreateSetup,
    OpenFindInFiles(FindRequest),
    /// Find usages of the focused editor's word (the app reads it from the pane).
    FindUsages,
    GotoDefinition,
    PeekDefinition,
    GotoOtherSide,
    RestartServers,
    AnswerOffer(OfferAnswer),
    /// Format the focused file, or make the linter's fixes in it.
    RewriteFile {
        fix: bool,
    },
    AttachToAgent,
    /// The user named the agent in this pane.
    AgentRenamed(PaneId),
    StopAgent(String),
    AnswerAgent(
        hefest_core::model::agent::Request,
        hefest_core::model::agent::Answer,
    ),
    /// The same from a key: allowed only if the pane in front showed all of it.
    AnswerHere(
        hefest_core::model::agent::Request,
        hefest_core::model::agent::Answer,
    ),
    AskTests,
    LetKiroReport,
    RenamePast {
        session: String,
        name: String,
    },
    ForgetPast(String),
    Tree(TreeCommand),
    Ticket(TicketCommand),
    CreateBrain,
    /// An agent wants you while you look elsewhere: tell the outer terminal (bell and a
    /// desktop notification where supported).
    Notify {
        title: String,
        body: String,
    },
    /// Finds what can be run, tested or built.
    Task(What),
    StartTask(Task),
    /// Stops what runs in this terminal and runs its task.
    RunAgain(PaneId),
    NoteFromSelection,
    CopyBrainContext,
    Navigate {
        back: bool,
    },
    SpawnPane {
        id: PaneId,
        kind: PaneKind,
    },
    /// The user closed the pane: what runs in it ends.
    DropPane(PaneId),
    /// The pane goes, but not because the user is done with it: another folder is opened. An
    /// agent in it goes on.
    LeavePane(PaneId),
    /// Show `path` in the existing editor pane `pane` (loading it if needed).
    OpenInPane {
        pane: PaneId,
        path: PathBuf,
        line: Option<usize>,
    },
    OpenFinder,
    PaneCommand {
        pane: PaneId,
        command: PaneCommand,
    },
    SaveLayout(LayoutSnapshot),
    LoadLayout,
    Quit,
    Git(GitCommand),
    /// Load `target` into diff pane `pane`.
    ShowDiff {
        pane: PaneId,
        target: DiffTarget,
    },
    PromptSubmit {
        kind: PromptKind,
        text: String,
    },
    OpenWorkspace(PathBuf),
    AddFolder(PathBuf),
    RemoveFolder(Option<PathBuf>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepAwake {
    When(hefest_core::config::AwakeWhen),
    /// Whether the screen stays on too: the other way from now on.
    Screen,
}

/// What the worktrees view asks for. `root` is the main worktree of the repository, `path`
/// the worktree. Those that ask lead to the ones that do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeCommand {
    AskAgent(PathBuf),
    AskMerge(PathBuf, PathBuf),
    AskRemove(PathBuf, PathBuf),
    /// Shows a repository no longer.
    DropRepo(PathBuf),
    New {
        root: PathBuf,
        branch: String,
        /// Who works there.
        agent: Option<String>,
    },
    Merge {
        root: PathBuf,
        path: PathBuf,
    },
    Remove {
        root: PathBuf,
        path: PathBuf,
        /// Also what is nowhere else.
        force: bool,
    },
}

/// What the view of the tickets asks for. Those that ask lead to the ones that do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TicketCommand {
    /// Reads all sources again.
    Refresh,
    /// Reads everything about one.
    Read(TicketAt),
    AskMove(TicketAt),
    Move(TicketAt, Move),
    /// Asks who works on it, and where.
    AskStart(TicketAt),
    Start {
        at: TicketAt,
        /// None: only the worktree.
        agent: Option<String>,
        /// In a new worktree, on a branch of its own.
        apart: bool,
    },
    /// Shows its page in the browser, or its file.
    Show(TicketAt),
    /// Its title and description, in the editor.
    Edit(TicketAt),
    AskRemove(TicketAt),
    Remove(TicketAt),
    /// Takes a tracker off, with its token.
    AskDrop(Arc<Connection>),
    Drop(Arc<Connection>),
}

/// Git commands from the palette or a key; the app runs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitCommand {
    Refresh,
    Fetch,
    Pull,
    Push,
    StageAll,
    UnstageAll,
    /// Opens the commit message box in the source control pane.
    Commit,
    /// Has an agent write the message into that box; again: stops it.
    WriteMessage,
    /// Same, prefilled with the last message, amending it.
    Amend,
    Stash,
    StashPop,
    /// Shows the branches view of the source control pane.
    Branches,
    /// Shows the next of the repositories that are open.
    NextRepo,
    /// Toggles who-changed-what annotations in the focused editor.
    Blame,
    /// Asks for a URL and clones it.
    Clone,
}
