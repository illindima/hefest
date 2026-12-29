use super::*;

#[gpui::test]
fn the_search_keeps_its_tabs_and_what_is_typed(cx: &mut TestAppContext) {
    let (view, _) = edited("tabs", cx);
    let mut cx = window(cx);
    cx.simulate_keystrokes("cmd-shift-p");
    cx.simulate_input("їжа");
    let place = |cx: &mut VisualTestContext| cx.debug_bounds("search-All").unwrap();
    let before = place(&mut cx);
    cx.simulate_keystrokes("tab");
    let typed = |cx: &mut VisualTestContext| {
        view.read_with(cx, |w, cx| {
            let popup = w.search.popup.is_some();
            assert_ne!(popup, w.picker.is_some());
            popup.then(|| w.search.input.read(cx).text().to_string())
        })
    };
    assert_eq!(typed(&mut cx).as_deref(), Some("їжа"));
    assert_eq!(place(&mut cx), before);
    // Typing goes on after it.
    cx.simulate_input("к");
    assert_eq!(typed(&mut cx).as_deref(), Some("їжак"));
    cx.simulate_keystrokes("alt-m tab");
    assert!(typed(&mut cx).is_some());
    // Around and back.
    cx.simulate_keystrokes("tab");
    assert_eq!(typed(&mut cx), None);
    assert_eq!(place(&mut cx), before);
    press("search-Text", &mut cx);
    assert_eq!(typed(&mut cx).as_deref(), Some("їжак"));
    press("search-Files", &mut cx);
    cx.simulate_keystrokes("escape");
    cx.simulate_input("y");
    view.read_with(&cx, |w, cx| {
        let text = w.editor().unwrap().read(cx).doc().text().to_string();
        assert_eq!(text, "xyone\n");
    });
}

#[gpui::test]
fn a_search_goes_on_in_a_tab_of_its_own(cx: &mut TestAppContext) {
    let (view, file) = edited("search-tab", cx);
    let dir = file.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("c.txt"), "one\ntwo one\n").unwrap();
    view.update(cx, |w, _| {
        w.index = hefest_fs::scan(&Places::one(dir.clone()));
    });
    let mut cx = window(cx);
    let cx = &mut cx;
    let tab = |cx: &mut VisualTestContext| {
        view.read_with(cx, |w, _| match w.current() {
            Some(Item::Search(v)) => v.clone(),
            _ => panic!("no search in front"),
        })
    };
    // From the popup, with what it looks for.
    cx.simulate_keystrokes("cmd-shift-f");
    cx.simulate_input("two");
    settle_search(cx);
    cx.simulate_keystrokes("cmd-enter");
    settle_search(cx);
    view.read_with(cx, |w, _| assert!(w.search.popup.is_none()));
    let first = tab(cx);
    first.read_with(cx, |v, cx| {
        assert_eq!(v.name(cx), "two");
        assert_eq!(v.search.near().unwrap().rel, "c.txt");
    });
    assert!(cx.debug_bounds("found-1").is_some());
    // Another one in the popup leaves it as it is.
    cx.simulate_keystrokes("cmd-shift-f cmd-a");
    cx.simulate_input("one");
    settle_search(cx);
    cx.simulate_keystrokes("escape");
    first.read_with(cx, |v, cx| assert_eq!(v.name(cx), "two"));
    // From a search the key opens a new one, from elsewhere it goes to the last.
    cx.simulate_keystrokes("cmd-alt-shift-f");
    cx.simulate_input("one");
    settle_search(cx);
    let second = tab(cx);
    assert_ne!(first, second);
    second.read_with(cx, |v, _| assert!(v.search.rows.len() >= 3));
    // Opened beside it, it stays in view.
    let before = view.read_with(cx, |w, _| w.main_panes());
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();
    view.read_with(cx, |w, _| {
        assert_eq!(w.main_panes(), before + 1);
        assert!(matches!(w.current(), Some(Item::Editor(_))));
        assert!(w.is_shown(&Item::Search(second.clone())));
    });
    cx.simulate_keystrokes("cmd-alt-shift-f");
    assert!(tab(cx) == second || tab(cx) == first);
}

#[gpui::test]
fn the_rail_opens_a_search_in_a_pane(cx: &mut TestAppContext) {
    let (view, _) = edited("rail", cx);
    let mut cx = window(cx);
    with_menu(&view, &mut cx);
    let at = cx.debug_bounds("rail-search").unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::default());
    cx.run_until_parked();
    let open = |cx: &VisualTestContext| {
        view.read_with(cx, |w, cx| {
            use crate::frame::side::Section;
            assert!(w.search.popup.is_none() && w.section != Section::Search);
            assert!(matches!(w.current(), Some(crate::panes::Item::Search(_))));
            assert!(w.section_state(Section::Search, cx).0);
            w.search_tabs().len()
        })
    };
    assert_eq!(open(&cx), 1);
    // Clicked again, or from a file, it is still that one.
    cx.simulate_click(at, gpui::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(open(&cx), 1);
    // What was kept of a search has a button of its own.
    assert!(cx.debug_bounds("rail-kept results").is_none());
    view.update(&mut cx, |w, cx| {
        w.search.popup = None;
        w.search.found = vec![("a.rs".into(), Vec::new())];
        cx.notify();
    });
    cx.run_until_parked();
    let at = cx.debug_bounds("rail-kept results").unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::default());
    cx.run_until_parked();
    view.read_with(&cx, |w, _| {
        assert!(w.side_shown() && w.section == crate::frame::side::Section::Search);
    });
}

#[gpui::test]
fn everything_includes_the_text_of_files(cx: &mut TestAppContext) {
    let (view, file) = edited("texts", cx);
    let mut cx = window(cx);
    let dir = file.parent().unwrap();
    std::fs::write(dir.join("b.txt"), "zero\n  the anvil rings\n").unwrap();
    // Has the letters in its name, but not the word.
    std::fs::write(dir.join("a-n-v-i-l.txt"), "").unwrap();
    view.update_in(&mut cx, |w, _, _| {
        w.index = hefest_fs::scan(&Places::one(dir.into()))
    });
    cx.simulate_modifiers_change(gpui::Modifiers::shift());
    cx.simulate_modifiers_change(gpui::Modifiers::default());
    cx.simulate_modifiers_change(gpui::Modifiers::shift());
    cx.simulate_input("anvil");
    settle_search(&mut cx);
    // No file or command is called just that: the line is first.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    view.read_with(&cx, |w, cx| {
        assert!(w.picker.is_none());
        let e = w.editor().unwrap().read(cx);
        assert_eq!(e.path(), Some(&dir.join("b.txt")));
        assert_eq!(e.place(), (1, 6));
    });
}

#[gpui::test]
fn find_shows_hits_and_goes_to_one(cx: &mut TestAppContext) {
    let (view, _) = edited("find", cx);
    let mut cx = window(cx);
    cx.simulate_keystrokes("end enter");
    cx.simulate_input("two one");
    cx.simulate_keystrokes("cmd-shift-f alt-f");
    cx.simulate_input("ONe");
    let rows = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        view.read_with(cx, |w, _| w.search.rows.len())
    };
    // A capital makes case matter.
    assert_eq!(rows(&mut cx), 0);
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("one");
    // The file as edited, not as saved.
    assert_eq!(rows(&mut cx), 2);
    cx.simulate_keystrokes("down enter");
    view.read_with(&cx, |w, cx| {
        assert!(w.search.popup.is_none());
        assert_eq!(w.editor().unwrap().read(cx).place(), (1, 4));
    });
    // The results stay for the side panel, each file above its hits.
    assert_eq!(rows(&mut cx), 3);
}

/// The popup covers what was asked for after it, so it goes.
#[gpui::test]
fn another_place_puts_the_popup_away(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    view.update_in(cx, |w, window, cx| w.open_find(window, cx));
    cx.simulate_keystrokes("cmd-alt-w");
    cx.run_until_parked();
    view.read_with(cx, |w, _| {
        assert!(w.search.popup.is_none());
        assert!(w.side_shown() && w.section == Section::Trees);
    });
    cx.simulate_keystrokes("cmd-shift-p");
    assert!(view.read_with(cx, |w, _| w.picker.is_some()));
    cx.simulate_keystrokes("cmd-shift-h");
    cx.run_until_parked();
    view.read_with(cx, |w, _| {
        assert!(w.picker.is_none());
        assert!(matches!(w.current(), Some(Item::Log(_))));
    });
}
