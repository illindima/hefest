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
    // Both are there, each with its branch, and nothing to switch. What is done in one is done
    // to that one.
    for there in ["repo-web", "branch-web", "repo-api", "branch-api"] {
        assert!(cx.debug_bounds(there).is_some(), "{there}");
    }
    let ids: Vec<u64> = view.read_with(cx, |w, _| w.repos().map(|r| r.0).collect());
    view.update_in(cx, |w, window, cx| {
        assert_eq!(w.branches_label().as_deref(), Some("web, api"));
        w.at_repo(ids[0], |w| w.commit(window, cx));
        assert_eq!(w.branch_label().as_deref(), Some("api"), "still in front");
    });
    cx.run_until_parked();
    cx.simulate_input("Add web");
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();
    assert_eq!(git(&web, &["log", "-1", "--format=%s"]).trim(), "Add web");
    assert_eq!(git(&api, &["log", "-1", "--format=%s"]).trim(), "Add main");
    // Folded, only its name is left.
    press("repo-web", cx);
    view.read_with(cx, |w, _| assert!(w.git_folded(ids[0])));
    // A question about one is still about it when another one is shown.
    view.update_in(cx, |w, window, cx| {
        w.show_repo(ids[0], cx);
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

#[gpui::test]
fn folders_are_open_together_and_only_worktrees_are_sessions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cart, mut cx) = hosted(dir.path(), cx);
    let cx = &mut cx;
    let web = view.read_with(cx, |w, _| w.root.clone().unwrap());
    let [api, docs] = ["api", "docs"].map(|n| web.with_file_name(n));
    // Another repository, and a folder that is none: here, with this one, in any layout.
    for path in [&api, &docs] {
        view.update_in(cx, |w, window, cx| w.open(path, window, cx));
        cx.run_until_parked();
        if cx.has_pending_prompt() {
            cx.simulate_prompt_answer("Trust");
        }
        cx.run_until_parked();
    }
    view.read_with(cx, |w, cx| {
        assert_eq!(w.folders(), [web.clone(), api.clone(), docs.clone()]);
        assert_eq!((labels(w).len(), w.sessions(cx).len()), (2, 1));
        assert!(!w.is_tree(&docs) && w.is_tree(&cart));
    });
    assert_eq!(cx.windows().len(), 1);
    view.update_in(cx, |w, _, cx| {
        w.trusts.say(&web, true).unwrap();
        w.find_repo_of(&web, cx);
    });
    cx.run_until_parked();
    // The same again changes nothing.
    view.update_in(cx, |w, window, cx| w.open(&api, window, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |w, _| w.folders().len()), 3);
    // A session has a worktree in each, all of them open together.
    view.update(cx, |w, cx| {
        w.session_for("Warm coffee".into(), &[], |_, _, _, _| (), cx)
    });
    let tree = |of: &str| {
        let trees = web.with_file_name(format!("{of}.worktrees"));
        trees.join("warm-coffee")
    };
    wait_for(&view, "the session", cx, &|_, cx| {
        crate::workspace::sessions::all(cx).len() == 2
    });
    while cx.has_pending_prompt() {
        cx.simulate_prompt_answer("Trust");
        cx.run_until_parked();
    }
    cx.run_until_parked();
    let other = in_front(cx);
    other.read_with(cx, |w, cx| {
        assert_eq!(w.folders(), [tree("web"), tree("api"), docs.clone()]);
        assert_eq!(labels(w), ["warm-coffee", "warm-coffee"]);
        assert_eq!(w.branches_label().as_deref(), Some("warm-coffee"));
        // Not both by the name of the branch.
        let called: Vec<_> = w.repos().map(|(_, g)| w.repo_name(g)).collect();
        assert_eq!(called, ["web", "api"]);
        assert_eq!(w.index.places().title(), "web + api + docs");
        assert!(w.linked && w.sessions(cx).len() == 2);
    });
    // One that cannot be made in the second leaves none in the first.
    std::fs::create_dir_all(web.with_file_name("api.worktrees").join("tea")).unwrap();
    view.update(cx, |w, cx| {
        w.session_for("tea".into(), &[], |_, _, _, _| (), cx)
    });
    cx.run_until_parked();
    assert!(!web.with_file_name("web.worktrees").join("tea").exists());
    assert_eq!(git(&web, &["branch", "--list", "tea"]), "");
}

#[gpui::test]
fn the_changes_of_all_repositories_are_one_result(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [web, api, _] = repos(dir.path());
    let list = workplaces::file(&dir.path().join("data"));
    workplaces::keep(&list, &web, std::slice::from_ref(&api)).unwrap();
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    cx.simulate_resize(gpui::size(px(1800.), px(1000.)));
    view.update_in(cx, |w, window, cx| {
        for folder in [&web, &api] {
            w.trusts.say(folder, true).unwrap();
            w.find_repo_of(folder, cx);
        }
        w.set_layout(hefest_core::config::desktop::AppLayout::Crew, window, cx);
    });
    agent(AgentStatus::Done, &view, cx);
    let told = dir.path().join("told");
    view.update_in(cx, |w, window, cx| {
        w.config.agents.notify = false;
        w.agents.pretend_reports(0, told.clone());
        w.open_result(window, cx);
    });
    let edited = api.join("new.rs");
    report(
        &told,
        &[
            serde_json::json!({"hook_event_name": "PostToolUse", "edits": [[edited, 1, 0]], "at": 2}),
        ],
    );
    view.update_in(cx, |w, window, cx| w.look_at_agents(window, cx));
    wait_for(&view, "what git says", cx, &|w, _| {
        w.together.facts.files.len() == 2
    });
    view.read_with(cx, |w, cx| {
        let files = w.together.facts.files.iter();
        let files: Vec<_> = files.map(|f| (f.path.as_str(), f.by.len())).collect();
        assert_eq!(files, [("web/new.rs", 0), ("api/new.rs", 1)]);
        let diff = w.together.view.as_ref().unwrap().read(cx).diff.read(cx);
        assert_eq!(diff.abs("api/new.rs"), Some(edited.clone()));
        assert_eq!(diff.shown_files(), ["web/new.rs", "api/new.rs"]);
    });
    // Accepted: staged in each.
    press("result-accept", cx);
    if cx.has_pending_prompt() {
        cx.simulate_prompt_answer("Accept");
    }
    cx.run_until_parked();
    for repo in [&web, &api] {
        assert_eq!(
            git(repo, &["diff", "--cached", "--name-only"]).trim(),
            "new.rs"
        );
    }
}

#[gpui::test]
fn a_folder_that_was_a_session_comes_to_the_others(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, _, mut cx) = hosted(dir.path(), cx);
    let cx = &mut cx;
    let web = view.read_with(cx, |w, _| w.root.clone().unwrap());
    let api = web.with_file_name("api");
    // As an older version kept it.
    let there = api.clone();
    cx.update(|window, cx| {
        crate::workspace::sessions::open(there, |_, _, _| (), window, cx);
    });
    cx.run_until_parked();
    let other = in_front(cx);
    assert!(other != view && other.read_with(cx, |w, _| !w.linked));
    other.update(cx, |w, cx| w.go_to_session(0, cx));
    cx.run_until_parked();
    assert_eq!(in_front(cx), view);
    view.update_in(cx, |w, window, cx| {
        w.take_in(&other, api.clone(), window, cx)
    });
    cx.run_until_parked();
    while cx.has_pending_prompt() {
        cx.simulate_prompt_answer("Trust");
        cx.run_until_parked();
    }
    view.read_with(cx, |w, cx| {
        assert_eq!(w.folders(), [web.clone(), api.clone()]);
        assert_eq!(w.sessions(cx).len(), 1);
    });
}

/// `web` and `api` open together, one session each folder of its own in `dir`.
fn both(dir: &Path, cx: &mut TestAppContext) -> (Entity<Workspace>, [PathBuf; 2]) {
    let [web, api, _] = repos(dir);
    let list = workplaces::file(&dir.join("data"));
    workplaces::keep(&list, &web, std::slice::from_ref(&api)).unwrap();
    let view = opened(dir, &web, cx);
    (view, [web, api])
}

#[gpui::test]
fn a_search_keeps_the_folders_apart(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, _) = both(dir.path(), cx);
    let cx = &mut window(cx);
    cx.simulate_resize(gpui::size(px(1800.), px(1000.)));
    let found = |cx: &mut VisualTestContext| {
        settle_search(cx);
        view.read_with(cx, |w, _| {
            let mut rels: Vec<_> = w.search.found.iter().map(|f| f.0.clone()).collect();
            rels.sort();
            rels
        })
    };
    cx.simulate_keystrokes("cmd-shift-f");
    cx.simulate_input("fn");
    let all = ["api/a.rs", "api/new.rs", "web/a.rs", "web/new.rs"];
    assert_eq!(found(cx), all);
    // A click looks in one alone, the key goes on to the next, and then to all again.
    press("scope-web", cx);
    assert_eq!(found(cx), all[2..]);
    cx.simulate_keystrokes("alt-p");
    assert_eq!(found(cx), all[..2]);
    cx.simulate_keystrokes("alt-p");
    assert_eq!(found(cx), all);
    cx.simulate_keystrokes("alt-p cmd-enter");
    settle_search(cx);
    // The tab goes on in that folder. Its results are below the folders they are in.
    let tab = view.read_with(cx, |w, _| w.search_tabs().remove(0));
    let rows = |cx: &mut VisualTestContext| {
        settle_search(cx);
        tab.read_with(cx, |v, _| {
            let s = &v.search;
            let folder = |r: &Row| match r {
                Row::Folder(p) => Some(s.folders[*p].clone()),
                _ => None,
            };
            (
                s.rows.iter().filter_map(folder).collect::<Vec<_>>(),
                s.rows.len(),
            )
        })
    };
    use crate::search::Row;
    assert_eq!(rows(cx), (vec!["web".to_string()], 5));
    press("look-in-all", cx);
    let names = vec!["web".to_string(), "api".to_string()];
    assert_eq!(rows(cx), (names.clone(), 10));
    // A folder folds with all that is in it, and goes from the list with it.
    press("found-0", cx);
    assert_eq!(rows(cx), (names, 6));
    tab.update(cx, |v, _| {
        assert_eq!(v.search.near().unwrap().rel.split('/').next(), Some("web"));
        v.search.take_off(0);
    });
    assert_eq!(rows(cx), (vec!["api".to_string()], 5));
    // Taken out, it is not asked for any more.
    press("look-in-api", cx);
    let api = view.read_with(cx, |w, _| w.folders()[1].clone());
    view.update_in(cx, |w, window, cx| w.remove_folder(&api, window, cx));
    settle_search(cx);
    tab.read_with(cx, |v, _| {
        assert!(v.search.folders.is_empty() && v.search.only.is_empty());
        assert_eq!(v.search.rows.len(), 4);
    });
}

#[gpui::test]
fn a_new_session_takes_the_repositories_one_chooses(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, _, mut cx) = hosted(dir.path(), cx);
    let cx = &mut cx;
    let web = view.read_with(cx, |w, _| w.root.clone().unwrap());
    let api = web.with_file_name("api");
    view.update_in(cx, |w, window, cx| {
        for folder in [&web, &api] {
            w.trusts.say(folder, true).unwrap();
        }
        w.add_folder(&api, window, cx);
        w.find_repo_of(&web, cx);
    });
    cx.run_until_parked();
    view.update_in(cx, |w, window, cx| w.new_session(window, cx));
    cx.simulate_input("Only the api");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        view.read_with(cx, |w, cx| {
            let picker = w.picker.as_ref().unwrap().0.read(cx);
            picker.titles()[..2].to_vec()
        })
    };
    assert_eq!(shown(cx), ["web", "api"]);
    // Who works there is chosen at first. Two up is the first repository: it stays out.
    cx.simulate_keystrokes("up up enter");
    cx.run_until_parked();
    assert_eq!(shown(cx), ["web", "api"]);
    // The last one cannot be left out, too. Then without an agent, which is the last row.
    cx.simulate_keystrokes("down enter up up enter");
    wait_for(&view, "the session", cx, &|_, cx| {
        crate::workspace::sessions::all(cx).len() == 2
    });
    cx.run_until_parked();
    let tree = |of: &str| {
        web.with_file_name(format!("{of}.worktrees"))
            .join("only-the-api")
    };
    in_front(cx).read_with(cx, |w, _| assert_eq!(w.folders(), [tree("api")]));
    assert!(!tree("web").exists());
    assert_eq!(git(&web, &["branch", "--list", "only-the-api"]), "");
}

/// What an agent saves is seen, though only that is looked at.
#[gpui::test]
fn files_that_change_are_seen_by_git(cx: &mut TestAppContext) {
    use hefest_fs::{FsBatch, FsChange};
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    let seen = |all: &[&str], cx: &mut VisualTestContext| {
        for _ in 0..300 {
            // It rests a little after each look.
            std::thread::sleep(Duration::from_millis(20));
            cx.executor().advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
            let known = |w: &Workspace, name: &&str| w.git.changes.contains_key(*name);
            if view.read_with(cx, |w, _| {
                w.git.changes.len() == all.len() && all.iter().all(|n| known(w, n))
            }) {
                return;
            }
        }
        view.read_with(cx, |w, _| panic!("{:?}, not {all:?}", w.git.changes));
    };
    seen(&["new.rs"], cx);
    for name in ["a.rs", "deep/b.rs", "deep/c.rs"] {
        std::fs::create_dir_all(web.join("deep")).unwrap();
        std::fs::write(web.join(name), "fn other() {}\n").unwrap();
        let batch = FsBatch::Changes(vec![FsChange::File(name.into())]);
        view.update(cx, |w, cx| w.on_fs(batch, cx));
    }
    seen(&["a.rs", "deep/b.rs", "deep/c.rs", "new.rs"], cx);
    // What git does in a terminal says nothing about files.
    git(&web, &["add", "."]);
    git(&web, &["commit", "-qm", "More"]);
    let batch = FsBatch::Changes(vec![FsChange::GitMeta]);
    view.update(cx, |w, cx| w.on_fs(batch, cx));
    seen(&[], cx);
}
