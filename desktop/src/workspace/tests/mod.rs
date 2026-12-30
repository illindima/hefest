//! The window as a whole, in a test's window. What the tests share is here.
#![allow(clippy::unwrap_used)]
pub use super::*;
pub use gpui::{
    ClipboardItem, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point,
};
pub use hefest_sys::trust;

pub mod agents;
mod code;
mod control;
mod files;
mod merge;
mod panes;
mod program;
mod repos;
mod search;
mod servers;
mod sessions;

/// A window with one file open and a letter typed into it.
pub fn edited(name: &str, cx: &mut TestAppContext) -> (Entity<Workspace>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("hefest-app-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.txt");
    std::fs::write(&file, "one\n").unwrap();
    let file = file.canonicalize().unwrap();
    cx.update(crate::base::actions::bind);
    cx.update(|cx| {
        cx.on_action(crate::quit);
    });
    let path = file.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut w = Workspace::new(None, window, cx);
        // The file alone: no folder scan or watcher, which need real threads.
        w.open_file(&path, window, cx);
        w
    });
    cx.simulate_input("x");
    cx.run_until_parked();
    view.read_with(cx, |w, cx| {
        let e = w.editor().unwrap();
        assert_eq!(e.read(cx).doc().text().to_string(), "xone\n");
        assert_eq!(w.unsaved(cx).len(), 1);
    });
    (view, file)
}

pub fn window(cx: &mut TestAppContext) -> VisualTestContext {
    VisualTestContext::from_window(cx.windows()[0], cx)
}

pub fn press(name: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(name).unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.run_until_parked();
}

/// `edited` with three more files open, as tabs of one pane.
pub fn four_tabs(name: &str, cx: &mut TestAppContext) -> (Entity<Workspace>, VisualTestContext) {
    let (view, file) = edited(name, cx);
    let mut cx = window(cx);
    for n in 1..=3 {
        let other = file.with_file_name(format!("{n}.txt"));
        std::fs::write(&other, "text\n").unwrap();
        view.update_in(&mut cx, |w, window, cx| w.open_file(&other, window, cx));
    }
    cx.run_until_parked();
    (view, cx)
}

pub fn names(w: &Workspace, cx: &App) -> Vec<Vec<String>> {
    let of = |id| w.groups[&id].items.iter().map(|i| w.describe(i, cx).1);
    panes(w).iter().map(|id| of(*id).collect()).collect()
}

/// All but the panel.
pub fn panes(w: &Workspace) -> Vec<PaneId> {
    let mut all = w.tree.leaves();
    all.retain(|id| *id != SIDE);
    all
}

/// A shell that is never started.
pub fn no_shell(w: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let spawn = hefest_term::Spawn {
        name: "zsh".into(),
        program: "/no/such/program".into(),
        args: Vec::new(),
        cwd: std::env::temp_dir(),
        env: Vec::new(),
    };
    w.add_terminal(spawn, DOCK, window, cx);
}

/// For what is about the menu itself.
pub fn with_menu(view: &Entity<Workspace>, cx: &mut VisualTestContext) {
    use hefest_core::config::desktop::AppLayout;
    view.update_in(cx, |w, window, cx| {
        w.set_layout(AppLayout::Solo, window, cx)
    });
    cx.run_until_parked();
}

/// An agent that is only said to run, in a pane beside the files.
pub fn agent(status: AgentStatus, view: &Entity<Workspace>, cx: &mut VisualTestContext) -> Item {
    let item = view.update_in(cx, |w, window, cx| {
        let spawn = hefest_term::Spawn {
            name: "claude".into(),
            program: "/no/such/program".into(),
            args: Vec::new(),
            cwd: std::env::temp_dir(),
            env: Vec::new(),
        };
        let pane = w.agent_pane();
        let agent = w.add_terminal(spawn, pane, window, cx);
        w.agents.pretend("Fix it", status, agent.clone());
        Item::Terminal(agent)
    });
    cx.run_until_parked();
    item
}

/// What an agent reports, one line for each event.
pub fn report(file: &Path, events: &[serde_json::Value]) {
    use std::io::Write;
    let mut open = std::fs::OpenOptions::new();
    let mut file = open.create(true).append(true).open(file).unwrap();
    for e in events {
        writeln!(file, "{e}").unwrap();
    }
}

/// Drags as a hand does: a little first, then on in steps, and let go where it is.
pub fn drag_slowly(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
    let none = Modifiers::default();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    for part in [0.01, 0.02, 0.3, 0.7, 1., 1.] {
        let at = from + (to - from) * part;
        cx.simulate_mouse_move(at, MouseButton::Left, none);
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    cx.run_until_parked();
}

/// A window as the app opens it, with the repository `web` and its worktree `cart`.
pub fn hosted(
    dir: &Path,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, PathBuf, VisualTestContext) {
    let [web, ..] = repos(dir);
    let to = "../web.worktrees/cart";
    git(&web, &["worktree", "add", "-q", "-b", "cart", to]);
    let cart = web.parent().unwrap().join("web.worktrees/cart");
    cx.update(crate::base::actions::bind);
    let (_, cx) =
        cx.add_window_view(|window, cx| crate::workspace::sessions::Host::new(None, window, cx));
    let view = cx.update(|_, cx| crate::workspace::sessions::all(cx).remove(0).1);
    view.update_in(cx, |w, window, cx| {
        let layout = hefest_core::config::desktop::AppLayout::Parallel;
        w.set_layout(layout, window, cx);
        w.open(&web, window, cx);
    });
    cx.run_until_parked();
    (view, cart, cx.clone())
}

pub fn in_front(cx: &mut VisualTestContext) -> Entity<Workspace> {
    cx.update(|_, cx| {
        let [front] = &crate::workspace::sessions::fronts(cx)[..] else {
            panic!("one is in front")
        };
        front.1.clone()
    })
}

/// Lets a search that waits for typing to pause run to its end.
pub fn settle_search(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
}

/// Until a fake server, which answers on a thread of its own, has said what it takes.
pub fn wait_for(
    view: &Entity<Workspace>,
    what: &str,
    cx: &mut VisualTestContext,
    done: &dyn Fn(&Workspace, &App) -> bool,
) {
    for _ in 0..500 {
        view.update(cx, |w, cx| {
            let heard = std::mem::take(&mut *w.lsp.heard.lock().unwrap());
            for (run, server, event) in heard {
                w.on_lsp(run, server, event, cx);
            }
        });
        cx.run_until_parked();
        if view.read_with(cx, |w, cx| done(w, cx)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("never happened: {what}");
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let id = ["-c", "user.name=T", "-c", "user.email=t@t"];
    let out = std::process::Command::new("git")
        .args(id)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// `web` and `api`, each with a commit and a change, and `docs`, which is no repository.
pub fn repos(dir: &Path) -> [PathBuf; 3] {
    let dir = dir.canonicalize().unwrap();
    let all = ["web", "api", "docs"].map(|n| dir.join(n));
    for (path, name) in all.iter().zip(["web", "api", "docs"]) {
        std::fs::create_dir(path).unwrap();
        std::fs::write(path.join("a.rs"), format!("fn of_{name}() {{}}\n")).unwrap();
        if name != "docs" {
            git(path, &["init", "-q", "-b", name]);
            git(path, &["config", "user.name", "T"]);
            git(path, &["config", "user.email", "t@t"]);
            git(path, &["add", "."]);
            git(path, &["commit", "-qm", &format!("Begin {name}")]);
            std::fs::write(path.join("new.rs"), "fn main() { of_api(); }\n").unwrap();
        }
    }
    all
}

pub fn opened(dir: &Path, folder: &Path, cx: &mut TestAppContext) -> Entity<Workspace> {
    cx.update(crate::base::actions::bind);
    let paths = Paths {
        config_dir: dir.join("config"),
        data_dir: dir.join("data"),
        state_dir: dir.join("state"),
        brain_dir: dir.join("brain"),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut w = Workspace::new(None, window, cx);
        w.paths = Some(paths);
        w.open_folder(folder.to_path_buf(), false, window, cx);
        w
    });
    cx.run_until_parked();
    view
}

pub fn labels(w: &Workspace) -> Vec<String> {
    let label = |g: &Git| g.status.as_ref().map(|s| s.head.label());
    w.repos().filter_map(|(_, g)| label(g)).collect()
}
