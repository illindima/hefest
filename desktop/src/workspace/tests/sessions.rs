use super::*;

#[gpui::test]
fn a_report_shows_what_it_sends_and_a_crash_can_be_left_out(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let view = opened(dir.path(), dir.path(), cx);
    let mut cx = window(cx);
    let state = dir.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("crash.txt"), "it stopped here").unwrap();
    cx.dispatch_action(ReportProblem);
    cx.run_until_parked();
    cx.simulate_input("It froze");
    let shown =
        |cx: &VisualTestContext| view.read_with(cx, |w, cx| w.whole_report(cx).map(|r| r.shown()));
    let all = shown(&cx).unwrap();
    assert!(all.contains("It froze") && all.contains("it stopped here"));
    let at = cx.debug_bounds("no-crash").unwrap().center();
    cx.simulate_click(at, Modifiers::default());
    assert!(!shown(&cx).unwrap().contains("it stopped here"));
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(&cx), None);
}

#[gpui::test]
fn the_layout_changes_and_everything_stays(cx: &mut TestAppContext) {
    use hefest_core::config::desktop::AppLayout;
    let (view, mut cx) = four_tabs("layout", cx);
    let cx = &mut cx;
    with_menu(&view, cx);
    cx.simulate_keystrokes("cmd-\\");
    view.update_in(cx, no_shell);
    cx.run_until_parked();
    let all = |cx: &VisualTestContext| {
        view.read_with(cx, |w, cx| {
            assert!(w.dock_shown() && w.side_shown());
            (w.tree.leaves(), names(w, cx), w.focused)
        })
    };
    let before = all(cx);
    press("mode", cx);
    view.read_with(cx, |w, _| {
        let (_, menu) = w.menu.as_ref().unwrap();
        let on: Vec<_> = menu.iter().map(|c| c.on).collect();
        assert_eq!(on, [Some(true), Some(false), Some(false), None]);
        assert_eq!(menu[3].title, "Theme…");
    });
    press("menu-1", cx);
    view.read_with(cx, |w, _| {
        assert_eq!(w.config.desktop.layout, AppLayout::Parallel);
        assert!(w.menu.is_none());
    });
    assert!(cx.debug_bounds("shelf").is_some());
    assert_eq!(all(cx), before);
    // The bar on the left is the same.
    press("rail-brain", cx);
    view.read_with(cx, |w, _| {
        assert_eq!(w.section, crate::frame::side::Section::Brain);
    });
    press("rail-brain", cx);
    view.read_with(cx, |w, _| assert!(!w.side_shown()));
    press("rail-brain", cx);
    // On to the third, and back, with the keyboard.
    cx.simulate_keystrokes("cmd-alt-s");
    cx.run_until_parked();
    assert!(cx.debug_bounds("shelf").is_some());
    assert_eq!(all(cx), before);
    cx.simulate_keystrokes("cmd-alt-s");
    cx.run_until_parked();
    assert!(cx.debug_bounds("shelf").is_none());
    assert!(cx.debug_bounds("rail-files").is_some());
    assert_eq!(all(cx), before);
}

#[gpui::test]
fn sessions_are_switched_inside_one_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (web, cart, mut cx) = hosted(dir.path(), cx);
    let cx = &mut cx;
    // Your own work: a file with something typed into it.
    let main = web.read_with(cx, |w, _| w.root.clone().unwrap());
    web.update_in(cx, |w, window, cx| {
        w.open_file(&main.join("a.rs"), window, cx)
    });
    cx.run_until_parked();
    cx.simulate_input("x");
    // The worktree opens beside it, not in another window.
    web.update_in(cx, |w, window, cx| w.open(&cart, window, cx));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    let other = in_front(cx);
    assert_ne!(other, web);
    other.read_with(cx, |w, cx| {
        assert_eq!(w.root.as_ref(), Some(&cart));
        assert!(w.linked && w.items().next().is_none());
        assert_eq!(w.sessions(cx).len(), 2);
    });
    // What is typed goes there, and the panel is of its own files.
    other.update_in(cx, |w, window, cx| {
        w.open_file(&cart.join("a.rs"), window, cx)
    });
    cx.run_until_parked();
    cx.simulate_input("y");
    let text = |view: &Entity<Workspace>, cx: &VisualTestContext| {
        view.read_with(cx, |w, cx| {
            let e = w.editors().next().unwrap().read(cx);
            e.doc().text().to_string()
        })
    };
    assert_eq!(text(&other, cx), "yfn of_web() {}\n");
    assert_eq!(text(&web, cx), "xfn of_web() {}\n");
    // By its card, by its keys, and to the one that is open there already. The panel is as wide
    // as it was made here, and there again.
    other.update(cx, |w, _| w.set_side_width(400.));
    press("session-0", cx);
    assert_eq!(in_front(cx), web);
    let wide = web.read_with(cx, |w, _| w.side_width().unwrap());
    assert!((wide - 400.).abs() < 2., "{wide}");
    cx.dispatch_action(ToggleSidebar);
    cx.simulate_input("z");
    assert_eq!(text(&web, cx), "xzfn of_web() {}\n");
    cx.simulate_keystrokes("cmd-alt-2");
    cx.run_until_parked();
    assert_eq!(in_front(cx), other);
    other.read_with(cx, |w, _| assert!(!w.side_shown()));
    other.update_in(cx, |w, window, cx| w.open(&main, window, cx));
    cx.run_until_parked();
    assert_eq!(in_front(cx), web);
    assert_eq!(
        cx.update(|_, cx| crate::workspace::sessions::all(cx).len()),
        2
    );
    // Closing the window asks about both, and shows which is meant.
    cx.simulate_keystrokes("cmd-shift-w");
    cx.run_until_parked();
    cx.simulate_prompt_answer("Don't Save");
    cx.run_until_parked();
    assert_eq!(in_front(cx), other);
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    // One of them ends, and the other one is in front.
    other.update_in(cx, |w, window, cx| w.close_session(window, cx));
    cx.run_until_parked();
    cx.simulate_prompt_answer("Save");
    cx.run_until_parked();
    assert_eq!(in_front(cx), web);
    assert_eq!(web.read_with(cx, |w, cx| w.sessions(cx).len()), 1);
    assert_eq!(
        std::fs::read_to_string(cart.join("a.rs")).unwrap(),
        "yfn of_web() {}\n"
    );
    let gone = other.downgrade();
    drop(other);
    cx.run_until_parked();
    assert!(gone.upgrade().is_none(), "nothing holds on to it");
}

#[gpui::test]
fn agents_of_other_sessions_answer_from_their_cards(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (web, cart, mut cx) = hosted(dir.path(), cx);
    let cx = &mut cx;
    web.update_in(cx, |w, window, cx| w.open(&cart, window, cx));
    cx.run_until_parked();
    let other = in_front(cx);
    let item = agent(AgentStatus::NeedsYou, &other, cx);
    other.update(cx, |w, _| {
        w.agents.pretend_asks(hefest_core::model::agent::Request {
            id: "q".into(),
            wish: Default::default(),
            what: "npm test".into(),
            whole: true,
            hidden: false,
        });
    });
    press("session-0", cx);
    assert_eq!(in_front(cx), web);
    // Behind, nothing of it is seen, and it takes nothing from the one in front.
    other.read_with(cx, |w, _| assert!(!w.is_shown(&item) && w.behind));
    assert!(cx.debug_bounds("card-allow").is_some());
    assert!(cx.debug_bounds("top-agents").is_some());
    other.update_in(cx, |w, window, cx| w.focus_pane(w.focused, window, cx));
    web.update_in(cx, |w, window, cx| {
        assert!(w.focus.contains_focused(window, cx));
    });
    // What it has to say is said in front, with its name.
    other.update(cx, |w, cx| w.say("Tests pass".into(), cx));
    cx.run_until_parked();
    web.read_with(cx, |w, _| {
        assert!(w.toasts.iter().any(|t| t.text.ends_with(": Tests pass")));
    });
    press("card-later", cx);
    assert!(cx.debug_bounds("top-agents").is_none());
    assert_eq!(in_front(cx), web);
    // It would end with its session: that is asked about.
    web.update_in(cx, |_, window, cx| {
        crate::workspace::sessions::close(other.clone(), window, cx)
    });
    cx.run_until_parked();
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(web.read_with(cx, |w, cx| w.sessions(cx).len()), 2);
    // A new look goes along.
    web.update_in(cx, |w, window, cx| {
        let menu = hefest_core::config::desktop::AppLayout::Solo;
        w.set_layout(menu, window, cx);
    });
    cx.simulate_keystrokes("cmd-alt-2");
    cx.run_until_parked();
    assert_eq!(in_front(cx), other);
    assert!(cx.debug_bounds("rail-files").is_some());
    other.read_with(cx, |w, _| assert!(!w.has_shelf() && w.is_shown(&item)));
}

#[gpui::test]
fn every_command_and_button_is_there_in_every_layout(cx: &mut TestAppContext) {
    use hefest_core::config::desktop::AppLayout;
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    cx.simulate_resize(gpui::size(px(1700.), px(1000.)));
    view.update_in(cx, |w, window, cx| {
        w.open_file(&web.join("a.rs"), window, cx)
    });
    agent(AgentStatus::Working, &view, cx);
    let everywhere = [
        "rail-files",
        "rail-search",
        "rail-changes",
        "rail-worktrees",
        "rail-tasks",
        "rail-agents",
        "rail-brain",
        "rail-problems",
        "rail-settings",
        "arrange",
        "mode",
    ];
    for layout in AppLayout::ALL {
        view.update_in(cx, |w, window, cx| {
            w.set_layout(layout, window, cx);
            w.open_file(&web.join("a.rs"), window, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let missing: Vec<_> = commands::all()
                .into_iter()
                // The program's own, not the window's.
                .filter(|(_, title, ..)| *title != "File: New window")
                .filter(|(_, _, action, _)| !window.is_action_available(action.as_ref(), cx))
                .map(|(_, title, ..)| title)
                .collect();
            assert!(missing.is_empty(), "{missing:?} in {layout:?}");
        });
        let gone = everywhere
            .into_iter()
            .filter(|b| cx.debug_bounds(b).is_none());
        let gone: Vec<_> = gone.collect();
        assert!(gone.is_empty(), "{gone:?} in {layout:?}");
    }
}

#[gpui::test]
fn the_menu_of_a_card_stays_on_it(cx: &mut TestAppContext) {
    use hefest_core::config::desktop::AppLayout;
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    std::fs::write(web.join("a.rs"), "fn changed() {}\n").unwrap();
    let cx = &mut window(cx);
    for layout in AppLayout::ALL.into_iter().filter(|l| *l != AppLayout::Solo) {
        view.update_in(cx, |w, window, cx| w.set_layout(layout, window, cx));
        agent(AgentStatus::Done, &view, cx);
        agent(AgentStatus::Done, &view, cx);
        for wide in [1100., 1280., 1700.] {
            cx.simulate_resize(gpui::size(px(wide), px(821.)));
            cx.run_until_parked();
            let card = cx.debug_bounds("card-0").unwrap();
            let menu = cx.debug_bounds("card-more").unwrap();
            assert!(menu.right() < card.right(), "{layout:?}, {wide} wide");
        }
    }
}

#[gpui::test]
fn a_card_has_all_agents_to_click(cx: &mut TestAppContext) {
    use hefest_core::config::desktop::AppLayout;
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    cx.simulate_resize(gpui::size(px(1800.), px(1100.)));
    view.update_in(cx, |w, window, cx| {
        w.set_layout(AppLayout::Parallel, window, cx)
    });
    let high = |cx: &mut VisualTestContext| cx.debug_bounds("card-0").unwrap().size.height;
    let line = |i: usize| -> &'static str { format!("line-{i}").leak() };
    let mut before = px(0.);
    for i in 0..12 {
        agent(AgentStatus::Working, &view, cx);
        let card = cx.debug_bounds("card-0").unwrap();
        // Up to four need no more room than two.
        match i {
            1 => before = high(cx),
            2..4 => assert_eq!(high(cx), before),
            _ => {}
        }
        let shown = (0..=i).filter(|i| cx.debug_bounds(line(*i)).is_some());
        let shown: Vec<usize> = shown.collect();
        let want = [0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 9, 9][i];
        assert_eq!(shown.len(), want, "of {}", i + 1);
        for l in shown {
            let at = cx.debug_bounds(line(l)).unwrap();
            assert!(card.contains(&at.origin) && at.bottom() < card.bottom() - px(20.));
        }
        assert_eq!(cx.debug_bounds("card-beyond").is_some(), i > 9);
    }
    // Each leads to its agent, and keeps its place whatever it does.
    let at = cx.debug_bounds(line(6)).unwrap();
    press(line(6), cx);
    let front = |cx: &VisualTestContext| {
        view.read_with(cx, |w, _| match w.current() {
            Some(Item::Terminal(v)) => w.agents.of(v).map(|a| a.id),
            _ => None,
        })
    };
    assert_eq!(front(cx), Some(6));
    assert_eq!(cx.debug_bounds(line(6)).unwrap(), at);
    // The rest are in the menu.
    press("card-beyond", cx);
    view.read_with(cx, |w, _| assert!(w.menu.is_some()));
}
