use super::*;
use hefest_core::DiffTarget;
use hefest_diff::Resolution;

/// A repository in the middle of a merge: two files that both sides changed, and one that is
/// deleted here.
fn merging(dir: &Path) -> PathBuf {
    let [web, ..] = repos(dir);
    git(&web, &["config", "user.name", "T"]);
    git(&web, &["config", "user.email", "t@t"]);
    let write = |files: [(&str, &str); 2]| {
        for (name, text) in files {
            std::fs::write(web.join(name), text).unwrap();
        }
    };
    let all = |message: &str| {
        git(&web, &["add", "-A"]);
        git(&web, &["commit", "-q", "-m", message]);
    };
    write([("cart.ts", "a\nold\nz\n"), ("old.ts", "one\n")]);
    std::fs::write(web.join("pay.ts"), "pay\n").unwrap();
    all("Cart");
    let main = git_says(&web, &["branch", "--show-current"]);
    git(&web, &["switch", "-q", "-c", "guests"]);
    write([("cart.ts", "a\ntheirs\nz\n"), ("old.ts", "two\n")]);
    std::fs::write(web.join("pay.ts"), "pay guests\n").unwrap();
    all("Guests");
    git(&web, &["switch", "-q", &main]);
    write([("cart.ts", "a\nours\nz\n"), ("pay.ts", "pay twice\n")]);
    std::fs::remove_file(web.join("old.ts")).unwrap();
    all("Twice");
    let merge = std::process::Command::new("git")
        .args(["merge", "-q", "guests"])
        .current_dir(&web)
        .output()
        .unwrap();
    assert!(!merge.status.success(), "it has conflicts");
    web
}

fn git_says(dir: &Path, args: &[&str]) -> String {
    git(dir, args).trim().to_string()
}

fn click(what: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"));
    cx.simulate_click(at.center(), Modifiers::default());
    cx.run_until_parked();
}

fn shown(w: &Workspace, cx: &gpui::App) -> Option<DiffTarget> {
    match w.current()? {
        Item::Diff(d) => Some(d.read(cx).target.clone()),
        _ => None,
    }
}

fn conflicts(w: &Workspace) -> usize {
    let status = w.git.status.as_ref();
    status.map_or(0, |s| s.conflicts().count())
}

fn is_ready(w: &Workspace, path: &str, cx: &gpui::App) -> bool {
    let Some(Item::Diff(d)) = w.current() else {
        return false;
    };
    d.read(cx).merge().is_some_and(|m| m.path == path)
}

#[gpui::test]
fn a_merge_from_its_conflicts_to_its_commit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let web = merging(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    with_menu(&view, cx);
    view.update_in(cx, |w, window, cx| {
        w.trusts.say(&web, true).unwrap();
        w.find_repo_of(&web, cx);
        w.show_section(Section::Git, window, cx);
    });
    wait_for(&view, "the conflicts", cx, &|w, _| conflicts(w) == 3);
    wait_for(&view, "git's message", cx, &|w, cx| {
        w.git.message.read(cx).text().contains("guests")
    });
    // Nothing is committed with conflicts in it.
    let before = git_says(&web, &["rev-parse", "HEAD"]);
    view.update_in(cx, |w, _, cx| w.commit_now(cx));
    cx.run_until_parked();
    assert_eq!(before, git_says(&web, &["rev-parse", "HEAD"]));

    let first = DiffTarget::Conflicts("cart.ts".into());
    view.update_in(cx, |w, window, cx| w.open_diff(first, window, cx));
    wait_for(&view, "both sides", cx, &|w, cx| is_ready(w, "cart.ts", cx));
    click("take-theirs-0", cx);
    view.read_with(cx, |w, cx| {
        let Some(Item::Diff(d)) = w.current() else {
            panic!("no diff");
        };
        assert_eq!(d.read(cx).merge().unwrap().left(), 0, "it is taken");
        assert!(w.git.decided.contains_key("cart.ts"), "and known");
    });
    // Closed and opened again: what was decided is still so.
    view.update_in(cx, |w, window, cx| {
        let open: Vec<Item> = w.items().cloned().collect();
        w.close_items(open, window, cx);
    });
    cx.run_until_parked();
    view.update_in(cx, |w, window, cx| {
        assert!(w.current().is_none());
        w.open_diff(DiffTarget::Conflicts("cart.ts".into()), window, cx);
    });
    wait_for(&view, "what was decided", cx, &|w, cx| match w.current() {
        Some(Item::Diff(d)) => d.read(cx).merge().is_some_and(|m| m.left() == 0),
        _ => false,
    });
    cx.run_until_parked();
    click("mark-resolved", cx);
    // On to the next one by itself.
    wait_for(&view, "the next file", cx, &|w, cx| {
        conflicts(w) == 2
            && !matches!(shown(w, cx), Some(DiffTarget::Conflicts(p)) if p == "cart.ts")
    });
    let read = |name: &str| std::fs::read_to_string(web.join(name)).unwrap();
    assert_eq!(read("cart.ts"), "a\ntheirs\nz\n");

    // One by hand.
    view.update_in(cx, |w, window, cx| {
        w.open_diff(DiffTarget::Conflicts("pay.ts".into()), window, cx);
    });
    wait_for(&view, "the second", cx, &|w, cx| is_ready(w, "pay.ts", cx));
    view.update(cx, |w, cx| {
        let Some(Item::Diff(d)) = w.current().cloned() else {
            panic!("no diff");
        };
        let own = Resolution::Own("pay guests twice\n".into());
        d.update(cx, |d, cx| {
            d.choose_first(own, cx);
            d.save(cx);
        });
    });
    wait_for(&view, "the last file", cx, &|w, cx| {
        conflicts(w) == 1 && shown(w, cx) == Some(DiffTarget::Conflicts("old.ts".into()))
    });
    assert_eq!(read("pay.ts"), "pay guests twice\n");
    cx.run_until_parked();
    click("take-ours", cx);
    wait_for(&view, "no conflicts", cx, &|w, _| conflicts(w) == 0);
    assert!(!web.join("old.ts").exists());

    view.update_in(cx, |w, _, cx| w.commit_now(cx));
    wait_for(&view, "the end of the merge", cx, &|w, cx| {
        let status = w.git.status.as_ref();
        status.is_some_and(|s| s.operation.is_none()) && w.git.message.read(cx).text().is_empty()
    });
    let parents = git_says(&web, &["log", "-1", "--format=%P"]);
    assert_eq!(parents.split(' ').count(), 2, "it is a merge");
}

#[gpui::test]
fn a_conflict_is_edited_where_it_is(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let web = merging(dir.path());
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    with_menu(&view, cx);
    view.update_in(cx, |w, _, cx| w.find_repo_of(&web, cx));
    wait_for(&view, "the conflicts", cx, &|w, _| conflicts(w) == 3);
    view.update_in(cx, |w, window, cx| {
        w.open_diff(DiffTarget::Conflicts("cart.ts".into()), window, cx);
    });
    wait_for(&view, "both sides", cx, &|w, cx| is_ready(w, "cart.ts", cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("1 e");
    cx.run_until_parked();
    cx.simulate_input("my ");
    let editing = |w: &Workspace, cx: &gpui::App| match w.current() {
        Some(Item::Diff(d)) => d.read(cx).is_editing(),
        _ => false,
    };
    view.read_with(cx, |w, cx| assert!(editing(w, cx)));
    click("use-edit", cx);
    view.read_with(cx, |w, cx| {
        assert!(!editing(w, cx));
        let Some(Item::Diff(d)) = w.current() else {
            panic!("no diff");
        };
        let text = d.read(cx).merge().unwrap().text();
        assert_eq!(text, "a\nmy ours\nz\n");
    });
    // Nothing is written before it is said.
    let there = std::fs::read_to_string(web.join("cart.ts")).unwrap();
    assert!(there.contains("<<<<<<<"));
    // Not trusted: one is asked, and what was decided stays.
    cx.simulate_keystrokes("w");
    cx.run_until_parked();
    assert_eq!(there, std::fs::read_to_string(web.join("cart.ts")).unwrap());
}

/// The buttons of a changed file are there without pointing at its row first, side by side.
#[gpui::test]
fn a_change_is_discarded_or_staged_from_its_row(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [web, ..] = repos(dir.path());
    git(&web, &["config", "user.name", "T"]);
    git(&web, &["config", "user.email", "t@t"]);
    std::fs::write(web.join("cart.ts"), "one\n").unwrap();
    git(&web, &["add", "-A"]);
    git(&web, &["commit", "-q", "-m", "Cart"]);
    std::fs::write(web.join("cart.ts"), "two\n").unwrap();
    std::fs::write(web.join("pay.ts"), "pay\n").unwrap();
    let view = opened(dir.path(), &web, cx);
    let cx = &mut window(cx);
    view.update_in(cx, |w, window, cx| {
        w.trusts.say(&web, true).unwrap();
        w.find_repo_of(&web, cx);
        w.show_section(Section::Git, window, cx);
    });
    let changed = |w: &Workspace| w.git.status.as_ref().map_or(0, |s| s.entries.len());
    wait_for(&view, "both changes", cx, &|w, _| changed(w) == 2);
    let discard = cx.debug_bounds("discard-cart.ts").unwrap();
    let stage = cx.debug_bounds("stage-cart.ts").unwrap();
    assert_eq!(discard.size, stage.size);
    assert!(stage.left() - discard.right() <= px(2.), "they are a pair");

    // Nothing is lost before a yes.
    click("discard-cart.ts", cx);
    assert!(cx.has_pending_prompt());
    assert_eq!(
        std::fs::read_to_string(web.join("cart.ts")).unwrap(),
        "two\n"
    );
    cx.simulate_prompt_answer("Discard");
    wait_for(&view, "one change left", cx, &|w, _| changed(w) == 1);
    assert_eq!(
        std::fs::read_to_string(web.join("cart.ts")).unwrap(),
        "one\n"
    );

    click("stage-pay.ts", cx);
    wait_for(&view, "it staged", cx, &|w, _| {
        w.git
            .status
            .as_ref()
            .is_some_and(|s| s.staged().count() == 1)
    });
}
