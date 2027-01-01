//! Whether a file's project is set up for its server, by what the plugins say a project needs.
//! Where it is not, the server reports errors the code does not have: they are left out, the
//! user is told why, and how to set it up. `make.rs` gets some settings without them.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

use hefest_core::model::offer::Offer;
use hefest_core::model::task::Task;
use hefest_core::plugin::{Need, Plugins, named};
use hefest_sys::files::{SMALL, read_text};
use hefest_sys::paths::OsDirs;

use crate::client::RawDiagnostic;

/// A project that is not set up, for one of its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unready {
    pub folder: PathBuf,
    /// The server whose problems are not all real. Others may share it, so this is kept with
    /// each file.
    pub server: String,
    codes: Vec<String>,
    signs: Vec<String>,
    /// What to tell, once something is left out.
    pub text: String,
    /// The same in two parts.
    title: String,
    why: String,
    pub install: Option<Install>,
}

/// What the user can run to set it up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub folder: PathBuf,
    pub run: String,
}

impl Install {
    /// To run in a terminal, where the user sees it.
    pub fn task(&self) -> Task {
        let name = self.folder.file_name().unwrap_or(self.folder.as_os_str());
        Task {
            what: None,
            slot: format!("{}: {}", self.folder.display(), self.run),
            title: format!("Set up {}: {}", name.to_string_lossy(), self.run),
            detail: "What its files need to be checked".into(),
            command: self.run.clone(),
            folder: Some(self.folder.clone()),
        }
    }
}

impl Unready {
    pub(crate) fn new(found: &Found, server: &str, top: &Path) -> Self {
        let need = found.need;
        let install = found.install(top);
        let name = found.folder.file_name().unwrap_or(found.folder.as_os_str());
        let some = if need.codes.is_empty() {
            "Errors"
        } else {
            "Some errors"
        };
        let how = install
            .as_ref()
            .map_or(String::new(), |i| format!(". To set it up: {}", i.run));
        let title = format!("{some} in {} are hidden", name.to_string_lossy());
        Unready {
            text: format!("{title}: {}{how}", need.missing),
            title,
            why: need.missing.clone(),
            folder: found.folder.clone(),
            server: server.to_string(),
            codes: need.codes.clone(),
            signs: need.signs.clone(),
            install,
        }
    }

    /// What to offer, if a command sets it up.
    pub fn offer(&self) -> Option<Offer> {
        let install = self.install.as_ref()?;
        Some(Offer {
            what: vec![self.what()],
            languages: Vec::new(),
            title: self.title.clone(),
            text: format!("{}.", crate::missing::capital(&self.why)),
            command: install.run.clone(),
            task: Some(install.task()),
            page: None,
        })
    }

    /// Told once for each folder and server.
    pub fn what(&self) -> String {
        format!("{}: {}", self.folder.display(), self.text)
    }

    /// The problems that are real, and whether some were not.
    pub fn real(&self, server: &str, all: Vec<RawDiagnostic>) -> (Vec<RawDiagnostic>, bool) {
        let among = |codes: &[String], d: &RawDiagnostic| {
            d.code.as_ref().is_some_and(|c| codes.contains(c))
        };
        let signs = self.signs.is_empty() || all.iter().any(|d| among(&self.signs, d));
        if server != self.server || !signs {
            return (all, false);
        }
        let before = all.len();
        let mut real = all;
        real.retain(|d| !self.codes.is_empty() && !among(&self.codes, d));
        let hidden = real.len() != before;
        (real, hidden)
    }
}

/// A project that needs something, and whether it has it.
pub(crate) struct Found<'a> {
    pub need: &'a Need,
    pub folder: PathBuf,
    /// What says that it is set up.
    pub ready: Option<PathBuf>,
    /// The texts of its files, where the plugin asks for something in them.
    texts: Vec<String>,
}

/// The files of a folder with one of these names, where `*` is anything.
fn files_named(dir: &Path, names: &[String]) -> Vec<PathBuf> {
    let (loose, plain): (Vec<_>, Vec<_>) = names.iter().cloned().partition(|n| n.contains('*'));
    let mut out: Vec<PathBuf> = plain.iter().map(|n| dir.join(n)).collect();
    out.retain(|p| p.exists());
    if !loose.is_empty() {
        let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
        let mut more: Vec<PathBuf> = all
            .filter(|e| named(&e.file_name().to_string_lossy(), &loose))
            .map(|e| e.path())
            .collect();
        more.sort();
        out.extend(more);
    }
    out
}

/// The nearest folder around `file` that says something, up to `top`.
pub(crate) fn look<'a>(needs: &'a [Need], file: &Path, top: &Path) -> Option<Found<'a>> {
    let dirs = || {
        let all = file.ancestors().skip(1);
        all.take_while(|d| d.starts_with(top))
    };
    let ready = |need: &Need, dir: &Path| {
        let mut all = need.ready.iter().map(|r| dir.join(r));
        all.find(|p| p.exists())
    };
    for dir in dirs() {
        for need in needs {
            let found = |ready, texts| Found {
                need,
                folder: dir.to_path_buf(),
                ready,
                texts,
            };
            if let Some(by) = ready(need, dir) {
                return Some(found(Some(by), Vec::new()));
            }
            let files = files_named(dir, &need.files);
            if files.is_empty() {
                continue;
            }
            let asks = need.holds.is_some() || need.install.iter().any(|s| s.holds.is_some());
            let read = files.iter().filter(|f| asks && f.is_file());
            let texts: Vec<String> = read.filter_map(|f| read_text(f, SMALL).ok()).collect();
            if !need.counts(&texts) {
                continue;
            }
            let above = dirs().skip_while(|d| *d != dir).skip(1);
            let mut above = above.filter(|_| need.above);
            return Some(found(above.find_map(|d| ready(need, d)), texts));
        }
    }
    None
}

impl Found<'_> {
    fn install(&self, top: &Path) -> Option<Install> {
        self.need.install.iter().find_map(|step| {
            if !step.fits(&self.texts) {
                return None;
            }
            let folder = match &step.has {
                None => self.folder.clone(),
                Some(has) => {
                    let mut dirs = self.folder.ancestors().take_while(|d| d.starts_with(top));
                    dirs.find(|d| d.join(has).exists())?.to_path_buf()
                }
            };
            Some(Install {
                folder,
                run: step.run.clone(),
            })
        })
    }

    /// The project's file for a way to get its settings, and the folder it is in: the outermost
    /// one with such a file, as the ones inside are parts of it.
    pub(crate) fn project(&self, file: &str, outermost: bool, top: &Path) -> Option<PathBuf> {
        let names = [file.to_string()];
        let dirs = self.folder.ancestors().take_while(|d| d.starts_with(top));
        let mut all = dirs.filter_map(|d| files_named(d, &names).into_iter().next());
        if outermost { all.last() } else { all.next() }
    }
}

/// When something was changed last, and how long it is.
pub(crate) fn changed(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let about = std::fs::metadata(path).ok()?;
    Some((about.modified().ok()?, about.len()))
}

/// What a file's project has, to notice when that changes: compared with a later look.
pub fn look_at(plugins: &Plugins, key: &str, file: &Path, root: &Path) -> Option<u64> {
    let top = crate::servers::top(root, OsDirs::detect().home.as_deref());
    let mut hash = DefaultHasher::new();
    let mut any = false;
    for (_, server) in plugins.servers(key).filter(|(_, s)| !s.needs.is_empty()) {
        any = true;
        let found = look(&server.needs, file, &top);
        let Some(found) = found else {
            0.hash(&mut hash);
            continue;
        };
        (&found.folder, &found.ready).hash(&mut hash);
        if found.need.once
            && let Some(by) = &found.ready
        {
            changed(by).hash(&mut hash);
        }
    }
    any.then(|| hash.finish())
}

/// How often to look whether the projects of the open files are set up now. What they need is
/// mostly in folders that are not watched, as git ignores them.
pub const LOOK: Duration = Duration::from_secs(3);

/// A file to look at: its path, its language, and the opened folder it is in.
pub type Seen = (PathBuf, String, PathBuf);

/// What the projects of the open files had when these were opened.
#[derive(Debug, Default)]
pub struct Watch {
    /// The first is what the servers were started with, the second what there was last time.
    files: HashMap<PathBuf, (Seen, u64, u64)>,
}

impl Watch {
    pub fn opened(&mut self, plugins: &Plugins, key: &str, file: &Path, root: &Path) {
        if let Some(now) = look_at(plugins, key, file, root) {
            let seen = (file.to_path_buf(), key.to_string(), root.to_path_buf());
            self.files.insert(file.to_path_buf(), (seen, now, now));
        }
    }

    pub fn closed(&mut self, file: &Path) {
        self.files.remove(file);
    }

    pub fn clear(&mut self) {
        self.files.clear();
    }

    /// The files to look at.
    pub fn files(&self) -> Vec<Seen> {
        self.files.values().map(|(s, _, _)| s.clone()).collect()
    }

    /// Whether the servers have to start again. What is being installed changes for a while:
    /// only what is the same twice counts.
    pub fn changed(&mut self, looks: Vec<(PathBuf, u64)>) -> bool {
        let mut any = false;
        for (file, now) in looks {
            if let Some((_, first, last)) = self.files.get_mut(&file) {
                any |= *last == now && *first != now;
                *last = now;
            }
        }
        any
    }
}

/// Looks at them; it reads folders, so not where that would be waited for.
pub fn look_at_all(plugins: &Plugins, files: Vec<Seen>) -> Vec<(PathBuf, u64)> {
    let each = files.into_iter().filter_map(|(file, key, root)| {
        let now = look_at(plugins, &key, &file, &root)?;
        Some((file, now))
    });
    each.collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::position::Pos;
    use hefest_core::model::diagnostic::Severity;

    fn problem(code: &str) -> RawDiagnostic {
        let at = Pos {
            line: 0,
            character: 0,
        };
        RawDiagnostic {
            start: at,
            end: at,
            severity: Severity::Error,
            message: String::new(),
            source: None,
            code: (!code.is_empty()).then(|| code.to_string()),
        }
    }

    fn unready(codes: &[&str], signs: &[&str]) -> Unready {
        let all = |c: &[&str]| c.iter().map(|c| (*c).to_string()).collect();
        Unready {
            folder: "/w".into(),
            server: "own".into(),
            codes: all(codes),
            signs: all(signs),
            text: String::new(),
            title: String::new(),
            why: String::new(),
            install: None,
        }
    }

    #[test]
    fn a_change_counts_once_it_stays() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("A.xcodeproj")).unwrap();
        let (file, plugins) = (root.join("a.swift"), Plugins::default());
        let mut watch = Watch::default();
        watch.opened(&plugins, "swift", &file, root);
        watch.opened(&plugins, "yaml", &root.join("a.yaml"), root);
        assert_eq!(watch.files().len(), 1, "nothing to wait for in others");
        let look = |w: &mut Watch| {
            let looks = look_at_all(&plugins, w.files());
            w.changed(looks)
        };
        assert!(!look(&mut watch) && !look(&mut watch));
        let server = root.join("buildServer.json");
        // Made, changed and deleted.
        for step in 0..3 {
            match step {
                0 => std::fs::write(&server, "{}").unwrap(),
                1 => std::fs::write(&server, "{ }").unwrap(),
                _ => std::fs::remove_file(&server).unwrap(),
            }
            assert!(!look(&mut watch), "{step}: not at once");
            assert!(look(&mut watch), "{step}");
            watch.opened(&plugins, "swift", &file, root);
            assert!(!look(&mut watch));
        }
        watch.closed(&file);
        assert!(watch.files().is_empty());
    }

    #[test]
    fn only_what_is_false_is_left_out() {
        let all = || vec![problem("a"), problem("b"), problem("")];
        let left = |u: &Unready, server: &str| u.real(server, all()).0.len();
        assert_eq!(left(&unready(&[], &[]), "own"), 0);
        // Another server, such as a linter, is right about what it says.
        assert_eq!(unready(&[], &[]).real("other", all()), (all(), false));
        assert_eq!(
            unready(&["a"], &[]).real("own", all()),
            (vec![problem("b"), problem("")], true)
        );
        assert_eq!(left(&unready(&[], &["b"]), "own"), 0);
        assert_eq!(unready(&[], &["c"]).real("own", all()), (all(), false));
        assert_eq!(unready(&[], &[]).real("own", vec![]), (vec![], false));
    }
}
