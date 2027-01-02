use super::*;

#[gpui::test]
fn tabs_move_between_split_panes(cx: &mut TestAppContext) {
    let (view, file) = edited("split", cx);
    let other = file.with_file_name("b.txt");
    std::fs::write(&other, "two\n").unwrap();
    let mut cx = window(cx);
    view.update_in(&mut cx, |w, window, cx| w.open_file(&other, window, cx));
    // The new pane shows the file in front too; the first pane keeps both.
    cx.simulate_keystrokes("cmd-\\");
    view.read_with(&cx, |w, cx| {
        assert_eq!(panes(w).len(), 2);
        let mut tabs: Vec<_> = w.groups.values().map(|g| g.items.len()).collect();
        tabs.sort_unstable();
        assert_eq!(tabs, [0, 1, 2]);
        assert_eq!(w.editor().unwrap().read(cx).path(), Some(&other));
    });
    cx.simulate_keystrokes("cmd-alt-left cmd-1");
    cx.simulate_input("y");
    view.read_with(&cx, |w, cx| {
        let e = w.editor().unwrap().read(cx);
        assert_eq!(e.doc().text().to_string(), "xyone\n");
    });
    // Closing the last tab of a pane closes the pane.
    cx.simulate_keystrokes("cmd-alt-right cmd-w");
    cx.run_until_parked();
    view.read_with(&cx, |w, cx| {
        assert_eq!(panes(w).len(), 1);
        assert_eq!(w.editor().unwrap().read(cx).path(), Some(&file));
    });
}

#[gpui::test]
fn panes_and_the_side_panel_close_by_their_buttons(cx: &mut TestAppContext) {
    let (view, _) = edited("buttons", cx);
    let mut cx = window(cx);
    cx.simulate_keystrokes("cmd-\\");
    let new = view.read_with(&cx, |w, _| w.focused.0);
    assert_eq!(new, 2);
    // The file stays open in the other pane, so nothing is asked.
    press("close-pane-2", &mut cx);
    assert!(!cx.has_pending_prompt());
    view.read_with(&cx, |w, _| assert_eq!(panes(w).len(), 1));
    // Here it would be lost.
    press("close-pane-1", &mut cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    view.read_with(&cx, |w, _| {
        assert_eq!(w.items().count(), 1);
        assert!(w.side_shown());
    });
    press("hide-side", &mut cx);
    view.read_with(&cx, |w, _| assert!(!w.side_shown()));
    cx.simulate_input("y");
    view.read_with(&cx, |w, cx| {
        let text = w.editor().unwrap().read(cx).doc().text().to_string();
        assert_eq!(text, "xyone\n");
    });
}

#[gpui::test]
fn keys_work_after_a_panel_with_a_field_is_left(cx: &mut TestAppContext) {
    let (view, _) = edited("left", cx);
    let mut cx = window(cx);
    // Brain and changes take the keyboard; files and agents have no field for it.
    // Without a repository the changes have none either.
    for (keys, section) in [
        ("cmd-shift-b", Section::Brain),
        ("cmd-shift-a", Section::Agents),
        ("ctrl-shift-g", Section::Git),
        ("cmd-shift-e", Section::Files),
        ("cmd-shift-b", Section::Brain),
    ] {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        view.read_with(&cx, |w, _| assert_eq!(w.section, section));
    }
    cx.simulate_keystrokes("cmd-b");
    cx.simulate_input("y");
    view.read_with(&cx, |w, cx| {
        let text = w.editor().unwrap().read(cx).doc().text().to_string();
        assert_eq!(text, "xyone\n");
    });
}

#[gpui::test]
fn a_tab_dragged_to_an_edge_splits_the_pane(cx: &mut TestAppContext) {
    let (view, file) = edited("drag", cx);
    let other = file.with_file_name("c.txt");
    std::fs::write(&other, "three\n").unwrap();
    let mut cx = window(cx);
    view.update_in(&mut cx, |w, window, cx| w.open_file(&other, window, cx));
    cx.run_until_parked();
    let area = view.read_with(&cx, |w, _| w.area);
    let none = gpui::Modifiers::default();
    // The first tab, by its name.
    let left = view.read_with(&cx, |w, _| w.area.size.width * w.side_share(SIDE_WIDTH));
    let tab = area.origin + gpui::point(left + px(70.), px(20.));
    let edge = gpui::point(area.right() - px(30.), area.center().y);
    cx.simulate_mouse_down(tab, MouseButton::Left, none);
    cx.simulate_mouse_move(edge, MouseButton::Left, none);
    cx.simulate_mouse_move(edge + gpui::point(px(1.), px(0.)), MouseButton::Left, none);
    assert!(cx.update(|_, cx| cx.has_active_drag()));
    cx.simulate_mouse_up(edge, MouseButton::Left, none);
    view.read_with(&cx, |w, cx| {
        assert_eq!(panes(w).len(), 2);
        // It is on the right now, and in front.
        assert_eq!(w.focused, panes(w)[1]);
        assert_eq!(w.editor().unwrap().read(cx).path(), Some(&file));
    });
}

#[gpui::test]
fn what_is_open_is_arranged_and_nothing_gets_lost(cx: &mut TestAppContext) {
    let (view, mut cx) = four_tabs("arrange", cx);
    let click = |what: &'static str, cx: &mut VisualTestContext| {
        let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"));
        cx.simulate_click(at.center(), Modifiers::default());
        cx.run_until_parked();
    };
    // Four panes: the tabs that were behind are all seen.
    click("arrange", &mut cx);
    click("way-5", &mut cx);
    view.read_with(&cx, |w, cx| {
        let mut all = names(w, cx);
        assert!(all.iter().all(|g| g.len() == 1), "{all:?}");
        all.sort();
        assert_eq!(all, [["1.txt"], ["2.txt"], ["3.txt"], ["a.txt"]]);
        // The one in use still is.
        assert_eq!(w.describe(w.current().unwrap(), cx).1, "3.txt");
        assert!(w.arranging.is_none());
    });
    // Two more than there is something for.
    click("arrange", &mut cx);
    click("way-6", &mut cx);
    view.read_with(&cx, |w, cx| {
        let empty = names(w, cx).iter().filter(|g| g.is_empty()).count();
        assert_eq!((panes(w).len(), empty), (6, 2));
    });
    click("arrange", &mut cx);
    click("way-0", &mut cx);
    view.read_with(&cx, |w, cx| {
        assert_eq!(names(w, cx).len(), 1);
        assert_eq!(names(w, cx)[0].len(), 4);
        assert_eq!(w.groups.len(), 2);
    });
}

#[gpui::test]
fn panes_are_dragged_to_where_they_should_be(cx: &mut TestAppContext) {
    let (view, mut cx) = four_tabs("panes", cx);
    view.update_in(&mut cx, |w, window, cx| {
        w.arrange(hefest_core::Arrange::Columns, 2, window, cx);
        w.arrange(hefest_core::Arrange::Columns, 3, window, cx);
    });
    cx.run_until_parked();
    let order = |cx: &VisualTestContext| view.read_with(cx, |w, _| panes(w));
    let [a, b, c] = order(&cx)[..] else { panic!() };
    let place = |id: PaneId, x: f32, y: f32, cx: &VisualTestContext| {
        view.read_with(cx, |w, _| {
            let all = w.tree.rects(hefest_core::Rect::new(0, 0, 10_000, 10_000));
            let r = all.iter().find(|(i, _)| *i == id).unwrap().1;
            let part = |at: u16, len: u16, x: f32| (f32::from(at) + f32::from(len) * x) / 1e4;
            w.area.origin
                + point(
                    w.area.size.width * part(r.x, r.width, x),
                    w.area.size.height * part(r.y, r.height, y),
                )
        })
    };
    let drag = |id: PaneId, to: Point<Pixels>, cx: &mut VisualTestContext| {
        let none = Modifiers::default();
        let name: &'static str = format!("handle-{}", id.0).leak();
        let from = cx.debug_bounds(name).unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_move(to + point(px(1.), px(0.)), MouseButton::Left, none);
        let shown = view.read_with(cx, |w, _| w.landing);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        cx.run_until_parked();
        shown.map(|(to, _)| to)
    };
    use crate::panes::arrange::Landing;
    // Onto another: they trade places.
    let to = place(c, 0.5, 0.5, &cx);
    assert_eq!(drag(a, to, &mut cx), Some(Landing::In(c)));
    assert_eq!(order(&cx), [c, b, a]);
    // To its lower edge: below it.
    let to = place(b, 0.5, 0.9, &cx);
    assert_eq!(drag(c, to, &mut cx), Some(Landing::Beside(b, Dir::Down)));
    assert_eq!(order(&cx), [b, c, a]);
    // To the edge of all: the whole side.
    let to = view.read_with(&cx, |w, _| point(w.area.center().x, w.area.top() + px(4.)));
    assert_eq!(drag(a, to, &mut cx), Some(Landing::Side(Dir::Up)));
    assert_eq!(order(&cx), [a, b, c]);
    // Onto itself: nowhere.
    let to = place(a, 0.4, 0.6, &cx);
    assert_eq!(drag(a, to, &mut cx), None);
    assert_eq!(order(&cx), [a, b, c]);
    assert!(view.read_with(&cx, |w, _| w.landing.is_none()));
}

#[gpui::test]
fn the_terminal_goes_where_it_is_put(cx: &mut TestAppContext) {
    let (view, mut cx) = four_tabs("shells", cx);
    view.update_in(&mut cx, |w, window, cx| {
        w.arrange(hefest_core::Arrange::Columns, 2, window, cx);
        no_shell(w, window, cx);
    });
    cx.run_until_parked();
    let order = |cx: &VisualTestContext| view.read_with(cx, |w, _| panes(w));
    let [a, b, DOCK] = order(&cx)[..] else {
        panic!("it starts below: {:?}", order(&cx))
    };
    // Its only tab takes the pane along: to the left side of the panes.
    view.update_in(&mut cx, |w, window, cx| {
        let tab = crate::panes::arrange::What::Tab(w.groups[&DOCK].items[0].clone());
        let left = w.area.left() + px(w.side_width().unwrap_or(0.) + 4.);
        let to = w.landing(&tab, point(left, w.area.center().y));
        assert_eq!(to, Some(crate::panes::arrange::Landing::Side(Dir::Left)));
        w.landing = to.map(|to| (to, false));
        w.dropped(&tab, window, cx);
    });
    assert_eq!(order(&cx), [DOCK, a, b]);
    // Hidden and shown again it is there, with its shell.
    let before = view.read_with(&cx, |w, _| w.tree.clone());
    cx.dispatch_action(ToggleTerminal);
    assert_eq!(order(&cx), [a, b]);
    view.read_with(&cx, |w, _| {
        assert!(w.focused != DOCK && w.groups[&DOCK].items.len() == 1);
    });
    cx.dispatch_action(ToggleTerminal);
    view.read_with(&cx, |w, _| {
        // To a ten-thousandth of the window: the panel kept its width meanwhile.
        let of = |tree: &Node| format!("{tree:.4?}");
        assert_eq!((of(&w.tree), w.focused), (of(&before), DOCK));
    });
    view.update_in(&mut cx, |w, window, cx| {
        // Files never open on top of it, and arranged with the others it keeps its side.
        assert_ne!(w.main_pane(), DOCK);
        w.arrange(hefest_core::Arrange::Rows, 2, window, cx);
        assert_eq!(panes(w)[0], DOCK);
        // The last other pane stays when all in it is closed.
        let main = w.main_leaf();
        w.focus_pane(main, window, cx);
        w.close_pane(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_prompt_answer("Don't Save");
    cx.run_until_parked();
    let main = view.update_in(&mut cx, |w, window, cx| {
        let main = w.main_leaf();
        assert_eq!(panes(w), [DOCK, main]);
        assert!(w.groups[&main].items.is_empty());
        // Without its last shell the pane is gone.
        w.focus_pane(DOCK, window, cx);
        w.close_pane(window, cx);
        main
    });
    cx.run_until_parked();
    view.read_with(&cx, |w, _| {
        assert_eq!((panes(w), w.focused), (vec![main], main));
    });
}

#[gpui::test]
fn the_panel_is_a_pane_like_the_others(cx: &mut TestAppContext) {
    let (view, mut cx) = four_tabs("panel", cx);
    let width = |cx: &VisualTestContext| {
        view.read_with(cx, |w, _| {
            let all = w.tree.rects(hefest_core::Rect::new(0, 0, 10_000, 10_000));
            let part = all.iter().find(|(id, _)| *id == SIDE).unwrap().1.width;
            f32::from(w.area.size.width) * f32::from(part) / 1e4
        })
    };
    let all = |cx: &VisualTestContext| view.read_with(cx, |w, _| w.tree.leaves());
    let [SIDE, first] = all(&cx)[..] else {
        panic!("it starts on the left: {:?}", all(&cx))
    };
    // The other panes take what a larger window brings.
    let before = width(&cx);
    assert!((before - SIDE_WIDTH).abs() < 12., "{before}");
    let now = view.read_with(&cx, |w, _| w.viewport.unwrap());
    cx.simulate_resize(gpui::size(now.width + px(700.), now.height));
    cx.run_until_parked();
    assert!((width(&cx) - before).abs() < 3., "{} {before}", width(&cx));
    // It cannot be dragged away, and nothing can be put into it or to its left.
    assert!(cx.debug_bounds("handle-18446744073709551615").is_none());
    view.update_in(&mut cx, |w, window, cx| {
        w.split(Axis::Horizontal, window, cx);
        let tab = crate::panes::arrange::What::Tab(w.groups[&first].items[0].clone());
        for x in [4., before / 2.] {
            let there = point(w.area.left() + px(x), w.area.center().y);
            assert_eq!(w.landing(&tab, there), None);
        }
        // The left side of the panes is beside it. So is a pane moved there with a key.
        let pane = crate::panes::arrange::What::Pane(w.focused);
        let edge = point(w.area.left() + px(before + 6.), w.area.center().y);
        let side = crate::panes::arrange::Landing::Side(hefest_core::Dir::Left);
        assert_eq!(w.landing(&pane, edge), Some(side));
        w.landing = Some((side, true));
        w.dropped(&pane, window, cx);
        assert_eq!(w.tree.leaves(), [SIDE, w.focused, first]);
        for dir in [hefest_core::Dir::Left, hefest_core::Dir::Up] {
            w.move_dir(dir, cx);
            assert!(w.tree.place_of(SIDE).unwrap().is_at_left(), "{dir:?}");
        }
        w.close_pane(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(all(&cx), [SIDE, first]);
    assert!((width(&cx) - before).abs() < 3., "{} {before}", width(&cx));
    // One that was saved elsewhere comes back to the left.
    view.update(&mut cx, |w, _| {
        w.tree.swap_leaves(SIDE, first);
        w.pin_side();
        assert_eq!(w.tree.leaves(), [SIDE, first]);
        w.keeping_side(|_| ());
    });
    view.update(&mut cx, |w, _| {
        w.tree.keep_size(SIDE, w.side_width().unwrap() / before, 1.)
    });
    assert!((width(&cx) - before).abs() < 3., "{} {before}", width(&cx));
    // It comes back there, and the keyboard was never lost to it.
    let before = view.read_with(&cx, |w, _| w.tree.clone());
    cx.dispatch_action(ToggleSidebar);
    assert_eq!(all(&cx), [first]);
    cx.dispatch_action(ToggleSidebar);
    view.read_with(&cx, |w, _| {
        assert_eq!((&w.tree, w.focused), (&before, first))
    });
    // One zoomed pane leaves it there.
    view.update(&mut cx, |w, _| {
        w.zoomed = true;
        assert_eq!(w.shown_tree(), before);
    });
}

#[gpui::test]
fn an_empty_pane_offers_what_there_is_to_go_on_with(cx: &mut TestAppContext) {
    let (view, mut cx) = four_tabs("welcome", cx);
    let cx = &mut cx;
    let item = agent(AgentStatus::NeedsYou, &view, cx);
    // Beside an agent a new pane is empty.
    cx.dispatch_action(SplitRight);
    cx.run_until_parked();
    view.read_with(cx, |w, _| assert!(w.current().is_none()));
    assert!(cx.debug_bounds("first-0").is_some());
    assert!(cx.debug_bounds("go-on-agent-0").is_some());
    // Down from the first ones, and it goes to the agent.
    let tiles = (0..4).filter(|i| {
        let tile: &'static str = format!("first-{i}").leak();
        cx.debug_bounds(tile).is_some()
    });
    let tiles = tiles.count();
    cx.simulate_keystrokes("down");
    view.read_with(cx, |w, _| assert_eq!(w.welcome_at, tiles));
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |w, _| assert!(w.current() == Some(&item)));
}

#[gpui::test]
fn what_is_dragged_by_hand_lands_where_it_is_let_go(cx: &mut TestAppContext) {
    let (view, mut cx) = four_tabs("hand", cx);
    let cx = &mut cx;
    view.update_in(cx, |w, window, cx| {
        w.arrange(hefest_core::Arrange::Columns, 2, window, cx);
    });
    cx.run_until_parked();
    let order = |cx: &VisualTestContext| view.read_with(cx, |w, _| panes(w));
    let [a, b] = order(cx)[..] else { panic!() };
    let handle = |id: PaneId, cx: &mut VisualTestContext| {
        let name: &'static str = format!("handle-{}", id.0).leak();
        cx.debug_bounds(name).unwrap().center()
    };
    // A pane onto another: they trade places.
    let (from, to) = (handle(a, cx), handle(b, cx) + point(px(350.), px(400.)));
    drag_slowly(from, to, cx);
    assert_eq!(order(cx), [b, a]);
    // One to the right side of all.
    let right = view.read_with(cx, |w, _| point(w.area.right() - px(4.), w.area.center().y));
    let from = handle(b, cx);
    drag_slowly(from, right, cx);
    view.read_with(cx, |w, _| {
        assert_eq!(w.tree.leaves(), [SIDE, a, b]);
        assert!(w.landing.is_none());
    });
}

#[gpui::test]
fn the_panel_keeps_its_width_when_panes_come_and_go(cx: &mut TestAppContext) {
    let (view, mut cx) = four_tabs("width", cx);
    let cx = &mut cx;
    let wide = |cx: &VisualTestContext| {
        view.read_with(cx, |w, _| (w.side_width().unwrap(), panes(w).len()))
    };
    let (before, one) = wide(cx);
    let check = |count: usize, cx: &VisualTestContext| {
        let (now, panes) = wide(cx);
        assert!((now - before).abs() < 1., "{before} became {now}");
        assert_eq!(panes, count);
    };
    let item = agent(AgentStatus::Working, &view, cx);
    check(one + 1, cx);
    // Still the whole left side: what comes below the work is not below the panel.
    view.read_with(cx, |w, _| {
        assert_eq!(w.tree.leaves()[0], SIDE);
        assert!(matches!(&w.tree, Node::Split { first, .. } if **first == Node::leaf(SIDE)));
    });
    // The terminal is a pane, too.
    view.update_in(cx, no_shell);
    check(one + 2, cx);
    view.update_in(cx, |w, window, cx| w.remove(&item, window, cx));
    cx.run_until_parked();
    check(one + 1, cx);
}

#[gpui::test]
fn escape_closes_a_menu_and_nothing_else(cx: &mut TestAppContext) {
    let (view, _) = edited("menu", cx);
    let mut cx = window(cx);
    view.update(&mut cx, |w, cx| {
        w.open_menu(Point::default(), editor_menu(false), cx)
    });
    cx.simulate_keystrokes("escape");
    view.read_with(&cx, |w, _| {
        assert!(w.menu.is_none());
        assert!(w.editor().is_some());
    });
}

#[gpui::test]
fn a_click_on_the_frame_leaves_the_keyboard_where_it_was(cx: &mut TestAppContext) {
    let (view, _) = edited("frame", cx);
    let mut cx = window(cx);
    let click = |x: f32, y: f32, cx: &mut VisualTestContext| {
        cx.simulate_click(gpui::point(px(x), px(y)), gpui::Modifiers::default());
        cx.run_until_parked();
    };
    // The title bar, between its buttons.
    click(600., 10., &mut cx);
    cx.simulate_input("y");
    view.read_with(&cx, |w, cx| {
        let e = w.editor().unwrap().read(cx);
        assert_eq!(e.doc().text().to_string(), "xyone\n");
    });
    // The head of the search popup.
    cx.simulate_keystrokes("cmd-shift-f");
    cx.simulate_input("on");
    let middle = cx.update(|window, _| f32::from(window.viewport_size().width) / 2.);
    click(middle - 100., 64. + 20., &mut cx);
    cx.simulate_input("e");
    view.read_with(&cx, |w, cx| {
        assert!(w.search.popup.is_some());
        assert_eq!(w.search.input.read(cx).text(), "one");
    });
}

#[gpui::test]
fn the_welcome_screen_shows_one_thing_at_a_time(cx: &mut TestAppContext) {
    use crate::panes::tour::FEATURES;
    let (view, mut cx) = four_tabs("tour", cx);
    let cx = &mut cx;
    cx.simulate_resize(gpui::size(px(4600.), px(1000.)));
    agent(AgentStatus::Idle, &view, cx);
    cx.dispatch_action(SplitRight);
    cx.run_until_parked();
    let at = |cx: &VisualTestContext| view.read_with(cx, |w, _| w.tour.at());
    assert!(cx.debug_bounds("tour").is_some());
    let first = at(cx);
    cx.simulate_keystrokes("space space shift-space");
    assert_eq!(at(cx), first + 1);
    // Every picture can be drawn, wide and narrow.
    for width in [4600., 3000.] {
        cx.simulate_resize(gpui::size(px(width), px(1000.)));
        for (i, f) in FEATURES.iter().enumerate() {
            view.update(cx, |w, cx| w.go_in_tour(i, cx));
            cx.run_until_parked();
            let name = f.name;
            let shown = cx.debug_bounds("tour-go").is_some();
            assert!(shown, "{name}, {width} wide: {:?}", cx.debug_bounds("tour"));
        }
    }
    let has = |action: &str, cx: &VisualTestContext| {
        let f = FEATURES.iter().find(|f| f.by.contains(&action)).unwrap();
        view.read_with(cx, |w, _| w.tour.has(f))
    };
    assert!(!has("ShowGit", cx));
    cx.dispatch_action(ShowGit);
    assert!(has("ShowGit", cx) && !has("AddFolder", cx));
    // In a low pane the picture gives way: all else is still seen without scrolling.
    cx.simulate_resize(gpui::size(px(4600.), px(600.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("tour").is_none());
    let glance = cx.debug_bounds("glance").unwrap();
    let last = cx.debug_bounds("first-0").unwrap();
    assert!(glance.top() > px(0.) && last.bottom() < px(600.));
    cx.simulate_resize(gpui::size(px(4600.), px(1000.)));
    cx.run_until_parked();
    press("hide-tour", cx);
    assert!(cx.debug_bounds("tour").is_none());
    press("show-tour", cx);
    assert!(cx.debug_bounds("tour").is_some());
}

#[gpui::test]
fn a_theme_is_seen_before_it_is_chosen(cx: &mut TestAppContext) {
    use hefest_core::config::ThemeName;
    use hefest_core::config::desktop::DesktopTheme;
    let (view, mut cx) = four_tabs("themes", cx);
    let cx = &mut cx;
    let now =
        |cx: &VisualTestContext| view.read_with(cx, |w, _| (w.theme.name, w.config.desktop.theme));
    let (before, _) = now(cx);
    cx.dispatch_action(ChooseTheme);
    cx.simulate_keystrokes("n o r d");
    assert_eq!(now(cx), (ThemeName::Nord, DesktopTheme::Auto));
    cx.simulate_keystrokes("escape");
    assert_eq!(now(cx), (before, DesktopTheme::Auto));
    cx.dispatch_action(ChooseTheme);
    cx.simulate_keystrokes("p a p e r enter");
    assert_eq!(
        now(cx),
        (ThemeName::Paper, DesktopTheme::Is(ThemeName::Paper))
    );
    // Again, it begins at that one.
    cx.dispatch_action(ChooseTheme);
    cx.simulate_keystrokes("down");
    assert_eq!(now(cx).0, ThemeName::CatppuccinLatte);
}

#[gpui::test]
fn the_terminal_is_arranged_with_the_rest(cx: &mut TestAppContext) {
    use hefest_core::Arrange;
    let (view, mut cx) = four_tabs("arranged", cx);
    let cx = &mut cx;
    view.update_in(cx, no_shell);
    cx.run_until_parked();
    let shares = |cx: &VisualTestContext| {
        view.read_with(cx, |w, _| {
            let mut tree = w.tree.clone();
            tree.remove(SIDE);
            let all = tree.rects(hefest_core::Rect::new(0, 0, 1200, 1200));
            all.into_iter()
                .map(|(id, r)| (id == DOCK, r.width, r.height))
                .collect::<Vec<_>>()
        })
    };
    let arrange = |how, n, cx: &mut VisualTestContext| {
        view.update_in(cx, |w, window, cx| w.arrange(how, n, window, cx));
        cx.run_until_parked();
    };
    let near = |a: u16, b: u16| a.abs_diff(b) < 8;
    // One of three, as wide and as high as the others.
    arrange(Arrange::Columns, 3, cx);
    let all = shares(cx);
    assert_eq!(
        all.iter().map(|s| s.0).collect::<Vec<_>>(),
        [false, false, true]
    );
    assert!(
        all.iter().all(|s| near(s.1, 400) && near(s.2, 1200)),
        "{all:?}"
    );
    // Nothing was put on top of it, and nothing is lost.
    view.read_with(cx, |w, _| {
        assert_eq!(w.groups[&DOCK].items.len(), 1);
        assert_eq!(w.items().count(), 5);
    });
    // They stay even in a window of another size.
    cx.simulate_resize(gpui::size(px(2200.), px(1300.)));
    cx.run_until_parked();
    let all = shares(cx);
    assert!(all.iter().all(|s| near(s.1, 400)), "{all:?}");
    // Below the other one.
    arrange(Arrange::Rows, 2, cx);
    let all = shares(cx);
    assert!(all[1].0 && all.iter().all(|s| near(s.2, 600)), "{all:?}");
    // In a single pane it is a tab. The next terminal has the place for them again.
    arrange(Arrange::Columns, 1, cx);
    view.read_with(cx, |w, _| {
        assert!(!w.dock_shown() && w.groups[&DOCK].items.is_empty());
        assert_eq!((w.main_panes(), w.items().count()), (1, 5));
    });
    view.update_in(cx, no_shell);
    cx.run_until_parked();
    view.read_with(cx, |w, _| assert!(w.dock_shown() && w.focused == DOCK));
    // Hidden, it is left alone.
    cx.dispatch_action(ToggleTerminal);
    arrange(Arrange::Columns, 2, cx);
    view.read_with(cx, |w, _| {
        assert!(!w.dock_shown() && w.groups[&DOCK].items.len() == 1);
    });
}

#[gpui::test]
fn a_page_runs_scripts_only_in_a_trusted_folder(cx: &mut TestAppContext) {
    let (view, file) = edited("page", cx);
    let cx = &mut window(cx);
    let dir = file.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("a.html"), "<p>saved</p>").unwrap();
    view.update_in(cx, |w, window, cx| {
        w.be_in(&dir);
        w.open_file(&dir.join("a.html"), window, cx);
    });
    cx.run_until_parked();
    // It opens as text, and shows itself beside it.
    view.update_in(cx, |w, window, cx| {
        assert!(w.editor().is_some());
        w.toggle_preview(window, cx);
    });
    cx.run_until_parked();
    let page = view.read_with(cx, |w, cx| {
        let shown = w.previews().next().cloned().unwrap();
        assert_eq!(shown.read(cx).path(), dir.join("a.html"));
        shown
    });
    let free =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.web.as_ref().unwrap().is_free());
    assert!(!free(cx));
    page.update(cx, |p, cx| p.load(Some("<p>typed</p>".into()), cx));
    page.update(cx, |_, cx| {
        cx.emit(crate::views::preview::PreviewEvent::Trust)
    });
    cx.run_until_parked();
    cx.simulate_prompt_answer("Trust");
    cx.run_until_parked();
    assert!(free(cx), "it may now, without being opened again");
    let text = page.read_with(cx, |p, _| p.web.as_ref().unwrap().written());
    assert_eq!(text.as_deref(), Some("<p>typed</p>"));
    // And back to its text.
    view.update_in(cx, |w, window, cx| {
        w.toggle_preview(window, cx);
        assert!(w.editor().is_some());
    });
}
