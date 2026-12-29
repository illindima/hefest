//! Hefest in a native window, on macOS and Windows. The editor, terminal, git and file watching
//! are the shared crates; only the drawing is here. Each folder is one part of the app, and
//! `workspace` is the window that holds them together.

// No console window beside it on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod agents;
mod app;
mod base;
mod brain;
mod code;
#[cfg(feature = "drive")]
mod drive;
mod frame;
mod git;
mod panes;
mod search;
mod tickets;
mod views;
mod workspace;
mod worktrees;

use crate::agents::{asks, others};
use crate::app::uninstall::Leaving;
use crate::app::{report, updates};
use crate::base::actions::{self, NewWindow, OpenFolder, Quit};
#[cfg(unix)]
use crate::base::path;
use crate::base::{icons, platform};
use crate::workspace::sessions::Host;
use crate::workspace::{Workspace, session, sessions};

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Instant;

use gpui::{
    App, AssetSource, Context, SharedString, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowOptions, point, prelude::*, px, size,
};

struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(icons::drawing(path).map(Cow::Borrowed))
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
        cx.new(|cx| Host::new(path, window, cx))
    })
    .detach_and_log_err(cx);
    updates::opened(cx);
}

/// Quits, once no window has unsaved work the user wants to keep.
fn quit(_: &Quit, cx: &mut App) {
    // A shortcut arrives while its window is busy with the key, and a busy window cannot be
    // asked about its files.
    cx.defer(|cx| ask_and_end(End::Quit, cx));
}

/// Quits the same way, and takes Hefest off this computer.
pub fn uninstall(leaving: Leaving, cx: &mut App) {
    cx.defer(|cx| ask_and_end(End::Uninstall(leaving), cx));
}

/// Quits the same way, then starts the app again with the folders that are open now.
pub fn restart(cx: &mut App) {
    cx.defer(|cx| {
        // The first of each window: those beside it come with it.
        let windows = cx.windows().into_iter();
        let roots = windows.filter_map(|w| {
            let all = sessions::in_window(w, cx);
            all.iter().find_map(|v| v.read(cx).root.clone())
        });
        let roots = roots.map(PathBuf::into_os_string).collect();
        ask_and_end(End::Again(roots), cx);
    });
}

#[derive(Clone)]
enum End {
    Quit,
    /// A new one opens these folders.
    Again(Vec<OsString>),
    Uninstall(Leaving),
}

/// Ends the app.
fn ask_and_end(end: End, cx: &mut App) {
    for handle in cx.windows() {
        let all = sessions::in_window(handle, cx);
        if all.iter().all(|v| v.read(cx).unsettled(cx).is_empty()) {
            continue;
        }
        let end = end.clone();
        let asked = handle.update(cx, |_, window, cx| {
            window.activate_window();
            let settled = sessions::settle(all, window, cx);
            window
                .spawn(cx, async move |cx| {
                    if settled.await {
                        let _ = cx.update(|window, cx| {
                            window.remove_window();
                            // Then the next window, if it has unsaved work too.
                            cx.defer(|cx| ask_and_end(end, cx));
                        });
                    }
                })
                .detach();
        });
        if asked.is_ok() {
            return;
        }
    }
    match end {
        End::Again(folders) => {
            if let Some(bundle) = hefest_update::app::own() {
                cx.set_restart_path(bundle);
            }
            cx.set_restart_arguments(folders);
            cx.restart();
        }
        End::Uninstall(leaving) => app::uninstall::leave(leaving, cx),
        End::Quit => cx.quit(),
    }
}

/// Runs as an agent's hook or as the MCP server of the brain or the window, started by agents, keeps an
/// agent running, reads a file for a preview, or deletes what is left after uninstalling.
fn serve(what: &str) {
    match what {
        "hook" => std::process::exit(hefest_agents::hooks::main()),
        "do" => {
            let words = std::env::args_os().skip(2);
            let words: Vec<String> = words.map(|w| w.to_string_lossy().into_owned()).collect();
            std::process::exit(hefest_agents::control::main(&words));
        }
        hefest_update::uninstall::WORD => hefest_update::uninstall::main(),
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
    if let Some(what @ ("hook" | "do" | "keep" | "look" | "mcp" | hefest_update::uninstall::WORD)) =
        std::env::args().nth(1).as_deref()
    {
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
    let state_dir = paths.as_ref().map(|p| p.state_dir.clone());
    let crashed = state_dir
        .as_deref()
        .is_some_and(hefest_update::report::crashed);
    if let Some(dir) = state_dir {
        hefest_update::report::watch(dir, "app", updates::VERSION);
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

    let timed = std::env::var_os("HEFEST_MAC_TIMING").is_some();
    let mark = move |what: &str| {
        if timed {
            eprintln!("{what} after {:?}", started.elapsed());
        }
    };
    mark("before the app");
    app.run(move |cx: &mut App| {
        mark("the app runs");
        actions::bind(cx);
        cx.on_action(quit);
        agents::control::watch_keys(cx);
        cx.on_action(|_: &NewWindow, cx| open_window(None, cx));
        // With no window open, there is nobody else to handle this one.
        cx.on_action(|_: &OpenFolder, cx| open_window(None, cx));
        cx.set_menus(actions::menus());
        cx.on_system_notification_response(|response, cx| {
            let action = response.action_id.as_ref();
            if action.is_some_and(|a| asks::respond(a, cx)) {
                return;
            }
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
        let host = agents::host(paths.as_ref());
        asks::start(&host, cx);
        others::start(&host, cx);
        let agents = paths.as_ref().map(agents::dir);
        cx.on_app_quit(move |cx| {
            for (_, view) in sessions::all(cx) {
                view.update(cx, |w, cx| {
                    w.save_session(cx);
                    w.keep_unsaved(true, cx);
                });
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
        mark("the window is there");
        if !cfg!(feature = "drive") {
            cx.activate(true);
        }
        if crashed {
            report::ask(cx);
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

        if timed {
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
                        mark("first frame");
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
    if let Some(found) = sessions::find(cx, |w| w.agents.get(id).is_some()) {
        sessions::go(found, move |w, window, cx| w.show_agent(id, window, cx), cx);
    }
}

/// Shows the window that has it open, else uses the empty window if there is one.
pub fn open_path(path: PathBuf, cx: &mut App) {
    let path = dunce::canonicalize(&path).unwrap_or(path);
    let folder = path.is_dir();
    let is_main = |w: &Workspace| w.root.as_ref() == Some(&path);
    let holds = |w: &Workspace| match folder {
        true => w.folders().contains(&path),
        false => w.folders().iter().any(|f| path.starts_with(f)),
    };
    if let Some(found) = sessions::find(cx, is_main).or_else(|| sessions::find(cx, holds)) {
        let show = move |w: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            if !folder {
                w.open_file(&path, window, cx);
            } else if w.root.as_ref() == Some(&path) {
                w.add_kept(window, cx);
            }
        };
        return sessions::go(found, show, cx);
    }
    match sessions::find(cx, Workspace::is_empty) {
        Some(found) => {
            sessions::go(found, move |w, window, cx| w.open(&path, window, cx), cx);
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
    #![allow(clippy::unwrap_used)]
    use super::file_path;

    /// What a folder of this program may use: itself, and what is below it. The rest is about the
    /// one window, and each part of it adds to `Workspace`.
    #[test]
    fn what_is_below_knows_nothing_of_what_is_above() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for (part, may) in [("base", &["base"][..]), ("views", &["base", "views"])] {
            let mut files = vec![source.join(part)];
            while let Some(file) = files.pop() {
                if file.is_dir() {
                    let inside = std::fs::read_dir(file).unwrap();
                    files.extend(inside.map(|e| e.unwrap().path()));
                    continue;
                }
                let text = std::fs::read_to_string(&file).unwrap();
                for used in text.split("crate::").skip(1) {
                    let end = used.find(|c: char| !c.is_alphanumeric() && c != '_');
                    let used = &used[..end.unwrap_or(used.len())];
                    assert!(may.contains(&used), "{} uses {used}", file.display());
                }
            }
        }
    }

    #[test]
    fn file_urls_become_paths() {
        let path = |u| file_path(u).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(path("file:///a%20b/%D0%B9").as_deref(), Some("/a b/й"));
        assert_eq!(path("file:///100%").as_deref(), Some("/100%"));
        assert_eq!(path("https://x"), None);
    }
}
