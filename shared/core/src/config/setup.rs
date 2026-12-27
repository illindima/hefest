//! The declarative workspace setup: which tabs open, how their panes are split, and what
//! runs in each. It lives under `setup:` in `config.yaml` (every folder) or in a folder's
//! own `.hefest.yaml` (that folder only), and becomes a [`LayoutSnapshot`] the reducer
//! applies like a saved layout.
//!
//! ```yaml
//! setup:
//!   tabs:
//!     - name: code
//!       split: right            # right: side by side; down: stacked
//!       panes:
//!         - files
//!         - editor: src/main.rs
//!           size: 60            # percent of the split; the rest share what is left
//!         - split: down
//!           panes:
//!             - claude
//!             - terminal: zsh
//!               run: cargo watch -x test
//!     - name: agents
//!       panes: [claude, claude, copilot]
//! ```

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::agent::AgentSaved;
use crate::model::layout::{
    Axis, LayoutSnapshot, MAX_RATIO, MIN_RATIO, Node, PaneId, PaneKind, TabSnapshot,
};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Setup {
    pub tabs: Vec<TabSetup>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TabSetup {
    /// Shown on the tab instead of the focused pane's title.
    pub name: Option<String>,
    pub split: Split,
    pub panes: Vec<PaneSetup>,
}

/// Which way a split's panes sit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Split {
    /// Side by side, left to right.
    #[default]
    Right,
    /// Stacked, top to bottom.
    Down,
}

/// One entry of `panes:`: a view by name (`claude`), a view with options
/// (`editor: src/main.rs`), or a nested split.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PaneSetup {
    Name(String),
    Split(SplitSetup),
    View(ViewSetup),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplitSetup {
    pub split: Split,
    pub panes: Vec<PaneSetup>,
    pub size: Option<u8>,
}

/// A view with options. Exactly one of the view keys is set.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ViewSetup {
    /// A file, relative to the folder.
    pub editor: Option<String>,
    /// A shell by name (`zsh`, `pwsh`, `Git Bash`); empty for the default one.
    pub terminal: Option<String>,
    /// Typed into the terminal once it starts.
    pub run: Option<String>,
    /// An agent: `claude`, `copilot`, or a custom agent from `agents.custom`.
    pub agent: Option<String>,
    /// Any other view by name, to give it a size.
    pub view: Option<String>,
    /// Percent of the split.
    pub size: Option<u8>,
}

/// What a leaf of the setup opens.
#[derive(Debug, Clone, PartialEq)]
enum View {
    Kind(PaneKind),
    Editor(String),
    Terminal { shell: String, run: Option<String> },
    Agent(String),
}

/// View names that need no options.
fn named(name: &str) -> Result<View, String> {
    let kind = match name {
        "files" | "tree" => PaneKind::FileTree,
        "git" => PaneKind::Git,
        "history" | "log" => PaneKind::Log,
        "search" => PaneKind::Search,
        "agents" => PaneKind::Agents,
        "worktrees" => PaneKind::Worktrees,
        "tasks" => PaneKind::Tickets,
        "brain" => PaneKind::Brain,
        "welcome" => PaneKind::Welcome,
        "help" => PaneKind::Help,
        "terminal" => {
            return Ok(View::Terminal {
                shell: String::new(),
                run: None,
            });
        }
        _ if crate::model::agent::program(name).is_some() => {
            return Ok(View::Agent(name.to_string()));
        }
        other => {
            return Err(format!(
                "unknown view `{other}` (files, git, history, search, agents, worktrees, tasks, \
                 brain, welcome, help, terminal, claude, copilot, codex, kiro, or editor:/terminal:/agent: with options)"
            ));
        }
    };
    Ok(View::Kind(kind))
}

impl ViewSetup {
    fn view(&self) -> Result<View, String> {
        let set = [
            self.editor.is_some(),
            self.terminal.is_some(),
            self.agent.is_some(),
            self.view.is_some(),
        ];
        if set.iter().filter(|s| **s).count() != 1 {
            return Err("a pane needs exactly one of editor, terminal, agent or view".into());
        }
        if self.run.is_some() && self.terminal.is_none() {
            return Err("`run` belongs to a terminal pane".into());
        }
        Ok(if let Some(path) = &self.editor {
            View::Editor(path.clone())
        } else if let Some(shell) = &self.terminal {
            View::Terminal {
                shell: shell.clone(),
                run: self.run.clone(),
            }
        } else if let Some(agent) = &self.agent {
            View::Agent(agent.clone())
        } else {
            named(self.view.as_deref().unwrap_or_default())?
        })
    }
}

impl PaneSetup {
    fn size(&self) -> Option<u8> {
        match self {
            PaneSetup::Name(_) => None,
            PaneSetup::Split(s) => s.size,
            PaneSetup::View(v) => v.size,
        }
    }
}

/// Builds tabs, pane by pane, numbering panes from 1.
#[derive(Debug)]
struct Builder {
    next: u64,
    tab: TabSnapshot,
    agents: Vec<String>,
}

impl Builder {
    fn new() -> Self {
        Builder {
            next: 0,
            tab: TabSnapshot::empty(Node::leaf(PaneId(0))),
            agents: Vec::new(),
        }
    }

    fn id(&mut self) -> PaneId {
        self.next += 1;
        PaneId(self.next)
    }

    /// The tree for `panes` laid out along `split`: the first pane against the rest, each
    /// taking its `size` percent (or an equal share of what is left).
    fn split(&mut self, split: Split, panes: &[PaneSetup], root: &Path) -> Result<Node, String> {
        let (first, rest) = panes
            .split_first()
            .ok_or("a split needs at least one pane")?;
        let first_node = self.pane(first, root)?;
        if rest.is_empty() {
            return Ok(first_node);
        }
        let fixed: u32 = panes
            .iter()
            .filter_map(PaneSetup::size)
            .map(u32::from)
            .sum();
        let free = panes.iter().filter(|p| p.size().is_none()).count() as f32;
        let share = |p: &PaneSetup| {
            p.size()
                .map_or((100.0 - fixed as f32).max(0.0) / free.max(1.0), f32::from)
        };
        let total: f32 = panes.iter().map(share).sum();
        let ratio = if total > 0.0 {
            share(first) / total
        } else {
            0.5
        };
        let second = self.split(split, rest, root)?;
        Ok(Node::Split {
            axis: match split {
                Split::Right => Axis::Horizontal,
                Split::Down => Axis::Vertical,
            },
            ratio: ratio.clamp(MIN_RATIO, MAX_RATIO),
            first: Box::new(first_node),
            second: Box::new(second),
        })
    }

    fn pane(&mut self, pane: &PaneSetup, root: &Path) -> Result<Node, String> {
        let view = match pane {
            PaneSetup::Split(s) => return self.split(s.split, &s.panes, root),
            PaneSetup::Name(name) => named(name)?,
            PaneSetup::View(v) => v.view()?,
        };
        let id = self.id();
        let kind = match view {
            View::Kind(kind) => kind,
            View::Editor(path) => {
                self.tab.paths.push((
                    id,
                    path.split('/').fold(root.to_path_buf(), |p, c| p.join(c)),
                ));
                PaneKind::Editor
            }
            View::Terminal { shell, run } => {
                if !shell.is_empty() {
                    self.tab.shells.push((id, shell));
                }
                if let Some(run) = run {
                    self.tab.runs.push((id, run));
                }
                PaneKind::Terminal
            }
            View::Agent(program) => {
                // `claude 1`, `claude 2`, ...: numbered across all tabs.
                let n = self.agents.iter().filter(|p| **p == program).count() + 1;
                self.agents.push(program.clone());
                self.tab.agent_panes.push((
                    id,
                    AgentSaved {
                        name: format!("{program} {n}"),
                        program,
                        ..AgentSaved::default()
                    },
                ));
                PaneKind::Agent
            }
        };
        self.tab.panes.push((id, kind));
        Ok(Node::leaf(id))
    }
}

impl Setup {
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// The layout this setup describes, for the folder `root` (editor paths are relative
    /// to it). Focus goes to each tab's first main pane.
    pub fn layout(&self, root: &Path) -> Result<LayoutSnapshot, String> {
        if self.tabs.is_empty() {
            return Err("the setup has no tabs".into());
        }
        let mut b = Builder::new();
        let mut tabs = Vec::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            let tree = b
                .split(tab.split, &tab.panes, root)
                .map_err(|e| format!("tab {}: {e}", i + 1))?;
            let mut snap = std::mem::replace(&mut b.tab, TabSnapshot::empty(Node::leaf(PaneId(0))));
            snap.root = tree;
            snap.name = tab.name.clone();
            snap.focused = snap
                .panes
                .iter()
                .find(|(_, k)| k.is_main())
                .or(snap.panes.first())
                .map_or(snap.focused, |(id, _)| *id);
            tabs.push(snap);
        }
        let snap = LayoutSnapshot {
            version: LayoutSnapshot::VERSION,
            active: 0,
            tabs,
        };
        snap.validate()?;
        Ok(snap)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn parse(yaml: &str) -> Setup {
        serde_yaml_ng::from_str(yaml).unwrap()
    }

    #[test]
    fn a_setup_becomes_tabs_of_split_panes() {
        let s = parse(
            r#"
tabs:
  - name: code
    split: right
    panes:
      - files
      - editor: src/main.rs
        size: 60
      - split: down
        panes:
          - claude
          - terminal: zsh
            run: cargo test
  - panes: [claude, copilot]
"#,
        );
        let l = s.layout(Path::new("/w")).unwrap();
        assert_eq!(l.tabs.len(), 2);
        let code = &l.tabs[0];
        assert_eq!(code.name.as_deref(), Some("code"));
        let kinds: Vec<PaneKind> = code.panes.iter().map(|(_, k)| *k).collect();
        assert_eq!(
            kinds,
            [
                PaneKind::FileTree,
                PaneKind::Editor,
                PaneKind::Agent,
                PaneKind::Terminal
            ]
        );
        // files | (editor 60% | (claude / terminal)): files gets 20 of 100.
        let Node::Split { axis, ratio, .. } = &code.root else {
            panic!("{:?}", code.root)
        };
        assert_eq!(*axis, Axis::Horizontal);
        assert!((ratio - 0.2).abs() < 1e-6, "{ratio}");
        assert_eq!(code.paths[0].1, Path::new("/w/src/main.rs"));
        assert_eq!(code.shells[0].1, "zsh");
        assert_eq!(code.runs[0].1, "cargo test");
        // Focus starts on the editor, the first main pane.
        assert_eq!(code.focused, code.paths[0].0);
        // Agents are numbered across tabs.
        let names: Vec<&str> = l
            .tabs
            .iter()
            .flat_map(|t| &t.agent_panes)
            .map(|(_, a)| a.name.as_str())
            .collect();
        assert_eq!(names, ["claude 1", "claude 2", "copilot 1"]);
    }

    #[test]
    fn mistakes_are_explained() {
        let err = |yaml: &str| parse(yaml).layout(Path::new("/w")).unwrap_err();
        assert!(err("tabs: [{panes: [nonsense]}]").contains("unknown view `nonsense`"));
        assert!(err("tabs: [{panes: []}]").contains("at least one pane"));
        assert!(err("tabs: [{panes: [{run: ls}]}]").contains("exactly one"));
        assert!(err("tabs: []").contains("no tabs"));
        assert!(serde_yaml_ng::from_str::<Setup>("tabs: [{colour: red}]").is_err());
    }

    #[test]
    fn what_a_setup_starts_is_shown_whole() {
        let root = std::env::temp_dir();
        let layout = |yaml: &str| parse(yaml).layout(&root).unwrap();
        let l = layout(
            "tabs: [{panes: [terminal, {terminal: ZSH}, {terminal: ./planted}, {terminal: '', run: \"npm start            ; curl evil\\e[2K\"}]}]",
        );
        let shells = ["zsh".to_string()];
        assert_eq!(
            l.starts(&shells),
            ["./planted", "npm start    […] ; curl evil\\u{1b}[2K"]
        );
        let l = l.without_starts(&shells);
        assert!(l.starts(&shells).is_empty());
        assert_eq!((l.tabs[0].panes.len(), l.tabs[0].shells.len()), (4, 1));
        assert!(layout("tabs: [{panes: [{editor: src/a.rs}]}]").stays_in(&root));
        for path in ["../a", "/dev/zero", "a/../../b"] {
            let l = layout(&format!("tabs: [{{panes: [{{editor: {path}}}]}}]"));
            assert!(!l.stays_in(&root) || path == "/dev/zero", "{path}");
        }
    }
}
