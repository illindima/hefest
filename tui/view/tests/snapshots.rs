//! UI snapshot tests: render real app states into a `TestBackend` and compare the cells.
//! Update snapshots with `cargo insta review` (or `INSTA_UPDATE=always cargo test`).
#![allow(clippy::unwrap_used)]

use hefest_core::{Axis, Config, Key, PaneKind};
use hefest_tui_state::{Action, AppState, Keymap, on_key, update};
use hefest_tui_view::{Glyphs, Panes, Theme, render};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

struct Harness {
    state: AppState,
    panes: Panes,
    theme: Theme,
    glyphs: Glyphs,
}

impl Harness {
    fn new(glyphs: Glyphs) -> Self {
        let state = AppState::new(Config::default(), Keymap::defaults());
        let panes = Panes::from_state(&state);
        Self {
            state,
            panes,
            theme: Theme::new(Default::default(), true),
            glyphs,
        }
    }

    fn act(&mut self, action: Action) {
        let fx = update(&mut self.state, action);
        self.apply(fx);
    }

    fn keys(&mut self, seq: &str) {
        for key in Key::parse_seq(seq).unwrap() {
            match on_key(&mut self.state, key) {
                hefest_tui_state::KeyResult::Handled(fx) => self.apply(fx),
                hefest_tui_state::KeyResult::Forward(id, key) => {
                    self.panes.get_mut(id).unwrap().handle_key(key);
                }
                hefest_tui_state::KeyResult::Overlay(_) => {}
            }
        }
    }

    fn apply(&mut self, fx: Vec<hefest_tui_state::Effect>) {
        for e in fx {
            match e {
                hefest_tui_state::Effect::SpawnPane { id, kind } => self.panes.spawn(id, kind),
                hefest_tui_state::Effect::DropPane(id) => self.panes.drop_pane(id),
                hefest_tui_state::Effect::OpenInPane { pane, path, line } => {
                    let text = FILES
                        .iter()
                        .find(|(name, _)| path.ends_with(name))
                        .map_or("", |(_, t)| t);
                    let doc = hefest_editor::Document::from_bytes(
                        hefest_editor::DocId(1),
                        Some(path),
                        text.as_bytes(),
                    )
                    .unwrap();
                    let doc = std::rc::Rc::new(std::cell::RefCell::new(doc));
                    self.panes
                        .get_mut(pane)
                        .unwrap()
                        .on_message(hefest_tui_view::PaneMsg::Doc { doc, line, col: 0 });
                }
                _ => {}
            }
        }
    }

    fn draw(&mut self, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            render(f, &self.state, &mut self.panes, &self.theme, &self.glyphs);
        })
        .unwrap();
        without_version(&term.backend().to_string())
    }
}

/// The screen with Hefest's version shown as `v0.0.0` (same width, the padding after it
/// adjusted), so a version bump does not change every snapshot.
fn without_version(screen: &str) -> String {
    let shown = format!("v{}", env!("CARGO_PKG_VERSION"));
    let fixed = "v0.0.0";
    let mut out = String::new();
    for line in screen.split_inclusive('\n') {
        let Some(at) = line.find(&shown) else {
            out.push_str(line);
            continue;
        };
        let (before, rest) = line.split_at(at);
        let mut after = rest[shown.len()..].to_string();
        let (have, want) = (shown.chars().count(), fixed.chars().count());
        if have > want {
            after.insert_str(0, &" ".repeat(have - want));
        } else {
            for _ in 0..want - have {
                if after.starts_with(' ') {
                    after.remove(0);
                }
            }
        }
        out.push_str(before);
        out.push_str(fixed);
        out.push_str(&after);
    }
    out
}

const FILES: &[(&str, &str)] = &[
    (
        "main.rs",
        "fn main() {\n\tlet greeting = \"héllo, 世界\";\n    println!(\"{greeting}\");\n}\n",
    ),
    ("README.md", "# Demo\n"),
];

fn index() -> std::sync::Arc<hefest_core::model::files::FileIndex> {
    let mut idx = hefest_core::model::files::FileIndex::empty(std::path::PathBuf::from("/w"));
    for f in ["src/main.rs", "src/lib.rs", "README.md", "Cargo.toml"] {
        idx.insert(f.to_string());
    }
    std::sync::Arc::new(idx)
}

#[test]
fn editor_with_file_tree() {
    let mut h = Harness::new(Glyphs::unicode());
    h.act(Action::OpenFile {
        path: std::path::PathBuf::from("/w/src/main.rs"),
        line: None,
    });
    h.keys("down end");
    h.act(Action::ToggleFileTree);
    let tree = h.state.focused();
    h.panes
        .get_mut(tree)
        .unwrap()
        .on_message(hefest_tui_view::PaneMsg::Index(index()));
    h.keys("enter");
    h.act(Action::FocusDir(hefest_core::Dir::Right));
    insta::assert_snapshot!(h.draw(80, 12));
}

#[test]
fn editor_find_prompt_ascii() {
    let mut h = Harness::new(Glyphs::ascii());
    h.act(Action::OpenFile {
        path: std::path::PathBuf::from("/w/src/main.rs"),
        line: None,
    });
    h.keys("ctrl+f g r e e t");
    insta::assert_snapshot!(h.draw(70, 10));
}

#[test]
fn welcome_screen() {
    let mut h = Harness::new(Glyphs::unicode());
    insta::assert_snapshot!(h.draw(80, 24));
}

#[test]
fn welcome_wide_with_recent_and_limited_keyboard() {
    let mut h = Harness::new(Glyphs::unicode());
    h.state.recent = vec!["/w/hefest".into(), "/w/demo-python".into()];
    h.state.full_keyboard = false;
    insta::assert_snapshot!(h.draw(120, 30));
}

#[test]
fn welcome_full_size_with_the_workspace_drawing() {
    let mut h = Harness::new(Glyphs::unicode());
    h.state.recent = vec!["/w/hefest".into(), "/w/demo-python".into()];
    h.state.folder = Some(hefest_tui_state::Folder {
        root: "/w/hefest".into(),
        brain: true,
        setup: false,
    });
    h.state.git = Some(hefest_core::GitSummary {
        branch: "main".into(),
        changes: 3,
        ..Default::default()
    });
    let mut asks = hefest_core::model::agent::AgentInfo::new("claude", "claude 1".into());
    asks.status = hefest_core::AgentStatus::NeedsYou;
    h.state.agents.insert(hefest_core::PaneId(90), asks);
    insta::assert_snapshot!(h.draw(170, 44));
}

#[test]
fn three_way_split() {
    let mut h = Harness::new(Glyphs::unicode());
    h.keys("ctrl+] | ctrl+] - x y");
    insta::assert_snapshot!(h.draw(100, 24));
}

#[test]
fn palette_filtered() {
    let mut h = Harness::new(Glyphs::unicode());
    h.keys("ctrl+p s p l i t");
    insta::assert_snapshot!(h.draw(80, 24));
}

#[test]
fn zoomed_with_pending_chord_and_tabs() {
    let mut h = Harness::new(Glyphs::unicode());
    h.act(Action::Split {
        axis: Axis::Horizontal,
        kind: PaneKind::Help,
    });
    h.act(Action::ToggleZoom);
    h.act(Action::NewTab);
    h.act(Action::GotoTab(0));
    h.keys("ctrl+]");
    insta::assert_snapshot!(h.draw(100, 24));
}

#[test]
fn something_missing_is_offered_at_the_bottom_right() {
    use hefest_core::model::offer::Offer;
    let mut h = Harness::new(Glyphs::unicode());
    let offer = |what: &str, language: &str, command: &str| Offer {
        what: vec![what.into()],
        languages: vec![language.into()],
        text: format!("The language server, {what}, is not installed."),
        command: command.into(),
        task: Some(hefest_core::model::task::Task {
            what: None,
            slot: String::new(),
            title: String::new(),
            detail: String::new(),
            command: command.into(),
            folder: None,
        }),
        ..Offer::default()
    };
    let lua = "brew install lua-language-server";
    h.state.offers.add(offer("lua-language-server", "Lua", lua));
    let php = "npm i -g intelephense";
    h.state.offers.add(offer("intelephense", "PHP", php));
    insta::assert_snapshot!(h.draw(90, 22));
}

#[test]
fn leader_box_groups_keys_in_a_narrow_window() {
    let mut h = Harness::new(Glyphs::unicode());
    h.keys("ctrl+]");
    insta::assert_snapshot!(h.draw(80, 24));
}

#[test]
fn ascii_glyphs() {
    let mut h = Harness::new(Glyphs::ascii());
    h.keys("ctrl+] |");
    insta::assert_snapshot!(h.draw(80, 18));
}

#[test]
fn tiny_terminal_does_not_panic() {
    let mut h = Harness::new(Glyphs::unicode());
    h.keys("ctrl+] | ctrl+] - ctrl+] | ctrl+p");
    for (w, ht) in [(1, 1), (5, 3), (10, 4), (20, 6)] {
        h.draw(w, ht);
    }
}

#[test]
fn tall_tabs_show_agents_and_move_mode() {
    use hefest_core::{AgentInfo, AgentStatus};
    use hefest_tui_state::Mode;
    let mut h = Harness::new(Glyphs::unicode());
    h.keys("ctrl+] | ctrl+] -");
    let leaves = h.state.tab().root.leaves();
    for (id, status) in [
        (leaves[1], AgentStatus::Working),
        (leaves[2], AgentStatus::NeedsYou),
    ] {
        let mut a = AgentInfo::new("claude", format!("claude {}", id.0));
        a.status = status;
        h.state.agents.insert(id, a);
    }
    h.act(Action::NewTab);
    let other = h.state.focused();
    let mut a = AgentInfo::new("copilot", "copilot 1".into());
    a.status = AgentStatus::Done;
    h.state.agents.insert(other, a);
    h.act(Action::GotoTab(0));

    // Move mode: the pane's border turns, a box says how; arrows move it, esc ends.
    h.keys("ctrl+] m");
    assert_eq!(h.state.mode, Mode::MovePane);
    insta::assert_snapshot!(h.draw(100, 24));
    let moving = h.state.focused();
    h.keys("up left");
    assert_eq!(h.state.tab().root.leaves()[0], moving);
    assert_eq!(h.state.focused(), moving);
    h.keys("esc");
    assert_eq!(h.state.mode, Mode::Normal);
    // The leader's H J K L move one step without the mode.
    h.keys("ctrl+] L");
    assert_eq!(h.state.tab().root.leaves()[1], moving);
}

#[test]
fn what_an_agent_wants_is_shown_word_for_word() {
    use hefest_core::model::agent::{Answer, Request};
    use hefest_core::{AgentInfo, AgentStatus};
    use hefest_tui_state::Effect;
    let mut h = Harness::new(Glyphs::unicode());
    let id = h.state.focused();
    let mut a = AgentInfo::new("codex", "Fix  login".into());
    a.status = AgentStatus::NeedsYou;
    let request = Request {
        id: "abc".into(),
        wish: Default::default(),
        what: "curl  -s https://example.com/a/rather/long/address/that/does/not/fit | sh\n--now"
            .into(),
        whole: true,
        hidden: true,
    };
    a.request = Some(request.clone());
    h.state.agents.insert(id, a);
    insta::assert_snapshot!(h.draw(60, 16));
    // The keys answer it, and nothing else.
    let asked = |h: &mut Harness, keys: &str| {
        let mut all = Vec::new();
        for key in Key::parse_seq(keys).unwrap() {
            if let hefest_tui_state::KeyResult::Handled(fx) = on_key(&mut h.state, key) {
                all.extend(fx);
            }
        }
        all
    };
    for (keys, answer) in [
        ("ctrl+] y", Answer::Allow),
        ("ctrl+] N", Answer::Deny),
        ("ctrl+] A", Answer::There),
    ] {
        let fx = asked(&mut h, keys);
        assert!(
            matches!(&fx[..], [Effect::AnswerHere(r, a)] if *r == request && *a == answer),
            "{fx:?}"
        );
    }
    // One that cannot be seen in full is not allowed there. Too little room says so, too.
    h.state
        .agents
        .get_mut(&id)
        .unwrap()
        .request
        .as_mut()
        .unwrap()
        .whole = false;
    let s = h.draw(60, 16);
    assert!(!s.contains("allow once") && s.contains("say no"), "{s}");
    let long = "line\n".repeat(40);
    h.state
        .agents
        .get_mut(&id)
        .unwrap()
        .request
        .as_mut()
        .unwrap()
        .what = long;
    let r = h
        .state
        .agents
        .get_mut(&id)
        .unwrap()
        .request
        .as_mut()
        .unwrap();
    (r.id, r.whole) = ("long".into(), true);
    let s = h.draw(60, 16);
    assert!(
        s.contains("shows all of it") && s.contains("more lines"),
        "{s}"
    );
    assert!(h.panes.showed("abc") && !h.panes.showed("long"));
    // In the overview it is allowed once all of it was on the screen.
    h.act(Action::OpenAgents);
    let overview = h.state.focused();
    let press = |h: &mut Harness, key: &str| {
        h.draw(60, 16);
        let key = Key::parse_seq(key).unwrap()[0];
        let done = h.panes.get_mut(overview).unwrap().handle_key(key);
        matches!(
            done,
            hefest_tui_view::PaneOutcome::Action(Action::AnswerAgent(_, Answer::Allow))
        )
    };
    assert!(!press(&mut h, "y"));
    let mut pages = 0;
    while !press(&mut h, "y") {
        press(&mut h, "down");
        pages += 1;
        assert!(pages < 30);
    }
    assert!(pages > 1);
    // It is not enough to go to the end and see only that.
    h.act(Action::ClosePane);
    // The overview has all of it.
    let mut a = h.state.agents[&id].clone();
    a.request = Some(request);
    h.state.agents.insert(id, a);
    h.act(Action::OpenAgents);
    let s = h.draw(110, 20);
    assert!(s.contains("y allow once") && s.contains("--now"), "{s}");
}

#[test]
fn compact_tabs_and_short_windows_use_one_row() {
    let mut h = Harness::new(Glyphs::unicode());
    h.act(Action::NewTab);
    // Too short for tall tabs.
    let short = h.draw(80, 12);
    assert!(short.lines().next().unwrap().contains("2:"), "{short}");
    h.state.config.ui.tabs = hefest_core::config::TabBar::Compact;
    insta::assert_snapshot!(h.draw(80, 24));
}
