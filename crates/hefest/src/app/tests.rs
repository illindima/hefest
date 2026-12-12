//! The app end to end: real panes, a fake terminal backend, fake agents.
#![allow(clippy::unwrap_used)]

use std::io;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use hefest_core::{
    AgentStatus, Config, InputEvent, Keymap, Mode, Mouse, MouseButton, MouseKind, PaneId, PaneKind,
    PromptKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;

fn key(c: char, mods: KeyModifiers) -> io::Result<Event> {
    Ok(Event::Key(KeyEvent::new(KeyCode::Char(c), mods)))
}

fn app(dir: &std::path::Path) -> App {
    let state = AppState::new(Config::default(), Keymap::defaults());
    App::new(
        state,
        Theme::new(Default::default(), true),
        Glyphs::unicode(),
        dir.join("layout.json"),
    )
}

fn mouse(kind: MouseKind, x: u16, y: u16) -> InputEvent {
    InputEvent::Mouse(Mouse {
        kind,
        x,
        y,
        mods: Default::default(),
    })
}

fn click(x: u16, y: u16) -> InputEvent {
    mouse(MouseKind::Down(MouseButton::Left), x, y)
}

fn opts() -> LoopOptions {
    LoopOptions {
        frame_interval: Duration::from_millis(1),
        exit_after_first_frame: false,
    }
}

#[tokio::test]
async fn loop_splits_then_quits() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let events = futures::stream::iter(vec![
        // The leader as the kitty protocol reports it, then as the plain byte.
        key(']', KeyModifiers::CONTROL),
        key('|', KeyModifiers::SHIFT),
        key('5', KeyModifiers::CONTROL),
        key('-', KeyModifiers::NONE),
        key('q', KeyModifiers::CONTROL),
    ]);
    run_loop(&mut term, &mut app, events, opts()).await.unwrap();
    assert!(app.state.quit);
    assert_eq!(app.state.tab().root.leaves().len(), 3);
    assert_eq!(app.panes.len(), 3);
}

#[tokio::test]
async fn stream_end_exits_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let mut term = Terminal::new(TestBackend::new(40, 10)).unwrap();
    let events = futures::stream::iter(Vec::<io::Result<Event>>::new());
    run_loop(&mut term, &mut app, events, opts()).await.unwrap();
    assert!(!app.state.quit);
}

#[tokio::test]
async fn click_focuses_pane_after_render() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
    app.dispatch(Action::Split {
        axis: hefest_core::Axis::Horizontal,
        kind: hefest_core::PaneKind::Scratch,
    });
    app.draw(&mut term).unwrap();
    assert_eq!(app.state.focused(), PaneId(2));
    app.on_input(click(5, 5));
    assert_eq!(app.state.focused(), PaneId(1));
}

#[tokio::test]
async fn layout_save_and_load_through_effects() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = app(dir.path());
    a.dispatch(Action::Split {
        axis: hefest_core::Axis::Vertical,
        kind: hefest_core::PaneKind::Help,
    });
    a.dispatch(Action::SaveLayout);
    let saved = a.rx.recv().await.unwrap();
    assert!(matches!(
        saved,
        Action::SetStatus {
            level: StatusLevel::Info,
            ..
        }
    ));
    assert!(dir.path().join("layout.json").exists());

    let mut b = app(dir.path());
    b.dispatch(Action::LoadLayout);
    let loaded = b.rx.recv().await.unwrap();
    b.dispatch(loaded);
    assert_eq!(b.state.snapshot(), a.state.snapshot());
    assert_eq!(b.panes.len(), 2);
}

/// Processes background messages until `done` holds (or fails after 10 s).
async fn pump(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    pump_for(app, what, Duration::from_secs(10), done).await;
}

/// Like `pump`, with another time limit.
async fn pump_for(app: &mut App, what: &str, limit: Duration, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + limit;
    while !done(app) {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for: {what}");
        // As the run loop does: agent status is polled.
        if app.agents.next_poll.is_some_and(|t| Instant::now() >= t) {
            app.poll_agents();
        }
        tokio::select! {
            Some(msg) = app.msg_rx.recv() => { app.on_msg(msg); }
            Some(action) = app.rx.recv() => app.dispatch(action),
            () = tokio::time::sleep(left.min(Duration::from_millis(50))) => {}
        }
    }
}

/// Processes background work for `time`, whatever happens.
async fn settle(app: &mut App, time: Duration) {
    let deadline = Instant::now() + time;
    while Instant::now() < deadline {
        if app.agents.next_poll.is_some_and(|t| Instant::now() >= t) {
            app.poll_agents();
        }
        tokio::select! {
            Some(msg) = app.msg_rx.recv() => { app.on_msg(msg); }
            Some(action) = app.rx.recv() => app.dispatch(action),
            () = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
}

fn type_keys(app: &mut App, seq: &str) {
    for key in hefest_core::Key::parse_seq(seq).unwrap() {
        app.on_input(InputEvent::Key(key));
    }
}

fn workspace() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src").join("main.rs"),
        "fn main() {\r\n    println!(\"hi\");\r\n}\r\n",
    )
    .unwrap();
    std::fs::write(root.join("notes.txt"), "needle one\nnothing\n").unwrap();
    std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
    std::fs::create_dir_all(root.join("target")).unwrap();
    std::fs::write(root.join("target").join("junk.txt"), "needle ignored").unwrap();
    (dir, root)
}

fn git(root: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A repository with one commit of `a.txt` (20 lines).
fn repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.name", "T"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&root, &["config", k, v]);
    }
    let text: String = (1..=20).map(|i| format!("line {i}\n")).collect();
    std::fs::write(root.join("a.txt"), text).unwrap();
    git(&root, &["add", "a.txt"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    (dir, root)
}

fn git_status(app: &App) -> Option<Arc<hefest_core::model::git::Status>> {
    app.git.info().map(|i| i.status)
}

#[tokio::test]
async fn stage_hunk_from_diff_then_commit_from_source_control() {
    let (_dir, root) = repo();
    let text: String = (1..=20)
        .map(|i| match i {
            2 => "line two\n".to_string(),
            18 => "line eighteen\n".to_string(),
            _ => format!("line {i}\n"),
        })
        .collect();
    std::fs::write(root.join("a.txt"), text).unwrap();
    std::fs::write(root.join("new.txt"), "new\n").unwrap();
    let mut app = app(&root);
    app.open_workspace(root.clone());
    pump(&mut app, "status", |a| {
        a.state.git.as_ref().is_some_and(|g| g.changes == 2)
    })
    .await;
    assert_eq!(app.state.git.as_ref().unwrap().branch, "main");

    // The diff of a.txt has two hunks; `s` on the first stages only line 2.
    app.dispatch(Action::OpenDiff(hefest_core::DiffTarget::File {
        path: "a.txt".into(),
        staged: false,
    }));
    assert_eq!(app.state.kind_of(app.state.focused()), Some(PaneKind::Diff));
    let diff = app.state.focused();
    pump(&mut app, "diff", |a| {
        a.panes.get(diff).is_some_and(|p| p.title() == "Diff a.txt")
    })
    .await;
    type_keys(&mut app, "s");
    pump(&mut app, "hunk staged", |a| {
        git_status(a).is_some_and(|s| s.staged().count() == 1)
    })
    .await;
    let cached = git(&root, &["diff", "--cached"]);
    assert!(
        cached.contains("+line two") && !cached.contains("eighteen"),
        "{cached}"
    );

    // Source control: `a` stages the rest, `c` opens the message box, ctrl+s commits.
    type_keys(&mut app, "ctrl+g");
    assert_eq!(app.state.kind_of(app.state.focused()), Some(PaneKind::Git));
    type_keys(&mut app, "a");
    pump(&mut app, "all staged", |a| {
        git_status(a).is_some_and(|s| s.staged().count() == 2 && s.unstaged().count() == 0)
    })
    .await;
    type_keys(&mut app, "c");
    for c in "Add things".chars() {
        app.on_input(InputEvent::Key(hefest_core::Key::char(c)));
    }
    type_keys(&mut app, "ctrl+s");
    pump(&mut app, "committed", |a| {
        git_status(a).is_some_and(|s| s.is_clean())
    })
    .await;
    assert_eq!(git(&root, &["log", "--format=%s"]), "Add things\ninit\n");
    assert!(
        app.state
            .status
            .as_ref()
            .is_some_and(|s| s.text.starts_with("Committed"))
    );
}

#[tokio::test]
async fn editor_gutter_marks_follow_edits() {
    let (_dir, root) = repo();
    let mut text = std::fs::read_to_string(root.join("a.txt")).unwrap();
    text = text.replace("line 3\n", "line three\n");
    std::fs::write(root.join("a.txt"), text).unwrap();
    let mut app = app(&root);
    app.open_workspace(root.clone());
    pump(&mut app, "status", |a| a.git.info().is_some()).await;
    app.dispatch(Action::OpenFile {
        path: root.join("a.txt"),
        line: None,
    });
    let mut term = Terminal::new(TestBackend::new(60, 12)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.draw(&mut term).unwrap();
        let buf = term.backend().buffer().clone();
        // Row of "line three": the mark sits left of its line number.
        let marked = (0..buf.area.height).any(|y| {
            let row: String = (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect();
            row.contains("▎  3") && row.contains("line three")
        });
        if marked {
            break;
        }
        assert!(Instant::now() < deadline, "no change mark on line 3");
        tokio::select! {
            Some(msg) = app.msg_rx.recv() => { app.on_msg(msg); }
            () = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
}

#[tokio::test]
async fn esc_and_close_button_close_views() {
    let (_dir, root) = repo();
    let mut app = app(&root);
    app.open_workspace(root.clone());
    pump(&mut app, "status", |a| a.git.info().is_some()).await;
    let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();

    // History, then a commit from it; esc closes the commit view, then the history.
    type_keys(&mut app, "ctrl+shift+g");
    let log = app.state.focused();
    assert_eq!(app.state.kind_of(log), Some(PaneKind::Log));
    app.dispatch(Action::OpenDiff(hefest_core::DiffTarget::Commit(
        "HEAD".into(),
    )));
    let diff = app.state.focused();
    assert_eq!(app.state.kind_of(diff), Some(PaneKind::Diff));
    type_keys(&mut app, "esc");
    assert!(
        !app.state.tab().root.contains(diff),
        "esc closes the commit view"
    );
    assert!(app.state.tab().root.contains(log));
    app.dispatch(Action::FocusPane(log));
    type_keys(&mut app, "esc");
    assert!(!app.state.tab().root.contains(log));
    assert_eq!(
        app.state.kind_of(app.state.focused()),
        Some(PaneKind::Welcome)
    );

    // The × in the source control title bar closes it.
    type_keys(&mut app, "ctrl+g");
    let git = app.state.focused();
    app.draw(&mut term).unwrap();
    let (_, button) = *app
        .layout
        .close_buttons
        .iter()
        .find(|(id, _)| *id == git)
        .unwrap();
    let x = button.x + 1;
    assert_eq!(term.backend().buffer()[(x, button.y)].symbol(), "×");
    app.on_input(click(x, button.y));
    assert!(
        !app.state.tab().root.contains(git),
        "close button closes the pane"
    );
    assert_eq!(
        app.state.kind_of(app.state.focused()),
        Some(PaneKind::Welcome)
    );
}

#[tokio::test]
async fn folder_without_repository_says_so() {
    let (_dir, root) = workspace();
    let mut app = app(&root);
    app.open_workspace(root.clone());
    pump(&mut app, "discovery", |a| a.git.discovered).await;
    assert!(app.state.git.is_none());
    type_keys(&mut app, "ctrl+g");
    let mut term = Terminal::new(TestBackend::new(80, 20)).unwrap();
    app.draw(&mut term).unwrap();
    let screen: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(screen.contains("Not a git"), "{screen}");
}

fn editor_text(app: &App) -> Option<String> {
    app.panes
        .get(app.state.focused())
        .and_then(|p| p.doc())
        .map(|d| d.borrow().text().to_string())
}

#[tokio::test]
async fn open_edit_save_keeps_crlf_and_guards_quit() {
    let (_dir, root) = workspace();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    assert_eq!(a.index.files(), &[".gitignore", "notes.txt", "src/main.rs"]);

    // ctrl+o opens the finder; typing and Enter opens the file in the welcome pane's place.
    type_keys(&mut a, "ctrl+o m a i n");
    assert_eq!(a.state.mode, Mode::Finder);
    let deadline = Instant::now() + Duration::from_secs(5);
    while a.finder.as_ref().is_some_and(|f| f.matched() != 1) && Instant::now() < deadline {
        a.finder.as_mut().unwrap().tick();
    }
    type_keys(&mut a, "enter");
    assert_eq!(a.state.mode, Mode::Normal);
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    assert_eq!(a.state.kind_of(a.state.focused()), Some(PaneKind::Editor));

    type_keys(&mut a, "end enter x");
    // New lines use the file's CRLF ending and keep the indentation.
    let expected = "fn main() {\r\n    x\r\n    println!(\"hi\");\r\n}\r\n";
    assert_eq!(editor_text(&a).unwrap(), expected);
    // Unsaved: the first quit is refused, with a warning.
    type_keys(&mut a, "ctrl+q");
    assert!(!a.state.quit);
    assert_eq!(a.state.status.as_ref().unwrap().level, StatusLevel::Warn);

    type_keys(&mut a, "ctrl+s");
    pump(&mut a, "save", |a| a.docs.dirty().is_empty()).await;
    let saved = std::fs::read_to_string(root.join("src").join("main.rs")).unwrap();
    assert_eq!(saved, expected);
    type_keys(&mut a, "ctrl+q");
    assert!(a.state.quit, "clean documents quit at once");
}

#[tokio::test]
async fn external_change_reloads_clean_document() {
    let (_dir, root) = workspace();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: root.join("notes.txt"),
        line: Some(1),
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    // macOS starts FSEvents watchers one at a time, slowly (about 1.7 s each), and the
    // tests running alongside start theirs too: wait for this one.
    pump_for(&mut a, "watcher", Duration::from_secs(60), |a| {
        a._watcher.is_some()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(root.join("notes.txt"), "changed\n").unwrap();
    pump(&mut a, "reload", |a| {
        editor_text(a).as_deref() == Some("changed\n")
    })
    .await;
    assert_eq!(a.docs.len(), 1);
}

#[tokio::test]
async fn project_search_skips_ignored_files_and_opens_hits() {
    let (_dir, root) = workspace();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    // Find in Files searches as you type; ignored files are skipped.
    type_keys(&mut a, "ctrl+shift+f n e e d l e");
    assert_eq!(a.state.mode, Mode::FindInFiles);
    let done = |a: &App| a.find.as_ref().is_some_and(|f| !f.is_running());
    pump(&mut a, "search", done).await;
    let rels: Vec<_> = a
        .find
        .as_ref()
        .unwrap()
        .hits()
        .iter()
        .map(|h| h.rel.clone())
        .collect();
    assert_eq!(rels, vec!["notes.txt"]);
    pump(&mut a, "preview", |a| {
        a.find.as_ref().is_some_and(|f| f.has_preview())
    })
    .await;
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    a.draw(&mut term).unwrap();
    let screen = format!("{:?}", term.backend().buffer());
    assert!(
        screen.contains("Find in Files") && screen.contains("notes.txt 1"),
        "{screen}"
    );
    type_keys(&mut a, "enter");
    assert_eq!(a.state.mode, Mode::Normal);
    pump(&mut a, "open hit", |a| editor_text(a).is_some()).await;
    assert_eq!(
        a.state.paths.get(&a.state.focused()),
        Some(&root.join("notes.txt"))
    );
}

fn location(a: &App) -> Option<(PathBuf, usize, usize)> {
    a.panes.get(a.state.focused()).and_then(|p| p.location())
}

#[tokio::test]
async fn go_to_definition_back_forward_and_usages() {
    let (_dir, root) = workspace();
    let lib = root.join("src").join("config.rs");
    std::fs::write(
        &lib,
        "pub struct Config;\n\npub fn parse_config() -> Config {\n    Config\n}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("main.rs"),
        "fn main() {\n    let c = parse_config();\n}\n",
    )
    .unwrap();
    // The same name in another language is not a candidate.
    std::fs::write(root.join("tool.py"), "def parse_config():\n    pass\n").unwrap();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    let main = root.join("src").join("main.rs");
    a.dispatch(Action::OpenFile {
        path: main.clone(),
        line: Some(1),
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    type_keys(&mut a, "end left left left left ctrl+b"); // on "parse_config"
    let at_def = |a: &App| location(a).is_some_and(|l| l.0 == lib);
    pump(&mut a, "jump", at_def).await;
    assert_eq!(location(&a), Some((lib.clone(), 2, 7)), "on the name");
    // On the definition, the same key lists its usages.
    type_keys(&mut a, "ctrl+b");
    pump(&mut a, "usages", |a| {
        a.find.as_ref().is_some_and(|f| !f.is_running())
    })
    .await;
    let find = a.find.as_ref().unwrap();
    assert_eq!(find.title(), Some("Usages of parse_config"));
    assert_eq!(find.hits().len(), 3, "definition, call and the python one");
    type_keys(&mut a, "esc");
    // Back to the call, forward to the definition.
    type_keys(&mut a, "ctrl+alt+left");
    pump(&mut a, "back", |a| location(a).is_some_and(|l| l.0 == main)).await;
    assert_eq!(location(&a).map(|l| l.1), Some(1));
    type_keys(&mut a, "ctrl+alt+right");
    pump(&mut a, "forward", at_def).await;
}

#[tokio::test]
async fn several_definitions_offer_a_choice_and_none_falls_back_to_uses() {
    let (_dir, root) = workspace();
    std::fs::write(root.join("a.rs"), "fn run() {}\n").unwrap();
    std::fs::write(
        root.join("b.rs"),
        "fn run() {}\nfn go() { run(); missing(); }\n",
    )
    .unwrap();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: root.join("b.rs"),
        line: Some(1),
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    type_keys(
        &mut a,
        "home right right right right right right right right right right right f12",
    );
    pump(&mut a, "choice", |a| a.find.is_some()).await;
    let find = a.find.as_ref().unwrap();
    assert_eq!(find.title(), Some("Definitions of run (2)"));
    let rels: Vec<_> = find.hits().iter().map(|h| h.rel.as_str()).collect();
    assert_eq!(rels, vec!["b.rs", "a.rs"], "this file first");
    type_keys(&mut a, "x down enter"); // typing does nothing in a fixed list
    pump(&mut a, "open a.rs", |a| {
        location(a).is_some_and(|l| l.0 == root.join("a.rs"))
    })
    .await;
    assert_eq!(location(&a).map(|l| (l.1, l.2)), Some((0, 3)));
    // No definition anywhere: the uses are shown.
    a.dispatch(Action::OpenFile {
        path: root.join("b.rs"),
        line: Some(1),
    });
    pump(&mut a, "load b", |a| {
        location(a).is_some_and(|l| l.0 == root.join("b.rs"))
    })
    .await;
    type_keys(&mut a, "end left left left left left left left ctrl+b"); // on "missing"
    pump(&mut a, "uses", |a| {
        a.find
            .as_ref()
            .is_some_and(|f| !f.is_running() && f.title().is_some())
    })
    .await;
    assert_eq!(a.find.as_ref().unwrap().title(), Some("Usages of missing"));
}

#[tokio::test]
async fn usages_list_whole_words_and_pin_to_the_find_window() {
    let (_dir, root) = workspace();
    std::fs::write(root.join("lib.rs"), "fn mainly() {}\nfn x() { main() }\n").unwrap();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: root.join("src").join("main.rs"),
        line: None,
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    type_keys(&mut a, "right right right right alt+f7");
    let find = a.find.as_ref().unwrap();
    assert_eq!(find.title(), Some("Usages of main"));
    pump(&mut a, "usages", |a| {
        a.find.as_ref().is_some_and(|f| !f.is_running())
    })
    .await;
    let found: Vec<_> = a
        .find
        .as_ref()
        .unwrap()
        .hits()
        .iter()
        .map(|h| (h.rel.clone(), h.line))
        .collect();
    assert_eq!(
        found,
        vec![("lib.rs".to_string(), 2), ("src/main.rs".to_string(), 1)]
    );
    // This file only.
    type_keys(&mut a, "alt+f");
    pump(&mut a, "file", |a| {
        a.find.as_ref().is_some_and(|f| !f.is_running())
    })
    .await;
    assert_eq!(a.find.as_ref().unwrap().hits().len(), 1);
    // Keep the results in the Find window.
    type_keys(&mut a, "ctrl+enter");
    assert!(a.find.is_none());
    assert_eq!(a.state.kind_of(a.state.focused()), Some(PaneKind::Search));
}

#[tokio::test]
async fn drag_divider_resizes_and_mouse_edits_text() {
    let (_dir, root) = workspace();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: root.join("notes.txt"),
        line: None,
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    let editor = a.state.focused();
    a.dispatch(Action::ToggleFileTree); // tree on the left, 22% of 100 columns
    let mut term = Terminal::new(TestBackend::new(100, 20)).unwrap();
    a.draw(&mut term).unwrap();
    let tree_w = |a: &App| {
        a.layout
            .panes
            .iter()
            .find(|(id, _)| *id != editor)
            .unwrap()
            .1
            .width
    };
    assert_eq!(tree_w(&a), 22);
    // Grab the boundary (tree's right border at x = 21) and drag it to x = 39.
    a.on_input(click(21, 10));
    a.on_input(mouse(MouseKind::Drag(MouseButton::Left), 39, 10));
    a.on_input(mouse(MouseKind::Up(MouseButton::Left), 39, 10));
    a.draw(&mut term).unwrap();
    assert_eq!(tree_w(&a), 40);

    // Double-click a word in the editor (first text row is y = 4 under the tall tabs; text starts after
    // the border, padding and a 4-column gutter: x = 40 + 2 + 4 = 46), then type.
    a.on_input(click(47, 4));
    a.on_input(mouse(MouseKind::Up(MouseButton::Left), 47, 4));
    a.on_input(click(47, 4));
    assert_eq!(a.state.focused(), editor, "clicking a pane focuses it");
    type_keys(&mut a, "N");
    assert_eq!(editor_text(&a).unwrap(), "N one\nnothing\n");

    // Clicking a file in the tree opens it in the editor, and the tree keeps focus.
    a.draw(&mut term).unwrap();
    let tree = a.state.tab().root.leaves()[0];
    assert_eq!(a.state.kind_of(tree), Some(PaneKind::FileTree));
    // Rows: y=4 "src", y=5 ".gitignore", y=6 "notes.txt". Clicking "src" expands it,
    // which puts "main.rs" at y=5 and ".gitignore" at y=6.
    a.on_input(click(5, 4));
    a.on_input(click(5, 6));
    pump(&mut a, "open from tree", |a| {
        a.panes
            .get(editor)
            .and_then(|p| p.doc())
            .is_some_and(|d| d.borrow().text() == "target/\n")
    })
    .await;
    assert_eq!(a.state.focused(), tree);
}

#[tokio::test]
async fn missing_or_corrupt_layout_reports_status() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layout.json");
    assert!(matches!(
        load_layout(&path),
        Action::SetStatus {
            level: StatusLevel::Info,
            ..
        }
    ));
    std::fs::write(&path, b"{not json").unwrap();
    assert!(matches!(
        load_layout(&path),
        Action::SetStatus {
            level: StatusLevel::Error,
            ..
        }
    ));
}

/// A fake interactive `claude`: shows its arguments, reports through the events file
/// what Claude Code's hooks would (`hefest hook` writes those lines), and for each line
/// typed works on it, then finishes or (for "perm") asks for permission.
#[cfg(unix)]
fn fake_claude(dir: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("fake-claude");
    std::fs::write(
        &script,
        r#"#!/bin/sh
printf '%s\n' "$*" > "$HEFEST_AGENT_EVENTS.args"
echo "fake claude ready"
ev() { printf '%s\n' "$1" >> "$HEFEST_AGENT_EVENTS"; }
ev '{"hook_event_name":"SessionStart","session_id":"conv-1"}'
while IFS= read -r line; do
  ev "{\"hook_event_name\":\"UserPromptSubmit\",\"prompt\":\"$line\",\"session_id\":\"conv-1\"}"
  ev '{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"src/main.rs"}}'
  sleep 1
  case "$line" in
*perm*) ev '{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}' ;;
*) ev '{"hook_event_name":"Stop"}' ;;
  esac
done
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

fn screen(a: &mut App) -> String {
    let mut term = Terminal::new(TestBackend::new(160, 40)).unwrap();
    a.draw(&mut term).unwrap();
    let buf = term.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(unix)]
#[tokio::test]
async fn agents_run_claude_report_status_alert_and_resume() {
    let (_dir, root) = workspace();
    let state_dir = tempfile::tempdir().unwrap();
    let global = tempfile::tempdir().unwrap();
    let mut a = app(&root);
    a.set_store_in_memory();
    a.set_agent_dir(state_dir.path().join("agents"), false);
    a.set_brain_dir(global.path().to_path_buf(), global.path().to_path_buf());
    a.state.config.agents.claude = fake_claude(&root).display().to_string();
    a.open_workspace(root.clone());
    a.resume_session(&root);
    pump(&mut a, "index", |a| a.indexed).await;

    a.dispatch(Action::NewAgent { program: None });
    let agent = a.state.focused();
    assert_eq!(a.state.kind_of(agent), Some(PaneKind::Agent));
    let info = |a: &App| a.state.agents.get(&agent).cloned().unwrap();
    pump(&mut a, "ready", |a| {
        info(a).status == AgentStatus::Idle && info(a).session.as_deref() == Some("conv-1")
    })
    .await;
    let args = |dir: &std::path::Path| {
        std::fs::read_to_string(dir.join(format!("{}.jsonl.args", agent.0))).unwrap_or_default()
    };
    let first = args(&state_dir.path().join("agents"));
    assert!(first.starts_with("--settings "), "{first}");
    assert!(first.contains("--mcp-config"), "{first}");
    assert!(first.contains("--append-system-prompt"), "{first}");
    assert!(!first.contains("--resume"), "{first}");
    let s = screen(&mut a);
    assert!(s.contains("○ claude 1 · ready"), "{s}");

    // A prompt: working on a tool, then done (focused: no alert).
    type_keys(&mut a, "h e l l o enter");
    pump(&mut a, "working", |a| {
        info(a).status == AgentStatus::Working
    })
    .await;
    assert_eq!(info(&a).detail, "Edit src/main.rs");
    pump(&mut a, "done", |a| info(a).status == AgentStatus::Done).await;
    assert!(info(&a).seen);

    // Another prompt, then look elsewhere: the permission request is an alert.
    type_keys(&mut a, "p e r m enter");
    a.dispatch(Action::FocusIndex(0));
    pump(&mut a, "needs you", |a| {
        info(a).status == AgentStatus::NeedsYou
    })
    .await;
    assert!(!info(&a).seen);
    let status = a.state.status.as_ref().unwrap().text.clone();
    assert_eq!(status, "claude 1 needs you: permission for Bash (ctrl+] 2)");
    let s = screen(&mut a);
    assert!(s.contains("⚑ 1"), "status bar: {s}");

    // The overview lists it.
    a.dispatch(Action::OpenAgents);
    let s = screen(&mut a);
    assert!(s.contains("claude 1"), "{s}");
    assert!(s.contains("needs you"), "{s}");

    // Sending code: a reference Claude Code reads itself, pasted into its prompt.
    a.dispatch(Action::OpenFile {
        path: root.join("src").join("main.rs"),
        line: Some(1),
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    a.dispatch(Action::AttachToAgent);
    assert_eq!(a.state.focused(), agent);
    let mut seen = false;
    for _ in 0..40 {
        if screen(&mut a).contains("@src/main.rs#L2") {
            seen = true;
            break;
        }
        settle(&mut a, Duration::from_millis(100)).await;
    }
    assert!(seen, "{}", screen(&mut a));

    // Reopening the folder: the agent comes back and continues its conversation.
    a.save_session_now();
    let mut b = app(&root);
    b.sessions.store = a.sessions.store.clone();
    b.set_agent_dir(state_dir.path().join("agents-b"), false);
    b.state.config.agents.claude = a.state.config.agents.claude.clone();
    b.open_workspace(root.clone());
    assert!(b.resume_session(&root));
    let s2 = b.state.agents.get(&agent).map(|i| i.name.clone());
    assert_eq!(s2.as_deref(), Some("claude 1"));
    let b_dir = state_dir.path().join("agents-b");
    let mut found = String::new();
    for _ in 0..50 {
        found = args(&b_dir);
        if !found.is_empty() {
            break;
        }
        settle(&mut b, Duration::from_millis(100)).await;
    }
    assert!(found.starts_with("--resume conv-1 "), "{found}");
}

#[tokio::test]
async fn create_brain_writes_files_and_the_pane_shows_notes() {
    let (_dir, root) = workspace();
    let global = tempfile::tempdir().unwrap();
    let mut a = app(&root);
    a.set_brain_dir(global.path().to_path_buf(), global.path().to_path_buf());
    a.open_workspace(root.clone());
    a.dispatch(Action::OpenBrain);
    pump(&mut a, "loaded", |a| a.brain.brain.is_some()).await;
    assert!(screen(&mut a).contains("This folder has no brain yet"));
    a.dispatch(Action::CreateBrain);
    assert!(root.join(".hefest/brain/README.md").exists());
    assert!(root.join(".mcp.json").exists());
    assert!(
        std::fs::read_to_string(root.join("CLAUDE.md"))
            .unwrap()
            .contains("brain_capture")
    );
    // A note in the project's brain, through the pane.
    let pane = a.state.focused();
    assert_eq!(a.state.kind_of(pane), Some(PaneKind::Brain));
    a.dispatch(Action::FocusPane(pane));
    type_keys(&mut a, "ctrl+n");
    for c in "gotcha: Port clash".chars() {
        a.on_input(InputEvent::Key(hefest_core::Key::char(c)));
    }
    type_keys(&mut a, "enter");
    assert!(root.join(".hefest/brain/gotcha/port-clash.md").exists());
    pump(&mut a, "reloaded", |a| {
        a.brain
            .brain
            .as_ref()
            .is_some_and(|b| b.notes.iter().any(|n| n.id == "port-clash"))
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_opens_with_the_setup_in_its_hefest_yaml() {
    let (_dir, root) = workspace();
    let state_dir = tempfile::tempdir().unwrap();
    let global = tempfile::tempdir().unwrap();
    std::fs::write(
        root.join(".hefest.yaml"),
        "setup:\n  tabs:\n    - name: code\n      panes:\n        - files\n        - editor: notes.txt\n          size: 70\n    - name: agents\n      split: down\n      panes: [claude, claude]\n",
    )
    .unwrap();
    let mut a = app(&root);
    a.set_store_in_memory();
    a.set_agent_dir(state_dir.path().join("agents"), false);
    a.set_brain_dir(global.path().to_path_buf(), global.path().to_path_buf());
    a.state.config.agents.claude = fake_claude(&root).display().to_string();
    a.open_workspace(root.clone());
    assert!(!a.resume_session(&root), "a new folder has no saved layout");
    assert!(a.open_setup(&root));

    let names: Vec<Option<&str>> = a.state.tabs.iter().map(|t| t.name.as_deref()).collect();
    assert_eq!(names, [Some("code"), Some("agents")]);
    let kinds = |a: &App, tab: usize| -> Vec<PaneKind> {
        a.state.tabs[tab]
            .root
            .leaves()
            .iter()
            .filter_map(|id| a.state.kind_of(*id))
            .collect()
    };
    assert_eq!(kinds(&a, 0), [PaneKind::FileTree, PaneKind::Editor]);
    assert_eq!(kinds(&a, 1), [PaneKind::Agent, PaneKind::Agent]);
    // The editor shows the file, and both agents start.
    pump(&mut a, "editor", |a| {
        editor_text(a).as_deref() == Some("needle one\nnothing\n")
    })
    .await;
    pump(&mut a, "agents start", |a| {
        a.state.agents.len() == 2
            && a.state
                .agents
                .values()
                .all(|i| i.status == AgentStatus::Idle)
    })
    .await;

    // A broken file is reported and changes nothing.
    std::fs::write(
        root.join(".hefest.yaml"),
        "setup:\n  tabs: [{panes: [nonsense]}]\n",
    )
    .unwrap();
    assert!(!a.open_setup(&root));
    assert_eq!(a.state.tabs.len(), 2);
    assert!(
        a.state
            .status
            .as_ref()
            .is_some_and(|s| s.text.contains("unknown view `nonsense`"))
    );
}

#[tokio::test]
async fn write_a_setup_creates_and_opens_the_starter_file() {
    let (_dir, root) = workspace();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    assert_eq!(
        a.state.folder.as_ref().map(|f| (f.brain, f.setup)),
        Some((false, false))
    );
    a.dispatch(Action::CreateSetup);
    let written = std::fs::read_to_string(root.join(".hefest.yaml")).unwrap();
    assert_eq!(written, hefest_core::config::ProjectConfig::TEMPLATE);
    assert!(a.state.folder.as_ref().unwrap().setup);
    pump(&mut a, "the file opens", |a| {
        editor_text(a).is_some_and(|t| t.starts_with("# What this folder opens with"))
    })
    .await;
    // A second time keeps what is there.
    std::fs::write(
        root.join(".hefest.yaml"),
        "setup:\n  tabs: [{panes: [files]}]\n",
    )
    .unwrap();
    a.dispatch(Action::CreateSetup);
    assert!(
        std::fs::read_to_string(root.join(".hefest.yaml"))
            .unwrap()
            .contains("files")
    );
}

#[tokio::test]
async fn file_tree_creates_moves_copies_and_deletes() {
    let (_dir, root) = workspace();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    type_keys(&mut a, "ctrl+e");
    assert_eq!(a.state.kind_of(a.state.focused()), Some(PaneKind::FileTree));

    // a: the prompt starts in the selected folder; the new file opens in an editor.
    type_keys(&mut a, "a");
    match &a.state.mode {
        Mode::Prompt(p) => assert_eq!(p.text, "src/"),
        other => panic!("no prompt: {other:?}"),
    }
    type_keys(&mut a, "l i b . r s enter");
    pump(&mut a, "new file", |a| editor_text(a).is_some()).await;
    assert!(root.join("src").join("lib.rs").is_file());
    assert!(a.index.contains("src/lib.rs"), "the tree shows it at once");
    assert_eq!(a.state.kind_of(a.state.focused()), Some(PaneKind::Editor));
    let editor = a.state.focused();

    // Unsaved edits block moving the folder they are in.
    type_keys(
        &mut a,
        "x ctrl+e r backspace backspace backspace c o d e enter",
    );
    assert_eq!(a.state.status.as_ref().unwrap().level, StatusLevel::Warn);
    assert!(root.join("src").is_dir());
    type_keys(&mut a, "ctrl+] right ctrl+s");
    pump(&mut a, "save", |a| a.docs.dirty().is_empty()).await;

    // r: the folder moves and the editor follows the file.
    type_keys(
        &mut a,
        "ctrl+e r backspace backspace backspace c o d e enter",
    );
    let moved = root.join("code").join("lib.rs");
    pump(&mut a, "move", |a| {
        a.state.paths.get(&editor) == Some(&moved)
    })
    .await;
    assert!(!root.join("src").exists());
    assert_eq!(std::fs::read_to_string(&moved).unwrap(), "x");
    pump(&mut a, "reload", |a| {
        a.panes
            .get(editor)
            .and_then(|p| p.doc())
            .is_some_and(|d| d.borrow().path.as_ref() == Some(&moved))
    })
    .await;
    pump(&mut a, "rescan", |a| a.index.contains("code/main.rs")).await;
    assert!(!a.index.contains("src/main.rs"));

    // c: copies; an existing name is refused.
    a.dispatch(Action::OpenPrompt {
        kind: PromptKind::CopyPath {
            from: "notes.txt".into(),
        },
        text: String::new(),
    });
    type_keys(&mut a, "c o d e / enter");
    pump(&mut a, "copy", |a| a.index.contains("code/notes.txt")).await;
    assert!(root.join("notes.txt").is_file());
    a.dispatch(Action::OpenPrompt {
        kind: PromptKind::CopyPath {
            from: "notes.txt".into(),
        },
        text: String::new(),
    });
    type_keys(&mut a, "c o d e enter");
    pump(&mut a, "refusal", |a| {
        a.state
            .status
            .as_ref()
            .is_some_and(|s| s.text.contains("already exists"))
    })
    .await;

    // d: only y deletes.
    let delete = || Action::OpenPrompt {
        kind: PromptKind::DeletePath { rel: "code".into() },
        text: String::new(),
    };
    a.dispatch(delete());
    type_keys(&mut a, "n enter");
    assert!(root.join("code").is_dir());
    a.dispatch(delete());
    type_keys(&mut a, "y enter");
    pump(&mut a, "delete", |a| !a.index.contains("code/main.rs")).await;
    assert!(!root.join("code").exists());
    assert!(!a.index.contains("code/notes.txt"));
}

#[tokio::test]
async fn language_server_problems_reach_the_editor() {
    let (_dir, root) = workspace();
    let mut a = app(&root);
    let server = hefest_lsp::fake::Server::start(|_, text| {
        text.find("oops")
            .map(|at| {
                vec![serde_json::json!({
                    "range": {"start": {"line": 0, "character": at},
                              "end": {"line": 0, "character": at + 4}},
                    "severity": 1, "message": "cannot find value `oops`", "source": "rustc"
                })]
            })
            .unwrap_or_default()
    });
    let fake = server.clone();
    a.lsp = lsp::Lsp::with_connect(Box::new(move |spec, root, on_event| {
        assert_eq!(
            spec.command, "rust-analyzer",
            "the built-in server for Rust"
        );
        Ok(fake.connect(root, on_event))
    }));
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: root.join("src").join("main.rs"),
        line: None,
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    let info = |a: &App| {
        a.panes
            .get(a.state.focused())
            .and_then(|p| p.status())
            .map(|s| s.info)
            .unwrap_or_default()
    };
    pump(&mut a, "opened", |_| {
        server
            .methods()
            .contains(&"textDocument/didOpen".to_string())
    })
    .await;
    assert!(!info(&a).contains("error"), "{}", info(&a));

    // Typing a mistake: the server sees the new text and the editor shows the problem.
    type_keys(&mut a, "o o p s");
    pump(&mut a, "problem", |a| info(a).contains("1 error")).await;
    assert!(screen(&mut a).contains("· cannot find value `oops` [rustc]"));
    type_keys(&mut a, "home f8");
    assert_eq!(
        a.state.status.as_ref().unwrap().text,
        "error: cannot find value `oops` [rustc]"
    );

    // Saving tells the server; fixing the text clears the problem.
    type_keys(&mut a, "ctrl+s");
    pump(&mut a, "save", |_| {
        server
            .methods()
            .contains(&"textDocument/didSave".to_string())
    })
    .await;
    type_keys(&mut a, "ctrl+z");
    pump(&mut a, "fixed", |a| !info(a).contains("error")).await;
    assert!(!screen(&mut a).contains("cannot find value"));
}
