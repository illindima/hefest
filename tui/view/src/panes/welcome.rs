//! The welcome screen: a dashboard of the open folder, and a guide for the first steps.
//!
//! "Start" lists what to do next, each row with its key and live details (agents at work,
//! the branch and its changes, whether the folder has a brain or a setup); "Recent" lists
//! folders. Arrows or `j`/`k` choose, `enter` runs, `1`–`9` open a recent folder, a click
//! runs the row. Beside them, "First steps" ticks itself off as the folder gets set up.

use std::path::PathBuf;

use hefest_core::config::{AwakeWhen, ThemeName};
use hefest_core::model::agent;
use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_tui_state::{Action, AppState, COMMANDS};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::pane::{Pane, PaneOutcome, RenderCtx};
use crate::theme::{Glyphs, Theme};

const LOGO: [&str; 3] = [
    "╻ ╻┏━╸┏━╸┏━╸┏━╸╺┳╸",
    "┣━┫┣╸ ┣╸ ┣╸ ┗━┓ ┃ ",
    "╹ ╹┗━╸╹  ┗━╸╺━┛ ╹ ",
];

/// The big logo, for wide panes: white at the top, cooling to the accent like smoke.
const BIG_LOGO: [&str; 6] = [
    "██╗  ██╗███████╗███████╗███████╗███████╗████████╗",
    "██║  ██║██╔════╝██╔════╝██╔════╝██╔════╝╚══██╔══╝",
    "███████║█████╗  █████╗  █████╗  ███████╗   ██║   ",
    "██╔══██║██╔══╝  ██╔══╝  ██╔══╝  ╚════██║   ██║   ",
    "██║  ██║███████╗██║     ███████╗███████║   ██║   ",
    "╚═╝  ╚═╝╚══════╝╚═╝     ╚══════╝╚══════╝   ╚═╝   ",
];

/// Colors of the drawing of a workspace.
#[derive(Clone, Copy)]
enum Ink {
    Frame,
    Title,
    Text,
    Dim,
    Keyword,
    Function,
    Working,
    NeedsYou,
    Done,
    Prompt,
}

/// A workspace as Hefest shows one: code, a terminal, and three agents, each with its live
/// status. Rows of (text, ink); every row is `SKETCH_W` cells wide.
const SKETCH_W: usize = 41;
const SKETCH: &[&[(&str, Ink)]] = &[
    &[
        ("╭─ 1 ", Ink::Frame),
        ("main.rs", Ink::Title),
        (" ─────────┬─ 2 ", Ink::Frame),
        ("●", Ink::Working),
        (" claude 1 ──╮", Ink::Frame),
    ],
    &[
        ("│ ", Ink::Frame),
        ("fn ", Ink::Keyword),
        ("main", Ink::Function),
        ("() {", Ink::Text),
        ("         │ ", Ink::Frame),
        ("Edit db.rs", Ink::Dim),
        ("      │", Ink::Frame),
    ],
    &[
        ("│     ", Ink::Frame),
        ("serve", Ink::Function),
        ("(", Ink::Text),
        ("8080", Ink::Keyword),
        (");", Ink::Text),
        ("    │ ", Ink::Frame),
        ("Bash cargo test", Ink::Dim),
        (" │", Ink::Frame),
    ],
    &[
        ("│ ", Ink::Frame),
        ("}", Ink::Text),
        ("                   ├─ 3 ", Ink::Frame),
        ("⚑", Ink::NeedsYou),
        (" claude 2 ──┤", Ink::Frame),
    ],
    &[
        ("├─ 4 ", Ink::Frame),
        ("zsh", Ink::Title),
        (" ─────────────┤ ", Ink::Frame),
        ("needs you: Bash", Ink::NeedsYou),
        (" │", Ink::Frame),
    ],
    &[
        ("│ ", Ink::Frame),
        ("❯ ", Ink::Prompt),
        ("cargo run", Ink::Text),
        ("         ├─ 5 ", Ink::Frame),
        ("✓", Ink::Done),
        (" copilot ───┤", Ink::Frame),
    ],
    &[
        ("│ ", Ink::Frame),
        ("listening on :8080", Ink::Dim),
        ("  │ ", Ink::Frame),
        ("done · 2m", Ink::Done),
        ("       │", Ink::Frame),
    ],
    &[("╰─────────────────────┴─────────────────╯", Ink::Frame)],
];

const LOGO_ASCII: [&str; 1] = ["H E F E S T"];

/// The `ctrl+]` key of command `id` (empty if it has none). The welcome screen shows only
/// these: they work the same in every terminal and every pane, unlike `cmd` and
/// `ctrl+shift` keys, which depend on what the terminal reports.
fn leader_key(state: &AppState, id: &str) -> String {
    let leader = format!("{} ", hefest_tui_state::keymap::LEADER);
    state
        .keymap
        .bindings_for(id)
        .into_iter()
        .find(|k| k.starts_with(&leader))
        // `ctrl+] shift+f` reads as `ctrl+] F`, as in the leader box.
        .map(|k| match k.strip_prefix(&format!("{leader}shift+")) {
            Some(c) if c.chars().count() == 1 => format!("{leader}{}", c.to_uppercase()),
            _ => k,
        })
        .unwrap_or_default()
}

/// How a row's detail reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Dim,
    Good,
    Busy,
    Warn,
}

/// A row that runs something.
#[derive(Debug, Clone)]
struct Entry {
    label: String,
    /// The key that does the same from anywhere.
    key: String,
    /// Live detail: counts, the branch, a path.
    detail: String,
    tone: Tone,
    /// What it does, shown at the bottom while the row is selected.
    help: &'static str,
    action: Action,
}

impl Entry {
    /// A row for command `id`.
    fn command(state: &AppState, id: &str, label: &str, help: &'static str) -> Entry {
        let action = COMMANDS
            .iter()
            .find(|c| c.id == id)
            .map_or(Action::OpenPalette, |c| c.action.clone());
        Entry {
            label: label.to_string(),
            key: leader_key(state, id),
            detail: String::new(),
            tone: Tone::Dim,
            help,
            action,
        }
    }

    fn detail(mut self, text: impl Into<String>, tone: Tone) -> Entry {
        self.detail = text.into();
        self.tone = tone;
        self
    }
}

/// Rows that only a screen of this many lines has room for.
const ROOMY: u16 = 34;
const SET_ONCE: [&str; 3] = ["Tests for agents", "Stay awake", "Next theme"];

/// The "Start" rows, with what the state knows about each.
fn start(state: &AppState) -> Vec<Entry> {
    let folder = state.folder.clone().unwrap_or_default();
    let (working, waiting, done) = agent::summary(state.agents.values());
    let mut out = Vec::new();

    if let Some(version) = &state.new_release {
        out.push(
            Entry::command(
                state,
                "hefest.update",
                "Update Hefest",
                "Runs `hefest update` in a terminal; restart Hefest afterwards.",
            )
            .detail(format!("{version} is out"), Tone::Good),
        );
    }

    let agents = state.agents.len();
    out.push(
        Entry::command(
            state,
            "agent.new",
            "New Claude Code agent",
            "Claude Code in a pane beside this one, with its live status on its tab.",
        )
        .detail(
            match agents {
                0 => "start one beside your code".to_string(),
                1 => "1 running".to_string(),
                n => format!("{n} running"),
            },
            if agents == 0 { Tone::Dim } else { Tone::Busy },
        ),
    );
    let mut parts = Vec::new();
    let waiting = waiting + state.background.iter().filter(|b| b.needs_you()).count();
    if waiting > 0 {
        let need = if waiting == 1 { "needs" } else { "need" };
        parts.push(format!("{waiting} {need} you"));
    }
    if working > 0 {
        parts.push(format!("{working} working"));
    }
    if done > 0 {
        parts.push(format!("{done} done"));
    }
    if !state.background.is_empty() {
        parts.push(format!("{} in the background", state.background.len()));
    }
    let tone = if waiting > 0 {
        Tone::Warn
    } else if working > 0 {
        Tone::Busy
    } else if done > 0 {
        Tone::Good
    } else {
        Tone::Dim
    };
    out.push(
        Entry::command(
            state,
            "agents.open",
            "Agents overview",
            "Every agent, what it is doing, and which one needs you.",
        )
        .detail(
            if parts.is_empty() {
                "no agents yet".to_string()
            } else {
                parts.join(" · ")
            },
            tone,
        ),
    );
    out.push(
        Entry::command(
            state,
            "file.find",
            "Open a file",
            "Type part of a file name to open it.",
        )
        .detail("fuzzy search by name", Tone::Dim),
    );
    out.push(
        Entry::command(
            state,
            "search.project",
            "Find in files",
            "Searches the text of every file; results stream in as they are found.",
        )
        .detail("text or regex, in every file", Tone::Dim),
    );
    out.push(
        Entry::command(
            state,
            "filetree.toggle",
            "File explorer",
            "The folder's files beside your code.",
        )
        .detail("browse the folder", Tone::Dim),
    );
    if !state.past.is_empty() {
        let n = state.past.len();
        out.push(
            Entry::command(
                state,
                "agents.history",
                "Past conversations",
                "Search the conversations with agents, in all folders, and continue one.",
            )
            .detail(
                format!("{n} conversation{}", if n == 1 { "" } else { "s" }),
                Tone::Dim,
            ),
        );
    }
    let shell = state.config.terminal.shell.trim();
    out.push(
        Entry::command(
            state,
            "terminal.new",
            "Terminal",
            "A shell in a pane. ctrl+] twice sends ctrl+] to it.",
        )
        .detail(
            if shell.is_empty() {
                "your default shell".to_string()
            } else {
                shell.to_string()
            },
            Tone::Dim,
        ),
    );
    let (git, tone) = match &state.git {
        None => ("not a git repository".to_string(), Tone::Dim),
        Some(g) => {
            let mut s = g.branch.clone();
            if g.ahead > 0 {
                s.push_str(&format!(" ↑{}", g.ahead));
            }
            if g.behind > 0 {
                s.push_str(&format!(" ↓{}", g.behind));
            }
            if let Some(op) = &g.operation {
                s.push_str(&format!(" · {op}"));
            }
            let tone = if g.conflicts > 0 {
                s.push_str(&format!(" · {} conflicts", g.conflicts));
                Tone::Warn
            } else if g.changes > 0 {
                s.push_str(&format!(
                    " · {} change{}",
                    g.changes,
                    if g.changes == 1 { "" } else { "s" }
                ));
                Tone::Busy
            } else {
                s.push_str(" · clean");
                Tone::Good
            };
            (s, tone)
        }
    };
    out.push(
        Entry::command(
            state,
            "worktrees.open",
            "Worktrees",
            "Every worktree of your repositories: changes, commits, and who works there.",
        )
        .detail("each branch in a folder of its own", Tone::Dim),
    );
    out.push(
        Entry::command(
            state,
            "tasks.open",
            "Tasks",
            "What there is to do, in this project and in Jira, Azure DevOps, GitHub, GitLab or \
             Linear; hand one to an agent.",
        )
        .detail("w starts an agent on one", Tone::Dim),
    );
    out.push(
        Entry::command(
            state,
            "git.open",
            "Source control",
            "Stage, commit, branches and stashes; enter on a file shows its diff.",
        )
        .detail(git, tone),
    );
    out.push(if folder.brain {
        Entry::command(
            state,
            "brain.open",
            "Brain",
            "Search the notes; agents started here read them and add to them.",
        )
        .detail("this folder's notes + global", Tone::Good)
    } else {
        Entry::command(
            state,
            "brain.create",
            "Create a brain",
            "Creates .hefest/brain/ and tells Claude Code about it (.mcp.json, CLAUDE.md).",
        )
        .detail("notes Claude Code reads and adds to", Tone::Dim)
    });
    out.push(if folder.setup || !state.config.setup.is_empty() {
        let from = if folder.setup {
            ".hefest.yaml"
        } else {
            "from config.yaml"
        };
        Entry::command(
            state,
            "setup.open",
            "Open the setup",
            "Replaces the open tabs with the ones the setup describes.",
        )
        .detail(from, Tone::Good)
    } else {
        Entry::command(
            state,
            "setup.create",
            "Write a setup",
            "Writes a starter .hefest.yaml (files, Claude Code, a terminal) and opens it.",
        )
        .detail("the tabs this folder opens with", Tone::Dim)
    });
    out.push(
        Entry::command(
            state,
            "agent.tests",
            "Tests for agents",
            "An agent is only done when they pass; if they fail, it goes on working.",
        )
        .detail("what has to pass before one is done", Tone::Dim),
    );
    let on = state.config.awake.when == AwakeWhen::Agents;
    out.push(
        Entry::command(
            state,
            "awake.agents",
            "Stay awake",
            "Keeps the computer awake for as long as an agent works, and no longer.",
        )
        .detail(
            if on {
                "while an agent works"
            } else {
                "turn it on for long work"
            },
            if on { Tone::Good } else { Tone::Dim },
        ),
    );
    let theme = state.config.ui.theme;
    let next = ThemeName::ALL.iter().cycle().skip_while(|t| **t != theme);
    let next = next.copied().nth(1).unwrap_or_default();
    let mut themes = Entry::command(
        state,
        "",
        "Next theme",
        "Shows it at once and keeps it. In the command list, type “theme” to see them all.",
    )
    .detail(format!("now {}", theme.title()), Tone::Dim);
    themes.action = Action::SetTheme(next);
    out.push(themes);
    out.push(
        Entry::command(
            state,
            "workspace.open",
            "Open folder…",
            "Opens another folder; this one's layout is saved.",
        )
        .detail("or pick a recent one below", Tone::Dim),
    );
    out.push(
        Entry::command(
            state,
            "git.clone",
            "Clone a repository…",
            "Clones a repository by URL into a folder you choose.",
        )
        .detail("by URL", Tone::Dim),
    );
    out.push(
        Entry::command(
            state,
            "palette.open",
            "Every command",
            "Every command by name, with its key.",
        )
        .detail("type to search", Tone::Dim),
    );
    out
}

/// The "Recent" rows: up to nine folders, opened by their number.
fn recent(state: &AppState) -> Vec<Entry> {
    state
        .recent
        .iter()
        .take(9)
        .enumerate()
        .map(|(i, p)| Entry {
            label: p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            key: (i + 1).to_string(),
            detail: tilde(p),
            tone: Tone::Dim,
            help: "Opens this folder as you left it.",
            action: Action::OpenWorkspace(p.clone()),
        })
        .collect()
}

/// The guide: steps that tick themselves off, then the leader keys.
fn guide(state: &AppState, t: &Theme, g: &Glyphs) -> Vec<Line<'static>> {
    let folder = state.folder.clone().unwrap_or_default();
    let steps = [
        ("Open a folder", "workspace.open", !state.recent.is_empty()),
        ("Start an agent", "agent.new", !state.agents.is_empty()),
        ("Create a brain", "brain.create", folder.brain),
        (
            "Write a setup",
            "setup.create",
            folder.setup || !state.config.setup.is_empty(),
        ),
    ];
    let done = steps.iter().filter(|s| s.2).count();
    let mut out = vec![Line::from(vec![
        Span::styled("First steps", t.heading()),
        Span::styled(format!("  {done}/{}", steps.len()), t.dimmed()),
    ])];
    let (yes, no) = if g.unicode {
        ("✓", "○")
    } else {
        ("[x]", "[ ]")
    };
    for (label, id, ok) in steps {
        let key = leader_key(state, id);
        out.push(Line::from(vec![
            Span::styled(
                format!("  {} ", if ok { yes } else { no }),
                Style::new().fg(if ok { t.added } else { t.dim }),
            ),
            Span::styled(
                format!("{label:<16}"),
                if ok { t.dimmed() } else { t.text() },
            ),
            Span::styled(if ok { String::new() } else { key }, t.key_hint()),
        ]));
    }

    // The leader keys: the ones worth learning first.
    let leader = format!("{} ", hefest_tui_state::keymap::LEADER);
    let after = |id: &str| -> Option<String> {
        state
            .keymap
            .bindings_for(id)
            .iter()
            .find_map(|k| k.strip_prefix(&leader).map(str::to_string))
    };
    let items: Vec<(String, &str)> = [
        ("pane.focus_1", "go to pane N"),
        ("pane.focus_right", "move focus"),
        ("pane.split_right", "split that way"),
        ("pane.move", "move pane (arrows)"),
        ("pane.zoom", "zoom"),
        ("pane.close", "close pane"),
        ("help.open", "every shortcut"),
    ]
    .into_iter()
    .filter_map(|(id, text)| {
        let k = after(id)?;
        let k = match id {
            "pane.focus_1" => format!("{k}…9"),
            "pane.split_right" if g.unicode => k.replace("shift+right", "⇧ arrows"),
            "pane.split_right" | "pane.focus_right" => k.replace("right", "arrows"),
            _ => k,
        };
        Some((k, text))
    })
    .collect();
    if !items.is_empty() {
        let w = items
            .iter()
            .map(|(k, _)| k.chars().count())
            .max()
            .unwrap_or(0);
        out.push(Line::raw(""));
        out.push(Line::styled(
            format!("Panes: {}, then", hefest_tui_state::keymap::LEADER),
            t.heading(),
        ));
        out.extend(items.into_iter().map(|(k, text)| {
            Line::from(vec![
                Span::styled(format!("  {k:<w$}  "), t.key_hint()),
                Span::styled(text, t.text()),
            ])
        }));
    }
    out
}

#[derive(Debug, Default)]
pub struct WelcomePane {
    /// "Start" then "Recent", as last drawn.
    entries: Vec<Entry>,
    /// Where "Recent" starts in `entries`.
    recent_from: usize,
    selected: usize,
    /// Each drawn row and its entry, for clicks.
    rows: Vec<(Rect, usize)>,
}

impl WelcomePane {
    pub fn new() -> Self {
        Self::default()
    }

    fn run(&mut self, i: usize) -> PaneOutcome {
        match self.entries.get(i) {
            Some(e) => {
                self.selected = i;
                PaneOutcome::Action(e.action.clone())
            }
            None => PaneOutcome::Ignored,
        }
    }

    fn step(&mut self, by: isize) -> PaneOutcome {
        let n = self.entries.len();
        if n == 0 {
            return PaneOutcome::Ignored;
        }
        self.selected = (self.selected as isize + by).rem_euclid(n as isize) as usize;
        PaneOutcome::Consumed
    }
}

/// `~/x` for paths under the home folder.
pub(super) fn tilde(path: &std::path::Path) -> String {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match home.map(PathBuf::from) {
        Some(h) if path.starts_with(&h) && h.as_os_str().len() > 1 => {
            let rest = path
                .strip_prefix(&h)
                .map(|r| r.display().to_string())
                .unwrap_or_default();
            format!("~{}{rest}", std::path::MAIN_SEPARATOR)
        }
        _ => path.display().to_string(),
    }
}

fn ink_style(t: &crate::theme::Theme, ink: Ink) -> Style {
    let c = match ink {
        Ink::Frame => t.border,
        Ink::Title | Ink::Text => t.fg,
        Ink::Dim => t.dim,
        Ink::Keyword => t.syntax.keyword,
        Ink::Function => t.syntax.function,
        Ink::Working => t.info,
        Ink::NeedsYou => t.warn,
        Ink::Done => t.added,
        Ink::Prompt => t.accent,
    };
    Style::new().fg(c)
}

impl Pane for WelcomePane {
    fn kind(&self) -> PaneKind {
        PaneKind::Welcome
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        let g = ctx.glyphs;
        let state = ctx.state;
        let area = Rect {
            x: area.x + 1,
            width: area.width.saturating_sub(1),
            ..area
        };

        // The rows that run something.
        let mut start = start(state);
        // On a small screen the recent folders matter more than what one sets once.
        if area.height < ROOMY {
            start.retain(|e| !SET_ONCE.contains(&e.label.as_str()));
        }
        self.recent_from = start.len();
        self.entries = start;
        self.entries.extend(recent(state));
        self.selected = self.selected.min(self.entries.len().saturating_sub(1));
        // Rows the list needs: titles, entries, the footer.
        let recent_rows = if self.entries.len() > self.recent_from {
            2
        } else {
            0
        };
        let list_rows = (1 + self.entries.len() + recent_rows + 3) as u16;

        // Header. Wide: the big logo and tagline beside a drawing of a workspace.
        // Narrower: the big logo alone, then the small one with the tagline beside it.
        let mut head: Vec<Line<'_>> = Vec::new();
        let tagline = [
            Line::styled(
                "A terminal cockpit for coding agents: code, git, shells, and many",
                t.text(),
            ),
            Line::styled(
                "Claude Code / Copilot agents side by side, with live status and alerts.",
                t.text(),
            ),
            Line::styled(
                format!(
                    "v{} {} {} for every shortcut {} {} for every command",
                    env!("CARGO_PKG_VERSION"),
                    g.dot,
                    leader_key(state, "help.open"),
                    g.dot,
                    leader_key(state, "palette.open"),
                ),
                t.dimmed(),
            ),
        ];
        let big_w = BIG_LOGO[0].chars().count() as u16;
        // The big header needs room below it for the keys.
        let big = g.unicode && area.width >= big_w + 2 && area.height >= list_rows + 11;
        let sketch = big && area.width >= big_w.max(73) + 4 + SKETCH_W as u16;
        if big {
            // White-hot at the top, cooling to the accent.
            let heat = [t.fg, t.warn, t.modified, t.accent, t.accent, t.removed];
            let logo_lines: Vec<Line<'_>> = BIG_LOGO
                .iter()
                .zip(heat)
                .map(|(l, c)| Line::styled(*l, Style::new().fg(c)))
                .collect();
            let mut left = logo_lines;
            left.push(Line::raw(""));
            left.extend(tagline.iter().cloned());
            if sketch {
                let lw = big_w.max(73) + 4;
                let mut sketch_lines: Vec<Line<'_>> = SKETCH
                    .iter()
                    .map(|row| {
                        Line::from(
                            row.iter()
                                .map(|(text, ink)| Span::styled(*text, ink_style(t, *ink)))
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect();
                sketch_lines.push(Line::styled(
                    format!("{:^SKETCH_W$}", "every agent's status at a glance"),
                    t.dimmed(),
                ));
                let rows = left.len().max(sketch_lines.len());
                for r in 0..rows {
                    let l = left.get(r).cloned().unwrap_or_default();
                    let pad = usize::from(lw).saturating_sub(l.width());
                    let mut spans = l.spans;
                    spans.push(Span::raw(" ".repeat(pad)));
                    if let Some(sk) = sketch_lines.get(r) {
                        spans.extend(sk.spans.iter().cloned());
                    }
                    head.push(Line::from(spans));
                }
            } else {
                head = left;
            }
        } else {
            // Compact: the small logo with a short tagline beside it (or under it).
            let logo: &[&str] = if g.unicode { &LOGO } else { &LOGO_ASCII };
            let short = [
                Line::styled("A terminal cockpit for coding agents", t.text()),
                Line::styled(
                    format!(
                        "v{} {} {} every shortcut",
                        env!("CARGO_PKG_VERSION"),
                        g.dot,
                        leader_key(state, "help.open")
                    ),
                    t.dimmed(),
                ),
            ];
            let logo_w = logo.iter().map(|l| l.chars().count()).max().unwrap_or(0);
            if usize::from(area.width) >= logo_w + 3 + 40 {
                for i in 0..logo.len().max(short.len()) {
                    let l = logo.get(i).copied().unwrap_or("");
                    let mut spans = vec![Span::styled(
                        format!("{l:<logo_w$}   "),
                        Style::new().fg(t.accent),
                    )];
                    if let Some(tl) = short.get(i) {
                        spans.extend(tl.spans.iter().cloned());
                    }
                    head.push(Line::from(spans));
                }
            } else {
                head.extend(
                    logo.iter()
                        .map(|l| Line::styled(*l, Style::new().fg(t.accent))),
                );
                head.extend(short);
            }
        }
        head.push(Line::raw(""));
        let head_h = (head.len() as u16).min(area.height);
        Paragraph::new(head).render(area, buf);

        // The bottom: what the selected row does, and how to choose.
        let footer_h = if area.height >= head_h + 14 { 2 } else { 0 };
        if footer_h > 0 {
            let help = self.entries.get(self.selected).map_or("", |e| e.help);
            let (arrows, sep) = if g.unicode {
                ("↑↓", "·")
            } else {
                ("up/down", "-")
            };
            let lines = vec![
                Line::styled(help.to_string(), t.text()),
                Line::styled(
                    format!(
                        "{arrows} choose {sep} enter run {sep} 1-9 a recent folder {sep} {} every command",
                        leader_key(state, "palette.open")
                    ),
                    t.dimmed(),
                ),
            ];
            Paragraph::new(lines).render(
                Rect {
                    y: area.y + area.height - footer_h,
                    height: footer_h,
                    ..area
                },
                buf,
            );
        }
        let body = Rect {
            y: area.y + head_h,
            height: area
                .height
                .saturating_sub(head_h + footer_h + u16::from(footer_h > 0)),
            ..area
        };

        // Left: "Start" and "Recent", one line per entry (None: a title or a gap).
        let lw = self
            .entries
            .iter()
            .map(|e| e.label.chars().count())
            .max()
            .unwrap_or(0);
        let kw = self
            .entries
            .iter()
            .map(|e| e.key.chars().count())
            .max()
            .unwrap_or(0);
        let mut left: Vec<(Line<'static>, Option<usize>)> = Vec::new();
        let title = match &state.folder {
            Some(f) => Line::from(vec![
                Span::styled("Start", t.heading()),
                Span::styled(
                    format!(
                        "  {}  {}",
                        f.root
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                        tilde(&f.root)
                    ),
                    t.dimmed(),
                ),
            ]),
            None => Line::styled("Start", t.heading()),
        };
        left.push((title, None));
        let selected_style = Style::new().bg(t.selection_bg);
        for (i, e) in self.entries.iter().enumerate() {
            if i == self.recent_from {
                left.push((Line::raw(""), None));
                left.push((Line::styled("Recent", t.heading()), None));
            }
            let chosen = ctx.focused && i == self.selected;
            let marker = match (chosen, g.unicode) {
                (true, true) => "▸ ",
                (true, false) => "> ",
                _ => "  ",
            };
            let tone = match e.tone {
                Tone::Dim => t.dimmed(),
                Tone::Good => Style::new().fg(t.added),
                Tone::Busy => Style::new().fg(t.info),
                Tone::Warn => Style::new().fg(t.warn),
            };
            let mut line = Line::from(vec![
                Span::styled(marker, Style::new().fg(t.accent)),
                Span::styled(format!("{:<lw$}  ", e.label), t.text()),
                Span::styled(format!("{:<kw$}  ", e.key), t.key_hint()),
                Span::styled(e.detail.clone(), tone),
            ]);
            if chosen {
                line = line.style(selected_style);
            }
            left.push((line, Some(i)));
        }

        // Right: the guide, beside the list when it fits, else under it when there is room.
        let guide = guide(state, t, g);
        let width = |lines: &[Line<'_>]| lines.iter().map(Line::width).max().unwrap_or(0) as u16;
        let left_w = left.iter().map(|(l, _)| l.width()).max().unwrap_or(0) as u16;
        let gap = 4;
        let beside = body.width >= left_w + gap + width(&guide);
        if !beside && left.len() + 1 + guide.len() <= usize::from(body.height) {
            left.push((Line::raw(""), None));
            left.extend(guide.iter().cloned().map(|l| (l, None)));
        } else if beside {
            Paragraph::new(guide).render(
                Rect {
                    x: body.x + left_w + gap,
                    width: body.width - left_w - gap,
                    ..body
                },
                buf,
            );
        }

        // Scroll the list so the selected row shows.
        let sel_line = left
            .iter()
            .position(|(_, e)| *e == Some(self.selected))
            .unwrap_or(0);
        let skip = (sel_line + 1).saturating_sub(usize::from(body.height));
        self.rows.clear();
        let list_w = if beside { left_w } else { body.width };
        for (row, (line, entry)) in left
            .into_iter()
            .skip(skip)
            .take(usize::from(body.height))
            .enumerate()
        {
            let rect = Rect {
                x: body.x,
                y: body.y + row as u16,
                width: list_w,
                height: 1,
            };
            if let Some(i) = entry {
                self.rows.push((rect, i));
                if ctx.focused && i == self.selected {
                    buf.set_style(rect, selected_style);
                }
            }
            line.render(rect, buf);
        }
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if key.mods.ctrl || key.mods.alt || key.mods.cmd {
            return PaneOutcome::Ignored;
        }
        match key.code {
            KeyCode::Char(c @ '1'..='9') => {
                let i = self.recent_from + (c as usize - '1' as usize);
                if i < self.entries.len() {
                    self.run(i)
                } else {
                    PaneOutcome::Ignored
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::Home => self.step(-(self.selected as isize)),
            KeyCode::End => self.step(self.entries.len() as isize - 1 - self.selected as isize),
            KeyCode::Enter | KeyCode::Char(' ') => self.run(self.selected),
            _ => PaneOutcome::Ignored,
        }
    }

    fn handle_mouse(&mut self, mouse: Mouse, _clicks: u8) -> PaneOutcome {
        if mouse.kind != MouseKind::Down(MouseButton::Left) {
            return PaneOutcome::Ignored;
        }
        let hit = self
            .rows
            .iter()
            .find(|(r, _)| mouse.y == r.y && mouse.x >= r.x && mouse.x < r.x + r.width);
        match hit {
            Some((_, i)) => {
                let i = *i;
                self.run(i)
            }
            None => PaneOutcome::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_core::Config;
    use hefest_tui_state::{Folder, Keymap};

    fn key(code: KeyCode) -> Key {
        Key::plain(code)
    }

    #[test]
    fn rows_follow_the_folder_and_run_their_command() {
        let mut state = AppState::new(Config::default(), Keymap::defaults());
        state.recent = vec![PathBuf::from("/w/a"), PathBuf::from("/w/b")];
        let labels =
            |s: &AppState| -> Vec<String> { start(s).into_iter().map(|e| e.label).collect() };
        assert!(labels(&state).contains(&"Create a brain".to_string()));
        assert!(labels(&state).contains(&"Write a setup".to_string()));
        state.folder = Some(Folder {
            root: PathBuf::from("/w/a"),
            brain: true,
            setup: true,
        });
        assert!(labels(&state).contains(&"Brain".to_string()));
        assert!(labels(&state).contains(&"Open the setup".to_string()));

        let mut p = WelcomePane::new();
        p.entries = start(&state);
        p.recent_from = p.entries.len();
        p.entries.extend(recent(&state));
        // enter runs the first row: a new agent.
        assert!(matches!(
            p.handle_key(key(KeyCode::Enter)),
            PaneOutcome::Action(Action::NewAgent { .. })
        ));
        // Up from the top wraps to the last recent folder; 1 opens the first.
        assert!(matches!(
            p.handle_key(key(KeyCode::Up)),
            PaneOutcome::Consumed
        ));
        assert!(
            matches!(p.handle_key(key(KeyCode::Enter)), PaneOutcome::Action(Action::OpenWorkspace(ref w)) if w.ends_with("b"))
        );
        assert!(
            matches!(p.handle_key(key(KeyCode::Char('1'))), PaneOutcome::Action(Action::OpenWorkspace(ref w)) if w.ends_with("a"))
        );
        assert!(matches!(
            p.handle_key(key(KeyCode::Char('9'))),
            PaneOutcome::Ignored
        ));
    }
    #[test]
    fn a_new_release_leads_the_list() {
        let mut state = AppState::new(Config::default(), Keymap::defaults());
        assert!(!start(&state).iter().any(|e| e.label == "Update Hefest"));
        state.new_release = Some("9.9.9".into());
        let first = start(&state).into_iter().next().unwrap();
        assert_eq!(first.label, "Update Hefest");
        assert!(first.detail.contains("9.9.9"));
        assert!(matches!(first.action, Action::UpdateHefest));
    }
}
