use std::sync::Arc;

use super::*;

#[gpui::test]
fn servers_wait_for_trust_in_the_folder(cx: &mut TestAppContext) {
    let (view, file) = edited("trust", cx);
    let cx = &mut window(cx);
    let dir = file.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("a.ts"), "let a = 1\n").unwrap();
    let fake = hefest_lsp::fake::Server::start(|_, _| Vec::new());
    let seen = fake.clone();
    view.update_in(cx, |w, window, cx| {
        w.be_in(&dir);
        w.lsp.fake = Some(fake);
        w.open_file(&dir.join("a.ts"), window, cx);
    });
    for _ in 0..200 {
        if cx.has_pending_prompt() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
    assert!(cx.has_pending_prompt());
    let answer = |w: &Workspace| w.trusts.answer(&dir);
    assert!(view.read_with(cx, |w, _| w.lsp.held.contains(&dir) && answer(w).is_none()));
    assert!(seen.methods().is_empty(), "nothing runs before the answer");
    cx.simulate_prompt_answer("Don’t Trust");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |w, _| answer(w)), Some(false));
    assert!(!cx.has_pending_prompt() && seen.methods().is_empty());
    // Asked for again from the commands.
    view.update_in(cx, |w, window, cx| w.ask_trust_here(window, cx));
    cx.simulate_prompt_answer("Trust");
    for _ in 0..200 {
        cx.run_until_parked();
        if !seen.methods().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(seen.methods().contains(&"initialize".to_string()));
}

#[gpui::test]
fn servers_format_on_save_and_know_definitions(cx: &mut TestAppContext) {
    use serde_json::json;
    let (view, other) = edited("servers", cx);
    let mut cx = window(cx);
    let cx = &mut cx;
    let dir = other.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("a.ts"), "let a = 'x'\nuse(a)\n").unwrap();
    std::fs::write(dir.join("lib.ts"), "// first\nexport function use() {}\n").unwrap();
    let place = |line, from, to| json!({"start": {"line": line, "character": from}, "end": {"line": line, "character": to}});
    let lib = hefest_lsp::uri::from_path(&dir.join("lib.ts"));
    let can = json!({"documentFormattingProvider": true, "definitionProvider": true});
    let mistake = json!({"range": place(0, 4, 5), "severity": 2, "message": "never changes"});
    let fake = hefest_lsp::fake::Server::start(move |_, _| vec![mistake.clone()]);
    let fake = fake.answering(can, move |method, _| match method {
        "textDocument/definition" => Some(json!({"uri": lib, "range": place(1, 16, 19)})),
        "textDocument/formatting" => Some(json!([{"range": place(0, 8, 11), "newText": "\"x\";"}])),
        _ => None,
    });
    view.update_in(cx, |w, window, cx| {
        w.be_in(&dir);
        w.lsp.fake = Some(fake);
        w.trusts.say(&dir, true).unwrap();
        w.config.editor.format_on_save = true;
        w.open_file(&dir.join("a.ts"), window, cx);
    });
    let settle =
        |what: &str, cx: &mut gpui::VisualTestContext, done: &dyn Fn(&Workspace, &App) -> bool| {
            wait_for(&view, what, cx, done);
        };
    settle("the problem", cx, &|w, _| w.problem_counts() == (0, 1));
    cx.simulate_keystrokes("down cmd-s");
    let file = dir.join("a.ts");
    settle("the save", cx, &|_, _| {
        std::fs::read_to_string(&file)
            .unwrap()
            .starts_with("let a = \"x\";\n")
    });
    let place = |w: &Workspace, cx: &App| w.editor().map(|e| e.read(cx).place());
    settle("the cursor stays", cx, &|w, cx| {
        place(w, cx) == Some((1, 0))
    });
    cx.simulate_keystrokes("f12");
    settle("the definition", cx, &|w, cx| place(w, cx) == Some((1, 16)));
    // One step takes the formatting back.
    cx.simulate_keystrokes("ctrl-- cmd-z");
    settle("the undo", cx, &|w, cx| {
        let text = w.editor().map(|e| e.read(cx).doc().text().to_string());
        text.is_some_and(|t| t.starts_with("let a = 'x'\n"))
    });
}

#[gpui::test]
fn servers_suggest_and_explain(cx: &mut TestAppContext) {
    use serde_json::json;
    let (view, other) = edited("suggests", cx);
    let mut cx = window(cx);
    let cx = &mut cx;
    let dir = other.parent().unwrap().to_path_buf();
    std::fs::write(dir.join("a.ts"), "let anvil = 1\n").unwrap();
    let can = json!({
        "hoverProvider": true,
        "completionProvider": {"triggerCharacters": ["."], "resolveProvider": true},
    });
    let import = json!({
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
        "newText": "import { forge } from './f'\n",
    });
    let fake = hefest_lsp::fake::Server::start(|_, _| Vec::new());
    let fake = fake.answering(can, move |method, params| match method {
        "textDocument/completion" => Some(json!([
            {"label": "forge", "kind": 3}, {"label": "forget", "kind": 6}, {"label": "anvil", "kind": 6},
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
    view.update_in(cx, |w, window, cx| {
        w.be_in(&dir);
        w.lsp.fake = Some(fake);
        w.trusts.say(&dir, true).unwrap();
        w.open_file(&dir.join("a.ts"), window, cx);
    });
    let text = |w: &Workspace, cx: &App| w.editor().unwrap().read(cx).doc().text().to_string();
    let labels = |w: &Workspace, cx: &App| {
        let e = w.editor().unwrap().read(cx);
        let list = e.assist.typing.list.as_ref();
        list.map(|l| l.shown().map(|s| s.label.clone()).collect::<Vec<_>>())
    };
    wait_for(&view, "the server", cx, &|w, _| {
        let file = dir.join("a.ts");
        w.lsp.of(&file).any(|(_, c)| c.can_complete())
    });
    cx.simulate_keystrokes("down");
    cx.simulate_input("fo");
    wait_for(&view, "the list", cx, &|w, cx| {
        labels(w, cx) == Some(vec!["forge".into(), "forget".into()])
    });
    // The selected one is explained, then the other.
    let docs = |w: &Workspace, cx: &App| {
        let e = w.editor().unwrap().read(cx);
        let list = e
            .assist
            .typing
            .list
            .as_ref()
            .and_then(|l| l.current().cloned());
        list.map_or(0, |s| s.more.docs.len())
    };
    wait_for(&view, "the docs", cx, &|w, cx| docs(w, cx) == 1);
    cx.simulate_keystrokes("down");
    wait_for(&view, "the other docs", cx, &|w, cx| docs(w, cx) == 1);
    assert!(cx.debug_bounds("suggestions").is_some());
    // More letters, then one is taken, with the import it needs.
    cx.simulate_keystrokes("up enter");
    wait_for(&view, "the import", cx, &|w, cx| {
        text(w, cx) == "import { forge } from './f'\nlet anvil = 1\nforge"
    });
    assert_eq!(view.read_with(cx, |w, cx| labels(w, cx)), None);
    // Esc puts the list away, and typing on in the word leaves it away.
    cx.simulate_input(" fo");
    wait_for(&view, "the list again", cx, &|w, cx| {
        labels(w, cx).is_some()
    });
    cx.simulate_keystrokes("escape");
    cx.simulate_input("r");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |w, cx| labels(w, cx)), None);
    // By hand it comes back, for nothing typed too.
    cx.simulate_keystrokes("ctrl-space");
    wait_for(&view, "the list by hand", cx, &|w, cx| {
        labels(w, cx).is_some()
    });
    // What a name is; any key puts it away.
    cx.simulate_keystrokes("escape up right right right right right f1");
    let info = |w: &Workspace, cx: &App| w.editor().unwrap().read(cx).assist.info.is_some();
    wait_for(&view, "the popup", cx, &|w, cx| info(w, cx));
    assert!(cx.debug_bounds("info").is_some());
    cx.simulate_keystrokes("escape");
    assert!(!view.read_with(cx, |w, cx| info(w, cx)));
}

#[gpui::test]
fn false_errors_are_hidden_until_the_project_is_set_up(cx: &mut TestAppContext) {
    let (view, other) = edited("unready", cx);
    let cx = &mut window(cx);
    let dir = other.parent().unwrap().to_path_buf();
    let write = |rel: &str, text: &str| {
        let file = dir.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        file
    };
    write("web/package.json", r#"{"dependencies": {"react": "19"}}"#);
    let file = write("web/a.ts", "import 'react'\n");
    let at = serde_json::json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 6}});
    let problem = move |code: u32| serde_json::json!({"range": at, "severity": 1, "code": code, "message": "m"});
    let said = vec![problem(2307), problem(2322)];
    let fake = hefest_lsp::fake::Server::start(move |_, _| said.clone());
    view.update_in(cx, |w, window, cx| {
        w.be_in(&dir);
        w.lsp.fake = Some(fake);
        w.trusts.say(&dir, true).unwrap();
        w.open_file(&file, window, cx);
    });
    // The missing package is not the code's fault; the other one is.
    wait_for(&view, "the real one", cx, &|w, _| {
        w.problem_counts() == (1, 0)
    });
    view.read_with(cx, |w, _| {
        assert_eq!(w.lsp.offers.len(), 1);
        let offered = w.lsp.offers.front().unwrap();
        assert_eq!(offered.title(), "Some errors in web are hidden");
        let task = offered.task.clone().unwrap();
        assert_eq!(task.command, "npm install");
        assert_eq!(task.folder.as_deref(), Some(&*dir.join("web")));
        assert_eq!(w.installs().len(), 1);
    });
    write("web/node_modules/react/package.json", "{}");
    for _ in 0..2 {
        assert_eq!(view.read_with(cx, |w, _| w.problem_counts()), (1, 0));
        cx.executor().advance_clock(hefest_lsp::needs::LOOK);
        cx.run_until_parked();
    }
    wait_for(&view, "both", cx, &|w, _| w.problem_counts() == (2, 0));
    assert!(view.read_with(cx, |w, _| w.installs().is_empty()));
}

#[gpui::test]
fn a_definition_neither_waits_for_a_slow_server_nor_opens_a_search(cx: &mut TestAppContext) {
    use serde_json::json;
    let (view, other) = edited("slow", cx);
    let mut cx = window(cx);
    let cx = &mut cx;
    let dir = other.parent().unwrap().to_path_buf();
    let text = "function go(tries) {\n  use(tries, lost);\n}\n";
    std::fs::write(dir.join("a.ts"), text).unwrap();
    // It answers only when it is let.
    let (let_go, gate) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(gate);
    let fake = hefest_lsp::fake::Server::start(|_, _| Vec::new());
    let fake = fake.answering(json!({"definitionProvider": true}), move |_, _| {
        let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(20));
        None
    });
    view.update_in(cx, |w, window, cx| {
        w.be_in(&dir);
        w.lsp.fake = Some(fake);
        w.trusts.say(&dir, true).unwrap();
        w.open_file(&dir.join("a.ts"), window, cx);
    });
    let place = |w: &Workspace, cx: &App| w.editor().map(|e| e.read(cx).place());
    wait_for(&view, "the server", cx, &|w, _| {
        w.lsp.of(&dir.join("a.ts")).any(|(_, c)| c.can_define())
    });
    let held = cx.update(|_, cx| Modifiers::secondary_key(cx));
    let click = |find: &str, cx: &mut VisualTestContext| {
        let at = code::over(&view, text.rfind(find).unwrap() + 1, cx);
        cx.simulate_click(at, held);
        // The files are read on other threads.
        for _ in 0..60 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // A parameter can mean nothing else: a blink, and it is there.
    click("tries", cx);
    assert_eq!(view.read_with(cx, place).unwrap().0, 1);
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, place), Some((0, 12)));
    // A name nobody knows waits for the server. Then it says so, and nothing opens.
    click("lost", cx);
    cx.executor().advance_clock(Duration::from_millis(1000));
    cx.run_until_parked();
    let says = |w: &Workspace, text: &str| w.toasts.iter().any(|t| t.text.starts_with(text));
    assert!(view.read_with(cx, |w, _| says(w, "Looking for lost")));
    for _ in 0..4 {
        let_go.send(()).unwrap();
    }
    wait_for(&view, "what it says", cx, &|w, _| {
        says(w, "No definition of lost found") && !says(w, "Looking for")
    });
    view.read_with(cx, |w, cx| {
        assert_eq!(place(w, cx).unwrap().0, 1);
        assert!(w.search.popup.is_none() && w.section != Section::Search);
    });
}

#[gpui::test]
fn what_is_missing_is_offered_until_it_is_answered(cx: &mut TestAppContext) {
    let (view, file) = edited("missing", cx);
    let cx = &mut window(cx);
    let dir = file.parent().unwrap().to_path_buf();
    let data = dir.join("data");
    let fake = hefest_lsp::fake::Server::start(|_, _| Vec::new());
    let seen = fake.clone();
    let installed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let there = installed.clone();
    view.update_in(cx, |w, _, _| {
        w.be_in(&dir);
        w.paths = Some(hefest_sys::Paths {
            config_dir: data.clone(),
            data_dir: data.clone(),
            state_dir: data.clone(),
            brain_dir: data.clone(),
        });
        w.trusts.say(&dir, true).unwrap();
        w.lsp.fake = Some(fake);
        w.lsp.there = Some(Arc::new(move |program: &str| {
            let known = match program {
                "npm" => true,
                "lua-language-server" => there.load(std::sync::atomic::Ordering::Relaxed),
                _ => false,
            };
            known.then(|| PathBuf::from("/bin").join(program))
        }));
    });
    let open = |name: &str, cx: &mut VisualTestContext| {
        std::fs::write(dir.join(name), "x\n").unwrap();
        view.update_in(cx, |w, window, cx| w.open_file(&dir.join(name), window, cx));
        cx.run_until_parked();
    };
    let front = |cx: &mut VisualTestContext| {
        view.read_with(cx, |w, _| {
            w.lsp
                .offers
                .front()
                .map(|o| (o.title(), o.line().to_string()))
        })
    };
    let some = |title: &str, line: &str| Some((title.to_string(), line.to_string()));
    for name in ["a.css", "b.html", "c.php", "d.lua"] {
        open(name, cx);
    }
    assert!(seen.methods().is_empty());
    assert_eq!(
        front(cx),
        some(
            "CSS and HTML files are not checked",
            "npm i -g vscode-langservers-extracted"
        )
    );
    // Neither time nor other messages take it away.
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert!(cx.debug_bounds("offer-yes").is_some());
    press("offer-close", cx);
    assert_eq!(
        front(cx),
        some("PHP files are not checked", "npm i -g intelephense")
    );
    press("offer-never", cx);
    // No installer for this one is here: it says where to get it.
    assert_eq!(
        front(cx),
        some("Lua files are not checked", "https://luals.github.io")
    );
    press("offer-close", cx);
    assert_eq!(front(cx), None);
    assert!(cx.debug_bounds("offer").is_none());
    // The commands still have them all.
    assert_eq!(view.read_with(cx, |w, _| w.installs().len()), 2);

    // Once it is there, it starts by itself.
    view.update(cx, |w, cx| w.await_installs(cx));
    installed.store(true, std::sync::atomic::Ordering::Relaxed);
    for _ in 0..400 {
        cx.executor().advance_clock(hefest_lsp::needs::LOOK);
        cx.run_until_parked();
        if seen.methods().contains(&"initialize".to_string()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(seen.methods().contains(&"initialize".to_string()));
    assert_eq!(front(cx), None, "what was answered is not asked again");

    // Started anew, all is offered but what is not wanted.
    view.update(cx, |w, cx| w.restart_lsp(cx));
    cx.run_until_parked();
    let all = view.update(cx, |w, _| {
        let all = std::iter::from_fn(|| w.lsp.offers.answered());
        all.map(|o| o.title()).collect::<Vec<_>>()
    });
    assert_eq!(all, ["CSS and HTML files are not checked"]);
}
