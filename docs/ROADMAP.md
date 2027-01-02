# Hefest roadmap

Each milestone ends with a runnable build on Windows, macOS and Linux, green CI on all three,
a short summary, and a demo command. Performance budgets are checked at the
milestone where the relevant feature lands, then rechecked in M8.

## M0: Skeleton ✅
- [x] Cargo workspace: `hefest-core`, `hefest-ui`, `hefest-sys`, `hefest`
- [x] Async event loop with dirty-flag rendering, input coalescing, 60 fps cap, ~0% idle CPU
- [x] Tiling layout: split right/down, close, directional and cyclic focus, resize, zoom, tabs
- [x] Saved layouts (`Layout: Save` / `Layout: Load`, JSON in the data dir)
- [x] Command registry + fuzzy command palette (`ctrl+p`, `F1`)
- [x] Chord keymap (`ctrl+w …`), user-overridable from the config file
- [x] Config loading with defaults and non-fatal warnings
- [x] File logging via `tracing` (`HEFEST_LOG` filter), never to stdout
- [x] Panic-safe terminal restore (panic hook + RAII guard)
- [x] `hefest-sys`: per-OS dirs, capability detection, Windows key-release filtering
- [x] Tests: reducer, layout geometry, keymap, palette, config; `insta` UI snapshots
- [x] `criterion` render benchmark; `--startup-probe` time-to-first-frame measurement
- [x] GitHub Actions workflow: fmt, clippy `-D warnings`, tests, PTY smoke test on windows/macos/ubuntu (written; first run needs a GitHub remote)
- [x] `scripts/pty_smoke.py`: real binary in a PTY: keys, layout save, terminal restore, idle CPU

**Demo:** `cargo run -p hefest`, then `ctrl+p`, `ctrl+w v`, `ctrl+w s`, `ctrl+w h/j/k/l`,
`ctrl+w z`, `ctrl+w t`, `ctrl+q`.

## M1: Files and editor ✅ (this milestone)
- [x] `hefest-editor`: ropey documents, undo **tree** (branches kept; typing groups by word),
  multi-cursor (`ctrl+d`, `alt+up/down`), regex/literal/whole-word search with smart case,
  replace one/all with `$1` groups, go-to-line
- [x] Line endings and encodings preserved byte-for-byte: LF/CRLF/mixed, UTF-8, UTF-8 BOM,
  UTF-16 LE/BE (BOM or sniffed), Windows-1252 fallback; binary files refused
- [x] tree-sitter highlighting for Rust, TypeScript/TSX, JavaScript/JSX, Python, Go, JSON,
  TOML, YAML, Markdown. Incremental reparse on a background thread (coalesced jobs);
  queries run only over the visible rows. Files over 16 MB open without highlighting;
  files over 512 MB are refused
- [x] File tree (`ctrl+e`), fuzzy go-to-file (`ctrl+o`, `nucleo` on background threads,
  `path:line` jumps), project search (`ctrl+w /`, ripgrep's `grep-searcher`, parallel,
  cancellable, streaming results, binary files skipped)
- [x] `hefest-fs`: `notify` + 100 ms debouncer, `.gitignore`/`.ignore`/global excludes
  (also outside git repos), dropped events or ignore-file edits ⇒ full rescan; open files
  reload when changed on disk, or warn when they have unsaved edits
- [x] Vim mode (`keymap.mode = "vim"`): normal/insert/visual/visual-line, counts,
  `hjkl w b e 0 ^ $ gg G`, `d c y > <` with motions and doubled forms, `x D C p P J r`,
  `u ctrl+r`, `/ ? n N`, `:w :q :wq :x :noh :<line>`
- [x] Saving is atomic (temp file + rename, permissions kept, symlinks written through);
  quitting with unsaved changes asks for a second `ctrl+q`
- [x] Benchmarks (`cargo bench -p hefest-editor`, `-p hefest-ui`), Apple M-series, release:

  | Benchmark | Result |
  |---|---|
  | open (decode + rope) a 50 MB file | 30 ms |
  | type one char into a 50 MB document | 0.7 µs |
  | incremental reparse, 10k-line Rust file (worker thread) | 2.1 ms |
  | highlight one 60-line viewport | 0.11 ms |
  | full 200×60 frame, highlighted editor | 0.26 ms |
  | time to first frame (workspace indexing is async) | 1–2 ms |

- [x] Shortcut redesign around meaning: modifier + first letter, `shift` widens scope,
  `ctrl+w` = Window (arrows, `|`/`-` splits, `x` close, `z` zoom, number = pane);
  `cmd` as the main modifier on macOS with the kitty keyboard protocol (`keymap.modifier`);
  grouped help cheat sheet that follows the active modifier
- [x] Focus shortcuts: `ctrl+w` + arrow or number, `alt+1..9` (numbers shown in pane titles),
  `F6`/`shift+F6`; opening a folder (`hefest <dir>`) starts with the file tree focused
- [x] Mouse: focus panes and tabs, drag pane borders to resize, wheel scrolls the pane under
  the pointer; editor click/drag/double/triple click, `shift`/`alt`+click, gutter line
  select, auto-scroll while dragging; clickable tree, search results, palette and finder
- [x] PTY smoke test extended: go-to-file, highlighting on screen, edit + save with CRLF
  intact, file tree, project search (gitignored files excluded), alt-key focus, and a real
  SGR mouse click that opens a file from the tree

Deferred (tracked for M8 unless a later milestone needs them sooner): vim text objects,
registers, dot-repeat and macros; a diff view for "changed on disk" conflicts (comes with
M2's diff engine); per-directory rescan on watcher overflow (a full rescan is used); soft wrap.

**Demo:** `cargo run --release -p hefest -- .`, then `ctrl+o` and type part of a file
name, edit, `ctrl+s`; `ctrl+e` for the tree; `ctrl+w /` to search; `ctrl+f` to find in the
file.

## M2: Git ✅
- [x] `hefest-git`: status through gix (with a `git status --porcelain=v2` fallback), log with
  a lane graph, blame, branches (switch, create, delete, check out remote branches),
  stashes (push, pop, apply, drop) and a worktree list. Writes and network use the git CLI,
  non-interactive (`GIT_TERMINAL_PROMPT=0`, SSH in batch mode) and with literal pathspecs
- [x] `hefest-diff`: imara-diff hunks (histogram), intra-line word diff, a side-by-side row
  model, unified-patch parsing for commits, conflict-marker parsing (diff3 too) and
  resolution, and applying a selection of changed lines
- [x] Source Control pane (`ctrl+g`): Conflicts / Staged / Changes / Untracked; stage,
  unstage and discard by file or section; commit message box (`c`, `shift+c` amends);
  fetch / pull / push with progress in the status bar; branches and stashes views
- [x] Diff pane: unified and side-by-side (`v`), word highlights, hunk navigation (`n`),
  stage / unstage / discard a hunk or the selected lines (`shift+arrows`), commit view
- [x] Reading a diff: side by side by itself where it fits, folds between the changes that
  open a piece at a time or all together (`f`: the whole file), syntax colors, where the
  changes are along the right edge, and on to the next file after the last change
- [x] The app zooms code and diffs alone: the wheel with `cmd` or `ctrl`, or the same with plus,
  minus and 0. What is under the pointer stays there.
- [x] Commit messages by an agent (`w`): Claude Code or Copilot reads the changes as text,
  without tools and outside the repository, and the message waits in the box
- [x] Conflict view: per conflict keep ours / theirs / both / both reversed, then write; the
  file is staged once every conflict is decided
- [x] History pane (`ctrl+shift+g`): graph, refs, paged loading, `enter` shows the commit
- [x] Editor: gutter marks against the index (added / modified / deleted, computed off the
  UI thread on every edit) and a blame column (palette: "Git: blame") that follows what is
  typed, in the app too
- [x] Clone (palette: "Git: clone repository…"): URL, then destination prefilled from the
  URL, progress in the status bar, opens the clone; "Open folder…" (`ctrl+shift+o`);
  recent folders on the welcome screen (`1`–`9`)
- [x] Status bar: branch, ahead / behind, change and conflict counts, running operation
- [x] Status refresh on file-system changes, on `.git` metadata changes (one signal per
  batch), on terminal focus and after every operation; refreshes coalesce
- [x] Go to line moved to `ctrl+l` (`ctrl+g` is Git)
- [x] Closing views: `esc` in diff / commit / history / help / search, and a clickable `×`
  in every pane's title bar; closing the last content pane leaves the welcome pane, and
  focus returns to where you were
- [x] Tests: hefest-diff unit tests, hefest-git integration tests against real repositories
  (staging lines with CRLF, unborn branches, renames, conflicts), pane tests, an app test
  that stages a hunk from the diff and commits from Source Control, a gutter-mark test, and
  a PTY smoke scenario that commits through the UI
- [x] Benchmarks (Apple M-series, release):

  | Benchmark | Result |
  |---|---|
  | status, 100k files, clean (gix) | 108 ms |
  | status, 100k files, clean (git CLI fallback) | 142 ms |
  | diff of a 10k-line file (hunks) | 1.18 ms |
  | gutter marks, 10k lines | 1.03 ms |
  | apply a line selection, 10k lines | 0.17 ms |
  | word diff of one line pair | 1.7 µs |

Deferred: incremental status (each refresh is a full status, which the benchmark shows is
fast enough at 100k files; per-path updates come with M8's performance pass); cancelling a
running fetch / pull / push / clone from the UI (the plumbing exists); creating and removing
worktrees (listed and openable now); merge, rebase and tag commands; a diff view for files
changed on disk while edited (from M1).

**Demo:** `cargo run --release -p hefest -- path/to/repo`, then `ctrl+g`; `enter` on a
file shows its diff, `s` on a hunk stages it, `c` writes a message and `ctrl+s` commits;
`ctrl+shift+g` for history.

## M2.5: Search, navigation and languages ✅

- [x] Find in Files popup (JetBrains style): live search, match case / whole word / regex
  toggles, file mask (`*.rs, src/**, !*.lock`), In Project / This File scope, results with
  highlighted matches and `file line` on the right, syntax-highlighted preview, mouse
  support, `ctrl+enter` keeps results in the Find window
- [x] Find usages (`alt+F7`): whole-word, case-sensitive search for the name under the
  cursor; other uses of that name are highlighted in the editor
- [x] Find bar: `n/m` counter, current match highlighted differently, match markers on the
  right edge, clickable `↑ ↓ Aa W .* All ×`, `enter`/`shift+enter`/`F3`, `alt+enter` lists
  every match of the file in the popup (searching the edited text, not the file on disk)
- [x] `ctrl+w` chords work with `ctrl` held for the second key (`ctrl+w ctrl+left`)
- [x] Highlighting for 37 languages; a test highlights a sample in each and checks that every
  query compiles as a whole; invalid query parts are dropped one by one instead of falling
  back to the base query

- [x] Go to definition (`ctrl+b`, `F12`, `ctrl+click`) from tree-sitter definition queries
  in 29 languages (the grammars' `tags.scm`, plus our own for Kotlin, Scala, Zig, Haskell,
  Julia, Bash, PowerShell, SQL, Erlang, Nix and Makefiles): text search narrows the files,
  only those are parsed; one result jumps, several open a chooser with a preview, on a
  definition it shows usages; same-language results win
- [x] Navigate back / forward (`ctrl+alt+left/right`) over jumps

Deferred: semantic definitions and usages (language servers, with M8); replace in files;
Dockerfile highlighting (its grammar crate still needs tree-sitter 0.20).

## M3: Terminals ✅
- [x] `hefest-term`: `portable-pty` (ConPTY on Windows) + `alacritty_terminal` 0.26. A reader
  thread parses output 64 KiB at a time and sends one coalesced "dirty" message until the
  pane has drawn; a separate thread waits for the exit (ConPTY keeps the reader open)
- [x] Shell profiles: pwsh → powershell → cmd, Git Bash, WSL distros; `$SHELL` then
  zsh/bash/fish/sh on Unix; `terminal.shell` in the config; `ctrl+shift+t` picks one
- [x] Terminal pane (`ctrl+t`, below the main area): colors and attributes, cursor, title
  (OSC 0/2), 10,000 lines of scrollback, wheel and `shift+pageup/down`, mouse reporting
  (SGR / X10) for full-screen programs, bracketed paste, resize propagation
- [x] Key routing: a focused terminal gets the keyboard except the `ctrl+w` prefix,
  `ctrl+q`, `alt+1..9`, `ctrl+pageup/down`, `F6`, `cmd+…` and `ctrl+shift+…`; `ctrl+w .`
  sends `ctrl+w`, `ctrl+w p` opens the palette
- [x] Mouse selection copied on release, copy mode (`ctrl+w [`: vim motions, `v`/`V`, `y`,
  `/` `?` `n` `N` search through the scrollback), OSC 52 clipboard
- [x] Exit footer with restart (`enter`) / close (`esc`); terminals restored with a layout
  start the default shell again
- [x] Process-tree ownership: process group + `SIGHUP` on Unix, Job Object with
  kill-on-close on Windows; closing the pane or quitting ends every child
- [x] Budget: the VT parser takes 10 MB of colored output in ~70 ms (≈145 MiB/s,
  `cargo bench -p hefest-term`), off the UI thread; the UI redraws at most at the frame cap

Deferred: a ConPTY end-to-end harness on Windows CI (the unit tests and the PTY smoke test
run on macOS and Linux); hyperlinks (OSC 8); sixel / kitty graphics.

## M4: Agents ✅
- [x] `hefest-agents`: `Agent` trait (send, events, permissions, interrupt, stop, session id)
- [x] Claude Code headless: one `claude -p` process per conversation with stream-json in and
  out, partial messages streamed, `--permission-prompt-tool stdio` approvals answered over
  the control protocol, interrupt, `--model` / `--permission-mode` / `--resume`
- [x] Claude Code and GitHub Copilot CLI interactive, in a terminal pane (PTY)
- [x] Custom agents: any CLI reading the prompt on stdin (`[agents.custom.<name>]`)
- [x] Agent pane: streamed conversation, tool-call timeline with results, files edited
  (click to open), model / cost / tokens, status in the title and status bar
- [x] Approve / deny surface (`y` / `n`), several requests queued
- [x] Composer: multi-line, history, `@file` completion from the index, `/template`
  expansion, attach the editor selection (with file and lines), the cursor position, or a
  terminal selection; prompts go through stdin (no command-line limits)
- [x] Binary resolution through `which` (honours `PATHEXT`, so npm `.cmd` shims work), and a
  process tree per agent (Job Object / process group)
- [x] Tests drive a fake `claude` script (unit, app and PTY smoke tests), never the real CLI

Deferred: structured output for Copilot CLI (it has no stream-json mode; it runs in a
terminal pane); attaching a diff hunk; transcripts and resume across restarts of Hefest
(M5); brain notes in the context (M7).

## M5: Sessions ✅
- [x] `hefest-store`: SQLite (bundled, WAL), migrations by `user_version`, FTS5 transcripts
  with prefix search, bm25 ranking and highlighted snippets
- [x] Session = folder + branch + layout (tabs, splits, editors) + terminals (shell per pane)
  + agents (name, Claude session id, transcript)
- [x] Create/rename/fork/archive/delete/restore; switcher with filter and live agent status;
  transcript search across sessions
- [x] Latest session restored on start; saved when the layout changes (checked every 5 s),
  before a switch and on quit; transcript lines appended as they happen
- [x] Agents continue with `claude --resume`, forks with `--fork-session`; earlier
  conversation shown in the pane
- [x] Tests: store unit tests, sessions pane tests, an app test (save → new → switch back →
  resume → fork → search) and a PTY smoke test (a terminal survives a restart)

Deferred: worktree per session and workflow state (M6).

## M6: Workflows ✅
- [x] `hefest-workflow`: TOML step graphs with `agent`, `shell`, `review` and `git` steps;
  `needs`, conditions (`if = "test.failed && !plan.skipped"`), fix-and-retry loops
  (`on_fail` + `max_attempts`), `continue_on_error`, timeouts, templates; validation
  (unknown steps, cycles, conditions on steps that may not have ended)
- [x] A pure engine (`Run`: what can start, what a result does) and an executor (one thread
  per step; shells and git in process trees; agents through `hefest-agents`, with tool
  permissions answered in the dashboard)
- [x] Fan-out: N agents in N git worktrees; compare their diffs, keep one (three-way
  `git apply`) or none; worktrees removed afterwards
- [x] Dashboard pane: workflows and earlier runs; steps by depth with status, attempts,
  time and cost; logs; approve/reject, allow/deny, retry/skip/cancel
- [x] Built-ins: plan→implement→test→review→commit; fan-out; fix-until-green
- [x] Runs saved in the session database; running workflows are cancelled on quit
- [x] Tests: engine unit tests, executor tests with real shells and git and fake agents,
  a pane test, an app test, a PTY smoke test

Deferred: a graphical DAG (steps are shown as an indented list); workflow state restored
with a session; `brain_retrieve` / `brain_distill` steps (M7).

## M7: Second brain ✅
- **M7a** ✅ Note model (Markdown + YAML front-matter: type, tags, confidence, links,
  review_by, expires), Markdown store (repo `.hefest/brain/`, global, a per-project inbox),
  tantivy BM25 (English stemming, stop words), brain pane (search with reasons, preview,
  new / approve / move / delete), notes reloaded when their files change
- **M7b** ✅ Hybrid retrieval: BM25 + vector similarity + recency + links between notes +
  a boost for notes about open or changed files; token-budgeted, fenced context packs put
  in front of agent prompts (each note once per conversation) and workflow agents, with why
  each note was included; "copy the notes relevant here" for terminal agents (Copilot).
  Vectors: a hashing embedder by default, fastembed (all-MiniLM-L6-v2, local ONNX) behind
  the `fastembed` feature
- **M7c** ✅ MCP server (`hefest mcp`: `brain_search`, `brain_get`, `brain_context`,
  `brain_capture`), given to Claude agents with `--mcp-config`; distillation of an agent
  conversation into proposed notes; staleness (dates, missing files, files changed since a
  commit) and duplicate detection; secret scanning and redaction on every capture;
  `brain` and `distill` workflow steps; recall@5 eval
- Budgets, measured (`cargo bench -p hefest-brain` on the development Mac): retrieval
  3.7 ms at 10k notes (budget 50 ms p95); context pack 3.7 ms (budget 150 ms). recall@5 = 1.00 on the labelled set.

Decided: the MCP server speaks newline-delimited JSON-RPC itself (four methods) instead of
using `rmcp`: no async runtime in the server, nothing to keep in step with. Vectors are
scanned brute force in memory (10k × 512 floats is 20 MB and ~2 ms); `sqlite-vec` is not
needed at this size.

## Rework (2026-12-03): real agent CLIs, two brains ✅
Managing several Claude Code / Copilot CLI agents became the point; the custom chat pane,
the sessions manager (M5 UI) and workflows (M6) were removed.
- [x] Agent panes run the real CLIs in terminals (`ctrl+] a`), stacked beside the editor
- [x] Live status from Claude Code hooks (`hefest hook`); terminal activity for others
- [x] Alerts out of sight: status bar message, bell, OSC 9 desktop notification
- [x] Agents overview pane (`ctrl+shift+a`): status, age, last action; go to, start, rename
- [x] Each folder reopens as it was; agents continue with `claude --resume`
- [x] Global brain in `~/.hefest/brain`; per-project brain created on request, which adds
  the MCP server to `.mcp.json` and a section to `CLAUDE.md`
- [x] Tests: hook mapping, hook writer, an app test with a fake `claude` (status, alert,
  overview, attach, resume), project brain creation; PTY smoke through the real hook

## Leader key (2026-12-03) ✅
`ctrl+w` chords and ⇧⌥ keys were unreliable (iTerm2's Option key types characters; `ctrl+w`
is delete-word in shells and Claude Code). One leader replaces them.
- [x] `ctrl+]` then one plain key, from any pane; a box lists what can follow
- [x] Read the same in kitty and legacy encodings (`ctrl+5` → `ctrl+]`); twice sends it
- [x] Terminals get `ctrl+w` and `alt` keys back; alerts name the bound key
- [x] Tests: keymap, routing from terminals, the app loop in both encodings, a PTY probe

## UI: tall tabs, moving panes, key check (2026-12-03) ✅

- Tabs are 3 rows: number, focused pane, a mark per agent; the active one opens onto the
  panes. `ui.tabs: compact` and windows under 20 rows keep the one-line bar.
- `ctrl+] H J K L` move the focused pane (swap with the neighbour, or take that edge of the
  tab); `ctrl+] m` is a move mode (arrows until `esc`), with a MOVE badge and box.
- Leader twins for the `ctrl+shift` keys (`T F O G`), which legacy terminals cannot send.
- `scripts/keys_check.py` presses every default binding in the real binary, legacy and
  kitty encodings, from a normal pane and from a terminal pane, and reads the commands
  from the `hefest_keys` debug log. A unit test checks each command has a key any terminal
  sends.

## Hefest: the rename, an onion, YAML and setups (2026-12-03) ✅

- Renamed Forge → Hefest everywhere: binary `hefest`, crates `hefest-*`, `HEFEST_*` variables,
  `~/.hefest` for the global brain.
- Crates arranged as an onion (domain → adapters → ui → binary), checked by
  `crates/hefest/tests/layers.rs`. Adapters speak domain types: the file index, search hits,
  git status and log, and notes moved into `hefest_core::model`.
- `hefest-core` split into `model/`, `app/` (state, actions, the reducer by concern) and
  `config/`; the binary's event loop split by concern; `hefest-ui`'s view split per area.
  Unused dependencies and the dead sessions/transcripts/workflow-runs API removed.
- `config.yaml` replaces `config.toml`; a `setup:` (there or in a folder's `.hefest.yaml`)
  describes the tabs, splits, editors, terminals with commands and agents a folder opens
  with. "Setup: open" applies it again.

## Welcome dashboard (2026-12-03) ✅

- The welcome screen is interactive: "Start" rows (new agent, overview, files, search,
  terminal, source control, brain, setup, open/clone, palette) with their keys and live
  details (agents at work, branch and changes, brain and setup), then recent folders.
  Arrows / `j` `k` choose, `enter` or a click runs, `1`–`9` open a recent folder; the
  selected row is explained at the bottom.
- "First steps" ticks itself off: open a folder, start an agent, create a brain, write a
  setup. "Setup: write a .hefest.yaml" writes a starter file and opens it.
- README rewritten for newcomers: why, install, quick start, then the guide.

## 0.4.0: the app, languages and plugins (2026-12-23) ✅

- `app/`: Hefest in a window of its own for macOS and Windows, with everything the terminal
  version does. `hefest ui` installs and opens it, `hefest update` updates both.
- Language servers: several for one file (TypeScript with Angular, ESLint and Prettier; Python
  types with Ruff; C# with Roslyn), go to definition, suggestions with their imports, hover,
  formatting and the linter's fixes.
- Running, testing and building .NET projects, with the test at the cursor first.
- Editing: moving, copying and joining lines, comments, closing brackets.
- Plugins (`docs/PLUGINS.md`): every language is one, and `hefest plugin add` installs others.

## 0.7.0: worktrees (2026-12-24) ✅

- Every worktree of the repositories one works with in one view, in the app as cards and in the
  terminal version as a list: agents and their status, changed files, ahead and behind, all
  changes in one diff that follows the work.
- Making a worktree with an agent in it, merging it into the main branch and removing it.
- Hefest looks for a new version each time it is opened, not once a day.
- Fixed: text pasted into a prompt went to the pane behind it, and closed agents stayed in the
  overview until the next one was started.

## 0.8.0: agents that stay, previews, several repositories (2026-12-25) ✅

- Agents go on when Hefest is closed, each in a small process of its own (`hefest agents`).
- Past conversations to continue, agents named after the first request, and a key that goes to the
  one that has waited longest.
- Previews of Markdown, pictures, SVG and PDF, read in a separate process.
- Several folders in one window: files, search, language servers, tasks, agents and notes across
  all of them, and git for each repository.
- Worktrees show more: the last commits and who made them, what is not pushed, whether a merge would
  conflict, files that another worktree changes too, and when one was last edited. In the app they
  have a button on the rail.

## 0.9.0: tasks and trackers (2026-12-25) ✅

- Tasks in both versions: a project's own as Markdown files, and those of Jira, Azure DevOps, GitHub
  Issues, GitLab and Linear. Reading, commenting, changing the status, making new ones.
- An agent started on a task, in a worktree named after it, with the task typed into its prompt.
- The app's look: every icon drawn anew for each size, one style of button, one edge in all panels.
- Fixed: an agent or a test run started while the window was covered waited until it was seen again.
- The first version under the PolyForm Noncommercial license.
- Not yet: tried against real accounts of the five services.

## 0.10: staying awake

- **Awake**: the computer does not go to sleep by itself while an agent works, or while Hefest is
  open, with the screen on or not. Off at first; from the cup in the title bar, the palette, or
  `awake:` in `config.yaml`.
- **`hefest awake`** does the same from any shell on macOS, Windows and Linux: until `ctrl+c`, for a
  time, or while a command runs.

## 0.10.0: agents you can answer (2026-12-25) ✅
- [x] Codex and Kiro as agents, with status, past conversations and continuing them
- [x] Allow or deny from the overview, the side panel and the app's notification
- [x] An agent is told before it changes a file that another worktree changed, too
- [x] Tests an agent has to pass before it is done
- [x] Tried with the real Claude Code and Codex against a local stand-in for their models

Open: Kiro and Copilot with the real programs; everything of the above on Windows.

## 0.11.0: several agents, side by side (2026-12-27) ✅
- [x] The app's worktrees in the side panel; one size for files, code and terminals
- [x] Arranging panes, starting several agents at once, dragging whole panes
- [x] The agents' own voice modes as buttons: dictation, and a voice chat (for Claude Code made of its dictation)
- [x] The terminal as a pane like the others
- [x] Search in a tab of its own, beside the popup
- [x] Three modes of the app to choose from: Simple, Shelf and Agents
- [x] Several agents on one task in one worktree: a pane for each, their result with who changed what,
  writing to all of them, and a warning before two change the same file
- [x] Sessions: several worktrees in one window, each with its files, panes and agents
- [x] Problem reports from both versions, also after a crash
- [x] Releases from an own server, signed, and only with a licence once that is switched on
- [x] Icons with a second tone, a new app icon
- [x] Fixed: in a folder one does not trust, Hefest read the git status again and again without end
- [x] The app's code in layers, with a test that keeps them apart

Open: the server is not set up yet; the Mac's build at Codemagic; the voice modes with real accounts and a microphone; Windows.

## 0.12.0: three parts, a tour and themes (2026-12-27) ✅
- [x] A tour of fifteen features on the app's welcome screen, with ticks for what was used
- [x] Thirteen themes for both versions, and a list in the app that shows each one before it is chosen
- [x] The agents' answers in the result as the Markdown they are
- [x] The repository in three parts: `shared/`, `tui/` and `desktop/`; the terminal version's state is no
  longer in the core, and what both versions did alike is there once
- [x] Fixed: on a narrow card of the shelf, the number of agents pushed its menu out of sight
- [x] Fixed: the hints on the shelf were cut off in a window of common size

## 0.13.0: specs, several at once, and tasks one can edit (2026-12-27) ✅
- [x] Specs in the app: one page written by an agent, its questions answered with a click, comments on marked words,
  and afterwards what each point's test says and which changes were made for it
- [x] Several specs at the same time: a tab with its state and an agent for each, tests one after the other, accepting
  only what belongs to one, and a worktree of its own for those that need it
- [x] A task's title and description can be changed in both versions, for a project's own and for the five trackers;
  its comments are no longer shown
- [x] Fixed: files with an unknown ending had no icon in the app

Open: specs have been tried with a stand-in agent, not yet with the real ones; changing a task has been tried
against servers that answer as the trackers' documentation says, not against real accounts.

## 0.14.0: repositories side by side, and room for the whole crew (2026-12-27) ✅
- [x] The app's modes have names that say how one works: Solo, Parallel and Crew (before: Simple, Shelf, Agents).
  Settings with the old names still work
- [x] Several repositories are there together, with nothing to switch: a folder one opens comes to the open ones in
  every mode, source control lists all repositories below each other, and the agents' result is about all of them
- [x] A session is a worktree, never a folder. With several repositories open one chooses which of them get one
- [x] The search icon opens a search in a pane; a card lists up to ten agents; Arrange takes the terminal, too;
      the result stays beside any number of agents
- [x] Search looks in all open folders or in those one chooses, and lists what it found folder by folder
- [x] Agents have colors whatever `NO_COLOR` and `FORCE_COLOR` say (reported from Windows; not yet seen there)

## 0.14.1: a larger icon on Windows, and larger text (2026-12-28) ✅
- [x] The app's icon on Windows fills its square, as those of other apps do: it was a fifth smaller, with the margin
  that only macOS wants. It is drawn for displays at 125, 150 and 200 % too
- [x] The app's text is larger from the start, on every system: 14 for menus, tabs, panels and files, 16 for code and
  terminals. Sizes already in a `config.yaml` stay

## 0.14.2: the file tree follows (2026-12-28) ✅
- [x] A file that is opened by a search, a command, a link or a jump is shown in the file tree, in the app and in the
  terminal: its folders open, and the tree scrolls to it. So is one whose tab comes to the front. Folders one closes
  after that stay closed

## 0.14.3: uninstalling (2026-12-28) ✅
- [x] "Uninstall Hefest…" in the app, beside "Check for updates", and `hefest uninstall`: it lists what goes, asks about
  unsaved work, ends the agents, and keeps settings and data unless one says otherwise. Projects, worktrees and the
  global brain always stay
- [x] The sliders at the bottom left open a menu of what is about Hefest itself: on Windows, which has no menu bar, that
  was only in the list of commands
- [x] Fixed: a session's card could show a button cut in half. One without room is in the card's menu now, which has
  "Got it" and "Hide pane", too

Open: the helper that deletes the rest after the app has ended has not been seen at work in an installed Hefest.

## 0.15.0: an editor that knows the project (2026-12-29) ✅
- [x] From a page to what it uses: tags, inputs, outputs, pipes, names in expressions, CSS classes and paths lead to
  their definition in HTML, Angular, Vue and JSX, without a language server. A look at a definition in place
  (`alt+F12`), a component's template and back (`ctrl+F12`), and in the app names are underlined while `⌘` is held
- [x] Angular up to version 22: colors for `@if`, `@for`, `@defer`, `@let` and expressions, and the language server is
  asked for in the project's own version
- [x] Who changed the cursor's line stands beside it, with the message and the change on demand (`editor.blame`)
- [x] Search in a file has fields of its own in the app, a click in the text gives it the keys, and `F3` goes on
- [x] The other places of a double-clicked word are marked; the search popup has the editor's size and colors
- [x] Long lines scroll sideways in the editor and in diffs, in the app with a bar
- [x] Projects are set up for their language server, in trusted folders: build settings from Xcode, CMake and Meson,
  an offer to install missing packages, and no errors that only come from that. "Restart the language servers"

Open: setting up projects has not been tried with the real tools of Dart, PHP, Kotlin, Elixir, Haskell and
Microsoft's C# server.

## 0.16.0: lighter and tidier (2026-12-29) ✅
Tried with the Linux kernel (98,000 files, four worktrees, eight agents that write files all the time) and with
Kubernetes (144,000 commits, four worktrees), on an M3 Pro:

| | before | now |
|---|---|---|
| Four sessions, eight agents | 8 to 9 cores | half a core |
| Crew, three agents in one folder | 1.4 cores | 0.4 of a core |
| Terminal version, two agents | 0.7 of a core, 336 MB | 0.3 of a core, 207 MB |
| Longest wait while typing a file's name | 113 ms | 38 ms |

- [x] Only changed files are looked at, looks rest between them, and the watcher keeps no list of all files
- [x] The history leaves room for the messages in a repository with very many branches at once
- [x] Something else asked for by a shortcut puts an open search or help away
- [x] Fewer things on the screen: one lit icon on the left, no second button for the commands, menus in groups,
  short notices in the status bar, no tips over what was just clicked, no words twice on cards and in the result
- [x] "1 needs you, 2 done" instead of "3 need you"; commands are found by other names, too ("blame", "log")
- [x] A tracker that cannot be reached says so in plain words

Open: a full look at a repository as large as Linux still takes most of a second on every core.

## 0.17.0: straight to the point (2026-12-29) ✅
- [x] Go to definition never opens a search. It knows variables, parameters, fields and properties without a language
  server, by scope, and asks server and files at the same time: a certain answer goes ahead after a blink instead of
  after up to five seconds
- [x] Two modes instead of three: Crew is gone, `layout: crew` means Parallel. Specs, writing to all agents at once and the
  pane with their result are gone, too
- [x] Agents use Hefest themselves: they open files, changes, searches and panels, arrange the panes, and begin sessions and
  other agents, whose tasks wait for you to send them. As tools for Claude Code, Copilot and Codex, as `hefest do` for others
- [x] Copilot gets the brain, too
- [x] A new welcome screen in both versions: one sentence about what goes on here, a few ways to start, and one tip
- [x] Parallel has the button that starts an agent in its title bar, as Solo does

## 0.18.0: changes and conflicts (2026-12-31) ✅
- [x] The list of changes says what goes into the commit: clear sections, "Stage all" and "Unstage all" in words, discard, `+` and `−`
  always in sight, the lines each file adds and removes, and a commit button that names how many files go in
- [x] Conflicts side by side, under the branches' names, with what each side changed: take one, both, or write it by hand;
  take a choice back; see how it was before. Files that one side deleted, and files that are not text, too. Decisions are kept
  until they are written, and a resolved file can have its conflicts back
- [x] A merge, rebase, cherry-pick or revert is finished, continued or stopped in Hefest. An agent can be asked to resolve it
- [x] Nothing with conflict markers is committed: neither "commit all" nor "stage all" takes a file in conflict
- [x] Text is as large as in Visual Studio Code by default, and "View: Default text sizes" goes back to that

## 0.19.0: what is missing, one click away (2027-01-02) ✅
- [x] A missing language server is offered in a box at the bottom right, with a button that installs it in a terminal; it starts
  by itself once it is there. "Don't ask again" is kept
- [x] The explorer shows or hides hidden files and folders, and what git ignores

## 0.20.0: pages as they look (2027-01-02) ✅
- [x] HTML has a preview: in the app as in a browser, following what you type; in the terminal as text. A
  folder that is not trusted runs no scripts
- [x] YAML is coloured by what things are: keys, text, numbers, dates, references, and `${{ … }}` in it
- [x] In many languages a call, a keyword or a number is no longer coloured as something more general

## M8: Polish
- [x] LSP client: diagnostics, go-to-definition, hover; in C#, definitions in .NET itself and in
  packages open as source
- Full keymap customization UI
- [x] Releases from a tag (`.github/workflows/release.yml`): static Linux (x86_64, arm64),
  macOS (arm64, x86_64), Windows x64 archives with checksums; `install.sh` / `install.ps1`
  one-liners (see `docs/RELEASING.md`)
- Later: Homebrew tap, winget, Scoop, signed binaries
- Performance pass against every budget on all three OSes

## Open decisions
1. ~~**VT engine**~~: decided in M3: `alacritty_terminal` (complete: vi mode, selection and
   regex search come with it; fast enough, see the M3 budget).
2. ~~**Vector index**~~: decided in M7: brute force in memory; the 10k-note benchmark is
   well inside the budget. Revisit past ~100k notes.
3. ~~**Workflow file format**~~: decided in M6: TOML (workflows were later removed; the
   config is YAML since the Hefest rename).
