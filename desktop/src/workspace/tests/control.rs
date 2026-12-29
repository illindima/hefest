//! Agents that do something with the window.
use super::*;
use crate::search::tab::Asked;
use crate::workspace::picker::{Choice, Source};
use crate::workspace::sessions;
use hefest_agents::control::{self, Request};
use serde_json::{Value, json};

/// Asks as the agent that reports to `events` does, and lets the window look until it is done.
fn ask(
    view: &Entity<Workspace>,
    events: &Path,
    (what, args): (&str, Value),
    cx: &mut VisualTestContext,
) -> Result<String, String> {
    let request = Request::of(what, &args).unwrap();
    let events = events.to_path_buf();
    let asks = std::thread::spawn(move || control::ask(&events, &request));
    while !asks.is_finished() {
        view.update_in(cx, |w, window, cx| w.look_at_agents(window, cx));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    asks.join().unwrap()
}

/// `hosted`, with an agent in front, and a program for others that is there.
fn with_agent(
    dir: &Path,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, PathBuf, VisualTestContext) {
    let (view, _, mut cx) = hosted(dir, cx);
    let web = view.read_with(&cx, |w, _| w.root.clone().unwrap());
    view.update_in(&mut cx, |w, _, cx| {
        w.trusts.say(&web, true).unwrap();
        w.find_repo_of(&web, cx);
        let own = std::env::current_exe().unwrap();
        w.config.agents.claude = own.display().to_string();
    });
    agent(AgentStatus::Working, &view, &mut cx);
    let events = dir.join("run").join("events.jsonl");
    std::fs::create_dir_all(events.parent().unwrap()).unwrap();
    view.update(&mut cx, |w, _| w.agents.pretend_reports(0, events.clone()));
    (view, events, cx)
}

#[gpui::test]
fn an_agent_shows_things_and_the_user_keeps_the_keyboard(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, events, mut cx) = with_agent(dir.path(), cx);
    let cx = &mut cx;
    let front = |cx: &VisualTestContext| view.read_with(cx, |w, _| w.current().cloned());
    let own = front(cx);
    assert!(matches!(own, Some(Item::Terminal(_))));
    let said = ask(
        &view,
        &events,
        ("open_file", json!({"path": "a.rs", "line": 1})),
        cx,
    );
    assert_eq!(said, Ok("opened a.rs".into()));
    let said = ask(
        &view,
        &events,
        ("search", json!({"text": "fn", "files": "*.rs"})),
        cx,
    );
    assert_eq!(said, Ok("searches for “fn”".into()));
    view.read_with(cx, |w, cx| {
        assert_eq!(w.editors().count(), 1);
        let asked = Asked::of(&w.search_tabs()[0].read(cx).search, cx);
        assert_eq!((&*asked.text, &*asked.mask), ("fn", "*.rs"));
    });
    assert!(front(cx) == own);
    let said = ask(
        &view,
        &events,
        ("open_changes", json!({"path": "a.rs"})),
        cx,
    );
    assert!(said.unwrap_err().contains("has not changed"));
    let said = ask(
        &view,
        &events,
        ("open_file", json!({"path": "../../run/events"})),
        cx,
    );
    assert!(said.is_err());
    for panel in ["changes", "worktrees", "agents", "notes", "files"] {
        let said = ask(&view, &events, ("show_panel", json!({"panel": panel})), cx);
        assert!(said.is_ok(), "{panel}: {said:?}");
        assert!(front(cx) == own);
        view.update_in(cx, |w, window, cx| {
            let focus = w.current().unwrap().focus(cx);
            assert!(focus.contains_focused(window, cx), "{panel}");
        });
    }
    let said = ask(&view, &events, ("arrange", json!({"how": "rows"})), cx);
    assert!(said.is_ok());
    let told = ask(&view, &events, ("look", json!({})), cx).unwrap();
    assert!(
        told.contains("- a.rs") && told.contains("Fix it (you)"),
        "{told}"
    );
    // While a menu is open nothing takes it away.
    view.update_in(cx, |w, window, cx| {
        w.open_picker("Which?", Source::Choices(Vec::<Choice>::new()), window, cx);
    });
    assert!(ask(&view, &events, ("open_terminal", json!({})), cx).is_err());
    view.read_with(cx, |w, _| assert!(w.picker.is_some()));
}

#[gpui::test]
fn a_file_opens_beside_the_one_the_user_is_in(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, events, mut cx) = with_agent(dir.path(), cx);
    let cx = &mut cx;
    let web = view.read_with(cx, |w, _| w.root.clone().unwrap());
    std::fs::write(web.join("b.rs"), "fn b() {}\n").unwrap();
    view.update_in(cx, |w, window, cx| {
        w.open_file(&web.join("a.rs"), window, cx)
    });
    cx.run_until_parked();
    let own = view.read_with(cx, |w, _| w.current().cloned().unwrap());
    ask(&view, &events, ("open_file", json!({"path": "b.rs"})), cx).unwrap();
    view.read_with(cx, |w, cx| {
        assert!(w.current() == Some(&own));
        let shown = |i: &Item| w.groups.values().any(|g| g.current() == Some(i));
        let both = w.editors().map(|e| Item::Editor(e.clone()));
        let both: Vec<Item> = both.collect();
        assert_eq!(both.len(), 2);
        assert!(both.iter().all(shown), "{:?}", names(w, cx));
    });
}

#[gpui::test]
fn an_agent_begins_work_that_waits_for_the_user(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, events, mut cx) = with_agent(dir.path(), cx);
    let cx = &mut cx;
    let own = view.read_with(cx, |w, _| w.current().cloned());
    let task = "Write the tests\nfor retries";
    let request = Request::of("new_agent", &json!({"task": task})).unwrap();
    let to = events.clone();
    let asks = std::thread::spawn(move || control::ask(&to, &request));
    let begun = |w: &Workspace| w.agents.all().count() == 2;
    while !view.update_in(cx, |w, window, cx| {
        w.look_at_agents(window, cx);
        // Its program starts once it is drawn, and no test starts one.
        if begun(w) {
            w.config.agents.claude = "/no/such/agent".into();
        }
        begun(w)
    }) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let said = asks.join().unwrap().unwrap();
    assert!(said.contains("waits there for you"), "{said}");
    view.update(cx, |w, _| {
        assert!(w.current().cloned() == own);
        let new = w.agents.all().last().unwrap().id;
        // Not in the terminal of the one that asked, and not sent.
        assert_eq!(w.agents.unsent(new), task);
        assert_eq!(panes(w).len(), 2);
    });
    let said = ask(
        &view,
        &events,
        ("new_agent", json!({"agent": "nobody"})),
        cx,
    );
    assert!(said.unwrap_err().contains("claude"));
}

#[gpui::test]
fn a_session_an_agent_begins_stays_behind(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, events, mut cx) = with_agent(dir.path(), cx);
    let cx = &mut cx;
    let session = json!({"name": "Guest orders", "task": "Let guests order"});
    // No test starts an agent in a new session: that is said, too.
    let said = ask(&view, &events, ("new_session", session), cx).unwrap_err();
    assert!(
        said.contains("guest-orders") && said.contains("could not be started"),
        "{said}"
    );
    assert_eq!(in_front(cx), view);
    let all = cx.update(|_, cx| sessions::all(cx));
    let [_, (_, new)] = &all[..] else {
        panic!("{} sessions", all.len())
    };
    new.read_with(cx, |w, _| {
        assert_eq!(w.session_name(), "Guest orders");
    });
    let said = ask(
        &view,
        &events,
        ("go_to_session", json!({"name": "nowhere"})),
        cx,
    );
    assert!(said.unwrap_err().contains("Guest orders"));
    ask(
        &view,
        &events,
        ("go_to_session", json!({"name": "guest orders"})),
        cx,
    )
    .unwrap();
    assert_eq!(in_front(cx), *new);
    // From behind it does not take the user back.
    let said = ask(
        &view,
        &events,
        ("go_to_session", json!({"name": "web"})),
        cx,
    );
    assert!(said.is_err());
    assert_eq!(in_front(cx), *new);

    view.update(cx, |w, _| w.config.agents.control = false);
    let said = ask(&view, &events, ("open_terminal", json!({})), cx);
    assert!(said.unwrap_err().contains("turned this off"));
}
