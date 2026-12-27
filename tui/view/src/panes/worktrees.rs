//! Every worktree of the repositories the user works with: what each branch changed, how it
//! stands to the base branch, and which agents of this Hefest work there.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hefest_core::model::agent::{AgentSaved, ago};
use hefest_core::model::git::{RepoTrees, TreeFile, TreeState, home_of};
use hefest_core::{
    AgentStatus, DiffTarget, Key, KeyCode, Mouse, MouseButton, MouseKind, PaneId, PaneKind,
};
use hefest_diff::FileStatus;
use hefest_tui_state::{Action, AppState, PromptKind, TreeCommand};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::agents::{now, status_style};
use crate::pane::{Pane, PaneMsg, PaneOutcome, RenderCtx};
use crate::theme::Theme;

/// Files named below the selected worktree. The diff has them all.
const NAMED: usize = 8;

/// A repository, as last looked at.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoView {
    pub root: PathBuf,
    /// None: not looked at yet.
    pub trees: Option<Result<RepoTrees, String>>,
}

/// What a line on the screen is about.
#[derive(Debug, Clone, PartialEq)]
enum Hit {
    None,
    Tree(PathBuf),
    Agent(PaneId),
    /// One that runs in no pane here.
    Also(AgentSaved),
}

#[derive(Debug, Default)]
pub struct WorktreesPane {
    repos: Arc<Vec<RepoView>>,
    /// The open folders, the main one first.
    here: Vec<PathBuf>,
    selected: Option<PathBuf>,
    /// The first agent of the selected worktree, for `g`.
    agent: Option<PaneId>,
    scroll: usize,
    area: Rect,
    /// What the visible lines are about, from the top of the list.
    hits: Vec<Hit>,
    first_y: u16,
}

impl WorktreesPane {
    pub fn new() -> Self {
        Self::default()
    }

    fn trees(&self) -> impl Iterator<Item = (&RepoTrees, &TreeState)> {
        let known = |r: &'_ RepoView| r.trees.as_ref().is_some_and(|t| t.is_ok());
        self.repos.iter().filter(move |r| known(r)).flat_map(|r| {
            let trees = r.trees.as_ref().and_then(|t| t.as_ref().ok());
            trees
                .into_iter()
                .flat_map(|r| r.trees.iter().map(move |t| (r, t)))
        })
    }

    fn current(&self) -> Option<(&RepoTrees, &TreeState)> {
        let path = self.selected.as_ref()?;
        self.trees().find(|(_, t)| t.tree.path == *path)
    }

    fn step(&mut self, by: isize) {
        let all: Vec<PathBuf> = self.trees().map(|(_, t)| t.tree.path.clone()).collect();
        let at = self
            .selected
            .as_ref()
            .and_then(|p| all.iter().position(|a| a == p));
        let next = at.map_or(0, |i| {
            i.saturating_add_signed(by).min(all.len().saturating_sub(1))
        });
        self.selected = all.get(next).cloned();
    }

    /// The agents in a worktree, those that want something first.
    fn at_work(&self, path: &Path, state: &AppState) -> Vec<PaneId> {
        let mut found: Vec<(bool, PaneId)> = state
            .agents
            .iter()
            .filter(|(_, a)| {
                let folder = a.folder.as_ref().or(self.here.first());
                let trees = self.trees().map(|(_, t)| t.tree.path.as_path());
                folder.is_some_and(|f| home_of(f, trees) == Some(path))
            })
            .map(|(id, a)| (!a.status.wants_you(), *id))
            .collect();
        found.sort();
        found.into_iter().map(|(_, id)| id).collect()
    }

    fn tree_lines(
        &self,
        repo: &RepoTrees,
        s: &TreeState,
        width: usize,
        ctx: &RenderCtx<'_>,
        out: &mut Vec<(Line<'static>, Hit)>,
    ) {
        let t = ctx.theme;
        let path = &s.tree.path;
        let selected = self.selected.as_ref() == Some(path);
        let hit = || Hit::Tree(path.clone());
        let on_base = repo.on_base(s);
        let mark = if selected { "› " } else { "  " };
        let mark = if ctx.glyphs.unicode { mark } else { "> " };
        let mark = if selected { mark } else { "  " };
        let mut head = vec![
            Span::styled(mark, t.key_hint()),
            Span::styled(
                format!("{:<20} ", s.name()),
                t.text().add_modifier(Modifier::BOLD),
            ),
        ];
        let mut say = |text: String, style: Style| {
            head.push(Span::styled(text, style));
            head.push(Span::raw("  "));
        };
        if s.gone.is_some() {
            say("missing".into(), Style::new().fg(t.removed));
        }
        if s.tree.locked {
            say("locked".into(), t.dimmed());
        }
        if s.conflicts > 0 {
            say("conflicts".into(), Style::new().fg(t.removed));
        }
        if let Some(o) = s.operation {
            say(o.label().into(), Style::new().fg(t.warn));
        }
        if s.files.is_empty() {
            if s.gone.is_none() {
                say("no changes".into(), t.dimmed());
            }
        } else {
            let (added, removed) = s.lines();
            if added > 0 {
                say(format!("+{added}"), Style::new().fg(t.added));
            }
            if removed > 0 {
                say(format!("-{removed}"), Style::new().fg(t.removed));
            }
            let n = s.files.len();
            let files = if n == 1 { "file" } else { "files" };
            say(format!("{n} {files}"), t.dimmed());
            if s.uncommitted > 0 && !on_base {
                let text = format!("{} not committed", s.uncommitted);
                say(text, Style::new().fg(t.modified));
            }
        }
        if !on_base && (s.ahead > 0 || s.behind > 0) {
            let part = |n: u32, what: &str| (n > 0).then(|| format!("{n} {what}"));
            let parts = [part(s.ahead, "ahead"), part(s.behind, "behind")];
            say(
                parts.into_iter().flatten().collect::<Vec<_>>().join(", "),
                t.dimmed(),
            );
        }
        if let Some((text, well)) = s.merging() {
            say(
                text,
                Style::new().fg(if well { t.added } else { t.removed }),
            );
        }
        if self.here.contains(path) {
            say("open here".into(), t.dimmed());
        }
        let mut line = Line::from(head);
        if selected && ctx.focused {
            line = line.style(Style::new().bg(t.selection_bg));
        }
        out.push((line, hit()));
        for id in self.at_work(path, ctx.state) {
            let Some(a) = ctx.state.agents.get(&id) else {
                continue;
            };
            let style = status_style(t, a.status);
            let mut spans = vec![
                Span::raw("    "),
                Span::styled(format!("{} ", a.status.mark(ctx.glyphs.unicode)), style),
                Span::styled(format!("{}  ", a.name), t.text()),
                Span::styled(format!("{}  ", a.status.label()), style),
            ];
            if a.since > 0 {
                spans.push(Span::styled(
                    format!("{}  ", ago(a.since, now())),
                    t.dimmed(),
                ));
            }
            spans.push(Span::styled(a.detail.clone(), t.dimmed()));
            out.push((Line::from(spans), Hit::Agent(id)));
        }
        for b in &ctx.state.background {
            let trees = self.trees().map(|(_, t)| t.tree.path.as_path());
            if home_of(&b.folder, trees) != Some(path) {
                continue;
            }
            let status = b.status.unwrap_or(AgentStatus::Idle);
            let style = status_style(t, status);
            let label = b.status.map_or("running", AgentStatus::label);
            let spans = vec![
                Span::raw("    "),
                Span::styled(format!("{} ", status.mark(ctx.glyphs.unicode)), style),
                Span::styled(format!("{}  ", b.name), t.text()),
                Span::styled(format!("{label}  "), style),
                Span::styled(format!("{}  ", ago(b.since, now())), t.dimmed()),
                Span::styled("in the background  ", t.dimmed()),
                Span::styled(b.detail.clone(), t.dimmed()),
            ];
            out.push((Line::from(spans), Hit::Also(b.saved())));
        }
        if !selected {
            return;
        }
        if let Some(why) = &s.gone {
            out.push((Line::styled(format!("    {why}"), t.dimmed()), hit()));
        }
        if !s.summary.is_empty() {
            let time = u64::try_from(s.time).unwrap_or(0);
            let when = if time > 0 {
                ago(time, now())
            } else {
                String::new()
            };
            let text = format!("    {}  {}  {when}", s.summary, s.author);
            out.push((Line::styled(text, t.dimmed()), hit()));
        }
        for text in &s.earlier {
            out.push((Line::styled(format!("    {text}"), t.dimmed()), hit()));
        }
        if let more @ 1.. = (s.ahead as usize).saturating_sub(1 + s.earlier.len()) {
            let text = format!("    and {more} earlier");
            out.push((Line::styled(text, t.dimmed()), hit()));
        }
        let edited = s.edited.map(|at| {
            let at = u64::try_from(at).unwrap_or(0);
            format!("edited {} ago", ago(at, now()))
        });
        // The line above ends where the pane does.
        let stands = repo.stands(s).map(|text| match s.merging() {
            Some((merging, _)) => format!("{text}, {merging}"),
            None => text,
        });
        if let Some(text) = stands {
            out.push((Line::styled(format!("    {text}"), t.dimmed()), hit()));
        }
        // Beside the main one, as `shop.worktrees/fix-login`.
        let beside = repo.root.parent().unwrap_or(&repo.root);
        let folder = (!s.main).then(|| {
            let folder = path.strip_prefix(beside).unwrap_or(path);
            folder.display().to_string()
        });
        let about: Vec<String> = [repo.published(s), edited, folder]
            .into_iter()
            .flatten()
            .collect();
        if !about.is_empty() {
            let text = format!("    {}", about.join("  "));
            out.push((Line::styled(text, t.dimmed()), hit()));
        }
        for o in repo.overlaps(s) {
            let style = Style::new().fg(t.modified);
            out.push((Line::styled(format!("    {}", o.says()), style), hit()));
        }
        // The largest changes say most.
        let mut files: Vec<&TreeFile> = s.files.iter().collect();
        files.sort_by_key(|f| std::cmp::Reverse(f.added + f.removed));
        for f in files.iter().take(NAMED) {
            out.push((file_line(f, width, t), hit()));
        }
        if let more @ 1.. = files.len().saturating_sub(NAMED) {
            let text = format!("      and {more} more");
            out.push((Line::styled(text, t.dimmed()), hit()));
        }
    }

    fn keys(&self, t: &Theme) -> Vec<Line<'static>> {
        let line = |keys: &[(&'static str, &'static str)]| {
            let spans = keys.iter().flat_map(|(key, what)| {
                [
                    Span::styled(*key, t.key_hint()),
                    Span::styled(format!(" {what}  "), t.dimmed()),
                ]
            });
            Line::from(spans.collect::<Vec<_>>())
        };
        vec![
            line(&[
                ("enter", "changes"),
                ("o", "open"),
                ("a", "start agent"),
                ("g", "go to agent"),
            ]),
            line(&[
                ("n", "new worktree"),
                ("m", "merge"),
                ("x", "remove"),
                ("+", "add repository"),
                ("-", "take off"),
            ]),
            Line::raw(""),
        ]
    }
}

fn file_line(f: &TreeFile, width: usize, t: &Theme) -> Line<'static> {
    let (letter, color) = match f.status {
        FileStatus::Added | FileStatus::Copied => ("A", t.added),
        FileStatus::Deleted => ("D", t.removed),
        FileStatus::Renamed => ("R", t.info),
        FileStatus::Modified => ("M", t.modified),
    };
    // The end of a long path says which file it is.
    let room = width.saturating_sub(24).max(12);
    let long = f.path.chars().count().saturating_sub(room);
    let path: String = if long > 0 {
        std::iter::once('…')
            .chain(f.path.chars().skip(long + 1))
            .collect()
    } else {
        f.path.clone()
    };
    let mut spans = vec![
        Span::styled(format!("    {letter} "), Style::new().fg(color)),
        Span::styled(format!("{path}  "), t.text()),
    ];
    if f.added > 0 {
        spans.push(Span::styled(
            format!("+{} ", f.added),
            Style::new().fg(t.added),
        ));
    }
    if f.removed > 0 {
        spans.push(Span::styled(
            format!("-{}", f.removed),
            Style::new().fg(t.removed),
        ));
    }
    Line::from(spans)
}

impl Pane for WorktreesPane {
    fn kind(&self) -> PaneKind {
        PaneKind::Worktrees
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, ctx: &RenderCtx<'_>) {
        let t = ctx.theme;
        self.area = area;
        if self.current().is_none() {
            // The one that is open, else the first. The open repository is listed first: until
            // it is read, nothing is selected, or keys would go to another one.
            let read = self.repos.first().is_some_and(|r| r.trees.is_some());
            let open = self.trees().find(|(_, s)| self.here.contains(&s.tree.path));
            let first = open.or_else(|| self.trees().next()).filter(|_| read);
            self.selected = first.map(|(_, s)| s.tree.path.clone());
        }
        let selected = self.selected.clone();
        self.agent = selected.and_then(|p| self.at_work(&p, ctx.state).first().copied());
        let mut head = self.keys(t);
        head.truncate(usize::from(area.height));
        let mut lines: Vec<(Line<'static>, Hit)> = Vec::new();
        for r in self.repos.iter() {
            if !lines.is_empty() {
                lines.push((Line::raw(""), Hit::None));
            }
            let trees = match &r.trees {
                Some(Ok(trees)) => Ok(trees),
                Some(Err(e)) => Err(format!("  it cannot be read: {e}")),
                None => Err("  reading…".to_string()),
            };
            let name = r.root.file_name().unwrap_or(r.root.as_os_str());
            let title = vec![
                Span::styled(format!("{}  ", name.to_string_lossy()), t.heading()),
                Span::styled(super::welcome::tilde(&r.root), t.dimmed()),
            ];
            lines.push((Line::from(title), Hit::None));
            match trees {
                Ok(trees) => {
                    for s in &trees.trees {
                        self.tree_lines(trees, s, usize::from(area.width), ctx, &mut lines);
                    }
                }
                Err(e) => lines.push((Line::styled(e, t.dimmed()), Hit::None)),
            }
        }
        if self.repos.is_empty() {
            let text = "Press + to add a repository: its worktrees show here.";
            lines.push((Line::styled(text, t.text()), Hit::None));
        }
        // The selected one stays in sight, with as much of it as fits.
        let height = usize::from(area.height).saturating_sub(head.len());
        let of = |hit: &Hit| matches!((hit, &self.selected), (Hit::Tree(p), Some(s)) if p == s);
        if let Some(top) = lines.iter().position(|(_, h)| of(h)) {
            let end = lines.iter().rposition(|(_, h)| of(h)).unwrap_or(top) + 1;
            self.scroll = self.scroll.max(end.saturating_sub(height)).min(top);
        }
        self.scroll = self.scroll.min(lines.len().saturating_sub(height));
        self.first_y = area.y + head.len() as u16;
        let seen = lines.into_iter().skip(self.scroll).take(height);
        let (seen, hits): (Vec<_>, Vec<_>) = seen.unzip();
        self.hits = hits;
        head.extend(seen);
        Paragraph::new(head).render(area, buf);
    }

    fn handle_key(&mut self, key: Key) -> PaneOutcome {
        if key.mods.ctrl || key.mods.alt || key.mods.cmd {
            return PaneOutcome::Ignored;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::Char('+') => {
                return PaneOutcome::Action(Action::OpenPrompt {
                    kind: PromptKind::AddRepo,
                    text: String::new(),
                });
            }
            KeyCode::Char('g') => {
                if let Some(id) = self.agent {
                    return PaneOutcome::Action(Action::FocusPane(id));
                }
            }
            KeyCode::Char('-') if self.current().is_none() => {
                // One that cannot be read has no worktree to select.
                let bad = self.repos.iter().find(|r| matches!(r.trees, Some(Err(_))));
                if let Some(r) = bad {
                    let drop = TreeCommand::DropRepo(r.root.clone());
                    return PaneOutcome::Action(Action::Tree(drop));
                }
            }
            KeyCode::Enter | KeyCode::Char('o' | 'a' | 'n' | 'm' | 'x' | '-') => {
                let Some((repo, s)) = self.current() else {
                    return PaneOutcome::Consumed;
                };
                let (root, path) = (repo.root.clone(), s.tree.path.clone());
                return PaneOutcome::Action(match key.code {
                    KeyCode::Char('n') => Action::OpenPrompt {
                        kind: PromptKind::NewTree { root },
                        text: String::new(),
                    },
                    KeyCode::Char('-') => Action::Tree(TreeCommand::DropRepo(root)),
                    KeyCode::Char('x') => Action::Tree(TreeCommand::AskRemove(root, path)),
                    KeyCode::Char('m') => Action::Tree(TreeCommand::AskMerge(root, path)),
                    KeyCode::Char('a') => Action::Tree(TreeCommand::AskAgent(path)),
                    KeyCode::Char('o') => Action::OpenWorkspace(path),
                    _ => Action::OpenDiff(DiffTarget::Tree(path)),
                });
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn handle_mouse(&mut self, mouse: Mouse, clicks: u8) -> PaneOutcome {
        match mouse.kind {
            MouseKind::ScrollUp => self.step(-1),
            MouseKind::ScrollDown => self.step(1),
            MouseKind::Down(MouseButton::Left) if mouse.y >= self.first_y => {
                let hit = self.hits.get(usize::from(mouse.y - self.first_y));
                match hit.cloned() {
                    Some(Hit::Agent(id)) => return PaneOutcome::Action(Action::FocusPane(id)),
                    Some(Hit::Also(a)) => return PaneOutcome::Action(Action::OpenAgent(a)),
                    Some(Hit::Tree(path)) => {
                        self.selected = Some(path.clone());
                        // One click selects, a double click shows what it changed.
                        if clicks >= 2 {
                            let target = DiffTarget::Tree(path);
                            return PaneOutcome::Action(Action::OpenDiff(target));
                        }
                    }
                    _ => {}
                }
            }
            _ => return PaneOutcome::Ignored,
        }
        PaneOutcome::Consumed
    }

    fn on_message(&mut self, msg: PaneMsg) -> PaneOutcome {
        match msg {
            PaneMsg::Trees { repos, here } => {
                self.repos = repos;
                self.here = here;
                PaneOutcome::Consumed
            }
            _ => PaneOutcome::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn draw(p: &mut WorktreesPane) {
        let theme = Theme::new(hefest_core::config::ThemeName::Dark, true);
        let glyphs = crate::theme::Glyphs::unicode();
        let keys = hefest_tui_state::keymap::Keymap::defaults();
        let state = AppState::new(Default::default(), keys);
        let ctx = RenderCtx {
            focused: true,
            theme: &theme,
            glyphs: &glyphs,
            state: &state,
        };
        let area = Rect::new(0, 0, 80, 20);
        p.render(area, &mut Buffer::empty(area), &ctx);
    }

    fn repo(name: &str, read: bool) -> RepoView {
        let root = PathBuf::from(name);
        let tree = hefest_core::model::git::Worktree {
            path: root.clone(),
            branch: Some("main".into()),
            head: String::new(),
            bare: false,
            locked: false,
        };
        let trees = RepoTrees {
            remote: false,
            name: name.into(),
            root: root.clone(),
            base: Some("main".into()),
            trees: vec![TreeState::new(tree, true)],
        };
        RepoView {
            root,
            trees: read.then_some(Ok(trees)),
        }
    }

    #[test]
    fn a_small_repository_read_first_is_not_selected_for_the_open_one() {
        let mut p = WorktreesPane::new();
        let show = |p: &mut WorktreesPane, open_is_read| {
            p.on_message(PaneMsg::Trees {
                repos: Arc::new(vec![repo("open", open_is_read), repo("small", true)]),
                here: vec!["open".into()],
            });
            draw(p);
        };
        show(&mut p, false);
        assert_eq!(p.selected, None);
        show(&mut p, true);
        assert_eq!(p.selected, Some("open".into()));
        // What the user chose stays.
        p.step(1);
        show(&mut p, true);
        assert_eq!(p.selected, Some("small".into()));
    }
}
