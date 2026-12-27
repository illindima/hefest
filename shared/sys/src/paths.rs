//! Per-OS locations for config, data and state (logs).
//!
//! | kind   | Windows                     | macOS / Linux                                  |
//! |--------|-----------------------------|------------------------------------------------|
//! | config | `%APPDATA%\hefest`           | `$XDG_CONFIG_HOME/hefest` or `~/.config/hefest`  |
//! | data   | `%LOCALAPPDATA%\hefest\data`  | `$XDG_DATA_HOME/hefest` or `~/.local/share/hefest` |
//! | state  | `%LOCALAPPDATA%\hefest\state` | `$XDG_STATE_HOME/hefest` or `~/.local/state/hefest` |
//!
//! macOS deliberately uses the XDG layout rather than `~/Library/Application Support`: that
//! is the convention for terminal tools and keeps dotfile setups portable. `HEFEST_CONFIG_DIR`,
//! `HEFEST_DATA_DIR` and `HEFEST_STATE_DIR` override everything (tests, portable installs).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

const APP: &str = "hefest";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
    /// The global brain: `~/.hefest/brain` (easy to find and to keep in git), or
    /// `$HEFEST_BRAIN_DIR`; with `$HEFEST_DATA_DIR` set (tests, portable setups), `<data>/brain`.
    pub brain_dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
#[error(
    "could not determine the home directory; set HEFEST_CONFIG_DIR, HEFEST_DATA_DIR and HEFEST_STATE_DIR"
)]
pub struct NoHomeDir;

/// Base directories reported by the OS, injected so path logic is testable on any host.
#[derive(Debug, Clone, Default)]
pub struct OsDirs {
    pub home: Option<PathBuf>,
    /// Windows roaming app data (`%APPDATA%`).
    pub roaming: Option<PathBuf>,
    /// Windows local app data (`%LOCALAPPDATA%`).
    pub local: Option<PathBuf>,
}

impl OsDirs {
    pub fn detect() -> Self {
        let base = directories::BaseDirs::new();
        Self {
            home: base.as_ref().map(|b| b.home_dir().to_path_buf()),
            roaming: base.as_ref().map(|b| b.config_dir().to_path_buf()),
            local: base.as_ref().map(|b| b.data_local_dir().to_path_buf()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    Unix,
}

impl Os {
    pub const fn current() -> Self {
        if cfg!(windows) { Os::Windows } else { Os::Unix }
    }
}

impl Paths {
    pub fn detect() -> Result<Self, NoHomeDir> {
        let p = Self::resolve(Os::current(), &OsDirs::detect(), |k| std::env::var_os(k))?;
        // The working folder changes on Windows.
        let whole = |p: PathBuf| std::path::absolute(&p).unwrap_or(p);
        Ok(Paths {
            config_dir: whole(p.config_dir),
            data_dir: whole(p.data_dir),
            state_dir: whole(p.state_dir),
            brain_dir: whole(p.brain_dir),
        })
    }

    /// Makes the folders for what Hefest keeps, which other users of the computer may not
    /// read: what was said to agents, commands, unsaved work.
    pub fn make_private(&self) {
        for dir in [&self.data_dir, &self.state_dir] {
            if let Err(e) = crate::files::private_dir(dir) {
                tracing::warn!("{}: {e}", dir.display());
            }
        }
    }

    /// Pure resolution logic: `env` reads environment variables.
    pub fn resolve(
        os: Os,
        dirs: &OsDirs,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self, NoHomeDir> {
        let var = |k: &str| env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let pick = |override_var: &str, default: Option<PathBuf>| {
            var(override_var).or(default).ok_or(NoHomeDir)
        };

        let brain = |data: &Path| {
            var("HEFEST_BRAIN_DIR")
                .or_else(|| var("HEFEST_DATA_DIR").map(|_| data.join("brain")))
                .or_else(|| dirs.home.as_ref().map(|h| h.join(".hefest").join("brain")))
                .unwrap_or_else(|| data.join("brain"))
        };
        match os {
            Os::Windows => {
                let local = dirs.local.clone().map(|l| l.join(APP));
                let data_dir = pick("HEFEST_DATA_DIR", local.as_ref().map(|l| l.join("data")))?;
                Ok(Paths {
                    config_dir: pick(
                        "HEFEST_CONFIG_DIR",
                        dirs.roaming.clone().map(|r| r.join(APP)),
                    )?,
                    brain_dir: brain(&data_dir),
                    data_dir,
                    state_dir: pick("HEFEST_STATE_DIR", local.as_ref().map(|l| l.join("state")))?,
                })
            }
            Os::Unix => {
                let xdg = |xdg_var: &str, fallback: &[&str]| {
                    // XDG says relative paths must be ignored.
                    var(xdg_var)
                        .filter(|p| p.is_absolute())
                        .or_else(|| dirs.home.as_ref().map(|h| join_all(h, fallback)))
                        .map(|p| p.join(APP))
                };
                let data_dir = pick(
                    "HEFEST_DATA_DIR",
                    xdg("XDG_DATA_HOME", &[".local", "share"]),
                )?;
                Ok(Paths {
                    config_dir: pick("HEFEST_CONFIG_DIR", xdg("XDG_CONFIG_HOME", &[".config"]))?,
                    brain_dir: brain(&data_dir),
                    data_dir,
                    state_dir: pick(
                        "HEFEST_STATE_DIR",
                        xdg("XDG_STATE_HOME", &[".local", "state"]),
                    )?,
                })
            }
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.yaml")
    }

    pub fn log_dir(&self) -> PathBuf {
        self.state_dir.join("logs")
    }

    pub fn layout_file(&self) -> PathBuf {
        self.data_dir.join("layout.json")
    }
}

fn join_all(base: &Path, parts: &[&str]) -> PathBuf {
    parts.iter().fold(base.to_path_buf(), |p, s| p.join(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn brain_dir_is_in_home_unless_redirected() {
        let dirs = OsDirs {
            home: Some("/home/u".into()),
            roaming: None,
            local: None,
        };
        let p = Paths::resolve(Os::Unix, &dirs, env(&[])).unwrap();
        assert_eq!(p.brain_dir, PathBuf::from("/home/u/.hefest/brain"));
        let p = Paths::resolve(Os::Unix, &dirs, env(&[("HEFEST_DATA_DIR", "/t/d")])).unwrap();
        assert_eq!(p.brain_dir, PathBuf::from("/t/d/brain"));
        let p = Paths::resolve(Os::Unix, &dirs, env(&[("HEFEST_BRAIN_DIR", "/b")])).unwrap();
        assert_eq!(p.brain_dir, PathBuf::from("/b"));
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |k| map.get(k).cloned()
    }

    fn unix_dirs() -> OsDirs {
        OsDirs {
            home: Some(PathBuf::from("/home/u")),
            ..Default::default()
        }
    }

    #[test]
    fn unix_defaults() {
        let p = Paths::resolve(Os::Unix, &unix_dirs(), env(&[])).unwrap();
        assert_eq!(p.config_dir, PathBuf::from("/home/u/.config/hefest"));
        assert_eq!(p.data_dir, PathBuf::from("/home/u/.local/share/hefest"));
        assert_eq!(p.state_dir, PathBuf::from("/home/u/.local/state/hefest"));
        assert_eq!(
            p.log_dir(),
            PathBuf::from("/home/u/.local/state/hefest/logs")
        );
    }

    // `/xdg` is not absolute on Windows.
    #[cfg(unix)]
    #[test]
    fn unix_xdg_respected_relative_ignored() {
        let p = Paths::resolve(
            Os::Unix,
            &unix_dirs(),
            env(&[
                ("XDG_CONFIG_HOME", "/xdg/cfg"),
                ("XDG_DATA_HOME", "rel/data"),
            ]),
        )
        .unwrap();
        assert_eq!(p.config_dir, PathBuf::from("/xdg/cfg/hefest"));
        assert_eq!(p.data_dir, PathBuf::from("/home/u/.local/share/hefest"));
    }

    #[test]
    fn overrides_win_and_empty_is_ignored() {
        let p = Paths::resolve(
            Os::Unix,
            &unix_dirs(),
            env(&[("HEFEST_CONFIG_DIR", "/tmp/c"), ("HEFEST_DATA_DIR", "")]),
        )
        .unwrap();
        assert_eq!(p.config_dir, PathBuf::from("/tmp/c"));
        assert_eq!(p.data_dir, PathBuf::from("/home/u/.local/share/hefest"));
    }

    #[test]
    fn windows_layout() {
        let dirs = OsDirs {
            home: Some(PathBuf::from(r"C:\Users\u")),
            roaming: Some(PathBuf::from(r"C:\Users\u\AppData\Roaming")),
            local: Some(PathBuf::from(r"C:\Users\u\AppData\Local")),
        };
        let p = Paths::resolve(Os::Windows, &dirs, env(&[])).unwrap();
        assert_eq!(
            p.config_dir,
            PathBuf::from(r"C:\Users\u\AppData\Roaming").join("hefest")
        );
        assert_eq!(
            p.data_dir,
            PathBuf::from(r"C:\Users\u\AppData\Local")
                .join("hefest")
                .join("data")
        );
        assert_eq!(
            p.state_dir,
            PathBuf::from(r"C:\Users\u\AppData\Local")
                .join("hefest")
                .join("state")
        );
    }

    #[test]
    fn missing_home_is_an_error_unless_overridden() {
        assert!(Paths::resolve(Os::Unix, &OsDirs::default(), env(&[])).is_err());
        let p = Paths::resolve(
            Os::Unix,
            &OsDirs::default(),
            env(&[
                ("HEFEST_CONFIG_DIR", "/c"),
                ("HEFEST_DATA_DIR", "/d"),
                ("HEFEST_STATE_DIR", "/s"),
            ]),
        );
        assert!(p.is_ok());
    }
}
