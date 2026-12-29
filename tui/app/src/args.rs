//! Minimal argument parsing (no dependency; keeps startup lean).

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub config: Option<PathBuf>,
    pub mode: Mode,
    /// The workspace folder (default: the current directory).
    pub workspace: Option<PathBuf>,
    /// Folders to open with it.
    pub more: Vec<PathBuf>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Run,
    /// Render one frame, restore the terminal, print time-to-first-frame and exit.
    StartupProbe,
    Help,
    Version,
    PrintDefaultConfig,
    PrintPaths,
    /// Serve the project's brain over MCP on stdin/stdout (`hefest mcp`).
    Mcp,
    /// Controls the window an agent runs in: the words after `hefest do`.
    Do(Vec<String>),
    /// A Claude Code hook: report the event on stdin to Hefest (`hefest hook`).
    Hook,
    /// Keeps the agent described in this folder running, for Hefest itself (`hefest keep`).
    Keep(PathBuf),
    /// Reads a file for a preview, for Hefest itself (`hefest look`).
    Look(String),
    /// List or end the agents that run in the background: the words after `hefest agents`.
    Agents(Vec<String>),
    /// Keep the computer awake: the words after `hefest awake`.
    Awake(Vec<OsString>),
    /// Show each key as Hefest reads it (`hefest keys`).
    Keys,
    /// Install the newest release over this program (`hefest update`).
    Update,
    /// Tell those who make Hefest about a problem (`hefest report`).
    Report,
    /// Take Hefest off this computer (`hefest uninstall`).
    Uninstall,
    /// List, add, update or remove plugins: the words after `hefest plugin`.
    Plugin(Vec<String>),
    /// Open the folder in the app with its own window (`hefest ui`).
    Ui,
}

pub const USAGE: &str = "\
hefest: a terminal workspace for AI-driven development

USAGE:
    hefest [OPTIONS] [FOLDER] [MORE FOLDERS]
    hefest mcp [--workspace FOLDER]   Serve the notes (second brain) as an MCP server on
                                     stdin/stdout, for Claude Code, Copilot CLI…
    hefest do [WHAT] [NAME=VALUE …]   For agents that run in Hefest: open a file, a search or a
                                     session in its window. Alone, it lists what there is
    hefest hook                       Used by Claude Code hooks to report agent status
    hefest agents [stop ID|all]       List the agents that run in the background, or end them
    hefest awake [--for 2h] [--screen-off] [-- COMMAND]
                                     Keep the computer awake until ctrl+c, for a time, or
                                     while a command runs; the screen too, unless it may turn off
    hefest keys                       Show each key as Hefest receives it (esc twice quits):
                                     to check what your terminal sends
    hefest ui [FOLDER OR FILE]        Open it in the app for macOS and Windows, installed the first
                                     time; several folders open together in one window
    hefest plugin [add ADDRESS]       List the plugins, or install one after showing what it
                                     runs (`hefest plugin help` for the rest)
    hefest update                     Install the newest release in place of this hefest, and
                                     the app of the same release
    hefest report                     Report a problem; what is sent is shown first
    hefest uninstall                  Remove hefest and the app; what goes is shown first, and
                                     your settings and data stay unless you say otherwise

ARGS:
    [FOLDER]                   Workspace folder to open (default: current directory). With
                               several, search, files, git and agents work across them, and
                               they are open together the next time too

OPTIONS:
    -c, --config <PATH>        Use this config file instead of the default location
        --print-default-config Print a commented default config.yaml and exit
        --print-paths          Print config, data and log locations and exit
        --startup-probe        Render one frame, then print the time to first frame
    -V, --version              Print version and exit
    -h, --help                 Print this help and exit

ENVIRONMENT:
    HEFEST_LOG                  Log filter, e.g. `debug` or `hefest=trace` (default: info)
    HEFEST_CONFIG_DIR, HEFEST_DATA_DIR, HEFEST_STATE_DIR
                               Override the default locations
    HEFEST_APP                  The app to open and update, when it is not in its usual place
    HEFEST_ASCII=1              Use ASCII-only glyphs
    HEFEST_CLIPBOARD=memory     Do not use the system clipboard
";

impl Args {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
        let mut out = Args::default();
        let mut it = args.into_iter();
        let set_mode = |out: &mut Args, m: Mode| {
            if out.mode != Mode::Run && out.mode != m {
                return Err("conflicting options".to_string());
            }
            out.mode = m;
            Ok(())
        };
        while let Some(arg) = it.next() {
            let s = arg.to_string_lossy();
            match s.as_ref() {
                "-h" | "--help" => set_mode(&mut out, Mode::Help)?,
                "-V" | "--version" => set_mode(&mut out, Mode::Version)?,
                "--print-default-config" => set_mode(&mut out, Mode::PrintDefaultConfig)?,
                "--print-paths" => set_mode(&mut out, Mode::PrintPaths)?,
                "--startup-probe" => set_mode(&mut out, Mode::StartupProbe)?,
                "mcp" if out.workspace.is_none() && out.mode == Mode::Run => {
                    set_mode(&mut out, Mode::Mcp)?;
                }
                "do" if out.workspace.is_none() && out.mode == Mode::Run => {
                    let words = it.by_ref().map(|w| w.to_string_lossy().into_owned());
                    out.mode = Mode::Do(words.collect());
                }
                "hook" if out.workspace.is_none() && out.mode == Mode::Run => {
                    set_mode(&mut out, Mode::Hook)?;
                    // Which event it is for: the hook looks itself.
                    it.next();
                }
                "keep" if out.workspace.is_none() && out.mode == Mode::Run => {
                    let folder = it.next().ok_or("keep needs a folder")?;
                    out.mode = Mode::Keep(PathBuf::from(folder));
                }
                "look" if out.workspace.is_none() && out.mode == Mode::Run => {
                    let kind = it.next().ok_or("look needs a kind of file")?;
                    out.mode = Mode::Look(kind.to_string_lossy().into_owned());
                }
                "agents" if out.workspace.is_none() && out.mode == Mode::Run => {
                    let words = it.by_ref().map(|a| a.to_string_lossy().into_owned());
                    out.mode = Mode::Agents(words.collect());
                }
                "awake" if out.workspace.is_none() && out.mode == Mode::Run => {
                    out.mode = Mode::Awake(it.by_ref().collect());
                }
                "keys" if out.workspace.is_none() && out.mode == Mode::Run => {
                    set_mode(&mut out, Mode::Keys)?;
                }
                "update" if out.workspace.is_none() && out.mode == Mode::Run => {
                    set_mode(&mut out, Mode::Update)?;
                }
                "report" if out.workspace.is_none() && out.mode == Mode::Run => {
                    set_mode(&mut out, Mode::Report)?;
                }
                "uninstall" if out.workspace.is_none() && out.mode == Mode::Run => {
                    set_mode(&mut out, Mode::Uninstall)?;
                }
                "plugin" if out.workspace.is_none() && out.mode == Mode::Run => {
                    let words = it.by_ref().map(|a| a.to_string_lossy().into_owned());
                    out.mode = Mode::Plugin(words.collect());
                }
                "ui" if out.workspace.is_none() && out.mode == Mode::Run => {
                    set_mode(&mut out, Mode::Ui)?;
                }
                "-w" | "--workspace" => {
                    let path = it.next().ok_or("--workspace needs a folder")?;
                    if out.workspace.is_some() {
                        return Err("only one workspace folder can be given".to_string());
                    }
                    out.workspace = Some(PathBuf::from(path));
                }
                "-c" | "--config" => {
                    let path = it.next().ok_or("--config needs a path")?;
                    out.config = Some(PathBuf::from(path));
                }
                other => {
                    if let Some(path) = other.strip_prefix("--config=") {
                        out.config = Some(PathBuf::from(path));
                    } else if other.starts_with('-') && other != "-" {
                        return Err(format!("unknown argument `{other}`"));
                    } else if out.workspace.is_some() && matches!(out.mode, Mode::Run | Mode::Ui) {
                        out.more.push(PathBuf::from(arg));
                    } else if out.workspace.is_some() {
                        return Err("only one workspace folder can be given".to_string());
                    } else {
                        out.workspace = Some(PathBuf::from(arg));
                    }
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(v: &[&str]) -> Result<Args, String> {
        Args::parse(v.iter().map(OsString::from))
    }

    #[test]
    fn parses_options() {
        assert_eq!(parse(&[]).unwrap(), Args::default());
        assert_eq!(parse(&["-V"]).unwrap().mode, Mode::Version);
        assert_eq!(parse(&["keys"]).unwrap().mode, Mode::Keys);
        assert_eq!(parse(&["update"]).unwrap().mode, Mode::Update);
        assert_eq!(parse(&["uninstall"]).unwrap().mode, Mode::Uninstall);
        assert_eq!(
            parse(&["awake", "--", "make", "-j"]).unwrap().mode,
            Mode::Awake(vec!["--".into(), "make".into(), "-j".into()])
        );
        assert_eq!(
            parse(&["do", "search", "text=-V", "--mcp"]).unwrap().mode,
            Mode::Do(vec!["search".into(), "text=-V".into(), "--mcp".into()])
        );
        assert_eq!(parse(&["ui"]).unwrap().mode, Mode::Ui);
        assert_eq!(
            parse(&["plugin", "add", "a/b", "-y"]).unwrap().mode,
            Mode::Plugin(vec!["add".into(), "a/b".into(), "-y".into()])
        );
        let a = parse(&["ui", "src"]).unwrap();
        assert_eq!(
            (a.mode, a.workspace),
            (Mode::Ui, Some(PathBuf::from("src")))
        );
        let a = parse(&["--config", "x.yaml", "--startup-probe"]).unwrap();
        assert_eq!(a.config, Some(PathBuf::from("x.yaml")));
        assert_eq!(a.mode, Mode::StartupProbe);
        assert_eq!(
            parse(&["--config=y.yaml"]).unwrap().config,
            Some(PathBuf::from("y.yaml"))
        );
        assert_eq!(
            parse(&["src"]).unwrap().workspace,
            Some(PathBuf::from("src"))
        );
    }

    #[test]
    fn takes_several_folders_to_open_together() {
        let a = parse(&["web", "api", "docs"]).unwrap();
        assert_eq!(a.workspace, Some(PathBuf::from("web")));
        assert_eq!(a.more, [PathBuf::from("api"), PathBuf::from("docs")]);
        assert_eq!(parse(&["ui", "web", "api"]).unwrap().more.len(), 1);
        assert!(parse(&["mcp", "-w", "web", "api"]).is_err());
    }

    #[test]
    fn parses_mcp() {
        let a = parse(&["mcp", "--workspace", "/w"]).unwrap();
        assert_eq!(a.mode, Mode::Mcp);
        assert_eq!(a.workspace, Some(PathBuf::from("/w")));
        // A folder called mcp is still a folder after another argument.
        assert_eq!(parse(&["./mcp"]).unwrap().mode, Mode::Run);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["--config"]).is_err());
        assert!(parse(&["-h", "-V"]).is_err());
    }
}
