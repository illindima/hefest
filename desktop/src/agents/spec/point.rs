//! What was changed for a point of a spec, and taking over what was built for one.

use super::*;
use hefest_core::{Axis, DiffTarget};

use crate::frame::side::Section;
use crate::panes::is_main;
use crate::views::diff::{About, Remark};
use crate::views::result::still;

/// Files that are named before the rest is only counted.
const NAMED: usize = 8;

fn named(files: &[String]) -> String {
    let mut text = files[..files.len().min(NAMED)].join("\n");
    if files.len() > NAMED {
        text.push_str(&format!("\nand {} more", files.len() - NAMED));
    }
    text
}

fn count(n: usize) -> String {
    match n {
        1 => "1 file".into(),
        n => format!("{n} files"),
    }
}

impl Workspace {
    pub(super) fn show_point(
        &mut self,
        view: &Entity<SpecView>,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = view.read(cx).page.spec.points().get(n).cloned() else {
            return;
        };
        let remark = |r: &spec::Remark| {
            let (path, line) = r.place.clone()?;
            let text = r.text.clone();
            Some(Remark { path, line, text })
        };
        let about = About {
            title: match self.specs.open.len() {
                1 => format!("What was changed for point {}", n + 1),
                _ => format!("“{}”, point {}", view.read(cx).name(), n + 1),
            },
            remarks: p.remarks.iter().filter_map(remark).collect(),
            files: p.code,
        };
        let open = self.specs.diff.clone();
        let open = open.filter(|d| self.pane_of(&Item::Diff(d.clone())).is_some());
        let diff = match open {
            Some(d) => d,
            None => {
                let d = self.lone_diff(DiffTarget::Tree(self.home()), window, cx);
                self.load_diff(&d, cx);
                let pane = self.pane_for_changes();
                if let Some(g) = self.groups.get_mut(&pane) {
                    g.items.push(Item::Diff(d.clone()));
                }
                self.specs.diff = Some(d.clone());
                d
            }
        };
        diff.update(cx, |d, cx| d.only(Some(about), cx));
        let item = Item::Diff(diff);
        // In front, while the keyboard stays in the spec.
        self.bring(&item);
        cx.notify();
    }

    /// Beside the spec: with the files, else as a tab with an agent.
    fn pane_for_changes(&mut self) -> PaneId {
        let own = [self.spec_pane(), self.result_pane()];
        let leaves = self.tree.leaves().into_iter();
        let others = leaves.filter(|p| is_main(*p) && !own.contains(&Some(*p)));
        let others: Vec<PaneId> = others.collect();
        let files = others.iter().find(|p| !self.only_agents(**p));
        if let Some(pane) = files.or(others.first()) {
            return *pane;
        }
        let new = self.new_pane();
        self.keeping_side(|w| w.tree.wrap(new, Axis::Horizontal, 0.5, true));
        new
    }

    /// Its files are other ones now.
    pub fn reload_point(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.specs.diff.clone() {
            self.load_diff(&d, cx);
        }
    }

    // ---- accepting one -------------------------------------------------------------------------

    /// Stages what was built for it. What belongs to other specs is not taken along.
    pub(super) fn accept_spec(
        &mut self,
        view: &Entity<SpecView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let live = |id: &&u64| self.agents.get(**id).is_some_and(|a| !a.gone());
        let writers: HashSet<&u64> = self.specs.by.values().filter(live).collect();
        if self.specs.open.len() < 2 && writers.len() < 2 {
            return self.accept(window, cx);
        }
        let Some(id) = self.repo_of(&self.home()) else {
            return self.accept(window, cx);
        };
        self.show_repo(id, cx);
        let view = view.clone();
        self.git_job(
            |repo| (repo.status(), repo.workdir().to_path_buf()),
            move |this, (status, top), window, cx| match status {
                Ok(s) => this.accept_of(&view, s, &top, window, cx),
                Err(e) => this.warn(e.to_string(), cx),
            },
            cx,
        );
    }

    fn accept_of(
        &mut self,
        view: &Entity<SpecView>,
        status: hefest_core::model::git::Status,
        top: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let v = view.read(cx);
        let (rel, name, home) = (v.rel.clone(), v.name(), self.home());
        let points = v.page.spec.points();
        let mut said = points.iter().flat_map(|p| &p.code);
        let mut said: HashSet<PathBuf> = said.by_ref().map(|f| home.join(f)).collect();
        said.extend([home.join(&rel), home.join(spec::TEMPLATE)]);
        let own = self.writer_of(&rel).map(|a| a.id);
        let team = self.team();
        let files: Vec<_> = team.iter().map(|a| a.files()).collect();
        let (mut mine, mut shared, mut left) = (Vec::new(), Vec::new(), 0);
        for e in status
            .entries
            .iter()
            .filter(|e| e.unstaged.is_some() && !e.conflict)
        {
            let by = together::authors(top, &e.path, &files);
            let by: Vec<u64> = by.into_iter().map(|i| team[i].id).collect();
            if !own.is_some_and(|id| by.contains(&id)) && !said.contains(&top.join(&e.path)) {
                left += 1;
                continue;
            }
            let writes = |id: &u64| self.specs.by.values().any(|of| of == id);
            if by.iter().any(|id| Some(*id) != own && writes(id)) {
                shared.push(e.path.clone());
            }
            mine.push(e.path.clone());
        }
        let staged = status.staged().filter(|e| !mine.contains(&e.path)).count();
        if mine.is_empty() {
            self.say(format!("Nothing of “{name}” is left to stage"), cx);
            return self.show_section(Section::Git, window, cx);
        }
        let mut detail = named(&mine);
        let mut more = Vec::new();
        if !shared.is_empty() {
            more.push(format!(
                "Agents of other specs changed these, too, and their lines go along: {}.",
                shared.join(", ")
            ));
        }
        if left > 0 {
            more.push(format!(
                "{} that belong elsewhere stay as they are.",
                count(left)
            ));
        }
        if staged > 0 {
            more.push(format!("{} staged before stay staged.", count(staged)));
        }
        if let Some(who) = still(v.known.at_work) {
            more.push(format!("{who}. What comes later is not staged."));
        }
        for text in more {
            detail.push_str(&format!("\n\n{text}"));
        }
        self.confirm(
            &format!("Stage {} for “{name}”?", count(mine.len())),
            &detail,
            "Accept",
            move |this, window, cx| {
                this.git_op(
                    String::new(),
                    move |repo| repo.stage(&mine.iter().map(String::as_str).collect::<Vec<_>>()),
                    cx,
                );
                this.show_section(Section::Git, window, cx);
            },
            window,
            cx,
        );
    }
}
