//! Reducer tests: actions and keys in, state and effects out.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use super::panes::focus;
use crate::*;
use hefest_core::model::layout::Dir;
use hefest_core::*;

fn st() -> AppState {
    AppState::new(Config::default(), Keymap::defaults())
}

#[test]
fn the_leader_splits_and_focuses_from_any_pane() {
    let mut s = st();
    let first = s.focused();
    // ctrl+] shift+right: new pane on the right, focused.
    keys(&mut s, "ctrl+] shift+right");
    let right = s.focused();
    assert_eq!(s.tab().root.leaves(), [first, right]);
    // ctrl+] shift+left from it: a new pane between, on its left.
    keys(&mut s, "ctrl+] shift+left");
    let left = s.focused();
    assert_eq!(s.tab().root.leaves(), [first, left, right]);
    // ctrl+] shift+up: above.
    keys(&mut s, "ctrl+] shift+up");
    let up = s.focused();
    assert_eq!(s.tab().root.leaves(), [first, up, left, right]);

    // A terminal does not keep the leader.
    s.panes.insert(up, PaneKind::Terminal);
    keys(&mut s, "ctrl+] 1");
    assert_eq!(s.focused(), first);
    focus(&mut s, up);
    // Terminals without the kitty protocol send ctrl+] as the byte read as ctrl+5.
    let legacy = Key::new(KeyCode::Char('5'), hefest_core::model::key::Mods::CTRL);
    assert!(matches!(on_key(&mut s, legacy), KeyResult::Handled(_)));
    keys(&mut s, "3");
    assert_eq!(s.focused(), s.tab().root.leaves()[2]);
    focus(&mut s, up);
    // Twice: the terminal gets ctrl+] itself.
    let r = keys(&mut s, "ctrl+] ctrl+]");
    assert!(
        matches!(&r[1], KeyResult::Handled(fx) if !fx.is_empty()),
        "{r:?}"
    );
    assert_eq!(s.focused(), up);
    // Everything else reaches the program: ctrl+w deletes a word, alt keys and
    // shift+arrows are its own.
    for k in ["ctrl+w", "alt+1", "shift+alt+right", "shift+right"] {
        assert!(matches!(keys(&mut s, k)[0], KeyResult::Forward(..)), "{k}");
    }
    assert_eq!(s.focused(), up);
}

fn keys(state: &mut AppState, seq: &str) -> Vec<KeyResult> {
    Key::parse_seq(seq)
        .unwrap()
        .into_iter()
        .map(|k| on_key(state, k))
        .collect()
}

/// Every pane in the layout trees has exactly one entry in `panes`, and vice versa.
fn assert_consistent(state: &AppState) {
    let mut leaves: Vec<PaneId> = state.tabs.iter().flat_map(|t| t.root.leaves()).collect();
    leaves.sort();
    let panes: Vec<PaneId> = state.panes.keys().copied().collect();
    assert_eq!(leaves, panes);
    for t in &state.tabs {
        assert!(t.root.contains(t.focused));
    }
    for id in state.paths.keys() {
        assert_eq!(
            state.panes.get(id),
            Some(&PaneKind::Editor),
            "path on non-editor {id:?}"
        );
    }
    assert!(state.active < state.tabs.len());
}

#[test]
fn split_via_chord_spawns_and_focuses() {
    let mut s = st();
    let results = keys(&mut s, "ctrl+] |");
    assert_eq!(results[0], KeyResult::Handled(vec![]));
    assert_eq!(
        results[1],
        KeyResult::Handled(vec![Effect::SpawnPane {
            id: PaneId(2),
            kind: PaneKind::Scratch
        }])
    );
    assert_eq!(s.focused(), PaneId(2));
    assert!(s.pending.is_empty());
    assert_consistent(&s);
}

#[test]
fn unbound_key_forwards_to_focused_pane() {
    let mut s = st();
    assert_eq!(
        on_key(&mut s, Key::char('x')),
        KeyResult::Forward(PaneId(1), Key::char('x'))
    );
}

#[test]
fn bad_chord_warns() {
    let mut s = st();
    keys(&mut s, "ctrl+] !");
    assert_eq!(s.status.as_ref().unwrap().level, StatusLevel::Warn);
    assert!(s.pending.is_empty());
}

#[test]
fn directional_focus_and_cycle() {
    let mut s = st();
    update(
        &mut s,
        Action::Split {
            axis: Axis::Horizontal,
            kind: PaneKind::Scratch,
        },
    );
    update(
        &mut s,
        Action::Split {
            axis: Axis::Vertical,
            kind: PaneKind::Scratch,
        },
    );
    // Layout: 1 | (2 / 3), focus on 3.
    assert_eq!(s.focused(), PaneId(3));
    update(&mut s, Action::FocusDir(Dir::Up));
    assert_eq!(s.focused(), PaneId(2));
    update(&mut s, Action::FocusDir(Dir::Left));
    assert_eq!(s.focused(), PaneId(1));
    update(&mut s, Action::FocusPrev);
    assert_eq!(s.focused(), PaneId(3));
    update(&mut s, Action::FocusNext);
    assert_eq!(s.focused(), PaneId(1));
}

#[test]
fn close_pane_then_tab_then_refuse_last() {
    let mut s = st();
    update(
        &mut s,
        Action::Split {
            axis: Axis::Horizontal,
            kind: PaneKind::Scratch,
        },
    );
    assert_eq!(
        update(&mut s, Action::ClosePane),
        vec![Effect::DropPane(PaneId(2))]
    );
    assert_eq!(s.focused(), PaneId(1));

    update(&mut s, Action::NewTab);
    assert_eq!(s.tabs.len(), 2);
    let fx = update(&mut s, Action::ClosePane);
    assert_eq!(fx, vec![Effect::DropPane(PaneId(3))]);
    assert_eq!(s.tabs.len(), 1);

    assert!(update(&mut s, Action::ClosePane).is_empty());
    assert_eq!(s.tabs.len(), 1);
    assert!(s.status.is_some());
    assert_consistent(&s);
}

#[test]
fn tabs_cycle_and_goto() {
    let mut s = st();
    update(&mut s, Action::NewTab);
    update(&mut s, Action::NewTab);
    assert_eq!(s.active, 2);
    update(&mut s, Action::NextTab);
    assert_eq!(s.active, 0);
    update(&mut s, Action::PrevTab);
    assert_eq!(s.active, 2);
    update(&mut s, Action::GotoTab(1));
    assert_eq!(s.active, 1);
    update(&mut s, Action::GotoTab(7));
    assert_eq!(s.active, 1);
    update(&mut s, Action::CloseTab);
    assert_eq!(s.tabs.len(), 2);
    assert_eq!(s.active, 1);
    assert_consistent(&s);
}

#[test]
fn zoom_toggles_and_clears_on_focus_change() {
    let mut s = st();
    update(&mut s, Action::ToggleZoom);
    assert!(!s.tab().zoomed, "single pane should not zoom");
    update(
        &mut s,
        Action::Split {
            axis: Axis::Horizontal,
            kind: PaneKind::Scratch,
        },
    );
    update(&mut s, Action::ToggleZoom);
    assert!(s.tab().zoomed);
    update(&mut s, Action::FocusNext);
    assert!(!s.tab().zoomed);
}

#[test]
fn resize_changes_ratio() {
    let mut s = st();
    update(
        &mut s,
        Action::Split {
            axis: Axis::Horizontal,
            kind: PaneKind::Scratch,
        },
    );
    update(
        &mut s,
        Action::ResizePane {
            axis: Axis::Horizontal,
            grow: true,
        },
    );
    let Node::Split { ratio, .. } = &s.tab().root else {
        panic!()
    };
    assert!(
        (ratio - 0.45).abs() < 1e-6,
        "pane 2 is second, so it grows leftwards"
    );
    update(
        &mut s,
        Action::ResizePane {
            axis: Axis::Vertical,
            grow: true,
        },
    );
    assert!(s.status.is_some());
}

#[test]
fn open_or_focus_reuses_existing() {
    let mut s = st();
    let fx = update(
        &mut s,
        Action::OpenOrFocus {
            kind: PaneKind::Help,
            axis: Axis::Horizontal,
        },
    );
    assert_eq!(fx.len(), 1);
    update(&mut s, Action::FocusPane(PaneId(1)));
    let fx = update(
        &mut s,
        Action::OpenOrFocus {
            kind: PaneKind::Help,
            axis: Axis::Horizontal,
        },
    );
    assert!(fx.is_empty());
    assert_eq!(s.focused(), PaneId(2));
}

#[test]
fn palette_filters_and_runs_command() {
    let mut s = st();
    keys(&mut s, "ctrl+p");
    assert!(s.palette().is_some());
    for c in "split down".chars() {
        on_key(&mut s, Key::char(c));
    }
    assert_eq!(
        s.palette().unwrap().items[s.palette().unwrap().selected].id,
        "pane.split_down"
    );
    let r = on_key(&mut s, Key::plain(KeyCode::Enter));
    assert!(matches!(r, KeyResult::Handled(ref fx) if fx.len() == 1));
    assert!(s.palette().is_none());
    assert_consistent(&s);
}

#[test]
fn palette_keys_never_reach_keymap() {
    let mut s = st();
    update(&mut s, Action::OpenPalette);
    // ctrl+q would quit in normal mode; in the palette it is ignored.
    on_key(&mut s, Key::ctrl('q'));
    assert!(!s.quit);
    on_key(&mut s, Key::plain(KeyCode::Esc));
    assert!(s.palette().is_none());
}

#[test]
fn palette_paste_strips_newlines() {
    let mut s = st();
    update(&mut s, Action::OpenPalette);
    update(&mut s, Action::PalettePaste("tab\r\nnew".into()));
    assert_eq!(s.palette().unwrap().query, "tabnew");
}

#[test]
fn layout_save_load_round_trip() {
    let mut s = st();
    update(
        &mut s,
        Action::Split {
            axis: Axis::Horizontal,
            kind: PaneKind::Help,
        },
    );
    update(&mut s, Action::NewTab);
    let Effect::SaveLayout(snap) = update(&mut s, Action::SaveLayout).remove(0) else {
        panic!()
    };

    let mut fresh = st();
    let fx = update(&mut fresh, Action::ApplyLayout(snap.clone()));
    // The old pane is left first, then three spawned.
    assert_eq!(fx[0], Effect::LeavePane(PaneId(1)));
    assert_eq!(fx.len(), 4);
    assert_eq!(fresh.snapshot(), snap);
    assert_consistent(&fresh);
    // New panes must not collide with restored ids.
    update(
        &mut fresh,
        Action::Split {
            axis: Axis::Vertical,
            kind: PaneKind::Scratch,
        },
    );
    assert_consistent(&fresh);
}

#[test]
fn invalid_layout_is_rejected() {
    let mut s = st();
    let mut snap = s.snapshot();
    snap.tabs[0].focused = PaneId(99);
    let fx = update(&mut s, Action::ApplyLayout(snap));
    assert!(fx.is_empty());
    assert_eq!(s.status.as_ref().unwrap().level, StatusLevel::Error);
    assert_consistent(&s);
}

fn open(s: &mut AppState, path: &str) -> Vec<Effect> {
    update(
        s,
        Action::OpenFile {
            path: PathBuf::from(path),
            line: Some(3),
        },
    )
}

#[test]
fn open_file_replaces_welcome_then_reuses_editor() {
    let mut s = st();
    let fx = open(&mut s, "/w/a.rs");
    assert_eq!(fx[0], Effect::DropPane(PaneId(1)));
    assert_eq!(
        fx[1],
        Effect::SpawnPane {
            id: PaneId(2),
            kind: PaneKind::Editor
        }
    );
    assert!(matches!(
        fx[2],
        Effect::OpenInPane {
            pane: PaneId(2),
            line: Some(3),
            ..
        }
    ));
    assert_eq!(s.tab().root.leaves(), vec![PaneId(2)]);
    // Second file: the same editor switches files.
    let fx = open(&mut s, "/w/b.rs");
    assert_eq!(fx.len(), 1);
    assert_eq!(s.paths.get(&PaneId(2)), Some(&PathBuf::from("/w/b.rs")));
    assert_consistent(&s);
}

#[test]
fn showing_a_file_from_the_tree_keeps_the_focus_there() {
    let mut s = st();
    update(&mut s, Action::ToggleFileTree);
    let tree = s.focused();
    assert_eq!(s.kind_of(tree), Some(PaneKind::FileTree));
    let fx = update(&mut s, Action::ShowFile(PathBuf::from("/w/a.rs")));
    assert!(fx.iter().any(|e| matches!(e, Effect::OpenInPane { .. })));
    assert_eq!(s.focused(), tree, "the tree keeps focus");
    let editor = s.tab().last_main.unwrap();
    assert_eq!(s.kind_of(editor), Some(PaneKind::Editor));
    assert_eq!(s.paths.get(&editor), Some(&PathBuf::from("/w/a.rs")));
    // The next file replaces it in the same editor.
    update(&mut s, Action::ShowFile(PathBuf::from("/w/b.rs")));
    assert_eq!(s.focused(), tree);
    assert_eq!(s.paths.get(&editor), Some(&PathBuf::from("/w/b.rs")));
    assert_consistent(&s);
}

#[test]
fn open_from_file_tree_targets_last_main_pane() {
    let mut s = st();
    open(&mut s, "/w/a.rs");
    update(
        &mut s,
        Action::Split {
            axis: Axis::Horizontal,
            kind: PaneKind::Scratch,
        },
    );
    update(&mut s, Action::FocusPane(PaneId(2)));
    update(&mut s, Action::ToggleFileTree);
    let tree = s.focused();
    assert_eq!(s.kind_of(tree), Some(PaneKind::FileTree));
    assert_eq!(s.tab().root.leaves()[0], tree, "tree opens on the left");
    let fx = open(&mut s, "/w/c.rs");
    assert_eq!(fx.len(), 1, "editor 2 was the last main pane: reuse it");
    assert_eq!(s.focused(), PaneId(2));
    // Already-open file in another editor: focus that one.
    update(&mut s, Action::FocusPane(PaneId(3)));
    let fx = open(&mut s, "/w/c.rs");
    assert_eq!(s.focused(), PaneId(2));
    assert_eq!(fx.len(), 1);
    assert_consistent(&s);
}

#[test]
fn file_tree_toggle_focus_close() {
    let mut s = st();
    update(&mut s, Action::ToggleFileTree);
    let tree = s.focused();
    update(&mut s, Action::FocusPane(PaneId(1)));
    update(&mut s, Action::ToggleFileTree);
    assert_eq!(s.focused(), tree);
    let fx = update(&mut s, Action::ToggleFileTree);
    assert_eq!(fx, vec![Effect::DropPane(tree)]);
    assert_eq!(s.focused(), PaneId(1));
    assert_consistent(&s);
}

#[test]
fn finder_mode_routes_keys_to_overlay() {
    let mut s = st();
    let fx = keys(&mut s, "ctrl+o");
    assert_eq!(fx[0], KeyResult::Handled(vec![Effect::OpenFinder]));
    assert_eq!(
        on_key(&mut s, Key::char('a')),
        KeyResult::Overlay(Key::char('a'))
    );
    update(&mut s, Action::CloseFinder);
    assert_eq!(
        on_key(&mut s, Key::char('a')),
        KeyResult::Forward(PaneId(1), Key::char('a'))
    );
}

#[test]
fn search_pane_opens_once_at_the_bottom() {
    let mut s = st();
    update(&mut s, Action::OpenSearch);
    let search = s.focused();
    assert_eq!(s.tab().root.leaves(), vec![PaneId(1), search]);
    update(&mut s, Action::FocusPane(PaneId(1)));
    assert!(update(&mut s, Action::OpenSearch).is_empty());
    assert_eq!(s.focused(), search);
}

#[test]
fn layout_with_editors_reopens_files() {
    let mut s = st();
    open(&mut s, "/w/a.rs");
    let snap = s.snapshot();
    let mut fresh = st();
    let fx = update(&mut fresh, Action::ApplyLayout(snap));
    assert!(fx.contains(&Effect::OpenInPane {
        pane: PaneId(2),
        path: "/w/a.rs".into(),
        line: None
    }));
    assert_consistent(&fresh);
}

#[test]
fn closing_editor_forgets_its_path() {
    let mut s = st();
    open(&mut s, "/w/a.rs");
    update(
        &mut s,
        Action::Split {
            axis: Axis::Horizontal,
            kind: PaneKind::Scratch,
        },
    );
    update(&mut s, Action::FocusPane(PaneId(2)));
    update(&mut s, Action::ClosePane);
    assert!(s.paths.is_empty());
    assert_consistent(&s);
}

#[test]
fn focus_by_number_and_alt_keys() {
    let mut s = st();
    update(
        &mut s,
        Action::Split {
            axis: Axis::Horizontal,
            kind: PaneKind::Scratch,
        },
    );
    update(
        &mut s,
        Action::Split {
            axis: Axis::Vertical,
            kind: PaneKind::Scratch,
        },
    );
    keys(&mut s, "ctrl+] 1");
    assert_eq!(s.focused(), PaneId(1));
    keys(&mut s, "ctrl+] right");
    assert_eq!(s.focused(), PaneId(2));
    keys(&mut s, "ctrl+] j");
    assert_eq!(s.focused(), PaneId(3));
    keys(&mut s, "ctrl+] 2");
    assert_eq!(s.focused(), PaneId(2));
    keys(&mut s, "ctrl+] down");
    keys(&mut s, "f6");
    assert_eq!(s.focused(), PaneId(1));
    keys(&mut s, "shift+f6");
    assert_eq!(s.focused(), PaneId(3));
    keys(&mut s, "ctrl+] 9");
    assert_eq!(s.focused(), PaneId(3));
    assert!(s.status.is_some());
}

#[test]
fn git_pane_sits_under_the_tree_and_toggles() {
    let mut s = st();
    update(&mut s, Action::ToggleFileTree);
    let fx = keys(&mut s, "ctrl+g");
    let git = s.focused();
    assert_eq!(s.kind_of(git), Some(PaneKind::Git));
    assert!(matches!(
        fx.as_slice(),
        [KeyResult::Handled(e)] if matches!(e.as_slice(), [Effect::SpawnPane { kind: PaneKind::Git, .. }])
    ));
    // Tree on top, git below, welcome on the right.
    let leaves = s.tab().root.leaves();
    assert_eq!(leaves.len(), 3);
    assert_eq!(s.kind_of(leaves[0]), Some(PaneKind::FileTree));
    assert_eq!(leaves[1], git);
    keys(&mut s, "ctrl+g");
    assert_eq!(
        s.kind_of(s.focused()),
        Some(PaneKind::Welcome),
        "second press closes it"
    );
    assert!(
        s.tab()
            .root
            .leaves()
            .iter()
            .all(|id| s.kind_of(*id) != Some(PaneKind::Git))
    );
}

#[test]
fn diffs_replace_placeholders_then_reuse_the_diff_pane() {
    let mut s = st();
    update(&mut s, Action::ToggleGit);
    let target = DiffTarget::File {
        path: "a.rs".into(),
        staged: false,
    };
    let fx = update(&mut s, Action::OpenDiff(target.clone()));
    let diff = s.focused();
    assert_eq!(s.kind_of(diff), Some(PaneKind::Diff));
    assert!(fx.contains(&Effect::ShowDiff { pane: diff, target }));
    assert!(
        fx.contains(&Effect::DropPane(PaneId(1))),
        "welcome replaced"
    );
    let t2 = DiffTarget::Commit("abc".into());
    let fx = update(&mut s, Action::OpenDiff(t2.clone()));
    assert_eq!(
        fx,
        vec![Effect::ShowDiff {
            pane: diff,
            target: t2
        }]
    );
    // Opening history next to an editor splits instead of replacing it.
    update(
        &mut s,
        Action::OpenFile {
            path: "/w/a.rs".into(),
            line: None,
        },
    );
    let editor = s.focused();
    update(&mut s, Action::OpenLog);
    assert_eq!(s.kind_of(s.focused()), Some(PaneKind::Log));
    assert!(s.tab().root.contains(editor));
}

#[test]
fn prompt_collects_text_and_submits() {
    let mut s = st();
    update(&mut s, Action::Git(GitCommand::Clone));
    assert!(matches!(s.mode, Mode::Prompt(_)));
    update(&mut s, Action::PromptPaste("https://x/y.git\n".into()));
    let fx = keys(&mut s, "enter");
    assert_eq!(
        fx,
        vec![KeyResult::Handled(vec![Effect::PromptSubmit {
            kind: PromptKind::CloneUrl,
            text: "https://x/y.git".into()
        }])]
    );
    assert_eq!(s.mode, Mode::Normal);
    update(&mut s, Action::Git(GitCommand::Stash));
    keys(&mut s, "esc");
    assert_eq!(s.mode, Mode::Normal);
}

#[test]
fn workspace_opened_starts_fresh_with_a_tree() {
    let mut s = st();
    keys(&mut s, "ctrl+] |");
    update(&mut s, Action::NewTab);
    let fx = update(&mut s, Action::WorkspaceOpened);
    assert_eq!(s.tabs.len(), 1);
    let kinds: Vec<PaneKind> = s
        .tab()
        .root
        .leaves()
        .iter()
        .filter_map(|id| s.kind_of(*id))
        .collect();
    assert_eq!(kinds, vec![PaneKind::FileTree, PaneKind::Welcome]);
    assert_eq!(
        fx.iter()
            .filter(|e| matches!(e, Effect::LeavePane(_)))
            .count(),
        3
    );
    assert_consistent(&s);
}

#[test]
fn dismiss_closes_views_and_keeps_a_main_pane() {
    let mut s = st();
    update(&mut s, Action::ToggleGit);
    let git = s.focused();
    update(&mut s, Action::OpenDiff(DiffTarget::Commit("abc".into())));
    let diff = s.focused();
    // The diff replaced the welcome pane: dismissing it brings a welcome pane back.
    let fx = update(&mut s, Action::Dismiss(diff));
    let welcome = s.focused();
    assert_eq!(s.kind_of(welcome), Some(PaneKind::Welcome));
    assert!(fx.contains(&Effect::DropPane(diff)));
    assert_eq!(s.tab().root.leaves(), vec![git, welcome]);
    assert_consistent(&s);
    // Next to an editor, the diff just closes and the editor gets focus back.
    update(
        &mut s,
        Action::OpenFile {
            path: "/w/a.rs".into(),
            line: None,
        },
    );
    let editor = s.focused();
    update(&mut s, Action::OpenDiff(DiffTarget::Commit("abc".into())));
    let diff = s.focused();
    assert_ne!(diff, editor);
    update(&mut s, Action::Dismiss(diff));
    assert_eq!(s.focused(), editor);
    assert!(!s.tab().root.contains(diff));
    // Sidebar panes close and return to the main pane.
    update(&mut s, Action::Dismiss(git));
    assert!(!s.tab().root.contains(git));
    assert_eq!(s.focused(), editor);
    assert_consistent(&s);
}

#[test]
fn palette_click_runs_command() {
    let mut s = st();
    update(&mut s, Action::OpenPalette);
    let i = s
        .palette()
        .unwrap()
        .items
        .iter()
        .position(|it| it.id == "tab.new")
        .unwrap();
    update(&mut s, Action::PaletteRun(i));
    assert_eq!(s.tabs.len(), 2);
    assert_eq!(s.mode, Mode::Normal);
}

#[test]
fn stale_status_clear_is_ignored() {
    let mut s = st();
    s.set_status("one", StatusLevel::Info);
    let first = s.status.as_ref().unwrap().seq;
    s.set_status("two", StatusLevel::Info);
    update(&mut s, Action::ClearStatus(first));
    assert_eq!(s.status.as_ref().unwrap().text, "two");
    let second = s.status.as_ref().unwrap().seq;
    update(&mut s, Action::ClearStatus(second));
    assert!(s.status.is_none());
}

#[test]
fn terminals_open_below_and_keep_most_keys() {
    let mut s = st();
    update(&mut s, Action::ToggleFileTree);
    assert_eq!(s.kind_of(s.focused()), Some(PaneKind::FileTree));
    let fx = update(
        &mut s,
        Action::NewTerminal {
            shell: Some("bash".into()),
        },
    );
    let term = s.focused();
    assert_eq!(s.kind_of(term), Some(PaneKind::Terminal));
    assert!(fx.contains(&Effect::SpawnPane {
        id: term,
        kind: PaneKind::Terminal
    }));
    assert_eq!(
        s.terminal_shells.get(&term).map(String::as_str),
        Some("bash")
    );
    // ctrl+e and ctrl+p belong to the shell; the window prefix and cmd keys do not.
    let key = |k: &str| Key::parse(k).unwrap();
    assert_eq!(
        on_key(&mut s, key("ctrl+e")),
        KeyResult::Forward(term, key("ctrl+e"))
    );
    assert_eq!(
        on_key(&mut s, key("ctrl+p")),
        KeyResult::Forward(term, key("ctrl+p"))
    );
    assert_eq!(
        on_key(&mut s, key("ctrl+]")),
        KeyResult::Handled(Vec::new())
    );
    assert_eq!(on_key(&mut s, key("up")), KeyResult::Handled(vec![]));
    assert_ne!(s.focused(), term, "ctrl+] up left the terminal");
    update(&mut s, Action::FocusPane(term));
    let r = on_key(&mut s, key("ctrl+shift+f"));
    assert!(
        matches!(r, KeyResult::Handled(_)),
        "{r:?} focused={:?} term={term:?}",
        s.focused()
    );
    assert_eq!(s.mode, Mode::FindInFiles);
}

#[test]
fn snapshots_keep_terminal_shells_and_agents() {
    let mut s = st();
    update(
        &mut s,
        Action::NewTerminal {
            shell: Some("fish".into()),
        },
    );
    update(
        &mut s,
        Action::NewAgent {
            program: Some("gemini".into()),
        },
    );
    let agent = s.focused();
    update(
        &mut s,
        Action::AgentStatus {
            pane: agent,
            status: AgentStatus::Idle,
            detail: None,
            session: Some("abc".into()),
            at: 1,
        },
    );
    let snap = s.snapshot();
    let mut fresh = st();
    update(&mut fresh, Action::ApplyLayout(snap.clone()));
    assert_eq!(fresh.terminal_shells, s.terminal_shells);
    let a = &fresh.agents[&agent];
    assert_eq!(
        (a.name.as_str(), a.session.as_deref()),
        ("gemini 1", Some("abc"))
    );
    assert_eq!(fresh.snapshot(), snap);
    // Older layouts without them still load.
    let json = serde_json::to_string(&snap)
        .unwrap()
        .replace(",\"shells\"", ",\"x\"");
    assert!(serde_json::from_str::<hefest_core::LayoutSnapshot>(&json).is_ok());
}

#[test]
fn agents_stack_get_names_and_alert_when_out_of_sight() {
    let mut s = st();
    update(&mut s, Action::NewAgent { program: None });
    let a = s.focused();
    update(&mut s, Action::NewAgent { program: None });
    let b = s.focused();
    update(
        &mut s,
        Action::NewAgent {
            program: Some("copilot".into()),
        },
    );
    let c = s.focused();
    assert_eq!(s.agents[&a].name, "claude 1");
    assert_eq!(s.agents[&b].name, "claude 2");
    assert_eq!(s.agents[&c].name, "copilot 1");
    // welcome | (a / b / c)
    let leaves = s.tab().root.leaves();
    assert_eq!(leaves.len(), 4);
    let status = |s: &mut AppState, pane, status| {
        update(
            s,
            Action::AgentStatus {
                pane,
                status,
                detail: Some("permission for Bash".into()),
                session: None,
                at: 5,
            },
        )
    };
    // a is not focused: an alert, with the key that gets there.
    let fx = status(&mut s, a, AgentStatus::NeedsYou);
    assert!(matches!(fx.as_slice(), [Effect::Notify { .. }]));
    let text = s.status.as_ref().unwrap().text.clone();
    assert_eq!(text, "claude 1 needs you: permission for Bash (ctrl+] 2)");
    assert!(!s.agents[&a].seen);
    // Focused: no alert.
    assert!(status(&mut s, c, AgentStatus::Done).is_empty());
    assert!(s.agents[&c].seen);
    // Focusing marks it seen.
    update(&mut s, Action::FocusPane(a));
    assert!(s.agents[&a].seen);
    // Working is never an alert.
    assert!(status(&mut s, b, AgentStatus::Working).is_empty());
}

#[test]
fn a_new_release_is_announced_and_installed_in_a_terminal() {
    let mut s = st();
    update(&mut s, Action::UpdateHefest);
    assert!(
        s.terminal_runs.is_empty(),
        "no update command: nothing runs"
    );

    update(&mut s, Action::NewRelease("9.9.9".into()));
    assert_eq!(s.new_release.as_deref(), Some("9.9.9"));
    assert!(s.status.as_ref().unwrap().text.contains("9.9.9"));

    s.update_command = Some("/opt/hefest update".into());
    let fx = update(&mut s, Action::UpdateHefest);
    let term = s.focused();
    assert!(fx.contains(&Effect::SpawnPane {
        id: term,
        kind: PaneKind::Terminal
    }));
    assert_eq!(
        s.terminal_runs.get(&term).map(String::as_str),
        Some("/opt/hefest update")
    );
    s.report_command = Some("/opt/hefest report".into());
    update(&mut s, Action::ReportProblem);
    let run = s.terminal_runs.get(&s.focused()).map(String::as_str);
    assert_eq!(run, Some("/opt/hefest report"));
}

#[test]
fn editors_follow_moved_files_and_folders() {
    let mut s = st();
    open(&mut s, "/w/src/a.rs");
    let editor = s.tab().last_main.unwrap();
    let fx = update(
        &mut s,
        Action::FilesMoved {
            from: PathBuf::from("/w/src"),
            to: PathBuf::from("/w/lib"),
        },
    );
    assert_eq!(s.paths.get(&editor), Some(&PathBuf::from("/w/lib/a.rs")));
    assert_eq!(
        fx,
        vec![Effect::OpenInPane {
            pane: editor,
            path: PathBuf::from("/w/lib/a.rs"),
            line: None
        }]
    );
    update(
        &mut s,
        Action::FilesMoved {
            from: PathBuf::from("/w/lib/a.rs"),
            to: PathBuf::from("/w/b.rs"),
        },
    );
    assert_eq!(s.paths.get(&editor), Some(&PathBuf::from("/w/b.rs")));
    // Unrelated moves leave it alone; a shared name prefix is not a parent.
    let fx = update(
        &mut s,
        Action::FilesMoved {
            from: PathBuf::from("/w/b"),
            to: PathBuf::from("/w/c"),
        },
    );
    assert!(fx.is_empty());
    assert_consistent(&s);
}

#[test]
fn a_list_is_chosen_from_by_arrow_number_or_not_at_all() {
    let task = |n: &str| hefest_core::model::task::Task {
        what: Some(hefest_core::model::task::What::Run),
        slot: n.into(),
        title: n.into(),
        detail: String::new(),
        command: format!("run {n}"),
        folder: None,
    };
    let list = || {
        let items = ["a", "b", "c"].map(|n| Choice {
            title: n.into(),
            detail: String::new(),
            action: Action::StartTask(task(n)),
        });
        Action::Choose(Choose::new("Which?", items.into()))
    };
    for (seq, chosen) in [
        ("enter", Some("a")),
        ("down enter", Some("b")),
        ("up enter", Some("c")),
        ("j j k enter", Some("b")),
        ("3", Some("c")),
        ("9 esc", None),
    ] {
        let mut s = st();
        update(&mut s, list());
        let last = keys(&mut s, seq).pop().unwrap();
        assert_eq!(s.mode, Mode::Normal, "{seq}");
        let started = match last {
            KeyResult::Handled(fx) => fx.into_iter().find_map(|f| match f {
                Effect::StartTask(t) => Some(t.title),
                _ => None,
            }),
            _ => None,
        };
        assert_eq!(started.as_deref(), chosen, "{seq}");
    }
}

#[test]
fn a_task_keeps_its_terminal_and_f5_there_runs_it_again() {
    let task = |slot: &str, title: &str| {
        Action::RunTask(hefest_core::model::task::Task {
            what: Some(hefest_core::model::task::What::Run),
            slot: slot.into(),
            title: title.into(),
            detail: String::new(),
            command: title.into(),
            folder: None,
        })
    };
    let mut s = st();
    update(&mut s, task("test", "Test one"));
    let first = s.focused();
    assert_eq!(s.kind_of(first), Some(PaneKind::Terminal));
    // Another test, asked for in another tab: the same terminal.
    update(&mut s, Action::NewTab);
    let fx = update(&mut s, task("test", "Test all"));
    assert!(fx.contains(&Effect::RunAgain(first)), "{fx:?}");
    assert_eq!((s.active, s.focused()), (0, first));
    assert_eq!(s.terminal_tasks[&first].title, "Test all");
    // Something else gets its own.
    update(&mut s, task("run", "Run"));
    let second = s.focused();
    assert_ne!(second, first);
    // F5 is taken from these terminals, not from a plain one.
    assert!(matches!(keys(&mut s, "f5")[0], KeyResult::Handled(_)));
    s.terminal_tasks.remove(&second);
    assert!(matches!(keys(&mut s, "f5")[0], KeyResult::Forward(..)));
    // A closed terminal is not used again.
    focus(&mut s, first);
    update(&mut s, Action::ClosePane);
    update(&mut s, task("test", "Test one"));
    assert_ne!(s.focused(), first);
    assert_consistent(&s);
}

#[test]
fn an_agent_goes_with_its_pane_and_remembers_another_folder() {
    let mut s = st();
    let folder = PathBuf::from("/a/app.worktrees/fix");
    let start = Action::AgentIn {
        program: "claude".into(),
        folder: folder.clone(),
    };
    update(&mut s, start);
    let id = s.focused();
    assert_eq!(s.agents[&id].folder.as_ref(), Some(&folder));
    // It works there again after a restart.
    let snap = s.snapshot();
    let mut again = st();
    update(&mut again, Action::ApplyLayout(snap));
    assert_eq!(again.agents[&id].folder.as_ref(), Some(&folder));
    update(&mut s, Action::ClosePane);
    assert!(s.agents.is_empty());
}

#[test]
fn agents_that_run_on_are_left_joined_and_found_when_they_ask() {
    use hefest_core::model::agent::{AgentSaved, AgentStatus, Background};
    let mut s = st();
    update(&mut s, Action::NewAgent { program: None });
    let a = s.focused();
    // One without a process of its own cannot be left.
    update(&mut s, Action::LeaveAgent(None));
    assert!(s.agents.contains_key(&a));
    s.agents.get_mut(&a).unwrap().live = Some("k1".into());
    let fx = update(&mut s, Action::LeaveAgent(None));
    assert!(fx.contains(&Effect::LeavePane(a)) && !fx.contains(&Effect::DropPane(a)));
    assert!(s.agents.is_empty());

    let runs = |id: &str, status, since| Background {
        id: id.into(),
        program: "claude".into(),
        name: format!("agent {id}"),
        session: Some(format!("s-{id}")),
        status: Some(status),
        detail: "Which one?".into(),
        since,
        ..Background::default()
    };
    let set = |s: &mut AppState, all: Vec<Background>| {
        let background = all;
        update(
            s,
            Action::SetAgents {
                background,
                past: None,
            },
        )
    };
    use AgentStatus::{Done, NeedsYou, Working};
    set(&mut s, vec![runs("k1", Working, 1), runs("k2", Working, 1)]);
    // Told once when it starts to ask.
    let now = vec![runs("k1", Working, 1), runs("k2", NeedsYou, 5)];
    assert_eq!(set(&mut s, now.clone()).len(), 1);
    assert!(s.status.as_ref().unwrap().text.contains("Which one?"));
    assert!(set(&mut s, now.clone()).is_empty());

    // The one that asks is joined, and is then no longer in the background.
    let fx = update(&mut s, Action::NextWaiting);
    let k2 = s.focused();
    assert_eq!(s.agents[&k2].live.as_deref(), Some("k2"));
    assert!(fx.iter().any(|e| matches!(e, Effect::SpawnPane { .. })));
    set(&mut s, now);
    assert_eq!(s.background.len(), 1);
    // A conversation that is running is joined, not had twice; one that is here is gone to.
    let talk = |session: &str| AgentSaved {
        program: "claude".into(),
        session: Some(session.into()),
        ..AgentSaved::default()
    };
    update(&mut s, Action::OpenAgent(talk("s-k1")));
    let k1 = s.focused();
    assert_eq!(s.agents[&k1].live.as_deref(), Some("k1"));
    update(&mut s, Action::NewTab);
    update(&mut s, Action::OpenAgent(talk("s-k2")));
    assert_eq!((s.active, s.focused(), s.agents.len()), (0, k2, 2));

    // Asking goes before done, then the longest wait; from any tab.
    let wait = |s: &mut AppState, id, status, since| {
        let a = s.agents.get_mut(&id).unwrap();
        (a.status, a.since, a.seen) = (status, since, false);
    };
    wait(&mut s, k1, Done, 1);
    wait(&mut s, k2, NeedsYou, 9);
    s.active = 1;
    update(&mut s, Action::NextWaiting);
    assert_eq!((s.active, s.focused()), (0, k2));
    update(&mut s, Action::NextWaiting);
    assert_eq!(s.focused(), k1);
    // Stopping one is asked about first.
    let stop = |sure| Action::StopAgent {
        id: "k9".into(),
        name: "x".into(),
        sure,
    };
    assert!(update(&mut s, stop(false)).is_empty());
    assert!(matches!(s.mode, Mode::Choose(_)));
    assert_eq!(update(&mut s, stop(true)), [Effect::StopAgent("k9".into())]);
}

fn show(s: &mut AppState, path: &str) -> Vec<Effect> {
    let path = PathBuf::from(path);
    update(s, Action::OpenFile { path, line: None })
}

#[test]
fn pictures_open_as_what_they_are_and_text_as_text() {
    let mut s = st();
    show(&mut s, "/w/logo.png");
    assert_eq!(s.kind_of(s.focused()), Some(PaneKind::Preview));
    // The next one is shown in the same pane, a text takes its place.
    let fx = show(&mut s, "/w/plan.pdf");
    assert_eq!(fx.len(), 1);
    show(&mut s, "/w/readme.md");
    assert_eq!(s.kind_of(s.focused()), Some(PaneKind::Editor));
    assert_eq!(s.tab().root.leaves().len(), 1);
    assert_consistent(&s);
    // A place in a file is one in its text.
    open(&mut s, "/w/logo.svg");
    assert_eq!(s.kind_of(s.focused()), Some(PaneKind::Editor));
}

#[test]
fn a_preview_stands_beside_its_text() {
    let mut s = st();
    show(&mut s, "/w/readme.md");
    let editor = s.focused();
    update(&mut s, Action::TogglePreview);
    let preview = s.focused();
    assert_eq!(s.kind_of(preview), Some(PaneKind::Preview));
    assert_eq!(s.tab().root.leaves(), vec![editor, preview]);
    // Back to the text, and to the preview of another one.
    update(&mut s, Action::TogglePreview);
    assert_eq!(s.focused(), editor);
    show(&mut s, "/w/plan.md");
    update(&mut s, Action::TogglePreview);
    assert_eq!(s.focused(), preview);
    assert_eq!(s.paths[&preview], PathBuf::from("/w/plan.md"));
    // Alone, it gives its place to the text.
    let keep = s.tab().root.leaves().len();
    update(&mut s, Action::FocusIndex(0));
    update(&mut s, Action::ClosePane);
    update(&mut s, Action::TogglePreview);
    assert_eq!(s.kind_of(s.focused()), Some(PaneKind::Editor));
    assert_eq!(s.tab().root.leaves().len(), keep - 1);
    // Code has none.
    show(&mut s, "/w/a.rs");
    assert!(update(&mut s, Action::TogglePreview).is_empty());
    assert_consistent(&s);
}
