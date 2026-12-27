# Platform notes

Known differences between Windows, macOS and Linux, and how Hefest handles them.
Every entry says whether it is handled, degraded, or open.

## Locations
| | Windows | macOS / Linux |
|---|---|---|
| config | `%APPDATA%\hefest\config.yaml` | `$XDG_CONFIG_HOME/hefest` or `~/.config/hefest` |
| data (layouts per folder) | `%LOCALAPPDATA%\hefest\data` | `$XDG_DATA_HOME/hefest` or `~/.local/share/hefest` |
| logs | `%LOCALAPPDATA%\hefest\state\logs` | `$XDG_STATE_HOME/hefest/logs` or `~/.local/state/hefest/logs` |

macOS intentionally uses the XDG layout (the convention for terminal tools) rather than
`~/Library/Application Support`. `HEFEST_CONFIG_DIR`, `HEFEST_DATA_DIR` and
`HEFEST_STATE_DIR` override everything. Run `hefest --print-paths` to see what is in use.

## Input
- **Handled:** Windows reports key press *and* release; releases are dropped in
  `hefest-sys::input`, so each key acts once.
- **Handled:** AltGr on non-US Windows layouts arrives as ctrl+alt+char. Printable
  non-alphanumeric characters with both modifiers are treated as plain text.
- **Handled:** terminals disagree on shifted keys (`V`, `shift+V`, `shift+v`). Keys are
  normalized in `hefest_core::Key::new`.
- **Degraded:** some terminals reserve `ctrl+p` or `ctrl+w` (for example VS Code's
  integrated terminal). `F1` also opens the palette, and everything can be rebound in
  `keymap.bindings`.

- **Handled:** pane and agent keys use the leader `ctrl+]` (byte 0x1d), which every
  terminal sends the same way in every mode. Without the kitty protocol crossterm reads
  it as `ctrl+5`; `Key::new` turns that back into `ctrl+]`. No `cmd+]` twin is made on
  macOS: iTerm2 uses `cmd+[` / `cmd+]` for its own panes. (Option-based keys were dropped:
  with iTerm2's default "Normal" Option key, ⇧⌥1 types `⁄`, and ⇧⌥ arrows select words.)
  On non-US layouts where `]` needs AltGr, rebind the leader chords in `config.yaml`.
- **Handled:** the kitty keyboard protocol (disambiguation only) is turned on whenever the
  terminal has it, whatever the modifier: kitty, Ghostty, WezTerm, Alacritty and foot are
  known from the environment; any other terminal is asked (`CSI ? u` with a device
  attributes query, which every terminal answers at once; one that answers nothing delays
  startup by crossterm's 2 s timeout). `HEFEST_KITTY_KEYBOARD=1/0` skips the question. Until
  2026-12 it was only enabled with `cmd` as the modifier, so iTerm2 (and Linux terminals)
  ran without it and `ctrl+shift+<letter>` shortcuts misfired. It is popped on exit and on
  panic. The home page warns when the terminal reports keys ambiguously. `cmd+q/w/t/n/c/v/h/m` are never bound by default: macOS
  terminals act on them before Hefest sees them.
- **Degraded:** without the kitty protocol, `ctrl+shift+<letter>` arrives as
  `ctrl+<letter>`. Every such binding has a fallback (`ctrl+f` twice = project search).
- **Handled:** mouse events use crossterm's SGR mode on all three OSes (also Windows
  Terminal and conhost via the console API). Holding `shift` while dragging lets most
  terminals do their own text selection instead.

## Terminal features
- **Degraded:** bracketed paste, focus events and mouse capture are enabled when the
  terminal accepts them. Failures are logged at debug level and the feature is skipped.
- **Handled:** ASCII fallback on the Linux console (`TERM=linux`), `TERM=dumb`, or
  `HEFEST_ASCII=1`, or with `ui.icons = "ascii"`.
- **Handled:** 16-color theme when true color is not detected (`COLORTERM`,
  `WT_SESSION`, known `TERM_PROGRAM`s).

## Files [M1]
- **Handled:** line endings are kept as they are in the file (LF, CRLF or mixed); new lines
  use the file's dominant ending, and pasted text is converted to it. New files default to
  LF everywhere (`.gitattributes`-style normalization is git's job).
- **Handled:** paths in the index and in project search are `/`-separated on every OS and
  converted with `Path::join` when opened. The workspace root is canonicalized with
  `dunce`, so Windows paths never carry the `\\?\` prefix.
- **Handled:** saving writes a hidden temp file next to the target and renames it over the
  original (atomic on all three OSes; std uses `MoveFileExW(REPLACE_EXISTING)` on Windows).
  Unix permissions are copied. Symlinks are written through. If the rename fails (on Windows,
  another process holding the file open without `FILE_SHARE_DELETE`), the file is written in
  place instead.
- **Handled:** file watching uses FSEvents (macOS), ReadDirectoryChangesW (Windows) and
  inotify (Linux) through `notify`. When the OS drops events, the index is rescanned.
- **Degraded:** on Linux, a very large tree can exceed `fs.inotify.max_user_watches`; the
  watcher reports an error in the status bar and the index stops updating (restart after
  raising the limit). Network drives may not deliver events on any OS.
- **Handled:** clipboard via `arboard` (Win32, NSPasteboard, X11/Wayland). Headless Linux
  and SSH sessions fall back to an in-process clipboard; `HEFEST_CLIPBOARD=memory` forces it.
  OSC 52 (clipboard through the terminal, for SSH) is planned for M8.

## Git [M2]
- **Handled:** git is run as a child process with `CREATE_NO_WINDOW` on Windows, so no
  console window flashes. Credential helpers (Git Credential Manager on Windows, the
  macOS keychain helper, libsecret) work because git can use them without a terminal;
  anything that would prompt in the terminal fails fast instead (`GIT_TERMINAL_PROMPT=0`,
  SSH `BatchMode=yes` unless `GIT_SSH_COMMAND` or `core.sshCommand` is set).
- **Handled:** `core.autocrlf` repositories (common on Windows): diffs ignore the CR
  difference like `git diff`, and line-level discard restores CRLF.
- **Handled:** paths from git are `/`-separated and converted with `Path::join`; the repo
  work tree is canonicalized with `dunce`.
- **Degraded:** without git on `PATH` the status still shows (gix), but staging, commits,
  branches and network operations report "git is not installed".
- **Degraded:** when the repository root is above the opened folder, `.git` changes are not
  watched; the status refreshes on terminal focus and after Hefest's own operations.

## Terminals [M3]
- **Handled:** PTYs are ConPTY on Windows (10 1809+) and `openpty` elsewhere, through
  `portable-pty`. The ConPTY output pipe does not close when the shell exits, so the exit is
  detected by a separate thread waiting on the process, not by the reader's EOF.
- **Handled:** process trees. Unix: the shell leads its own process group (the PTY makes it
  a session leader); closing sends `SIGHUP` (then `SIGCONT`, for stopped jobs) to the group
  with `nix`. Windows: the shell is put in a Job Object with kill-on-close (`win32job`), so
  closing the pane, quitting or crashing ends it and everything it started.
- **Handled:** shells. Unix: `$SHELL`, then zsh, bash, fish, sh (login shells, so the
  profile runs). Windows: `pwsh`, `powershell -NoLogo`, `cmd` (`%ComSpec%`), Git Bash
  (`bash.exe` next to `git.exe`, `--login -i`), and one profile per WSL distribution (`wsl
  -l -q`, which prints UTF-16). `PATHEXT` is honoured when looking up programs.
- **Handled:** `TERM=xterm-256color`, `COLORTERM=truecolor` and `TERM_PROGRAM=hefest` are
  set for the program. The 16 ANSI colors are drawn as ANSI colors, so the outer terminal's
  palette applies; 256-color and true-color output pass through.
- **Handled:** colors in WSL. Variables do not cross into WSL unless `WSLENV` names them, so
  `COLORTERM/u` is added to it: without `COLORTERM`, programs there use 256 colors.
- **Handled:** `NO_COLOR` and `FORCE_COLOR=0` turn colors off in Claude Code. Agents are started
  without them (`Spawn::env` with an empty value takes a variable away). In plain terminals they are the
  user's to set, and are passed on. On
  Windows `portable-pty` takes variables from the registry over the program's own; for these
  two Hefest's own count, so clearing them before starting Hefest works.
- **Degraded:** without the kitty keyboard protocol the outer terminal cannot tell
  `ctrl+shift+x` from `ctrl+x`; Hefest keeps `ctrl+shift+…` for itself in both cases, so
  such keys never reach a terminal pane's program.
- **Degraded:** OSC 52 reads (programs asking for the clipboard) are refused; only writes
  (copy) are honoured.

## Agents [M4]
- **Handled:** agent CLIs are found with `which`, which honours `PATHEXT` on Windows, so the
  `.cmd` shims npm installs (`claude.cmd`, `copilot.cmd`) resolve. They run in terminal
  panes (ConPTY on Windows), in their own process trees like any terminal.
- **Handled:** the hook command in Hefest's Claude Code settings is the quoted absolute path
  of the running `hefest` (paths with spaces work); `hefest hook` only appends to a file and
  never prints, so it cannot disturb Claude Code on any OS.
- **Handled:** alerts use BEL and OSC 9, which terminals without notifications ignore;
  they are written only while Hefest owns the terminal.
- **Open:** Claude Code under WSL from a Windows Hefest (`wsl claude …`) is not tested: the
  hook command is a Windows path. Set `agents.claude` to a wrapper if needed.

## Layouts [M5]
- **Handled:** the database is SQLite compiled in (`rusqlite` `bundled`), so no system
  SQLite is needed; it lives in the data folder. WAL mode; one writer (the app).
- **Note:** `hefest-tui-store` builds C code, so like the tree-sitter grammars it is not
  cross-checked from one OS (it is checked natively on each).

## Second brain [M7]
- **Handled:** notes are plain Markdown; paths in `links` use `/` on every OS (Windows
  paths with `\` are normalized when matched). Front-matter is read with `\n` or
  `\r\n` line ends and a UTF-8 BOM.
- **Handled:** tantivy is built without its C-backed compression features, so
  `hefest-brain` stays pure Rust and is cross-checked for Windows and Linux.
- **Handled:** the global brain is `~/.hefest/brain` on every OS (the home folder from the
  OS, `%USERPROFILE%` on Windows); `HEFEST_BRAIN_DIR` moves it. The project brain's
  `.mcp.json` names `hefest` when that is the running binary on `PATH`, else its absolute
  path (which a teammate on another OS would need to change).
- **Handled:** `hefest mcp` uses stdin/stdout only (logs go to the log file), so it works
  as an MCP server from any client on any OS.
- **Open:** the `fastembed` feature uses ONNX Runtime, downloaded at build time for the
  target; it is compile-checked on macOS only. The model is downloaded on first use.

## The app with its own window
- **Handled:** on Windows, shortcuts are on `ctrl` where macOS has `cmd`, and the ones with
  `cmd+alt` and a letter are on `alt+shift`: `ctrl+alt` is what AltGr sends, which types letters
  on many layouts. Inside a terminal the shell keeps its `ctrl` keys; copy, paste and close are on
  `ctrl+shift` there. `desktop/src/base/platform.rs` holds the differences.
- **Handled:** the window draws its own title bar buttons on Windows, and Windows does what they
  say, snapping included.
- **Open:** on Windows each `hefest ui` starts another copy of the app, while macOS hands the
  folder to the one that runs. There is no Start menu entry; pin the running app instead.
- **Open:** Windows' SmartScreen may ask before the first start, as the app is not signed.

## Testing
- **Open:** the end-to-end PTY smoke test (`scripts/pty_smoke.py`, which also drives a
  terminal pane) and the `hefest-term` process tests run on macOS and Linux only; Windows
  needs a ConPTY harness in CI.
- **Note:** since M1, the tree-sitter grammars are C code, so cross-checking from one OS
  needs a C cross compiler for the target. CI builds and tests natively on all three OSes;
  locally, `cargo clippy --target <other-os>` works for `hefest-core`, `hefest-sys`,
  `hefest-fs`, `hefest-diff` and `hefest-git` (libraries; their benchmarks pull in a C
  dependency) without one.
