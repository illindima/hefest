# Hefest with its own window

Hefest in a native window for macOS and Windows, drawn on the GPU with [GPUI](https://gpui.rs). It has the terminal
app's version and is released with it; the terminal app does not depend on it.

```sh
hefest ui ~/some/project   # gets the app the first time, then opens the folder (or a file)
```

The editor, syntax colors, terminal, diffs, git, brain, language servers and file watching are
the crates in [`shared/`](../shared), the same as in a terminal. Only the drawing and input are here;
how the source is divided is in [ARCHITECTURE.md](../docs/ARCHITECTURE.md#the-desktop-version-desktop).

To build it yourself:

```sh
scripts/bundle.sh             # builds target/Hefest.app
scripts/bundle.sh --install   # and puts it in ~/Applications, where `hefest ui` finds it
```

On Windows, `scripts/bundle.ps1` builds `target\Hefest.exe` and `scripts/bundle.ps1 -Install` puts it where
`hefest ui` finds it. That needs the Visual Studio build tools with the Windows SDK.

On macOS it needs Xcode. Both need Rust 1.100.1, which rustup installs by itself because of
`rust-toolchain.toml`.

## The window

- **Welcome:** an empty pane shows where you are (branch, changes, agents), four ways to start, and what you can go on
  with: agents that are there, earlier conversations and other folders. Arrows and `↩` choose, digits open a folder.
  Beside that a **tour** shows fifteen things Hefest does, each with a small drawing, its keys and a button that does
  it. `Space` goes on, `⇧Space` back. What you have used gets a tick. Its close button hides it for good; "Get to know
  Hefest" brings it back.
- **Themes:** thirteen, eight dark and five light. "Theme…" in the View menu or the mode button lists them, and the
  window shows each one while you go through the list; `esc` leaves things as they were.
- **Help** (`⇧⌘/`): everything there is, with what it does, and the shortcuts worth learning.
- **Three modes**, with the same panes, panels and shortcuts. Switch with the mode button in the title bar, `⌥⌘S`, or
  with `app.layout` in `config.yaml`; everything open stays open.
  - **Solo** (`solo`): one project, with its files, panes and agents.
  - **Parallel** (`parallel`): several sessions at once, each a card on the shelf below your work.
  - **Crew** (`crew`): the shelf, for several agents on one task. Each has its own terminal in a pane of its own,
    and beside them is what they made.
  - Up to 0.13.0 they were called Simple (`menu`), Shelf (`shelf`) and Agents (`agents`). A `config.yaml` that says so
    still works.
- **Files:** the tree goes along with your work. However you open a file (a search, a command, a jump to a definition,
  its tab), its folders open and the tree scrolls to it. A folder you close after that stays closed.
- **Agents side by side** (Crew mode): a new agent gets its pane by itself; drag, resize, zoom and close them as ever.
  - Above them is what they work on. **Write to all** gives every agent the same words: one that is ready gets them at
    once, one at work finds them in its prompt for you to send, and one that asks you something gets nothing.
  - **The result** is a pane beside them: what you asked each one, whether the tests pass, which files changed and
    which agent changed them, and the changes themselves. Tests count only if nothing changed after they began. A
    file that a command or you changed says so: nobody knows which agent it was.
  - Answers are shown as the Markdown they are: headings, lists, tables and code. A link to a file opens the file.
  - What an agent has to say without changing anything, such as a review, can be given to another one. It lands in
    that one's prompt, for you to read and send. A comment on a line goes to the agent that wrote it.
  - **Accept** stages all of it and takes you to the message. Nothing is committed by itself.
  - The result stays, however many agents there are, and a file or a search opens beside it if there is room. Closed, or in a narrow window, it is one line below them, and
    "Show the result" opens it.
    In the other modes the command "Agents: Show their result" does.
- **Specs:** one page about what will work when it is done, written by an agent, before anything is built. "New spec" is
  above the agents; the palette has it in every mode. You answer its questions with a click, mark words to comment on
  them, and after it is built see at each point whether its test passes and which changes were made for it.
  Several can go on at once, each with a tab and an agent of its own ([more](../README.md#specs)).
- **Sessions** (Parallel and Crew): several things at once in one window. Each session is a worktree, with its
  own files, tabs, panes, terminals, changes and agents. A click on its card, or `⌥⌘1` to `⌥⌘9`, switches
  the window to it; the others go on.
  - **New session** (`⌥⌘K`) asks what it is for, makes a branch and a worktree of that name, and starts an agent
    with those words in its prompt, for you to send. "Open" in the worktrees opens one, too. With several
    repositories open, you choose which of them get a worktree, and those are open together.
  - A card says what the agents there do or want. "Allow once" is on it when all of the command can be read
    there, or else a button that shows it. "Later" makes it quiet until there is something new.
  - A card lists up to ten agents of its session. Click one to go to it; "+3 more" opens the menu with all of them.
  - "Hide pane" leaves an agent of the session in front to work on with only its card; click the card, or drag it to a
    pane, to open it again. `…` has the rest: rename, review the changes, close.
  - A closed session keeps its folder. Agents that can go on without a window do, and stay on the shelf. The
    sessions that were open come back with the folder the window began with.
- **The bottom line** says what you can do where you are, with its keys. A click does it, too.
- **Title bar:** the project, its branch, how many agents work or wait
  for you (a click goes to the one that waits longest), and a button that starts Claude,
  Copilot or an agent from `config.yaml`.
- **Search everywhere:** press shift twice. File names, commands and lines of files with what
  you type come together. `⇥` goes to the next tab and keeps the text. Every command says what
  it does.
- **Find in files:** the tab for text alone, also `⇧⌘F`. It lists the matching lines above the
  file around the selected one. `⌘↩` moves it into a tab, `⌥↩` keeps the results in the side panel.
- **Search in a tab** (`⌥⇧⌘F`, the search icon on the left, or "Search" behind a pane's `+`): for longer work. Results by file, with the file beside
  them; drag the line between. `↩` opens a line, `⌘↩` opens it beside the search. `×` takes off what you are done
  with, "Give to an agent" names the rest in an agent's prompt. Open as many as you need: each keeps its own
  question, and they come back when you open the folder again.
- **The bar on the left** has an icon for files, search, changes, worktrees, tasks, agents and brain. Point at one for its
  name, its keys and its news, such as "Changes: 3 files". A click opens it in the side panel; click again to hide it.
  The panel is always on the left. Drag its edge to make it wider; it keeps its width. `⌘B` hides it and brings it back.
  Search opens a search in a pane, or goes to the one that is open. Below: problems, history, settings. The
  terminal's button is in the title bar.
- **Several folders** in one window, with nothing to switch: a folder you open comes to those that are
  open, and the project's menu takes it out again. The tree shows each one, search covers them all or those you choose (`⌥P`), and
  Changes has every repository below the other, each with its branch, message and commit. The branch button
  in the title bar lists the branch of each. A folder that was a session of its own before comes here with
  "Open … here, with this one" in its card's menu.
- **Worktrees** (`⌥⌘W`): the side panel lists them, with the files, conflicts and agents of the
  one you open. The four squares above the list show all of them as cards.
- **Previews:** pictures and PDF open as what they are, Markdown and SVG with `⇧⌘V`.
- **Panes:** files, diffs, history, shells and agents are tabs. Drag one to a pane's edge to
  split it, or a whole pane by the dots before its tabs. Drag the edges between panes to size them;
  a double click evens them out. The line is under the tab you are typing in.
- **Arrange** (`⌥⌘P`, the four squares in the title bar): what is open in columns, rows, a grid, or one large
  pane and the rest; or 1 to 6 new agents side by side. The terminal is one of the panes if it is shown.
- **The terminal** (`⌘J`) starts below the rest. Drag it anywhere, as any pane; hidden and shown again it is
  where you put it.
- **Talk to an agent**: under its terminal, "Dictate" (`⌥⌘V`) writes what you say into its
  prompt, and "Voice chat" (`⌥⌘B`) is a spoken conversation. See the [README](../README.md#talking-to-them).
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
- **An agent's question** is under its terminal, with the whole command and the buttons to answer.
- **Colors:** orange marks only what is live (the caret, unsaved work, an agent at work), amber what waits for you.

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
| `⌥⇧⌘F` | Search in a tab |
| `⇧⌘E` `⌃⇧G` `⇧⌘A` `⇧⌘B` | Files, changes, agents, brain |
| `⌥⌘C`, `⌥⌘G` | Start Claude, start Copilot |
| `⌥⌘A`, `⌥⌘R` | Next agent that needs you, past conversations |
| `⌥⌘W`, `⇧⌘V` | Worktrees, preview or text |
| `⌥⌘P` | Arrange the panes, start several agents, choose the layout |
| `⌥⌘S` | Switch mode: Solo, Parallel or Crew |
| `⌥⌘K`, `⌥⌘1` to `⌥⌘9` | New session, go to a session |
| `⌥⌘V`, `⌥⌘B` | Dictate to an agent, a voice chat with it |
| `⌘L`, `⌥⌘L` | Send the selection to an agent, comment on it |
| `⌥⌘M`, `⌥⌘↩` | In a spec: comment on the chosen point or the page, go on (build, send, run its tests) |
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
  theme: auto          # auto (follows the system) | dark | forge | contrast | nord | tokyo_night | catppuccin |
                       # gruvbox | rose_pine | light | paper | catppuccin_latte | gruvbox_light | rose_pine_dawn
  layout: solo         # solo (one project) | parallel (several sessions) | crew (several agents on one task)
  zoom: 100            # percent, 70 to 200: all text and rows
  text_size: 14        # menus, tabs, panels
  explorer_size: 14    # the file explorer
  editor_size: 16      # code and diffs
  terminal_size: 16    # shells and agents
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
bar and the menu) and 14 for `-small` (buttons). At any other size they blur, most of all on
displays that are not Retina. The shared heights of rows, buttons and headers follow the text
and are in `src/sizes.rs`.

The app's own icon, an H cut from one hot block, is `assets/app-icon.svg`; `./icon.sh` makes
`assets/Hefest.icns` and `assets/Hefest.ico` from it.

## Checking it

`cargo test` covers unsaved-file questions, saving, panes, comments, keys and what the hooks
report. With `--features drive` the app follows a script and saves pictures of its real
window (`shot`, or `sharp` for one with twice the pixels); the steps are listed in `src/drive.rs`:

```sh
HEFEST_DRIVE=steps.txt cargo run --features drive -- ~/some/project
```
