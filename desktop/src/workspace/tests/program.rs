//! What is about Hefest itself: the gear's menu, and uninstalling.

use super::*;
use crate::app::uninstall::Leaving;
use hefest_update::uninstall::Found;

#[gpui::test]
fn the_gear_has_what_is_about_hefest_itself(cx: &mut TestAppContext) {
    let (view, _) = edited("gear", cx);
    let mut cx = window(cx);
    cx.simulate_resize(gpui::size(px(1400.), px(900.)));
    press("rail-settings", &mut cx);
    let titles = view.read_with(&cx, |w, _| {
        let (_, menu) = w.menu.as_ref().unwrap();
        menu.iter().map(|c| c.title.clone()).collect::<Vec<_>>()
    });
    let all = [
        "Open config.yaml",
        "Choose a theme…",
        "Check for updates",
        "Report a problem…",
        "Uninstall Hefest…",
    ];
    assert_eq!(titles, all);
    press("menu-3", &mut cx);
    view.read_with(&cx, |w, _| assert!(w.reporting.is_some()));
}

/// A Hefest that is made up, in a folder of the test.
fn installed(dir: &Path) -> Leaving {
    let at = |p: &str| dir.join(p);
    for file in ["apps/Hefest", "config/hefest/config.yaml", "brain/a.md"] {
        std::fs::create_dir_all(at(file).parent().unwrap()).unwrap();
        std::fs::write(at(file), "x").unwrap();
    }
    Leaving {
        found: Found {
            programs: vec![at("apps/Hefest")],
            data: vec![at("config/hefest")],
            brain: at("brain"),
        },
        data: false,
        keepers: None,
        hook: None,
        helper: None,
    }
}

#[gpui::test]
fn uninstalling_says_what_goes_and_asks_about_unsaved_work(cx: &mut TestAppContext) {
    let (view, _) = edited("uninstall", cx);
    let dir = tempfile::tempdir().unwrap();
    let there = |p: &str| dir.path().join(p).exists();
    let leaving = installed(dir.path());
    let mut cx = window(cx);
    let mut offer = |answers: [&str; 2]| {
        let leaving = leaving.clone();
        view.update_in(&mut cx, |w, window, cx| {
            w.offer_uninstall(leaving, 2, window, cx);
        });
        let (question, detail) = cx.pending_prompt().unwrap();
        assert_eq!(question, "Uninstall Hefest?");
        for part in [
            "apps/Hefest",
            "config/hefest",
            "2 agents",
            "global brain stay",
        ] {
            assert!(detail.contains(part), "{part} in {detail}");
        }
        for answer in answers {
            cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
        }
    };
    offer(["Uninstall and Delete Data", "Cancel"]);
    assert!(there("apps/Hefest") && there("config/hefest"));
    offer(["Uninstall and Delete Data", "Don't Save"]);
    assert!(!there("apps/Hefest") && !there("config/hefest"));
    assert!(there("brain/a.md"));
}

#[gpui::test]
fn what_cannot_be_uninstalled_stays_whole_and_is_said(cx: &mut TestAppContext) {
    let (view, _) = edited("uninstall-not", cx);
    let dir = tempfile::tempdir().unwrap();
    let mut leaving = installed(dir.path());
    leaving.found.programs.push(dir.path().join("none/hefest"));
    let mut cx = window(cx);
    view.update_in(&mut cx, |w, window, cx| {
        let editor = w.editor().cloned().unwrap();
        w.save(&editor, cx).detach();
        w.offer_uninstall(leaving, 0, window, cx);
    });
    cx.run_until_parked();
    cx.simulate_prompt_answer("Uninstall and Delete Data");
    cx.run_until_parked();
    assert!(dir.path().join("apps/Hefest").exists());
    assert!(dir.path().join("config/hefest/config.yaml").exists());
    view.read_with(&cx, |w, _| {
        let said = |t: &Toast| t.bad && t.text.contains("Hefest is not uninstalled");
        assert!(w.toasts.iter().any(said));
    });
}
