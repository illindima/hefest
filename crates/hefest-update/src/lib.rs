//! New versions from GitHub releases, for the terminal program and for the app
//! with its own window//! ([`app`]): finding them, once a day or when asked, and putting them in place.
//!
//! Downloads go through the system's `curl` and archives through its `tar` (both ship with
//! macOS, Linux distributions and Windows 10+), the same tools `install.sh` uses, so Hefest
//! needs no TLS stack of its own. An archive's SHA-256 is checked before it is unpacked.

pub mod app;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, bail};
use hefest_sys::process::background_command;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Where releases are published.
pub const REPO: &str = "illindima/hefest";
/// How often the programs look for a new version.
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// The terminal program's release archive for this platform, as `release.yml` names it.
pub fn asset() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "hefest-aarch64-apple-darwin.tar.gz",
        ("macos", "x86_64") => "hefest-x86_64-apple-darwin.tar.gz",
        ("linux", "x86_64") => "hefest-x86_64-unknown-linux-musl.tar.gz",
        ("linux", "aarch64") => "hefest-aarch64-unknown-linux-musl.tar.gz",
        // Windows on Arm runs the x64 build.
        ("windows", _) => "hefest-x86_64-pc-windows-msvc.zip",
        _ => return None,
    })
}

/// The version in a release URL: `…/releases/tag/v0.2.0` → `0.2.0`.
pub fn version_from_url(url: &str) -> Option<String> {
    let tag = url.trim().rsplit_once("/tag/")?.1;
    let v = tag.trim_end_matches('/').trim_start_matches('v');
    (!v.is_empty() && v.split('.').all(|p| p.parse::<u64>().is_ok())).then(|| v.to_string())
}

/// Whether version `a` is newer than `b` (dotted numbers; anything else is not newer).
pub fn is_newer(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Option<Vec<u64>> { v.split('.').map(|p| p.parse().ok()).collect() };
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Where the releases are. Development builds can be pointed at a test server.
fn releases() -> String {
    let test = cfg!(debug_assertions).then(|| std::env::var("HEFEST_RELEASES").ok());
    test.flatten()
        .unwrap_or_else(|| format!("https://github.com/{REPO}/releases"))
}

/// Runs curl with `args`; its output, or what went wrong.
fn curl(args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let out = background_command("curl")
        .args(["-fsSL", "--retry", "2", "--connect-timeout", "10"])
        .args(args)
        .output()
        .context("running curl (is it installed?)")?;
    if !out.status.success() {
        bail!(
            "curl failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

/// The newest released version, from where `releases/latest` redirects (no API, so no
/// rate limit).
pub fn latest() -> anyhow::Result<String> {
    let url = format!("{}/latest", releases());
    let out = curl(&["-I", "-w", "\n%{url_effective}", &url])?;
    let text = String::from_utf8_lossy(&out);
    let last = text.lines().last().unwrap_or_default();
    version_from_url(last).with_context(|| format!("no release found at {last}"))
}

/// Checks `archive` against the `sha256sum`-style line in `sums`.
fn verify(archive: &[u8], sums: &str) -> anyhow::Result<()> {
    let expected = sums
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let actual: String = Sha256::digest(archive)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if expected != actual {
        bail!("checksum mismatch (expected {expected}, got {actual})");
    }
    Ok(())
}

/// Whether release `version` comes with the archive `asset`.
fn has(version: &str, asset: &str) -> anyhow::Result<bool> {
    let url = format!("{}/download/v{version}/{asset}", releases());
    let out = background_command("curl")
        .args(["-sSLI", "--retry", "2", "--connect-timeout", "10"])
        .args(["-w", "\n%{http_code}", &url])
        .output()
        .context("running curl (is it installed?)")?;
    let text = String::from_utf8_lossy(&out.stdout);
    match text.lines().last().unwrap_or_default() {
        "200" => Ok(true),
        "404" => Ok(false),
        _ => bail!(
            "asking for {url} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}

/// Downloads and unpacks the archive `asset` of release `version`. The files are in the
/// returned folder, which is deleted when dropped; `beside` puts it in that folder, so what
/// is in it can be moved there in one step.
fn fetch(version: &str, asset: &str, beside: Option<&Path>) -> anyhow::Result<tempfile::TempDir> {
    // A private folder with a random name (0700 on Unix): nobody else can plant or swap
    // files between the checksum check and unpacking.
    let mut folder = tempfile::Builder::new();
    folder.prefix(".hefest-update-");
    let tmp = match beside {
        Some(dir) => folder.tempdir_in(dir),
        None => folder.tempdir(),
    }
    .context("creating a private temporary folder")?;
    let base = format!("{}/download/v{version}", releases());
    // Checked in memory, then written once: what is unpacked is what was checked.
    let bytes = curl(&[&format!("{base}/{asset}")])?;
    let sums = curl(&[&format!("{base}/{asset}.sha256")])?;
    verify(&bytes, &String::from_utf8_lossy(&sums))?;
    let archive = tmp.path().join(asset);
    std::io::Write::write_all(
        &mut std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&archive)?,
        &bytes,
    )?;
    run(background_command("tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(tmp.path()))
    .context("unpacking")?;
    Ok(tmp)
}

/// Runs a command to its end; what it printed, or what went wrong.
fn run(cmd: &mut std::process::Command) -> anyhow::Result<String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd.output().with_context(|| format!("running {name}"))?;
    if !out.status.success() {
        bail!(
            "{name} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Downloads release `version` and puts its terminal program at `exe`.
pub fn install(version: &str, exe: &Path) -> anyhow::Result<()> {
    let asset = asset().context("no release build for this platform; build from source")?;
    let tmp = fetch(version, asset, None)?;
    let folder = asset.trim_end_matches(".tar.gz").trim_end_matches(".zip");
    let new: PathBuf = tmp
        .path()
        .join(folder)
        .join(format!("hefest{}", std::env::consts::EXE_SUFFIX));
    hefest_sys::process::replace_exe(&new, exe)
        .with_context(|| format!("replacing {}", exe.display()))
}

/// What is remembered between checks.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Checked {
    /// Seconds since the Unix epoch.
    at: u64,
    latest: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The release newer than `current`, if any: from the last check when it is less than a day old, else
/// asked from GitHub (and remembered in `file`). Blocking: call it off the UI thread.
pub fn newer_release(file: &Path, current: &str) -> Option<String> {
    let cached: Option<Checked> = std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let latest = match cached {
        Some(c) if now().saturating_sub(c.at) < CHECK_EVERY.as_secs() => c.latest,
        _ => {
            let latest = latest()
                .map_err(|e| tracing::info!("update check: {e:#}"))
                .ok()?;
            let checked = Checked {
                at: now(),
                latest: latest.clone(),
            };
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            // Shared by the terminal program and the app.
            if let Ok(bytes) = serde_json::to_vec(&checked) {
                let _ = std::fs::write(file, bytes);
            }
            latest
        }
    };
    is_newer(&latest, current).then_some(latest)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn versions_from_release_urls_compare_numerically() {
        let url = "https://github.com/illindima/hefest/releases/tag/v0.10.2";
        assert_eq!(version_from_url(url).as_deref(), Some("0.10.2"));
        assert_eq!(version_from_url("https://github.com/x/y/releases"), None);
        assert_eq!(version_from_url("…/tag/vnext"), None);
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn this_platform_has_a_release_archive() {
        assert!(asset().is_some_and(|a| a.starts_with("hefest-")));
    }

    #[test]
    fn checksums_are_checked() {
        // sha256("abc")
        let sum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  a.tar.gz\n";
        verify(b"abc", sum).unwrap();
        assert!(verify(b"abd", sum).is_err());
    }

    /// Downloads the real latest release: `cargo test -p hefest-update -- --ignored`.
    #[test]
    #[ignore = "network"]
    fn installs_the_latest_release() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir
            .path()
            .join(format!("hefest{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&exe, b"old").unwrap();
        let version = latest().unwrap();
        install(&version, &exe).unwrap();
        let out = std::process::Command::new(&exe)
            .arg("--version")
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            format!("hefest {version}")
        );
    }

    #[test]
    fn a_recent_check_is_reused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("update.json");
        let fresh = Checked {
            at: now(),
            latest: "999.0.0".into(),
        };
        std::fs::write(&file, serde_json::to_vec(&fresh).unwrap()).unwrap();
        // No network: the remembered answer is used.
        assert_eq!(newer_release(&file, "0.3.0").as_deref(), Some("999.0.0"));
        let same = Checked {
            at: now(),
            latest: "0.3.0".into(),
        };
        std::fs::write(&file, serde_json::to_vec(&same).unwrap()).unwrap();
        assert_eq!(newer_release(&file, "0.3.0"), None);
    }
}
