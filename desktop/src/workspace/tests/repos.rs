use super::*;

#[gpui::test]
fn worktrees_have_a_panel(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    git(
        &web,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "cart",
            "../web.worktrees/cart",
        ],
    );
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    with_menu(&view, cx);
    view.update_in(cx, |w, _, cx| {
        w.trusts.say(&web, true).unwrap();
        w.find_repo_of(&web, cx);
    });
    cx.run_until_parked();
    let click = |what: &'static str, cx: &mut VisualTestContext| {
        let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"));
        cx.simulate_click(at.center(), Modifiers::default());
        cx.run_until_parked();
    };
    click("rail-worktrees", cx);
    wait_for(&view, "the worktrees", cx, &|w, cx| {
        let board = w.board.as_ref().map(|b| b.read(cx));
        let known = board.and_then(|b| b.repos.first()?.trees.as_ref()?.as_ref().ok());
        known.is_some_and(|r| r.trees.len() == 2)
    });
    cx.run_until_parked();
    view.read_with(cx, |w, _| {
        assert!(w.side_shown() && w.section == Section::Trees);
        // Nothing opened over the files.
        assert!(w.items().next().is_none());
    });
    assert!(cx.debug_bounds("tree-cart").is_some());
    click("tree-web", cx);
    view.read_with(cx, |w, cx| {
        assert_eq!(w.board.as_ref().unwrap().read(cx).open.len(), 1);
    });
    // The large view is one click away, and knows the same.
    click("trees-large", cx);
    view.read_with(cx, |w, _| {
        assert!(matches!(w.current(), Some(Item::Board(b)) if Some(b) == w.board.as_ref()));
    });
    click("rail-worktrees", cx);
    view.read_with(cx, |w, _| assert!(!w.side_shown()));
}

#[gpui::test]
fn a_task_from_its_title_to_its_worktree(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    view.update_in(cx, |w, window, cx| {
        w.trusts.say(&web, true).unwrap();
        w.find_repo_of(&web, cx);
        w.show_section(Section::Tasks, window, cx);
    });
    cx.run_until_parked();
    let click = |what: &'static str, cx: &mut gpui::VisualTestContext| {
        let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"));
        cx.simulate_click(at.center(), gpui::Modifiers::default());
        cx.run_until_parked();
    };
    click("new-ticket-0", cx);
    cx.simulate_input("Cart forgets items");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let file = web.join(".hefest/tasks/cart-forgets-items.md");
    let text = || std::fs::read_to_string(&file).unwrap();
    assert!(text().contains("status: todo"));
    view.read_with(cx, |w, _| {
        assert!(matches!(w.current(), Some(Item::Ticket(_))))
    });
    // What it is about can be written at once.
    assert!(cx.debug_bounds("ticket-save").is_some());
    click("ticket-cancel", cx);
    // Its page and its row change the same file.
    let pick = |title: &str, cx: &mut gpui::VisualTestContext| {
        view.update_in(cx, |w, window, cx| {
            let (_, menu) = w.menu.take().unwrap();
            let titles: Vec<_> = menu.iter().map(|c| c.title.clone()).collect();
            let one = menu.iter().find(|c| c.title == title);
            let one = one.unwrap_or_else(|| panic!("{title} is not in {titles:?}"));
            (one.run.clone())(w, window, cx);
        });
        cx.run_until_parked();
    };
    click("ticket-status", cx);
    pick("In progress", cx);
    assert!(text().contains("status: doing"));
    click("stage-cart-forgets-items", cx);
    pick("To do", cx);
    assert!(text().contains("status: todo"));
    // Its title and its description can be changed as often as one likes.
    let writes = |cx: &mut gpui::VisualTestContext| cx.debug_bounds("ticket-save").is_some();
    let unsaved =
        |cx: &mut gpui::VisualTestContext| view.read_with(cx, |w, cx| !w.unsettled(cx).is_empty());
    click("ticket-edit", cx);
    cx.simulate_input("Only in Safari");
    assert!(unsaved(cx));
    cx.simulate_keystrokes("escape");
    assert!(writes(cx), "escape drops nothing");
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();
    assert!(text().contains("# Cart forgets items\n\nOnly in Safari\n"));
    assert!(!writes(cx) && !unsaved(cx));
    click("ticket-title", cx);
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("The cart forgets");
    cx.simulate_keystrokes("enter cmd-a");
    cx.simulate_input("In every browser");
    // What somebody else writes meanwhile is not written over.
    let mine = text();
    std::fs::write(&file, mine.replace("Only", "Not only")).unwrap();
    click("ticket-save", cx);
    assert!(writes(cx) && text().contains("Not only in Safari"));
    std::fs::write(&file, mine).unwrap();
    // Closing it asks.
    cx.simulate_keystrokes("cmd-w");
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(unsaved(cx));
    cx.simulate_keystrokes("cmd-s");
    cx.run_until_parked();
    assert!(text().contains("# The cart forgets\n\nIn every browser\n"));
    click("ticket-edit", cx);
    cx.simulate_input("!");
    click("ticket-cancel", cx);
    assert!(!text().contains('!') && !writes(cx));
    // Somebody works on it: the branch has its name.
    click("ticket-start", cx);
    pick("Only make a worktree", cx);
    wait_for(&view, "the worktree", cx, &|w, _| {
        w.tickets.works_on("cart-forgets-items")
    });
    // It is trusted like the repository. Found again, it keeps what was said about it.
    let kept = trust::file(&dir.path().join("data"));
    let tree = web
        .with_file_name("web.worktrees")
        .join("cart-forgets-items");
    assert_eq!(trust::answer(&kept, &tree), Some(true));
    trust::keep(&kept, &tree, false).unwrap();
    view.update(cx, |w, _| {
        w.toasts.clear();
        w.config.agents.claude = "/no/such/claude".into();
    });
    click("ticket-start", cx);
    pick("Claude in its worktree", cx);
    wait_for(&view, "the worktree again", cx, &|w, _| {
        w.toasts
            .iter()
            .any(|t| t.text.starts_with("Claude Code was not found"))
    });
    assert_eq!(trust::answer(&kept, &tree), Some(false));
    // What is done is out of the way.
    click("stage-cart-forgets-items", cx);
    pick("Done", cx);
    assert!(text().contains("status: done"));
    assert!(cx.debug_bounds("stage-cart-forgets-items").is_none());
    click("ticket-more", cx);
    pick("Delete…", cx);
    cx.simulate_prompt_answer("Delete");
    cx.run_until_parked();
    assert!(!file.exists());
    view.read_with(cx, |w, _| assert!(w.items().next().is_none()));
}

#[gpui::test]
fn two_repositories_in_one_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [web, api, _] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    let rows = |w: &Workspace| w.rows.iter().map(|r| r.path.clone()).collect::<Vec<_>>();
    view.read_with(cx, |w, _| assert_eq!(rows(w), ["a.rs", "new.rs"]));
    view.update_in(cx, |w, window, cx| {
        w.trusts.say(&web, true).unwrap();
        w.find_repo_of(&web, cx);
        w.add_folder(&api, window, cx);
    });
    assert!(cx.pending_prompt().unwrap().0.contains("api"));
    cx.simulate_prompt_answer("Trust");
    cx.run_until_parked();
    view.read_with(cx, |w, _| {
        let all = [
            "web",
            "web/a.rs",
            "web/new.rs",
            "api",
            "api/a.rs",
            "api/new.rs",
        ];
        assert_eq!(rows(w), all);
        assert_eq!(w.project().as_deref(), Some("web + api"));
        assert_eq!(labels(w), ["web", "api"]);
        assert_eq!(w.branch_label().as_deref(), Some("web"));
        for new in ["web/new.rs", "api/new.rs"] {
            assert!(w.change_of(new).is_some(), "{new}");
        }
    });
    // A name in one is defined in the other.
    let from = web.join("new.rs");
    view.update_in(cx, |w, window, cx| {
        w.open_file(&from, window, cx);
        w.search_definition("of_api".into(), (from.clone(), 0, 14), cx);
    });
    wait_for(&view, "the definition", cx, &|w, cx| {
        w.file_in_front(cx) == Some(api.join("a.rs"))
    });
    // The repository follows the file, and what is done stays with it.
    view.update_in(cx, |w, window, cx| {
        assert_eq!(w.branch_label().as_deref(), Some("api"));
        w.show_section(Section::Git, window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("Add main");
    view.update_in(cx, |w, window, cx| w.commit(window, cx));
    cx.run_until_parked();
    assert_eq!(git(&api, &["log", "-1", "--format=%s"]).trim(), "Add main");
    assert_eq!(git(&web, &["log", "-1", "--format=%s"]).trim(), "Begin web");
    view.read_with(cx, |w, _| {
        assert!(w.change_of("api/new.rs").is_none());
        assert!(w.change_of("web/new.rs").is_some());
    });
    // Clicked: the other one is shown, with a message of its own.
    let tab = cx.debug_bounds("repo-web").unwrap().center();
    cx.simulate_click(tab, gpui::Modifiers::default());
    view.read_with(cx, |w, _| {
        assert_eq!(w.branch_label().as_deref(), Some("web"))
    });
    cx.run_until_parked();
    // A question about one is still about it when another one is shown.
    let ids: Vec<u64> = view.read_with(cx, |w, _| w.repos().map(|r| r.0).collect());
    view.update_in(cx, |w, window, cx| {
        w.new_branch(window, cx);
        w.show_repo(ids[1], cx);
    });
    cx.run_until_parked();
    cx.simulate_input("topic");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    view.read_with(cx, |w, _| assert_eq!(labels(w), ["topic", "api"]));
}

#[gpui::test]
fn a_change_and_who_wrote_it_are_of_its_repository(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [web, api, docs] = repos(dir.path());
    std::fs::write(api.join("a.rs"), "fn of_api() { 1; }\n").unwrap();
    let list = workplaces::file(&dir.path().join("data"));
    workplaces::keep(&list, &web, &[docs.clone(), api.clone()]).unwrap();
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    cx.run_until_parked();
    view.read_with(cx, |w, _| {
        assert_eq!(w.folders(), [web.clone(), docs.clone(), api.clone()]);
        assert_eq!(labels(w), ["web", "api"], "a folder without one has no tab");
    });
    view.update_in(cx, |w, window, cx| {
        w.open_file(&api.join("a.rs"), window, cx)
    });
    cx.run_until_parked();
    view.update_in(cx, |w, _, cx| w.toggle_blame(cx));
    wait_for(&view, "who wrote it", cx, &|w, cx| {
        let e = w.editor().unwrap().read(cx);
        e.blame.is_some() && !e.marks.is_empty()
    });
    let ids: Vec<u64> = view.read_with(cx, |w, _| w.repos().map(|r| r.0).collect());
    view.update_in(cx, |w, window, cx| {
        let target = hefest_core::DiffTarget::File {
            path: "a.rs".into(),
            staged: false,
        };
        w.at_repo(ids[1], |w| w.open_diff(target, window, cx));
        w.show_repo(ids[0], cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |w, cx| {
        let Some(Item::Diff(d)) = w.current() else {
            panic!("no diff");
        };
        assert_eq!(d.read(cx).repo, ids[1]);
        assert_eq!(w.path_of_diff(d.read(cx), "a.rs"), "api/a.rs");
        let far = api.join("a.rs").display().to_string();
        assert_eq!(w.mention_of_diff(d.read(cx), "a.rs"), far);
    });
    // Taken out: it is gone here, its files are not, and it stays out.
    view.update_in(cx, |w, window, cx| {
        w.remove_folder(&api, window, cx);
        assert_eq!(w.folders(), [web.clone(), docs.clone()]);
        w.remove_folder(&docs, window, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |w, _| {
        assert_eq!(labels(w), ["web"]);
        assert_eq!(w.rows[0].path, "a.rs");
    });
    assert!(api.join("a.rs").exists());
    assert!(workplaces::others(&list, &web).is_empty());
}
