# The guide to Hefest

Everything Hefest does, in detail. What it is and what it looks like: the [README](../README.md). The window of the
macOS and Windows app, with its keys: [Hefest with its own window](../desktop/README.md).

- [Install](#install)
- [Quick start](#quick-start)
- [Shortcuts](#shortcuts)
- [Search](#search)
- [Code navigation](#code-navigation)
- [Errors and warnings](#errors-and-warnings)
- [Trusting a folder](#trusting-a-folder)
- [Several folders at once](#several-folders-at-once)
- [Previews](#previews)
- [Running and testing](#running-and-testing)
- [Plugins](#plugins)
- [Adding a language server](#adding-a-language-server)
- [Terminals](#terminals)
- [Agents](#agents)
- [Staying awake](#staying-awake)
- [Worktrees](#worktrees)
- [Tasks](#tasks)
- [Reopening a folder](#reopening-a-folder)
- [Second brain](#second-brain)
- [Languages](#languages)
- [Git](#git)
- [Configuration and setup](#configuration-and-setup)
- [Platforms](#platforms)

## Install

**macOS and Linux:**

```sh
curl -fsSL https://github.com/illindima/hefest/releases/latest/download/install.sh | sh
```

**Windows** (PowerShell):

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/illindima/hefest/releases/latest/download/install.ps1 | iex"
```

The script picks the build for your system (macOS Apple silicon or Intel; Linux x86_64 or
arm64, static, so any distribution; Windows x64), checks its SHA-256 and puts `hefest` in
`~/.local/bin` (Windows: `%LOCALAPPDATA%\Programs\hefest`, added to your `PATH`).
`HEFEST_VERSION=v0.1.0` installs a given release, `HEFEST_INSTALL_DIR` puts it elsewhere. Prefer to download by hand? Every archive and its checksum are on the
[releases page](https://github.com/illindima/hefest/releases).

**Then:** Hefest needs `git` on `PATH`. For agents, install
[Claude Code](https://claude.com/claude-code) (`claude`), GitHub Copilot CLI
(`npm install -g @github/copilot`), Codex CLI (`npm install -g @openai/codex`) or
[Kiro CLI](https://kiro.dev/cli) (`kiro-cli`), one or several. It is best in a terminal with the kitty keyboard
protocol: kitty, Ghostty, WezTerm, Alacritty, iTerm2 (turn on "Report keys using CSI u"),
Windows Terminal. Others work, with a few `ctrl+shift` keys replaced by leader twins (see
[Keyboard support](#shortcuts)).

**Update:** `hefest update` downloads the newest release, checks its SHA-256 and replaces the
program in place (running copies keep working; restart them to use the new one). Hefest also
looks for a new release each time you open it: when there is one, the status bar says so and the
welcome screen offers **Update Hefest**, which runs `hefest update` in a terminal pane (palette:
"Hefest: update"). That check is one request to github.com; turn it off with
`ui.check_updates: false`. Running the install script again works too. A `cargo install`
build updates with `cargo install` again.

**The app:** on macOS and Windows, `hefest ui ~/code/my-project` opens the folder (or a file) in
a native window with the same editor, agents, git and brain. The first time it downloads the app
of the same release: `Hefest.app` to `~/Applications` (one in `/Applications` is used if it is
there), `Hefest.exe` to `%LOCALAPPDATA%\Programs\hefest\app`. `hefest update` updates both, and so does **Check for Updates…** in the app. Releases
up to 0.3.0 have no app yet.

In the app, `cmd` (on Windows `ctrl`) with the mouse wheel, or with `+` and `-`, makes everything
larger or smaller together: files, code, terminals and agents. `cmd+0` puts it back. It is kept in
`config.yaml` (`app.zoom`; `app.editor_zoom` is for code alone, on top of it). Text is as large as in Visual
Studio Code: 13 points in panels, and 12 in code and terminals on macOS (14 on Windows). `app.text_size`,
`explorer_size`, `editor_size` and `terminal_size` change that; **View: Default text sizes** takes it back. In a terminal, the text size belongs to
the terminal.

**Something does not work?** "Report a problem…" in the palette and the app's menu, or `hefest report`. It
shows all that would be sent, without your name, paths and passwords as far as Hefest can tell, and sends
nothing before you say so.

**Uninstall:** "Uninstall Hefest…" in the menu of the sliders at the bottom left of the app (on macOS in
the Hefest menu, too), or `hefest uninstall`. It lists what goes before you say yes: the app, the `hefest` command and, on
Windows, its entry in your `PATH`. Agents that still run are ended. Your settings, sessions, unsaved work and tracker tokens
stay unless you choose to delete them as well. Projects, worktrees and the global brain in `~/.hefest` always stay, and so do folders you
chose yourself with `HEFEST_CONFIG_DIR` and the like. By hand: delete both programs; `hefest --print-paths` lists the folders.

## Quick start

```sh
hefest ~/code/my-project    # opens the folder with its file tree
hefest                      # the current folder, on the welcome screen
hefest web api              # two folders together, each with its own git
```

The welcome screen says in a sentence what goes on in the folder: its branch, its changes, and
the agents that work or wait for you. Below it are the few things one starts with, what one can go
on with, and one thing worth a try here. Pick a row with the arrows (or click it) and press
`enter`. The first five minutes:

1. **`ctrl+] a`** starts Claude Code beside your code. Press `ctrl+]` and let go: a box
   lists every key that can follow, so there is nothing to memorize.
2. Start another one (`ctrl+] a` again), give each a task, and switch with `ctrl+] 1`…`9`.
   Their status shows on the tabs and pane titles; `ctrl+shift+a` lists them all.
3. **`ctrl+g`** opens source control: `enter` on a file shows what the agent changed,
   `s` stages, `c` opens the commit message (`ctrl+s` commits), `w` has an agent write it.
4. **"Create a brain"** (on the welcome screen, or in the palette, `ctrl+p`) gives this
   folder notes your agents use.
5. **"Write a setup"** (there, too, once there is a brain) saves the tabs this folder should open with in `.hefest.yaml`.

`ctrl+p` finds any command by name, `F1` lists every key, `ctrl+q` quits.

## Shortcuts

A few rules, so keys can be guessed instead of memorized:

- **Main modifier + the action's first letter**: **P**alette, **O**pen file, **E**xplorer,
  **F**ind, **S**ave, **G**it, go to **L**ine, **Q**uit. On macOS the main modifier is `cmd` when the terminal can
  report it (below), otherwise `ctrl`. `ctrl` always works.
- **`shift` widens the scope**: `ctrl+f` finds in the file, `ctrl+shift+f` in the project
  (pressing `ctrl+f` again in the find bar does the same), `ctrl+o` opens a file and
  `ctrl+shift+o` a folder, `ctrl+g` shows source control and `ctrl+shift+g` the whole
  history.
- **The leader `ctrl+]`** does everything about panes and agents: press it, let go, then
  one plain key. A box lists the keys as soon as you press it, so nothing needs
  remembering. It works the same in every pane (terminals and agents included) and in
  every terminal app and keyboard mode: it is a single control byte, and macOS, shells and
  Claude Code leave it alone. Press it twice to send `ctrl+]` to the program in the pane.
- **Anything without a key is in the palette.**

| Keys | Action |
|---|---|
| `ctrl+p` | Palette: every command, searchable |
| `ctrl+o` | Open a file by name (`name:42` jumps to line 42) |
| `ctrl+e` | Explorer (file tree): open, focus, close; it goes along to the file you open or switch to |
| `ctrl+f` / `ctrl+shift+f` | Find in the file / in the project (Find in Files) |
| `alt+F7` / `shift+F12` | Find usages of the name under the cursor |
| `ctrl+b` / `F12` / `ctrl+click` | Go to definition |
| `alt+F12` | Look at the definition without leaving the file |
| `ctrl+F12` | From a component to its template, and back |
| `F3` / `shift+F3` | Next / previous match of the last search in the file |
| `ctrl+alt+left` / `ctrl+alt+right` | Navigate back / forward |
| `ctrl+s` / `ctrl+r` / `ctrl+l` | Save / replace / go to line |
| `ctrl+g` / `ctrl+shift+g` | Source control / history |
| `ctrl+shift+o` | Open another folder |
| `ctrl+z` / `ctrl+shift+z` | Undo / redo |
| `ctrl+d`, `alt+up/down` | Multi-cursor: next match, cursor above/below |
| `alt+shift+up/down` | Move the line, or the selected lines, up / down |
| `alt+shift+f` | Format the file |
| `ctrl+shift+d` / `ctrl+/` | Duplicate / comment the line or selected lines |
| `ctrl+]` `1`…`9` | Go to pane N (the numbers are in the pane titles) |
| `ctrl+]` arrow | Move to the pane that way (`h j k l` too) |
| `ctrl+]` `shift+arrow` | Split the pane towards the arrow (`\|` right, `-` down too) |
| `ctrl+]` `H` `J` `K` `L` | Move the pane left / down / up / right: it swaps with the pane there, or takes that whole edge |
| `ctrl+]` `m` | Move mode: arrows (or `h j k l`) keep moving the pane, `esc` ends |
| `ctrl+]` `x` / `shift+x` / `z` | Close the pane / the tab / zoom (again to restore) |
| `ctrl+]` `a` / `c` / `o` / `s` | New Claude Code / Copilot CLI / agents overview / send the selection |
| `ctrl+]` `y` / `N` / `A` | What the agent in front asks for: allow once / say no / ask in its own terminal |
| `ctrl+]` `i` / `r` / `d` | Next agent that needs you / past conversations / leave an agent running and close its pane |
| `ctrl+]` `v` | Preview Markdown, HTML or SVG, or go back to the text |
| `ctrl+]` `t` `g` `w` `u` `e` `b` `f` `p` `?` | Terminal, git, worktrees, tasks, files, brain, open file, palette, all shortcuts |
| `ctrl+]` `n` / `tab` / `shift+tab` | New tab / next / previous tab (`ctrl+pageup/pagedown` too) |
| `ctrl+]` `<` `>` `+` `_` | Resize: narrower, wider, taller, shorter |
| `F8` / `shift+F8` | Next / previous error or warning |
| `ctrl+space` / `alt+/` | Suggest what could be typed here |
| `shift+F1` | What is this: the type and documentation of the name under the cursor |
| `F5` / `shift+F5` | Run a project / test it |
| `F6` / `shift+F6` | Next / previous pane |
| `F1` | All shortcuts |
| `ctrl+q` | Quit |

**`cmd` on macOS.** In terminals with the kitty keyboard protocol (kitty, Ghostty, WezTerm,
Alacritty; iTerm2 with "Report keys using CSI u") Hefest uses `cmd`: `cmd+p`, `cmd+o`,
`cmd+s`, `cmd+shift+f`… plus `cmd+left/right` for line start/end, `cmd+up/down` for the file
start/end, `option+left/right` by word and `cmd+backspace` to delete to the line start.
`ctrl+]` and `ctrl+q` stay `ctrl`, because the terminal itself owns `cmd+]` (iTerm2's
panes), `cmd+q`, `cmd+t` and `cmd+n`. Choose explicitly with `keymap.modifier = "cmd" | "ctrl" | "auto"`.

**In the file tree:** `a` new file in the selected folder (end the name with `/` for a
folder), `r` move or rename, `c` copy (a name ending in `/`, or an existing folder, keeps the
name), `d` / `delete` delete (asks first, `y` confirms). Paths are relative to the workspace,
missing folders are made, and nothing is overwritten. Editors follow a moved file; files with
unsaved changes cannot be moved or deleted. The palette has *New file or folder…* too.
`.` shows or hides files and folders that begin with a dot, `i` what else git ignores.

**Hidden and ignored files:** in the app, the eye above the files has both switches, and `⇧⌘.`
(`ctrl+shift+.` on Windows) is for the hidden ones. Everything that begins with a dot is hidden,
folders too, whether git ignores it or not. Hidden ones are shown until you say otherwise, what
else git ignores is not. Git's own `.git` folder never is. Search and *Open a file* leave out what
git ignores either way.
The choice is kept in `config.yaml`:

```yaml
files:
  hidden: true      # .github, .venv, .gitignore
  ignored: false    # node_modules, target
```

**While typing,** brackets and quotes close themselves: typing the closing one steps over it,
`backspace` removes an empty pair, `enter` inside `{}` opens an indented block, and an opening
mark typed over a selection wraps it. `editor.auto_close: false` in `config.yaml` turns this off.

Set `keymap.mode: vim` in `config.yaml` for vim keys in the editor. The help pane (`F1`)
lists every key for the modifier in use.

Mouse: click a pane or tab to focus it, drag a pane border to resize, and the wheel scrolls
whatever is under the pointer. In the editor, click places the cursor, drag selects,
double/triple click selects a word/line, `shift+click` extends, `alt+click` adds a cursor and
clicking a line number selects the line. Lines longer than the pane scroll sideways, with a trackpad or
`shift` and the wheel, and in the app with the bar below them, too. One click opens a search result, or a file in the tree
(the tree keeps focus, so you can keep browsing: `ctrl+]` and an arrow moves to the file); the palette and go-to-file lists are clickable too.

**Keyboard support.** At start Hefest asks the terminal for the kitty keyboard protocol
(iTerm2 3.5+, kitty, Ghostty, WezTerm, Alacritty, foot, recent Konsole answer yes). With it
every key is reported exactly: `ctrl+shift+b` is not `ctrl+b`, and Option/Alt is a
modifier. Without it the home page shows a warning: `ctrl+shift+<letter>` then acts as
`ctrl+<letter>`, so each of those has a leader twin (`ctrl+] T`, `F`, `O`, `G`, `D`). The leader
`ctrl+]` and `F6` work either way. `HEFEST_KITTY_KEYBOARD=1/0`
skips the question.

**Tabs** are three rows tall: each shows its number, the focused pane and a mark for every
agent in it (`●` working, `⚑` needs you, `✓` done), so a tab that needs you shows before you
switch to it. `ui.tabs: compact` (or a window under 20 rows) gives the one-line bar.

`Layout: save` and `Layout: load` are in the palette.

## Search

![A search in a pane of the app: what was found, file by file, and the file around the selected line](images/app-search.png)

- **Find in the file** (`ctrl+f`): the find bar shows which match you are on (`3/12`),
  highlights every match with the current one stronger, and marks them on the right edge
  like a scrollbar. `enter` / `shift+enter` (or `↑` `↓`, `F3`) go to the next / previous
  match. `alt+c` match case, `alt+w` whole word and `alt+r` regex are also buttons on the
  bar, next to `All` (`alt+enter`: every match in the file as a list with a preview) and
  `×`. A click in the text gives it the keyboard back while the bar and the marks stay, and
  `F3` goes on from there. In the app the bar has fields like any other, `⌘F` selects what is in
  them, `⌘G` goes on, `tab` goes to the text to replace with, and `esc` leaves the match selected.
- **Find in Files** (`ctrl+shift+f`, or `ctrl+f` again in the find bar): a popup that
  searches while you type, starting with the selection or the word under the cursor.
  Toggles for match case, whole word and regex; a **file mask** (`tab`: `*.rs, src/**,
  !*.lock`); scope **In Project** or **This File** (`alt+p` / `alt+f`, or click). With
  [several folders](#several-folders-at-once) open, `alt+p` goes through them, one at a time. Results
  show the line with the matches highlighted and the file and line on the right; below them
  a syntax-highlighted preview of the selected match. `enter` opens it, `ctrl+enter` keeps
  the results in the Find window (`search.window` in the palette).
- **Usages** (`alt+F7`, "Find usages" in the palette): every whole-word, case-sensitive
  use of the name under the cursor, in the same popup. In the editor, other uses of the
  name under the cursor, or of the word you double-click, are always lightly highlighted. The app
  marks them beside the scroll bar, too.

## Code navigation

- **Go to definition** (`ctrl+b`, `F12`, or `ctrl+click` a name): jumps to where the class,
  function, method, type, constant, variable, parameter or property is defined, with the cursor on
  its name. The language server and the files are asked at the same time, so nobody waits for a
  server that is still starting. When several
  places define it, a list with a preview lets you choose (this file first). Definitions in
  the same language as the file you are in win over same-named ones in other languages.
  On a definition itself, or if there is none, it says so; it never opens a search. The uses of a
  name have a key of their own (`shift+F12`).
- **A look at it** (`alt+F12`, `⌥F12` in the app): the definition with the lines around it, right
  under the name in the app and in a popup in the terminal version. `enter` goes there, `esc`
  puts it away. In the app, several definitions show like this too, and holding `⌘` (`Ctrl` on
  Windows) underlines the name a click would follow.
- **Pages and components.** In HTML, Angular and Vue templates, JSX and stylesheets there is more to
  follow than names: a tag (`<shop-price>`) leads to its component, an attribute to the input,
  output or directive it sets, a pipe to its class, a name in an expression to the component's
  field, `class="card"` to its CSS rule, and a path in quotes to the file. `ctrl+F12` (`⌘F12` in
  the app) goes from a component to its template and back.
- **Back / forward** (`ctrl+alt+left` / `ctrl+alt+right`; `cmd+alt+left/right` with the
  kitty keyboard protocol): returns to where you jumped from, after go to definition, a
  usage, or a Find in Files result.
- How it works: without a language server, definitions come from tree-sitter. A whole-word
  search finds the files that mention the name, and only those are parsed. It works in
  every language below except JSON, TOML, YAML, Markdown, XML and HCL, and needs
  no setup. It matches by name, so two unrelated `run` methods both show up. With a
  language server (below), the exact definition comes from it instead.

## Errors and warnings

Hefest runs the language server for each open file's language, if it is installed, and
shows what it reports as you type:

- the code is underlined (red errors, yellow warnings, quieter hints), the line number
  takes the color of the line's worst problem, and its message follows the line;
- the status bar counts the file's errors and warnings;
- `F8` / `shift+F8` go to the next / previous problem and show its whole message.

| Language | What checks it |
|---|---|
| Rust | `rust-analyzer`: `cargo check` runs on save |
| TypeScript, JavaScript, TSX | TypeScript 7 checks by itself (the project's own `tsc`); up to TypeScript 6, `typescript-language-server` |
| Angular | besides TypeScript, `ngserver` for templates, in `.html` files and in components. It has to be of the same version as the project's Angular: `npm i -D @angular/language-server@22` for Angular 22. Hefest names the right one when it is missing |
| JavaScript, TypeScript, Vue, HTML, CSS, JSON, Markdown, YAML | the project's own ESLint and Prettier, in projects that have them |
| Python | `pyright`, `basedpyright`, `ty` or `pylsp` for types, and Ruff for style |
| C# | Microsoft's `roslyn-language-server`, or `csharp-ls` |
| Go | `gopls` |
| C, C++ | `clangd` |
| Others | Ruby, PHP, Lua, Shell, Zig, Dart, Haskell, Swift, Kotlin, Elixir, Nix, HCL, CSS, HTML, JSON, YAML |

A file can have several at once: a component of an Angular project is checked by TypeScript,
Angular and ESLint. What a project brings itself comes first, from `node_modules/.bin` or its
virtual environment (`.venv` or `venv`, whose Python and packages are then the ones the checks
know), then what is on `PATH`.

A server also answers **go to definition**, from a template to its component too. Without one, or
when it does not know, Hefest searches as before. In C#, what comes from .NET itself or a package
opens as source too: the server decompiles it, and Hefest keeps the text in its state folder.

**Suggestions** come while you type a name or after a `.`, with the documentation of the
selected one beside the list. `enter` or `tab` takes it, and the import it needs is added; `esc`
puts the list away. `ctrl+space` asks for it anywhere (`alt+/` where the system keeps
`ctrl+space`). `editor.suggest: false` leaves only the asking.

**What is this:** rest the pointer on a name, or press `shift+F1` (`K` in vim mode), to see its
type and documentation.

**Formatting:** `alt+shift+f` formats the file with Prettier or Ruff, else with the language
server, if it can (Rust, Go, C#, C++ and more). The palette's **Editor: fix what the linter can**
applies the fixes ESLint or Ruff are sure of. To format at every save:

```yaml
editor:
  format_on_save: true
```

When a language's server is missing, a box at the bottom right says so, with the command that
installs it. **Install** runs that command in a terminal you can watch, and the server starts by
itself once it is there. Nothing is installed before that. Closed, the box comes back the next
time you open Hefest; after **Don't ask again** it does not. In a terminal, `ctrl+]` `I` installs
and `ctrl+]` `q` closes. Where no installer for it is found, the button copies the command or opens
the page that tells how. A server
starts with the first file it checks and runs in the folder you opened.

## Trusting a folder

Checking a project's code often runs some of it: ESLint and Prettier load its settings and
plugins, TypeScript comes from its `node_modules`, rust-analyzer runs its build scripts. A
repository's git settings can name programs too. So the first time a folder would run something
of its own, Hefest asks whether you trust its authors.

- **Do not trust** (or no answer) keeps those off. Editing, highlighting and search work, git
  only looks (changes, history), and the few language servers that only read files (Ruff, CSS,
  HTML, JSON, YAML) start if they are installed on your computer.
- **Trust** starts them, now and every later time.

The answer counts for that folder only, and is kept in Hefest's data folder. To change it, run
**Folder: trust** from the palette. Programs and commands in a folder's own `.hefest.yaml` are
shown and asked about each time they would start. What you start yourself (a terminal, an agent, a build
or a test) is not asked about. To have no language servers at all, set `lsp.enabled: false`.

## Several folders at once

A change often touches more than one repository. Open them together: `hefest web api`, `hefest ui
web api`, or **Workplace: add a folder…** in the palette. In the app, whatever folder or repository you
open while one is open comes to it: with `⌘O`, by dropping it on the window, from the recent ones, or
from the worktrees of another repository. Nothing has to be switched, in any mode. For a project
of its own, open a new window first. The first folder is the main one: its `.hefest.yaml` and its saved
tabs are used. The others come along each time you open it, until you take one out.

- The file tree shows each folder, and paths begin with its name: `web/src/cart.ts`.
- Go to file, Find in Files, usages, definitions, problems and running or testing projects cover all
  of them. Every folder has its own language servers.
- **Search in all of them or in some.** Find in Files has a button for each folder: click one to look only
  there, or go on to the next with `⌥P` (`alt+p` in the terminal version). In the app `⌘` and a click adds
  another, and a search in a tab or the side panel lists what it found folder by folder.
- **Git stays separate, and all of it is in sight.** Source control lists every repository, one below the
  other, each with its branch, its changes and a commit message of its own. A click on a name folds it. In
  the terminal version keys are for the repository the cursor is in, and `[` and `]` jump between them.
  Commands from the palette, such as history, are about the one of the file you are in.
- **A session has those you choose.** In the app, **New session** (`⌥⌘K`) lists the repositories, all of them
  chosen, above the agents: `↩` or a click on one leaves it out. Each of the others gets a worktree on a
  branch of one name, and they open together. A session is for a worktree; folders are never
  sessions. What the agents made is one result, across all repositories, and Accept stages it in each.
- Agents start in the main folder. Claude Code and Copilot may read and change the others too, if you
  trust them.
- Trust is asked for each folder. Notes are read from the brains of all, and a new one goes to
  the folder of the file you are in.
- A folder inside another open one cannot be added: it is there already.

## Previews

Markdown, HTML, pictures (PNG, JPEG, GIF, WebP, BMP, ICO, TIFF), SVG and PDF show as what they are. Pictures and
PDF open that way; for Markdown, HTML and SVG, `ctrl+] v` (`⇧⌘V` in the app) switches between text and
preview, which follows what you type.

`+` and `-` zoom, `0` fits it again. The app draws at full resolution. The terminal version draws with
half blocks, two dots to a character, which is enough to recognize a picture but not to read a
PDF's text, and it shows pictures in Markdown as links.

Pictures, SVG and PDF are read by a separate process, so a broken or hostile file cannot
take Hefest down. Nothing is ever fetched from the internet for them.

**Web pages** look as they do in a browser, in the app: it uses the one macOS (WebKit) and Windows
(WebView2) have built in. Styles, pictures and scripts come from the page's own folder, and the page
is loaded again when you save one of them. Links to other pages of the folder open in the preview,
links to the web in your browser. The terminal version shows what the page says as text, and `o`
opens it in the browser.

- In a folder you have not [trusted](#trusting-a-folder), a page runs no scripts and gets nothing from the web. The
  bar above it says so, with a button to trust the folder.
- No page gets files from outside the folder, files whose names begin with a dot (`.env`), the
  camera or the microphone, and none can save a file. What it stores is gone when you close it.
- A page that needs a server of its own (a React or Angular project, say) is shown as its HTML file alone. Start
  the project as usual and look at it in your browser.

## Running and testing

In a folder with .NET projects, `F5` runs one and `shift+F5` tests one; *Project: build* is in the
palette. With more than one to choose from, a list asks; with the cursor in a test, that test and
its class come first. Your edits are saved, then `dotnet` runs in a terminal below the code. The
next run goes to the same terminal, and stops what still runs there. `F5` works from that
terminal too. Other kinds of projects need a plugin (below).

## Plugins

Everything Hefest knows about a language is a plugin: a folder with a `plugin.yaml` that names the
language servers, formatters and linters, how to run and test a project, agents, or commands for
the palette. TypeScript, Angular, Python, .NET and [the others](../shared/core/languages) come with Hefest. More
can be added, for the terminal version and the app at once:

```sh
hefest plugin                        # what there is
hefest plugin add owner/repository   # from GitHub; a folder works too
hefest plugin update
hefest plugin remove NAME
```

Before it installs one, Hefest shows every program the plugin may run and asks. A plugin is a
settings file: none of its code runs inside Hefest. [PLUGINS.md](PLUGINS.md) says how to
write one.

## Adding a language server

1. **Install the server**, with the box that offers it or by hand, so that its program is on your `PATH`:

   | Language | Install | Program |
   |---|---|---|
   | Rust | `rustup component add rust-analyzer` | `rust-analyzer` |
   | TypeScript, JavaScript | with TypeScript 7 in the project, nothing; else `npm i -g typescript-language-server` | `typescript-language-server` |
   | Angular | `npm i -D @angular/language-server` in the project, in the version of its Angular | `ngserver` |
   | ESLint, Prettier | nothing besides Node: the project's own are used | |
   | Python | `npm i -g pyright` (or `pip install basedpyright`, `ty` or `python-lsp-server`) | `pyright-langserver` |
   | Python style | `pip install ruff` | `ruff` |
   | Go | `go install golang.org/x/tools/gopls@latest` | `gopls` |
   | C, C++ | Xcode command line tools on macOS, `apt install clangd`, or LLVM | `clangd` |
   | C# | `dotnet tool install -g roslyn-language-server --prerelease` (or `csharp-ls`) | `roslyn-language-server` |
   | Ruby | `gem install ruby-lsp` | `ruby-lsp` |
   | PHP | `npm i -g intelephense` | `intelephense` |
   | Shell | `npm i -g bash-language-server` | `bash-language-server` |
   | CSS, HTML, JSON | `npm i -g vscode-langservers-extracted` | `vscode-css-language-server`… |
   | YAML | `npm i -g yaml-language-server` | `yaml-language-server` |
   | Lua, Zig, Dart, Haskell, Swift, Kotlin, Elixir, Nix, HCL | the language's usual server: `lua-language-server`, `zls`, `dart language-server`, `haskell-language-server-wrapper`, `sourcekit-lsp`, `kotlin-language-server`, `elixir-ls`, `nil`, `terraform-ls` | |

   Check it: `which rust-analyzer` (or `where` on Windows) prints a path.
2. **Open a file** of that language: each newly opened file looks again for what was
   missing. If you changed `PATH` itself, restart Hefest. The status bar counts its errors and warnings once
   the server has checked it (rust-analyzer needs a save, and a little while to index the
   project the first time).

**A server Hefest does not know, or another one for a language:** name it in
`config.yaml` under the language's name as the status bar shows it, in lowercase:

```yaml
lsp:
  servers:
    python:
      command: pylsp            # a program on PATH, or a full path
    vue:
      command: vue-language-server
      args: ["--stdio"]
    markdown:
      command: marksman
      args: ["server"]
    rust:
      command: ""               # empty: no checking for this language
    prettier:
      command: ""               # also for the tools: angular, eslint, prettier, ruff
```

To share a server, or to say when it is used, write a [plugin](PLUGINS.md) instead.

The server must speak the Language Server Protocol over stdin/stdout (most do, some
need an argument such as `--stdio`). `lsp.enabled: false` turns all checking off and
`lsp.inline_messages: false` keeps the underlines but hides the messages at line ends.

**When nothing shows up:** a box says so when a server is missing, and the status bar
when it stops ("rust-analyzer: the server stopped: …", with the server's own reason). A server that runs but reports
nothing usually needs its project file: `Cargo.toml`, `tsconfig.json` or `package.json`,
`pyproject.toml`, `go.mod`. Open the folder that holds it.

**When it shows errors the code does not have,** the server does not know how the project is
built, or its packages are not installed. In a folder you trust, Hefest sees to that:

| Project | What Hefest does |
|---|---|
| Swift, C, C++ and Objective-C in **Xcode** | asks `xcodebuild` for the build settings, for the scheme and the files you open. Nothing is built, and `xcode-build-server` is not needed. Xcode has to be installed, not only its command line tools |
| C and C++ with **CMake** or **Meson** | has it write a `compile_commands.json` |
| C and C++ with a **Makefile** | cannot know: run `bear -- make` once, which writes `compile_commands.json` |
| JavaScript, TypeScript, Angular | offers `npm install`, or that of pnpm, yarn or bun |
| Dart, Flutter, PHP, C# | offers `dart pub get`, `flutter pub get`, `composer install`, `dotnet restore` |
| Python | offers `uv sync` or `pdm install`, else says that there is no `.venv` |

What it gets is kept in Hefest's own state folder, not in the project. Commands that install
something are only offered: they run in a terminal when you say so. Until a project is set up,
errors that only come from that are left out, and a notice says so. Settings that a project has
already (`compile_commands.json`, `buildServer.json`, `Package.swift`) always win. Rust, Go,
Terraform and Elixir servers get what they need themselves.

`lsp.prepare: false` turns the first part off, `lsp.hide_false_errors: false` the second.

**A Swift project still shows nothing?** Look whether Xcode itself is chosen (`xcode-select -p`
ends in `Xcode.app/Contents/Developer`) and has been opened once, and that the project has a
scheme. **Restart the language servers** in the palette asks for everything again.

## Terminals

- **Open one** with `ctrl+t`: a shell below the editor, in the workspace folder.
  `ctrl+shift+t` asks which shell (the prompt lists the ones found: `$SHELL`, zsh, bash,
  fish on Unix; PowerShell 7, Windows PowerShell, cmd, Git Bash and every WSL distribution
  on Windows). Set the default with `terminal.shell: ...` in the config.
- **The shell gets the keyboard.** `ctrl+e`, `ctrl+r`, `ctrl+p` and the rest go to the
  program, `ctrl+w` (delete a word) and `alt` keys included. What stays with Hefest: the
  leader `ctrl+]` (twice sends a real `ctrl+]`), `ctrl+q`, `ctrl+pageup/pagedown`, `F6`,
  and anything with `cmd` or `ctrl+shift`.
- **Scrollback** (10,000 lines): the mouse wheel or `shift+pageup/pagedown`; typing returns
  to the bottom. Full-screen programs (vim, less, htop) get the mouse and keys as in any
  terminal; hold `shift` to select over them.
- **Select and copy:** drag (double click: word, triple: line); the text is copied on
  release (`copy_on_select = false` turns that off). Programs can copy too (OSC 52).
- **Copy mode** (`ctrl+] [`): move with vim keys through the whole scrollback, `v` / `V`
  select, `y` copies, `/` and `?` search backwards / forwards, `n` / `N` repeat, `q` leaves.
- When the program ends, the pane says so: `enter` starts it again, `esc` closes the pane.
  Closing a terminal pane or quitting Hefest ends the whole process tree (child processes
  included).

## Agents

Run as many coding agents as you like, each in its own pane with its full interface, and
see at a glance which one is working, which is done and which is waiting for you.

- `ctrl+] a` starts **Claude Code** in a new pane, `ctrl+] c` Copilot ("Agent: new…" in the
  palette for Codex, Kiro and your own). The first agent opens beside the
  editor, the next ones stack under it. They are named `claude 1`, `claude 2`…;
  `ctrl+] N` jumps to pane N.
- **Live status** in each agent's title: ◌ starting, ○ ready, ● working (with what it is
  doing: `Edit src/db.rs`, `Bash cargo test`), ⚑ needs you (a permission request or a
  question), ✓ done, ✕ exited. The status bar counts them (`● 2  ⚑ 1  ✓ 1`).
- **Alerts:** when an agent you are not looking at finishes or needs you, the status bar
  says which (`claude 2 needs you: permission for Bash (ctrl+] 3)`) and Hefest rings the outer
  terminal's bell and sends a desktop notification (OSC 9: iTerm2, kitty, WezTerm,
  Ghostty, Windows Terminal). `agents.notify: false` keeps it to the status bar.
- **Overview** (`ctrl+shift+a`): every agent with its status, how long ago it changed
  and what it last did. `enter` (or a double click) goes there, `n` starts Claude Code,
  `c` Copilot, `a` another, `r` renames, `y` and `d` answer what one asks.
- **Answer without going there.** An agent that needs your permission shows what it wants, word
  for word, in the overview and the app's side panel: `y` (Allow once) or `d` (Deny). The app's
  notification has the same two buttons if the whole request fits in it. An answer counts once;
  "always allow" stays with the agent's own prompt. What cannot be shown in full, or contains
  signs that nobody can see, can only be allowed in the agent's terminal; what is longer than the
  screen, once you have scrolled to its end. This works for Claude Code, Codex and Kiro. Claude Code asks in its terminal at the same time, and the first answer
  counts; Codex and Kiro wait for Hefest, and "Ask in the terminal" (`ctrl+] A`) gives the
  question back to them.
- **A file that others change.** Before an agent changes a file that another worktree of the
  repository changed as well, committed or not, the edit is held back once and the agent is told
  where the other version is. It reads that and goes on. The same happens when another agent in the
  same folder is changing that file right now. `agents.warn: false` turns it off.
- **Tests before "done".** "Agents: tests they have to pass…" keeps a command for a repository,
  such as `cargo test`. When an agent that changed something wants to stop, Hefest runs it and
  sends the agent back with the end of the output if it fails, three times at most. It runs by
  itself and runs what the agent wrote, so only in folders you trust. The command is kept with
  Hefest's own data, not in the repository. An agent that may write to that data, such as one that
  works in your home folder, gets neither tests nor answers from Hefest. Kiro cannot be sent
  back: there you only see that the tests failed.
- **Send code** ("Agent: send the selection"): the selection or the file and line goes
  into the agent's prompt as `@src/main.rs#L12-20`, ready for your question.
- **Names:** an agent is named after your first request, so a list of them can be read. `r` in the
  overview gives it another name.
- **Who waits for you:** `ctrl+] i` goes to the agent that has waited longest, and again to the
  next one. In the app that is `⌥⌘A` or the button in the title bar, across all windows.
- **They keep running:** quitting Hefest leaves its agents at work, and opening the folder
  again shows them where they are now. `ctrl+] d` closes a pane and leaves its agent running.
  Closing an agent's pane with `ctrl+] x` ends it. `hefest agents` lists those that run and
  `hefest agents stop ID` (or `all`) ends them. One that nobody has looked at and that has been quiet for 24 hours ends
  by itself if its conversation can be continued. `agents.keep_running: false` ends agents with Hefest.
- **Past conversations** (`ctrl+] r`, `⌥⌘R`): those you had in Hefest, searchable, with what
  you asked and when. Choosing one continues it. Conversations from before version 0.8 are not in it.
- **After a restart of the computer** the folder starts its agents again, and Claude Code continues
  each conversation (`claude --resume`), as do Codex and Kiro. When an agent's program ends, `enter` starts it
  again.
- How the status works: Hefest starts `claude` with hook settings (`--settings`) whose
  hooks run `hefest hook`, which reports each event to Hefest. Your own Claude Code settings
  and hooks still apply. **Codex** gets its hooks as options of the run (`-c hooks.…`) and asks
  you once whether they may run ("Hooks need review"): choose to trust them, or its status is
  guessed from the terminal and nothing of the above works. **Kiro** only reads hooks from files, so Hefest
  asks before it writes one, `~/.kiro/hooks/hefest.json`, which does nothing outside of Hefest.
  Copilot gets its hooks from a small plugin (`--plugin-dir`). Claude Code and Codex have been
  tried with the real programs; Kiro and Copilot only with stand-ins, after their documentation.
  On Windows, Kiro has no hooks from Hefest. Custom agents get their status from terminal
  activity: output means working, quiet after work means done, a bell means it wants you.
- Settings under `agents:`: `claude` / `copilot` / `codex` / `kiro` (program paths), `model`,
  `permission_mode`, `notify`, `warn`, `control`, and `custom.<name>` (`command`, `args`) for any other
  interactive CLI.

### Several at once

In the app, `⌥⌘P` or the button with four squares arranges what is open in columns, rows, a grid, or one large
pane with the rest beside it. It also starts 1 to 6 agents, each in a pane of its own. Drag a tab, or a pane by the
dots before its tabs: a light shows where it will land. Drag the edges between panes to size them, and
click one twice to even them out. The terminal is a pane like the others: it is arranged with them, and you can put it on any side. The side panel (files,
changes, worktrees, tasks, agents, notes) is always on the left. `⌘J` and `⌘B` hide them and bring them back. In the terminal version the palette has the same: "Pane: arrange all…".

### Agents that use Hefest

Ask an agent for something in Hefest, and it does it in your window: "open the file where we retry payments", "show me
what you changed", "search for every use of the old name", "start a session for guest orders and let Copilot do it".

| It can | |
|---|---|
| look | what is open: folders, sessions, tabs, and the agents with what each is doing |
| open a file, or changes | at a line; the changes of one file side by side, or the list of all |
| search | a search with its results, for you to look through |
| begin a session | a branch and a worktree of its own, with an agent in it |
| start another agent | under its own pane, in the same folder |
| open a terminal, show a panel, arrange the panes, go to another session | |

- **You keep the keyboard.** What an agent opens appears beside what you are doing. It goes to another session only if nobody
  has typed for a second.
- **A task is never sent for you.** For a new agent it is typed into the prompt. You read it and press return.
- **It cannot** answer what an agent asks to be allowed, type into another agent or a terminal, trust a folder, change
  settings, close or delete anything, commit or push. It can only show files in the folders that are open.
- **Claude Code and Copilot** do what only shows something at once, and ask you before they start an agent or a session or
  open a terminal. **Codex** asks as your settings for it say.
- **Kiro, your own agents and scripts** that run in Hefest use a command: `hefest do` lists what there is, and
  `hefest do open_file src/pay.ts line=12` does it.
- `agents.control: false` turns all of it off. In the terminal version a session is a new pane, so there is none to go to.

The tools come from an MCP server for that run only, `hefest-window`. Nothing is written into your project or into the
agent's own settings, and there is no open port: an agent only reaches the window it is shown in.

### Talking to them

The agents can listen by themselves, and the app puts that on two buttons under the agent's terminal:

| Agent | Dictate, `⌥⌘V` | Voice chat, `⌥⌘B` |
|---|---|---|
| Claude Code | what you say goes into its prompt | a spoken conversation, made of its dictation |
| Codex | | a spoken conversation (its `F8`), where your version has it |
| Copilot CLI | what you say goes into its prompt | |
| Kiro CLI | what you say goes into its prompt | |

Click "Dictate", talk, click "Done", then "Send". Or hold the mouse button down while you talk. While the agent
listens the bar is orange and says for how long. The first time, Hefest turns on Claude Code's voice mode
for you with `/voice hold`; one you set to tap stays that way. While an agent asks you something its question
is there instead of the buttons, so nothing you say can answer it by accident.

A voice chat with Claude Code needs no hands: talk, and a pause of about two seconds sends it. The end of its work
is read aloud, without code and marks, and it listens again. "Skip" stops the reading, "End" the chat, and so does typing while it listens;
it also ends when nobody speaks for 45 seconds. If it asks for permission you are told so, and answer on the
screen. The voice that reads is your computer's own (`say` on macOS, System.Speech on Windows).

The agent does the listening, with your account and under its terms; Hefest neither hears nor keeps
anything. Claude Code needs a Claude subscription and sends the sound to Anthropic. macOS asks for the microphone
in Hefest's name, since the agent runs in it. In the terminal version use the agent's own keys, such as a held
`Space` in Claude Code.

## Staying awake

A computer that goes to sleep takes its agents along. The cup in the app's title bar, or "Awake"
in the palette, keeps it awake: **while an agent works**, or **while Hefest is open**. The screen
stays on too, so the computer does not lock itself; "Keep the screen on too, or let it turn off"
changes that. The cup is orange, and the status bar of the terminal version says `awake`, while it
is so. `awake:` in `config.yaml` keeps what you chose; it is off at first.

From any shell, the same way on every system:

```sh
hefest awake                       # until ctrl+c
hefest awake --for 2h --screen-off # for a time; the screen may turn off and lock
hefest awake -- cargo build        # while a command runs
```

It uses `caffeinate` on macOS, a power request on Windows, and `gnome-session-inhibit` or
`systemd-inhibit` on Linux. Closing the lid or choosing sleep yourself still puts the computer to sleep.
On Linux outside GNOME it depends on the desktop whether the screen stays on.

## Worktrees

Several agents in one folder get in each other's way. Give each a worktree of its own: the same
repository on another branch, in another folder. **Worktrees** (`⌥⌘W` in the app, `ctrl+] w` in
the terminal version) shows all of them, of every repository you work with, and keeps itself up to
date:

- For each worktree: the agents in it and what they are doing, the files it changed with their
  lines, what is not committed and when it was last edited.
- Its last commits and who made them, how many it is ahead of and behind the main branch, and how many
  are not pushed yet, or that the branch is not published.
- **What would happen on a merge**, before you try: "merges cleanly" or "2 files would conflict".
  And which files another worktree changes as well, so two agents do not get in each other's way
  unnoticed.
- **Changes** (`enter`) shows all that is different from the main branch, committed or not, in
  one diff. It follows while the agent works. In the app a click on a file goes to that file.
- **New worktree** (`n`) asks for a branch and who works there, makes the folder beside the
  repository (`app.worktrees/fix-login`) and starts the agent in it.
- **Merge** (`m`) brings its commits into the main branch on this computer. With conflicts,
  nothing is changed. **Remove** (`x`) deletes the folder and the branch; it says what would be
  lost and asks first, and does nothing while an agent works there.
- **Repositories** you open join the list by themselves; **Add repository** (`+`) adds others. One
  you have not trusted is only looked at: to change it, open it and trust it first.

In the app's Parallel mode each worktree can be a session: a card below your work, and a click switches the
window to its files, panes, terminals and agents while the others go on. **New session** (`⌥⌘K`) asks what
it is for and makes the worktree, or one in each of [several repositories](#several-folders-at-once). In Solo
mode a worktree opens in a window of its own.

Several agents can also work on one task in one worktree. In the app, **Arrange** (`⌥⌘P`) starts up to six at once,
each in a pane of its own ([more](../desktop/README.md#the-window)).

The app also lists them in the side panel, beside your work. A click opens one: its last
commit, what would conflict, and its files; a click on a file shows what changed in it. The
panel's button with the four squares shows all of them as cards.

![The worktrees in the side panel, one of them open with its last commit, that it merges cleanly, and its files, beside its changes compared with main](images/app-panel.png)

The app shows the agents of all its windows and sessions, the terminal version those of its own window. Agents
come back to their worktree when you open the folder again.

## Tasks

**Tasks** (`⌥⌘T` in the app, `ctrl+] u` in the terminal version) lists what there is to do: the
tasks of each open folder, then those of the trackers you connected.

![The tasks of a project and of a Jira project in one list, and one of them open with its description](images/app-tasks.png)

- **The project's own** are Markdown files in `.hefest/tasks/`, one for each task, with its status
  on top (`status: todo`, `doing` or `done`; `type`, `labels`, `assignee` if you like). They go
  through git with the code, and an agent can read and change them like any other file. `+` in the
  app and `n` in the terminal version write one.
- **Trackers:** Jira (cloud and your own server), Azure DevOps, GitHub Issues, GitLab and Linear.
  "Tasks: Connect a tracker" asks for the address of a project, as copied from the browser, and
  then for a token. Hefest asks the tracker once with it, and keeps it only if that works.
- **A task's page** has its title and description, and both can be changed there: **Edit** in the app, `e` in the
  terminal version. For a tracker's task they are changed in the tracker, unless somebody else changed it
  meanwhile: then Hefest says so and keeps your text. From there you also change the status (only to what the tracker
  allows now) or open it in the tracker. Comments stay in the tracker.
- **Start an agent on it** (`w`): in a worktree named after the task, or in the folder as it is.
  The task is typed into the agent's prompt and **not sent**: others may have written it, so read
  it, add to it, then press `enter`. It gets what the task's page shows,
  so nothing can hide in a comment in HTML. A task that has a worktree is marked, and starting on it again goes to the same one.

What Hefest asks a tracker for: the open tasks of that project, and what was done lately. It asks
every minute and a half while you look at them, and never otherwise. It cannot delete anything there.

Connections are in `trackers.yaml` beside `config.yaml`, never in a project, so a folder you open
cannot name an address to send your token to. Each can have:

```yaml
trackers:
- name: SHOP
  service: jira          # jira, azure, github, gitlab, linear
  url: https://your-team.atlassian.net
  project: SHOP
  user: you@example.com  # Jira Cloud only
  query: assignee = currentUser()   # only those: JQL, or WIQL for Azure DevOps
  folders: [~/code/shop]            # only show it with these open
  token_env: SHOP_TOKEN             # take the token from this variable
```

Without `token_env` tokens are in `tracker-tokens.json` in the data folder, which only you can
read. They are sent over https only, to that address only. Hefest writes `trackers.yaml` itself when you connect
or disconnect one, and does not keep comments you put into it.

The five services have been tried against servers that answer as their documentation says, not yet
against real accounts.

## Reopening a folder

What is open in a folder (tabs, splits, editors, terminals with their shells, agents with
their conversations) is saved every few seconds and on quit, in `hefest.db` in the data
folder, and comes back when you open the folder again. There is nothing to manage.

## Second brain

What you and your agents learned, kept as Markdown notes that Claude Code can search and
add to.

- **Two places.** The **global brain** in `~/.hefest/brain/` holds what applies everywhere
  (`HEFEST_BRAIN_DIR` moves it). A **project brain** in `<folder>/.hefest/brain/` holds what
  belongs to one project and is committed with the code. A folder has one only once you
  create it: "Brain: create a brain for this folder" in the palette.
- **Creating a project brain tells Claude Code about it:** it adds a `hefest-brain` server
  to the folder's `.mcp.json` (`hefest mcp --workspace .`) and a short "Project brain"
  section to `CLAUDE.md`, so any Claude Code started there, inside Hefest or not, can use it.
  Existing files are merged, never replaced.
- **Claude Code, Copilot and Codex use it.** Started in Hefest, they get the brain's MCP tools
  (`brain_search`, `brain_get`, `brain_context`, `brain_capture`) with the
  instructions: look up relevant notes before a task, save what is worth keeping.
  Captures go to the project brain (or the global one, if the folder has none, or when
  asked to); credentials are removed.
- Notes are Markdown files with a small front-matter (`type`: decision, convention,
  gotcha, howto, fact; `tags`, `confidence`, `links` to files or `note:<id>`,
  `review_by`, `expires`), in a folder per type.
- `ctrl+shift+b` opens the brain: type to search (relevance mixes words (BM25),
  similarity, recency, links between notes and the files you have open or changed, and
  shows why each note matched), `enter` opens the note, `ctrl+n` makes one (`gotcha: CI
  cache after a toolchain bump`). "Brain: new note from the selection" starts a note about
  the selected code, linked to it.
- Notes that may be out of date are marked ⚠: past `review_by` or `expires`, linking to a
  file that is gone, or to a file changed since the commit a link names
  (`src/db.rs:40@3f2a1c9`).
- **Any MCP client** can use it: `hefest mcp --workspace <folder>`. For agents without MCP,
  "Brain: copy the notes relevant here" puts them on the clipboard.
- Similarity uses a fast hashing embedder; build with `--features hefest-brain/fastembed`
  for a local sentence-embedding model (downloaded on first use).

## Languages

Syntax highlighting (tree-sitter, parsed off the UI thread) for Rust, C, C++, C#, Go,
Java, Kotlin, Swift, Scala, Dart, Zig, JavaScript, TypeScript, TSX, Python, Ruby, PHP,
Lua, Elixir, Erlang, Haskell, Julia, R, Bash/zsh, PowerShell, SQL, HTML, CSS, XML, JSON,
TOML, YAML, Markdown, Nix, HCL/Terraform, Protocol Buffers, Makefiles and Vue single-file
components (the template, with `<script>` as JavaScript or the TypeScript of
`lang="ts"`/`"tsx"`, and `<style>` as CSS). In Angular and Vue templates the expressions have the
colors of TypeScript, and `@if`, `@for`, `@switch`, `@defer` and `@let` those of keywords. Files are
recognized by extension and by name (`Makefile`, `Gemfile`, `.bashrc`, `PKGBUILD`…).

## Git

Hefest uses the `git` command for everything that writes or talks to a remote, so it needs
git on `PATH`; your credential helper and SSH agent work as usual.

![A review in the terminal version: the old file beside the new one](images/tui-review.png)

- **Changes** (`ctrl+g`): what is in conflict, what is staged for the commit, and what is not,
  each file with the lines it adds and removes. In the app `+` stages a file and `−` takes it out
  again, "Stage all" and "Unstage all" do it for a section, and the commit button says what goes
  in: "Commit 2 staged files", or "Commit all 4 files" while nothing is staged. In the terminal
  version `s` stages (on a section title: the whole section), `u` unstages, `space`
  toggles, `d` discards (press twice), `a` stages everything, `enter` shows the diff, `o`
  opens the file. `c` opens the commit message box (`ctrl+s` commits, `esc` leaves it),
  `shift+c` amends. `f` fetch, `p` pull, `shift+p` push, `l` history, `tab` switches to
  branches (`enter` switches, `n` new, `d` delete) and stashes (`enter` pops, `a` applies,
  `d` drops, `n` stashes).
- **A commit message by an agent**: `w` (`alt+w` in the message box; in the app, the star beside
  the commit button) has Claude Code or Copilot CLI read what is staged, or everything if
  nothing is, and write the message into the box. You read it, change it and commit. What is in
  the box already is a note for the agent; the same key stops it. The changes go to that agent's
  service as in any session with it, new files that are not staged too if nothing is staged.
  Files that look like secrets by their name (`.env`, keys, credentials) are only named. It runs
  without tools and outside your folder. `agents.commit` in `config.yaml` chooses the agent, and
  `agents.commit_model` Claude Code's model (`haiku`).
- **Diff**: the old file beside the new one where there is room; `v` switches to one column
  and back. Unchanged lines are folded: `enter` or a click opens a fold, `e` shows more
  lines around the change, `f` the whole file. `n` / `shift+n` go to the next / previous
  change and, after the last one, to the next file; `]` / `[` go from file to file.
  `shift+arrows` select lines, `y` copies them (`⌘C` in the app). `s` / `u` / `d` stage,
  unstage or discard the selection, or the hunk under the cursor. `enter` on a line opens
  the file there. `←` / `→` move long lines, both sides together, as do a trackpad, `shift` with
  the wheel and, in the app, the bar at the bottom. `diff:` in `config.yaml` sets how a diff looks at first.
- **Conflicts** (a click or `enter` on a file in conflict): both sides stand beside each other
  under their branches' names, with what each changed marked. For each conflict take one side
  (`1`, `2`), both (`3`, or `shift+b` the other way round), or write it yourself: `e` in the app
  opens an editor below, `enter` in the terminal version the file. What you chose stands in its
  place; `u` takes the last choice back and `i` shows the lines as they were before both sides
  changed them. `w` marks the file resolved and goes on to the next one; until then nothing is
  written, and what you decided is kept while you look at other files. A file that one side
  deleted is kept or deleted. The conflicts of a resolved file can be brought back until you commit.
- **A merge or a rebase that stopped**: the top of Changes says what is put together and how many
  files are resolved. From there you finish it, go on with the next commit, leave a commit out, or
  stop it all, and everything is as it was before. In the app "Ask an agent" types the request into
  an agent's prompt; you read it and send it.
- **History** (`ctrl+shift+g`): `enter` shows a commit, `a` all branches, `y` copies the
  hash.
- **Editor**: changed lines are marked in the gutter. Beside the cursor's line stands who last
  changed it, when, and in which commit. Rest the pointer on that (in the terminal version, click
  it), or run "Git: Who changed this line", for the whole message, the date and what the commit did
  to the line; the app has buttons there to open the commit and to copy its id.
  `editor.blame: false` turns the note off. "Git: blame" ("Git: Who wrote each line" in the app)
  shows it for every line. All of it follows what you type, and lines that are in no commit say so.
- **Closing views**: `esc` closes the diff, commit, history, help and search views (in
  Source Control it first leaves the message box). Every pane also has a `×` in its title
  bar.
- **Clone** and **Open folder** are in the palette; recent folders are on the welcome
  screen (`1`–`9`).

## Configuration and setup

Everything is in `config.yaml` (`hefest --print-paths` shows where; `%APPDATA%\hefest` on
Windows, `~/.config/hefest` elsewhere): `ui`, `keymap`, `editor`, `diff`, `terminal`, `agents`, `brain`,
`lsp`, `setup` and `app` (sizes, zoom and theme of the app with its own window; `mac`, its first name, works too). Every key is optional; unknown keys are reported in the status bar, not fatal.

```sh
hefest --print-default-config > ~/.config/hefest/config.yaml   # the commented defaults, then edit
hefest --print-paths
hefest --startup-probe     # prints time to first frame
HEFEST_LOG=debug hefest     # logs go to a file, never to the terminal
```

**Agents without colors?** Claude Code draws none when `NO_COLOR` is set, or `FORCE_COLOR` is `0`. Hefest
starts agents without these variables, so they have colors whatever is set on the computer. An agent
that was running before an update keeps what it was started with: close it and start it again. In a plain
terminal your variables count: look with `echo $env:NO_COLOR` in PowerShell. Before 2.1.143, Claude Code
also followed `NO_COLOR` in the `env` of its own `settings.json`.

### Setup

Describe what a folder opens with the first time, in `.hefest.yaml` in the folder (commit it
for your team) or under `setup:` in `config.yaml` for every folder:

```yaml
setup:
  tabs:
    - name: code
      split: right            # right: side by side | down: stacked
      panes:
        - files
        - editor: src/main.rs
          size: 60            # percent of the split
        - split: down
          panes:
            - claude
            - terminal: zsh
              run: cargo watch -x test
    - name: agents
      panes: [claude, claude, copilot]
```

Views: `files`, `git`, `history`, `search`, `agents`, `brain`, `welcome`, `help`,
`terminal`, `claude`, `copilot`, `codex`, `kiro`; with options `editor: <file>`, `terminal: <shell>` (and
`run:`), `agent: <custom agent>`, `view: <name>` (to give it a `size`). Once the folder has
a saved layout, that wins; "Setup: open" in the palette applies the setup again.

## Platforms

Windows 10+ (Windows Terminal or conhost; PowerShell, cmd, Git Bash and WSL shells),
macOS and Linux. Platform details and known gaps: [PLATFORM_NOTES.md](PLATFORM_NOTES.md).
