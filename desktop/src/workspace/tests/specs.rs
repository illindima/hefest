use super::*;
use crate::views::spec::{Do, Mark, SpecEvent, SpecView};
use hefest_core::config::desktop::AppLayout;

const REL: &str = ".hefest/specs/quiet.md";

const PLAN: &str = "# Quiet Fridays\n\nNobody is disturbed.\n\n## Done when\n\n\
    1. Messages wait until Monday morning, whoever sends them.\n   \
    - Ask: Whose Friday counts? **The receiver's** | The sender's\n\
    2. The sender sees when a message will arrive.\n\n## Left out\n\nHolidays.\n";

const BUILT: &str = "# Quiet Fridays\n\nNobody is disturbed.\n\n## Done when\n\n\
    1. Messages wait until Monday morning.\n   - Test: `git --version`\n   - Code: new.rs\n\
    2. The sender sees when a message will arrive.\n\
    3. Everybody has a Friday.\n   - Test: `git no-such-command`\n   - Code: a.rs\n   \
    - Remark: new.rs:1 This asks the wrong clock.\n";

fn click(what: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"));
    cx.simulate_click(at.center(), Modifiers::default());
    cx.run_until_parked();
}

/// The agent, or somebody, writes the file.
fn write(view: &Entity<Workspace>, root: &Path, text: &str, cx: &mut VisualTestContext) {
    write_to(REL, view, root, text, cx);
}

fn write_to(
    rel: &str,
    view: &Entity<Workspace>,
    root: &Path,
    text: &str,
    cx: &mut VisualTestContext,
) {
    let file = root.join(rel);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    view.update(cx, |w, cx| w.look_at_spec(Some(file), cx));
    cx.run_until_parked();
}

fn spec(view: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<SpecView> {
    let last = view.read_with(cx, |w, _| w.spec_views().pop());
    last.expect("the spec is shown")
}

fn edit(path: &Path, at: u64) -> serde_json::Value {
    serde_json::json!({"hook_event_name": "PostToolUse", "edits": [[path, 1, 1]], "at": at})
}

fn stop(at: u64) -> serde_json::Value {
    serde_json::json!({"hook_event_name": "Stop", "answer": "Done", "at": at})
}

/// The question that is asked once git has answered.
fn wait_prompt(cx: &mut VisualTestContext) -> (String, String) {
    for _ in 0..200 {
        cx.run_until_parked();
        if let Some(asked) = cx.pending_prompt() {
            return asked;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("nothing is asked")
}

fn click_test(spec: &Entity<SpecView>, cx: &mut VisualTestContext) {
    spec.update(cx, |_, cx| cx.emit(SpecEvent::Do(Do::Test)));
    cx.run_until_parked();
}

fn look(view: &Entity<Workspace>, cx: &mut VisualTestContext) {
    view.update_in(cx, |w, window, cx| w.look_at_agents(window, cx));
    cx.run_until_parked();
}

fn here(dir: &Path, cx: &mut TestAppContext) -> (Entity<Workspace>, PathBuf, VisualTestContext) {
    let [web, ..] = repos(dir);
    let view = opened(dir, &web, cx);
    ready(view, web, window(cx))
}

fn ready(
    view: Entity<Workspace>,
    web: PathBuf,
    mut cx: VisualTestContext,
) -> (Entity<Workspace>, PathBuf, VisualTestContext) {
    cx.simulate_resize(gpui::size(px(1900.), px(1200.)));
    view.update_in(&mut cx, |w, window, cx| {
        w.agents = crate::agents::Agents::new(w.paths.as_ref());
        w.config.agents.notify = false;
        w.trusts.say(&web, true).unwrap();
        w.set_layout(AppLayout::Agents, window, cx);
        w.find_repo_of(&web, cx);
    });
    cx.run_until_parked();
    (view, web, cx)
}

#[gpui::test]
fn a_spec_is_written_answered_and_commented(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, web, mut cx) = here(dir.path(), cx);
    let cx = &mut cx;
    agent(AgentStatus::Starting, &view, cx);
    let told = |cx: &mut VisualTestContext| view.update(cx, |w, _| w.agents.unsent(0));
    click("new-spec", cx);
    cx.simulate_input("Quiet");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let text = told(cx);
    assert!(text.starts_with("Quiet\n") && text.contains("write a spec for this"));
    assert!(text.contains(REL));
    assert!(web.join(".hefest/specs/template.md").is_file());
    // It opens as soon as there is one, beside the agent, and takes no keyboard.
    let front = view.read_with(cx, |w, _| w.focused);
    write(&view, &web, PLAN, cx);
    let page = spec(&view, cx);
    view.read_with(cx, |w, _| {
        assert_eq!(w.focused, front);
        assert!(w.spec_pane().is_some_and(|p| p != front) && !w.result_shown());
    });
    let first = |cx: &VisualTestContext| page.read_with(cx, |v, _| v.choices());
    assert_eq!(first(cx), (Some(Do::Build), vec![]));
    // A question is answered with a click, and the answer goes along when it is built.
    click("spec-choice-0-1", cx);
    assert_eq!(first(cx), (Some(Do::Build), vec![Do::Send]));
    click("spec-own-0", cx);
    cx.simulate_input("Both");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    page.read_with(cx, |v, _| {
        let own = ("Whose Friday counts?".to_string(), "Both".to_string());
        assert_eq!(v.answers(), [own]);
    });
    // Words are marked with the mouse, and something is said about them.
    let line = cx.debug_bounds("spec-point-1").unwrap();
    let y = line.origin.y + px(18.);
    let from = point(line.origin.x + px(42.), y);
    drag_slowly(from, point(from.x + px(180.), y), cx);
    assert!(cx.debug_bounds("spec-saying").is_some());
    cx.simulate_input("Also when it is late");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let about = page.read_with(cx, |v, _| v.said()[0].about.clone());
    assert!(about.starts_with("The sender"), "{about}");
    assert!(cx.debug_bounds("spec-comment-0").is_some());
    // By keyboard it is about the point that is chosen.
    view.update_in(cx, |w, window, cx| {
        w.show(&Item::Spec(page.clone()), window, cx)
    });
    cx.simulate_keystrokes("down cmd-alt-m");
    cx.simulate_input("Fifteen minutes earlier");
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes("cmd-alt-m");
    cx.simulate_input("An hour earlier");
    click("spec-comment-keep", cx);
    let said = page.read_with(cx, |v, _| v.said());
    assert_eq!(said.len(), 2);
    assert!(said[1].about.starts_with("Messages wait"), "{said:?}");
    assert_eq!(said[1].text, "An hour earlier");
    // They are still there when it is opened again.
    let all = page.read_with(cx, |v, _| v.notes.clone());
    view.update_in(cx, |w, window, cx| {
        w.close_items(vec![Item::Spec(page.clone())], window, cx)
    });
    cx.run_until_parked();
    // Closed by hand it stays closed, until one asks for it.
    write(&view, &web, PLAN, cx);
    view.read_with(cx, |w, _| assert!(w.spec_views().is_empty()));
    cx.dispatch_action(crate::base::actions::OpenSpec);
    cx.run_until_parked();
    cx.simulate_input("quiet");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let page = spec(&view, cx);
    assert_eq!(page.read_with(cx, |v, _| v.notes.clone()), all);
    let first = |cx: &VisualTestContext| page.read_with(cx, |v, _| v.choices());
    assert_eq!(first(cx), (Some(Do::Send), vec![Do::Build]));
    cx.simulate_keystrokes("cmd-alt-enter");
    cx.run_until_parked();
    let text = told(cx);
    assert!(text.contains("no code yet") && text.contains("Whose Friday counts? Both"));
    assert!(text.contains("Also when it is late") && text.contains("An hour earlier"));
    page.read_with(cx, |v, _| {
        assert!(v.said().is_empty() && v.answers().is_empty());
        assert!(v.notes.read.is_some());
    });
}

#[gpui::test]
fn what_was_built_is_shown_point_by_point(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, web, mut cx) = here(dir.path(), cx);
    let cx = &mut cx;
    agent(AgentStatus::Starting, &view, cx);
    view.update(cx, |w, cx| w.begin_spec("Quiet".into(), None, true, cx));
    cx.run_until_parked();
    write(&view, &web, BUILT, cx);
    let told = |cx: &mut VisualTestContext| view.update(cx, |w, _| w.agents.unsent(0));
    told(cx);
    let page = spec(&view, cx);
    let marks = |cx: &VisualTestContext| page.read_with(cx, |v, _| v.known.marks.clone());
    let waits = Mark::Waits { old: false };
    // Nothing an agent wrote runs before it was read.
    assert_eq!(marks(cx), [waits.clone(), Mark::Unshown, waits.clone()]);
    click("spec-test", cx);
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(marks(cx)[0], waits);
    click("spec-test", cx);
    cx.simulate_prompt_answer("Allow and Run");
    cx.run_until_parked();
    let now = marks(cx);
    assert_eq!(now[..2], [Mark::Proven, Mark::Unshown]);
    assert!(matches!(&now[2], Mark::Failed(gist, _) if gist.contains("no-such-command")));
    // One that has no test counts once it was seen.
    click("spec-saw-1", cx);
    assert_eq!(marks(cx)[1], Mark::Seen);
    // A point shows what was changed for it, while the keyboard stays.
    click("spec-point-0", cx);
    let diff = view.read_with(cx, |w, cx| {
        let all = w.items().filter_map(|i| match i {
            Item::Diff(d) => Some(d.clone()),
            _ => None,
        });
        let [diff] = &all.collect::<Vec<_>>()[..] else {
            panic!("one diff")
        };
        assert!(w.is_shown(&Item::Diff(diff.clone())));
        assert_eq!(diff.read(cx).title(), "Changes");
        assert!(matches!(w.current(), Some(Item::Spec(_))));
        diff.clone()
    });
    let files = |cx: &VisualTestContext| diff.read_with(cx, |d, _| d.shown_files());
    assert_eq!(files(cx), ["new.rs"]);
    click("diff-everything", cx);
    assert!(files(cx).len() > 1);
    // What another agent found is agreed with, and sent back with what fails.
    click("spec-agree-2-0", cx);
    assert!(cx.debug_bounds("spec-comment-0").is_none());
    click("spec-sendback", cx);
    let text = told(cx);
    assert!(text.contains("is not done yet") && text.contains("`git no-such-command` fails"));
    assert!(text.contains("This asks the wrong clock") && !text.contains("Write one"));
    // After files were changed the tests run again, and what was seen counts no more.
    let later = hefest_sys::now() + 5;
    let events = dir.path().join("one");
    view.update(cx, |w, _| {
        w.agents.pretend_reports(0, events.clone());
    });
    report(&events, &[edit(&web.join("new.rs"), later), stop(later)]);
    look(&view, cx);
    let old = Mark::Waits { old: true };
    assert_eq!(marks(cx), [old.clone(), Mark::SeenBefore, old]);
}

#[gpui::test]
fn several_specs_are_worked_on_at_once(cx: &mut TestAppContext) {
    const COFFEE: &str = ".hefest/specs/warm-coffee.md";
    let dir = tempfile::tempdir().unwrap();
    let (view, web, mut cx) = here(dir.path(), cx);
    let cx = &mut cx;
    let one = agent(AgentStatus::Starting, &view, cx);
    click("new-spec", cx);
    cx.simulate_input("Quiet");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    // The first agent has its hands full, so the next spec is for the other one.
    let two = agent(AgentStatus::Starting, &view, cx);
    let go = |item: &Item, cx: &mut VisualTestContext| {
        view.update_in(cx, |w, window, cx| w.show(item, window, cx));
        cx.run_until_parked();
    };
    go(&two, cx);
    click("new-spec", cx);
    cx.simulate_input("Warm coffee");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let told = |id: u64, cx: &mut VisualTestContext| view.update(cx, |w, _| w.agents.unsent(id));
    assert!(told(1, cx).is_empty(), "it is asked where first");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let (quiet, coffee) = (told(0, cx), told(1, cx));
    assert!(quiet.contains(REL), "{quiet}");
    assert!(coffee.contains(COFFEE), "{coffee}");
    write(&view, &web, BUILT, cx);
    let coffee = "# Warm coffee\n\n## Done when\n\n1. It is warm.\n   \
        - Test: `git --exec-path`\n   - Code: b.rs\n";
    write_to(COFFEE, &view, &web, coffee, cx);
    // The one that is read stays in front, and the other one is a tab beside it.
    let all = view.read_with(cx, |w, _| w.spec_views());
    let [quiet, warm] = &all[..] else {
        panic!("{} specs", all.len())
    };
    let shown = |v: &Entity<SpecView>, cx: &VisualTestContext| {
        view.read_with(cx, |w, _| w.is_shown(&Item::Spec(v.clone())))
    };
    assert!(shown(quiet, cx) && !shown(warm, cx));
    assert_eq!(warm.read_with(cx, |v, _| v.name()), "Warm coffee");
    // What is done is done to the one that is seen, wherever the keyboard is.
    assert!(view.read_with(cx, |w, _| w.current() == Some(&two)));
    cx.simulate_keystrokes("cmd-alt-m");
    cx.simulate_input("Say when");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let said = |v: &Entity<SpecView>, cx: &VisualTestContext| {
        v.read_with(cx, |v, _| v.notes.comments.len())
    };
    assert_eq!((said(quiet, cx), said(warm, cx)), (1, 0));
    quiet.update(cx, |v, _| v.notes.comments.clear());

    // Going to an agent brings its spec, and what is said there is for that agent alone.
    go(&two, cx);
    assert!(shown(warm, cx) && !shown(quiet, cx));
    cx.simulate_keystrokes("cmd-alt-m");
    cx.simulate_input("Not hot");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-alt-enter");
    cx.run_until_parked();
    assert!(told(1, cx).contains("Not hot") && told(0, cx).is_empty());
    go(&one, cx);
    assert!(shown(quiet, cx) && !shown(warm, cx));

    // What the one changes makes nothing old that is the other's.
    let [first, second] = ["one", "two"].map(|n| dir.path().join(n));
    view.update(cx, |w, _| {
        w.agents.pretend_reports(0, first.clone());
        w.agents.pretend_reports(1, second.clone());
    });
    let ask = |of: &str| {
        serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": "Go", "at": 1,
            "session_id": of})
    };
    report(&first, &[ask("a"), edit(&web.join("new.rs"), 2), stop(3)]);
    report(&second, &[ask("b"), edit(&web.join("b.rs"), 2)]);
    look(&view, cx);
    click("spec-test", cx);
    cx.simulate_prompt_answer("Allow and Run");
    cx.run_until_parked();
    let marks = |v: &Entity<SpecView>, cx: &VisualTestContext| {
        v.read_with(cx, |v, _| v.known.marks.clone())
    };
    assert_eq!(marks(quiet, cx)[0], Mark::Proven);
    let known = |cx: &VisualTestContext| quiet.read_with(cx, |v, _| v.known.clone());
    assert_eq!((known(cx).at_work, known(cx).others), (0, 1));
    // Tests run one after the other, whichever spec they are for, and can be called off.
    click_test(warm, cx);
    cx.simulate_prompt_answer("Allow and Run");
    cx.run_until_parked();
    assert_eq!(marks(warm, cx), [Mark::Proven]);
    for v in [quiet, warm] {
        v.update(cx, |_, cx| cx.emit(SpecEvent::Do(Do::Test)));
    }
    let runs = |v: &Entity<SpecView>, cx: &VisualTestContext| {
        v.read_with(cx, |v, _| (v.known.running.is_some(), v.known.queued))
    };
    assert_eq!(
        (runs(quiet, cx), runs(warm, cx)),
        ((true, false), (false, true))
    );
    warm.update(cx, |_, cx| cx.emit(SpecEvent::Do(Do::Stop)));
    assert_eq!(
        (runs(quiet, cx), runs(warm, cx)),
        ((true, false), (false, false))
    );
    click_test(warm, cx);
    assert_eq!(
        (runs(quiet, cx), runs(warm, cx)),
        ((false, false), (false, false))
    );

    let later = hefest_sys::now() + 5;
    report(&second, &[edit(&web.join("b.rs"), later)]);
    look(&view, cx);
    assert_eq!(marks(quiet, cx)[0], Mark::Proven);
    // In a file of this spec it does.
    report(&second, &[edit(&web.join("new.rs"), later)]);
    look(&view, cx);
    assert_eq!(marks(quiet, cx)[0], Mark::Waits { old: true });

    // Accepting one takes only what is its own along.
    for file in ["b.rs", "c.rs"] {
        std::fs::write(web.join(file), "fn b() {}\n").unwrap();
    }
    warm.update(cx, |_, cx| cx.emit(SpecEvent::Do(Do::Accept)));
    let asked = wait_prompt(cx);
    assert!(asked.0.contains("for “Warm coffee”"), "{asked:?}");
    assert!(
        asked.1.contains("b.rs") && asked.1.contains(COFFEE),
        "{asked:?}"
    );
    assert!(asked.1.contains("Agents of other specs changed these"));
    assert!(!asked.1.contains("c.rs") && !asked.1.contains(REL));
    cx.simulate_prompt_answer("Accept");
    wait_for(&view, "what is staged", cx, &|w, _| {
        let status = w.git.status.as_ref();
        status.is_some_and(|s| s.staged().any(|e| e.path == "b.rs"))
    });
    view.read_with(cx, |w, _| {
        let status = w.git.status.as_ref().unwrap();
        let staged: Vec<_> = status.staged().map(|e| e.path.as_str()).collect();
        assert!(
            !staged.contains(&"c.rs") && !staged.contains(&REL),
            "{staged:?}"
        );
    });

    // Its agent is on it: there is nothing to press twice.
    write_to(
        COFFEE,
        &view,
        &web,
        "# Warm coffee\n\n## Done when\n\n1. It is.\n",
        cx,
    );
    let first = |cx: &VisualTestContext| warm.read_with(cx, |v, _| v.choices().0);
    assert_eq!(first(cx), None);
    report(&second, &[stop(later)]);
    look(&view, cx);
    assert_eq!(first(cx), Some(Do::Build));

    // One that is closed is still its agent's, and the other one stays.
    view.update_in(cx, |w, window, cx| {
        w.close_items(vec![Item::Spec(warm.clone())], window, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |w, _| {
        assert_eq!(w.spec_views(), std::slice::from_ref(quiet));
        assert_eq!(w.spec_writers().len(), 2);
    });

    // After a restart each still has its own agent.
    view.update(cx, |w, _| {
        let was = w.spec_writers();
        let of: Vec<_> = was
            .iter()
            .map(|(rel, a)| (rel.as_str(), a.session.as_deref()))
            .collect();
        assert_eq!(of, [(REL, Some("a")), (COFFEE, Some("b"))]);
        w.forget_writers();
        w.restore_writers(was.clone());
        assert_eq!(w.spec_writers(), was);
    });
}

#[gpui::test]
fn a_spec_is_found_under_another_name(cx: &mut TestAppContext) {
    const OTHER: &str = ".hefest/specs/fridays.md";
    let dir = tempfile::tempdir().unwrap();
    let (view, web, mut cx) = here(dir.path(), cx);
    let cx = &mut cx;
    agent(AgentStatus::Starting, &view, cx);
    let events = dir.path().join("one");
    view.update(cx, |w, cx| {
        w.agents.pretend_reports(0, events.clone());
        w.begin_spec("Quiet".into(), None, true, cx);
    });
    cx.run_until_parked();
    std::fs::write(web.join(OTHER), PLAN).unwrap();
    report(&events, &[edit(&web.join(OTHER), 2), stop(3)]);
    look(&view, cx);
    cx.run_until_parked();
    view.read_with(cx, |w, cx| {
        let all: Vec<_> = w
            .spec_views()
            .iter()
            .map(|v| v.read(cx).rel.clone())
            .collect();
        assert_eq!(all, [OTHER]);
    });
}

#[gpui::test]
fn a_spec_can_have_a_worktree_of_its_own(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, _, cx) = hosted(dir.path(), cx);
    let web = view.read_with(&cx, |w, _| w.root.clone().unwrap());
    let (view, web, mut cx) = ready(view, web, cx);
    let cx = &mut cx;
    agent(AgentStatus::Starting, &view, cx);
    view.update(cx, |w, cx| w.begin_spec("Quiet".into(), None, true, cx));
    cx.run_until_parked();
    let rules = web.join(".hefest/specs/template.md");
    std::fs::write(&rules, "# Our rules\n").unwrap();
    click("new-spec", cx);
    cx.simulate_input("Warm coffee");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    // It begins there, by the same rules, and nothing of it is here.
    let tree = web.with_file_name("web.worktrees").join("warm-coffee");
    let there = tree.join(".hefest/specs/template.md");
    wait_for(&view, "the worktree", cx, &|_, _| there.is_file());
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(there).unwrap(), "# Our rules\n");
    let other = in_front(cx);
    other.read_with(cx, |w, _| assert_eq!(w.root.as_ref(), Some(&tree)));
    view.read_with(cx, |w, _| assert_eq!(w.spec_writers().len(), 1));
}
