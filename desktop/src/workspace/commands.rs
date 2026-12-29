//! The command palette, and what shortcuts look like.

use gpui::{Action, AppContext, Context, Window};

use crate::base::actions::*;
use crate::base::platform::write_key;
use crate::workspace::Workspace;
use crate::workspace::picker::{Choice, Picker, Source, Tab};

/// The shortcut for an action where the focus is now, as this system writes it.
pub fn keys_of(action: &dyn Action, window: &Window) -> String {
    let Some(binding) = window.highest_precedence_binding_for_action(action) else {
        return String::new();
    };
    let mut out = String::new();
    for k in binding.keystrokes() {
        out.push_str(&write_key(*k.modifiers(), k.key()));
    }
    out
}

/// What other tools call it, for those that look for it by that name.
fn other_words(action: &str) -> &'static str {
    match action.rsplit("::").next().unwrap_or(action) {
        "Blame" => "blame annotate",
        "LineStory" => "blame",
        "History" => "log commits",
        "Fetch" | "Pull" | "Push" => "sync remote",
        "OpenBoard" | "Worktrees" => "branches",
        "QuickOpen" => "go to file",
        "ChooseTheme" => "color dark light",
        "SplitRight" | "SplitDown" => "divide pane",
        "FindUsages" => "references",
        "ShowProblems" => "errors diagnostics",
        "Uninstall" => "delete remove",
        _ => "",
    }
}

/// Icon, name, action, and what it does.
type Command = (&'static str, &'static str, Box<dyn Action>, &'static str);

/// Everything that can be done, in the order of an empty search.
pub fn all() -> Vec<Command> {
    macro_rules! list {
        ($($icon:literal $title:literal $action:ident $help:literal;)*) => {
            vec![$(($icon, $title, Box::new($action) as Box<dyn Action>, $help)),*]
        };
    }
    list! {
        "agent" "Agents: Start Claude" NewClaude
            "Claude Code in a pane beside your code, with its live status on its tab.";
        "copilot" "Agents: Start Copilot" NewCopilot
            "GitHub Copilot in a pane beside your code.";
        "codex" "Agents: Start Codex" NewCodex
            "OpenAI Codex in a pane beside your code. It asks once whether Hefest may listen.";
        "kiro" "Agents: Start Kiro" NewKiro
            "Kiro in a pane beside your code.";
        "agent" "Agents: Start another…" ChooseAgent
            "Any agent program from config.yaml.";
        "agent" "Agents: Show" ShowAgents
            "Every agent, what it is doing, and which one waits for you.";
        "agent" "Agents: Next one that needs you" NextAgent
            "Goes to the agent that has waited longest, in any window or in the background.";
        "done" "Agents: Allow what the one in front asks for" AllowAgent
            "Once, and only that. The question is in the side panel, too.";
        "close" "Agents: Say no to what the one in front asks for" DenyAgent
            "The agent is told, and goes on without it.";
        "agent" "Agents: Send selection to an agent" SendToAgent
            "Puts a reference to the selected lines into the agent's prompt.";
        "comment" "Agents: Comment on these lines…" CommentForAgent
            "Write what should change about these lines; it waits in the agent's prompt.";
        "edit" "Agents: Write to all of them here…" WriteToAll
            "The same words into the prompt of every agent of this session.";
        "check" "Agents: Show their result" ShowResult
            "What you asked, whether the tests pass, and who changed which file.";
        "done" "Agents: Tests they have to pass…" AgentTests
            "An agent that changed something is not done before this command passes.";
        "play" "Agents: Run the tests they have to pass" TestResult
            "On what is in the folder now. Again to stop them.";
        "history" "Agents: Past conversations…" PastConversations
            "Search the conversations of all folders, and continue one where it was.";
        "kiro" "Agents: Let Kiro tell Hefest what it does" KiroReports
            "Writes one file, ~/.kiro/hooks/hefest.json. It does nothing outside of Hefest.";
        "file-text" "Specs: New…" NewSpec
            "Say what is to be built. An agent writes one page about it, for you to read first.";
        "file-text" "Specs: Open…" OpenSpec
            "The specs of this folder, the one changed last on top.";
        "comment" "Specs: Comment…" CommentOnSpec
            "About the words you marked, or the point you chose. Sent when you say so.";
        "play" "Specs: Go on" GoOnWithSpec
            "The green button of the spec: build it, send your comments, or accept it.";
        "mic" "Voice: Dictate to the agent" TalkToAgent
            "Its own dictation writes what you say into its prompt. Again to stop.";
        "voice" "Voice: Chat with the agent aloud" CallAgent
            "You talk and it answers aloud, in its own voice mode. Again to end it.";
        "file" "File: Open by name…" QuickOpen
            "Type part of a file's name. name:20 goes to line 20.";
        "plus" "File: New…" NewFile
            "Creates a file, or a folder if the name ends with /.";
        "check" "File: Save" Save
            "Writes the file in front to disk.";
        "folder" "File: Open folder…" OpenFolder
            "With a folder open, another one comes to it. A worktree gets a session of its own.";
        "plus" "Workplace: Add a folder…" AddFolder
            "Another folder or repository in this window: files, search and agents cover both.";
        "close" "Workplace: Take a folder out…" RemoveFolder
            "It is no longer open here. Its files stay as they are.";
        "folder" "File: Open recent…" OpenRecent
            "A folder you had open before: as you left it, or together with those open now.";
        "copy" "File: New window" NewWindow
            "An empty window for another project.";
        "files" "File: Show files" ShowFiles
            "The folder's files in the side panel.";
        "search" "Search: Everywhere…" SearchEverywhere
            "Files, commands and text in one field. Pressing shift twice does the same.";
        "search" "Search: Find in files…" FindInFiles
            "Searches the text of every file and previews what it finds.";
        "search" "Search: In a tab" SearchInTab
            "A search that stays, for longer work: results by file, with the file beside them.";
        "pin" "Search: Show the last results" ShowSearch
            "The last results in the side panel, to work through them.";
        "search" "Search: In this file" Find
            "Finds text in the file in front.";
        "down" "Search: Next match in this file" FindNext
            "Goes on to the next place with what was looked for.";
        "above" "Search: Previous match in this file" FindPrevious
            "Goes back to the one before.";
        "edit" "Search: Replace in this file" Replace
            "Finds and replaces in the file in front.";
        "right" "Go: To definition" GoToDefinition
            "Goes to where the name at the cursor is defined.";
        "eye" "Go: Peek at the definition" PeekDefinition
            "Shows where the name at the cursor is defined, without leaving the file.";
        "layout" "Go: To the template, or its component" GoToOtherSide
            "From a component to its page, and from the page to its component.";
        "search" "Go: Find uses" FindUsages
            "Every place that uses the name at the cursor.";
        "note" "Go: What is this" ShowInfo
            "The type and documentation of the name at the cursor.";
        "command" "Go: To line…" GoToLine
            "Goes to a line by its number.";
        "undo" "Go: Back" GoBack
            "Back to where you jumped from.";
        "right" "Go: Forward" GoForward
            "Forward again, after going back.";
        "error" "Problems: Show all" ShowProblems
            "Errors and warnings from the language servers.";
        "down" "Problems: Next in this file" NextProblem
            "The next error or warning in this file.";
        "above" "Problems: Previous in this file" PreviousProblem
            "The error or warning before the cursor.";
        "branch" "Git: Show changes" ShowGit
            "Changed files: read, stage and commit them.";
        "check" "Git: Commit" Commit
            "Commits what is staged, or everything if nothing is.";
        "agent" "Git: Write the commit message" WriteMessage
            "Claude or Copilot reads the changes and suggests one. You read it, then commit.";
        "edit" "Git: Change the last commit" Amend
            "Adds the changes to the last commit, or rewrites its message.";
        "plus" "Git: Stage all" StageAll
            "Marks every change for the next commit.";
        "minus" "Git: Unstage all" UnstageAll
            "Takes every change out of the next commit. The files stay as they are.";
        "refresh" "Git: Fetch" Fetch
            "Reads what is new on the server. Your files stay as they are.";
        "pull" "Git: Pull" Pull
            "Brings the server's new commits into this branch.";
        "push" "Git: Push" Push
            "Sends your commits to the server.";
        "branch" "Git: Switch branch…" Branches
            "Switches to another branch.";
        "plus" "Git: New branch…" NewBranch
            "A new branch from where you are.";
        "trash" "Git: Delete a branch…" DeleteBranch
            "Deletes a branch you no longer need.";
        "down" "Git: Stash all changes…" Stash
            "Puts all changes aside, to take back later.";
        "up" "Git: Stashes…" Stashes
            "Changes you put aside: take them back, or drop them.";
        "trees" "Worktrees: Show" Worktrees
            "What every worktree of your repositories changed, and which agents work there.";
        "trees" "Worktrees: All side by side" OpenBoard
            "The same as cards, with commits, files and conflicts of each.";
        "history" "Git: History" History
            "Commits and how branches joined. Open one to see its changes.";
        "history" "Git: Who changed this line" LineStory
            "The commit that last changed the cursor's line, and what it did to it.";
        "user" "Git: Who wrote each line" Blame
            "Who last changed each line, when and why.";
        "pull" "Git: Clone a repository…" CloneRepo
            "Copies a repository from its address into a folder you choose.";
        "refresh" "Git: Refresh" RefreshGit
            "Reads the repository again.";
        "tasks" "Tasks: Show" ShowTasks
            "What there is to do: this project's own tasks, and those of your trackers.";
        "plus" "Tasks: New…" NewTask
            "Writes a task down in .hefest/tasks, or in the tracker you look at.";
        "plug" "Tasks: Connect a tracker…" ConnectTracker
            "Jira, Azure DevOps, GitHub, GitLab or Linear, by the address of a project.";
        "brain" "Brain: Show notes" ShowBrain
            "Notes that agents read before they work and add to as they learn.";
        "plus" "Brain: New note…" NewNote
            "Write down a decision, a trap, or how something is done.";
        "note" "Brain: Note from selection" NoteFromSelection
            "A new note about the selected lines.";
        "copy" "Brain: Copy the notes that matter here" CopyBrainContext
            "Copies the notes about the open file, ready to paste.";
        "brain" "Brain: Create one for this folder" CreateBrain
            "Makes .hefest/brain in this folder and tells Claude Code about it.";
        "terminal" "Terminal: New" NewTerminal
            "A shell in this folder, below your code.";
        "terminal" "Terminal: New with shell…" ChooseShell
            "A terminal with another shell.";
        "terminal" "Terminal: Show or hide" ToggleTerminal
            "The terminals below your code.";
        "play" "Project: Run…" RunProject
            "Runs a project in a terminal. Saves your files first.";
        "check" "Project: Test…" TestProject
            "The test at the cursor, its class, a project, or everything.";
        "command" "Project: Build" BuildProject
            "Builds the solution, or a project if there is none.";
        "eye" "View: Preview Markdown or SVG, or go back to its text" TogglePreview
            "Shows the file as readers see it, beside the text, and follows what you type.";
        "split" "Pane: Split right" SplitRight
            "The same file again on the right. Dragging a tab to an edge moves it there.";
        "split" "Pane: Split down" SplitDown
            "The same file again below.";
        "zoom" "Pane: Zoom" ZoomPane
            "This pane fills the window; again brings the others back.";
        "layout" "Pane: Arrange, or start several agents…" ArrangePanes
            "Two, three, four or six panes at once, with what is open or with new agents.";
        "layout" "Pane: Give all the same size" EvenPanes
            "Clicking an edge between panes twice does it for those beside it.";
        "close" "Pane: Close" ClosePane
            "Closes the pane and its tabs. Asks about unsaved files.";
        "right" "Pane: Move right" MoveRight
            "Swaps the pane with its neighbor, or takes that edge.";
        "undo" "Pane: Move left" MoveLeft
            "Swaps the pane with its neighbor, or takes that edge.";
        "up" "Pane: Move up" MoveUp
            "Swaps the pane with its neighbor, or takes that edge.";
        "down" "Pane: Move down" MoveDown
            "Swaps the pane with its neighbor, or takes that edge.";
        "plus" "Session: New…" NewSession
            "A branch and a worktree of its own, with its files, panes, terminals and agents.";
        "trees" "Session: Go to…" SwitchSession
            "What is open side by side in this window. The others go on meanwhile.";
        "edit" "Session: Rename…" RenameSession
            "Only what it is called here. Its folder and branch stay as they are.";
        "close" "Session: Close" CloseSession
            "Its folder stays, and what is open in it comes back with it.";
        "layout" "View: Switch mode" SwitchLayout
            "Solo: one project. Parallel: several sessions. Crew: several agents on one task.";
        "theme" "View: Choose a theme…" ChooseTheme
            "Dark, light or as the system is. Each is shown as you go through the list.";
        "sidebar" "View: Show or hide the sidebar" ToggleSidebar
            "More room for your code.";
        "plus" "View: Zoom in" ZoomIn
            "Everything larger: files, code, terminals and agents. The wheel does it too, with ⌘ held.";
        "minus" "View: Zoom out" ZoomOut
            "Everything smaller. The wheel does it too, with ⌘ held.";
        "undo" "View: Actual size" ZoomReset
            "Everything back to 100 %, code too.";
        "plus" "Editor: Larger code" EditorZoomIn
            "Code and diffs, and nothing else.";
        "minus" "Editor: Smaller code" EditorZoomOut
            "Code and diffs, and nothing else.";
        "cup" "Awake: While an agent works" AwakeAgents
            "The computer does not go to sleep by itself while an agent works.";
        "cup" "Awake: While Hefest is open" AwakeOpen
            "The computer does not go to sleep by itself until you quit.";
        "cup" "Awake: Let the computer sleep" AwakeOff
            "It goes to sleep as it always does.";
        "cup" "Awake: Keep the screen on too, or let it turn off" AwakeScreen
            "A computer whose screen is on does not lock itself.";
        "zoom" "View: Full screen" ToggleFullScreen
            "The window fills the screen.";
        "up" "Edit: Move lines up" MoveLinesUp
            "The selected lines trade places with the one above.";
        "down" "Edit: Move lines down" MoveLinesDown
            "The selected lines trade places with the one below.";
        "copy" "Edit: Duplicate lines" DuplicateLines
            "A copy of the selected lines below them.";
        "edit" "Edit: Comment lines" ToggleComment
            "Turns the selected lines into comments, or back.";
        "edit" "Edit: Suggest what to type" Suggest
            "What could stand here, from the language server.";
        "refresh" "Edit: Restart the language servers" RestartServers
            "When what they say is out of date, as after installing packages by hand.";
        "edit" "Edit: Format the file" FormatFile
            "With the project's Prettier or Ruff, else the language server.";
        "check" "Edit: Fix linter problems" FixFile
            "Makes the changes ESLint or Ruff can make by themselves.";
        "folder" "Folder: Trust…" TrustFolder
            "Whether this folder may run its own tools, settings and build scripts.";
        "folder" "Setup: Open this folder's" OpenSetup
            "Opens the panes and agents that .hefest.yaml describes.";
        "edit" "Setup: Create for this folder" CreateSetup
            "Writes a .hefest.yaml: what this folder opens with.";
        "sliders" "Settings: Open config.yaml" Settings
            "Text sizes, zoom, colors, agents and more. A saved change shows at once.";
        "bug" "Help: Report a problem" ReportProblem
            "What is sent is shown first.";
        "pull" "Help: Check for updates" CheckForUpdates
            "Looks for a new version of Hefest and installs it if you want.";
        "trash" "Help: Uninstall Hefest" Uninstall
            "Removes the app and the hefest command. What goes is shown first.";
        "keyboard" "Help: Welcome and shortcuts" ShowHelp
            "How to start, and the shortcuts worth knowing.";
    }
}

impl Workspace {
    fn commands(&self, window: &Window) -> Vec<Choice> {
        let each = all().into_iter().map(|(icon, title, action, help)| {
            let keys = keys_of(action.as_ref(), window);
            let words = other_words(action.name());
            Choice::new(icon, title, move |_, window, cx| {
                window.dispatch_action(action.boxed_clone(), cx);
            })
            .words(words)
            .hint(keys)
            .help(help)
        });
        let more = self.plugins.commands().map(|c| {
            let task = c.task();
            Choice::new("terminal", c.title.clone(), move |w, window, cx| {
                w.run_task(task.clone(), window, cx);
            })
            .help(c.description.clone())
        });
        // First, as it is there only while something needs it.
        let set_up = self.installs().into_iter().map(|task| {
            let (title, help) = (task.title.clone(), task.detail.clone());
            Choice::new("terminal", title, move |w, window, cx| {
                w.run_task(task.clone(), window, cx);
            })
            .help(help)
        });
        set_up.chain(each).chain(more).collect()
    }

    /// Files, commands and text in one popup, opened at one of them with `text` typed.
    pub fn search_everywhere(
        &mut self,
        tab: Tab,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Open files first: with nothing typed, they are the likely ones.
        let mut files: Vec<String> = Vec::new();
        let open = self.editors().filter_map(|e| e.read(cx).path().cloned());
        files.extend(open.filter_map(|p| self.index.rel(&p)));
        let opened = files.len();
        let rest = self.index.files().iter();
        let rest: Vec<String> = rest.filter(|f| !files.contains(f)).cloned().collect();
        files.extend(rest);
        let source = Source::Everywhere {
            files,
            opened,
            commands: self.commands(window),
            tab,
        };
        let theme = self.theme;
        let picker = cx.new(|cx| {
            Picker::new("", source, theme, cx).with_text(text, text.len()..text.len(), cx)
        });
        self.show_picker(picker, window, cx);
    }

    pub fn open_palette(
        &mut self,
        _: &CommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_everywhere(Tab::Commands, "", window, cx);
    }

    /// What the plus of a pane offers.
    pub fn new_menu(&self, _: &Context<Self>) -> Vec<Choice> {
        let mut menu = vec![
            Choice::new("file", "Open a file…", |w, window, cx| {
                w.quick_open(&QuickOpen, window, cx);
            })
            .hint("⌘P"),
            Choice::new("terminal", "Terminal", |w, window, cx| {
                w.terminal_here(window, cx);
            }),
        ];
        menu.push(
            Choice::new("search", "Search", |w, window, cx| {
                let (asked, pane) = (Default::default(), w.focused);
                w.add_search_tab(asked, pane, window, cx);
            })
            .hint(crate::base::actions::SEARCH_TAB),
        );
        menu.extend(self.agent_choices());
        menu.push(Choice::new("history", "Git history", |w, window, cx| {
            w.open_history(window, cx);
        }));
        menu
    }
}
