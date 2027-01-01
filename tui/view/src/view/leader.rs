//! The leader box (every key that can follow `ctrl+]`, grouped) and the move-mode box.

use hefest_core::model::key::format_seq;
use hefest_tui_state::AppState;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Widget};

use crate::theme::{Glyphs, Theme};

/// The groups of the leader box, in order.
pub(super) const LEADER_GROUPS: [&str; 5] = ["Panes", "Agents", "Open", "Tabs", "Terminal"];

/// Which group of the leader box a command belongs to.
pub(super) fn leader_group(id: &str) -> &'static str {
    match id {
        _ if id.starts_with("pane.") => "Panes",
        _ if id.starts_with("agent") => "Agents",
        _ if id.starts_with("tab.") => "Tabs",
        "terminal.copy_mode" | "terminal.send_prefix" => "Terminal",
        _ => "Open",
    }
}

/// The lines of the leader box: (group, keys, what they do), in group order.
pub(super) fn leader_entries(
    state: &AppState,
    unicode: bool,
) -> Vec<(&'static str, String, String)> {
    let mut out: Vec<(&'static str, String, String)> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for (key, cmd) in state.keymap.continuations(&state.pending) {
        // The last one is shown where it can be used, in the pane of an agent that asks.
        if seen.contains(&cmd.id) || cmd.id == "agent.there" {
            continue;
        }
        // Only while the box they belong to is there.
        if cmd.id.starts_with("offer.") && state.offers.is_empty() {
            continue;
        }
        seen.push(cmd.id);
        let id = cmd.id;
        let g = leader_group(id);
        // Rows that stand for several commands: 1-9, the arrows, resize.
        let merged = |out: &mut Vec<(&'static str, String, String)>, label: &str| {
            out.iter().position(|(_, _, l)| l == label)
        };
        let arrow = matches!(
            key.code,
            hefest_core::KeyCode::Left
                | hefest_core::KeyCode::Down
                | hefest_core::KeyCode::Up
                | hefest_core::KeyCode::Right
        );
        if let Some(n) = id.strip_prefix("pane.focus_").filter(|n| n.len() == 1) {
            match merged(&mut out, "go to pane N") {
                Some(i) => {
                    let first = out[i].1.split('-').next().unwrap_or("").to_string();
                    out[i].1 = format!("{first}-{n}");
                }
                None => out.push((g, n.to_string(), "go to pane N".into())),
            }
        } else if id.starts_with("pane.focus_") && arrow && !key.mods.shift {
            if merged(&mut out, "move focus").is_none() {
                let a = if unicode { "←↓↑→" } else { "arrows" };
                out.push((g, a.into(), "move focus".into()));
            }
        } else if id.starts_with("pane.split_") && arrow && key.mods.shift {
            if merged(&mut out, "split that way").is_none() {
                let a = if unicode {
                    "⇧←↓↑→"
                } else {
                    "shift+arrows"
                };
                out.push((g, a.into(), "split that way".into()));
            }
        } else if id.starts_with("pane.move_") {
            // H J K L: shown as "⇧hjkl" (like "⇧←↓↑→"), "shift+hjkl" in ASCII.
            let letter = match key.code {
                hefest_core::KeyCode::Char(c) => c.to_ascii_lowercase().to_string(),
                _ => key.to_string(),
            };
            match merged(&mut out, "move pane that way") {
                Some(i) => out[i].1.push_str(&letter),
                None => {
                    let shift = if unicode { "⇧" } else { "shift+" };
                    out.push((g, format!("{shift}{letter}"), "move pane that way".into()));
                }
            }
        } else if id.starts_with("pane.grow_") || id.starts_with("pane.shrink_") {
            match merged(&mut out, "resize") {
                Some(i) => out[i].1 = format!("{} {}", out[i].1, key),
                None => out.push((g, key.to_string(), "resize".into())),
            }
        } else {
            out.push((g, key.to_string(), short_label(cmd)));
        }
    }
    // ⇧ for shift, as in "⇧←↓↑→": shorter, so the box fits narrow windows.
    if unicode {
        for (_, k, _) in &mut out {
            *k = k.replace("shift+", "⇧");
        }
    }
    // Stable: keeps the keymap's order within each group.
    out.sort_by_key(|(g, _, _)| LEADER_GROUPS.iter().position(|x| x == g));
    out
}

/// What a command does, in a few words.
pub(super) fn short_label(cmd: &hefest_tui_state::Command) -> String {
    let fixed = match cmd.id {
        "agent.new" => "Claude Code",
        "agent.copilot" => "Copilot CLI",
        "agent.allow" => "allow once",
        "agent.deny" => "say no",
        "agents.open" => "agents overview",
        "file.preview" => "preview",
        "agent.attach" => "send selection",
        "agents.next" => "next waiting",
        "agents.history" => "past sessions",
        "agent.leave" => "to background",
        "tasks.open" => "tasks",
        "terminal.new" => "terminal",
        "git.open" => "git",
        "worktrees.open" => "worktrees",
        "filetree.toggle" => "files",
        "brain.open" => "brain",
        "file.find" => "open file",
        "palette.open" => "all commands",
        "help.open" => "all shortcuts",
        "offer.install" => "install it",
        "terminal.copy_mode" => "scrollback / copy",
        "terminal.send_prefix" => "send ctrl+] itself",
        "pane.close" => "close pane",
        "pane.move" => "move mode (arrows)",
        "terminal.choose" => "pick a shell",
        "search.project" => "find in files",
        "workspace.open" => "open folder",
        "git.log" => "git history",
        "editor.duplicate_line" => "clone line",
        "pane.zoom" => "zoom",
        "tab.close" => "close tab",
        "tab.new" => "new tab",
        "tab.next" => "next tab",
        "tab.prev" => "previous tab",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.to_string();
    }
    let t = cmd.title.split_once(": ").map_or(cmd.title, |(_, t)| t);
    t.split(" (").next().unwrap_or(t).to_string()
}

/// After the leader: a box with every key that can follow, grouped, so nothing needs
/// remembering.
pub(super) fn render_leader(
    buf: &mut Buffer,
    body: Rect,
    state: &AppState,
    theme: &Theme,
    glyphs: &Glyphs,
) {
    let entries = leader_entries(state, glyphs.unicode);
    if entries.is_empty() {
        return;
    }
    // Groups as blocks: a heading, then the keys.
    let mut blocks: Vec<(&str, Vec<(String, String)>)> = Vec::new();
    for (g, k, l) in entries {
        match blocks.last_mut() {
            Some((name, items)) if *name == g => items.push((k, l)),
            _ => blocks.push((g, vec![(k, l)])),
        }
    }
    let block_h = |i: usize| blocks[i].1.len() + 1;
    // Groups (in `order`) fill columns, each column taking groups up to a height; the
    // lowest height that needs at most `n` columns.
    let pack = |order: &[usize], n: usize| -> Vec<Vec<usize>> {
        let total: usize = order.iter().map(|i| block_h(*i)).sum::<usize>() + order.len();
        let tallest = order.iter().map(|i| block_h(*i)).max().unwrap_or(1);
        let fill = |limit: usize| {
            let mut columns: Vec<Vec<usize>> = vec![Vec::new()];
            let mut h = 0;
            for &i in order {
                if h > 0 && h + 1 + block_h(i) > limit {
                    columns.push(Vec::new());
                    h = 0;
                }
                h += block_h(i) + usize::from(h > 0);
                if let Some(c) = columns.last_mut() {
                    c.push(i);
                }
            }
            columns
        };
        (tallest..=total)
            .map(fill)
            .find(|c| c.len() <= n)
            .unwrap_or_else(|| fill(total))
    };
    // Each column as wide as its own keys and labels.
    let widths = |columns: &[Vec<usize>]| -> Vec<(usize, usize)> {
        columns
            .iter()
            .map(|c| {
                let items = c.iter().flat_map(|i| blocks[*i].1.iter());
                let kw = items
                    .clone()
                    .map(|(k, _)| k.chars().count())
                    .max()
                    .unwrap_or(1);
                let lw = items
                    .map(|(_, l)| l.chars().count())
                    .chain(
                        c.iter()
                            .map(|i| blocks[*i].0.chars().count().saturating_sub(kw + 2)),
                    )
                    .max()
                    .unwrap_or(1);
                (kw, lw)
            })
            .collect()
    };
    let outer = |w: &[(usize, usize)]| w.iter().map(|(k, l)| 1 + k + 2 + l + 2).sum::<usize>() + 2;
    let col_h =
        |c: &Vec<usize>| c.iter().map(|i| block_h(*i)).sum::<usize>() + c.len().saturating_sub(1);
    // Of the layouts that fit, the lowest (then the narrowest).
    let room = usize::from(body.width.saturating_sub(2));
    // Groups may move between columns to balance them (a handful: every order is tried,
    // the natural one first, so it wins ties).
    let identity: Vec<usize> = (0..blocks.len()).collect();
    let columns = permutations(blocks.len())
        .iter()
        .flat_map(|order| (1..=blocks.len()).map(move |n| (order, n)))
        .map(|(order, n)| pack(order, n))
        .filter(|c| outer(&widths(c)) <= room)
        .min_by_key(|c| (c.iter().map(col_h).max().unwrap_or(0), outer(&widths(c))))
        .unwrap_or_else(|| pack(&identity, 1));
    let col_widths = widths(&columns);
    let col_h =
        |c: &Vec<usize>| c.iter().map(|i| block_h(*i)).sum::<usize>() + c.len().saturating_sub(1);
    let rows = columns.iter().map(col_h).max().unwrap_or(1);
    let width = outer(&col_widths).min(usize::from(body.width)) as u16;
    let height = ((rows + 2) as u16).min(body.height);
    if width < 12 || height < 3 {
        return;
    }
    let area = Rect::new(
        body.right().saturating_sub(width + 1),
        body.bottom()
            .saturating_sub(height + u16::from(body.height > height)),
        width,
        height,
    );
    Clear.render(area, buf);
    buf.set_style(area, Style::new().bg(theme.popup_bg).fg(theme.fg));
    let block = Block::bordered()
        .border_set(glyphs.border_focused)
        .border_style(Style::new().fg(theme.border_focused).bg(theme.popup_bg))
        .title(Line::styled(
            format!(" {} {} ", format_seq(&state.pending), glyphs.ellipsis),
            theme.heading(),
        ))
        .title_bottom(Line::styled(" esc cancel ", theme.dimmed()).right_aligned());
    let inner = block.inner(area);
    block.render(area, buf);
    let mut x = inner.x + 1;
    for (column, (kw, lw)) in columns.iter().zip(&col_widths) {
        let (kw, lw) = (*kw, *lw);
        if x >= inner.right() {
            break;
        }
        let w = inner.right() - x;
        let mut lines: Vec<Line<'_>> = Vec::new();
        for i in column {
            if !lines.is_empty() {
                lines.push(Line::raw(""));
            }
            let (name, items) = &blocks[*i];
            lines.push(Line::styled(*name, theme.heading()));
            for (k, l) in items {
                lines.push(Line::from(vec![
                    Span::styled(format!("{k:<kw$}  "), theme.key_hint()),
                    Span::styled(l.clone(), theme.text()),
                ]));
            }
        }
        Paragraph::new(lines).render(Rect::new(x, inner.y, w, inner.height), buf);
        x = x.saturating_add((kw + 2 + lw + 2) as u16);
    }
}

/// Move mode: a small box saying how to move the pane and how to stop.
pub(super) fn render_move_box(buf: &mut Buffer, body: Rect, theme: &Theme, glyphs: &Glyphs) {
    let arrows = if glyphs.unicode {
        "←↓↑→"
    } else {
        "arrows"
    };
    let rows = [
        (format!("{arrows} hjkl"), "move the pane that way"),
        ("esc enter".to_string(), "done"),
    ];
    let kw = rows
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(1);
    let lw = rows
        .iter()
        .map(|(_, l)| l.chars().count())
        .max()
        .unwrap_or(1);
    let width = ((kw + 2 + lw + 4) as u16).min(body.width);
    let height = 4.min(body.height);
    if width < 12 || height < 3 {
        return;
    }
    let area = Rect::new(
        body.right().saturating_sub(width + 1),
        body.bottom()
            .saturating_sub(height + u16::from(body.height > height)),
        width,
        height,
    );
    Clear.render(area, buf);
    buf.set_style(area, Style::new().bg(theme.popup_bg).fg(theme.fg));
    let block = Block::bordered()
        .border_set(glyphs.border_focused)
        .border_style(Style::new().fg(theme.warn).bg(theme.popup_bg))
        .title(Line::styled(" Move pane ", theme.heading()));
    let inner = block.inner(area);
    block.render(area, buf);
    let lines: Vec<Line<'_>> = rows
        .iter()
        .map(|(k, l)| {
            Line::from(vec![
                Span::styled(format!(" {k:<kw$}  "), theme.key_hint()),
                Span::styled(*l, theme.text()),
            ])
        })
        .collect();
    Paragraph::new(lines).render(inner, buf);
}

/// Every order of `0..n`, in lexicographic order (the identity first).
pub(super) fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut out = Vec::new();
    for first in 0..n {
        for rest in permutations(n - 1) {
            let mut p = vec![first];
            p.extend(rest.into_iter().map(|x| if x >= first { x + 1 } else { x }));
            out.push(p);
        }
    }
    out
}
