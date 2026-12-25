//! Hefest in a native window, on macOS and Windows. The editor, terminal, git and file watching
//! are the terminal app's own crates; only the drawing is new.

// No console window beside it on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod agents;
mod assist;
mod board;
mod brain;
mod chrome;
mod commands;
mod diff_view;
#[cfg(feature = "drive")]
mod drive;
mod editor_view;
mod files;
mod find;
mod git;
mod input;
mod kept;
mod keys;
mod log_view;
mod lsp;
mod markdown_view;
mod nav;
mod others;
mod panes;
#[cfg(unix)]
mod path;
mod picker;
mod platform;
mod preview;
mod search;
mod session;
mod settings;
mod side;
mod sizes;
mod tasks;
mod terminal_view;
mod theme;
mod tree;
mod ui;
mod updates;
mod welcome;
mod workspace;

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Instant;

use gpui::{
    App, AssetSource, SharedString, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, point, prelude::*, px, size,
};

use actions::{NewWindow, OpenFolder, Quit};
use workspace::Workspace;

struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        macro_rules! icons {
            ($($name:literal)*) => {
                match path {
                    $($name => Some(include_bytes!(concat!("../assets/", $name, ".svg")).as_slice()),)*
                    _ => None,
                }
            };
        }
        let icon = icons!(
            "play" "play-big" "right" "down" "close" "plus" "file" "terminal" "sidebar" "branch" "search" "folder"
            "files" "agent" "copilot" "brain" "more" "check" "minus" "undo" "refresh" "up" "pull"
            "history" "split" "error" "warning" "note" "edit" "trash" "copy" "globe" "command"
            "zoom" "eye" "eye-small" "commit" "comment" "fold" "pin" "keyboard" "file-text" "file-code" "file-image"
            "folder-big" "search-big" "commit-big" "agent-big" "brain-big" "warning-big"
            "history-big" "terminal-big" "copilot-big" "file-big" "split-big" "pull-big"
            "command-big" "sliders" "sliders-big" "branch-big" "plus-small" "minus-small" "close-small" "down-small" "up-small" "pull-small" "undo-small" "more-small" "refresh-small" "fold-small" "unfold-small" "left-small" "right-small" "copy-small" "edit-small" "pin-small" "split-small" "zoom-small" "folder-small" "agent-small" "copilot-small"
        );
        Ok(icon.map(Cow::Borrowed))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub fn open_window(path: Option<PathBuf>, cx: &mut App) {
    // While being driven by a script, stay behind what the person is doing.
    let quiet = cfg!(feature = "drive");
    let (display_id, bounds) = session::window_place(cx);
    let options = WindowOptions {
        display_id,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Hefest".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.), px(15.))),
        }),
        window_background: WindowBackgroundAppearance::Opaque,
        window_min_size: Some(size(px(560.), px(360.))),
        focus: !quiet,
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        // It has given the keyboard to what it opened.
        cx.new(|cx| Workspace::new(path, window, cx))
    })
    .detach_and_log_err(cx);
    updates::opened(cx);
}

/// Quits, once no window has unsaved work the user wants to keep.
fn quit(_: &Quit, cx: &mut App) {
    // A shortcut arrives while its window is busy with the key, and a busy window cannot be
    // asked about its files.
    cx.defer(|cx| ask_and_end(None, cx));
}

/// Quits the same way, then starts the app again with the folders that are open now.
pub fn restart(cx: &mut App) {
    cx.defer(|cx| {
        let windows = cx.windows().into_iter();
        let roots = windows.filter_map(|w| w.downcast::<Workspace>()?.read(cx).ok()?.root.clone());
        let roots = roots.map(PathBuf::into_os_string).collect();
        ask_and_end(Some(roots), cx);
    });
}

/// Ends the app; with `again`, a new one opens those folders.
fn ask_and_end(again: Option<Vec<OsString>>, cx: &mut App) {
    for handle in cx.windows() {
        let Some(handle) = handle.downcast::<Workspace>() else {
            continue;
        };
        let asked = handle.update(cx, |w, window, cx| {
            let unsaved = w.unsaved(cx);
            if unsaved.is_empty() {
                return false;
            }
            window.activate_window();
            let settled = w.settle(unsaved, window, cx);
            let again = again.clone();
            cx.spawn_in(window, async move |_, cx| {
                if settled.await {
                    let _ = cx.update(|window, cx| {
                        window.remove_window();
                        // Then the next window, if it has unsaved work too.
                        cx.defer(|cx| ask_and_end(again, cx));
                    });
                }
            })
            .detach();
            true
        });
        if asked.unwrap_or(false) {
            return;
        }
    }
    match again {
        Some(folders) => {
            if let Some(bundle) = hefest_update::app::own() {
                cx.set_restart_path(bundle);
            }
            cx.set_restart_arguments(folders);
            cx.restart();
        }
        None => cx.quit(),
    }
}

/// Runs as an agent's hook or as the brain's MCP server, both started by agents, keeps an
/// agent running, or reads a file for a preview.
fn serve(what: &str) {
    match what {
        "hook" => hefest_agents::hooks::main(),
        "look" => {
            if let Some(kind) = std::env::args().nth(2) {
                hefest_preview::main(&kind);
            }
        }
        "keep" => {
            if let Some(folder) = std::env::args_os().nth(2) {
                hefest_agents::live::main(&PathBuf::from(folder));
            }
        }
        _ => {
            let mut args = std::env::args_os()
                .skip_while(|a| a != "--workspace")
                .skip(1);
            let folder = args
                .next()
                .map(PathBuf::from)
                .or(std::env::current_dir().ok());
            let (Some(folder), Ok(paths)) = (folder, hefest_sys::Paths::detect()) else {
                return;
            };
            let dirs = hefest_brain::Dirs::new(Some(&folder), &paths.brain_dir);
            let embedder = hefest_brain::default_embedder(&paths.data_dir);
            let mut server = hefest_brain::mcp::Server::new(Some(folder), dirs, embedder);
            let _ = server.serve(std::io::stdin().lock(), std::io::stdout().lock());
        }
    }
}

fn main() {
    let started = Instant::now();
    if let Some(what @ ("hook" | "keep" | "look" | "mcp")) = std::env::args().nth(1).as_deref() {
        serve(what);
        return;
    }
    // Asked by an update, to see that the new app starts.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("hefest-app {}", updates::VERSION);
        return;
    }
    let paths = hefest_sys::Paths::detect().ok();
    #[cfg(unix)]
    path::fix(paths.as_ref());
    let open = std::env::args_os().skip(1).map(PathBuf::from);
    let mut open: Vec<PathBuf> = open.map(|p| std::path::absolute(&p).unwrap_or(p)).collect();
    if let Some(paths) = &paths {
        paths.make_private();
    }
    hefest_sys::process::leave_folder();
    let app = gpui_platform::application().with_assets(Icons);

    // Folders dropped on the Dock icon, or `open -a Hefest folder`.
    let (send, mut opened) = futures::channel::mpsc::unbounded::<Vec<String>>();
    app.on_open_urls(move |urls| {
        let _ = send.unbounded_send(urls);
    });
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_window(None, cx);
        }
    });

    app.run(move |cx: &mut App| {
        actions::bind(cx);
        cx.on_action(quit);
        cx.on_action(|_: &NewWindow, cx| open_window(None, cx));
        // With no window open, there is nobody else to handle this one.
        cx.on_action(|_: &OpenFolder, cx| open_window(None, cx));
        cx.set_menus(actions::menus());
        cx.on_system_notification_response(|response, cx| {
            let id = response
                .tag
                .strip_prefix("agent-")
                .and_then(|n| n.parse().ok());
            if let Some(id) = id {
                show_agent(id, cx);
            }
            if let Some(id) = response.tag.strip_prefix("live-") {
                others::show(id, cx);
            }
        });
        others::start(&agents::host(paths.as_ref()), cx);
        let agents = paths.as_ref().map(agents::dir);
        cx.on_app_quit(move |cx| {
            for w in cx.windows() {
                if let Some(w) = w.downcast::<Workspace>() {
                    let _ = w.update(cx, |w, _, cx| {
                        w.save_session(cx);
                        w.keep_unsaved(true, cx);
                    });
                }
            }
            if let Some(agents) = &agents {
                let _ = std::fs::remove_dir_all(agents);
            }
            async {}
        })
        .detach();
        // A driven run only asks a test server.
        let look = cfg!(not(feature = "drive")) || std::env::var_os("HEFEST_RELEASES").is_some();
        let look = look && workspace::checks_updates(paths.as_ref());
        updates::start(paths.as_ref(), look, cx);
        if open.is_empty() {
            open_window(None, cx);
        }
        for path in open.drain(..) {
            open_window(Some(path), cx);
        }
        if !cfg!(feature = "drive") {
            cx.activate(true);
        }

        cx.spawn(async move |cx| {
            use futures::StreamExt;
            while let Some(urls) = opened.next().await {
                cx.update(|cx| {
                    for path in urls.iter().filter_map(|u| file_path(u)) {
                        open_path(path, cx);
                    }
                });
            }
        })
        .detach();

        if std::env::var_os("HEFEST_MAC_TIMING").is_some() {
            cx.spawn(async move |cx| {
                let window = loop {
                    if let Some(w) = cx.update(|cx| cx.windows().first().copied()) {
                        break w;
                    }
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1))
                        .await;
                };
                let _ = window.update(cx, |_, window, _| {
                    window.on_next_frame(move |_, _| {
                        eprintln!("first frame after {:?}", started.elapsed());
                    });
                });
            })
            .detach();
        }
        #[cfg(feature = "drive")]
        drive::start(cx);
    });
}

/// Its notification was clicked.
pub fn show_agent(id: u64, cx: &mut App) {
    cx.activate(true);
    for w in cx.windows() {
        let Some(w) = w.downcast::<Workspace>() else {
            continue;
        };
        let _ = w.update(cx, |w, window, cx| {
            if w.agents.get(id).is_some() {
                window.activate_window();
                w.show_agent(id, window, cx);
            }
        });
    }
}

/// Shows the window that has it open, else uses the empty window if there is one.
pub fn open_path(path: PathBuf, cx: &mut App) {
    let path = dunce::canonicalize(&path).unwrap_or(path);
    let find = |cx: &App, is_it: &dyn Fn(&Workspace) -> bool| {
        let all = cx.windows().into_iter();
        all.filter_map(|w| w.downcast::<Workspace>())
            .find(|w| w.read(cx).is_ok_and(is_it))
    };
    let folder = path.is_dir();
    let is_main = |w: &Workspace| w.root.as_ref() == Some(&path);
    let holds = |w: &Workspace| match folder {
        true => w.folders().contains(&path),
        false => w.folders().iter().any(|f| path.starts_with(f)),
    };
    if let Some(w) = find(cx, &is_main).or_else(|| find(cx, &holds)) {
        let _ = w.update(cx, |w, window, cx| {
            window.activate_window();
            if !folder {
                w.open_file(&path, window, cx);
            } else if w.root.as_ref() == Some(&path) {
                w.add_kept(window, cx);
            }
        });
        return;
    }
    match find(cx, &Workspace::is_empty) {
        Some(w) => {
            let _ = w.update(cx, |w, window, cx| w.open(&path, window, cx));
        }
        None => open_window(Some(path), cx),
    }
}

/// The path in a `file://` URL.
fn file_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    // `file:///C:/work`: the drive comes first in a path.
    let rest = if platform::MAC {
        rest
    } else {
        rest.trim_start_matches('/')
    };
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| rest.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    #[cfg(unix)]
    return Some(<OsString as std::os::unix::ffi::OsStringExt>::from_vec(out).into());
    #[cfg(not(unix))]
    String::from_utf8(out).ok().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::file_path;

    #[test]
    fn file_urls_become_paths() {
        let path = |u| file_path(u).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(path("file:///a%20b/%D0%B9").as_deref(), Some("/a b/й"));
        assert_eq!(path("file:///100%").as_deref(), Some("/100%"));
        assert_eq!(path("https://x"), None);
    }
}
