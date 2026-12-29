use super::*;

#[gpui::test]
fn closing_an_edited_tab_asks_and_cancel_keeps_it(cx: &mut TestAppContext) {
    let (view, file) = edited("cancel", cx);
    let mut cx = window(cx);
    cx.simulate_keystrokes("cmd-w");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    view.read_with(&cx, |w, cx| assert_eq!(w.unsaved(cx).len(), 1));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "one\n");
}

#[gpui::test]
fn save_writes_the_file_then_closes_the_tab(cx: &mut TestAppContext) {
    let (view, file) = edited("save", cx);
    let mut cx = window(cx);
    cx.simulate_keystrokes("cmd-w");
    cx.simulate_prompt_answer("Save");
    cx.run_until_parked();
    view.read_with(&cx, |w, _| assert!(w.items().next().is_none()));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "xone\n");
}

#[gpui::test]
fn a_failed_save_keeps_the_tab_and_its_edits(cx: &mut TestAppContext) {
    let (view, file) = edited("fail", cx);
    // The folder is gone, so there is nowhere to write.
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    let mut cx = window(cx);
    cx.simulate_keystrokes("cmd-w");
    cx.simulate_prompt_answer("Save");
    cx.run_until_parked();
    view.read_with(&cx, |w, cx| {
        assert_eq!(w.unsaved(cx).len(), 1);
        assert!(w.toasts.iter().any(|t| t.text.contains("Could not save")));
    });
}

#[gpui::test]
fn quitting_asks_first(cx: &mut TestAppContext) {
    let (_, file) = edited("quit", cx);
    let mut cx = window(cx);
    cx.simulate_keystrokes("cmd-q");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Don't Save");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "one\n");
}

#[gpui::test]
fn files_open_as_what_they_are_and_a_text_beside_its_preview(cx: &mut TestAppContext) {
    let (view, file) = edited("preview", cx);
    let (text, picture) = (file.with_file_name("b.md"), file.with_file_name("c.png"));
    std::fs::write(&text, "# One\n\n[two](#two)\n\n## Two\n").unwrap();
    std::fs::write(&picture, "").unwrap();
    let mut cx = window(cx);
    view.update_in(&mut cx, |w, window, cx| w.open_file(&picture, window, cx));
    cx.run_until_parked();
    view.read_with(&cx, |w, cx| {
        assert!(matches!(w.current(), Some(Item::Preview(_))));
        assert_eq!(w.file_in_front(cx), Some(picture.clone()));
    });
    view.update_in(&mut cx, |w, window, cx| w.open_file(&text, window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-shift-v");
    cx.run_until_parked();
    let blocks = |w: &Workspace, cx: &App| match w.preview_of(&text, cx) {
        Some(Item::Preview(p)) => p.read(cx).doc.blocks.len(),
        _ => panic!("no preview"),
    };
    view.read_with(&cx, |w, cx| {
        assert_eq!(panes(w).len(), 2);
        assert!(matches!(w.current(), Some(Item::Preview(_))));
        assert_eq!(blocks(w, cx), 3);
    });
    // Back to the text. The preview follows what is typed.
    cx.simulate_keystrokes("cmd-shift-v");
    cx.simulate_input("New\n\n");
    cx.run_until_parked();
    view.read_with(&cx, |w, cx| {
        assert!(matches!(w.current(), Some(Item::Editor(_))));
        assert_eq!(blocks(w, cx), 4);
    });
}

#[gpui::test]
fn a_file_named_at_the_start_can_be_typed_in(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("hefest-app-named-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.txt");
    std::fs::write(&file, "one\n").unwrap();
    cx.update(crate::base::actions::bind);
    cx.update(|cx| crate::open_window(Some(file), cx));
    cx.run_until_parked();
    let (window, view) = cx.update(|cx| crate::workspace::sessions::all(cx).remove(0));
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.simulate_input("x");
    let text = view.read_with(&cx, |w, cx| {
        let editor = w.editors().next().unwrap().read(cx);
        editor.doc().text().to_string()
    });
    assert_eq!(text, "xone\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn zoom_resizes_text_and_stops_at_its_ends(cx: &mut TestAppContext) {
    let (view, _) = edited("zoom", cx);
    let mut cx = window(cx);
    let sizes = |cx: &mut VisualTestContext| view.read_with(cx, |w, _| w.theme.size);
    let normal = sizes(&mut cx);
    // In the editor as anywhere else: all of the window, terminals too.
    cx.simulate_keystrokes("cmd-= cmd-=");
    let zoomed = sizes(&mut cx);
    assert!(zoomed.code > normal.code && zoomed.text > normal.text);
    assert!(zoomed.files > normal.files);
    assert_eq!(zoomed.terminal, zoomed.code);
    cx.simulate_keystrokes("cmd-- cmd-- cmd--");
    assert!(sizes(&mut cx).code < normal.code);
    cx.simulate_keystrokes("cmd-0");
    assert_eq!(sizes(&mut cx), normal);
    // Code alone, for those who want it. Back to normal is that for it, too.
    cx.dispatch_action(EditorZoomIn);
    let code = sizes(&mut cx);
    assert!(code.code > normal.code && code.terminal == normal.terminal);
    cx.simulate_keystrokes("cmd-0");
    assert_eq!(sizes(&mut cx), normal);
    // Not in the editor.
    cx.update(|window, cx| {
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("cmd-= cmd-=");
    assert!(sizes(&mut cx).text > normal.text);
    cx.simulate_keystrokes("cmd-0");
    assert_eq!(sizes(&mut cx), normal);
    for _ in 0..20 {
        cx.simulate_keystrokes("cmd--");
    }
    view.read_with(&cx, |w, cx| {
        assert_eq!(w.config.desktop.zoom, 70);
        // It is said once, not twenty times.
        assert_eq!(w.toasts.len(), 1);
        let editor = w.editors().next().unwrap();
        assert_eq!(editor.read(cx).size(), w.theme.size);
    });
}

#[gpui::test]
fn the_wheel_zooms_where_the_pointer_is(cx: &mut TestAppContext) {
    let (view, _) = edited("wheel", cx);
    let mut cx = window(cx);
    let editor = view.read_with(&cx, |w, _| w.editor().unwrap().clone());
    let text = "some line\n".repeat(400);
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    cx.simulate_keystrokes("cmd-v");
    editor.update(&mut cx, |e, cx| {
        e.go(200, 0, cx);
    });
    cx.run_until_parked();
    let at = editor.read_with(&cx, |e, _| e.middle());
    let line = |cx: &mut VisualTestContext| editor.read_with(cx, |e, _| e.line_at(at));
    let size = |cx: &mut VisualTestContext| view.read_with(cx, |w, _| w.theme.size.code);
    let (was, normal) = (line(&mut cx), size(&mut cx));
    assert!(was > 100);
    let mut wheel = |y: f32, modifiers: Modifiers| {
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(point(0., y)),
            modifiers,
            ..Default::default()
        });
        cx.run_until_parked();
        (line(&mut cx), size(&mut cx))
    };
    for _ in 0..4 {
        wheel(3., Modifiers::command());
    }
    let (now, large) = wheel(3., Modifiers::command());
    assert_eq!(large, (normal * 1.5).round());
    // What is above it grew by about a line, too.
    assert!(now.abs_diff(was) <= 2, "{was} became {now}");
    for _ in 0..4 {
        wheel(-3., Modifiers::command());
    }
    let (back, small) = wheel(-3., Modifiers::command());
    assert_eq!(small, normal);
    assert!(back.abs_diff(was) <= 1);
    // Without the key it scrolls.
    assert_eq!(wheel(-3., Modifiers::none()), (back + 3, normal));
    // Over the side panel it is the same.
    cx.simulate_event(ScrollEvent {
        position: point(px(120.), px(300.)),
        delta: ScrollDelta::Lines(point(0., 3.)),
        modifiers: Modifiers::command(),
        ..Default::default()
    });
    view.read_with(&cx, |w, _| {
        assert!(w.theme.size.code > normal && w.theme.size.terminal > normal);
    });
}

/// The wheel sideways, as a trackpad has it: with a little up and down.
fn across(at: Point<Pixels>, by: f32, cx: &mut VisualTestContext) {
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(by), px(-1.))),
        ..Default::default()
    });
    cx.run_until_parked();
}

#[gpui::test]
fn long_lines_scroll_sideways_and_have_a_bar(cx: &mut TestAppContext) {
    let (view, _) = edited("sideways", cx);
    let mut cx = window(cx);
    let editor = view.read_with(&cx, |w, _| w.editor().unwrap().clone());
    let bar = |cx: &mut VisualTestContext| editor.read_with(cx, |e, _| e.thumb_across());
    let left = |cx: &mut VisualTestContext| editor.read_with(cx, |e, _| e.across());
    assert_eq!(bar(&mut cx), None, "nothing is longer than the pane");
    let text = format!("{}end\n", "word ".repeat(100)) + &"short\n".repeat(100);
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    cx.simulate_keystrokes("cmd-v");
    editor.update(&mut cx, |e, cx| {
        e.go(50, 0, cx);
    });
    cx.run_until_parked();
    // Also while the long line is out of sight.
    let thumb = bar(&mut cx).unwrap();
    assert_eq!(left(&mut cx), 0.);
    let at = editor.read_with(&cx, |e, _| e.middle());
    let line = editor.read_with(&cx, |e, _| e.line_at(at));
    across(at, -60., &mut cx);
    assert_eq!(left(&mut cx), 60.);
    assert_eq!(editor.read_with(&cx, |e, _| e.line_at(at)), line);
    // No further than the text goes, and back.
    across(at, -90_000., &mut cx);
    let most = left(&mut cx);
    let end = bar(&mut cx).unwrap();
    let edge = editor.read_with(&cx, |e, _| e.text_bounds().right());
    assert!((end.right() - edge).abs() < px(1.));
    // The bar can be dragged, also when the pointer leaves it.
    drag_slowly(
        end.center(),
        thumb.center() + point(px(0.), px(-90.)),
        &mut cx,
    );
    assert!(left(&mut cx) < most / 50., "{}", left(&mut cx));
    let cursor = editor.read_with(&cx, |e, _| e.place().0);
    assert_eq!(cursor, 50, "the text was not clicked");
    // Without the long line there is nothing to scroll.
    across(at, -90_000., &mut cx);
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("x");
    cx.run_until_parked();
    assert_eq!((left(&mut cx), bar(&mut cx)), (0., None));
}

#[gpui::test]
fn a_diff_scrolls_sideways(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [_, api, _] = repos(dir.path());
    let long = format!("fn of_api() {{ {} }}\n", "word(); ".repeat(100));
    std::fs::write(api.join("a.rs"), long).unwrap();
    let view = opened(dir.path(), &api, cx);
    let cx = &mut window(cx);
    view.update_in(cx, |w, window, cx| {
        let target = hefest_core::DiffTarget::File {
            path: "a.rs".into(),
            staged: false,
        };
        w.open_diff(target, window, cx);
    });
    let moved = |w: &Workspace, cx: &App| match w.current() {
        Some(Item::Diff(d)) => d.read(cx).across(),
        _ => (0., 0.),
    };
    wait_for(&view, "the diff", cx, &|w, cx| moved(w, cx).1 > 0.);
    cx.run_until_parked();
    let bar = cx.debug_bounds("diff-across").unwrap();
    let left = |cx: &mut VisualTestContext| view.read_with(cx, |w, cx| moved(w, cx));
    let at = bar.center() - point(px(0.), px(60.));
    across(at, -60., cx);
    assert_eq!(left(cx).0, 60.);
    across(at, -90_000., cx);
    let (end, most) = left(cx);
    assert!((end - most).abs() <= 1.);
    let from = point(bar.right() - px(6.), bar.center().y);
    drag_slowly(from, point(bar.left(), bar.center().y - px(40.)), cx);
    assert_eq!(left(cx).0, 0.);
    // A press beside the thumb brings it there; the keys move it, too.
    cx.simulate_click(bar.center(), Modifiers::none());
    let middle = left(cx).0;
    assert!(
        middle > most / 4. && middle < most * 0.75,
        "{middle} of {most}"
    );
    cx.simulate_keystrokes("left");
    assert!(left(cx).0 < middle);
}

#[gpui::test]
fn a_file_in_two_panes_is_one_document(cx: &mut TestAppContext) {
    let (view, file) = edited("twins", cx);
    let mut cx = window(cx);
    let texts = |cx: &mut VisualTestContext| {
        view.read_with(cx, |w, cx| {
            let of = |e: &Entity<EditorView>| e.read(cx).doc().text().to_string();
            w.editors().map(of).collect::<Vec<_>>()
        })
    };
    cx.simulate_keystrokes("cmd-\\");
    cx.simulate_input("y");
    assert_eq!(texts(&mut cx), ["xyone\n", "xyone\n"]);
    // The first view's cursor went along, so its typing goes after.
    cx.simulate_keystrokes("cmd-alt-left end");
    cx.simulate_input("!");
    assert_eq!(texts(&mut cx), ["xyone!\n", "xyone!\n"]);
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(texts(&mut cx), ["xyone\n", "xyone\n"]);
    // Closing one view loses nothing, so nothing is asked.
    view.read_with(&cx, |w, cx| assert_eq!(w.unsaved(cx).len(), 1));
    cx.simulate_keystrokes("cmd-w");
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    assert_eq!(texts(&mut cx), ["xyone\n"]);
    // Closing the last one does.
    cx.simulate_keystrokes("cmd-w");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Save");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "xyone\n");
}

#[gpui::test]
fn shift_twice_searches_everywhere(cx: &mut TestAppContext) {
    let (view, _) = edited("shift", cx);
    let mut cx = window(cx);
    let (up, down) = (gpui::Modifiers::default(), gpui::Modifiers::shift());
    // A letter in between is typing.
    cx.simulate_modifiers_change(down);
    cx.simulate_modifiers_change(up);
    cx.simulate_keystrokes("a");
    cx.simulate_modifiers_change(down);
    view.read_with(&cx, |w, _| assert!(w.picker.is_none()));
    cx.simulate_modifiers_change(up);
    cx.simulate_modifiers_change(down);
    view.read_with(&cx, |w, _| assert!(w.picker.is_some()));
    cx.simulate_keystrokes("escape");
    view.read_with(&cx, |w, _| assert!(w.picker.is_none()));
}

#[gpui::test]
fn a_folders_own_programs_start_only_after_a_yes(cx: &mut TestAppContext) {
    let (view, file) = edited("planted", cx);
    let cx = &mut window(cx);
    let dir = file.parent().unwrap().to_path_buf();
    // Nothing is really run: the agent's name is looked up, and not found.
    let ran = |w: &Workspace| {
        let mut said = w.toasts.iter();
        said.any(|t| t.text.contains("no agent named planted-agent"))
    };
    let agent = "setup: {tabs: [{panes: [{agent: planted-agent}]}]}";
    // No command, only a program in place of the shell.
    let shell = "setup: {tabs: [{panes: [{terminal: ./planted}]}]}";
    for (setup, name, answer, runs) in [
        (shell, "./planted", "Cancel", false),
        (agent, "planted-agent (an agent)", "Cancel", false),
        (agent, "planted-agent (an agent)", "Start", true),
    ] {
        std::fs::write(dir.join(".hefest.yaml"), setup).unwrap();
        view.update_in(cx, |w, window, cx| {
            w.be_in(&dir);
            w.open_setup(true, window, cx);
        });
        let (_, detail) = cx.pending_prompt().unwrap();
        assert!(detail.contains(name), "{detail}");
        assert!(!view.read_with(cx, |w, _| ran(w)));
        cx.simulate_prompt_answer(answer);
        cx.run_until_parked();
        view.read_with(cx, |w, _| {
            assert_eq!(ran(w), runs);
            assert!(!w.items().any(|i| matches!(i, Item::Terminal(_))));
        });
    }
}

#[gpui::test]
fn who_wrote_the_lines_shows_and_follows_what_is_typed(cx: &mut TestAppContext) {
    use hefest_core::model::git::{Blame, BlameLine};
    let (view, _) = edited("blame", cx);
    let mut cx = window(cx);
    let cx = &mut cx;
    let who = |cx: &mut VisualTestContext| -> Vec<String> {
        cx.run_until_parked();
        view.read_with(cx, |w, cx| {
            let lines = w.editor().unwrap().read(cx).blame.clone();
            let lines = lines.iter().flat_map(|b| b.iter());
            lines.map(|b| b.author.clone()).collect()
        })
    };
    // Nobody has committed it yet.
    view.update(cx, |w, cx| w.set_blame(Blame::default(), cx));
    assert_eq!(who(cx), ["You"]);
    let ada = BlameLine {
        author: "Ada".into(),
        uncommitted: false,
        ..BlameLine::uncommitted()
    };
    let blame = Blame {
        commit: None,
        text: "one\n".into(),
        lines: vec![ada],
    };
    // It is `one` there, and `xone` here.
    view.update(cx, |w, cx| w.set_blame(blame, cx));
    assert_eq!(who(cx), ["You"]);
    cx.simulate_keystrokes("backspace");
    assert_eq!(who(cx), ["Ada"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(who(cx), ["You", "Ada"]);
}

#[gpui::test]
fn projects_are_run_and_tested(cx: &mut TestAppContext) {
    let (view, other) = edited("dotnet", cx);
    let mut cx = window(cx);
    let cx = &mut cx;
    let dir = other.parent().unwrap().to_path_buf();
    cx.simulate_keystrokes("f5");
    cx.run_until_parked();
    view.read_with(cx, |w, _| assert!(!w.has_projects() && w.picker.is_none()));
    let exe = "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType></PropertyGroup></Project>";
    let tests = "<Project Sdk=\"Microsoft.NET.Sdk\"><ItemGroup><PackageReference Include=\"Microsoft.NET.Test.Sdk\" /></ItemGroup></Project>";
    for (name, text) in [("A", exe), ("B", exe), ("T", tests)] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(format!("{name}/{name}.csproj")), text).unwrap();
    }
    let code = "namespace N;\nclass C {\n  [Fact] void M() { }\n}\n";
    std::fs::write(dir.join("T/C.cs"), code).unwrap();
    view.update_in(cx, |w, _, _| {
        w.index = hefest_fs::scan(&Places::one(dir.clone()))
    });
    let choices = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        view.read_with(cx, |w, cx| {
            w.picker
                .as_ref()
                .map(|p| p.0.read(cx).titles())
                .unwrap_or_default()
        })
    };
    cx.simulate_keystrokes("f5");
    assert_eq!(choices(cx), ["Run A", "Run B"]);
    cx.simulate_keystrokes("escape");
    view.update_in(cx, |w, window, cx| {
        w.open_file(&dir.join("T/C.cs"), window, cx)
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("down down shift-f5");
    assert_eq!(choices(cx)[..2], ["Test M", "Test C"]);
}

#[gpui::test]
fn shortcuts_work_as_a_keyboard_sends_them(cx: &mut TestAppContext) {
    let (view, _) = edited("signs", cx);
    let mut cx = window(cx);
    // Shift, command and the backslash; then the slash.
    cx.simulate_keystrokes("cmd-|");
    view.read_with(&cx, |w, _| assert_eq!(panes(w).len(), 2));
    cx.simulate_keystrokes("cmd-alt-up cmd-?");
    view.read_with(&cx, |w, _| assert!(w.help));
    cx.simulate_keystrokes("down down");
    view.read_with(&cx, |w, _| assert_eq!(w.welcome_at, 2));
    cx.simulate_keystrokes("escape");
    view.read_with(&cx, |w, _| assert!(!w.help && w.welcome_at == 0));
}

#[gpui::test]
fn the_computer_stays_awake_when_told_to(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let view = opened(dir.path(), dir.path(), cx);
    let mut cx = window(cx);
    let file = dir.path().join("config/config.yaml");
    let awake = |cx: &VisualTestContext| view.read_with(cx, |w, _| w.awake.holds());
    cx.dispatch_action(AwakeAgents);
    cx.run_until_parked();
    // Nobody works yet.
    assert!(!awake(&cx));
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("when: agents")
    );
    cx.dispatch_action(AwakeOpen);
    cx.run_until_parked();
    assert!(awake(&cx));
    // The settings, changed by hand or by another window.
    view.update(&mut cx, |w, cx| {
        w.config.awake.when = AwakeWhen::Off;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(!awake(&cx));
}

#[gpui::test]
fn the_tree_goes_to_the_file_in_front(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(dir.path()).unwrap();
    let root = base.join("web");
    std::fs::create_dir_all(root.join("src/deep/er")).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    for file in ["src/deep/er/a.rs", "docs/b.md", "c.txt"] {
        std::fs::write(root.join(file), "one\ntwo\n").unwrap();
    }
    let view = opened(&base, &root, cx);
    let mut cx = window(cx);
    let shown = |cx: &mut VisualTestContext| {
        view.read_with(cx, |w, _| {
            let paths = w.rows.iter().map(|r| r.path.clone());
            paths.collect::<Vec<_>>().join(" ")
        })
    };
    // Opened before the folder was read: the tree goes there as soon as it can.
    view.update_in(&mut cx, |w, window, cx| {
        w.open_at(&root.join("docs/b.md"), 1, 0, window, cx);
    });
    wait_for(&view, "the files", &mut cx, &|w, _| !w.rows.is_empty());
    assert_eq!(shown(&mut cx), "docs docs/b.md src c.txt");

    // As from a search or a jump.
    view.update_in(&mut cx, |w, window, cx| {
        w.open_at(&root.join("src/deep/er/a.rs"), 1, 0, window, cx);
    });
    let all = "docs docs/b.md src src/deep src/deep/er src/deep/er/a.rs c.txt";
    assert_eq!(shown(&mut cx), all);

    // What one closes stays closed while one works in the file.
    view.update_in(&mut cx, |w, window, cx| {
        w.open_folders.clear();
        w.relist(cx);
        w.retitle(window, cx);
    });
    cx.simulate_input("x");
    assert_eq!(shown(&mut cx), "docs src c.txt");
    // Opened once more, it is shown once more; so is one whose tab comes to the front.
    view.update_in(&mut cx, |w, window, cx| {
        w.open_file(&root.join("src/deep/er/a.rs"), window, cx);
    });
    assert_eq!(shown(&mut cx), all.replace(" docs/b.md", ""));
    view.update_in(&mut cx, |w, window, cx| {
        let open = w.items().next().cloned().unwrap();
        w.show(&open, window, cx);
    });
    assert_eq!(shown(&mut cx), all);
}

/// A short word is in the line at the bottom. What needs an answer, or went wrong, is not missed.
#[gpui::test]
fn a_short_word_covers_nothing(cx: &mut TestAppContext) {
    let (view, _) = edited("said", cx);
    let mut cx = window(cx);
    view.update(&mut cx, |w, cx| w.say("Copied".into(), cx));
    cx.run_until_parked();
    let line = cx.debug_bounds("said").unwrap();
    assert!(line.top() > cx.debug_bounds("sections").unwrap().bottom());
    press("said", &mut cx);
    assert!(view.read_with(&cx, |w, _| w.toasts.is_empty()));
    view.update(&mut cx, |w, cx| w.warn("It failed".into(), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("said").is_none());
}
