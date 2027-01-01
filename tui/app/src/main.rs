//! `hefest`: a cross-platform terminal workspace for AI-driven development.

mod agents;
mod app;
mod args;
mod awake;
mod keys;
mod logging;
mod plugins;
mod report;
mod services;
mod uninstall;
mod update;

use std::io::{self, BufWriter};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use crossterm::event::EventStream;
use hefest_agents::control;
use hefest_core::config::Config;
use hefest_core::plugin::Plugins;
use hefest_sys::terminal::TerminalOptions;
use hefest_sys::{Capabilities, Paths, TerminalGuard, install_panic_hook, restore_terminal};
use hefest_tui_state::{AppState, Keymap, StatusLevel};
use hefest_tui_view::{Glyphs, Theme};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::app::{App, LoopOptions};
use crate::args::{Args, Mode, USAGE};

fn main() -> ExitCode {
    let started = Instant::now();
    let args = match Args::parse(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("hefest: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(args, started) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            restore_terminal();
            tracing::error!("fatal: {e:#}");
            // It may have words of a plugin or a project in it.
            let text = format!("{e:#}");
            let lines: Vec<String> = text.lines().map(plugins::seen).collect();
            eprintln!("hefest: {}", lines.join("\n"));
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::print_stdout)]
fn run(args: Args, started: Instant) -> anyhow::Result<()> {
    match args.mode {
        Mode::Help => {
            print!("{USAGE}");
            return Ok(());
        }
        Mode::Version => {
            println!("hefest {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Mode::PrintDefaultConfig => {
            print!("{}", Config::template());
            return Ok(());
        }
        Mode::Hook => {
            // The agent waits for this, and reads what is printed: no logging setup.
            std::process::exit(hefest_agents::hooks::main());
        }
        Mode::Do(words) => std::process::exit(control::main(&words)),
        Mode::Look(kind) => {
            hefest_preview::main(&kind);
            return Ok(());
        }
        Mode::Keep(folder) => {
            hefest_agents::live::main(&folder);
            return Ok(());
        }
        Mode::Awake(words) => return awake::run(words),
        Mode::Update => return update::run(),
        Mode::Ui => return update::ui(args.workspace.as_deref(), &args.more),
        Mode::Run | Mode::StartupProbe | Mode::PrintPaths | Mode::Mcp | Mode::Keys => {}
        Mode::Report => return report::run(&Paths::detect()?),
        Mode::Uninstall => return uninstall::run(&Paths::detect()?),
        Mode::Plugin(_) | Mode::Agents(_) => {}
    }

    let paths = Paths::detect()?;
    let config_path = args.config.clone().unwrap_or_else(|| paths.config_file());
    if args.mode == Mode::PrintPaths {
        println!("config file: {}", config_path.display());
        println!("data dir:    {}", paths.data_dir.display());
        println!("log dir:     {}", paths.log_dir().display());
        println!("brain:       {}", paths.brain_dir.display());
        return Ok(());
    }

    if let Mode::Plugin(words) = &args.mode {
        let config = load_config(&config_path, args.config.is_some())?.0;
        let folder = hefest_plugins::folder(&paths.data_dir);
        return plugins::run(words, &folder, &config.plugins);
    }

    if let Mode::Agents(words) = &args.mode {
        return agents::run(words, &agents::host(&paths, None));
    }

    let _log_guard = logging::init(&paths.log_dir());
    if args.mode == Mode::Mcp {
        // stdout carries the protocol: nothing else may be printed.
        let workspace = match args.workspace.clone() {
            Some(w) => std::fs::canonicalize(&w).unwrap_or(w),
            None => std::env::current_dir()?,
        };
        let dirs = hefest_brain::Dirs::new(Some(&workspace), &paths.brain_dir);
        let embedder = hefest_brain::default_embedder(&paths.data_dir);
        tracing::info!(workspace = %workspace.display(), "serving the brain over MCP");
        let mut server = hefest_brain::mcp::Server::new(Some(workspace), dirs, embedder);
        server.serve(std::io::stdin().lock(), std::io::stdout().lock())?;
        return Ok(());
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        "starting"
    );

    let (mut config, mut warnings) = load_config(&config_path, args.config.is_some())?;
    let (installed, problems) = hefest_plugins::load(&hefest_plugins::folder(&paths.data_dir));
    warnings.extend(problems);
    let plugins = Plugins::new(installed, &config.plugins);
    plugins.add_agents(&mut config.agents);
    let caps = Capabilities::detect();
    // The keyboard protocol tells ctrl+shift+b from ctrl+b and reports Option/Alt reliably:
    // without it many shortcuts misfire. Known terminals are listed; others are asked.
    let full_keyboard = match std::env::var_os("HEFEST_KITTY_KEYBOARD") {
        Some(v) => v != "0",
        None => caps.kitty_keyboard || hefest_sys::terminal::query_keyboard_protocol(),
    };
    // `cmd` as the main modifier: on request, or automatically on macOS in terminals that
    // can report it. `ctrl` shortcuts keep working either way.
    let use_cmd = match config.keymap.modifier {
        hefest_core::config::ModifierMode::Cmd => true,
        hefest_core::config::ModifierMode::Ctrl => false,
        hefest_core::config::ModifierMode::Auto => cfg!(target_os = "macos") && full_keyboard,
    };
    if args.mode == Mode::Keys {
        return keys::run(full_keyboard, use_cmd);
    }
    let (keymap, keymap_warnings) = Keymap::with_options(&config.keymap.bindings, use_cmd);
    warnings.extend(keymap_warnings);

    tracing::info!(
        term_program = caps.term_program.as_deref().unwrap_or(""),
        full_keyboard,
        use_cmd,
        "keyboard"
    );
    let theme = Theme::new(config.ui.theme, caps.truecolor);
    let glyphs = Glyphs::new(config.ui.icons, caps.unicode);
    let frame_interval = Duration::from_secs(1) / u32::from(config.ui.max_fps.clamp(1, 240));
    let mouse = config.ui.mouse;
    let check_updates = config.ui.check_updates;

    let workspace = resolve_workspace(args.workspace.as_deref())?;
    let more = args.more.iter().map(|f| resolve_workspace(Some(f)));
    let more: Vec<std::path::PathBuf> = more.collect::<Result<_, _>>()?;
    let open_tree = args.workspace.is_some();
    paths.make_private();
    hefest_sys::process::leave_folder();
    let mut state = AppState::new(config, keymap);
    state.plugins = plugins;
    state.full_keyboard = full_keyboard;
    for w in &warnings {
        tracing::warn!("{w}");
    }
    if let Some(first) = warnings.first() {
        let more = match warnings.len() {
            1 => String::new(),
            n => format!(" (+{} more, see log)", n - 1),
        };
        state.set_status(format!("{first}{more}"), StatusLevel::Warn);
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("hefest-worker")
        .enable_all()
        .build()
        .context("starting async runtime")?;

    // Asked only once, so only when there is room to say it.
    if state.status.is_none() && hefest_update::report::crashed(&paths.state_dir) {
        let text = "Hefest crashed last time. To tell us: ctrl+] p, then \"report\"";
        state.set_status(text.to_string(), StatusLevel::Warn);
    }
    state.report_command = update::this("report");
    // The terminal is put back first, then it says what happened.
    install_panic_hook();
    hefest_update::report::watch(paths.state_dir.clone(), "terminal", update::CURRENT);
    let guard = TerminalGuard::enter(TerminalOptions {
        mouse,
        kitty_keyboard: full_keyboard,
    })
    .context("setting up terminal")?;
    let backend = CrosstermBackend::new(BufWriter::with_capacity(64 * 1024, io::stdout()));
    let mut terminal = Terminal::new(backend).context("creating terminal")?;

    // Hook settings and status events of this run's agents.
    let agent_dir = paths
        .state_dir
        .join("agents")
        .join(std::process::id().to_string());
    let opts = LoopOptions {
        frame_interval,
        exit_after_first_frame: args.mode == Mode::StartupProbe,
    };
    let result = runtime.block_on(async {
        let mut app = App::new(state, theme, glyphs, paths.layout_file());
        app.set_config_file(config_path.clone());
        app.set_trust_file(hefest_sys::trust::file(&paths.data_dir));
        app.set_offers_file(hefest_sys::offers::file(&paths.data_dir));
        app.set_workplaces_file(hefest_sys::workplaces::file(&paths.data_dir));
        app.set_repos_file(hefest_sys::repos::file(&paths.data_dir));
        app.set_tracker_dirs(&paths.config_dir, &paths.data_dir);
        app.set_sources_dir(paths.state_dir.join("sources"));
        app.set_made_dir(paths.state_dir.join("made"));
        app.set_recent_file(paths.data_dir.join("recent.json"));
        let check =
            (check_updates && args.mode == Mode::Run).then(|| paths.state_dir.join("update.json"));
        app.set_updates(update::command(), check);
        app.set_store(&app::session::database_path(&paths.data_dir));
        app.set_brain_dir(paths.brain_dir.clone(), paths.data_dir.clone());
        app.set_agent_dir(agent_dir.clone(), true);
        app.keep_agents(agents::host(&paths, Some(agent_dir.clone())));
        if open_tree {
            app.remember_workspace(workspace.clone());
        }
        app.open_workspace(workspace.clone());
        let restored = app.resume_session(&workspace) || app.open_setup(&workspace);
        if open_tree && !restored {
            // Opening a folder explicitly starts with its file tree, focused.
            app.dispatch(hefest_tui_state::Action::ToggleFileTree);
        }
        for folder in more {
            app.add_folder(folder);
        }
        let result = app::run_loop(&mut terminal, &mut app, EventStream::new(), opts).await;
        app.save_session_now();
        (result, app.agents_left())
    });
    let (result, left) = result;
    let first_frame = started.elapsed();
    let _ = std::fs::remove_dir_all(&agent_dir);

    drop(terminal);
    drop(guard);
    runtime.shutdown_timeout(Duration::from_millis(200));
    result?;

    if args.mode == Mode::StartupProbe {
        println!(
            "time to first frame: {:.1} ms",
            first_frame.as_secs_f64() * 1000.0
        );
    }
    if args.mode == Mode::Run && left > 0 {
        println!("{}", agents::left(left));
    }
    tracing::info!("exiting");
    Ok(())
}

/// The workspace folder: canonical, without the `\\?\` prefix on Windows.
fn resolve_workspace(arg: Option<&Path>) -> anyhow::Result<std::path::PathBuf> {
    let path = match arg {
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir().context("reading the current directory")?,
    };
    let canonical = dunce::canonicalize(&path)
        .with_context(|| format!("cannot open workspace {}", path.display()))?;
    if !canonical.is_dir() {
        anyhow::bail!("{} is not a folder", path.display());
    }
    Ok(canonical)
}

/// Loads the config. A missing default file means defaults. A broken file falls back to
/// defaults with a warning (the app should still start), but an explicitly requested
/// `--config` that cannot be read is an error.
fn load_config(path: &Path, explicit: bool) -> anyhow::Result<(Config, Vec<String>)> {
    match std::fs::read_to_string(path) {
        Ok(text) => match Config::from_yaml(&text) {
            Ok(ok) => Ok(ok),
            Err(e) => Ok((
                Config::default(),
                vec![format!("{} ({}); using defaults", e, path.display())],
            )),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound && !explicit => {
            Ok((Config::default(), Vec::new()))
        }
        Err(e) => {
            if explicit {
                Err(e).with_context(|| format!("reading config {}", path.display()))
            } else {
                Ok((
                    Config::default(),
                    vec![format!(
                        "could not read {}: {e}; using defaults",
                        path.display()
                    )],
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_loading_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.yaml");
        let (c, w) = load_config(&missing, false).unwrap();
        assert_eq!(c, Config::default());
        assert!(w.is_empty());
        assert!(load_config(&missing, true).is_err());

        let broken = dir.path().join("broken.yaml");
        std::fs::write(&broken, "ui: [\n").unwrap();
        let (c, w) = load_config(&broken, false).unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(w.len(), 1);

        let good = dir.path().join("good.yaml");
        std::fs::write(&good, "ui:\n  max_fps: 30\n  bogus: 1\n").unwrap();
        let (c, w) = load_config(&good, true).unwrap();
        assert_eq!(c.ui.max_fps, 30);
        assert_eq!(w.len(), 1);
    }
}
