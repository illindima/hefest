//! The welcome screen: what goes on here in a sentence, what one starts with, and what one can go
//! on with. Short, to be read at a glance; the palette and help have everything else.
//!
//! Arrows or `j`/`k` choose, `enter` runs, a number opens a recent folder, a click runs the row.

use std::path::PathBuf;

use hefest_core::config::AwakeWhen;
use hefest_core::model::agent::{self, ago, place};
use hefest_core::model::glance::{About, Glance};
use hefest_core::{Key, KeyCode, Mouse, MouseButton, MouseKind, PaneKind};
use hefest_tui_state::{Action, AppState, COMMANDS};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::pane::{Pane, PaneOutcome, RenderCtx};
use crate::theme::Theme;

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

/// A row that runs something.
#[derive(Debug, Clone)]
struct Entry {
    label: String,
    /// The key that does the same from anywhere.
    key: String,
    /// The folder, and when.
    detail: String,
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
            help,
            action,
        }
    }
}

/// So many conversations and folders one can go on with.
const PAST: usize = 3;
const RECENT: usize = 4;

/// The few things one starts with.
fn start(state: &AppState) -> Vec<Entry> {
    let row = |id, label, help| Entry::command(state, id, label, help);
    let mut out = Vec::new();
    if let Some(version) = &state.new_release {
        let mut update = row(
            "hefest.update",
            "Update Hefest",
            "Runs `hefest update` in a terminal; restart Hefest afterwards.",
        );
        update.detail = format!("{version} is out");
        out.push(update);
    }
    out.push(row(
        "agent.new",
        "New Claude Code agent",
        "Claude Code in a pane beside this one, with its live status on its tab.",
    ));
    if !state.agents.is_empty() || !state.background.is_empty() {
        out.push(row(
            "agents.open",
            "Agents",
            "Every agent, what it is doing, and which one needs you.",
        ));
    }
    out.extend([
        row(
            "worktrees.open",
            "Worktrees",
            "Each branch in a folder of its own: what changed, and who works there.",
        ),
        row("file.find", "Open a file", "Type a part of its name."),
        row(
            "search.project",
            "Find in files",
            "Text or a regular expression, in every file.",
        ),
        row("terminal.new", "Terminal", "A shell in a pane."),
        row(
            "palette.open",
            "Every command",
            "Every command by name, with its key.",
        ),
    ]);
    out
}

/// The next thing worth having here, until all of it is there.
fn tip(state: &AppState) -> Option<Entry> {
    let folder = state.folder.as_ref()?;
    let row = |id, label, help| Some(Entry::command(state, id, label, help));
    if !folder.brain {
        return row(
            "brain.create",
            "Create a brain",
            "Notes about this project that Claude Code reads and adds to.",
        );
    }
    if !folder.setup && state.config.setup.is_empty() {
        return row(
            "setup.create",
            "Write a setup",
            "The files, agents and terminals this folder opens with, in .hefest.yaml.",
        );
    }
    if state.config.awake.when != AwakeWhen::Agents {
        return row(
            "awake.agents",
            "Stay awake for agents",
            "Keeps the computer awake for as long as an agent works, and no longer.",
        );
    }
    None
}

/// Conversations, those of this folder first.
fn past(state: &AppState) -> Vec<Entry> {
    let here = state.folder.as_ref().map(|f| f.root.as_path());
    let mut all: Vec<_> = state.past.iter().filter(|p| !p.gone).collect();
    all.sort_by_key(|p| Some(p.folder.as_path()) != here);
    let time = super::agents::now();
    let each = all.into_iter().take(PAST).map(|p| Entry {
        label: p.title.clone(),
        key: String::new(),
        detail: format!("{}, {} ago", place(&p.folder), ago(p.last, time)),
        help: "Continues this conversation.",
        action: Action::OpenAgent(p.saved()),
    });
    each.collect()
}

/// Folders, opened by their number.
fn recent(state: &AppState) -> Vec<Entry> {
    let here = state.folder.as_ref().map(|f| &f.root);
    let others = state.recent.iter().filter(|p| Some(*p) != here);
    let each = others.take(RECENT).enumerate().map(|(i, p)| Entry {
        label: place(p),
        key: (i + 1).to_string(),
        detail: tilde(p),
        help: "Opens this folder as you left it.",
        action: Action::OpenWorkspace(p.clone()),
    });
    each.collect()
}

/// What goes on here, in a sentence. What matters stands out.
fn glance(state: &AppState, t: &Theme) -> Line<'static> {
    let Some(folder) = &state.folder else {
        return Line::styled("A terminal cockpit for coding agents.", t.text());
    };
    let (working, waiting, _) = agent::summary(state.agents.values());
    let behind = state.background.iter();
    let works = |b: &&agent::Background| b.status == Some(hefest_core::AgentStatus::Working);
    let said = Glance {
        project: &place(&folder.root),
        branch: state.git.as_ref().map(|g| g.branch.as_str()),
        changes: state.git.as_ref().map_or(0, |g| g.changes),
        working: working + behind.clone().filter(works).count(),
        waiting: waiting + behind.filter(|b| b.needs_you()).count(),
    }
    .say();
    let spans = said.into_iter().map(|(text, about)| {
        let style = match about {
            About::Nothing => t.dimmed(),
            About::Project | About::Branch | About::Changes => t.heading(),
            About::Working => Style::new().fg(t.info),
            About::Waiting => Style::new().fg(t.warn),
        };
        Span::styled(text, style)
    });
    Line::from(spans.collect::<Vec<_>>())
}

#[derive(Debug, Default)]
pub struct WelcomePane {
    /// As last drawn: what one starts with, what one can go on with, and the tip.
    entries: Vec<Entry>,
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

        // Each group with its title.
        let mut go_on = past(state);
        go_on.extend(recent(state));
        let groups = [
            ("", start(state)),
            ("Go on with", go_on),
            ("Worth a try", tip(state).into_iter().collect()),
        ];
        let titles: Vec<(usize, &str)> = groups
            .iter()
            .scan(0, |from, (title, all)| {
                let at = *from;
                *from += all.len();
                Some((at, *title, all.is_empty()))
            })
            .filter(|(_, title, empty)| !empty && !title.is_empty())
            .map(|(at, title, _)| (at, title))
            .collect();
        self.entries = groups.into_iter().flat_map(|g| g.1).collect();
        self.selected = self.selected.min(self.entries.len().saturating_sub(1));
        let list_rows = (self.entries.len() + 2 * titles.len()) as u16;

        // The logo: big where the list still has room below it, and then, in a wide pane, with a
        // drawing of a workspace beside it.
        let big_w = BIG_LOGO[0].chars().count() as u16;
        let big = g.unicode && area.width >= big_w + 2 && area.height >= list_rows + 13;
        let mut head: Vec<Line<'_>> = Vec::new();
        if big {
            // White-hot at the top, cooling to the accent.
            let heat = [t.fg, t.warn, t.modified, t.accent, t.accent, t.removed];
            let rows = BIG_LOGO.iter().zip(heat);
            head.extend(rows.map(|(l, c)| Line::styled(*l, Style::new().fg(c))));
        } else {
            let logo: &[&str] = if g.unicode { &LOGO } else { &LOGO_ASCII };
            let rows = logo.iter();
            head.extend(rows.map(|l| Line::styled(*l, Style::new().fg(t.accent))));
        }
        let logo_h = (head.len() as u16).min(area.height);
        Paragraph::new(head).render(area, buf);
        let said = Paragraph::new(glance(state, t)).wrap(Wrap { trim: true });
        let left_w = 64.min(area.width);
        let drawn = big && area.width >= left_w + 4 + SKETCH_W as u16;
        if drawn {
            let rows = SKETCH.iter().map(|row| {
                let each = row.iter();
                let spans = each.map(|(text, ink)| Span::styled(*text, ink_style(t, *ink)));
                Line::from(spans.collect::<Vec<_>>())
            });
            let place = Rect {
                x: area.x + left_w + 4,
                width: SKETCH_W as u16,
                ..area
            };
            Paragraph::new(rows.collect::<Vec<_>>()).render(place, buf);
        }
        let room = Rect {
            y: area.y + (logo_h + 1).min(area.height),
            height: area.height.saturating_sub(logo_h + 1).min(3),
            // It is read in one go: not wider than a page.
            width: if drawn { left_w } else { area.width.min(90) },
            ..area
        };
        let length = glance(state, t).width() as u16;
        let said_h = length.div_ceil(room.width.max(1)).clamp(1, 3);
        said.render(room, buf);
        let head_h = (logo_h + 1 + said_h + 1).min(area.height);

        // The bottom: what the selected row does, and how to choose.
        let footer_h = if area.height >= head_h + 12 { 2 } else { 0 };
        if footer_h > 0 {
            let help = self.entries.get(self.selected).map_or("", |e| e.help);
            let (arrows, sep) = if g.unicode {
                ("↑↓", "·")
            } else {
                ("up/down", "-")
            };
            let help_key = leader_key(state, "help.open");
            let lines = vec![
                Line::styled(help, t.text()),
                Line::styled(
                    format!("{arrows} choose {sep} enter run {sep} {help_key} every shortcut"),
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

        // One line per entry (None: a title or a gap).
        let widest = |of: fn(&Entry) -> &String, most: usize| {
            let all = self.entries.iter().map(|e| of(e).chars().count());
            all.max().unwrap_or(0).min(most)
        };
        let (lw, kw) = (widest(|e| &e.label, 40), widest(|e| &e.key, 20));
        let mut left: Vec<(Line<'static>, Option<usize>)> = Vec::new();
        let selected_style = Style::new().bg(t.selection_bg);
        for (i, e) in self.entries.iter().enumerate() {
            if let Some((_, title)) = titles.iter().find(|(at, _)| *at == i) {
                left.push((Line::raw(""), None));
                left.push((Line::styled(title.to_string(), t.heading()), None));
            }
            let chosen = ctx.focused && i == self.selected;
            let marker = match (chosen, g.unicode) {
                (true, true) => "▸ ",
                (true, false) => "> ",
                _ => "  ",
            };
            let label = crate::view::fit(&e.label, lw, g.ellipsis);
            let mut line = Line::from(vec![
                Span::styled(marker, Style::new().fg(t.accent)),
                Span::styled(format!("{label:<lw$}  "), t.text()),
                Span::styled(format!("{:<kw$}  ", e.key), t.key_hint()),
                Span::styled(e.detail.clone(), t.dimmed()),
            ]);
            if chosen {
                line = line.style(selected_style);
            }
            left.push((line, Some(i)));
        }

        // Scroll the list so the selected row shows.
        let sel_line = left
            .iter()
            .position(|(_, e)| *e == Some(self.selected))
            .unwrap_or(0);
        let skip = (sel_line + 1).saturating_sub(usize::from(body.height));
        self.rows.clear();
        for (row, (line, entry)) in left
            .into_iter()
            .skip(skip)
            .take(usize::from(body.height))
            .enumerate()
        {
            let rect = Rect {
                x: body.x,
                y: body.y + row as u16,
                width: body.width,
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
                let folder = self.entries.iter().position(|e| e.key == c.to_string());
                folder.map_or(PaneOutcome::Ignored, |i| self.run(i))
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
    fn rows_run_their_command() {
        let mut state = AppState::new(Config::default(), Keymap::defaults());
        let folder = |brain, setup| {
            Some(Folder {
                root: PathBuf::from("/w/here"),
                brain,
                setup,
            })
        };
        let named = |s: &AppState| tip(s).map(|e| e.label);
        assert_eq!(named(&state), None);
        // One thing worth a try after the other.
        state.folder = folder(false, false);
        assert_eq!(named(&state).as_deref(), Some("Create a brain"));
        state.folder = folder(true, false);
        assert_eq!(named(&state).as_deref(), Some("Write a setup"));
        state.folder = folder(true, true);
        assert_eq!(named(&state).as_deref(), Some("Stay awake for agents"));
        state.config.awake.when = AwakeWhen::Agents;
        assert_eq!(named(&state), None);

        state.recent = ["/w/here", "/w/a", "/w/b"].map(PathBuf::from).to_vec();
        let mut p = WelcomePane::new();
        p.entries = start(&state);
        p.entries.extend(recent(&state));
        // enter runs the first row: a new agent.
        assert!(matches!(
            p.handle_key(key(KeyCode::Enter)),
            PaneOutcome::Action(Action::NewAgent { .. })
        ));
        // Up from the top wraps to the last folder; 1 opens the first, which is not this one.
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
    fn conversations_of_this_folder_come_first() {
        let mut state = AppState::new(Config::default(), Keymap::defaults());
        state.folder = Some(Folder {
            root: PathBuf::from("/w/here"),
            brain: false,
            setup: false,
        });
        let one = |title: &str, folder: &str, gone| agent::Past {
            session: title.into(),
            program: "claude".into(),
            title: title.into(),
            first: String::new(),
            folder: folder.into(),
            gone,
            branch: None,
            last: 0,
        };
        state.past = vec![
            one("Gone", "/w/old", true),
            one("There", "/w/there", false),
            one("Here", "/w/here", false),
        ];
        let labels: Vec<_> = past(&state).into_iter().map(|e| e.label).collect();
        assert_eq!(labels, ["Here", "There"]);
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
