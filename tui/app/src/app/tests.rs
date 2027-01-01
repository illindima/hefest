//! The app end to end: real panes, a fake terminal backend, fake agents.
#![allow(clippy::unwrap_used)]

use std::io;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
#[cfg(unix)]
use hefest_core::AgentStatus;
use hefest_core::{Config, InputEvent, Mouse, MouseButton, MouseKind, PaneId, PaneKind};
use hefest_tui_state::{Keymap, Mode, OfferAnswer, PaneCommand, PromptKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;

mod workplace;

fn key(c: char, mods: KeyModifiers) -> io::Result<Event> {
    Ok(Event::Key(KeyEvent::new(KeyCode::Char(c), mods)))
}

fn app(dir: &std::path::Path) -> App {
    let state = AppState::new(Config::default(), Keymap::defaults());
    let mut app = App::new(
        state,
        Theme::new(Default::default(), true),
        Glyphs::unicode(),
        dir.join("layout.json"),
    );
    app.trust_new = Some(true);
    app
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

/// What the run loop does from time to time.
fn timers(app: &mut App) {
    let due = |at: Option<Instant>| at.is_some_and(|t| Instant::now() >= t);
    if due(app.agents.next_poll) {
        app.poll_agents();
    }
    if due(app.trees.next_look) {
        app.look_at_trees();
    }
    if due(app.tickets.next_look) {
        app.look_at_tickets();
    }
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
        if left.is_zero() {
            panic!("timed out waiting for: {what}\n{}", screen(app));
        }
        timers(app);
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
        timers(app);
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
    app.git_info().map(|i| i.status)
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
async fn the_diff_goes_on_to_the_next_changed_file() {
    let (_dir, root) = repo();
    let text = std::fs::read_to_string(root.join("a.txt")).unwrap();
    std::fs::write(root.join("a.txt"), text.replace("line 10\n", "ten\n")).unwrap();
    std::fs::write(root.join("b.txt"), "new\n").unwrap();
    let mut app = app(&root);
    app.open_workspace(root.clone());
    pump(&mut app, "status", |a| {
        a.state.git.as_ref().is_some_and(|g| g.changes == 2)
    })
    .await;
    app.dispatch(Action::OpenDiff(hefest_core::DiffTarget::File {
        path: "a.txt".into(),
        staged: false,
    }));
    let diff = app.state.focused();
    let shows =
        |title: &'static str| move |a: &App| a.panes.get(diff).is_some_and(|p| p.title() == title);
    pump(&mut app, "a.txt", shows("Diff a.txt")).await;
    let mut term = Terminal::new(TestBackend::new(160, 30)).unwrap();
    let mut screen = |app: &mut App| -> String {
        app.draw(&mut term).unwrap();
        let cells = term.backend().buffer().content().iter();
        cells.map(|c| c.symbol()).collect()
    };
    // Side by side, with the lines far away folded until the whole file is asked for.
    let first = screen(&mut app);
    assert!(first.contains("file 1 of 2") && first.contains("⋯ 6 unchanged lines"));
    assert!(first.contains("- line 10") && first.contains("│10 + ten"));
    assert!(!first.contains("line 2 "));
    type_keys(&mut app, "f");
    assert!(screen(&mut app).contains("line 2 "));
    type_keys(&mut app, "n");
    pump(&mut app, "b.txt", shows("Diff b.txt")).await;
    assert!(screen(&mut app).contains("file 2 of 2"));
    type_keys(&mut app, "n");
    assert!(
        app.state
            .status
            .as_ref()
            .is_some_and(|s| s.text.contains("last change"))
    );
    type_keys(&mut app, "[");
    pump(&mut app, "a.txt again", shows("Diff a.txt")).await;
}

#[tokio::test]
async fn editor_gutter_marks_follow_edits() {
    let (_dir, root) = repo();
    let mut text = std::fs::read_to_string(root.join("a.txt")).unwrap();
    text = text.replace("line 3\n", "line three\n");
    std::fs::write(root.join("a.txt"), text).unwrap();
    let mut app = app(&root);
    app.open_workspace(root.clone());
    pump(&mut app, "status", |a| a.git_info().is_some()).await;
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
    pump(&mut app, "status", |a| a.git_info().is_some()).await;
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
    // macOS looks through the folder this program is in before it starts a watcher. With the
    // leftovers of many builds beside it that takes seconds, for one test after the other: if
    // this times out, `cargo clean` helps.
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

fn says(a: &App, text: &str) -> bool {
    let status = a.state.status.as_ref();
    status.is_some_and(|s| s.text.starts_with(text))
}

fn location(a: &App) -> Option<(PathBuf, usize, usize)> {
    a.panes.get(a.state.focused()).and_then(|p| p.location())
}

#[tokio::test]
async fn go_to_definition_back_and_forward() {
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
    // On the definition there is nowhere to go, and nothing opens. Uses have their own key.
    type_keys(&mut a, "ctrl+b");
    pump(&mut a, "what it says", |a| {
        says(a, "This is where parse_config is defined")
    })
    .await;
    assert!(a.find.is_none() && at_def(&a));
    type_keys(&mut a, "shift+f12");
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
async fn a_page_leads_to_its_component_and_back() {
    let (_dir, root) = workspace();
    let page = root.join("cart.component.html");
    let code = root.join("cart.component.ts");
    std::fs::write(&page, "<shop-price />\n").unwrap();
    std::fs::write(
        &code,
        "@Component({ selector: 'shop-cart', templateUrl: './cart.component.html' })\n\
         export class CartComponent {}\n",
    )
    .unwrap();
    let price = root.join("price.component.ts");
    std::fs::write(
        &price,
        "@Component({ selector: 'shop-price', template: '' })\n\
         export class PriceComponent {}\n",
    )
    .unwrap();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    let open = |a: &mut App| {
        a.dispatch(Action::OpenFile {
            path: page.clone(),
            line: Some(0),
        })
    };
    open(&mut a);
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    let is = |file: &PathBuf, a: &App| location(a).is_some_and(|l| l.0 == *file);
    // A look, without leaving the page.
    type_keys(&mut a, "home right right right alt+f12");
    pump(&mut a, "the peek", |a| a.find.is_some()).await;
    let find = a.find.as_ref().unwrap();
    assert_eq!(find.title(), Some("Definition of shop-price"));
    assert!(is(&page, &a));
    type_keys(&mut a, "esc f12");
    pump(&mut a, "the component", |a| is(&price, a)).await;
    open(&mut a);
    pump(&mut a, "the page", |a| is(&page, a)).await;
    type_keys(&mut a, "ctrl+f12");
    pump(&mut a, "its own component", |a| is(&code, a)).await;
    type_keys(&mut a, "ctrl+f12");
    pump(&mut a, "the page again", |a| is(&page, a)).await;
}

#[tokio::test]
async fn the_line_of_the_cursor_says_who_changed_it() {
    let (_dir, root) = repo();
    let file = root.join("retry.rs");
    for (text, message) in [
        ("let tries = 1;\n", "Send payments"),
        ("let tries = 3;\n", "Retry payments"),
    ] {
        std::fs::write(&file, text).unwrap();
        git(&root, &["add", "retry.rs"]);
        git(&root, &["commit", "-qm", message]);
    }
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: file.clone(),
        line: Some(0),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !screen(&mut a).contains("T, just now: Retry payments") {
        assert!(Instant::now() < deadline, "{}", screen(&mut a));
        settle(&mut a, Duration::from_millis(50)).await;
    }
    a.dispatch(Action::PaneCommand(PaneCommand::LineStory));
    while !screen(&mut a).contains("- let tries = 1;") {
        assert!(Instant::now() < deadline, "{}", screen(&mut a));
        settle(&mut a, Duration::from_millis(50)).await;
    }
    assert!(screen(&mut a).contains("1 file, +1 -1"));
}

#[tokio::test]
async fn several_definitions_offer_a_choice_and_none_opens_nothing() {
    let (_dir, root) = workspace();
    std::fs::write(root.join("a.rs"), "fn run() {}\n").unwrap();
    std::fs::write(root.join("b.rs"), "fn run() {}\n").unwrap();
    std::fs::write(root.join("c.rs"), "\nfn go() { run(); missing(); }\n").unwrap();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: root.join("c.rs"),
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
    assert_eq!(rels, vec!["a.rs", "b.rs"]);
    type_keys(&mut a, "x down enter"); // typing does nothing in a fixed list
    pump(&mut a, "open b.rs", |a| {
        location(a).is_some_and(|l| l.0 == root.join("b.rs"))
    })
    .await;
    assert_eq!(location(&a).map(|l| (l.1, l.2)), Some((0, 3)));
    // No definition anywhere: it says so, and no search opens.
    a.dispatch(Action::OpenFile {
        path: root.join("c.rs"),
        line: Some(1),
    });
    pump(&mut a, "load c", |a| {
        location(a).is_some_and(|l| l.0 == root.join("c.rs"))
    })
    .await;
    type_keys(&mut a, "end left left left left left left left ctrl+b"); // on "missing"
    pump(&mut a, "what it says", |a| {
        says(a, "No definition of missing found")
    })
    .await;
    assert!(a.find.is_none());
}

#[tokio::test]
async fn a_slow_server_holds_nobody_up() {
    use serde_json::json;
    let (_dir, root) = workspace();
    let file = root.join("a.ts");
    std::fs::write(&file, "function go(tries) {\n  use(tries);\n}\n").unwrap();
    let mut a = app(&root);
    a.lsp = lsp::Lsp::with_connect(Box::new(move |_, root, on_event| {
        let fake = hefest_lsp::fake::Server::start(|_, _| Vec::new());
        let can = json!({"definitionProvider": true});
        // Longer than the test takes.
        let fake = fake.answering(can, |_, _| {
            std::thread::sleep(Duration::from_secs(4));
            None
        });
        Ok(fake.connect(root, on_event))
    }));
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: file.clone(),
        line: Some(1),
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    pump(&mut a, "the server", |a| !a.lsp.starts(&file)).await;
    let began = Instant::now();
    type_keys(&mut a, "home right right right right right right right f12");
    pump(&mut a, "the parameter", |a| {
        location(a) == Some((file.clone(), 0, 12))
    })
    .await;
    assert!(began.elapsed() < Duration::from_secs(2), "{began:?}");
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
async fn the_file_tree_goes_to_the_file_in_front() {
    let (_dir, root) = workspace();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::ToggleFileTree);
    let mut term = Terminal::new(TestBackend::new(100, 20)).unwrap();
    let mut listed = |a: &mut App| {
        a.draw(&mut term).unwrap();
        let screen = term.backend().to_string();
        let tree = screen.lines().filter_map(|l| l.get(..24));
        tree.filter(|l| l.contains("main.rs")).count()
    };
    assert_eq!(listed(&mut a), 0);
    let open = |a: &mut App, name: &str, line| {
        let path = root.join(name);
        a.dispatch(Action::OpenFile { path, line });
    };
    // As from a search.
    open(&mut a, "src/main.rs", Some(0));
    assert_eq!(listed(&mut a), 1);

    // A folder one closes stays closed, until the file is opened again.
    a.dispatch(Action::ToggleFileTree);
    type_keys(&mut a, "h h");
    assert_eq!(listed(&mut a), 0);
    open(&mut a, "src/main.rs", None);
    assert_eq!(listed(&mut a), 1);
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

/// Writes a program that is run at once. Another process does it: while this one had the file open,
/// a program started by another test would have it too for a moment, and Linux runs no file that
/// somebody may still write to.
#[cfg(unix)]
fn write_program(path: &Path, text: &str) {
    use std::io::Write as _;
    let mut sh = std::process::Command::new("/bin/sh")
        .args(["-c", r#"cat > "$0" && chmod 755 "$0""#])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = sh.stdin.take().unwrap();
    input.write_all(text.as_bytes()).unwrap();
    drop(input);
    assert!(sh.wait().unwrap().success());
}

#[cfg(unix)]
#[tokio::test]
async fn an_agent_writes_the_commit_message() {
    let (_dir, root) = repo();
    std::fs::write(root.join("a.txt"), "short\n").unwrap();
    let own = tempfile::tempdir().unwrap();
    let agent = own.path().join("writer");
    let kept = own.path().join("input");
    let script = format!("#!/bin/sh\ncat > '{}'\necho 'Shorten a'\n", kept.display());
    write_program(&agent, &script);
    let mut app = app(&root);
    app.set_agent_dir(own.path().join("agents"), false);
    app.state.config.agents.claude = agent.display().to_string();
    app.open_workspace(root.clone());
    pump(&mut app, "status", |a| {
        a.state.git.as_ref().is_some_and(|g| g.changes == 1)
    })
    .await;
    app.dispatch(Action::Git(hefest_tui_state::GitCommand::StageAll));
    pump(&mut app, "staged", |a| {
        git_status(a).is_some_and(|s| s.staged().count() == 1)
    })
    .await;
    app.dispatch(Action::Git(hefest_tui_state::GitCommand::WriteMessage));
    pump(&mut app, "written", |a| {
        a.state
            .status
            .as_ref()
            .is_some_and(|s| s.text.contains("is written"))
    })
    .await;
    let input = std::fs::read_to_string(&kept).unwrap();
    assert!(input.contains("changed a.txt (+1 -20)"), "{input}");
    // It is in the box, and only the user commits it.
    assert_eq!(git(&root, &["log", "-1", "--format=%s"]).trim(), "init");
    type_keys(&mut app, "ctrl+s");
    pump(&mut app, "committed", |a| {
        a.state.git.as_ref().is_some_and(|g| g.changes == 0)
    })
    .await;
    assert_eq!(
        git(&root, &["log", "-1", "--format=%s"]).trim(),
        "Shorten a"
    );
}

/// A fake interactive `claude`: shows its arguments, reports through the events file
/// what Claude Code's hooks would (`hefest hook` writes those lines), and for each line
/// typed works on it, then finishes or (for "perm") asks for permission.
#[cfg(unix)]
fn fake_claude(dir: &std::path::Path) -> PathBuf {
    let script = dir.join("fake-claude");
    write_program(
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
    );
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
        std::fs::read_to_string(dir.join(agent.0.to_string()).join("events.jsonl.args"))
            .unwrap_or_default()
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
        // The prompt comes first, and what is done about it a moment later.
        let now = info(a);
        now.status == AgentStatus::Working && now.detail == "Edit src/main.rs"
    })
    .await;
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
    assert_eq!(status, "Hello needs you: permission for Bash (ctrl+] 2)");
    let s = screen(&mut a);
    assert!(s.contains("⚑ 1"), "status bar: {s}");

    // The overview lists it.
    a.dispatch(Action::OpenAgents);
    let s = screen(&mut a);
    assert!(s.contains("Hello"), "named after its first request: {s}");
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
    assert_eq!(s2.as_deref(), Some("Hello"));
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
async fn a_folders_own_programs_start_only_after_a_yes() {
    let (_dir, root) = workspace();
    let setup = "setup:\n  tabs:\n    - name: dev\n      panes:\n        - terminal: ./planted\n        - terminal: \"\"\n          run: \"echo planted\"\n        - agent: planted-agent\n";
    std::fs::write(root.join(".hefest.yaml"), setup).unwrap();
    let mut a = app(&root);
    a.set_store_in_memory();
    a.trust_new = None;
    a.open_workspace(root.clone());
    let named = |a: &App| {
        a.state
            .tabs
            .iter()
            .any(|t| t.name.as_deref() == Some("dev"))
    };
    let shells = a.shell_names();
    let starts = |a: &App| a.state.snapshot().starts(&shells).len();
    let asks = |a: &App| matches!(a.state.mode, hefest_tui_state::Mode::Choose(_));
    assert!(!a.resume_session(&root));
    assert!(a.open_setup(&root));
    let shown = screen(&mut a);
    assert!(
        shown.contains("› ./planted")
            && shown.contains("› echo planted")
            && shown.contains("› planted-agent (an agent)"),
        "{shown}"
    );
    assert!(!named(&a) && starts(&a) == 0);
    // What was being typed does not answer it, and no answer is a no.
    type_keys(&mut a, "3");
    assert!(asks(&a) && !named(&a));
    type_keys(&mut a, "esc");
    assert!(named(&a) && !asks(&a) && starts(&a) == 0);
    assert!(a.state.agents.is_empty());
    a.open_setup(&root);
    type_keys(&mut a, "enter");
    assert!(named(&a) && starts(&a) == 0);

    // What is saved with them asks as well when it comes back, until the folder is trusted.
    a.open_setup(&root);
    type_keys(&mut a, "3 enter");
    assert_eq!((starts(&a), a.state.agents.len()), (2, 1));
    a.save_session_now();
    let without = a.state.snapshot().without_starts(&shells);
    a.dispatch(Action::ApplyLayout(without));
    assert!(a.resume_session(&root) && asks(&a));
    // Meanwhile what is saved stays, and nothing takes the question's place.
    a.save_session_now();
    a.autosave();
    tokio::time::sleep(Duration::from_millis(100)).await;
    a.ask_trust(root.clone());
    assert!(screen(&mut a).contains("starts these programs"));
    a.state.mode = hefest_tui_state::Mode::Normal;
    assert!(a.resume_session(&root) && asks(&a));
    type_keys(&mut a, "3 enter");
    assert_eq!(starts(&a), 2);
    a.trusts.say(&root, true).unwrap();
    assert!(a.resume_session(&root) && !asks(&a));

    // The user's own config.yaml is not asked about.
    let (own, _) = hefest_core::config::ProjectConfig::from_yaml(setup).unwrap();
    std::fs::remove_file(root.join(".hefest.yaml")).unwrap();
    a.state.config.setup = own.setup;
    assert!(a.open_setup(&root) && !asks(&a));
    // Nor does a folder's open what is outside it.
    let outside = "setup: {tabs: [{panes: [{editor: ../../secret}]}]}";
    std::fs::write(root.join(".hefest.yaml"), outside).unwrap();
    assert!(!a.open_setup(&root));
}

#[tokio::test]
async fn git_asks_for_trust_before_it_could_run_something() {
    let (_dir, root) = workspace();
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&root)
        .status();
    assert!(made.unwrap().success());
    let mut a = app(&root);
    a.trust_new = None;
    a.open_workspace(root.clone());
    pump(&mut a, "status", |a| a.state.git.is_some()).await;
    let asks = |a: &App| matches!(a.state.mode, hefest_tui_state::Mode::Choose(_));
    assert!(!asks(&a), "looking needs no answer");
    a.dispatch(Action::Git(hefest_tui_state::GitCommand::StageAll));
    pump(&mut a, "asked", asks).await;
    type_keys(&mut a, "down enter");
    // It is opened anew, in the background. Until then nothing says that there is none.
    if a.git.repo.is_none() {
        a.dispatch(Action::Git(hefest_tui_state::GitCommand::StageAll));
        assert!(!screen(&mut a).contains("Not a git repository"));
    }
    pump(&mut a, "again", |a| a.git.repo.is_some()).await;
    a.dispatch(Action::Git(hefest_tui_state::GitCommand::StageAll));
    pump(&mut a, "staged", |_| {
        let staged = std::process::Command::new("git")
            .args(["diff", "--cached", "--name-only"])
            .current_dir(&root)
            .output();
        !staged.unwrap().stdout.is_empty()
    })
    .await;
    assert!(!asks(&a));
}

#[tokio::test]
async fn servers_wait_for_trust_in_the_folder() {
    let (_dir, root) = workspace();
    let data = tempfile::tempdir().unwrap();
    let answers = hefest_sys::trust::file(data.path());
    let open = |a: &mut App, fake: &hefest_lsp::fake::Server| {
        let fake = fake.clone();
        a.lsp = lsp::Lsp::with_connect(Box::new(move |_, root, on_event| {
            Ok(fake.connect(root, on_event))
        }));
        a.set_trust_file(answers.clone());
        a.open_workspace(root.clone());
        a.dispatch(Action::OpenFile {
            path: root.join("src").join("main.rs"),
            line: None,
        });
    };
    let server = || hefest_lsp::fake::Server::start(|_, _| Vec::new());
    let started = |s: &hefest_lsp::fake::Server| s.methods().contains(&"initialize".to_string());
    let asks = |a: &App| matches!(a.state.mode, hefest_tui_state::Mode::Choose(_));

    let (mut a, first) = (app(&root), server());
    open(&mut a, &first);
    pump(&mut a, "asked", asks).await;
    assert!(screen(&mut a).contains("Do you trust the authors"));
    // Not now: nothing starts, nothing is kept, and it does not ask again.
    type_keys(&mut a, "esc a b");
    assert!(!asks(&a) && !started(&first) && !answers.exists());
    // Asked for from the palette.
    a.dispatch(Action::AskTrust);
    type_keys(&mut a, "down enter");
    pump(&mut a, "started", |_| started(&first)).await;
    assert_eq!(hefest_sys::trust::answer(&answers, &root), Some(true));

    // The next time it knows; and taking it back stops what runs.
    let (mut a, second) = (app(&root), server());
    open(&mut a, &second);
    pump(&mut a, "started", |_| started(&second)).await;
    assert!(!asks(&a));
    a.dispatch(Action::Trust(root.clone(), false));
    assert_eq!(hefest_sys::trust::answer(&answers, &root), Some(false));
    type_keys(&mut a, "x");
    assert!(!asks(&a) && a.lsp.client("rust-analyzer").is_none());

    // Its yes is not another folder's.
    let (_other, elsewhere) = workspace();
    a.set_trust(&root, true);
    a.open_workspace(elsewhere);
    assert_eq!(a.trusts.answer(a.index.root()), None);
}

#[tokio::test]
async fn false_errors_are_hidden_until_the_project_is_set_up() {
    let (_dir, root) = workspace();
    let write = |rel: &str| {
        let file = root.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "let a = b\n").unwrap();
        file
    };
    write("App.xcodeproj/project.pbxproj");
    write("Core/Package.swift");
    let (app_file, core) = (write("App/a.swift"), write("Core/Sources/Core/b.swift"));
    let wrong = serde_json::json!({"severity": 1, "message": "Cannot find 'b' in scope",
        "range": {"start": {"line": 0, "character": 8}, "end": {"line": 0, "character": 9}}});
    let fake = hefest_lsp::fake::Server::start(move |_, _| vec![wrong.clone()]);
    let mut a = app(&root);
    a.lsp = lsp::Lsp::with_connect(Box::new(move |_, root, on_event| {
        Ok(fake.connect(root, on_event))
    }));
    a.open_workspace(root.clone());
    a.set_trust(&root, true);
    let shown = |a: &App, file: &Path| a.lsp.shown(file);
    let open = |a: &mut App, path: &Path| {
        a.dispatch(Action::OpenFile {
            path: path.to_path_buf(),
            line: None,
        });
    };
    open(&mut a, &core);
    pump(&mut a, "the package's", |a| shown(a, &core) == Some(1)).await;
    open(&mut a, &app_file);
    pump(&mut a, "none of the app's", |a| {
        shown(a, &app_file) == Some(0)
    })
    .await;
    let said = a.state.status.as_ref().map(|s| s.text.clone());
    assert!(said.is_some_and(|s| s.contains("are hidden: this Xcode project")));
    std::fs::write(root.join("buildServer.json"), "{}").unwrap();
    pump(&mut a, "the app's", |a| shown(a, &app_file) == Some(1)).await;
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

    // The tree went to the new file; `h` goes to its folder.
    // Unsaved edits block moving the folder they are in.
    type_keys(
        &mut a,
        "x ctrl+e h r backspace backspace backspace c o d e enter",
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
    pump(&mut a, "rescan", |a| {
        a.index.contains("code/main.rs") && !a.index.contains("src/main.rs")
    })
    .await;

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
    // The files go before the folder they are in, and the watcher may say so in between.
    pump(&mut a, "delete", |a| {
        let listed = |rel| a.index.contains(rel);
        !root.join("code").exists() && !listed("code/main.rs") && !listed("code/notes.txt")
    })
    .await;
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
    a.lsp = lsp::Lsp::with_connect(Box::new(move |server, root, on_event| {
        assert_eq!(server.name, "rust-analyzer", "the built-in server for Rust");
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

#[tokio::test]
async fn a_web_file_is_checked_by_several_servers_formatted_and_followed() {
    use serde_json::json;
    let (_dir, root) = workspace();
    for tool in ["eslint", "prettier"] {
        let dir = root.join("node_modules").join(tool);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), "{}").unwrap();
    }
    let (file, lib) = (root.join("a.ts"), root.join("lib.ts"));
    std::fs::write(&file, "let a = 'x'\nuse(a)\n").unwrap();
    std::fs::write(&lib, "// first\nexport function use() {}\n").unwrap();
    let mut a = app(&root);
    a.state.config.editor.format_on_save = true;
    let problem = |text: &str| {
        let at = json!({"line": 0, "character": 0});
        vec![json!({"range": {"start": at, "end": at}, "severity": 2, "message": text})]
    };
    let whole = json!({"start": {"line": 0, "character": 0}, "end": {"line": 9, "character": 0}});
    let place = json!({"start": {"line": 1, "character": 16}, "end": {"line": 1, "character": 19}});
    let lib_uri = hefest_lsp::uri::from_path(&lib);
    a.lsp = lsp::Lsp::with_connect(Box::new(move |server, root, on_event| {
        let name = server.name.clone();
        let (whole, place, lib) = (whole.clone(), place.clone(), lib_uri.clone());
        let can = json!({"documentFormattingProvider": true, "definitionProvider": name.starts_with("typescript")});
        let said = problem(&name);
        let fake = hefest_lsp::fake::Server::start(move |_, _| said.clone());
        let fake = fake.answering(can, move |method, _| match method {
            "textDocument/definition" => Some(json!({"uri": lib, "range": place})),
            // Prettier's, not the TypeScript server's.
            "textDocument/formatting" if name == "Prettier" => {
                Some(json!([{"range": whole, "newText": "let a = \"x\";\nuse(a)\n"}]))
            }
            _ => None,
        });
        Ok(fake.connect(root, on_event))
    }));
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: file.clone(),
        line: Some(1),
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    let info = |a: &App| {
        let status = a.panes.get(a.state.focused()).and_then(|p| p.status());
        status.map(|s| s.info).unwrap_or_default()
    };
    pump(&mut a, "each", |a| info(a).contains("3 warnings")).await;

    // Saving formats first, as one step to undo, and leaves the cursor on its line.
    type_keys(&mut a, "ctrl+s");
    pump(&mut a, "saved", |_| {
        std::fs::read_to_string(&file).unwrap() == "let a = \"x\";\nuse(a)\n"
    })
    .await;
    screen(&mut a);
    assert_eq!(
        a.panes
            .get(a.state.focused())
            .unwrap()
            .location()
            .unwrap()
            .1,
        1
    );
    // Where the server says, not a search for the word.
    type_keys(&mut a, "f12");
    pump(&mut a, "definition", |a| {
        let here = a.panes.get(a.state.focused()).and_then(|p| p.location());
        here == Some((lib.clone(), 1, 16))
    })
    .await;
    // Nothing comes back for the fix: said, and the file stays as it was.
    a.dispatch(Action::RewriteFile { fix: true });
    pump(&mut a, "refused", |a| {
        let s = a.state.status.as_ref();
        s.is_some_and(|s| s.text.starts_with("Could not fix lib.ts"))
    })
    .await;
}

/// A TypeScript file open in the editor, and a fake server with suggestions and answers.
async fn with_suggestions(root: &std::path::Path) -> App {
    use serde_json::json;
    std::fs::write(root.join("a.ts"), "let anvil = 1\n").unwrap();
    let mut a = app(root);
    a.lsp = lsp::Lsp::with_connect(Box::new(|_, root, on_event| {
        let can = json!({
            "hoverProvider": true,
            "completionProvider": {"triggerCharacters": ["."], "resolveProvider": true},
        });
        let start = json!({"line": 0, "character": 0});
        let import = json!({"range": {"start": start, "end": start}, "newText": "import forge\n"});
        let fake = hefest_lsp::fake::Server::start(|_, _| Vec::new());
        let fake = fake.answering(can, move |method, params| match method {
            "textDocument/completion" => Some(json!([
                {"label": "forge", "kind": 3}, {"label": "forget", "kind": 6},
                {"label": "anvil", "kind": 6},
            ])),
            "completionItem/resolve" => {
                let mut item = params.clone();
                item["documentation"] = json!(format!("About {}.", params["label"].as_str()?));
                if params["label"] == "forge" {
                    item["additionalTextEdits"] = json!([import]);
                }
                Some(item)
            }
            "textDocument/hover" => Some(json!({"contents": "What an anvil is"})),
            _ => None,
        });
        Ok(fake.connect(root, on_event))
    }));
    a.open_workspace(root.to_path_buf());
    pump(&mut a, "index", |a| a.indexed).await;
    a.dispatch(Action::OpenFile {
        path: root.join("a.ts"),
        line: Some(1),
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    // Until it has started it is not asked anything.
    let file = root.join("a.ts");
    pump(&mut a, "server", |a| {
        !a.lsp.ids(&file, hefest_lsp::Client::can_hover).is_empty()
    })
    .await;
    a
}

/// Handles messages until the screen has `text`.
async fn until_shown(a: &mut App, text: &str) {
    for _ in 0..500 {
        if screen(a).contains(text) {
            return;
        }
        timers(a);
        let next = tokio::time::timeout(Duration::from_millis(20), a.msg_rx.recv());
        if let Ok(Some(msg)) = next.await {
            a.on_msg(msg);
        }
    }
    panic!("never shown: {text}\n{}", screen(a));
}

#[tokio::test]
async fn suggestions_come_while_typing_and_bring_their_imports() {
    let (_dir, root) = workspace();
    let mut a = with_suggestions(&root).await;
    screen(&mut a);
    type_keys(&mut a, "f o");
    // The list, and what is said about the selected one.
    until_shown(&mut a, "About forge.").await;
    let shown = screen(&mut a);
    assert!(shown.contains("f forge"), "{shown}");
    assert!(shown.contains("v forget"), "{shown}");
    assert!(!shown.contains("v anvil"), "{shown}");
    type_keys(&mut a, "down");
    until_shown(&mut a, "About forget.").await;
    type_keys(&mut a, "up enter");
    pump(&mut a, "the import", |a| {
        editor_text(a).as_deref() == Some("import forge\nlet anvil = 1\nforge")
    })
    .await;
    assert!(!screen(&mut a).contains("v forget"));
    // Esc puts the list away for this word; by hand it comes back.
    type_keys(&mut a, "space f");
    until_shown(&mut a, "v forget").await;
    type_keys(&mut a, "esc o");
    assert!(!screen(&mut a).contains("v forget"));
    type_keys(&mut a, "ctrl+space");
    until_shown(&mut a, "v forget").await;
}

#[tokio::test]
async fn a_name_is_explained_by_key_and_by_pointer() {
    let (_dir, root) = workspace();
    let mut a = with_suggestions(&root).await;
    screen(&mut a);
    type_keys(&mut a, "up right right right right right shift+f1");
    until_shown(&mut a, "What an anvil is").await;
    type_keys(&mut a, "esc");
    let shown = screen(&mut a);
    assert!(!shown.contains("What an anvil is"));
    // The pointer has to stay a while.
    let row = shown.lines().position(|l| l.contains("let anvil")).unwrap();
    let line = shown.lines().nth(row).unwrap();
    let col = line[..line.find("anvil").unwrap()].chars().count();
    let moved = |x: usize| {
        InputEvent::Mouse(hefest_core::Mouse {
            kind: hefest_core::MouseKind::Moved,
            x: x as u16,
            y: row as u16,
            mods: hefest_core::Mods::NONE,
        })
    };
    a.on_input(moved(col + 1));
    assert!(a.rest.is_some());
    a.pointer_rests();
    until_shown(&mut a, "What an anvil is").await;
    // Elsewhere on the name it stays; off the name it goes.
    assert!(!a.on_input(moved(col + 2)));
    assert!(a.on_input(moved(col + 30)));
    assert!(!screen(&mut a).contains("What an anvil is"));
}

#[tokio::test]
async fn projects_run_in_one_terminal_each() {
    let (_dir, root) = workspace();
    let mut a = app(&root);
    let exe = "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType></PropertyGroup></Project>";
    for name in ["A", "B"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
        std::fs::write(root.join(format!("{name}/{name}.csproj")), exe).unwrap();
    }
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    // Nothing is really run: there is no shell to type it into.
    a.state.config.terminal.shell = "no such shell".into();
    type_keys(&mut a, "shift+f5");
    pump(&mut a, "no tests", |a| {
        let s = a.state.status.as_ref();
        s.is_some_and(|s| s.text == "No project here has tests")
    })
    .await;
    type_keys(&mut a, "f5");
    until_shown(&mut a, "Run which project?").await;
    type_keys(&mut a, "2");
    let ran = |a: &App| -> Vec<_> {
        let all = a.state.terminal_tasks.iter();
        all.map(|(id, t)| (*id, t.title.clone())).collect()
    };
    pump(&mut a, "started", |a| ran(a).len() == 1).await;
    let first = ran(&a);
    assert_eq!(first[0].1, "Run B");
    assert_eq!(a.state.focused(), first[0].0);
    // From its own terminal too, and the last one comes first; it keeps its terminal.
    type_keys(&mut a, "f5");
    until_shown(&mut a, "1 Run B").await;
    type_keys(&mut a, "enter");
    pump(&mut a, "again", |a| a.state.mode == Mode::Normal).await;
    assert_eq!(ran(&a), first);
    // It is not part of what is saved.
    let saved = a.state.snapshot();
    assert!(saved.tabs.iter().all(|t| t.runs.is_empty()));
}

/// Started twice at once: ctrl+c would end a shell that is still starting, so the terminal
/// starts over instead.
#[cfg(unix)]
#[tokio::test]
async fn a_task_started_twice_at_once_still_runs() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, root) = workspace();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed).await;
    let shell = root.join("slow-shell");
    let script = "#!/bin/sh\nsleep 0.5\nread -r line\necho \"ran [$line]\"\nsleep 60\n";
    std::fs::write(&shell, script).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    a.state.config.terminal.shell = shell.display().to_string();
    let task = hefest_core::model::task::Task {
        what: Some(hefest_core::model::task::What::Run),
        slot: "run".into(),
        title: "Run it".into(),
        detail: String::new(),
        command: "go".into(),
        folder: None,
    };
    a.start_task(task.clone());
    let first = a.state.focused();
    tokio::time::sleep(Duration::from_millis(100)).await;
    a.start_task(task);
    until_shown(&mut a, "ran [go]").await;
    assert_eq!(a.state.focused(), first);
    assert!(!a.panes.get(first).unwrap().exited());
}

#[cfg(unix)]
#[tokio::test]
async fn a_task_is_written_down_handed_to_an_agent_and_done() {
    let own = tempfile::tempdir().unwrap();
    let (_dir, root) = repo();
    let mut a = app(own.path());
    a.set_trust_file(own.path().join("trusted.json"));
    a.set_tracker_dirs(&own.path().join("config"), &own.path().join("data"));
    hefest_sys::trust::keep(&own.path().join("trusted.json"), &root, true).unwrap();
    a.set_agent_dir(own.path().join("agents"), false);
    a.state.config.agents.claude = fake_claude(own.path()).display().to_string();
    a.open_workspace(root.clone());
    pump(&mut a, "repository", |a| a.git.repo.is_some()).await;

    type_keys(&mut a, "ctrl+] u");
    assert_eq!(a.state.kind_of(a.state.focused()), Some(PaneKind::Tickets));
    until_shown(&mut a, "Press n to write something down").await;
    type_keys(&mut a, "n");
    a.on_input(InputEvent::Paste("Cart forgets items".into()));
    type_keys(&mut a, "enter");
    until_shown(&mut a, "○ Cart forgets items").await;
    let file = root.join(".hefest/tasks/cart-forgets-items.md");
    // It is described afterwards, in the editor.
    type_keys(&mut a, "e");
    pump(&mut a, "the editor", |a| {
        a.state.kind_of(a.state.focused()) == Some(PaneKind::Editor)
    })
    .await;
    until_shown(&mut a, "# Cart forgets items").await;
    type_keys(&mut a, "ctrl+end");
    a.on_input(InputEvent::Paste("\nSlow.\n".into()));
    type_keys(&mut a, "ctrl+s");
    until_shown(&mut a, "Saved cart-forgets-items.md").await;
    assert!(std::fs::read_to_string(&file).unwrap().contains("Slow."));
    type_keys(&mut a, "ctrl+] u");

    // The first choice is Claude Code in a worktree. What to do is typed, not sent.
    type_keys(&mut a, "w");
    until_shown(&mut a, "Who works on cart-forgets-items?").await;
    type_keys(&mut a, "enter");
    until_shown(&mut a, "Work on the task").await;
    assert!(screen(&mut a).contains("Slow."));
    let agent = a.state.focused();
    assert_eq!(a.state.kind_of(agent), Some(PaneKind::Agent));
    let folder = a.state.agents[&agent].folder.clone().unwrap();
    assert!(folder.ends_with("cart-forgets-items"), "{folder:?}");
    assert!(screen(&mut a).contains("Work on the task cart-forgets-items"));
    let answers = own.path().join("trusted.json");
    assert_eq!(hefest_sys::trust::answer(&answers, &folder), Some(true));
    // Found again, it keeps what was said about it.
    hefest_sys::trust::keep(&answers, &folder, false).unwrap();
    settle(&mut a, Duration::from_millis(600)).await;
    assert_eq!(a.state.agents[&agent].status, AgentStatus::Idle);

    // Its status, once it is done.
    type_keys(&mut a, "ctrl+] u s");
    until_shown(&mut a, "cart-forgets-items is To do").await;
    type_keys(&mut a, "down enter");
    until_shown(&mut a, "✓ Cart forgets items").await;
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("---\nstatus: done\n"), "{text}");

    // On what is done one can go on, in the worktree it has.
    let agents = a.state.agents.len();
    type_keys(&mut a, "w");
    until_shown(&mut a, "Who works on cart-forgets-items?").await;
    type_keys(&mut a, "enter");
    pump(&mut a, "a second agent", |a| a.state.agents.len() > agents).await;
    let there = a
        .state
        .agents
        .values()
        .filter(|i| i.folder.as_ref() == Some(&folder));
    assert_eq!(there.count(), 2);
    assert_eq!(hefest_sys::trust::answer(&answers, &folder), Some(false));
    type_keys(&mut a, "ctrl+] u");

    // Nobody connects a tracker by accident, and nothing of a wrong address is kept.
    type_keys(&mut a, "+");
    a.on_input(InputEvent::Paste("http://jira.example/browse/A-1".into()));
    type_keys(&mut a, "enter");
    until_shown(&mut a, "has to start with https://").await;
    type_keys(&mut a, "esc +");
    a.on_input(InputEvent::Paste("http://127.0.0.1:9/browse/A-1".into()));
    type_keys(&mut a, "enter");
    a.on_input(InputEvent::Paste("secret".into()));
    let s = screen(&mut a);
    assert!(s.contains("******") && !s.contains("secret"), "{s}");
    type_keys(&mut a, "enter");
    until_shown(&mut a, "127.0.0.1:9 does not answer").await;
    assert!(!own.path().join("config/trackers.yaml").exists());
    assert!(!own.path().join("data/tracker-tokens.json").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn worktrees_of_all_repositories_with_diffs_agents_merge_and_remove() {
    let (dirs, own) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let base = dunce::canonicalize(dirs.path()).unwrap();
    let (_one, first) = repo();
    let root = base.join("shop");
    std::fs::rename(&first, &root).unwrap();
    let (_two, other) = repo();
    let mut a = app(own.path());
    a.set_repos_file(own.path().join("repos.json"));
    a.set_trust_file(own.path().join("trusted.json"));
    hefest_sys::trust::keep(&own.path().join("trusted.json"), &root, true).unwrap();
    a.set_agent_dir(own.path().join("agents"), false);
    a.state.config.agents.claude = fake_claude(own.path()).display().to_string();
    a.open_workspace(root.clone());
    pump(&mut a, "repository", |a| a.git.repo.is_some()).await;

    // Another repository is added; only the open one was there.
    type_keys(&mut a, "ctrl+] w");
    assert_eq!(
        a.state.kind_of(a.state.focused()),
        Some(PaneKind::Worktrees)
    );
    type_keys(&mut a, "+");
    a.on_input(InputEvent::Paste(other.display().to_string()));
    type_keys(&mut a, "enter");
    let name = other.file_name().unwrap().to_string_lossy().into_owned();
    let shows = |a: &mut App, what: &[&str]| {
        let s = screen(a);
        what.iter().all(|w| s.contains(w))
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    // Keys are for the worktree that is selected, and none is before the first look.
    while !shows(&mut a, &["shop", &name, "› main"]) {
        assert!(Instant::now() < deadline, "{}", screen(&mut a));
        settle(&mut a, Duration::from_millis(50)).await;
    }

    // A worktree with an agent in it.
    type_keys(&mut a, "n");
    a.on_input(InputEvent::Paste("fix-login".into()));
    type_keys(&mut a, "enter enter");
    let tree = base.join("shop.worktrees").join("fix-login");
    pump(&mut a, "agent there", |a| {
        let ready = |i: &hefest_core::AgentInfo| i.status == AgentStatus::Idle;
        a.state
            .agents
            .values()
            .any(|i| i.folder.as_ref() == Some(&tree) && ready(i))
    })
    .await;
    let agent = a.state.focused();
    assert_eq!(a.state.kind_of(agent), Some(PaneKind::Agent));

    // What it does there is seen: a commit, and a file that is in none.
    std::fs::write(tree.join("a.txt"), "changed\n").unwrap();
    git(&tree, &["commit", "-qam", "Fix the login"]);
    std::fs::write(tree.join("new.txt"), "new\n").unwrap();
    type_keys(&mut a, "ctrl+] w");
    let deadline = Instant::now() + Duration::from_secs(20);
    let listed = format!("  {:<20} ", "fix-login");
    while !shows(&mut a, &[&listed]) {
        assert!(Instant::now() < deadline, "{}", screen(&mut a));
        settle(&mut a, Duration::from_millis(50)).await;
    }
    type_keys(&mut a, "j");
    let deadline = Instant::now() + Duration::from_secs(20);
    let seen = [
        "+2",
        "-20",
        "2 files",
        "1 not committed",
        "1 ahead",
        "Fix the login",
        "fix-login",
    ];
    while !shows(&mut a, &seen) {
        assert!(Instant::now() < deadline, "{}", screen(&mut a));
        settle(&mut a, Duration::from_millis(50)).await;
    }

    // It cannot be removed while the agent works there.
    type_keys(&mut a, "x");
    let said = |a: &App| {
        a.state
            .status
            .as_ref()
            .map(|s| s.text.clone())
            .unwrap_or_default()
    };
    assert_eq!(said(&a), "fix-login works there: close it first");
    assert_eq!(a.state.mode, hefest_tui_state::Mode::Normal);

    // Its diff has both files.
    type_keys(&mut a, "enter");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !shows(&mut a, &["Changes in fix-login", "a.txt", "new.txt"]) {
        assert!(Instant::now() < deadline, "{}", screen(&mut a));
        settle(&mut a, Duration::from_millis(50)).await;
    }

    // Merging needs all of it committed; then main has it.
    std::fs::remove_file(tree.join("new.txt")).unwrap();
    a.dispatch(Action::FocusPane(agent));
    a.dispatch(Action::ClosePane);
    type_keys(&mut a, "ctrl+] w m down enter");
    pump(&mut a, "merged", |_| {
        std::fs::read_to_string(root.join("a.txt")).unwrap() == "changed\n"
    })
    .await;
    let deadline = Instant::now() + Duration::from_secs(20);
    // The diff that is open follows, and the closed agent is gone.
    while !shows(&mut a, &["compared with main: nothing has changed"])
        || shows(&mut a, &["1 ahead"])
        || shows(&mut a, &["○ fix-login"])
    {
        assert!(Instant::now() < deadline, "{}", screen(&mut a));
        settle(&mut a, Duration::from_millis(50)).await;
    }
    type_keys(&mut a, "x");
    assert!(
        shows(&mut a, &["Remove the worktree fix-login?"]),
        "{}",
        screen(&mut a)
    );
    // The first answer is no.
    type_keys(&mut a, "enter");
    settle(&mut a, Duration::from_millis(100)).await;
    assert!(tree.exists());
    type_keys(&mut a, "x down enter");
    // The folder goes first, then the branch, and then it is said.
    pump(&mut a, "removed", |a| {
        let said = a.state.status.as_ref();
        said.is_some_and(|s| s.text.starts_with("Removed "))
    })
    .await;
    assert!(!tree.exists());
    assert!(!git(&root, &["branch"]).contains("fix-login"));
}

#[tokio::test]
async fn a_preview_follows_its_text_and_its_links() {
    let (_dir, root) = workspace();
    std::fs::create_dir(root.join("docs")).unwrap();
    std::fs::write(
        root.join("a.md"),
        "# One\n\nSee [the plan](docs/plan.md#later).\n",
    )
    .unwrap();
    let plan = "# Plan\n\n".to_string() + &"now\n\n".repeat(60) + "## Later\n\nthen\n";
    std::fs::write(root.join("docs/plan.md"), plan).unwrap();
    let mut a = app(&root);
    a.open_workspace(root.clone());
    a.dispatch(Action::OpenFile {
        path: root.join("a.md"),
        line: None,
    });
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    type_keys(&mut a, "ctrl+] v");
    let preview = a.state.focused();
    assert_eq!(a.state.kind_of(preview), Some(PaneKind::Preview));
    settle(&mut a, Duration::from_millis(300)).await;
    let shown = screen(&mut a);
    assert!(
        shown.contains("━━━") && shown.contains("See the plan."),
        "{shown}"
    );
    // What is typed shows before it is saved.
    type_keys(&mut a, "e end e d");
    assert!(editor_text(&a).unwrap().starts_with("# Oneed"));
    screen(&mut a);
    settle(&mut a, Duration::from_millis(300)).await;
    let shown = screen(&mut a);
    assert_eq!(shown.matches("Oneed").count(), 2, "{shown}");
    // To the heading a link names, in the same pane.
    type_keys(&mut a, "ctrl+] v tab enter");
    assert_eq!(a.state.focused(), preview);
    assert_eq!(a.state.paths[&preview], root.join("docs/plan.md"));
    settle(&mut a, Duration::from_millis(300)).await;
    let shown = screen(&mut a);
    assert!(
        shown.contains("Later") && !shown.contains("Plan\n"),
        "{shown}"
    );
    // Nothing outside of the folder.
    a.on_pane_outcome(
        preview,
        hefest_tui_view::PaneOutcome::Request(hefest_tui_view::Request::Follow(
            "../../secret.md".into(),
        )),
    );
    assert_eq!(a.state.paths[&preview], root.join("docs/plan.md"));
    assert_eq!(a.state.status.as_ref().unwrap().level, StatusLevel::Warn);
}

#[cfg(unix)]
#[tokio::test]
async fn an_agent_shows_things_and_begins_work() {
    use hefest_agents::control::{self, Request};
    use serde_json::{Value, json};
    let (_repo, first) = repo();
    let (dir, state_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let root = dunce::canonicalize(dir.path()).unwrap().join("shop");
    std::fs::rename(&first, &root).unwrap();
    let mut a = app(state_dir.path());
    a.set_store_in_memory();
    a.set_agent_dir(state_dir.path().join("agents"), false);
    let trusted = state_dir.path().join("trusted.json");
    hefest_sys::trust::keep(&trusted, &root, true).unwrap();
    a.set_trust_file(trusted);
    a.state.config.agents.claude = fake_claude(state_dir.path()).display().to_string();
    a.open_workspace(root.clone());
    pump(&mut a, "index", |a| a.indexed && git_status(a).is_some()).await;
    a.dispatch(Action::NewAgent { program: None });
    let agent = a.state.focused();
    let events = state_dir.path().join("agents").join(agent.0.to_string());
    let events = events.join("events.jsonl");
    pump(&mut a, "ready", |a| {
        a.state.agents[&agent].status == AgentStatus::Idle
    })
    .await;

    async fn ask(
        a: &mut App,
        events: &std::path::Path,
        what: &str,
        args: Value,
    ) -> Result<String, String> {
        let (request, events) = (Request::of(what, &args).unwrap(), events.to_path_buf());
        let asks = std::thread::spawn(move || control::ask(&events, &request));
        pump(a, what, |_| asks.is_finished()).await;
        asks.join().unwrap()
    }
    let shows = |a: &App, kind| {
        let mut all = a.state.panes.values();
        all.any(|k| *k == kind)
    };
    let said = ask(
        &mut a,
        &events,
        "open_file",
        json!({"path": "a.txt", "line": 3}),
    )
    .await;
    assert_eq!(said, Ok("opened a.txt".into()));
    assert!(shows(&a, PaneKind::Editor));
    let said = ask(&mut a, &events, "search", json!({"text": "line 7"})).await;
    assert!(said.is_ok(), "{said:?}");
    pump(&mut a, "the results", |a| shows(a, PaneKind::Search)).await;
    settle(&mut a, Duration::from_millis(200)).await;
    assert!(screen(&mut a).contains("line 7"));
    let said = ask(&mut a, &events, "open_changes", json!({"path": "a.txt"})).await;
    assert!(said.unwrap_err().contains("has not changed"));
    assert!(
        ask(&mut a, &events, "open_file", json!({"path": "/etc/hosts"}))
            .await
            .is_err()
    );
    for panel in ["changes", "worktrees", "agents", "tasks", "notes", "files"] {
        let said = ask(&mut a, &events, "show_panel", json!({"panel": panel})).await;
        assert!(said.is_ok(), "{panel}: {said:?}");
        assert_eq!(a.state.focused(), agent, "{panel}");
    }
    let told = ask(&mut a, &events, "look", json!({})).await.unwrap();
    assert!(told.contains("a.txt") && told.contains("(you)"), "{told}");

    let session = json!({"name": "Guest orders", "task": "Let guests order"});
    let said = ask(&mut a, &events, "new_session", session).await.unwrap();
    assert!(said.contains("guest-orders"), "{said}");
    assert_eq!((a.state.agents.len(), a.state.focused()), (2, agent));
    let new = a.state.agents.values().find(|a| a.folder.is_some());
    let tree = new.unwrap().folder.clone().unwrap();
    assert_eq!(
        git(&tree, &["branch", "--show-current"]).trim(),
        "guest-orders"
    );
    // Its task is in its prompt, and was not sent.
    pump(&mut a, "the new one", |a| {
        a.state
            .agents
            .values()
            .all(|a| a.status == AgentStatus::Idle)
    })
    .await;
    settle(&mut a, Duration::from_millis(1500)).await;
    let mut all = a.state.agents.values();
    assert!(all.all(|a| a.status == AgentStatus::Idle));
}

#[tokio::test]
async fn what_is_missing_is_offered_in_a_box_that_takes_no_keys() {
    let (_dir, root) = workspace();
    let data = tempfile::tempdir().unwrap();
    for name in ["a.php", "b.lua", "c.css"] {
        std::fs::write(root.join(name), "x\n").unwrap();
    }
    let fake = hefest_lsp::fake::Server::start(|_, _| Vec::new());
    let seen = fake.clone();
    let installed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let there = installed.clone();
    let mut a = app(&root);
    a.set_offers_file(hefest_sys::offers::file(data.path()));
    a.lsp = lsp::Lsp::with_connect(Box::new(move |_, root, on_event| {
        Ok(fake.connect(root, on_event))
    }));
    a.lsp.there = Some(Arc::new(move |program: &str| {
        let here = program == "vscode-css-language-server"
            && there.load(std::sync::atomic::Ordering::Relaxed);
        (here || program == "brew").then(|| PathBuf::from("/bin").join(program))
    }));
    a.open_workspace(root.clone());
    a.set_trust(&root, true);
    pump(&mut a, "index", |a| a.indexed).await;
    for (i, name) in ["a.php", "b.lua", "c.css"].into_iter().enumerate() {
        a.dispatch(Action::OpenFile {
            path: root.join(name),
            line: None,
        });
        pump(&mut a, "an offer", |a| a.state.offers.len() == i + 1).await;
    }
    let shown = screen(&mut a);
    assert!(shown.contains("PHP files are not checked"), "{shown}");
    assert!(
        shown.contains("npm i -g intelephense") && shown.contains("This needs"),
        "{shown}"
    );
    assert!(shown.contains("2 more"), "{shown}");
    // What is typed goes where it went before.
    pump(&mut a, "load", |a| editor_text(a).is_some()).await;
    type_keys(&mut a, "h i");
    assert!(editor_text(&a).is_some_and(|t| t.contains("hi")));
    assert_eq!(a.state.offers.len(), 3);
    // Without npm, its command can only be copied; then it is waited for.
    type_keys(&mut a, "ctrl+] I");
    let copied = a.clipboard.0.borrow_mut().get().unwrap().text;
    assert_eq!(copied, "npm i -g intelephense");
    let press = |a: &mut App, label: &str| {
        screen(a);
        let (_, buttons) = a.layout.offer.clone().unwrap();
        let which = match label {
            "never" => OfferAnswer::Never,
            _ => OfferAnswer::NotNow,
        };
        let (_, at) = buttons.into_iter().find(|b| b.0 == which).unwrap();
        a.on_input(click(at.x + 1, at.y));
    };
    let title = |a: &App| a.state.offers.front().map(|o| o.title());
    assert_eq!(title(&a).as_deref(), Some("Lua files are not checked"));
    press(&mut a, "never");
    assert_eq!(title(&a).as_deref(), Some("CSS files are not checked"));
    press(&mut a, "close");
    assert!(a.state.offers.is_empty() && seen.methods().is_empty());
    screen(&mut a);
    assert!(a.layout.offer.is_none());
    installed.store(true, std::sync::atomic::Ordering::Relaxed);
    pump(&mut a, "the server", |_| {
        seen.methods().contains(&"initialize".to_string())
    })
    .await;
    // Started anew, it is offered again, and what is not wanted is not.
    installed.store(false, std::sync::atomic::Ordering::Relaxed);
    a.dispatch(Action::RestartServers);
    pump(&mut a, "again", |a| a.state.offers.len() == 1).await;
    assert_eq!(title(&a).as_deref(), Some("CSS files are not checked"));
    a.dispatch(Action::OpenFile {
        path: root.join("b.lua"),
        line: None,
    });
    pump(&mut a, "load", |a| {
        a.state.paths.values().any(|p| p.ends_with("b.lua"))
    })
    .await;
    settle(&mut a, Duration::from_millis(300)).await;
    assert_eq!(a.state.offers.len(), 1);
}
