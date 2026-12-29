use super::*;

#[gpui::test]
fn a_busy_agent_is_asked_about_and_an_idle_one_is_not(cx: &mut TestAppContext) {
    let (view, file) = edited("busy", cx);
    let mut cx = window(cx);
    for (status, asks) in [(AgentStatus::Working, true), (AgentStatus::Done, false)] {
        view.update_in(&mut cx, |w, window, cx| {
            let spawn = hefest_term::Spawn {
                name: "claude".into(),
                program: "/no/such/program".into(),
                args: Vec::new(),
                cwd: file.parent().unwrap().into(),
                env: Vec::new(),
            };
            let agent = w.add_terminal(spawn, w.focused, window, cx);
            w.agents.pretend("Fix it", status, agent.clone());
            w.close_items(vec![Item::Terminal(agent)], window, cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.has_pending_prompt(), asks);
        if asks {
            assert!(cx.debug_bounds("top-agents").is_some());
            view.read_with(&cx, |w, _| assert_eq!(w.items().count(), 2));
            cx.simulate_prompt_answer("Stop and Close");
            cx.run_until_parked();
        }
        view.read_with(&cx, |w, _| assert_eq!(w.items().count(), 1));
    }
    // Nothing left to show in the title bar.
    assert!(cx.debug_bounds("top-agents").is_none());
}

#[gpui::test]
fn an_agents_question_is_answered_with_a_click(cx: &mut TestAppContext) {
    use hefest_agents::{Answer, Host, ask};
    let (view, file) = edited("asks", cx);
    let mut cx = window(cx);
    let state = tempfile::tempdir().unwrap();
    let host = Host {
        state_dir: Some(state.path().into()),
        ..Host::default()
    };
    cx.update(|_, cx| {
        crate::agents::asks::start(&host, cx);
        crate::agents::asks::look(true, cx);
    });
    // As its hook asks.
    let asked = ask::Asked {
        agent: state.path().join("events.jsonl"),
        wish: Default::default(),
        what: "npm run  migrate".into(),
        whole: true,
        hidden: true,
        at: 1,
    };
    let dir = ask::dir(state.path());
    let long = std::time::Duration::from_secs(20);
    let hook = std::thread::spawn(move || ask::ask(&dir, &asked, long, || || false));
    let request = loop {
        let all = cx.update(|_, cx| crate::agents::asks::look(true, cx));
        if let Some((_, r)) = all.into_iter().next() {
            break r;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    view.update_in(&mut cx, |w, window, cx| {
        let spawn = hefest_term::Spawn {
            name: "codex".into(),
            program: "/no/such/program".into(),
            args: Vec::new(),
            cwd: file.parent().unwrap().into(),
            env: Vec::new(),
        };
        let agent = w.add_terminal(spawn, w.focused, window, cx);
        w.agents.pretend("Fix it", AgentStatus::NeedsYou, agent);
        w.agents.pretend_asks(request);
        cx.notify();
    });
    cx.run_until_parked();
    // Its program hides the question, so the tab shows it.
    let button = cx.debug_bounds("allow").expect("a button");
    // A click that was meant for something else does not count.
    cx.simulate_click(button.center(), Modifiers::default());
    assert!(!hook.is_finished());
    std::thread::sleep(std::time::Duration::from_millis(600));
    cx.simulate_click(button.center(), Modifiers::default());
    assert_eq!(hook.join().unwrap(), Some(Answer::Allow));
    cx.run_until_parked();
    assert!(cx.debug_bounds("allow").is_none());
}

#[gpui::test]
fn an_agent_that_asks_is_not_talked_to(cx: &mut TestAppContext) {
    use hefest_agents::voice::Kind;
    let (view, mut cx) = four_tabs("voice", cx);
    view.update_in(&mut cx, |w, window, cx| {
        // Nobody there.
        w.talk(Kind::Dictate, window, cx);
        assert!(w.voice.is_none());
        no_shell(w, window, cx);
        let Some(Item::Terminal(shell)) = w.current().cloned() else {
            panic!()
        };
        w.agents.pretend("Fix it", AgentStatus::NeedsYou, shell);
        // A key would be a yes.
        for kind in [Kind::Dictate, Kind::Call] {
            w.talk(kind, window, cx);
            assert!(w.voice.is_none());
        }
    });
    cx.run_until_parked();
    // So there is nothing to begin with, only word of what it waits for.
    assert!(cx.debug_bounds("talk-0").is_some() && cx.debug_bounds("voice-0").is_none());
}

#[gpui::test]
fn one_talks_to_an_agent_under_its_terminal(cx: &mut TestAppContext) {
    use hefest_agents::voice::Kind;
    let (view, mut cx) = four_tabs("talk", cx);
    let cx = &mut cx;
    let item = agent(AgentStatus::Idle, &view, cx);
    let at = |what: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(what);
    let pane = view.read_with(cx, |w, _| w.pane_of(&item)).unwrap();
    let close: &'static str = format!("close-pane-{}", pane.0).leak();
    // About the pane: on its top, and always in this order. Talking: at its bottom.
    let zoom: &'static str = format!("zoom-{}", pane.0).leak();
    let split: &'static str = format!("split-{}", pane.0).leak();
    let x = |what, cx: &mut VisualTestContext| at(what, cx).unwrap().origin.x;
    assert!(x(split, cx) < x(zoom, cx) && x(zoom, cx) < x(close, cx));
    let (voice, call) = (at("voice-0", cx).unwrap(), at("call-0", cx).unwrap());
    assert!(voice.origin.x < call.origin.x);
    assert!(voice.origin.y > at(close, cx).unwrap().origin.y + px(100.));
    // As if it listened: what ends it is where it was begun.
    view.update(cx, |w, cx| w.pretend_voice(0, Kind::Dictate, cx));
    cx.run_until_parked();
    assert!(at("voice-0", cx).is_none() && at("call-0", cx).is_none());
    assert_eq!(at("voice-stop", cx).unwrap().origin, voice.origin);
    assert!(at("top-voice", cx).is_none());
    // Out of view it is in the title bar.
    let other = view.read_with(cx, |w, _| w.items().find(|i| **i != item).cloned());
    view.update_in(cx, |w, window, cx| {
        w.show(&other.unwrap(), window, cx);
        w.zoomed = true;
        cx.notify();
    });
    cx.run_until_parked();
    press("top-voice", cx);
    view.read_with(cx, |w, _| assert!(w.is_shown(&item)));
    // Done: the words wait to be sent, until they are or one types.
    let stop = at("voice-stop", cx).unwrap();
    press("voice-stop", cx);
    view.read_with(cx, |w, _| assert!(w.voice.is_none()));
    assert_eq!(at("voice-send", cx).unwrap().origin, stop.origin);
    press("voice-send", cx);
    assert!(at("voice-send", cx).is_none() && at("voice-0", cx).is_some());
}

#[gpui::test]
fn a_voice_chat_with_claude_uses_its_dictation(cx: &mut TestAppContext) {
    use hefest_agents::voice::{Claude, Kind, Press, start};
    let (view, mut cx) = four_tabs("chat", cx);
    let cx = &mut cx;
    agent(AgentStatus::Idle, &view, cx);
    // Its own calls are for a few accounts only.
    let claude = Claude::default();
    assert_eq!(
        start("claude", Kind::Call, &claude),
        Press::Line("/voice hold")
    );
    view.update(cx, |w, cx| w.pretend_voice(0, Kind::Call, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("voice-stop").is_some());
    press("voice-stop", cx);
    view.read_with(cx, |w, _| assert!(w.voice.is_none()));
    // What was said to it is not left to be sent.
    assert!(cx.debug_bounds("voice-send").is_none() && cx.debug_bounds("call-0").is_some());
}

#[gpui::test]
fn a_long_question_is_allowed_once_its_end_was_seen(cx: &mut TestAppContext) {
    let (view, mut cx) = four_tabs("long", cx);
    let cx = &mut cx;
    agent(AgentStatus::NeedsYou, &view, cx);
    let ask = |id: &str, what: String, cx: &mut VisualTestContext| {
        view.update(cx, |w, cx| {
            w.agents.pretend_asks(hefest_core::model::agent::Request {
                id: id.into(),
                wish: Default::default(),
                what,
                whole: true,
                hidden: true,
            });
            cx.notify();
        });
        cx.run_until_parked();
    };
    ask("a", "cargo test".into(), cx);
    assert!(cx.debug_bounds("allow").is_some() && cx.debug_bounds("read-on").is_none());
    // The buttons stay in view, and one goes on reading with the first.
    ask("b", "npm run step\n".repeat(120), cx);
    let mut pages = 0;
    while cx.debug_bounds("read-on").is_some() {
        assert!(cx.debug_bounds("allow").is_none() && cx.debug_bounds("deny").is_some());
        press("read-on", cx);
        pages += 1;
        assert!(pages < 100);
    }
    assert!(pages > 1 && cx.debug_bounds("allow").is_some());
    // The next one begins at its top again.
    ask("c", "npm run other\n".repeat(120), cx);
    assert!(cx.debug_bounds("read-on").is_some() && cx.debug_bounds("allow").is_none());
}

#[gpui::test]
fn agents_that_cannot_start_leave_the_panes_as_they_were(cx: &mut TestAppContext) {
    let (view, mut cx) = four_tabs("several", cx);
    let dir = std::env::temp_dir();
    view.update_in(&mut cx, |w, window, cx| {
        w.be_in(&dir);
        w.config.agents.claude = "/no/such/claude".into();
        w.start_several("claude", 4, window, cx);
        assert_eq!(names(w, cx).len(), 1);
        assert_eq!(names(w, cx)[0].len(), 4);
        assert_eq!(w.groups.len(), 2);
        assert!(w.current().is_some());
    });
}

#[gpui::test]
fn each_agent_has_a_pane_and_their_result_one_too(cx: &mut TestAppContext) {
    use hefest_core::config::desktop::AppLayout;
    let (view, mut cx) = four_tabs("team", cx);
    let cx = &mut cx;
    cx.simulate_resize(gpui::size(px(2600.), px(1400.)));
    with_menu(&view, cx);
    view.update(cx, |w, _| w.be_in(&std::env::temp_dir()));
    let of =
        |item: &Item, cx: &VisualTestContext| view.read_with(cx, |w, _| w.pane_of(item).unwrap());
    // Together in one pane, as they are in the other layouts.
    let first = agent(AgentStatus::Working, &view, cx);
    let second = agent(AgentStatus::Done, &view, cx);
    assert_eq!(of(&first, cx), of(&second, cx));
    view.update_in(cx, |w, window, cx| {
        w.set_layout(AppLayout::Crew, window, cx)
    });
    cx.run_until_parked();
    assert_ne!(of(&first, cx), of(&second, cx));
    assert!(cx.debug_bounds("task").is_some());
    // Beside them is what they made. The keyboard stays where it was.
    let shown = |cx: &VisualTestContext| view.read_with(cx, |w, _| w.result_shown());
    assert!(shown(cx) && cx.debug_bounds("result-line").is_none());
    view.read_with(cx, |w, _| {
        assert!(!matches!(w.current(), Some(Item::Result(_))));
        assert_eq!(w.items().count(), 7);
    });
    // However many there are, it stays.
    let add = |cx: &mut VisualTestContext| {
        let item = agent(AgentStatus::Working, &view, cx);
        view.update_in(cx, |w, window, cx| w.fit_result(window, cx));
        cx.run_until_parked();
        item
    };
    let third = add(cx);
    assert!(shown(cx));
    let fourth = add(cx);
    assert!(shown(cx) && cx.debug_bounds("result-line").is_none());
    let mut all = [&first, &second, &third, &fourth].map(|i| of(i, cx).0);
    all.sort_unstable();
    assert!(all.windows(2).all(|p| p[0] != p[1]), "{all:?}");
    let fifth = add(cx);
    assert!(shown(cx));
    // Not in a window where nobody else fits either.
    cx.simulate_resize(gpui::size(px(1000.), px(600.)));
    let sixth = add(cx);
    assert!(shown(cx));
    view.update_in(cx, |w, window, cx| w.remove(&sixth, window, cx));
    cx.simulate_resize(gpui::size(px(2600.), px(1400.)));
    // Nor behind an agent when there are fewer panes than that.
    view.update_in(cx, |w, window, cx| {
        w.arrange(hefest_core::Arrange::Grid, 4, window, cx);
        assert_eq!(w.main_panes(), 4);
    });
    cx.run_until_parked();
    assert!(shown(cx));
    // Closed by hand it stays closed, and is a line.
    view.update_in(cx, |w, window, cx| {
        let result = Item::Result(w.together.view.clone().unwrap());
        w.close_items(vec![result], window, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("result-line").is_some());
    for item in [fifth, fourth, third] {
        view.update_in(cx, |w, window, cx| w.remove(&item, window, cx));
        cx.run_until_parked();
    }
    assert!(!shown(cx));
    press("show-result", cx);
    assert!(shown(cx));
    // Without a wish it is there, too.
    view.update_in(cx, |w, window, cx| {
        w.together.wish = None;
        w.fit_result(window, cx);
    });
    cx.run_until_parked();
    let more = [add(cx), add(cx)];
    assert!(shown(cx));
    for item in more {
        view.update_in(cx, |w, window, cx| w.remove(&item, window, cx));
        cx.run_until_parked();
    }
    assert!(shown(cx));
    // The other layouts keep everything.
    with_menu(&view, cx);
    assert!(cx.debug_bounds("task").is_none());
    view.read_with(cx, |w, _| assert_eq!(w.items().count(), 7));
}

#[gpui::test]
fn the_result_says_who_changed_what_and_which_tests_count(cx: &mut TestAppContext) {
    use crate::views::result::ResultEvent;
    use hefest_agents::together::{Verdict, Went};
    use hefest_core::config::desktop::AppLayout;
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    cx.simulate_resize(gpui::size(px(1800.), px(1000.)));
    view.update_in(cx, |w, window, cx| {
        w.set_layout(AppLayout::Crew, window, cx)
    });
    for _ in 0..2 {
        agent(AgentStatus::Working, &view, cx);
    }
    let [one, two] = ["one", "two"].map(|n| dir.path().join(n));
    view.update_in(cx, |w, window, cx| {
        // Its tests have no window that could show a notification.
        w.config.agents.notify = false;
        w.agents.pretend_reports(0, one.clone());
        w.agents.pretend_reports(1, two.clone());
        w.fit_result(window, cx);
    });
    std::fs::write(web.join("a.rs"), "fn other() {}\n").unwrap();
    // Nobody watches the folder in a test.
    view.update(cx, |w, cx| w.refresh_git(cx));
    let ask = |text: &str| json!({"hook_event_name": "UserPromptSubmit", "prompt": text, "at": 1});
    let edit = |path: &Path, at: u64| json!({"hook_event_name": "PostToolUse", "edits": [[path, 1, 1]], "at": at});
    let tests =
        |state: &str, at: u64| json!({"hook_event_name": "HefestTests", "state": state, "at": at});
    let stop = |text: &str| json!({"hook_event_name": "Stop", "answer": text, "at": 9});
    report(
        &one,
        &[ask("Mend it"), edit(&web.join("a.rs"), 2), tests("run", 3)],
    );
    report(
        &two,
        &[
            ask("Review it"),
            stop("## Review\n\nOne test is **missing**, see [cart](a.rs:1).\n\n- `a.rs` is right"),
        ],
    );
    let look = |cx: &mut VisualTestContext| {
        view.update_in(cx, |w, window, cx| w.look_at_agents(window, cx));
        cx.run_until_parked();
        view.read_with(cx, |w, _| w.together.facts.clone())
    };
    look(cx);
    wait_for(&view, "what git says", cx, &|w, _| {
        !w.together.facts.reported
    });
    let facts = look(cx);
    assert_eq!((facts.agents, facts.at_work), (2, 1));
    let asked: Vec<_> = facts.asked.iter().map(|a| a.text.as_str()).collect();
    assert_eq!(asked, ["Mend it", "Review it"]);
    let by = |path: &str| {
        let file = facts.files.iter().find(|f| f.path == path).unwrap();
        file.by.iter().map(|n| n.id).collect::<Vec<_>>()
    };
    // `new.rs` was there before, and nobody says it is theirs.
    assert_eq!((by("a.rs"), by("new.rs")), (vec![0], vec![]));
    assert_eq!(view.read_with(cx, |w, _| w.author_of("a.rs")), Some(0));
    let [remark] = &facts.remarks[..] else {
        panic!("{}", facts.remarks.len())
    };
    assert_eq!((remark.by.id, remark.sent), (1, false));
    let went = |v: Verdict| match v {
        Verdict::Is(t) => Some(t.went),
        _ => None,
    };
    assert_eq!(went(facts.verdict), Some(Went::Running));
    report(&one, &[tests("passed", 5)]);
    assert_eq!(went(look(cx).verdict), Some(Went::Passed));
    // The other one changes something: what passed is not what is there now.
    report(&two, &[edit(&web.join("b.rs"), 6)]);
    let facts = look(cx);
    // Its answer stays, though it changed something itself.
    assert!(facts.verdict == Verdict::Old && facts.remarks.len() == 1);
    for what in [
        "result-accept",
        "result-files",
        "result-file-0",
        "result-choose",
    ] {
        assert!(cx.debug_bounds(what).is_some(), "{what}");
    }
    // To all, and none of them is pressed return for that may ask something.
    view.update(cx, |w, cx| w.tell_all("Go on", cx));
    press("result-files", cx);
    view.read_with(cx, |w, _| {
        assert!(w.side_shown() && w.section == crate::frame::side::Section::Files);
    });
    // The answer is laid out, and a link in it leads to the file.
    let result = view.read_with(cx, |w, _| w.together.view.clone().unwrap());
    assert_eq!(result.read_with(cx, |r, _| r.laid_out()), 3);
    result.update(cx, |_, cx| cx.emit(ResultEvent::Link("a.rs:1".into())));
    cx.run_until_parked();
    let front = view.read_with(cx, |w, cx| w.file_in_front(cx));
    assert_eq!(front, Some(web.join("a.rs")));
}

#[gpui::test]
fn the_shelf_s_hints_are_never_cut_off(cx: &mut TestAppContext) {
    use hefest_core::config::desktop::AppLayout;
    let (view, mut cx) = four_tabs("hints", cx);
    let cx = &mut cx;
    for to in [AppLayout::Parallel, AppLayout::Crew] {
        view.update_in(cx, |w, window, cx| w.set_layout(to, window, cx));
        for wide in [700., 900., 1000., 1080., 1200., 1440., 2400.] {
            cx.simulate_resize(gpui::size(px(wide), px(744.)));
            cx.run_until_parked();
            let room = cx.debug_bounds("cards").unwrap();
            let Some(hints) = cx.debug_bounds("how") else {
                assert!(wide < 900., "no hints at {wide}");
                continue;
            };
            assert!(hints.right() <= room.right() + px(0.5), "cut at {wide}");
        }
    }
}

#[gpui::test]
fn agents_are_put_on_the_shelf_and_lifted_up(cx: &mut TestAppContext) {
    use crate::panes::SHELF;
    use hefest_core::config::desktop::AppLayout;
    let (view, mut cx) = four_tabs("shelf", cx);
    let cx = &mut cx;
    let lay = |to, cx: &mut VisualTestContext| {
        view.update_in(cx, |w, window, cx| w.set_layout(to, window, cx));
        cx.run_until_parked();
    };
    lay(AppLayout::Parallel, cx);
    let item = agent(AgentStatus::Working, &view, cx);
    let of = |cx: &VisualTestContext| view.read_with(cx, |w, _| w.pane_of(&item));
    let count = |cx: &VisualTestContext| view.read_with(cx, |w, _| panes(w).len());
    let (first, panes_before) = (of(cx), count(cx));
    assert_ne!(first, Some(SHELF));
    // Down with the button on its card: its pane goes, the agent does not.
    press("put-down", cx);
    assert_eq!((of(cx), count(cx)), (Some(SHELF), panes_before - 1));
    view.read_with(cx, |w, _| {
        assert!(w.agents.working() == 1 && w.focused != SHELF && !w.is_shown(&item));
    });
    // Up again, and down with the button on its pane.
    press("card-show", cx);
    assert_eq!(count(cx), panes_before);
    view.read_with(cx, |w, _| assert!(w.is_shown(&item)));
    press("put-down", cx);
    assert_eq!(of(cx), Some(SHELF));
    // Dragged from its card to a side of the panes, and back onto the shelf.
    let none = Modifiers::default();
    let drag = |from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_move(to - point(px(1.), px(0.)), MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        cx.run_until_parked();
    };
    let card = cx.debug_bounds("card-0").unwrap().origin + point(px(60.), px(20.));
    let side = view.read_with(cx, |w, _| point(w.area.right() - px(4.), w.area.center().y));
    drag(card, side, cx);
    let pane = of(cx).unwrap();
    assert_ne!(pane, SHELF);
    view.read_with(cx, |w, _| assert_eq!(w.tree.leaves().last(), Some(&pane)));
    let handle: &'static str = format!("handle-{}", pane.0).leak();
    let handle = cx.debug_bounds(handle).unwrap().center();
    let shelf = cx.debug_bounds("shelf").unwrap();
    drag(handle, shelf.center(), cx);
    assert_eq!(of(cx), Some(SHELF));
    // The frame without a shelf leaves none on it.
    lay(AppLayout::Solo, cx);
    assert!(of(cx).is_some_and(|p| p != SHELF));
    view.read_with(cx, |w, _| {
        assert!(!w.groups.contains_key(&SHELF) && w.items().count() == 5);
    });
}

#[gpui::test]
fn a_card_answers_and_can_wait_for_later(cx: &mut TestAppContext) {
    use hefest_core::config::desktop::AppLayout;
    let (view, mut cx) = four_tabs("card", cx);
    let cx = &mut cx;
    view.update_in(cx, |w, window, cx| {
        w.set_layout(AppLayout::Parallel, window, cx)
    });
    agent(AgentStatus::NeedsYou, &view, cx);
    let ask = |what: &str, cx: &mut VisualTestContext| {
        view.update(cx, |w, cx| {
            w.agents.pretend_asks(hefest_core::model::agent::Request {
                id: "a".into(),
                wish: Default::default(),
                what: what.into(),
                whole: true,
                hidden: false,
            });
            cx.notify();
        });
        cx.run_until_parked();
    };
    ask("cargo test", cx);
    assert!(cx.debug_bounds("card-allow").is_some());
    // Too long to be read there: it is shown first.
    ask(&"rm -r x; ".repeat(40), cx);
    assert!(cx.debug_bounds("card-allow").is_none());
    assert!(cx.debug_bounds("card-show").is_some());
    assert!(cx.debug_bounds("top-agents").is_some());
    // Later: quiet, and not counted, but still there.
    press("card-later", cx);
    assert!(cx.debug_bounds("top-agents").is_none());
    assert!(cx.debug_bounds("card-0").is_some());
    view.read_with(cx, |w, _| assert_eq!(w.agents.waiting(), 1));
}

#[gpui::test]
fn a_comment_can_be_written_and_dropped(cx: &mut TestAppContext) {
    let (view, _) = edited("comment", cx);
    let mut cx = window(cx);
    view.update_in(&mut cx, |w, window, cx| w.comment_here(window, cx));
    cx.simulate_input("why");
    assert!(view.read_with(&cx, |w, _| w.comment.is_some()));
    cx.simulate_keystrokes("escape");
    // The keyboard is back in the file.
    cx.simulate_input("z");
    view.read_with(&cx, |w, cx| {
        assert!(w.comment.is_none());
        let text = w.editor().unwrap().read(cx).doc().text().to_string();
        assert!(text.contains('z') && !text.contains("why"), "{text}");
    });
}

#[gpui::test]
fn a_search_and_files_open_beside_the_result(cx: &mut TestAppContext) {
    use hefest_core::config::desktop::AppLayout;
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    cx.simulate_resize(gpui::size(px(2600.), px(1400.)));
    view.update_in(cx, |w, window, cx| {
        w.set_layout(AppLayout::Crew, window, cx)
    });
    for _ in 0..4 {
        agent(AgentStatus::Working, &view, cx);
        view.update_in(cx, |w, window, cx| w.fit_result(window, cx));
        cx.run_until_parked();
    }
    let at = view.read_with(cx, |w, _| (w.result_pane(), w.main_panes()));
    press("rail-search", cx);
    view.update_in(cx, |w, window, cx| {
        assert!(matches!(w.current(), Some(Item::Search(_))) && w.result_shown());
        assert_eq!((w.result_pane(), w.main_panes()), (at.0, at.1 + 1));
        // A file goes there, too, also from the result itself.
        let search = w.pane_of(&w.current().cloned().unwrap());
        w.focus_pane(at.0.unwrap(), window, cx);
        w.open_file(&web.join("a.rs"), window, cx);
        assert_eq!(Some(w.focused), search);
        assert_eq!(w.main_panes(), at.1 + 1);
        // With them their pane goes.
        let items = w.groups[&w.focused].items.clone();
        assert_eq!(items.len(), 2);
        for item in &items {
            w.remove(item, window, cx);
        }
        assert_eq!(w.main_panes(), at.1);
    });
    // Too small to be shared, it has them as tabs.
    cx.simulate_resize(gpui::size(px(1300.), px(800.)));
    cx.run_until_parked();
    press("rail-search", cx);
    view.read_with(cx, |w, _| {
        assert_eq!((Some(w.focused), w.main_panes()), at);
        assert_eq!(w.groups[&w.focused].items.len(), 2);
    });
}

/// Amber is for a question. One that is done is news, and no more.
#[gpui::test]
fn what_is_done_does_not_need_you(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    view.update(cx, |w, _| w.config.agents.notify = false);
    let says = |cx: &VisualTestContext| {
        view.read_with(cx, |w, cx| {
            let (text, status, _) = w.agents_label(cx).unwrap();
            (text, status)
        })
    };
    agent(AgentStatus::Done, &view, cx);
    view.update(cx, |w, _| w.agents.pretend_news());
    assert_eq!(says(cx), ("1 done".into(), AgentStatus::Done));
    agent(AgentStatus::NeedsYou, &view, cx);
    agent(AgentStatus::Working, &view, cx);
    view.update(cx, |w, _| w.agents.pretend_news());
    let all = "1 needs you, 1 done, 1 working".to_string();
    assert_eq!(says(cx), (all, AgentStatus::NeedsYou));
}
