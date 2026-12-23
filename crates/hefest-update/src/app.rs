//! The app with its own window: where it is, putting a release in its place, and opening
//! folders in it. On macOS it is a bundle, `Hefest.app`; on Windows one program, `Hefest.exe`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context as _, bail};
use hefest_sys::process::background_command;

use crate::{fetch, has, run};

const WINDOWS: bool = cfg!(target_os = "windows");
/// The app's file, or folder on macOS.
pub const NAME: &str = if WINDOWS { "Hefest.exe" } else { "Hefest.app" };
/// `CFBundleIdentifier`: another app may have the same name.
const ID: &str = "dev.hefest.app";
/// Settings the app has to share with the terminal program that opens it.
const SHARED: [&str; 4] = [
    "HEFEST_CONFIG_DIR",
    "HEFEST_DATA_DIR",
    "HEFEST_STATE_DIR",
    "HEFEST_BRAIN_DIR",
];

/// An installed app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub path: PathBuf,
    pub version: String,
}

/// The app's release archive for this system, if there is one.
pub fn asset() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "hefest-app-aarch64-apple-darwin.tar.gz",
        ("macos", "x86_64") => "hefest-app-x86_64-apple-darwin.tar.gz",
        // Windows on Arm runs the x64 build.
        ("windows", _) => "hefest-app-x86_64-pc-windows-msvc.zip",
        _ => return None,
    })
}

/// Whether release `version` comes with the app.
pub fn in_release(version: &str) -> anyhow::Result<bool> {
    asset().map_or(Ok(false), |a| has(version, a))
}

/// The user's own folder for it, which needs no administrator. On Windows it is not the
/// terminal program's: file names differ there in more than capitals.
fn own_folder() -> Option<PathBuf> {
    if WINDOWS {
        let programs = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs");
        return Some(programs.join("hefest").join("app"));
    }
    Some(std::env::home_dir()?.join("Applications"))
}

/// The app at `HEFEST_APP`, else in the folders for apps.
pub fn installed() -> Option<App> {
    if let Some(path) = std::env::var_os("HEFEST_APP") {
        return read(Path::new(&path));
    }
    let shared = (!WINDOWS).then(|| PathBuf::from("/Applications"));
    let folders = [shared, own_folder()];
    folders.iter().flatten().find_map(|f| read(&f.join(NAME)))
}

/// Where the app goes: over the installed one, else in the user's own folder.
pub fn place(installed: Option<&App>) -> anyhow::Result<PathBuf> {
    if let Some(app) = installed {
        return Ok(app.path.clone());
    }
    if let Some(path) = std::env::var_os("HEFEST_APP") {
        return Ok(path.into());
    }
    let folder = own_folder().context("finding the home folder")?;
    Ok(folder.join(NAME))
}

/// The app this program is, if it is an installed one and not a build.
pub fn own() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if WINDOWS {
        return (exe.file_name()? == NAME).then_some(exe);
    }
    let bundle = exe.ancestors().nth(3)?;
    (bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

/// The version a program of Hefest's says it is.
fn says(program: &Path) -> anyhow::Result<String> {
    let said = run(background_command(program).arg("--version"))?;
    let version = said.strip_prefix("hefest-app ").map(str::to_string);
    version.with_context(|| format!("{} is not Hefest's app", program.display()))
}

/// The app at `path`, if it is Hefest's.
pub fn read(path: &Path) -> Option<App> {
    if WINDOWS {
        let version = path.is_file().then(|| says(path).ok())??;
        return Some(App {
            path: path.to_path_buf(),
            version,
        });
    }
    let plist = path.join("Contents/Info.plist");
    let get = |key: &str| {
        run(background_command("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(&plist))
        .ok()
    };
    if !plist.is_file() || get("CFBundleIdentifier")? != ID {
        return None;
    }
    Some(App {
        path: path.to_path_buf(),
        version: get("CFBundleShortVersionString")?,
    })
}

/// Downloads the app of release `version` and puts it at `bundle`. A running copy keeps
/// working until it is restarted.
pub fn install(version: &str, bundle: &Path) -> anyhow::Result<()> {
    let asset = asset().context("the app is for macOS and Windows")?;
    let folder = bundle.parent().context("the app needs a folder")?;
    std::fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
    let tmp = fetch(version, asset, Some(folder))
        .with_context(|| format!("installing in {}", folder.display()))?;
    let new = tmp.path().join(NAME);
    if WINDOWS {
        starts(&new, version)?;
        return hefest_sys::process::replace_exe(&new, bundle)
            .with_context(|| format!("replacing {}", bundle.display()));
    }
    check(&new, version)?;
    replace(&new, bundle, &tmp.path().join("old"))
}

/// Whether a new bundle is whole, and starts on this Mac.
fn check(new: &Path, version: &str) -> anyhow::Result<()> {
    let app = read(new).context("the archive has no Hefest.app")?;
    if app.version != version {
        bail!("the archive has version {}, not {version}", app.version);
    }
    run(background_command("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(new))
    .context("the new app is damaged")?;
    starts(&new.join("Contents/MacOS/Hefest"), version)
}

/// Whether the new program runs here, and is the version it should be.
fn starts(program: &Path, version: &str) -> anyhow::Result<()> {
    let said = says(program).context("the new app does not start here")?;
    if said != version {
        bail!("the new app says it is {said}, not {version}");
    }
    Ok(())
}

/// Puts `new` at `bundle`, by way of `old`. All three are on one disk.
fn replace(new: &Path, bundle: &Path, old: &Path) -> anyhow::Result<()> {
    let had = bundle.symlink_metadata().is_ok();
    if had {
        if read(bundle).is_none() {
            bail!("{} is not Hefest; move it away first", bundle.display());
        }
        std::fs::rename(bundle, old).with_context(|| format!("replacing {}", bundle.display()))?;
    }
    std::fs::rename(new, bundle)
        .inspect_err(|_| {
            // Put the old one back rather than leave none.
            if had {
                let _ = std::fs::rename(old, bundle);
            }
        })
        .with_context(|| format!("moving the new app to {}", bundle.display()))
}

/// Opens `path` in the app, starting it if needed.
pub fn open(app: &Path, path: &Path) -> anyhow::Result<()> {
    if WINDOWS {
        // It has the terminal's settings, but nothing of the terminal itself: that may close.
        let mut cmd = background_command(app);
        cmd.arg(path).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(own) = app.parent() {
            // Not in the folder it opens, where a library of the project could be loaded.
            cmd.current_dir(own);
        }
        return cmd
            .spawn()
            .map(drop)
            .with_context(|| format!("starting {}", app.display()));
    }
    let mut cmd = background_command("/usr/bin/open");
    for name in SHARED {
        if let Some(value) = std::env::var_os(name) {
            let mut pair = std::ffi::OsString::from(name);
            pair.push("=");
            pair.push(value);
            cmd.arg("--env").arg(pair);
        }
    }
    run(cmd.arg("-a").arg(app).arg(path)).map(drop)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// A bundle whose program prints `says`, signed like a real one.
    fn bundle(at: &Path, id: &str, version: &str, says: &str) {
        use std::os::unix::fs::PermissionsExt;
        let bin = at.join("Contents/MacOS");
        std::fs::create_dir_all(&bin).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
            <key>CFBundleExecutable</key><string>Hefest</string>
            <key>CFBundleIdentifier</key><string>{id}</string>
            <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"#
        );
        std::fs::write(at.join("Contents/Info.plist"), plist).unwrap();
        let exe = bin.join("Hefest");
        std::fs::write(&exe, format!("#!/bin/sh\necho {says}\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        run(background_command("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(at))
        .unwrap();
    }

    #[test]
    fn only_a_whole_app_of_the_right_version_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join(NAME);
        bundle(&app, ID, "0.4.0", "hefest-app 0.4.0");
        check(&app, "0.4.0").unwrap();
        assert!(check(&app, "0.5.0").is_err());
        // Changed after it was signed.
        std::fs::write(
            app.join("Contents/MacOS/Hefest"),
            "#!/bin/sh\necho hefest-app 0.4.0; :\n",
        )
        .unwrap();
        let e = format!("{:#}", check(&app, "0.4.0").unwrap_err());
        assert!(e.contains("damaged"), "{e}");
        // An app that is another version than it claims, or does not start.
        let odd = dir.path().join("Odd.app");
        bundle(&odd, ID, "0.4.0", "hefest-app 0.3.0");
        assert!(check(&odd, "0.4.0").is_err());
    }

    #[test]
    fn a_new_app_takes_the_place_of_the_old_but_not_of_another() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        bundle(&at("new"), ID, "0.4.0", "x");
        bundle(&at(NAME), ID, "0.3.0", "x");
        replace(&at("new"), &at(NAME), &at("old")).unwrap();
        assert_eq!(read(&at(NAME)).unwrap().version, "0.4.0");
        // The new one is gone: the old one stays.
        assert!(replace(&at("missing"), &at(NAME), &at("old2")).is_err());
        assert_eq!(read(&at(NAME)).unwrap().version, "0.4.0");
        // Somebody else's app of the same name.
        bundle(&at("Other.app"), "com.example.hefest", "9.0.0", "x");
        bundle(&at("new"), ID, "0.4.0", "x");
        assert!(replace(&at("new"), &at("Other.app"), &at("old3")).is_err());
        assert!(at("Other.app").exists());
        assert_eq!(read(&at("Other.app")), None);
    }
}
