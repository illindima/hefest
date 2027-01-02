//! The static command registry. The palette lists these and the keymap binds to their ids.

use crate::action::{Action, KeepAwake, OfferAnswer, PaneCommand};
use crate::{GitCommand, PromptKind};
use hefest_core::config::{AwakeWhen, FilesShown, ThemeName};
use hefest_core::model::agent::Answer;
use hefest_core::model::find::FindRequest;
use hefest_core::model::layout::{Arrange, Axis, Dir, PaneKind};
use hefest_core::model::task::What;

#[derive(Debug, PartialEq)]
pub struct Command {
    /// Stable id used in config files, e.g. `"pane.split_right"`.
    pub id: &'static str,
    /// Human-readable title shown in the palette.
    pub title: &'static str,
    pub action: Action,
}

macro_rules! commands {
    ($( $id:literal, $title:literal => $action:expr; )*) => {
        pub static COMMANDS: &[Command] = &[
            $( Command { id: $id, title: $title, action: $action }, )*
        ];
    };
}

commands! {
    "app.quit", "Quit Hefest" => Action::Quit;
    "palette.open", "Show command palette" => Action::OpenPalette;
    "help.open", "Help: keyboard shortcuts" =>
        Action::OpenOrFocus { kind: PaneKind::Help, axis: Axis::Horizontal };
    "welcome.open", "Open welcome pane" =>
        Action::OpenOrFocus { kind: PaneKind::Welcome, axis: Axis::Horizontal };

    "pane.split_right", "Pane: split right" =>
        Action::Split { axis: Axis::Horizontal, kind: PaneKind::Scratch };
    "pane.split_down", "Pane: split down" =>
        Action::Split { axis: Axis::Vertical, kind: PaneKind::Scratch };
    "pane.split_left", "Pane: split left" => Action::SplitBefore { axis: Axis::Horizontal };
    "pane.split_up", "Pane: split up" => Action::SplitBefore { axis: Axis::Vertical };
    "pane.close", "Pane: close" => Action::ClosePane;
    "pane.zoom", "Pane: toggle zoom" => Action::ToggleZoom;
    "pane.grid", "Pane: arrange all as a grid" => Action::Arrange(Arrange::Grid);
    "pane.columns", "Pane: arrange all side by side" => Action::Arrange(Arrange::Columns);
    "pane.rows", "Pane: arrange all one above the other" => Action::Arrange(Arrange::Rows);
    "pane.main", "Pane: this one large, the others beside it" => Action::Arrange(Arrange::Main);
    "pane.even", "Pane: give all the same size" => Action::EvenOut;
    "pane.focus_next", "Pane: focus next" => Action::FocusNext;
    "pane.focus_prev", "Pane: focus previous" => Action::FocusPrev;
    "pane.focus_left", "Pane: focus left" => Action::FocusDir(Dir::Left);
    "pane.focus_right", "Pane: focus right" => Action::FocusDir(Dir::Right);
    "pane.focus_up", "Pane: focus up" => Action::FocusDir(Dir::Up);
    "pane.focus_down", "Pane: focus down" => Action::FocusDir(Dir::Down);
    "pane.move_left", "Pane: move left (swap, or take the left edge)" => Action::MovePane(Dir::Left);
    "pane.move_right", "Pane: move right (swap, or take the right edge)" => Action::MovePane(Dir::Right);
    "pane.move_up", "Pane: move up (swap, or take the top)" => Action::MovePane(Dir::Up);
    "pane.move_down", "Pane: move down (swap, or take the bottom)" => Action::MovePane(Dir::Down);
    "pane.move", "Pane: move mode (arrows move the pane, esc ends)" => Action::StartMovePane;
    "pane.focus_1", "Pane: focus pane 1" => Action::FocusIndex(0);
    "pane.focus_2", "Pane: focus pane 2" => Action::FocusIndex(1);
    "pane.focus_3", "Pane: focus pane 3" => Action::FocusIndex(2);
    "pane.focus_4", "Pane: focus pane 4" => Action::FocusIndex(3);
    "pane.focus_5", "Pane: focus pane 5" => Action::FocusIndex(4);
    "pane.focus_6", "Pane: focus pane 6" => Action::FocusIndex(5);
    "pane.focus_7", "Pane: focus pane 7" => Action::FocusIndex(6);
    "pane.focus_8", "Pane: focus pane 8" => Action::FocusIndex(7);
    "pane.focus_9", "Pane: focus pane 9" => Action::FocusIndex(8);
    "pane.grow_width", "Pane: increase width" =>
        Action::ResizePane { axis: Axis::Horizontal, grow: true };
    "pane.shrink_width", "Pane: decrease width" =>
        Action::ResizePane { axis: Axis::Horizontal, grow: false };
    "pane.grow_height", "Pane: increase height" =>
        Action::ResizePane { axis: Axis::Vertical, grow: true };
    "pane.shrink_height", "Pane: decrease height" =>
        Action::ResizePane { axis: Axis::Vertical, grow: false };

    "folder.add", "Workplace: add a folder or repository to this one…" =>
        Action::OpenPrompt { kind: PromptKind::AddFolder, text: String::new() };
    "folder.remove", "Workplace: take a folder out…" => Action::RemoveFolder(None);
    "folder.trust", "Folder: trust it, or stop trusting it…" => Action::AskTrust;
    "setup.open", "Setup: open this folder's tabs (replaces the current ones)" => Action::OpenSetup;
    "setup.create", "Setup: write a .hefest.yaml for this folder" => Action::CreateSetup;
    "hefest.update", "Hefest: update to the newest release" => Action::UpdateHefest;
    "hefest.report", "Hefest: report a problem…" => Action::ReportProblem;
    "tab.new", "Tab: new" => Action::NewTab;
    "tab.close", "Tab: close" => Action::CloseTab;
    "tab.next", "Tab: next" => Action::NextTab;
    "tab.prev", "Tab: previous" => Action::PrevTab;
    "tab.goto_1", "Tab: go to 1" => Action::GotoTab(0);
    "tab.goto_2", "Tab: go to 2" => Action::GotoTab(1);
    "tab.goto_3", "Tab: go to 3" => Action::GotoTab(2);
    "tab.goto_4", "Tab: go to 4" => Action::GotoTab(3);
    "tab.goto_5", "Tab: go to 5" => Action::GotoTab(4);
    "tab.goto_6", "Tab: go to 6" => Action::GotoTab(5);
    "tab.goto_7", "Tab: go to 7" => Action::GotoTab(6);
    "tab.goto_8", "Tab: go to 8" => Action::GotoTab(7);
    "tab.goto_9", "Tab: go to 9" => Action::GotoTab(8);

    "file.find", "Go to file…" => Action::OpenFinder;
    "file.preview", "File: preview Markdown, HTML, SVG (or back to the text)" => Action::TogglePreview;
    "file.new", "New file or folder…" =>
        Action::OpenPrompt { kind: PromptKind::NewFile, text: String::new() };
    "filetree.toggle", "File tree: open / focus / close" => Action::ToggleFileTree;
    "filetree.hidden", "File tree: show or hide hidden files and folders" =>
        Action::SwitchFilesShown(FilesShown::Hidden);
    "filetree.ignored", "File tree: show or hide what git ignores (node_modules)" =>
        Action::SwitchFilesShown(FilesShown::Ignored);
    "search.project", "Find in files (whole project)…" => Action::FindInFiles(FindRequest::PROJECT);
    "search.usages", "Find usages of the word under the cursor" => Action::FindUsages;
    "nav.definition", "Go to definition" => Action::GotoDefinition;
    "nav.peek", "Peek at the definition, without leaving the file" => Action::PeekDefinition;
    "nav.other_side", "Go to the template, or its component" => Action::GotoOtherSide;
    "terminal.new", "Terminal: new (below the focused pane)" => Action::NewTerminal { shell: None };
    "terminal.choose", "Terminal: new with shell…" =>
        Action::OpenPrompt { kind: PromptKind::TerminalShell, text: String::new() };
    "terminal.copy_mode", "Terminal: copy mode (select and search the scrollback)" => Action::PaneCommand(PaneCommand::CopyMode);
    "terminal.send_prefix", "Terminal: send ctrl+] to the program" => Action::PaneCommand(PaneCommand::SendPrefix);
    "terminal.clear", "Terminal: clear screen and scrollback" => Action::PaneCommand(PaneCommand::Clear);
    "agents.open", "Agents: overview (every agent and what it is doing)" => Action::OpenAgents;
    "worktrees.open", "Worktrees: what changed in each, and who works there" => Action::OpenWorktrees;
    "tasks.open", "Tasks: what there is to do, here and in your trackers" => Action::OpenTickets;
    "tasks.connect", "Tasks: connect a tracker (Jira, Azure DevOps, GitHub, GitLab, Linear)…" =>
        Action::OpenPrompt { kind: PromptKind::ConnectTracker, text: String::new() };
    "agents.next", "Agents: go to the next one that needs you" => Action::NextWaiting;
    "agents.history", "Agents: continue a past conversation…" => Action::OpenHistory;
    "agent.leave", "Agent: close its pane, leave it running in the background" => Action::LeaveAgent(None);
    "agent.new", "Agent: new Claude Code" => Action::NewAgent { program: None };
    "agent.copilot", "Agent: new GitHub Copilot CLI" =>
        Action::NewAgent { program: Some(std::borrow::Cow::Borrowed("copilot")) };
    "agent.codex", "Agent: new OpenAI Codex CLI" =>
        Action::NewAgent { program: Some(std::borrow::Cow::Borrowed("codex")) };
    "agent.kiro", "Agent: new Kiro CLI" =>
        Action::NewAgent { program: Some(std::borrow::Cow::Borrowed("kiro")) };
    "agent.allow", "Agent: allow what the one in front asks for, once" => Action::AnswerHere(Answer::Allow);
    "agent.deny", "Agent: say no to what the one in front asks for" => Action::AnswerHere(Answer::Deny);
    "agent.there", "Agent: let the one in front ask in its own terminal" => Action::AnswerHere(Answer::There);
    "agent.tests", "Agents: tests they have to pass before they are done…" => Action::AskTests;
    "agent.kiro_reports", "Agents: let Kiro tell Hefest what it does" => Action::LetKiroReport;
    "agent.choose", "Agent: new agent (claude, copilot, codex, kiro or a custom one)…" =>
        Action::OpenPrompt { kind: PromptKind::AgentName, text: String::new() };
    "agent.attach", "Agent: send the selection (or this file and line) to the agent" => Action::AttachToAgent;
    "awake.agents", "Awake: keep the computer awake while an agent works" =>
        Action::KeepAwake(KeepAwake::When(AwakeWhen::Agents));
    "awake.open", "Awake: keep the computer awake while Hefest is open" =>
        Action::KeepAwake(KeepAwake::When(AwakeWhen::Open));
    "awake.off", "Awake: let the computer sleep" => Action::KeepAwake(KeepAwake::When(AwakeWhen::Off));
    "awake.screen", "Awake: keep the screen on too, or let it turn off" => Action::KeepAwake(KeepAwake::Screen);
    "theme.dark", "Theme: Hefest Dark" => Action::SetTheme(ThemeName::Dark);
    "theme.forge", "Theme: Forge" => Action::SetTheme(ThemeName::Forge);
    "theme.contrast", "Theme: High Contrast" => Action::SetTheme(ThemeName::Contrast);
    "theme.nord", "Theme: Nord" => Action::SetTheme(ThemeName::Nord);
    "theme.tokyo_night", "Theme: Tokyo Night" => Action::SetTheme(ThemeName::TokyoNight);
    "theme.catppuccin", "Theme: Catppuccin Mocha" => Action::SetTheme(ThemeName::Catppuccin);
    "theme.gruvbox", "Theme: Gruvbox" => Action::SetTheme(ThemeName::Gruvbox);
    "theme.rose_pine", "Theme: Rosé Pine" => Action::SetTheme(ThemeName::RosePine);
    "theme.light", "Theme: Hefest Light" => Action::SetTheme(ThemeName::Light);
    "theme.paper", "Theme: Paper" => Action::SetTheme(ThemeName::Paper);
    "theme.catppuccin_latte", "Theme: Catppuccin Latte" => Action::SetTheme(ThemeName::CatppuccinLatte);
    "theme.gruvbox_light", "Theme: Gruvbox Light" => Action::SetTheme(ThemeName::GruvboxLight);
    "theme.rose_pine_dawn", "Theme: Rosé Pine Dawn" => Action::SetTheme(ThemeName::RosePineDawn);
    "brain.open", "Brain: notes and search" => Action::OpenBrain;
    "brain.create", "Brain: create a brain for this folder (and tell Claude Code)" => Action::CreateBrain;
    "brain.note", "Brain: new note from the selection" => Action::NoteFromSelection;
    "brain.copy_context", "Brain: copy the notes relevant here" => Action::CopyBrainContext;
    "nav.back", "Navigate back (to where you jumped from)" => Action::NavBack;
    "nav.forward", "Navigate forward" => Action::NavForward;
    "search.window", "Find tool window (kept search results)" => Action::OpenSearch;
    "editor.save", "Editor: save" => Action::PaneCommand(PaneCommand::Save);
    "editor.find", "Editor: find" => Action::PaneCommand(PaneCommand::Find);
    "editor.replace", "Editor: find and replace" => Action::PaneCommand(PaneCommand::Replace);
    "editor.goto_line", "Editor: go to line" => Action::PaneCommand(PaneCommand::GotoLine);
    "editor.undo", "Editor: undo" => Action::PaneCommand(PaneCommand::Undo);
    "editor.redo", "Editor: redo" => Action::PaneCommand(PaneCommand::Redo);
    "editor.select_all", "Editor: select all" => Action::PaneCommand(PaneCommand::SelectAll);
    "editor.move_line_up", "Editor: move the line (or selected lines) up" =>
        Action::PaneCommand(PaneCommand::MoveLinesUp);
    "editor.move_line_down", "Editor: move the line (or selected lines) down" =>
        Action::PaneCommand(PaneCommand::MoveLinesDown);
    "editor.duplicate_line", "Editor: duplicate the line (or selected lines)" =>
        Action::PaneCommand(PaneCommand::DuplicateLines);
    "editor.toggle_comment", "Editor: comment or uncomment the line (or selected lines)" =>
        Action::PaneCommand(PaneCommand::ToggleComment);

    "editor.suggest", "Editor: suggest what to type (language server)" =>
        Action::PaneCommand(PaneCommand::Suggest);
    "editor.info", "Editor: what is this (type and documentation)" =>
        Action::PaneCommand(PaneCommand::Info);
    "editor.format", "Editor: format the file (Prettier, Ruff or the language server)" =>
        Action::RewriteFile { fix: false };
    "editor.fix", "Editor: fix what the linter can (ESLint, Ruff)" => Action::RewriteFile { fix: true };
    "editor.restart_servers", "Editor: restart the language servers" => Action::RestartServers;
    "offer.install", "Install what is missing (the box at the bottom right)" =>
        Action::AnswerOffer(OfferAnswer::Install);
    "offer.close", "Missing: not now" => Action::AnswerOffer(OfferAnswer::NotNow);
    "offer.never", "Missing: do not offer this again" => Action::AnswerOffer(OfferAnswer::Never);
    "editor.line_story", "Git: who changed this line, and what they did to it" =>
        Action::PaneCommand(PaneCommand::LineStory);
    "editor.blame", "Git: blame (who changed each line)" => Action::PaneCommand(PaneCommand::Blame);
    "editor.next_problem", "Go to the next problem (error, warning)" =>
        Action::PaneCommand(PaneCommand::NextProblem);
    "editor.prev_problem", "Go to the previous problem" =>
        Action::PaneCommand(PaneCommand::PrevProblem);

    "project.run", "Project: run…" => Action::Task(What::Run);
    "project.test", "Project: test (the one at the cursor, its class, a project)…" =>
        Action::Task(What::Test);
    "project.build", "Project: build" => Action::Task(What::Build);

    "git.open", "Git: source control (status, stage, commit)" => Action::ToggleGit;
    "git.log", "Git: history" => Action::OpenLog;
    "git.commit", "Git: commit…" => Action::Git(GitCommand::Commit);
    "git.write_message", "Git: write the commit message with an agent (again: stop)" =>
        Action::Git(GitCommand::WriteMessage);
    "git.amend", "Git: amend last commit…" => Action::Git(GitCommand::Amend);
    "git.stage_all", "Git: stage all changes" => Action::Git(GitCommand::StageAll);
    "git.unstage_all", "Git: unstage all" => Action::Git(GitCommand::UnstageAll);
    "git.fetch", "Git: fetch" => Action::Git(GitCommand::Fetch);
    "git.pull", "Git: pull" => Action::Git(GitCommand::Pull);
    "git.push", "Git: push" => Action::Git(GitCommand::Push);
    "git.next_repo", "Git: show the next repository" => Action::Git(GitCommand::NextRepo);
    "git.branches", "Git: branches (switch, create, delete)" => Action::Git(GitCommand::Branches);
    "git.stash", "Git: stash all changes…" => Action::Git(GitCommand::Stash);
    "git.stash_pop", "Git: pop latest stash" => Action::Git(GitCommand::StashPop);
    "git.clone", "Git: clone repository…" => Action::Git(GitCommand::Clone);
    "git.refresh", "Git: refresh status" => Action::Git(GitCommand::Refresh);
    "workspace.open", "Open folder…" =>
        Action::OpenPrompt { kind: PromptKind::OpenFolder, text: String::new() };

    "layout.save", "Layout: save" => Action::SaveLayout;
    "layout.load", "Layout: load" => Action::LoadLayout;
}

pub fn find(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<_> = COMMANDS.iter().map(|c| c.id).collect();
        ids.sort();
        let len = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), len);
    }

    #[test]
    fn find_works() {
        assert_eq!(find("app.quit").map(|c| c.title), Some("Quit Hefest"));
        assert!(find("nope").is_none());
    }
}
