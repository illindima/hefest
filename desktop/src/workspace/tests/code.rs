//! Reading code: searching in the file, going to definitions, and who changed a line.
use super::*;
use hefest_editor::Range;

/// The editor in front, with what it says.
fn text(w: &Workspace, cx: &App) -> String {
    w.editor().unwrap().read(cx).doc().text().to_string()
}

fn at(w: &Workspace, cx: &App) -> (usize, usize) {
    let p = w.editor().unwrap().read(cx).ed.primary();
    (p.from(), p.to())
}

/// Clicks on a character of the file in front, or holds the pointer there.
pub fn over(
    view: &Entity<Workspace>,
    char: usize,
    cx: &mut VisualTestContext,
) -> gpui::Point<Pixels> {
    let spot = view.read_with(cx, |w, cx| {
        w.editor().unwrap().read(cx).box_of(char).unwrap()
    });
    spot.origin + point(px(2.), spot.size.height / 2.)
}

fn put_cursor(view: &Entity<Workspace>, at: usize, cx: &mut VisualTestContext) {
    let e = view.read_with(cx, |w, _| w.editor().unwrap().clone());
    e.update(cx, |e, cx| {
        e.ed.selection = hefest_editor::Selection::single(Range::point(at));
        cx.notify();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_search_in_a_file_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let (view, file) = edited("find-bar", cx);
    std::fs::write(
        file.with_file_name("b.txt"),
        "one two\nOne two\nthree one\n",
    )
    .unwrap();
    let cx = &mut window(cx);
    view.update_in(cx, |w, window, cx| {
        w.open_file(&file.with_file_name("b.txt"), window, cx)
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("secondary-f");
    cx.simulate_input("one");
    cx.run_until_parked();
    view.read_with(cx, |w, cx| {
        assert_eq!(
            text(w, cx),
            "one two\nOne two\nthree one\n",
            "not typed there"
        );
        assert_eq!(at(w, cx), (0, 3));
    });
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |w, cx| assert_eq!(at(w, cx), (8, 11)));
    cx.simulate_keystrokes("shift-enter");
    view.read_with(cx, |w, cx| assert_eq!(at(w, cx), (0, 3)));
    press("find-down", cx);
    view.read_with(cx, |w, cx| assert_eq!(at(w, cx), (8, 11)));
    // A field like any other: a letter is taken back.
    cx.simulate_keystrokes("backspace backspace backspace");
    cx.simulate_input("three");
    cx.run_until_parked();
    view.read_with(cx, |w, cx| assert_eq!(at(w, cx), (16, 21)));
    // A click in the text, and one types there. The bar stays.
    let here = over(&view, 11, cx);
    cx.simulate_click(here, Modifiers::none());
    cx.simulate_input("x");
    cx.run_until_parked();
    view.read_with(cx, |w, cx| {
        assert_eq!(text(w, cx), "one two\nOnex two\nthree one\n");
    });
    assert!(cx.debug_bounds("find-field").is_some());
    // Back in the bar, and away from it: the match stays selected.
    cx.simulate_keystrokes("secondary-f");
    cx.simulate_input("two");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("find-field").is_none());
    let found = view.read_with(cx, at);
    assert_eq!(found, (13, 16));
    // It goes on without the bar.
    cx.simulate_keystrokes("f3");
    view.read_with(cx, |w, cx| assert_eq!(at(w, cx), (4, 7)));
    cx.simulate_input("2");
    view.read_with(cx, |w, cx| assert!(text(w, cx).starts_with("one 2\n")));
    // Replacing, with the keyboard alone.
    cx.simulate_keystrokes("secondary-alt-f");
    cx.simulate_input("o");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("0");
    cx.simulate_keystrokes("secondary-enter");
    cx.run_until_parked();
    view.read_with(cx, |w, cx| {
        assert_eq!(text(w, cx), "0ne 2\n0nex tw0\nthree 0ne\n")
    });
}

#[gpui::test]
fn a_double_click_marks_every_place_with_the_word(cx: &mut TestAppContext) {
    let (view, file) = edited("same-word", cx);
    std::fs::write(
        file.with_file_name("c.rs"),
        "let cart = 1;\ncarts(cart);\ncart\n",
    )
    .unwrap();
    let cx = &mut window(cx);
    view.update_in(cx, |w, window, cx| {
        w.open_file(&file.with_file_name("c.rs"), window, cx)
    });
    cx.run_until_parked();
    let here = over(&view, 5, cx);
    for clicks in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position: here,
            button: MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: here,
            button: MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
    }
    cx.run_until_parked();
    view.read_with(cx, |w, cx| {
        assert_eq!(at(w, cx), (4, 8));
        let e = w.editor().unwrap().read(cx);
        let all = e.ed.occurrences(&e.doc(), 0..e.doc().text().len_bytes());
        assert_eq!(all, [4..8, 20..24, 27..31], "not in `carts`");
        assert_eq!(e.marked_lines(), [0, 1, 2]);
    });
}

const PAGE: &str = "<shop-price [amount]=\"total\"></shop-price>\n<p>{{ total }}</p>\n";

#[gpui::test]
fn a_page_leads_to_its_components(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dunce::canonicalize(dir.path()).unwrap().join("shop");
    std::fs::create_dir_all(&folder).unwrap();
    let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).unwrap();
    write("cart.component.html", PAGE);
    write(
        "cart.component.ts",
        "@Component({ selector: 'shop-cart', templateUrl: './cart.component.html' })\n\
         export class CartComponent {\n  total = 3;\n}\n",
    );
    write(
        "price.component.ts",
        "@Component({ selector: 'shop-price', template: '' })\n\
         export class PriceComponent {\n  amount = input(0);\n}\n",
    );
    let view = opened(dir.path(), &folder, cx);
    let cx = &mut window(cx);
    let page = folder.join("cart.component.html");
    let open = |cx: &mut VisualTestContext| {
        view.update_in(cx, |w, window, cx| w.open_file(&page, window, cx));
        cx.run_until_parked();
    };
    wait_for(&view, "the files", cx, &|w, _| w.index.files().len() == 3);
    let place = |w: &Workspace, cx: &App| {
        let e = w.editor()?.read(cx);
        let name = e.path()?.file_name()?.to_string_lossy().into_owned();
        Some((name, e.place().0))
    };
    let is = |name: &'static str, line: usize| {
        move |w: &Workspace, cx: &App| place(w, cx) == Some((name.to_string(), line))
    };
    open(cx);
    // The name under the pointer is a link while ⌘ is held, whole.
    let here = over(&view, 3, cx);
    let held = cx.update(|_, cx| Modifiers::secondary_key(cx));
    cx.simulate_mouse_move(here, None, held);
    cx.run_until_parked();
    let link = view.read_with(cx, |w, cx| w.editor().unwrap().read(cx).link());
    assert_eq!(link, Some(1..11));
    // HTML's own names lead nowhere.
    let tag = over(&view, PAGE.find("p>").unwrap(), cx);
    cx.simulate_mouse_move(tag, None, held);
    let link = view.read_with(cx, |w, cx| w.editor().unwrap().read(cx).link());
    assert_eq!(link, None);
    cx.simulate_mouse_move(here, None, Modifiers::none());
    let link = view.read_with(cx, |w, cx| w.editor().unwrap().read(cx).link());
    assert_eq!(link, None);
    cx.simulate_click(here, held);
    wait_for(&view, "the component", cx, &is("price.component.ts", 1));
    open(cx);
    put_cursor(&view, PAGE.rfind("total").unwrap(), cx);
    cx.simulate_keystrokes("f12");
    wait_for(&view, "its field", cx, &is("cart.component.ts", 2));
    // From the component to its page, and back.
    cx.simulate_keystrokes("secondary-f12");
    wait_for(&view, "the page", cx, &|w, cx| {
        place(w, cx).is_some_and(|p| p.0 == "cart.component.html")
    });
    cx.simulate_keystrokes("secondary-f12");
    wait_for(&view, "the component", cx, &|w, cx| {
        place(w, cx).is_some_and(|p| p.0 == "cart.component.ts")
    });
    // A look at it from the page: the file stays, and so does the keyboard after it.
    open(cx);
    put_cursor(&view, 3, cx);
    cx.simulate_keystrokes("alt-f12");
    wait_for(&view, "the peek", cx, &|w, _| w.peeked().is_some());
    cx.run_until_parked();
    assert!(cx.debug_bounds("peek").is_some());
    view.read_with(cx, |w, cx| {
        let found: Vec<_> = w.peeked().unwrap().iter().map(|h| h.rel.clone()).collect();
        assert_eq!(found, ["price.component.ts"]);
        assert_eq!(place(w, cx).unwrap().0, "cart.component.html");
    });
    cx.simulate_keystrokes("escape");
    cx.simulate_input("!");
    cx.run_until_parked();
    view.read_with(cx, |w, cx| {
        assert!(w.peeked().is_none());
        assert!(text(w, cx).starts_with("<sh!op-price"), "{}", text(w, cx));
    });
}

#[gpui::test]
fn a_line_says_who_changed_it_and_how(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dunce::canonicalize(dir.path()).unwrap().join("shop");
    std::fs::create_dir_all(&folder).unwrap();
    git(&folder, &["init", "-q", "-b", "main"]);
    let file = folder.join("retry.rs");
    let commit = |text: &str, message: &str| {
        std::fs::write(&file, text).unwrap();
        git(&folder, &["add", "retry.rs"]);
        let (name, mail) = ("user.name=Dana", "user.email=dana@example.com");
        let sign = "commit.gpgsign=false";
        let args = ["-c", name, "-c", mail, "-c", sign, "commit", "-qm", message];
        git(&folder, &args);
    };
    commit("let tries = 1;\nsend();\n", "Send payments");
    commit(
        "let tries = 3;\nsend();\n",
        "Retry payments\n\nThe bank is slow.",
    );
    let view = opened(dir.path(), &folder, cx);
    let cx = &mut window(cx);
    view.update_in(cx, |w, window, cx| w.open_file(&file, window, cx));
    wait_for(&view, "the note", cx, &|w, cx| {
        let e = w.editor().unwrap().read(cx);
        !e.notes.is_empty() && !e.who
    });
    let e = view.read_with(cx, |w, _| w.editor().unwrap().clone());
    let (note, line) = e.read_with(cx, |e, _| e.notes[0]);
    assert_eq!(line, 0);
    // The pointer rests on it.
    cx.simulate_mouse_move(note.center(), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_for(&view, "its story", cx, &|w, cx| {
        let told = &w.editor().unwrap().read(cx).told;
        told.as_ref().is_some_and(|t| t.story.is_some())
    });
    e.read_with(cx, |e, _| {
        let story = e.told.as_ref().unwrap().story.clone().unwrap().unwrap();
        assert_eq!(story.message, "Retry payments\n\nThe bank is slow.");
        assert_eq!((story.files, story.added, story.removed), (1, 1, 1));
        let signs: String = story.change.iter().map(|l| l.0).collect();
        assert_eq!(signs, "-+ ");
    });
    press("open-commit", cx);
    wait_for(&view, "the commit", cx, &|w, _| {
        w.items().any(|i| matches!(i, Item::Diff(_)))
    });
    // Asked for with a command, on another line; any key puts it away.
    view.update_in(cx, |w, window, cx| w.open_file(&file, window, cx));
    cx.run_until_parked();
    put_cursor(&view, 16, cx);
    cx.dispatch_action(crate::base::actions::LineStory);
    cx.run_until_parked();
    e.read_with(cx, |e, _| {
        assert_eq!(e.told.as_ref().unwrap().of.summary, "Send payments")
    });
    cx.simulate_keystrokes("escape");
    e.read_with(cx, |e, _| assert!(e.told.is_none()));
}
