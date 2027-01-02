# Hefest architecture

Hefest is a terminal workspace for working with AI coding agents: Claude Code, Copilot CLI, Codex, Kiro
and others run in panes beside the editor, the file tree, git and a second brain of notes,
on Windows, macOS and Linux. This document explains how it is built: the layers, what each
crate and module does, how data moves through them, and the configuration.

## 1. Three parts, and layers in them

```
shared/     what both versions are built from: 14 crates, and the languages Hefest knows
tui/        the terminal version, `hefest`: state, view, store, and the program (app)
desktop/    the version with its own window, Hefest.app and Hefest.exe: source, assets, scripts
docs/  scripts/   documents; checks and release scripts for all of it
```

The two versions meet only in `shared/`: what one of them needs alone is with it, what both need
is there, once. `desktop/` is a Cargo workspace of its own, so that building the terminal version
never compiles GPUI; the rest is one workspace.

Inside, Hefest is an onion. Each ring may use only the rings inside it. `tui/app/tests/layers.rs`
fails the build when a crate reaches outward, or when one version needs the other.

```
   desktop/   Hefest in its own window          tui/   app     the program: event loop, effects
              (GPUI)                                    view    draws state, turns keys into Actions
                                                        state   the state, and what changes it
                                                        store   each folder's layout, in SQLite
 ┌─ shared/ ─────────────────────────────────────────────────────────────────────────────┐
 │ adapters   sys  fs  git  term  brain  lsp  plugins  preview  tracker  update  agents       │
 │            the outside world, in the domain's words                                      │
 │ ┌───────────────────────────────────────────────────────────────────────────────────┐ │
 │ │ domain   core  editor  diff      plain data and pure functions; no I/O, no threads      │ │
 │ └───────────────────────────────────────────────────────────────────────────────────┘ │
 └───────────────────────────────────────────────────────────────────────────────────────┘
```

A crate's folder is its name without `hefest-`: `hefest-git` is in `shared/git`, `hefest-tui-view`
in `tui/view`. The program `hefest` is in `tui/app`.

| Crate | Ring | Depends on (Hefest crates) | What it is |
|---|---|---|---|
| `hefest-diff` | domain | — | line and word diffs, partial apply, conflict markers |
| `hefest-core` | domain | diff | the model, the config schema, and what plugins say about languages |
| `hefest-editor` | domain | core, diff | documents, selections, undo tree, search, vim, line moves and comments (`lines.rs`), closing brackets (`pairs.rs`), syntax highlighting, the test at the cursor (`test_at.rs`), what a tag, an attribute or a path in a page is about (`markup.rs`), where variables, parameters and members are declared, by scope (`declared.rs`), a changed file as it is read: folds, rows, colors (`review.rs`), a file in conflict: both sides, choices, rows (`merge.rs`) |
| `hefest-sys` | adapter | core | OS paths, terminal setup, capabilities, shells, process trees; the only crate with `cfg(windows)` |
| `hefest-fs` | adapter | core | file index scan, watcher, project search |
| `hefest-git` | adapter | core, diff, sys | a repository: status, diffs, staging, commits, branches, log, remotes; messages by an agent |
| `hefest-term` | adapter | core, sys | PTYs (ConPTY on Windows), VT emulation, input encoding |
| `hefest-brain` | adapter | core, sys | Markdown notes, retrieval, context packs, the MCP server |
| `hefest-lsp` | adapter | core, diff, sys | language server client: chooses the servers for a file, syncs documents, reports problems, formats, finds definitions (and keeps source that only a server has, `sources.rs`), suggests and explains |
| `hefest-nav` | adapter | core, editor, fs, sys | where a name, a tag, a CSS class or a path is defined, without a language server; from a component to its template and back |
| `hefest-plugins` | adapter | core, sys | installed plugins: fetching with git, keeping and reading them |
| `hefest-update` | adapter | sys | new releases of the terminal program and of the app with its own window: finds, checks and installs them; uninstalling |
| `hefest-agents` | adapter | core, git, sys, term | agents: the command that starts one, what it reports, those that run without a window, past conversations, names |
| `hefest-tracker` | adapter | core, sys | tickets: a project's own as files, and those of Jira, Azure DevOps, GitHub, GitLab and Linear |
| `hefest-preview` | adapter | core, sys | Markdown laid out; pictures, SVG and PDF read and painted in a process of their own; what a web page may load |
| `hefest-tui-state` | tui | core | the state of the terminal version and its reducer, commands, keymap, prompts |
| `hefest-tui-store` | tui | — | SQLite: each folder's last layout |
| `hefest-tui-view` | tui | core, editor, diff, term, preview, state | ratatui rendering, the `Pane` trait and every pane, themes |
| `hefest` | tui | all of these | CLI, event loop, effect executor, background services |
| `hefest-web` | desktop | preview | a web page in a pane of the app, drawn by the system's own browser; the only crate with `unsafe` code, one call |
| `hefest-app` | desktop | all of `shared/`, web | the app for macOS and Windows |

Two rules keep it honest:

- **Domain types flow outward, never in.** Adapters return `hefest_core::model` types
  (`FileIndex`, `Hit`, `git::Status`, `Note`), so neither version sees gix
  or notify.
- **One exception, written down.** The terminal version's pane for shells draws `hefest-term`'s live grid
  directly: copying it into a domain type every frame would cost more than the rule is worth.

## 2. Modules

### hefest-core

```
model/            what Hefest is about — plain data, serde, no behaviour beyond the data's own
  layout.rs       PaneId, PaneKind, Node (the split tree), Dir, Axis, LayoutSnapshot
  geometry.rs     Rect, and splitting it
  key.rs input.rs Key { code, mods }, mouse and paste events: Hefest's own, not crossterm's
  glance.rs       what goes on in a folder, in a sentence, for both welcome screens
  files.rs        FileIndex: the files, sorted, relative, '/'-separated; Places: the open folders
  each.rs         Each: one value per repository, and which one is shown
  preview.rs      which files have a preview
  find.rs         FindRequest, SearchQuery, Hit, SearchStats
  git/            Status, Change, Commit + GraphBuilder, Branch, Stash, FileDiffView, …
  agent.rs        AgentInfo, AgentStatus, AgentSaved
  note.rs         Note, Kind, Scope, front-matter, slugs
config/           the YAML schema
  mod.rs          Config, ProjectConfig, parsing with warnings, the commented template
  setup.rs        Setup → LayoutSnapshot
  desktop.rs      `app:`, how the desktop version looks; changing it without losing comments
  theme.rs        ThemeName, and Palette: the colors of a theme, for both versions
  palettes.rs     the thirteen palettes; a test measures that every text can be read
plugin/           what is known about languages and tools: `plugin.yaml` (docs/PLUGINS.md)
  mod.rs          Plugin, Plugins (those in use), the built-in ones from `languages/`
  projects.rs     finding projects, and the commands that run, test and build them
```

### Adapters

| Crate | Modules |
|---|---|
| `hefest-sys` | `paths` (config/data/state dirs, overrides), `terminal` (raw mode, restore, panic hook, notifications), `caps` (what the terminal supports), `input` (crossterm → `Key`), `shells` (installed shells), `process` (process trees), `files` (temporary files for safe saving), `offers` (what the user does not want to be asked about again), `awake` (keeps the computer from going to sleep), `speak` (reads a text aloud with the system's voice) |
| `hefest-fs` | `index` (`scan`, `scan_dir`, ignore rules, `beside`: what git ignores, folder by folder, for the explorer), `watcher` (debounced, filtered batches; it keeps no list of the files), `search` (ripgrep's searcher, streaming hits), `ops` (create, delete, move, copy inside the workspace; returns the index changes) |
| `hefest-git` | `status`, `looks` (when to look again, and at what), `log`, `refs` (parsers of git's porcelain output), `ops` (`Repo`: reads through gix, writes through the git CLI), `merge` (files in conflict; going on with a merge or a rebase, or stopping it), `counts` (lines each change adds and removes), `cli` (running git non-interactively) |
| `hefest-term` | `terminal` (`Terminal::spawn`, the reader and waiter threads, the grid), `input` (keys, paste and mouse to bytes) |
| `hefest-brain` | `store` (notes on disk, project brain setup), `brain` (the index and retrieval), `embed` (`Embedder`), `mcp` (`hefest mcp`), `secrets` (scanning captures), `clock` |
| `hefest-lsp` | `client` (`Client`: reader and writer threads, the `initialize` handshake, document notifications, answers to server requests), `transport` (framing), `position` (UTF-8 / UTF-16 columns to chars), `uri`, `servers` (`plan`: which servers and tools a file has, by what the plugins say, the project's own first), `edits` (applying text edits), `needs` (whether a project is set up, and which problems are false until it is), `missing` (servers that are not there, the command that gets each, and when it has arrived), `make` (build settings from Xcode, CMake and Meson, kept in `<state>/made`), `suggest` (suggestions and their documentation), `answers` (problems, places and rewrites in Hefest's own terms), `fake` (an in-process server for tests) |
| `hefest-agents` | `start` (the command and its environment), `hooks` (`hefest hook`), `follow` (events → status), `live` (keepers: agents without a window), `host` (starts one or finds it running), `ask` (questions and answers), `checks` (tests before done), `kiro` (its hook file), `together` (several agents in one folder: who changed what, who is changing it now), `control` (what an agent may do with the window), `voice` (the voice modes the programs have themselves: which keys, and what their screens say), `chat` (a conversation made of Claude Code's dictation: what comes next, and an answer as one would say it), `watch`, `history`, `names` |
| `hefest-tracker` | `lib` (the trait `Tracker`: list, open, create, set, say), one module for each service, `own` (files), `http` (requests through curl), `html` (HTML to Markdown), `tokens`, `desk` (which sources there are; connecting one) |
| `hefest-preview` | `reader` (the separate process and what is said to it), `picture`, `paint` (SVG, PDF), `markdown`, `site` (what a previewed web page gets: its folder without hidden files, and what it may do) |
| `hefest-plugins` | `lib` (`fetch`, `install`, `remove`, `load`; each plugin is a folder in `<data>/plugins`) |
| `hefest-update` | `lib` (the newest release, asked at every start, once a day while the app stays open, and kept in `<state>/update.json`; downloads through curl and tar, SHA-256 checked), `app` (`Hefest.app`: where it is, installing, opening), `server` (releases from an own server: signatures, the licence), `report` (a problem report: what it holds, cleaning, sending, what is left after a crash), `uninstall` (what there is of Hefest here, taking it away, and the helper that does the rest once the app has ended) |

### The terminal version (`tui/`)

`state/`, which draws nothing and does no I/O:

```
state.rs        AppState, Tab, Mode, Status
action.rs       Action (what happened), Effect (what to do about it), GitCommand
update/         update(state, action) -> Vec<Effect>
  mod.rs        the dispatch: one match over Action
  keys.rs       on_key: chords, modes, which keys a terminal pane may keep
  panes.rs      split, close, focus, resize, move
  agents.rs     placing and tracking agent panes
  tabs.rs       closing tabs
command.rs      COMMANDS: id, palette title, Action
keymap.rs       key sequences → command ids, defaults, user bindings
palette.rs      fuzzy matching over commands
prompt.rs       the one-line prompt overlay
```

`view/`:

```
view/            the frame: tab bar, panes, status bar, overlays
  mod.rs         render(), FrameLayout (where everything was drawn, for the mouse)
  tabs.rs leader.rs panes.rs status.rs overlays.rs
pane.rs          the Pane trait, PaneOutcome, Request, PaneMsg
panes/           one file per pane: editor, file_tree, search, git, diff, log, terminal,
                 agents, worktrees, tickets, brain, preview, welcome, help, scratch
finder.rs find.rs  the go-to-file and Find in Files overlays
theme.rs         a palette as terminal colours, and glyph sets
```

`app/`, the program:

```
main.rs          CLI modes (run, hook, mcp, keys, plugin, ui, update, probes), config, terminal guard, runtime
args.rs          argument parsing
logging.rs       tracing to <state>/logs
keys.rs          `hefest keys`: prints each input event as Hefest reads it
update.rs        `hefest update` and `hefest ui`, on top of hefest-update
plugins.rs       `hefest plugin`, on top of hefest-plugins
agents.rs        `hefest agents`, on top of hefest-agents
report.rs        `hefest report`, on top of hefest-update
uninstall.rs     `hefest uninstall`, the same
services.rs      AppMsg (results of background work), DocStore, file load/save, clipboard
app/
  mod.rs         App: state + panes + services; dispatch()
  run.rs         run_loop: select over input, Actions, AppMsgs and deadlines; draw
  input.rs       mouse: focus, drag dividers, multi-click
  effects.rs     run_effects: one arm per Effect
  events.rs      AppMsg and PaneOutcome handling, status timeouts
  session.rs     the folder's saved layout, and its setup
  agent.rs term.rs git.rs trees.rs brain.rs find.rs nav.rs   one service each
  lsp.rs files.rs                                  language servers; file operations
  assist.rs        suggestions while typing, what a name is (key or resting pointer)
  preview.rs       previews: what a pane wants painted, asked of the reader process
  tasks.rs         running, testing and building projects in a terminal
```

### The desktop version (`desktop/`)

```
main.rs          the program: start, windows, quitting
base/            colors, sizes, icons, buttons and fields, shortcuts, files; knows nothing of windows
views/           what shows one thing: editor, diff, log, terminal, preview, Markdown. A view tells what happens to it as events
workspace/       the window: a session with its folder, files and terminals; several sessions in one
                 window; saving and restoring, settings, commands, the popup
panes/           the split area and its tabs, arranging them by hand, previews, the welcome screen
                 (`welcome/`) and its tour (`tour/`)
frame/           what is around the panes: the bar on the left, the side panel, the title bar, the
                 shelf, and the two modes
agents/          agents in panes, their questions, the voice, those in the background, what they do with the window
worktrees/       every worktree of every repository: the board, the panel, making and merging
tickets/         tasks: the panel, the page of one, the trackers
git/             changes, commits, branches, remotes, history, marks in editors and who wrote the lines
search/          the search itself, as a popup and as a tab
code/            language servers, what is missing and how to install it, suggestions, definitions (going there, and a look at them in place),
                 running and testing
brain.rs         the notes of the project and the global ones
app/             new versions, reporting a problem, keeping the computer awake, uninstalling
```

`web/`, beside `src/`, is the crate `hefest-web`. On macOS GPUI draws over the page, as over anything else. On
Windows the page is a window over what GPUI draws: after every frame it is put where it was drawn, and
hidden while a menu or a box is open. A build with `--features drive` does the same on a Mac with
`HEFEST_WEB_OVER=1`.

`base` uses only itself and `views` only `base`; a test in `main.rs` checks that. The other folders are
about one `Workspace`, and each adds its part to it. The tests of the whole window are in
`workspace/tests/`. All tests run once in each mode: plainly, with `HEFEST_TEST_SHELF=1` and with
`HEFEST_TEST_SHELF=agents`.

Beside the source: `assets/icons/` is drawn by `scripts/icons.py`, `assets/app/` made by
`scripts/app-icon.sh`, and `scripts/bundle.sh` and `bundle.ps1` build the app.

## 3. Data flow

Everything that changes state is an `Action` through one pure function. Everything that
touches the world is an `Effect` the app runs. Results come back as messages that become
`Action`s or pane updates.

```
  terminal ──crossterm──► hefest-sys::input ──► Key / Mouse / Paste
                                                   │
                         ┌─────────────────────────┤
                         ▼                         ▼
             state::on_key (keymap, modes)    focused Pane::handle_key
                         │                         │ PaneOutcome::{Action, Request}
                         ▼                         ▼
   ┌──────────►  state::update(&mut AppState, Action) ──► Vec<Effect>
   │                                                        │
   │                                     app::run_effects (the only I/O switch)
   │                     ┌──────────────┬───────────┼────────────┬──────────────┐
   │                spawn/drop panes  file I/O   git ops    terminals/agents   brain
   │                     │          (blocking pool, threads, child processes)
   │                     ▼
   │           AppMsg / PaneMsg over mpsc ──► app::events
   └──────────────────── Action ◄──────────────┘          └──► PaneMsg into a Pane

  draw:  run_loop (when dirty, ≤ max_fps) ──► hefest_tui_view::render(&AppState, &mut Panes, &Theme)
```

- **State** (`AppState`) is plain data: tabs and their split trees, pane kinds, focus, mode,
  the pending chord, status, agents. No handles, no trait objects. Tests build one, send
  Actions and look at the state and the Effects.
- **Panes** (`Box<dyn Pane>`) live in the app, keyed by `PaneId`. They own what is too big
  or too live for the state: an editor's view, a terminal. They never do I/O: they return a
  `Request` (save this, stage that) and receive results as a `PaneMsg`.
- **The keyboard and the palette are the same path.** A key resolves to a command id; a
  command is an `Action`; the palette runs the same `Action`.
- **Rendering pulls.** The loop draws only when something marked the frame dirty, at most
  `ui.max_fps` times a second. Idle, it sleeps on its channels: ~0% CPU.

A worked example, `ctrl+] v`:

1. crossterm reports two key presses; `hefest_sys::input` makes them `Key`s.
2. `on_key` holds `ctrl+]` as a pending chord, then resolves `v` to `pane.split_right`.
3. `update` runs `Action::Split { axis: Horizontal, kind: Scratch }`: it wraps the focused leaf in a `Node::Split`,
   records the new pane's kind and returns `Effect::SpawnPane { id, kind }`.
4. `run_effects` builds the pane object (`self.panes.spawn(id, kind)`; a terminal or agent
   pane also starts its program) and marks the frame dirty.
5. The next frame lays out the tree and draws both panes.

## 4. Layout model

- A **tab** owns a binary layout tree: `Node::Leaf(PaneId)` or
  `Node::Split { axis, ratio, first, second }`. Binary splits keep split/close/resize simple
  and predictable; any n-way tiling can be expressed as nested splits.
- Geometry is computed by the core into its own `Rect` type, so focus-by-direction
  (`ctrl+] h/j/k/l`) and click-to-focus are pure, tested functions.
- **Zoom** renders only the focused pane at full size without changing the tree.
- **Saved layouts**: the tab list (trees, pane kinds, files, shells, agents) serializes to
  JSON as a `LayoutSnapshot`: kept per folder in the database, and by hand with
  `Layout: Save` / `Layout: Load`. A setup (§8) becomes the same snapshot.

## 5. Input, keymap and commands

- Terminal events are translated into the core's own `Key { code, mods }` type, so the core
  stays independent of crossterm. On Windows, key **release** events are dropped at
  translation time (crossterm reports press *and* release there).
- The keymap maps **key sequences** to command ids: `"ctrl+] v" = "pane.split_right"`.
  The resolver holds a pending prefix. An exact match runs the command, a prefix waits for
  more keys, and anything else falls through to the focused pane. `Esc` cancels a pending chord.
- **Commands** are a static registry of `{ id, title, action }`. The palette fuzzy-matches
  over titles and ids (nucleo-matcher), and the keymap binds to ids. User config can rebind
  or unbind (`""`) any key.
- `keymap.mode: vim` turns on modal editing in editor panes.

## 5a. Files and editor

- **Documents** (`hefest_editor::Document`) hold a rope with the file's original bytes
  decoded (line endings untouched, so saving is byte-exact), the encoding, an undo tree and
  per-document syntax state. Edits are `ChangeSet`s (sorted, non-overlapping, in char
  offsets); applying one returns its inverse and the tree-sitter `InputEdit`s.
- **Views** (`hefest_editor::Editor`) hold selections (multi-cursor), scroll, prompt and vim
  state. Several editor panes can show one document: the app's `DocStore` shares it as
  `Rc<RefCell<Document>>` on the UI thread. Each view re-clamps its selections when the
  document version changes under it.
- **Panes never do I/O.** An editor returns `PaneOutcome::Request(Save(doc))`; the app
  snapshots the rope (O(1) clone), encodes and writes it on the blocking pool, then marks
  the saved undo node. Opening goes the other way: `Action::OpenFile` → reducer picks the
  target pane (focus an editor already showing the file, else reuse the focused or last
  focused main pane, replacing a placeholder) → `Effect::OpenInPane` → load on the blocking
  pool → `PaneMsg::Doc`.
- **Highlighting:** after every update the app asks each document for a parse job (only if
  its version changed). One `hefest-syntax` thread keeps a tree per document, coalesces
  queued jobs, reparses incrementally and sends the tree back; it is installed only if the
  document has not changed since. Meanwhile the UI applies edits to its copy of the tree, so
  colors stay roughly right while typing. Rendering runs highlight queries over the visible
  byte range only. A language with an injection query (Vue) has its embedded code found
  after each parse and parsed as separate trees over those byte ranges
  (`set_included_ranges`), one per language; their spans are painted over the outer
  language's.
- **Workspace services** (`hefest-fs`): the file index is a sorted `Vec` of `/`-separated
  relative paths behind an `Arc` (copy-on-write when it changes). The watcher filters events
  with the same ignore rules as the scan; a `.gitignore` edit or an OS overflow triggers a
  full rescan. Project search walks the index with ripgrep's searcher on a thread pool and
  streams hits per file; a newer search cancels the older one through an `AtomicBool`, and
  results carry a generation number so stale batches are dropped.
- **Overlays:** the go-to-file finder is UI state owned by the app (`Mode::Finder` in the
  core routes keys to it). nucleo matches on its own threads and wakes the loop through
  `AppMsg::Redraw`.

## 5b. Git

- **Two engines.** `hefest-git` reads with gix (status, blobs at `HEAD` and in the index)
  and writes with the git CLI (stage, commit, branches, stash, network), so hooks,
  credential helpers, `core.sshCommand`, filters and the user's config behave exactly as in
  a shell. Every CLI call is non-interactive (`GIT_TERMINAL_PROMPT=0`, batch-mode SSH,
  stdin closed unless used, `CREATE_NO_WINDOW` on Windows) and passes paths as NUL-separated
  literal pathspecs on stdin.
- **Line staging** never builds patches. For a selection of changed lines the new index
  content is computed directly (`hefest_diff::apply_selected` over a zero-context diff),
  written with `git hash-object -w` and put in the index with `git update-index
  --cacheinfo`, keeping the file mode. Unstaging is the same between `HEAD` and the index;
  discarding is the same between the index and the work tree (written atomically). A
  selection that covers every change becomes the whole-file operation. CRLF work trees with
  an LF index (`core.autocrlf`) are diffed without the CRs and restored on discard.
- **Reading a diff** is the same in both versions: `hefest_editor::review` makes a list of
  every line of the file from the diff and the new text, folds the unchanged ones away from
  a change, and lays out rows in one column or two. It is built and colored on the git
  thread. A commit brings the whole files along up to 8 MB; past that only the patch shows.
- **The app's git service** (`tui/app/src/app/git.rs`) owns the `Repo` (an
  `Arc<ThreadSafeRepository>` underneath). Index and work-tree writes run in order on one
  `hefest-git` thread; status refreshes coalesce (one running, at most one queued) and are
  triggered by watcher batches, by `FsChange::GitMeta` (the watcher folds `.git/index`,
  `HEAD`, refs and operation files into one signal per batch, and ignores lock files and
  objects), by terminal focus and after operations. Network operations run on the blocking
  pool, one at a time, streaming progress lines into `GitSummary.busy`.
- **Looking at a repository again** (`hefest_git::Looks` and `Repo::look`, the same for both
  apps). Agents save files all the time, and a look at all of a large repository keeps every
  core busy for most of a second. So after a file changed only that one is looked at (10 ms in
  the Linux kernel), and all of them after more than 200 changes, a changed `.gitignore` or
  `.gitattributes`, or two minutes. Before each look the times of git's own files are compared,
  as `git add` or a commit in a terminal says nothing about files. After a look there is a rest
  of four times as long, except for what the user asks for. The worktrees page rests the same way.
- **Worktrees** (`hefest_git::Trees`, shown by `tui/app/src/app/trees.rs` and `desktop/src/worktrees/`):
  the repositories are listed in `<data>/repos.json` (`hefest_sys::repos`). While the view is
  seen, each is looked at every 2.5 s in a job of its own that is skipped while the last one still
  runs; what follows from two commits is remembered. Looking uses only the git commands allowed
  in untrusted folders, except `git merge-tree`, which says whether a merge would conflict and may run a
  merge program that the repository names: it is asked in trusted ones only. An agent belongs to the innermost worktree around its folder
  (`home_of`); `AgentInfo::folder` is set when that is not the folder that is open.
- **Sessions** (`desktop/src/workspace/sessions.rs`, the app's Parallel mode): a window has a `Host` that holds
  one `Workspace` for each session and draws the one in front. The others are `behind`: not drawn and
  without the keyboard, but their agents, shells and git go on. A folder is open once: what asks for one that is
  open goes to its session. Which sessions belong to a window's first folder, and their names, are in
  `<data>/mac/sessions.json`; what is open in each is kept as for any folder. Trust is asked for each folder.
- **Several agents in one folder** (`hefest_agents::together`, shown by `desktop/src/agents/result.rs`): what
  changed comes from git (`Repo::tree_diff`), who changed it from the edits the agents report, and
  whether tests count from both: only if nobody changed a file after they began. `hefest hook` finds the
  agents beside its own by their event files and holds an edit back once if one of them changed the
  same file in the turn it is in.
- **Reading a repository writes nothing to it.** gix would try out symbolic links in the work tree of an
  untrusted one at every status; the watcher sees that, and the status is read again without end.
  `core.symlinks` is therefore given.
- **Panes stay I/O-free.** The Source Control, Diff and History panes return
  `Request::Git(GitRequest)`; results come back as `PaneMsg`s (`GitStatus`, `GitRefs`,
  `Diff`, `LogPage`, `Marks`, `Blame`). The reducer only decides where panes go
  (`Action::ToggleGit`, `OpenDiff`, `OpenLog`) and owns the one-line prompt overlay
  (`Mode::Prompt`) used for clone URL and destination, branch names, stash messages and
  folders.
- **Blame** is of the file in `HEAD`, never of the one in the folder: git would run that through
  the filters the repository's settings name, so it works before a folder is trusted. Its lines
  are matched to the text in the editor (`Blame::of`), in the same job as the gutter marks.
- **Commit messages by an agent.** `Repo::changes_to_describe` makes a text of the changes (cut
  to a budget, secrets and lock files only named) and `Writer` gives it to `claude -p` or
  `copilot` on stdin. The changes may talk to the agent, so it has no tools and runs in an empty
  folder, where no settings, hooks or `CLAUDE.md` of the repository are found. Only its text
  comes back, without control characters, into the message box. Codex is not offered here: its
  shell cannot be taken away.
- **Gutter marks** compare each open document with its index version. The base text is
  re-read when the status changes; marks are recomputed off the UI thread whenever the
  document version changes (one job per file in flight).

## 5b2. Several folders

`Places` is the list of open folders. The first is the main one: its settings, setup and session
are used, and terminals and agents start there unless a file of another folder is in front. With one
folder, paths are relative to it as they always were. With several, they begin with the folder's name
(`web/src/a.ts`), so everything that passes paths around needs no second value; only `Places::abs`
and its opposite know the folders. Names are unique, and folders inside each other are refused.

- `<data>/workplaces.json` (`hefest_sys::workplaces`) keeps which others belong to a main folder, for
  both versions.
- Git has one state per repository, in `Each<T>`. A job carries the number of the repository it was
  asked for, and its answer goes there, whichever is shown by then. Two folders of one repository
  share one. The lists of changes have all of them; the one that is "shown" is only what commands
  without a place of their own are about, and follows the file in front or the row that is selected.
- Folders are not sessions. In the app `Workspace::go_to_folder` decides: a worktree
  (`Workspace::is_tree`, by its `.git` file) gets a session or a window, anything else is added to the open
  ones. A new session has a worktree in each repository (`in_new_trees`: all of them or none).
- The changes of all repositories in one diff (`git::diff_of`) call files as the list of files does;
  `DiffView::places` says where they are.
- Trust, language servers, project tasks and notes are looked up per folder. Agents get the
  other trusted folders by `--add-dir`, and are told files relative to where they run
  (`Places::mention`).

## 5c. Terminals

- **Ownership.** A terminal pane's `PaneKind::Terminal` lives in the state like any pane;
  `Action::NewTerminal { shell }` splits the main area and records the chosen shell. When
  the app runs the `SpawnPane` effect it starts the program (`hefest_term::Terminal::spawn`)
  and hands the `Terminal` to the pane in a `PaneMsg::Terminal`. From then on the pane owns
  it: keys, paste and mouse are encoded (`hefest_term::input`) and written straight to the
  PTY, and render reads the grid under a short lock. Dropping the pane drops the
  `Terminal`, which kills its `ProcessTree`.
- **Output.** A `hefest-pty-read` thread parses output into the `Term` and sets a dirty flag;
  only the false→true transition sends `AppMsg::TerminalActivity(pane)`, so a flood of
  output costs one message per drawn frame. The pane re-arms the flag and collects title,
  bell and OSC 52 events. A `hefest-pty-wait` thread waits for the exit.
- **Keys.** `on_key` forwards every key to a focused terminal (`PaneKind::captures_keys`)
  except the reserved ones (`reserved_in_terminals` in `app/update/keys.rs`), which go through the
  keymap as usual.

## 5d. Agents

- **The real CLIs.** An agent pane (`PaneKind::Agent`) is a terminal pane running
  one of `model::agent::PROGRAMS` or a custom CLI; `AppState::agents` records each one's program,
  name, status, last detail, Claude conversation id and whether its latest alert was seen.
  `Action::NewAgent` places it (the first beside the main pane, later ones stacked under
  the last agent); the app's `SpawnPane` handling asks `hefest_agents::Host` to start it or to join the one that runs
  (`app/agent.rs`). The window version uses the same crate.
- **Claude Code's arguments:** `--resume <id>` (a restored or restarted agent),
  `--model`, `--permission-mode`, `--settings <run dir>/hooks.json`, `--mcp-config` (the
  servers of the brain and the window) and `--append-system-prompt` (how to use the brain). The environment
  names the agent's events file: `HEFEST_AGENT_EVENTS=<its folder>/events.jsonl`. Copilot gets the
  same hooks from a small plugin (`--plugin-dir`), and custom agents none.
- **Codex** gets hooks for one run by `-c hooks.<Event>=[…]`. It runs none before the user trusted
  them, and remembers that by a hash of the text. So the text never changes: it names Hefest by
  `$HEFEST_AGENT_HOOK`, and a test compares it. `--dangerously-bypass-hook-trust` is never used: it
  would run a project's hooks, too. **Kiro** only reads hooks from files; `kiro.rs` writes
  `~/.kiro/hooks/hefest.json` after a yes, and its command does nothing without that variable.
- **Status from hooks.** The hook settings run `"<hefest>" hook` on SessionStart,
  UserPromptSubmit, PreToolUse, PermissionRequest, PostToolUse, Notification, Stop, Interrupt and
  SessionEnd. `hefest hook` reads the event on stdin, keeps the few fields status needs and
  appends one line to the events file. It only prints an answer to the three events below. The app reads new whole lines every 250 ms
  (`poll_agents`, a run-loop deadline) and maps them with the pure `hook_status`:
  SessionStart → ready (+ conversation id), UserPromptSubmit / PreToolUse → working (with
  the prompt or `Tool target`), Notification → needs you (except the idle reminder),
  Stop → done, SessionEnd → exited. A pane whose program ended is exited.
- **Questions** (`ask.rs`). On PermissionRequest the hook writes the question to
  `<state>/asks/<id>.json`, holds a lock beside it while it waits, and takes the answer from
  `<id>.answer`. Every Hefest holds `open` shared, so without one the hook goes at once and the
  terminal asks. It also ends when the events file shows that the question was settled (the tool
  ran, a new prompt, an interrupt). An answer counts for one question and never becomes a rule.
  Allow needs a request that is shown whole, without invisible signs, and that could be read
  for half a second. An agent that may write to the state folder gets no such hook answers: it
  could answer itself.
- **Warnings.** On PreToolUse of an edit, `Repo::also_changed` looks for other worktrees that
  changed the file. The first time the edit is refused with the reason, as text added to an edit
  that goes through is only read after it. It runs nothing that the repository names.
- **Tests** (`checks.rs`). On Stop, if files changed since the last prompt, the user's command for
  this repository (`<data>/checks.json`) runs in the agent's folder, if that is trusted. A failure
  is answered with `block`, three times at most for one prompt.
- **Agents without hooks** get status from terminal activity: sustained output → working, quiet
  for 1.5 s after ≥ 4 s of work → done (shorter → ready), the bell → needs you.
- **Alerts.** `Action::AgentStatus` updates the record in the reducer; a "needs you" or
  "done" in a pane without focus clears `seen`, sets a status-bar message naming the pane
  key and returns `Effect::Notify`, which the app turns into BEL + OSC 9 on the outer
  terminal (`hefest_sys::terminal::notify`). Focusing the pane marks it seen.
- **Attach.** `Pane::attachment()` gives the selection and where it is; the app formats a
  file selection as `@path#Lx-y` (Claude Code reads it) and pastes it into the tab's agent.
- **Keepers.** With `agents.keep_running` an agent's terminal belongs to a process of its own
  (`shared/agents/src/live.rs`), not to the window. It keeps the PTY and the screen, and a window
  joins it over a socket in a folder only the user can read (on Windows a local port, with a key from that
  folder): it is sent the screen
  as it is (`hefest-term/src/replay.rs`), then what follows. Each keeper has a folder in
  `<state>/live` with its record, so any window, `hefest agents` and the next start find it. It ends with
  its agent, when it is told to, or after 24 quiet hours with nobody there if the conversation can
  be continued.
- **Restore.** Layout snapshots keep `(pane, AgentSaved { program, name, session })`;
  restoring starts each agent again with `--resume`. A restart that exits within 10 s
  drops the conversation id so the next start is fresh.

## 5e. What agents may do with the window

`hefest_agents::control` has both sides.

- **In the agent's process**, `hefest do --mcp` is an MCP server (`hefest-window`; the protocol is that of
  `hefest_brain::mcp::serve`) and `hefest do <what>` the same as a command. The start options name it for one run:
  `--mcp-config` (Claude Code), `--additional-mcp-config=@file` (Copilot), `-c mcp_servers.…` (Codex). These programs start
  servers with little of their environment, so it is written there, too (`Start::servers`).
- **The way to the window** is the agent's own private folder: `do/<id>.json`, and the answer in `do/<id>.answer`. The window
  that follows the agent looks there when it reads its events, so there is no port and no other window can be reached.
  Whoever removes the request does it. One that nobody took within five seconds is withdrawn, and old ones are dropped.
- **`Request` is everything there is**, checked on both sides, as anybody who may write to that folder can write one. There
  is no request that answers a question, types or presses a key, trusts, changes settings, closes, deletes, commits or pushes.
  A task goes the way of a ticket's: typed into the new agent's prompt, never sent. A file is shown only if its real path is
  in an open folder. There are at most `MOST` sessions and agents.
- **Allowed without asking** are those in `HARMLESS` (`permissions.allow`, `--allow-tool`); what starts a program is asked
  about by the agent's program.
- **The user keeps the keyboard.** `agents/control.rs` in the app and `app/control.rs` in the terminal version do it beside
  the pane in use and give the focus back. The app goes to another session only after a second without a key: the next one
  could answer a question there.

## 5f. Tickets

People see "tasks". In the code they are tickets, because a task there is a command that runs or
tests a project.

- **A source** is a folder (`Source::Own`) or a tracker (`Source::Tracker`). `Desk::sources` says
  which there are, `Desk::tracker` gives what reads and changes one. Every call blocks, so both
  versions make them off the UI thread.
- **A project's own** are Markdown files in `.hefest/tasks`. A link that leads out of the folder is
  not followed, neither for reading nor for writing.
- **Tokens** go to curl through its standard input, not its command line, where other programs could
  read them. Redirects are not followed, and only https is allowed (http for this computer). A token
  is bound to its address and project: changing `trackers.yaml` does not send it somewhere else.
- **What others wrote** loses its control and invisible characters (`Ticket::cleaned`) before it is
  drawn or handed to an agent, and the request is typed, never sent (`hefest_term::unsent`).
- **The request** is made from the blocks the task's page draws (`hefest_preview::markdown::shown`),
  not from the text itself: what no page shows cannot reach the agent unseen.
- **Trust** goes over to a worktree only if it was made just now on a new branch (`TreeFor::begun`).
  One that was found, or is on a branch there was, keeps its own answer.
- **When to type it:** once the agent has reported that it is ready and its terminal has been quiet
  for a moment (`Track::due`).

## 6. Threading model

```
 main thread: runtime.block_on(run_loop) — the UI loop is the root future
   ├─ crossterm EventStream (async; crossterm runs its own wake thread)
   ├─ render (synchronous, bounded work: only visible rows)
   └─ channel receivers: Actions, and AppMsg results from background work
 tokio multi-thread runtime (2 workers; sized per milestone)
   ├─ M0: layout save/load via spawn_blocking
   ├─ M1: file load/save, index scans, project search via spawn_blocking
   ├─ M2: git status, diffs, network operations and gutter marks via spawn_blocking
   ├─ agents: hook events read every 250 ms on the UI thread (small appends)
   ├─ previews: a reader process paints pictures, SVG and PDF; it is stopped when it takes too long
   └─ brain: indexing + embedding on a low-priority bounded worker pool
 blocking pool (spawn_blocking): file I/O, scans, searches, gix operations, tantivy commits
 dedicated threads: hefest-syntax (tree-sitter parses), hefest-git (index writes, in order), notify's watcher + debouncer,
   per terminal: hefest-pty-read (parse output) and hefest-pty-wait (exit status),
   nucleo's matcher pool (only while the finder is open), crossterm's input reader
```

- The UI loop never awaits I/O except event sources.
- Never poll crossterm's `EventStream` with a throwaway waker (`now_or_never`). It keeps
  the waker from the first pending poll, so later events would never wake the loop. Bursts
  are coalesced by the frame-rate cap instead. Every service talks to the UI through
  `tokio::sync::mpsc` channels carrying `Action`s or `AppMsg`s (heavy payloads: documents,
  trees, search hits), and the UI wakes only when a message arrives.
- Back-pressure: high-volume producers (PTY output, file events) write
  into per-pane buffers and send a single coalesced "dirty" notification. They never send one
  message per byte or event.
- Shutdown: the app drops services in order; child processes are owned by process-tree
  handles (Job Objects on Windows, process groups on Unix), so a crash cannot leave orphans.

## 7. Platform abstraction

`hefest-sys` hides OS differences behind small, tested functions:

| Concern            | Windows                                       | macOS / Linux                                     |
|--------------------|-----------------------------------------------|---------------------------------------------------|
| Config dir         | `%APPDATA%\hefest`                             | `$XDG_CONFIG_HOME/hefest` or `~/.config/hefest`     |
| Data dir           | `%LOCALAPPDATA%\hefest\data`                    | `$XDG_DATA_HOME/hefest` or `~/.local/share/hefest`  |
| State / logs       | `%LOCALAPPDATA%\hefest\state\logs`             | `<state>/logs`; state = `$XDG_STATE_HOME/hefest` or `~/.local/state/hefest` |
| Key events         | drop `Release`, AltGr handling                | press/repeat only                                 |
| PTY           | ConPTY                                        | openpty                                           |
| Process trees | Job Objects (kill on close)                   | process groups                                    |
| Capabilities       | `WT_SESSION` ⇒ Windows Terminal; conhost fallback | `COLORTERM`, `TERM`                           |

The `HEFEST_CONFIG_DIR`, `HEFEST_DATA_DIR` and `HEFEST_STATE_DIR` environment variables override
every location (used by tests and portable installs). Known gaps are tracked in
[PLATFORM_NOTES.md](PLATFORM_NOTES.md).

## 8. Configuration

`config.yaml` in the config dir (`hefest --print-default-config` prints the commented
template). Every key has a default, so a missing or empty file is valid; unknown keys
become a warning in the status bar, and a broken file falls back to the defaults with a
warning. The schema is `hefest_core::config::Config`: `ui`, `keymap`, `terminal`, `agents`,
`brain`, `lsp`, `setup` and `app`. `app` is only for the app with its own window, which reads the file again when it
changes; `MacConfig::with_zooms` changes the lines of the two zooms there and keeps the comments.

### Setup

`setup:` says what a folder opens with: tabs, how their panes split, and what runs in
each. A folder's own `.hefest.yaml` (only `setup:`) wins over the one in `config.yaml`.

```yaml
setup:
  tabs:
    - name: code
      split: right            # right: side by side | down: stacked
      panes:
        - files
        - editor: src/main.rs
          size: 60            # percent of the split; the rest share what is left
        - split: down
          panes:
            - claude
            - terminal: zsh
              run: cargo watch -x test
    - name: agents
      panes: [claude, claude, copilot]
```

How it flows:

1. On opening a folder the app reads its saved layout from the database. Only if there is
   none does it look for a setup (`app/session.rs`: `.hefest.yaml`, else `config.yaml`).
   `Setup: open` in the palette applies it on demand.
2. `Setup::layout(root)` (pure, in `hefest-core`) turns it into a `LayoutSnapshot`: pane ids
   from 1, nested splits as `Node::Split`s with ratios from `size`, editor paths under the
   folder, shells, `run` commands, agents named `claude 1`, `claude 2`, …. Mistakes are
   errors that name the tab and the problem.
3. The app dispatches `Action::ApplyLayout`, the same path as a saved layout: the reducer
   validates and installs the tabs and returns `SpawnPane` / `OpenInPane` effects; terminal
   panes start their shell and type their `run` command, agent panes start their CLI.

## 9. Persistence

`hefest-tui-store`: SQLite (`rusqlite`, bundled, WAL mode) at `<data dir>/hefest.db`, migrated by
`PRAGMA user_version`. One record per folder: its `LayoutSnapshot` as JSON (tabs, splits,
editors, terminal shells and commands, agents with their Claude conversation ids) and the
branch. It is saved on the blocking pool when the snapshot changes (checked every 5 s) and
synchronously on quit, and applied through the reducer when the folder opens. The old
`agents`, `transcript` and `workflow_runs` tables, from features since removed, stay in the
schema unused: migrations are never edited.

## 10. Second brain

- **Source of truth:** Markdown files with YAML front-matter.
  - `repo` scope: `.hefest/brain/<type>/<slug>.md`, committed with the code.
  - `global` scope: `~/.hefest/brain/` (`HEFEST_BRAIN_DIR` overrides).
- **Front-matter:** `id`, `type`, `scope`, `tags`, `confidence`, `author`, `created`,
  `updated`, `source`, `links`, `review_by`, `expires`.
- **Derived index** (always rebuildable):
  - tantivy for BM25
  - `sqlite-vec` for embeddings (fastembed, local ONNX)
  - a link table for backlinks and code anchors (`path#symbol`, `path:line@commit`)
- **Retrieval** combines BM25, vector similarity, recency, graph proximity and a boost for
  notes linked to open or changed files. The result is cut to a token budget to form a
  *context pack*, and every pack records why each note was included.
- **Writes from agents** (`brain_capture`) go to the project brain if the folder has one,
  else the global brain (or where the agent asks). Secret scanning runs on every capture.

As built:

- A project brain exists only once created ("Brain: create a brain for this folder",
  `store::create_project_brain`): `.hefest/brain/README.md`, a `hefest-brain` stdio server
  merged into `.mcp.json` (invalid JSON is refused, not overwritten) and a marked "Project
  brain" section appended once to `CLAUDE.md`. So Claude Code started in the folder, in
  Hefest or not, has the tools and knows when to use them.
- The old inbox (`<global>/inbox/<project>/`) is still read and shown in the brain pane for
  proposals made before; nothing new goes there.
- `Brain` is an immutable index of the project and global notes: a tantivy index in memory
  (English stemming and stop words; title ×2, tags ×1.5), one unit vector per note,
  backlinks. The app rebuilds it in the background when a note file changes (watcher) or
  after its own writes.
- Retrieval: candidates from BM25 (top 50, normalized), vector similarity (top 50 above
  0.2) and file anchors; score = 0.5·BM25 + 0.35·cosine + anchor boost (0.3 changed, 0.15
  open) + 0.15·score of a linked top-3 note; then +0.1·recency (120-day decay), ×confidence
  (high 1.1, low 0.85), ×0.8 when due for review; expired and inbox notes are dropped; a
  floor of 0.12. Every boost records a reason.
- Vectors: `Embedder` trait. `HashEmbedder` (default) hashes stemmed words and word pairs
  into 512 dimensions; `FastEmbedder` (feature `fastembed`) runs all-MiniLM-L6-v2 locally.
  Vectors are compared brute force (no vector database).
- `hefest mcp` is the same binary: newline-delimited JSON-RPC 2.0 on stdio (`initialize`,
  `tools/list`, `tools/call`, `ping`), re-reading notes at most every 3 s.
