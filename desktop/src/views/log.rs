//! Commit history in a tab, with its graph.

use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, Focusable, Hsla, KeyDownEvent, MouseButton,
    PathBuilder, Pixels, ScrollStrategy, UniformListScrollHandle, Window, canvas, div, point,
    prelude::*, px, uniform_list,
};
use hefest_core::model::agent::ago;
use hefest_core::model::git::{Commit, GraphBuilder, short};

use crate::base::theme::Theme;
use crate::base::ui::{button, chip};

pub const PAGE: usize = 200;

pub enum LogEvent {
    /// Load commits after this many.
    More(usize),
    Open(String),
}

pub struct LogView {
    commits: Vec<Commit>,
    graph: Vec<String>,
    builder: GraphBuilder,
    /// The repository it is of (`Each`).
    pub repo: u64,
    /// Every branch, not only this one.
    pub all: bool,
    loading: bool,
    end: bool,
    selected: usize,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    theme: Theme,
}

impl EventEmitter<LogEvent> for LogView {}

impl Focusable for LogView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl LogView {
    pub fn new(repo: u64, theme: Theme, cx: &mut Context<Self>) -> Self {
        Self {
            commits: Vec::new(),
            graph: Vec::new(),
            builder: GraphBuilder::new(),
            repo,
            all: false,
            loading: false,
            end: false,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Shows the history of this repository from now on.
    pub fn of(&mut self, repo: u64, cx: &mut Context<Self>) {
        if self.repo != repo {
            self.repo = repo;
            self.selected = 0;
            self.reload(cx);
        }
    }

    /// Starts over from the newest commit.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.end = false;
        cx.emit(LogEvent::More(0));
        cx.notify();
    }

    pub fn page(&mut self, skip: usize, commits: Vec<Commit>, cx: &mut Context<Self>) {
        self.loading = false;
        if skip == 0 {
            self.commits.clear();
            self.graph.clear();
            self.builder = GraphBuilder::new();
        } else if skip != self.commits.len() {
            return;
        }
        self.end = commits.len() < PAGE;
        for c in commits {
            self.graph.push(self.builder.row(&c));
            self.commits.push(c);
        }
        self.selected = self.selected.min(self.commits.len().saturating_sub(1));
        cx.notify();
    }

    pub fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.commits.len().saturating_sub(1);
        match e.keystroke.key.as_str() {
            "up" => self.selected = self.selected.saturating_sub(1),
            "down" => self.selected = (self.selected + 1).min(last),
            "enter" => {
                if let Some(c) = self.commits.get(self.selected) {
                    cx.emit(LogEvent::Open(c.oid.clone()));
                }
            }
            _ => return,
        }
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.stop_propagation();
        cx.notify();
    }

    fn links(&self, i: usize) -> Vec<Link> {
        let above = i.checked_sub(1).map(|i| {
            let going_on = !self.commits[i].parents.is_empty();
            (self.graph[i].as_str(), going_on)
        });
        links(&self.graph[i], above, !self.commits[i].parents.is_empty())
    }

    fn row(&self, i: usize, now: u64, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = &self.commits[i];
        let oid = c.oid.clone();
        div()
            .id(i)
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .h(px(t.size.row))
            .px_4()
            .when(i == self.selected, |d| d.bg(t.active))
            .hover(|d| d.bg(t.hover))
            .child(graph(self.links(i), t))
            .children(c.refs.iter().map(|r| {
                let color = if r.starts_with("tag: ") {
                    t.modified
                } else if r.starts_with("HEAD") {
                    t.added
                } else {
                    t.steel
                };
                let name = r.trim_start_matches("tag: ");
                chip(name.trim_start_matches("HEAD -> ").to_string(), color, t)
            }))
            .child(div().flex_1().min_w_0().truncate().child(c.summary.clone()))
            .child(
                div()
                    .flex_none()
                    .max_w(px(140.))
                    .truncate()
                    .text_color(t.dim)
                    .child(c.author.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(36.))
                    .text_color(t.dim)
                    .child(ago(u64::try_from(c.time).unwrap_or(0), now)),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(t.size.mono)
                    .text_size(px(t.size.small))
                    .text_color(t.faint)
                    .child(short(&c.oid).to_string()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = i;
                window.focus(&this.focus, cx);
                cx.emit(LogEvent::Open(oid.clone()));
            }))
    }
}

/// A stroke of the graph in one row, in the column `.0`.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Link {
    /// The commit, with a line from above and one to below.
    Dot(usize, bool, bool),
    Pass(usize),
    /// Another branch comes in from above, or goes off below.
    Join(usize),
    Fork(usize),
}

/// Reads a row of `GraphBuilder`: two characters a column, made for a terminal. `above` is
/// the row before and whether its commit has a parent.
fn links(row: &str, above: Option<(&str, bool)>, parents: bool) -> Vec<Link> {
    let from_above = |column: usize| {
        above.is_some_and(|(row, going_on)| match row.chars().nth(column * 2) {
            Some('●') => going_on,
            c => matches!(c, Some('│' | '╮' | '╭' | '┼')),
        })
    };
    let cells = row.chars().step_by(2).enumerate();
    cells
        .filter_map(|(i, c)| match c {
            '●' => Some(Link::Dot(i, from_above(i), parents)),
            '│' | '┼' => Some(Link::Pass(i)),
            '╯' | '╰' => Some(Link::Join(i)),
            '╮' | '╭' => Some(Link::Fork(i)),
            _ => None,
        })
        .collect()
}

/// With more branches side by side than this, the others share the last column: what the commits
/// say needs the room.
const LANES: usize = 10;

/// The same with no more columns than there is room for.
fn squeezed(links: Vec<Link>) -> Vec<Link> {
    let last = LANES - 1;
    let mut out: Vec<Link> = Vec::new();
    for l in links {
        let l = match l {
            Link::Dot(i, up, down) => Link::Dot(i.min(last), up, down),
            Link::Pass(i) => Link::Pass(i.min(last)),
            Link::Join(i) => Link::Join(i.min(last)),
            Link::Fork(i) => Link::Fork(i.min(last)),
        };
        if !out.contains(&l) {
            out.push(l);
        }
    }
    // Lines within the last column have nowhere to go.
    if out
        .iter()
        .any(|l| matches!(l, Link::Dot(i, ..) if *i == last))
    {
        out.retain(|l| !matches!(l, Link::Join(i) | Link::Fork(i) if *i == last));
    }
    out
}

fn graph(links: Vec<Link>, t: Theme) -> impl IntoElement {
    const LANE: f32 = 14.;
    let links = squeezed(links);
    let at = |l: &Link| match *l {
        Link::Dot(i, ..) | Link::Pass(i) | Link::Join(i) | Link::Fork(i) => i,
    };
    let lanes = links.iter().map(at).max().unwrap_or(0) + 1;
    let dot = links.iter().find(|l| matches!(l, Link::Dot(..)));
    let dot = dot.map_or(0, at);
    let color = move |lane: usize| -> Hsla {
        if lane + 1 == LANES {
            return t.faint;
        }
        [t.steel, t.added, t.modified, t.removed][lane % 4].opacity(0.9)
    };
    let paint = move |b: Bounds<Pixels>, window: &mut Window| {
        let x = |lane: usize| b.left() + px((lane as f32 + 0.5) * LANE);
        let (top, mid, bottom) = (b.top(), b.center().y, b.bottom());
        let mut stroke = |lane: usize, points: &[gpui::Point<Pixels>], bend: Option<usize>| {
            let mut path = PathBuilder::stroke(px(1.5));
            path.move_to(points[0]);
            for (i, p) in points.iter().enumerate().skip(1) {
                if bend == Some(i) {
                    path.curve_to(*p, point(x(lane), mid));
                } else {
                    path.line_to(*p);
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color(lane));
            }
        };
        for l in &links {
            let i = at(l);
            let side = if i > dot { -px(6.) } else { px(6.) };
            let turn = |end: Pixels, dy: Pixels| {
                [
                    point(x(dot), mid),
                    point(x(i) + side, mid),
                    point(x(i), mid + dy),
                    point(x(i), end),
                ]
            };
            match l {
                Link::Pass(_) => stroke(i, &[point(x(i), top), point(x(i), bottom)], None),
                Link::Join(_) => stroke(i, &turn(top, -px(6.)), Some(2)),
                Link::Fork(_) => stroke(i, &turn(bottom, px(6.)), Some(2)),
                Link::Dot(_, up, down) => {
                    let from = if *up { top } else { mid };
                    let to = if *down { bottom } else { mid };
                    if from != to {
                        stroke(i, &[point(x(i), from), point(x(i), to)], None);
                    }
                }
            }
        }
        let r = px(4.);
        let place = Bounds::centered_at(point(x(dot), mid), gpui::size(r * 2., r * 2.));
        window.paint_quad(gpui::fill(place, color(dot).opacity(1.)).corner_radii(r));
    };
    canvas(|_, _, _| (), move |b, (), window, _| paint(b, window))
        .flex_none()
        .w(px(lanes as f32 * LANE))
        .h_full()
}

impl Render for LogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .key_context("Log")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(t.plate)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(t.size.head))
                    .pl_4()
                    .pr_2()
                    .border_b_1()
                    .border_color(t.line)
                    .child(div().flex_1().text_color(t.dim).child(if self.all {
                        "Commits of every branch"
                    } else {
                        "Commits of this branch"
                    }))
                    .child(
                        button("all", "All branches", false, t)
                            .when(self.all, |d| d.bg(t.active))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.all = !this.all;
                                this.reload(cx);
                            })),
                    ),
            )
            .when(self.commits.is_empty(), |d| {
                let text = if self.loading {
                    "Loading…"
                } else {
                    "No commits yet"
                };
                d.child(div().p_4().text_color(t.dim).child(text))
            })
            .child(
                uniform_list(
                    "commits",
                    self.commits.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        if range.end + 40 > this.commits.len() && !this.end && !this.loading {
                            this.loading = true;
                            cx.emit(LogEvent::More(this.commits.len()));
                        }
                        let now = hefest_sys::now();
                        range.map(|i| this.row(i, now, cx)).collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_join_the_commits_of_neighbouring_rows() {
        let rows = ["●─╮", "│ ●", "● │", "●─╯"];
        let of = |i: usize| {
            let above = i.checked_sub(1).map(|a| (rows[a], true));
            links(rows[i], above, i < 3)
        };
        assert_eq!(of(0), [Link::Dot(0, false, true), Link::Fork(1)]);
        assert_eq!(of(1), [Link::Pass(0), Link::Dot(1, true, true)]);
        assert_eq!(of(2), [Link::Dot(0, true, true), Link::Pass(1)]);
        assert_eq!(of(3), [Link::Dot(0, true, false), Link::Join(1)]);
        // Below a first commit starts another history.
        assert_eq!(
            links("●", Some(("●", false)), true),
            [Link::Dot(0, false, true)]
        );
    }

    #[test]
    fn many_branches_leave_room_for_the_words() {
        let last = LANES - 1;
        let mut row = vec![Link::Dot(0, true, true)];
        row.extend((1..60).map(Link::Pass));
        row.push(Link::Join(60));
        let row = squeezed(row);
        assert_eq!(row.len(), LANES + 1);
        assert!(row.ends_with(&[Link::Pass(last), Link::Join(last)]));
        let far = squeezed(vec![
            Link::Pass(0),
            Link::Dot(40, true, true),
            Link::Fork(41),
        ]);
        assert_eq!(far, [Link::Pass(0), Link::Dot(last, true, true)]);
    }
}
