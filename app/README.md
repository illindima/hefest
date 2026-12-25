# Hefest with its own window

Hefest in a native window for macOS and Windows, drawn on the GPU with [GPUI](https://gpui.rs). It has the terminal
app's version and is released with it; the terminal app does not depend on it.

```sh
hefest ui ~/some/project   # gets the app the first time, then opens the folder (or a file)
```

The editor, syntax colors, terminal, diffs, git, brain, language servers and file watching are
the crates in [`crates/`](../crates), unchanged. Only the drawing and input are new.

To build it yourself:

```sh
./bundle.sh             # builds target/Hefest.app
./bundle.sh --install   # and puts it in ~/Applications, where `hefest ui` finds it
```

On Windows, `./bundle.ps1` builds `target\Hefest.exe` and `./bundle.ps1 -Install` puts it where
`hefest ui` finds it. That needs the Visual Studio build tools with the Windows SDK.

On macOS it needs Xcode. Both need Rust 1.100.1, which rustup installs by itself because of
`rust-toolchain.toml`.

## The window

- **Welcome:** an empty pane shows ways to start, what each does, and the shortcuts worth
  learning. Arrows and `↩` choose. `⇧⌘/` shows it over your work.
- **Title bar:** the project (each has its own color), its branch, how many agents work or wait
  for you (a click goes to the one that waits longest), and a button that starts Claude,
  Copilot or an agent from `config.yaml`.
- **Search everywhere:** press shift twice. File names, commands and lines of files with what
  you type come together. `⇥` goes to the next tab and keeps the text. Every command says what
  it does.
- **Find in files:** the tab for text alone, also `⇧⌘F`. It lists the matching lines above the
  file around the selected one. `⌘↩` keeps the results in the side panel.
- **Rail:** files, changes, agents and brain open in the side panel; click again to hide it.
  Search opens the large search, on its tab for text. Below: problems, history, the terminal.
  Settings are last. The rail and the title bar have the same thickness and buttons.
- **Several folders** in one window: the project's menu adds and takes out folders. The tree shows
  each one, search covers them all, and the changes have a tab for each repository. The branch
  in the title bar is that of the file you are in.
- **Worktrees** (`⌥⌘W`, or its button on the rail): a card for each worktree of your repositories
  with its agents, commits, changes, and whether it would merge.
- **Previews:** pictures and PDF open as what they are, Markdown and SVG with `⇧⌘V`.
- **Panes:** files, diffs, history, shells and agents are tabs. Drag one to a pane's edge to
  split it. The blue tab is the one you are typing in.
- **×** closes a tab, a pane, the side panel, the terminals, a dialog or a message. Unsaved
  work shows a dot in its place until you point at it, and is asked about, as is an agent
  that has not finished.
- **Suggestions** come while you type, with the documentation of the selected one beside them.
  `↩` or `⇥` takes one and adds the import it needs. Point at a name to see its type and
  documentation.
- **Run (▷):** in a folder with .NET projects (or others a plugin knows), runs, tests or builds one in a terminal below the
  code. With the cursor in a test, that test and its class come first. The next run goes to the
  same terminal and stops what still runs there.
- **Brain:** the project's notes and your global ones, each under its own heading, with a +
  that adds to that one. Right-click a note to move it to the other.
- **Orange** marks only what is live: the caret, unsaved work, an agent at work.

Agents run their own full interface in a terminal, and go on when you quit Hefest. Around it, Hefest shows what each one is
doing, the files it changed, and which one waits for you, for every open window. Point at a
line of a diff, or press `⌥⌘L` in a file, to write a comment that goes into an agent's prompt.

The keys below are the Mac's. On Windows, `⌘` is `Ctrl`; `⌥⌘` with a letter is `Alt+Shift`, and
`⌃⌘` with an arrow is `Ctrl+Alt+Shift`. Back and forward are `Alt+←` and `Alt+→`. In a terminal
the shell keeps its `Ctrl` keys: copy, paste and close the tab with `Ctrl+Shift+C`, `V` and `W`.
There is no menu bar; `Ctrl+Shift+P` has every command.

| Keys | |
| --- | --- |
| `⇧ ⇧` | Search everywhere |
| `⌘P`, `⇧⌘P` | Open a file by name (`main.rs:20` for a line), run any command |
| `⇧⌘F` | Find in files. In it: `⌥C` case, `⌥W` words, `⌥R` regular expression, `⌥P` `⌥F` whole folder or this file, `⌥M` file mask |
| `⇧⌘E` `⌃⇧G` `⇧⌘A` `⇧⌘B` | Files, changes, agents, brain |
| `⌥⌘C`, `⌥⌘G` | Start Claude, start Copilot |
| `⌥⌘A`, `⌥⌘R` | Next agent that needs you, past conversations |
| `⌥⌘W`, `⇧⌘V` | Worktrees, preview or text |
| `⌘L`, `⌥⌘L` | Send the selection to an agent, comment on it |
| `⌥⌘N` | New brain note |
| `⌘J`, `⌘T` | Show the terminal, open another |
| `⌘\`, `⇧⌘\`, `⇧⌘↩` | Split right, split down, zoom a pane |
| `⌥⌘` arrows, `⌃⌘` arrows | Go to another pane, move the pane |
| `F12`, `⇧F12`, `F8`, `⇧⌘M` | Definition, uses, next problem, all problems |
| `⇧⌥F` | Format the file |
| `⌃Space` or `⌥Esc`, `F1` | Suggest what could be typed, what is this |
| `F5`, `⇧F5` | Run a project, test it |
| `⇧⌘H`, `⇧⌘/` | History, welcome and shortcuts |
| `⌘,` | Settings |
| `⌘+`, `⌘-`, `⌘0` | Everything larger, smaller, as it was |

The menu bar has the rest.

## Settings

`⌘,` opens `~/.config/hefest/config.yaml` (`%APPDATA%\hefest` on Windows), the file the terminal app uses too, and creates it
with every setting explained if there is none. What is for this app is under `app` (`mac` works too); a saved
change shows at once, and a mistake in the file changes nothing until it is fixed.

```yaml
app:
  theme: auto          # auto (follows the system) | dark | light
  zoom: 100            # percent, 70 to 200: all text and rows
  text_size: 12        # menus, tabs, panels
  explorer_size: 15    # the file explorer
  editor_size: 12      # code and diffs
  terminal_size: 11    # shells and agents
  code_font: Menlo     # any installed monospaced font (Menlo is Consolas on Windows)
```

Zooming with the keys writes `zoom` there and leaves the rest of the file as it is.

## Updates

The app looks for a new version when you open it or another window, and once a day while it
stays open (`ui.check_updates: false` turns that off). When there is one it
shows a button in the title bar; **Hefest > Check for Updates…** looks now. It installs the
update while you work, updates the `hefest` command too, and restarts with the folders you had
open. `hefest update` does the same from a terminal.

## Unsaved work

Files with unsaved changes are asked about when you close a tab or a window, or press `⌘Q`.
macOS does not let the app ask when you quit it from the Dock or log out, so unsaved text is
also written to the data folder (`mac/unsaved`, readable only by you) every few seconds and at
the end. It comes back when you open the file again, as an edit you can undo.

## Copilot

Copilot starts with a small plugin (`--plugin-dir`) that reports what it is doing, the lines it
changed and which conversation to continue. A Copilot too old for it is started without, and
Hefest then goes by what its terminal shows. The plugin is written from Copilot's documentation
and has been tried with a stand-in, not yet with the real program.

## What is missing

- The Windows app is new: the release job builds it and asks it for its version, but nobody
  has worked in it on a real Windows computer yet.
- Layouts are kept apart from the terminal app's. A setup with several tabs opens as one.

## Drawing

Icons are drawn on whole pixels for one size each: 18, 20 for the ones named `-big` (the title
bar and the rail) and 14 for `-small` (buttons). At any other size they blur, most of all on
displays that are not Retina. The shared heights of rows, buttons and headers follow the text
and are in `src/sizes.rs`.

The app's own icon, an H cut from one hot block, is `assets/app-icon.svg`; `./icon.sh` makes
`assets/Hefest.icns` and `assets/Hefest.ico` from it.

## Checking it

`cargo test` covers unsaved-file questions, saving, panes, comments, keys and what the hooks
report. With `--features drive` the app follows a script and saves pictures of its real
window; the steps are listed in `src/drive.rs`:

```sh
HEFEST_DRIVE=steps.txt cargo run --features drive -- ~/some/project
```
