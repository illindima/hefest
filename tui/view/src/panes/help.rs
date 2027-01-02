use hefest_core::{Key, KeyCode, Mouse, MouseKind, PaneKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::pane::{Pane, PaneOutcome, RenderCtx, Request};

/// A row of the cheat sheet: commands whose first bindings are shown together, and a label.
type Row = (&'static [&'static str], &'static str);

/// Keymap sections, read from the live keymap so rebinding shows up here.
const SECTIONS: &[(&str, &[Row])] = &[
    (
        "Everywhere: the first letter of the action",
        &[
            (&["palette.open"], "Palette: every command, searchable"),
            (&["file.find"], "Open a file by name"),
            (
                &["filetree.toggle"],
                "Explorer: file tree (open, focus, close)",
            ),
            (
                &["search.project"],
                "Find in files: popup with preview (shift widens find)",
            ),
            (
                &["search.usages"],
                "Find usages of the name under the cursor",
            ),
            (&["nav.definition"], "Go to definition; also ctrl+click"),
            (
                &["file.preview"],
                "Preview Markdown, HTML or SVG, or back to its text",
            ),
            (&["nav.back"], "Back to where you jumped from"),
            (
                &["editor.next_problem", "editor.prev_problem"],
                "Next / previous problem (language server errors, warnings)",
            ),
            (&["nav.forward"], "Forward again"),
            (
                &["git.open"],
                "Git: source control (stage, commit, branches)",
            ),
            (&["git.log"], "Git history (shift widens: every commit)"),
            (
                &["workspace.open"],
                "Open a folder (shift widens: file to folder)",
            ),
            (&["terminal.new"], "Terminal below (shift: pick the shell)"),
            (
                &["agent.new"],
                "New Claude Code agent (stacks beside the code)",
            ),
            (&["agents.open"], "Agents overview: status of every agent"),
            (
                &["worktrees.open"],
                "Worktrees: what changed in each, who works there",
            ),
            (
                &["tasks.open"],
                "Tasks: what there is to do, here and in your trackers",
            ),
            (&["brain.open"], "Brain: notes and search"),
            (&["help.open"], "This help"),
            (&["app.quit"], "Quit"),
        ],
    ),
    (
        "Leader: ctrl+], then one key (works in every pane; a box lists them)",
        &[
            (
                &[
                    "pane.focus_left",
                    "pane.focus_down",
                    "pane.focus_up",
                    "pane.focus_right",
                ],
                "Move to the pane that way (h/j/k/l too)",
            ),
            (
                &[
                    "pane.split_left",
                    "pane.split_down",
                    "pane.split_up",
                    "pane.split_right",
                ],
                "Split that way (| and - too)",
            ),
            (
                &[
                    "pane.move_left",
                    "pane.move_down",
                    "pane.move_up",
                    "pane.move_right",
                ],
                "Move the pane that way: swap with the one there, or take that edge",
            ),
            (
                &["pane.move"],
                "Move mode: arrows keep moving the pane, esc ends",
            ),
            (
                &["pane.close", "tab.close"],
                "Close the pane / the whole tab (shift)",
            ),
            (&["pane.zoom"], "Zoom: pane fills the tab, again to restore"),
            (
                &["pane.focus_1"],
                "Jump to the pane with that number in its title",
            ),
            (
                &[
                    "pane.shrink_width",
                    "pane.grow_height",
                    "pane.shrink_height",
                    "pane.grow_width",
                ],
                "Resize: narrower, taller, shorter, wider",
            ),
            (&["tab.new", "tab.next"], "New tab / next tab"),
            (
                &["agent.new", "agent.copilot"],
                "New Claude Code / Copilot CLI",
            ),
            (&["agents.open"], "Agents overview"),
            (&["agents.next"], "Go to the next agent that needs you"),
            (
                &["agent.allow", "agent.deny"],
                "Allow what the agent in front asks for, once / say no",
            ),
            (&["agents.history"], "Continue a past conversation"),
            (&["agent.leave"], "Close an agent's pane, leave it running"),
            (&["agent.attach"], "Send the selection to an agent"),
            (
                &["palette.open"],
                "Palette (works from a terminal, unlike plain shortcuts)",
            ),
            (
                &["terminal.send_prefix"],
                "Send ctrl+] itself to the program",
            ),
        ],
    ),
    (
        "Lines in the editor",
        &[
            (
                &["editor.move_line_up", "editor.move_line_down"],
                "Move the line or selected lines",
            ),
            (&["editor.duplicate_line"], "Duplicate them"),
            (&["editor.toggle_comment"], "Comment or uncomment them"),
            (&["editor.format"], "Format the file"),
        ],
    ),
    (
        "Code",
        &[
            (
                &["editor.suggest"],
                "Suggest what could be typed here (enter or tab takes it)",
            ),
            (
                &["editor.info"],
                "What is this: its type and documentation (or rest the pointer on it)",
            ),
            (&["project.run"], "Run a project"),
            (
                &["project.test"],
                "Test: the test or class at the cursor, or a project",
            ),
        ],
    ),
    (
        "More keys",
        &[
            (
                &["pane.focus_next", "pane.focus_prev"],
                "Next / previous pane",
            ),
            (&["tab.next", "tab.prev"], "Next / previous tab"),
        ],
    ),
];

/// Editor keys (handled by the editor, not the keymap). `mod` is the main modifier:
/// `cmd` or `ctrl`.
const EDITOR_KEYS: &[(&str, &str)] = &[
    ("mod+s", "Save"),
    ("mod+z / mod+shift+z", "Undo / redo (mod+y redoes too)"),
    ("mod+f", "Find in file; mod+f again finds in the project"),
    (
        "enter / shift+enter",
        "In the find bar: next / previous match (also ↑ ↓ and F3)",
    ),
    ("alt+enter", "In the find bar: list every match in the file"),
    (
        "mod+r",
        "Replace (in the bar: alt+r regex, alt+c case, alt+w word, mod+a all)",
    ),
    ("mod+l", "Go to line (L = line)"),
    ("mod+a", "Select all"),
    (
        "mod+d",
        "Duplicate the cursor onto the next match of the word",
    ),
    (
        "mod+c / mod+x / mod+v",
        "Copy / cut / paste (the whole line without a selection)",
    ),
    ("mod+k", "Kill (delete) the line"),
    ("alt+up / alt+down", "Add a cursor above / below"),
    ("tab / shift+tab", "Indent / outdent"),
    ("esc", "Back to one cursor"),
];

/// Movement keys differ: macOS moves by word with option and to edges with cmd.
const MOVE_CTRL: &[(&str, &str)] = &[
    ("ctrl+left / ctrl+right", "Move by word (shift selects)"),
    (
        "home / end, ctrl+home / ctrl+end",
        "Line start / end, file start / end",
    ),
];
const MOVE_CMD: &[(&str, &str)] = &[
    ("alt+left / alt+right", "Move by word (shift selects)"),
    ("cmd+left / cmd+right", "Line start / end"),
    ("cmd+up / cmd+down", "File start / end"),
    ("cmd+backspace", "Delete to line start"),
];

/// Keys in the file tree (handled by the pane, so not in the keymap).
const TREE_KEYS: &[(&str, &str)] = &[
    (
        "enter / space / l",
        "Open the file or fold the folder (h: back up)",
    ),
    (
        "a",
        "New file in the selected folder (end with / for a folder)",
    ),
    (
        "r / c",
        "Move or rename / copy (end with / to keep the name)",
    ),
    ("d / delete", "Delete (asks first; y confirms)"),
    (
        ". / i",
        "Show or hide hidden files and folders / what git ignores",
    ),
];

/// Keys inside the git panes (handled by the panes, so not in the keymap).
const GIT_KEYS: &[(&str, &str)] = &[
    (
        "s / u / d",
        "Stage / unstage / discard (file, section, hunk or selected lines)",
    ),
    (
        "a / c / shift+c",
        "Stage all / commit message (mod+s commits) / amend",
    ),
    ("f / p / shift+p", "Fetch / pull / push"),
    ("enter / o", "Show the diff / open the file"),
    ("tab", "Source control: changes, branches, stashes"),
    (
        "n / shift+n",
        "Diff: next / previous change or conflict, then the next file",
    ),
    ("] / [", "Diff: next / previous changed file"),
    ("v / f", "Diff: side by side / the whole file"),
    (
        "e / enter",
        "Diff: more lines around the change / open a fold",
    ),
    ("shift+up/down / y", "Diff: select lines / copy them"),
    (
        "o / t / b / w",
        "Conflicts: ours / theirs / both, then write",
    ),
];

/// Keys in a terminal pane. Everything else goes to the program.
const TERMINAL_KEYS: &[(&str, &str)] = &[
    (
        "ctrl+] ...",
        "The leader works here too; ctrl+] ctrl+] sends ctrl+] to the program",
    ),
    (
        "ctrl+] [",
        "Copy mode: move like vim, v / V select, y copies",
    ),
    (
        "/ ? n N",
        "Copy mode: search back / forward, next / previous",
    ),
    ("shift+pgup/dn", "Scroll back through the output"),
    (
        "drag",
        "Select, copied on release (double click: word; shift in mouse apps)",
    ),
    (
        "enter / esc",
        "After the program ended: restart / close the pane",
    ),
];

/// Keys in the agents overview (agent panes are terminals: every key goes to the agent).
const AGENT_KEYS: &[(&str, &str)] = &[
    ("n / c", "New Claude Code / Copilot CLI"),
    (
        "enter, double click",
        "Go to the agent, or continue the conversation",
    ),
    ("y / d", "Allow what it asks for, once / say no"),
    ("r", "Rename it"),
    ("b", "Close its pane, leave it running in the background"),
    (
        "x",
        "Stop one that runs in the background; take a conversation off the list",
    ),
    ("/", "Search the past conversations"),
    (
        "ctrl+] N",
        "From anywhere: go to pane N (numbers in titles)",
    ),
];

const BRAIN_KEYS: &[(&str, &str)] = &[
    ("type", "Search (the same retrieval Claude Code gets)"),
    (
        "enter / ctrl+n",
        "Open the note / new note (“gotcha: title”)",
    ),
    ("ctrl+g", "Move a note between this project and global"),
    ("ctrl+y", "Copy the notes for the search"),
    ("ctrl+d", "Delete (inbox: reject)"),
];

const MOUSE: &[(&str, &str)] = &[
    (
        "click / drag",
        "Place the cursor / select (double: word, triple: line)",
    ),
    (
        "shift+click / alt+click",
        "Extend the selection / add a cursor",
    ),
    ("click a line number", "Select the line"),
    (
        "click",
        "Focus a pane or tab; open a file, result or command",
    ),
    ("drag a border", "Resize panes"),
    (
        "wheel",
        "Scroll what is under the pointer (shift: sideways)",
    ),
];

/// The keys of several commands in one cell: `ctrl+] left/down/up/right`, `f6 / shift+f6`.
fn keys_of(state: &hefest_tui_state::AppState, ids: &[&str]) -> String {
    let keys: Vec<String> = ids.iter().map(|id| super::binding(state, id)).collect();
    let split: Vec<Option<(&str, &str)>> = keys.iter().map(|k| k.split_once(' ')).collect();
    if keys.len() > 1
        && let Some(Some((prefix, _))) = split.first()
        && split.iter().all(|p| p.is_some_and(|(q, _)| q == *prefix))
    {
        let rest = split
            .iter()
            .flatten()
            .map(|(_, r)| *r)
            .collect::<Vec<_>>()
            .join("/");
        // The four directions read better as one word.
        let rest = match rest.as_str() {
            "left/down/up/right" => "arrows".to_string(),
            "shift+left/shift+down/shift+up/shift+right" => "shift+arrows".to_string(),
            _ => rest,
        };
        format!("{prefix} {rest}")
    } else {
        keys.join(" / ")
    }
}

/// Lists every key binding from the live keymap. Scrolls with j/k, arrows, PgUp/PgDn, g/G.
#[derive(Debug, Default)]
pub struct HelpPane {
    scroll: usize,
    /// Rows available at the last render, for page-wise scrolling.
    page: usize,
    /// Total rows at the last render, to clamp scrolling.
    total: usize,
}

impl HelpPane {
    pub fn new() -> Self {
        Self::default()
    }

    fn max_scroll(&self) -> usize {
        self.total.saturating_sub(self.page)
    }
}

impl Pane for HelpPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Help
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        let cmd = ctx.state.keymap.primary_cmd();
        let modifier = if cmd { "cmd+" } else { "ctrl+" };

        // (heading, rows); keys are resolved now so the column width fits them all.
        let mut sections: Vec<(String, Vec<(String, String)>)> = SECTIONS
            .iter()
            .map(|(heading, rows)| {
                let rows = rows
                    .iter()
                    .map(|(ids, label)| (keys_of(ctx.state, ids), (*label).to_string()))
                    .collect();
                ((*heading).to_string(), rows)
            })
            .collect();
        let fixed = |rows: &[(&str, &str)]| -> Vec<(String, String)> {
            rows.iter()
                .map(|(k, l)| (k.replace("mod+", modifier), (*l).to_string()))
                .collect()
        };
        let mut editor = fixed(EDITOR_KEYS);
        editor.extend(fixed(if cmd { MOVE_CMD } else { MOVE_CTRL }));
        sections.push((
            format!("Editor: {modifier}<letter>, as in other editors"),
            editor,
        ));
        sections.push(("File tree".to_string(), fixed(TREE_KEYS)));
        sections.push(("Git panes".to_string(), fixed(GIT_KEYS)));
        sections.push(("Terminal".to_string(), fixed(TERMINAL_KEYS)));
        sections.push(("Agents overview".to_string(), fixed(AGENT_KEYS)));
        sections.push(("Brain".to_string(), fixed(BRAIN_KEYS)));
        sections.push(("Mouse".to_string(), fixed(MOUSE)));
        sections.push((
            "Every binding".to_string(),
            ctx.state
                .keymap
                .all()
                .into_iter()
                .map(|(k, c)| (k, c.title.to_string()))
                .collect(),
        ));

        let mut lines = vec![
            Line::styled("Keyboard shortcuts", t.heading()),
            Line::styled(
                "Anything without a key is in the palette. Rebind under keymap.bindings in config.yaml.",
                t.dimmed(),
            ),
        ];
        for (heading, rows) in sections {
            lines.push(Line::raw(""));
            lines.push(Line::styled(heading, t.heading()));
            let width = rows
                .iter()
                .map(|(k, _)| k.chars().count())
                .max()
                .unwrap_or(0);
            for (keys, label) in rows {
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(format!("{keys:<width$}"), t.key_hint()),
                    Span::raw("  "),
                    Span::styled(label, t.text()),
                ]));
            }
        }

        self.page = usize::from(area.height);
        self.total = lines.len();
        self.scroll = self.scroll.min(self.max_scroll());
        // Only the visible slice is handed to the widget.
        let visible: Vec<Line<'_>> = lines
            .into_iter()
            .skip(self.scroll)
            .take(self.page)
            .collect();
        Paragraph::new(visible).render(area, buf);
    }

    fn handle_mouse(&mut self, mouse: Mouse, _clicks: u8) -> PaneOutcome {
        match mouse.kind {
            MouseKind::ScrollDown => self.scroll = (self.scroll + 3).min(self.max_scroll()),
            MouseKind::ScrollUp => self.scroll = self.scroll.saturating_sub(3),
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if key.mods.ctrl || key.mods.alt {
            return PaneOutcome::Ignored;
        }
        if key.code == KeyCode::Esc {
            return PaneOutcome::Request(Request::Close);
        }
        let page = self.page.max(1);
        self.scroll = match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.scroll + 1,
            KeyCode::Char('k') | KeyCode::Up => self.scroll.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll + page,
            KeyCode::PageUp => self.scroll.saturating_sub(page),
            KeyCode::Char('g') | KeyCode::Home => 0,
            KeyCode::Char('G') | KeyCode::End => self.max_scroll(),
            _ => return PaneOutcome::Ignored,
        }
        .min(self.max_scroll());
        PaneOutcome::Consumed
    }
}
