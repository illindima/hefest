//! Popups over the panes: the one-line prompt and the command palette.

use hefest_tui_state::palette::PaletteState;
use hefest_tui_state::{AppState, OfferAnswer};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Widget};

use crate::theme::{Glyphs, Theme};

/// The one-line question box (clone URL, branch name, folder). Returns the cursor cell.
pub(super) fn render_prompt(
    buf: &mut Buffer,
    body: Rect,
    prompt: &hefest_tui_state::Prompt,
    state: &AppState,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Option<Position> {
    let width = body.width.saturating_sub(4).min(72);
    if width < 20 || body.height < 4 {
        return None;
    }
    let area = Rect::new(
        body.x + (body.width - width) / 2,
        body.y + (body.height / 4).min(3),
        width,
        4,
    );
    let popup = Style::new().bg(theme.popup_bg).fg(theme.fg);
    Clear.render(area, buf);
    buf.set_style(area, popup);
    let block = Block::bordered()
        .border_set(glyphs.border_focused)
        .border_style(Style::new().fg(theme.border_focused).bg(theme.popup_bg))
        .title(Line::styled(
            format!(" {} ", prompt.kind.title()),
            theme.heading(),
        ))
        .title_bottom(Line::styled(" enter ok · esc cancel ", theme.dimmed()).right_aligned());
    let inner = block.inner(area);
    block.render(area, buf);
    // Scroll long text so the cursor stays visible.
    let label = format!(" {} ", glyphs.prompt);
    let label_w = label.chars().count();
    let room = usize::from(inner.width).saturating_sub(label_w + 1).max(1);
    let skip = prompt.cursor.saturating_sub(room);
    let shown = prompt.text.chars().skip(skip).take(room + 1);
    let shown: String = if prompt.kind.secret() {
        shown.map(|_| '*').collect()
    } else {
        shown.collect()
    };
    Line::from(vec![
        Span::styled(label, theme.key_hint()),
        Span::styled(shown, theme.text().add_modifier(Modifier::BOLD)),
    ])
    .render(Rect::new(inner.x, inner.y, inner.width, 1), buf);
    let shells;
    let hint = match &prompt.kind {
        hefest_tui_state::PromptKind::NewTree { .. } => {
            "such as fix-login: starts at the main branch, in a folder of its own"
        }
        hefest_tui_state::PromptKind::AddRepo => "a folder in a git repository",
        hefest_tui_state::PromptKind::NewTicket(source) => {
            shells = format!("in {} ({})", source.name(), source.kind());
            shells.as_str()
        }
        hefest_tui_state::PromptKind::ConnectTracker => {
            "Of Jira, Azure DevOps, GitHub, GitLab or Linear, as copied from the browser"
        }
        hefest_tui_state::PromptKind::TrackerUser(_) => "Jira Cloud wants it beside the token",
        hefest_tui_state::PromptKind::TrackerToken(to) => to.service.token(),
        hefest_tui_state::PromptKind::CloneUrl => "https://… or git@host:owner/repo.git",
        hefest_tui_state::PromptKind::CloneDest { .. } => "The new folder; it must not exist yet",
        hefest_tui_state::PromptKind::NewBranch => {
            "Created from the current commit, then switched to"
        }
        hefest_tui_state::PromptKind::StashMessage => {
            "Stashes all changes, including untracked files"
        }
        hefest_tui_state::PromptKind::OpenFolder => "A folder path; ~ is your home folder",
        hefest_tui_state::PromptKind::AddFolder => {
            "Such as ~/code/api: search, files, git and agents then work in both"
        }
        hefest_tui_state::PromptKind::NewFile => {
            "Relative to the workspace; folders are made as needed"
        }
        hefest_tui_state::PromptKind::MovePath { .. } => {
            "A new name or path; ending in / (or an existing folder) moves it there"
        }
        hefest_tui_state::PromptKind::CopyPath { .. } => {
            "A new name or path; ending in / (or an existing folder) copies it there"
        }
        hefest_tui_state::PromptKind::DeletePath { rel } => {
            shells = format!("y deletes {rel} (a folder with everything in it); esc keeps it");
            shells.as_str()
        }
        hefest_tui_state::PromptKind::AgentName => {
            let all = state.config.agents.choices().into_iter();
            shells = all.map(|(name, _)| name).collect::<Vec<_>>().join(", ");
            shells.as_str()
        }
        hefest_tui_state::PromptKind::Tests { .. } => {
            "Runs by itself when an agent wants to stop, with what it wrote; empty: no tests"
        }
        hefest_tui_state::PromptKind::TerminalShell => {
            shells = if state.shells.is_empty() {
                "A shell name or program path".to_string()
            } else {
                format!("Found: {} (or a program path)", state.shells.join(", "))
            };
            shells.as_str()
        }
    };
    Line::styled(format!(" {hint}"), theme.dimmed())
        .render(Rect::new(inner.x, inner.y + 1, inner.width, 1), buf);
    let x = inner.x + (label_w + prompt.cursor - skip) as u16;
    Some(Position::new(
        x.min(inner.right().saturating_sub(1)),
        inner.y,
    ))
}

/// Which of several things to do. The box, its rows and the first one shown.
/// `text` in pieces of at most `width` columns.
fn pieces(text: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthChar;
    let mut out = vec![String::new()];
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width {
            out.push("  ".into());
            used = 2;
        }
        used += w;
        if let Some(last) = out.last_mut() {
            last.push(c);
        }
    }
    out
}

/// Prose in lines of at most `width` columns, its words whole.
fn lines_of(text: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthStr;
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match out.last_mut() {
            Some(line) if line.width() + 1 + word.width() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => out.push(word.to_string()),
        }
    }
    out
}

/// What is missing, with the command that installs it: at the bottom right, over the panes,
/// which keep the keyboard. The box, and its buttons.
pub(super) fn render_offer(
    buf: &mut Buffer,
    body: Rect,
    state: &AppState,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Option<(Rect, Vec<(OfferAnswer, Rect)>)> {
    let offer = state.offers.front()?;
    let width = body.width.saturating_sub(2).min(72);
    if width < 40 {
        return None;
    }
    let popup = Style::new().bg(theme.popup_bg).fg(theme.fg);
    let room = usize::from(width - 4);
    let why = lines_of(&offer.text, room).into_iter();
    let mut lines: Vec<(String, Style)> = why.map(|l| (l, popup.fg(theme.dim))).collect();
    let command = pieces(offer.line(), room).into_iter();
    lines.extend(command.map(|l| (l, popup.add_modifier(Modifier::BOLD))));
    let height = lines.len() as u16 + 4;
    // It is shown whole or not at all: what runs must be read first. The palette has it, too.
    if height > body.height {
        return None;
    }
    let area = Rect::new(body.right() - width, body.bottom() - height, width, height);
    Clear.render(area, buf);
    let more = match state.offers.len() {
        0 | 1 => String::new(),
        n => format!(" {} more ", n - 1),
    };
    let block = Block::bordered()
        .border_set(glyphs.border_focused)
        .border_style(Style::new().fg(theme.border_focused).bg(theme.popup_bg))
        .style(popup)
        .title(Line::styled(
            format!(" {} ", offer.title()),
            theme.heading(),
        ))
        .title_bottom(Line::styled(more, theme.dimmed()).right_aligned());
    let inner = block.inner(area);
    block.render(area, buf);
    for (y, (text, style)) in (inner.y..).zip(&lines) {
        buf.set_stringn(inner.x + 1, y, text, room, *style);
    }
    let yes = offer.does().label();
    let main = Style::new().bg(theme.accent).fg(theme.badge_fg);
    let main = main.add_modifier(Modifier::BOLD);
    let plain = popup.bg(theme.selection_bg);
    let answers = [
        (OfferAnswer::Install, yes, "offer.install", main),
        (OfferAnswer::NotNow, "Not now", "offer.close", plain),
        (OfferAnswer::Never, "Don't ask again", "offer.never", plain),
    ];
    let keys = |command: &str| match crate::panes::binding(state, command) {
        keys if keys == "unbound" => String::new(),
        keys => keys,
    };
    let all = answers.map(|(answer, label, command, style)| {
        (answer, format!(" {label} "), keys(command), style)
    });
    let wide = |text: &str| text.chars().count() as u16;
    let needed: u16 = all.iter().map(|(_, l, k, _)| wide(l) + wide(k) + 2).sum();
    let (mut x, y) = (inner.x + 1, inner.bottom() - 1);
    let mut buttons = Vec::new();
    for (answer, label, keys, style) in all {
        buf.set_stringn(
            x,
            y,
            &label,
            usize::from(inner.right().saturating_sub(x)),
            style,
        );
        let hit = Rect::new(x, y, wide(&label), 1).intersection(inner);
        buttons.push((answer, hit));
        x += wide(&label) + 1;
        if needed <= inner.width && !keys.is_empty() {
            buf.set_string(x, y, &keys, popup.fg(theme.dim));
            x += wide(&keys) + 1;
        }
    }
    Some((area, buttons))
}

pub(super) fn render_choose(
    buf: &mut Buffer,
    body: Rect,
    choose: &hefest_tui_state::Choose,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Option<(Rect, Rect, usize)> {
    let width = body.width.saturating_sub(4).min(72);
    let most = body.height.saturating_sub(4).min(14);
    if width < 20 || most < 1 {
        return None;
    }
    let rows = u16::try_from(choose.items.len()).unwrap_or(most);
    // What it is about, whole, or saying that it is not.
    let mut about: Vec<String> = Vec::new();
    for text in &choose.about {
        about.extend(pieces(text, usize::from(width - 4)));
    }
    let room = usize::from(body.height.saturating_sub(rows.clamp(1, most) + 3));
    if about.len() > room {
        about.truncate(room.saturating_sub(1));
        about.push("… and more than fits here".into());
    }
    let above = about.len() as u16;
    let height = rows.clamp(1, most) + 2 + above;
    let area = Rect::new(
        body.x + (body.width - width) / 2,
        body.y + (body.height.saturating_sub(height) / 4).min(3),
        width,
        height,
    );
    let popup = Style::new().bg(theme.popup_bg).fg(theme.fg);
    Clear.render(area, buf);
    let block = Block::bordered()
        .border_set(glyphs.border_focused)
        .border_style(Style::new().fg(theme.border_focused).bg(theme.popup_bg))
        .style(popup)
        .title(Line::styled(format!(" {} ", choose.title), theme.heading()))
        .title_bottom(Line::styled(" enter ok · esc cancel ", theme.dimmed()).right_aligned());
    let mut inner = block.inner(area);
    block.render(area, buf);
    for (y, text) in (inner.y..).zip(&about) {
        buf.set_stringn(inner.x + 1, y, text, usize::from(inner.width - 1), popup);
    }
    inner.y += above;
    inner.height = inner.height.saturating_sub(above);
    let visible = usize::from(inner.height);
    let first = choose.selected.saturating_sub(visible.saturating_sub(1));
    let shown = choose.items.iter().enumerate().skip(first).take(visible);
    for (y, (i, item)) in (inner.y..).zip(shown) {
        let row = Rect::new(inner.x, y, inner.width, 1);
        let base = if i == choose.selected {
            popup.bg(theme.selection_bg).add_modifier(Modifier::BOLD)
        } else {
            popup
        };
        buf.set_style(row, base);
        let number = match i {
            0..9 => format!(" {} ", i + 1),
            _ => "   ".to_string(),
        };
        Line::from(vec![
            Span::styled(number, base.fg(theme.dim)),
            Span::styled(item.title.as_str(), base),
            Span::styled(format!("  {}", item.detail), base.fg(theme.dim)),
        ])
        .render(row, buf);
    }
    Some((area, inner, first))
}

pub(super) fn render_palette(
    frame: &mut Frame<'_>,
    body: Rect,
    palette: &PaletteState,
    state: &AppState,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Option<(Rect, Rect, usize)> {
    let width = body.width.saturating_sub(4).min(72);
    let max_rows = body.height.saturating_sub(4).min(14);
    if width < 20 || max_rows < 1 {
        return None;
    }
    let rows = (palette.items.len() as u16).clamp(1, max_rows);
    let height = rows + 3; // borders + input line
    let area = Rect::new(
        body.x + (body.width - width) / 2,
        body.y + (body.height.saturating_sub(height) / 4).min(3),
        width,
        height,
    );

    let popup = Style::new().bg(theme.popup_bg).fg(theme.fg);
    let buf = frame.buffer_mut();
    Clear.render(area, buf);
    buf.set_style(area, popup);
    let block = Block::bordered()
        .border_set(glyphs.border_focused)
        .border_style(Style::new().fg(theme.border_focused).bg(theme.popup_bg))
        .title(Line::styled(" Commands ", theme.heading()))
        .title_bottom(
            Line::styled(
                format!(" {}/{} ", palette.items.len(), palette.total()),
                theme.dimmed(),
            )
            .right_aligned(),
        );
    let inner = block.inner(area);
    block.render(area, buf);

    // Input line.
    let prompt = format!(" {} ", glyphs.prompt);
    let input = Line::from(vec![
        Span::styled(prompt.clone(), theme.key_hint()),
        Span::styled(
            palette.query.clone(),
            theme.text().add_modifier(Modifier::BOLD),
        ),
    ]);
    let input_area = Rect::new(inner.x, inner.y, inner.width, 1);
    input.render(input_area, buf);
    let cursor_x =
        inner.x + (Line::raw(prompt).width() + Line::raw(palette.query.as_str()).width()) as u16;
    let list_area = Rect::new(
        inner.x,
        inner.y + 1,
        inner.width,
        inner.height.saturating_sub(1),
    );

    let mut first_row = 0;
    if palette.items.is_empty() {
        Line::styled("   No matching commands", theme.dimmed()).render(list_area, buf);
    } else {
        // Keep the selection visible.
        let visible = usize::from(list_area.height);
        let start = palette.selected.saturating_sub(visible.saturating_sub(1));
        first_row = start;
        for (row, (i, item)) in palette
            .items
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .enumerate()
        {
            let y = list_area.y + row as u16;
            let row_area = Rect::new(list_area.x, y, list_area.width, 1);
            let selected = i == palette.selected;
            let base = if selected {
                popup.bg(theme.selection_bg).add_modifier(Modifier::BOLD)
            } else {
                popup
            };
            buf.set_style(row_area, base);

            let mut spans = vec![Span::styled(if selected { " ▸ " } else { "   " }, base)];
            if !glyphs.unicode && selected {
                spans[0] = Span::styled(" > ", base);
            }
            for (ci, ch) in item.title.chars().enumerate() {
                let style = if item.indices.binary_search(&(ci as u32)).is_ok() {
                    base.fg(theme.matched).add_modifier(Modifier::UNDERLINED)
                } else {
                    base
                };
                spans.push(Span::styled(ch.to_string(), style));
            }
            Line::from(spans).render(row_area, buf);

            if let Some(keys) = state.keymap.bindings_for(item.id).first() {
                let hint = format!("{keys} ");
                Line::styled(hint, base.fg(theme.dim))
                    .right_aligned()
                    .render(row_area, buf);
            }
        }
    }
    frame.set_cursor_position((cursor_x.min(inner.right().saturating_sub(1)), inner.y));
    Some((area, list_area, first_row))
}
