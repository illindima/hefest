//! The configuration: `config.yaml` for every folder, plus a folder's own `.hefest.yaml`.
//! Every field has a default, so an empty file is valid, and unknown keys become warnings
//! instead of startup failures. [`setup`] describes the tabs and panes a folder opens with.

pub mod awake;
pub mod desktop;
mod edit;
pub mod lsp;
mod palettes;
pub mod setup;
pub mod theme;
pub mod trackers;

pub use awake::{AwakeConfig, AwakeWhen};
pub use desktop::DesktopConfig;
pub use lsp::LspConfig;
pub use setup::Setup;
pub use theme::{Palette, ThemeName};
pub use trackers::{Connection, Listed, Service, Source, Trackers};

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::agent::{PROGRAMS, Program, program};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub ui: UiConfig,
    /// How the app with its own window looks. It began on macOS, as `mac`.
    #[serde(rename = "app", alias = "mac")]
    pub desktop: DesktopConfig,
    pub keymap: KeymapConfig,
    pub files: FilesConfig,
    pub editor: EditorConfig,
    pub diff: DiffConfig,
    pub terminal: TerminalConfig,
    pub agents: AgentsConfig,
    /// When the computer is kept from going to sleep.
    pub awake: AwakeConfig,
    pub brain: BrainConfig,
    /// Language servers: errors and warnings in the editor.
    pub lsp: LspConfig,
    /// Plugins that are not used.
    pub plugins: crate::plugin::PluginsConfig,
    /// The tabs a folder opens with when it has no saved layout (and no `.hefest.yaml`).
    pub setup: Setup,
}

/// A folder's own `.hefest.yaml`: its setup, used instead of the one in `config.yaml`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectConfig {
    pub setup: Setup,
}

impl ProjectConfig {
    /// The file name in a folder.
    pub const FILE: &str = ".hefest.yaml";

    /// A starter `.hefest.yaml`: files, Claude Code and a terminal.
    pub const TEMPLATE: &str = r#"# What this folder opens with when it has no saved layout. Commit it for your team.
# "Setup: open" in the palette (ctrl+p) applies it now, replacing the open tabs.
#
# Views: files, git, history, search, agents, brain, welcome, help, terminal, claude,
# copilot, codex, kiro; with options: editor: <file>, terminal: <shell> (and run: <command>),
# agent: <custom agent>, view: <name>. Any pane or split can take size: <percent>.
setup:
  tabs:
    - name: code
      split: right            # right: side by side | down: stacked
      panes:
        - files
        - split: down
          size: 75
          panes:
            - claude
            - terminal
"#;

    pub fn from_yaml(s: &str) -> Result<(ProjectConfig, Vec<String>), ConfigError> {
        parse(s, ProjectConfig::FILE)
    }
}

/// Parses YAML into `T`, with a warning for every unknown key.
pub(crate) fn parse<T: serde::de::DeserializeOwned + Default>(
    s: &str,
    file: &str,
) -> Result<(T, Vec<String>), ConfigError> {
    // An empty (or comments-only) file is all defaults.
    if s.lines()
        .all(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
    {
        return Ok((T::default(), Vec::new()));
    }
    let de = serde_yaml_ng::Deserializer::from_str(s);
    let mut warnings = Vec::new();
    let value = serde_ignored::deserialize(de, |path| {
        warnings.push(format!("{file}: unknown key `{path}` ignored"));
    })
    .map_err(|e| ConfigError(e.to_string()))?;
    Ok((value, warnings))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrainConfig {
    /// Tokens of notes at most when copying the relevant notes.
    pub budget_tokens: usize,
    /// Give Claude Code agents the brain's MCP tools (search, capture to the inbox).
    pub mcp: bool,
}

impl Default for BrainConfig {
    fn default() -> Self {
        Self {
            budget_tokens: 1500,
            mcp: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentsConfig {
    /// The Claude Code program. Empty: `claude` on `PATH`.
    pub claude: String,
    /// The GitHub Copilot CLI program (runs in a terminal pane). Empty: `copilot` on `PATH`.
    pub copilot: String,
    /// The OpenAI Codex CLI program. Empty: `codex` on `PATH`.
    pub codex: String,
    /// The Kiro CLI program. Empty: `kiro-cli` on `PATH`.
    pub kiro: String,
    /// An agent is told before it changes a file that another worktree has changed, too.
    pub warn: bool,
    /// Agents may open files, searches, sessions and other agents in Hefest's window.
    pub control: bool,
    /// Model for Claude Code (`--model`); empty: its default.
    pub model: String,
    /// Claude Code permission mode: `default` (ask), `acceptEdits`, `plan`,
    /// `bypassPermissions`. Empty: `default`.
    pub permission_mode: String,
    /// Alert when an agent you are not looking at needs you or finishes: a bell and a
    /// desktop notification through the terminal (where it supports them).
    pub notify: bool,
    /// Agents go on when Hefest is closed, or another folder is opened, until you close them.
    pub keep_running: bool,
    /// Who writes commit messages when asked: `claude`, `copilot`, or empty for the first of
    /// them that is installed.
    pub commit: String,
    /// The model Claude Code writes them with; empty: its default.
    pub commit_model: String,
    /// More agents: any interactive CLI, run in a pane like Claude Code.
    pub custom: BTreeMap<String, CustomAgent>,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        AgentsConfig {
            claude: String::new(),
            copilot: String::new(),
            codex: String::new(),
            kiro: String::new(),
            warn: true,
            control: true,
            model: String::new(),
            permission_mode: String::new(),
            notify: true,
            keep_running: true,
            commit: String::new(),
            commit_model: "haiku".into(),
            custom: BTreeMap::new(),
        }
    }
}

impl AgentsConfig {
    /// What the settings say a known program is called with; empty: nothing.
    pub fn command_of(&self, name: &str) -> &str {
        match name {
            "claude" => self.claude.trim(),
            "copilot" => self.copilot.trim(),
            "codex" => self.codex.trim(),
            "kiro" => self.kiro.trim(),
            _ => "",
        }
    }

    /// Every agent that can be started: its name, and the program if Hefest knows it.
    pub fn choices(&self) -> Vec<(String, Option<&'static Program>)> {
        let known = PROGRAMS.iter().map(|p| (p.name.to_string(), Some(p)));
        let own = self.custom.keys().filter(|n| program(n).is_none());
        known.chain(own.map(|n| (n.clone(), None))).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomAgent {
    pub command: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorConfig {
    /// Typing an opening bracket or quote adds the closing one.
    pub auto_close: bool,
    /// Saving a file formats it first, with Prettier, Ruff or the language server.
    pub format_on_save: bool,
    /// Suggestions from the language server while typing; `ctrl+space` asks for them anyway.
    pub suggest: bool,
    /// Who last changed the cursor's line, and when, beside it.
    pub blame: bool,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            auto_close: true,
            format_on_save: false,
            suggest: true,
            blame: true,
        }
    }
}

/// How changes are shown at first; keys and buttons switch it.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DiffConfig {
    pub view: DiffLayout,
    /// The whole file with its changes, not only the lines around them.
    pub whole_file: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffLayout {
    /// Side by side where there is room for it.
    #[default]
    Auto,
    SideBySide,
    /// One column: removed lines above the added ones.
    Unified,
}

impl DiffLayout {
    /// The narrowest view that `Auto` divides, in characters.
    pub const ROOM: usize = 90;

    /// Whether a view this wide shows the old file beside the new one.
    pub fn divides(self, columns: usize) -> bool {
        match self {
            Self::Auto => columns >= Self::ROOM,
            Self::SideBySide => true,
            Self::Unified => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalConfig {
    /// Shell for new terminals: a profile name (`zsh`, `pwsh`, `Git Bash`, `WSL: Ubuntu`) or
    /// a program. Empty: the first one found (`$SHELL` on Unix, PowerShell on Windows).
    pub shell: String,
    /// Copy the mouse selection to the clipboard when the button is released.
    pub copy_on_select: CopyOnSelect,
}

/// A bool that defaults to true (serde's `default` attribute needs a type for that).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CopyOnSelect(pub bool);

impl Default for CopyOnSelect {
    fn default() -> Self {
        CopyOnSelect(true)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub theme: ThemeName,
    pub icons: IconMode,
    pub status_bar: bool,
    /// Tall tabs (number, name, agent marks) or a one-line bar.
    pub tabs: TabBar,
    pub mouse: bool,
    /// Upper bound on frames per second; input is coalesced into at most this many frames.
    pub max_fps: u16,
    /// Look for a new Hefest release at every start (one request to github.com).
    pub check_updates: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: ThemeName::Dark,
            icons: IconMode::Auto,
            status_bar: true,
            tabs: TabBar::Large,
            mouse: true,
            max_fps: 60,
            check_updates: true,
        }
    }
}

/// What the file explorer shows. Search leaves out what git ignores, whatever this says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilesConfig {
    /// Files and folders whose names begin with a dot, ignored by git or not.
    pub hidden: bool,
    /// What else git ignores, such as `node_modules`.
    pub ignored: bool,
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            hidden: true,
            ignored: false,
        }
    }
}

/// One of the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesShown {
    Hidden,
    Ignored,
}

impl FilesShown {
    /// Its name in `config.yaml`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Hidden => "hidden",
            Self::Ignored => "ignored",
        }
    }
}

impl FilesConfig {
    /// Whether folders have to be read for it: the list of files has nothing git ignores, and
    /// no empty folders.
    pub fn looks(self) -> bool {
        self.hidden || self.ignored
    }

    pub fn get(self, what: FilesShown) -> bool {
        match what {
            FilesShown::Hidden => self.hidden,
            FilesShown::Ignored => self.ignored,
        }
    }

    /// Shows it if it was not shown, or hides it. Whether it is shown now.
    pub fn switch(&mut self, what: FilesShown) -> bool {
        let field = match what {
            FilesShown::Hidden => &mut self.hidden,
            FilesShown::Ignored => &mut self.ignored,
        };
        *field = !*field;
        *field
    }

    /// `text`, a `config.yaml`, with that. Everything else in it stays as written. `None`: it is
    /// written in a way this cannot change.
    pub fn with(self, text: &str, what: FilesShown) -> Option<String> {
        let value = self.get(what).to_string();
        edit::set(text, &["files"], what.key(), &value, |c| match what {
            FilesShown::Hidden => c.files.hidden = self.hidden,
            FilesShown::Ignored => c.files.ignored = self.ignored,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabBar {
    /// Three rows: each tab a box with its number, name and its agents' marks (one row in
    /// windows under 20 rows).
    #[default]
    Large,
    /// One row.
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconMode {
    /// Unicode box drawing unless the terminal looks unable to show it.
    #[default]
    Auto,
    /// Nerd Font glyphs (requires a patched font).
    Nerd,
    /// Plain ASCII only.
    Ascii,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KeymapConfig {
    pub mode: KeymapMode,
    /// The main shortcut modifier: `ctrl+s` or `cmd+s`.
    pub modifier: ModifierMode,
    /// `key sequence -> command id`; an empty id unbinds the sequence.
    pub bindings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModifierMode {
    /// `cmd` on macOS when the terminal can report it (kitty keyboard protocol), else `ctrl`.
    #[default]
    Auto,
    Ctrl,
    /// `cmd` (Super elsewhere). `ctrl` keeps working as a fallback.
    Cmd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeymapMode {
    #[default]
    Default,
    /// Modal editing in editor panes (used from M1).
    Vim,
}

#[derive(Debug, thiserror::Error)]
#[error("invalid config: {0}")]
pub struct ConfigError(String);

impl ConfigError {
    pub(crate) fn new(text: String) -> Self {
        Self(text)
    }
}

impl Config {
    /// Parses `config.yaml`, returning the config and warnings for ignored (unknown) keys.
    pub fn from_yaml(s: &str) -> Result<(Config, Vec<String>), ConfigError> {
        parse(s, "config.yaml")
    }

    /// A commented template with every default, for `hefest --print-default-config`.
    pub fn template() -> &'static str {
        TEMPLATE
    }
}

const TEMPLATE: &str = r#"# Hefest configuration.
# Location: %APPDATA%\hefest\config.yaml on Windows, ~/.config/hefest/config.yaml elsewhere
# (or $XDG_CONFIG_HOME/hefest, or $HEFEST_CONFIG_DIR). Every key is optional.

ui:
  # dark | forge | contrast | nord | tokyo_night | catppuccin | gruvbox | rose_pine
  # light | paper | catppuccin_latte | gruvbox_light | rose_pine_dawn
  theme: dark
  icons: auto          # auto | nerd | ascii
  status_bar: true
  tabs: large          # large (number, name, agents' status) | compact (one line)
  mouse: true          # click to focus panes and tabs
  max_fps: 60
  check_updates: true  # look for a new release at every start; `hefest update` installs it

app:                   # the app with its own window; a saved change shows at once
  theme: auto          # auto (dark or light, as the system is), or any of those above
  layout: solo         # solo (one project) | parallel (several sessions, a card for each)
  # percent, 70 to 200: everything, code and terminals too; cmd or ctrl with plus, minus, 0, or
  # with the wheel
  zoom: 100
  editor_zoom: 100     # percent, 50 to 400, on top of that: code and diffs alone
  # as in Visual Studio Code: code and terminals are 12 on macOS, and 14 elsewhere
  # text_size: 13      # menus, tabs, panels
  # explorer_size: 13  # the file explorer
  # editor_size: 12    # code and diffs
  # terminal_size: 12  # shells and agents
  code_font: Menlo     # any installed monospaced font (Menlo is Consolas on Windows)

keymap:
  mode: default        # default | vim (vim keys in the editor)
  # auto: cmd on macOS if the terminal reports it (kitty, Ghostty, WezTerm, iTerm2 CSI u),
  # otherwise ctrl. ctrl shortcuts always keep working.
  modifier: auto       # auto | ctrl | cmd
  bindings: {}
  # bindings:
  #   "ctrl+k": palette.open        # key sequence: command id
  #   "ctrl+] v": pane.split_right
  #   "ctrl+p": ""                  # an empty id unbinds

files:                 # what the file explorer shows
  hidden: true         # files and folders that begin with a dot, such as .github and .venv
  ignored: false       # what else git ignores, such as node_modules; search never looks there

editor:
  auto_close: true     # typing ( [ { or a quote adds the closing one
  format_on_save: false  # with the project's Prettier or Ruff, else the language server
  suggest: true          # what could be typed, from the language server; ctrl+space asks
  blame: true            # who last changed the cursor's line, beside it

diff:                  # changes in git; `v` and `f` switch while you read
  view: auto           # auto (side by side where it fits) | side_by_side | unified
  whole_file: false    # true: the whole file, not only the lines around each change

terminal:
  shell: ""            # empty: $SHELL on Unix, pwsh/powershell on Windows; or zsh, cmd, "Git Bash", "WSL: Ubuntu", a path
  copy_on_select: true

agents:
  claude: ""           # Claude Code program; empty: `claude` on PATH
  copilot: ""          # GitHub Copilot CLI; empty: `copilot` on PATH
  codex: ""            # OpenAI Codex CLI; empty: `codex` on PATH
  kiro: ""             # Kiro CLI; empty: `kiro-cli` on PATH
  warn: true           # tell an agent before it changes a file that another worktree changed, too
  control: true        # agents may open files, searches, sessions and other agents in Hefest
  model: ""            # e.g. opus; empty: Claude Code's default
  permission_mode: ""  # default (ask) | acceptEdits | plan | bypassPermissions
  notify: true         # bell + desktop notification when an agent out of sight needs you
  keep_running: true   # agents go on when Hefest is closed; `hefest agents` lists them
  commit: ""           # who writes commit messages: claude | copilot; empty: the first one found
  commit_model: haiku  # the model Claude Code writes them with; empty: its default
  custom: {}
  # custom:            # any other agent CLI, run in a pane like Claude Code
  #   gemini:
  #     command: gemini
  #     args: []

awake:                 # keeps the computer from going to sleep by itself
  when: off            # off | agents (while one works) | open (while Hefest is open)
  screen: true         # the screen stays on too, so the computer does not lock itself

brain:
  budget_tokens: 1500  # tokens of notes at most when copying the relevant notes
  mcp: true            # give Claude Code, Copilot and Codex the brain's tools (`hefest mcp`)

# Language servers check open files: errors and warnings are underlined, F8 goes to the
# next one. Built in (used when found in the project or on PATH): TypeScript, Angular,
# ESLint, Prettier, pyright, Ruff, Roslyn, rust-analyzer, gopls, clangd, and more.
lsp:
  enabled: true
  inline_messages: true  # each problem's message at the end of its line
  prepare: true          # get build settings from Xcode, CMake and Meson in trusted folders
  hide_false_errors: true  # where a project is not set up yet
  servers: {}
  # servers:             # per language, as named in the status bar (lowercase)
  #   python:
  #     command: pylsp
  #     args: []
  #   rust:
  #     command: ""      # empty: no checking for this language
  #   eslint:            # the same for angular, eslint, prettier and ruff
  #     command: ""

# What Hefest knows about languages and tools comes from plugins, built in or installed:
# `hefest plugin` lists them, `hefest plugin add owner/repository` installs one.
plugins:
  off: []                # names of plugins to leave out

# The tabs a folder opens with the first time (later its saved layout is used). A
# folder's own .hefest.yaml with a `setup:` wins over this one.
setup:
  tabs: []
  # tabs:
  #   - name: code
  #     split: right          # right: side by side | down: stacked
  #     panes:
  #       - files
  #       - editor: README.md
  #         size: 60          # percent of the split
  #       - split: down
  #         panes:
  #           - claude
  #           - terminal: zsh
  #             run: cargo watch -x test
  #   - name: agents
  #     panes: [claude, claude, copilot]
  # Views: files, git, history, search, agents, brain, welcome, help, terminal, claude,
  # copilot, codex, kiro; with options: editor: <file>, terminal: <shell> (+ run:), agent: <name>,
  # view: <name> (to give it a size).
"#;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn empty_and_template_parse_to_defaults() {
        let (c, w) = Config::from_yaml("").unwrap();
        assert_eq!(c, Config::default());
        assert!(w.is_empty());

        let (c, w) = Config::from_yaml(Config::template()).unwrap();
        assert_eq!(c, Config::default());
        assert!(w.is_empty(), "{w:?}");
    }

    #[test]
    fn partial_config_and_unknown_keys() {
        let src = r#"
ui:
  theme: light
  colour: red
keymap:
  bindings:
    "ctrl+k": palette.open
setup:
  tabs:
    - panes: [claude]
"#;
        let (c, w) = Config::from_yaml(src).unwrap();
        assert_eq!(c.ui.theme, ThemeName::Light);
        assert!(c.ui.status_bar);
        assert_eq!(c.keymap.bindings.get("ctrl+k").unwrap(), "palette.open");
        assert_eq!(c.setup.tabs.len(), 1);
        assert_eq!(w, vec!["config.yaml: unknown key `ui.colour` ignored"]);
    }

    #[test]
    fn bad_values_are_errors() {
        assert!(Config::from_yaml("ui:\n  theme: neon").is_err());
        assert!(Config::from_yaml("ui: [").is_err());
    }

    #[test]
    fn a_project_file_holds_a_setup() {
        let (p, w) =
            ProjectConfig::from_yaml("setup:\n  tabs:\n    - panes: [files, claude]\n").unwrap();
        assert!(w.is_empty());
        assert_eq!(p.setup.tabs[0].panes.len(), 2);
        assert_eq!(
            ProjectConfig::from_yaml("# nothing yet\n").unwrap().0,
            ProjectConfig::default()
        );
        let (starter, w) = ProjectConfig::from_yaml(ProjectConfig::TEMPLATE).unwrap();
        assert!(w.is_empty(), "{w:?}");
        let layout = starter.setup.layout(std::path::Path::new("/w")).unwrap();
        assert_eq!(layout.tabs[0].panes.len(), 3);
    }
}
