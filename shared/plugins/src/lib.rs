//! Plugins that are installed: each in a folder of its name, with its `plugin.yaml`, the
//! files that names, and a note of where it came from. Nothing else of a plugin's source is
//! kept, and nothing is run to install one.
//!
//! What is fetched may come from anyone. It is only data until the user has seen which
//! programs it runs and agreed.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, bail};
use hefest_core::plugin::{FILE, Plugin};
use hefest_sys::process::background_command;
use serde::{Deserialize, Serialize};

/// The note of where a plugin came from.
const ORIGIN: &str = "origin.json";
const MAX_BYTES: u64 = 1024 * 1024;

/// Where plugins are installed.
pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("plugins")
}

/// Where a plugin came from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Origin {
    /// As it was given to `hefest plugin add`.
    pub address: String,
    /// The commit, if it is from a repository.
    #[serde(default)]
    pub commit: String,
}

/// A plugin's address.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    Folder(PathBuf),
    Repository {
        url: String,
        branch: Option<String>,
        folder: PathBuf,
    },
}

/// Reads `owner/repo`, an `https://` address (GitHub's `/tree/branch/folder` too),
/// `git@host:owner/repo`, or the path of a folder.
fn source(address: &str) -> anyhow::Result<Source> {
    let address = address.trim();
    if address.starts_with('.') || Path::new(address).is_absolute() {
        let path = std::fs::canonicalize(address).with_context(|| address.to_string())?;
        return Ok(Source::Folder(path));
    }
    if address.contains(|c: char| c.is_whitespace() || c.is_control()) || address.starts_with('-') {
        bail!("{address:?} is not an address");
    }
    let repository = |url: String| Source::Repository {
        url,
        branch: None,
        folder: PathBuf::new(),
    };
    if address.starts_with("git@") {
        return Ok(repository(address.to_string()));
    }
    let rest = address
        .strip_prefix("https://github.com/")
        .or_else(|| address.strip_prefix("github.com/"));
    if rest.is_none() && address.starts_with("https://") {
        return Ok(repository(address.to_string()));
    }
    if rest.is_none() && address.contains(':') {
        // Git knows ways that run programs, or that nobody can check.
        bail!("only https:// addresses and git@… are used, not {address}");
    }
    let parts: Vec<&str> = rest
        .unwrap_or(address)
        .trim_end_matches('/')
        .split('/')
        .collect();
    let name = |s: &str| {
        let ok = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        !s.is_empty() && !s.starts_with(['.', '-']) && s.chars().all(ok)
    };
    let (owner, repo, inside) = match parts[..] {
        [owner, repo] => (owner, repo, None),
        [owner, repo, "tree", branch, ref folder @ ..] => (owner, repo, Some((branch, folder))),
        _ => bail!("{address} is not an address: expected owner/repository"),
    };
    if !name(owner)
        || !name(repo)
        || inside.is_some_and(|(b, f)| !name(b) || !f.iter().all(|p| name(p)))
    {
        bail!("{address} is not an address: expected owner/repository");
    }
    Ok(Source::Repository {
        url: format!(
            "https://github.com/{owner}/{}",
            repo.trim_end_matches(".git")
        ),
        branch: inside.map(|(b, _)| b.to_string()),
        folder: inside.map(|(_, f)| f.iter().collect()).unwrap_or_default(),
    })
}

/// The text of a file of a plugin: right in its folder, and not a link to somewhere else.
fn read(folder: &Path, name: &str) -> anyhow::Result<String> {
    let mut parts = Path::new(name).components();
    let plain = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    );
    if !plain || name.contains(['/', '\\', ':']) || name.starts_with('.') || name == ORIGIN {
        bail!("{name} cannot be a file of a plugin");
    }
    let path = folder.join(name);
    let Ok(about) = std::fs::symlink_metadata(&path) else {
        bail!("there is no {name}");
    };
    if !about.is_file() || about.len() > MAX_BYTES {
        bail!("{name} is not a file of up to 1 MB");
    }
    std::fs::read_to_string(&path).with_context(|| format!("reading {name}"))
}

/// Reads the plugin in a folder, with what to warn about and its files.
fn open(folder: &Path) -> anyhow::Result<(Plugin, Vec<String>, BTreeMap<String, String>)> {
    let yaml = read(folder, FILE)?;
    let (plugin, warnings) = Plugin::from_yaml(&yaml, &|name| read(folder, name).ok())?;
    let mut files = plugin.texts.clone();
    files.insert(FILE.to_string(), yaml);
    Ok((plugin, warnings, files))
}

/// A plugin that is not installed yet.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub plugin: Plugin,
    pub warnings: Vec<String>,
    pub origin: Origin,
    /// Everything there is to install.
    pub files: BTreeMap<String, String>,
}

/// Gets the plugin at an address, to look at. A repository comes through `git`.
pub fn fetch(address: &str) -> anyhow::Result<Fetched> {
    let mut origin = Origin {
        address: address.trim().to_string(),
        commit: String::new(),
    };
    let temporary;
    let dir = match source(address)? {
        Source::Folder(path) => {
            origin.address = path.to_string_lossy().into_owned();
            path
        }
        Source::Repository {
            url,
            branch,
            folder,
        } => {
            temporary = tempfile::Builder::new()
                .prefix("hefest-plugin-")
                .tempdir()?;
            let to = temporary.path().join("source");
            let mut clone = background_command("git");
            // Links and large files are not wanted, and nobody is there to type a password.
            clone
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_LFS_SKIP_SMUDGE", "1")
                .args([
                    "-c",
                    "core.symlinks=false",
                    "clone",
                    "--quiet",
                    "--depth",
                    "1",
                ])
                .args(["--single-branch", "--no-tags"]);
            if let Some(branch) = branch {
                clone.arg("--branch").arg(branch);
            }
            git(clone.arg("--").arg(&url).arg(&to)).with_context(|| format!("getting {url}"))?;
            let head = background_command("git")
                .arg("-C")
                .arg(&to)
                .args(["rev-parse", "HEAD"])
                .output()?;
            origin.commit = String::from_utf8_lossy(&head.stdout).trim().to_string();
            to.join(folder)
        }
    };
    let (plugin, warnings, files) = open(&dir)?;
    Ok(Fetched {
        plugin,
        warnings,
        origin,
        files,
    })
}

fn git(command: &mut std::process::Command) -> anyhow::Result<()> {
    let out = command.output().context("running git (is it installed?)")?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        // Another computer's words: only what can be seen.
        let text = text
            .trim()
            .replace(|c: char| c.is_control() && c != '\n', "");
        bail!("{text}");
    }
    Ok(())
}

/// Puts a plugin in the plugins' folder, in place of one of the same name.
pub fn install(plugins: &Path, new: &Fetched) -> anyhow::Result<()> {
    std::fs::create_dir_all(plugins)?;
    // Whole or not at all: written beside it, then moved.
    let tmp = tempfile::Builder::new()
        .prefix(".new-")
        .tempdir_in(plugins)?;
    let ready = tmp.path().join("new");
    std::fs::create_dir(&ready)?;
    for (name, text) in &new.files {
        std::fs::write(ready.join(name), text)?;
    }
    std::fs::write(ready.join(ORIGIN), serde_json::to_vec_pretty(&new.origin)?)?;
    let to = plugins.join(&new.plugin.name);
    let old = tmp.path().join("old");
    let replaces = to.exists();
    if replaces {
        std::fs::rename(&to, &old)?;
    }
    if let Err(e) = std::fs::rename(&ready, &to) {
        if replaces {
            std::fs::rename(&old, &to)?;
        }
        return Err(e).context("installing");
    }
    Ok(())
}

/// Deletes an installed plugin.
pub fn remove(plugins: &Path, name: &str) -> anyhow::Result<()> {
    // The name is checked by finding it: it leads nowhere else.
    if !installed(plugins).iter().any(|p| p.name == name) {
        bail!("no plugin {name} is installed");
    }
    std::fs::remove_dir_all(plugins.join(name)).with_context(|| format!("deleting {name}"))
}

/// One folder of the plugins' folder.
#[derive(Debug)]
pub struct Installed {
    pub name: String,
    /// The plugin, or why it cannot be used.
    pub plugin: Result<Plugin, String>,
    pub files: BTreeMap<String, String>,
    pub origin: Origin,
}

/// Everything installed, by name.
pub fn installed(plugins: &Path) -> Vec<Installed> {
    let folders = std::fs::read_dir(plugins).into_iter().flatten().flatten();
    let mut out: Vec<Installed> = folders
        .filter(|f| f.path().join(FILE).is_file())
        .filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            let (plugin, files) = match open(&f.path()) {
                Ok((p, ..)) if p.name != name => {
                    (Err(format!("it calls itself {}", p.name)), BTreeMap::new())
                }
                Ok((p, _, files)) => (Ok(p), files),
                Err(e) => (Err(format!("{e:#}")), BTreeMap::new()),
            };
            let origin = std::fs::read(f.path().join(ORIGIN)).ok();
            let origin = origin.and_then(|o| serde_json::from_slice(&o).ok());
            Some(Installed {
                name,
                plugin,
                files,
                origin: origin.unwrap_or_default(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The installed plugins that can be used, and what is wrong with the others.
pub fn load(plugins: &Path) -> (Vec<Plugin>, Vec<String>) {
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for p in installed(plugins) {
        match p.plugin {
            Ok(plugin) => good.push(plugin),
            Err(e) => bad.push(format!("plugin {} is not used: {e}", p.name)),
        }
    }
    (good, bad)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn addresses_are_read_and_odd_ones_refused() {
        let repo = |a: &str| match source(a).unwrap() {
            Source::Repository {
                url,
                branch,
                folder,
            } => (url, branch.unwrap_or_default(), folder),
            Source::Folder(_) => panic!("{a}"),
        };
        let url = "https://github.com/me/tool".to_string();
        let plain = (url.clone(), String::new(), PathBuf::new());
        for a in [
            "me/tool",
            "github.com/me/tool",
            "https://github.com/me/tool/",
            "https://github.com/me/tool.git",
        ] {
            assert_eq!(repo(a), plain, "{a}");
        }
        let deep = repo("https://github.com/me/tool/tree/main/plugins/go");
        assert_eq!(deep, (url, "main".into(), PathBuf::from("plugins/go")));
        assert_eq!(repo("https://git.example/a/b").0, "https://git.example/a/b");
        for bad in [
            "tool",
            "ext::sh -c id",
            "ext::sh",
            "file:///etc",
            "http://github.com/me/tool",
            "--upload-pack=x/y",
            "me/tool/tree/main/../..",
            "me/-x",
        ] {
            assert!(source(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_plugin_is_installed_replaced_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (from, plugins) = (dir.path().join("from"), dir.path().join("plugins"));
        std::fs::create_dir(&from).unwrap();
        let yaml = "name: mine\nservers:\n  - languages: [sql]\n    run: [{command: node, args: ['-e', '{text:s.js}']}]\n";
        std::fs::write(from.join(FILE), yaml).unwrap();
        let address = from.to_string_lossy().into_owned();
        assert!(fetch(&address).is_err(), "its file is missing");
        std::fs::write(from.join("s.js"), "one").unwrap();
        std::fs::write(from.join("other"), "not kept").unwrap();
        for text in ["one", "two"] {
            std::fs::write(from.join("s.js"), text).unwrap();
            install(&plugins, &fetch(&address).unwrap()).unwrap();
            let (all, bad) = load(&plugins);
            assert_eq!((all.len(), bad.len()), (1, 0));
            assert_eq!(all[0].texts["s.js"], text);
        }
        let kept = std::fs::read_dir(plugins.join("mine")).unwrap().count();
        assert_eq!(kept, 3, "the manifest, its file and the note");
        assert_eq!(std::fs::read_dir(&plugins).unwrap().count(), 1);

        // One that was changed into another, or broken, is told and not used.
        std::fs::write(plugins.join("mine").join(FILE), "name: other").unwrap();
        assert_eq!(load(&plugins).1.len(), 1);
        assert!(remove(&plugins, "../from").is_err());
        remove(&plugins, "mine").unwrap();
        assert!(installed(&plugins).is_empty() && from.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret");
        std::fs::write(&secret, "private").unwrap();
        let from = dir.path().join("p");
        std::fs::create_dir(&from).unwrap();
        std::os::unix::fs::symlink(&secret, from.join("s.js")).unwrap();
        assert!(read(&from, "s.js").is_err());
        assert!(read(&from, "../secret").is_err());
    }
}
