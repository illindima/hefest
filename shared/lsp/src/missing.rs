//! Servers that are not installed: what to offer the user, and noticing that they are there.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hefest_core::config::lsp::language_key;
use hefest_core::model::offer::Offer;
use hefest_core::model::task::Task;
use hefest_sys::process::{ProcessTree, background_command};
use hefest_sys::shells::which_in;

use crate::servers::Launch;

/// How long a program may take to say its version.
const ANSWER: Duration = Duration::from_secs(10);

/// For how many looks (`needs::LOOK`) something that is being installed is waited for: half an
/// hour.
const LOOKS: u32 = 600;

/// Finds a program.
pub type Finds = Arc<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;

/// What the open files miss, and what is being installed.
#[derive(Debug, Default)]
pub struct Installs {
    /// By what it is, with the language it is for.
    missing: BTreeMap<String, (Missing, String)>,
    awaited: BTreeMap<String, (Missing, String)>,
    looks: u32,
    /// The servers that run: where, and for which language.
    started: HashMap<String, (Launch, PathBuf, String)>,
}

impl Installs {
    /// What to offer for it, if a command installs it.
    pub fn missing(&mut self, missing: Missing, language: &str) -> Option<Offer> {
        let offer = missing.offer(language)?;
        let known = (missing.clone(), language.to_string());
        self.missing.insert(missing.what, known);
        Some(offer)
    }

    pub fn started(&mut self, server: &Launch, root: &Path, language: &str) {
        let of = (server.clone(), root.to_path_buf(), language.to_string());
        self.started.insert(server.id.clone(), of);
    }

    /// A server stopped and said `why`: what is missing if it was none, and the language.
    pub fn stopped(&mut self, server: &str, why: &str) -> Option<(Missing, String)> {
        let (launch, root, language) = self.started.remove(server)?;
        let missing = launch.absent(&language_key(&language), &root, why)?;
        Some((missing, language))
    }

    /// What installs them, for a list of commands.
    pub fn tasks(&self) -> impl Iterator<Item = Task> {
        let all = self.missing.values();
        all.filter_map(|(missing, language)| missing.offer(language)?.task)
    }

    /// Something is being installed: from now on, looking is worth it.
    pub fn wait(&mut self) {
        self.awaited.extend(self.missing.clone());
        self.looks = LOOKS;
    }

    pub fn waits(&self) -> bool {
        !self.awaited.is_empty()
    }

    /// One look at what is there now. Not on the UI's thread: programs may have to be asked.
    pub fn look(&mut self, finds: Finds) -> impl FnOnce() -> Vec<String> + Send + use<> {
        self.looks = self.looks.saturating_sub(1);
        if self.looks == 0 {
            self.awaited.clear();
        }
        let awaited = self.awaited.clone();
        move || {
            let there = awaited
                .into_iter()
                .filter(|(_, (m, _))| m.is_there(&*finds));
            there.map(|(what, _)| what).collect()
        }
    }

    /// These are there: what to tell, if they were waited for. The servers have to start again.
    pub fn there(&mut self, what: &[String]) -> Option<String> {
        let there = what.iter().filter_map(|w| self.awaited.remove(w));
        let languages: BTreeSet<String> = there.map(|(_, language)| language).collect();
        let languages: Vec<String> = languages.into_iter().collect();
        (!languages.is_empty()).then(|| format!("Installed. Checking {} now", languages.join(", ")))
    }

    /// The servers start again: what is missing is found anew.
    pub fn look_again(&mut self) {
        self.missing.clear();
        self.started.clear();
    }
}

/// A server that is not installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// What goes unchecked; told once.
    pub what: String,
    pub text: String,
    /// Of a tool: what it is missed for.
    pub(crate) title: String,
    pub(crate) program: String,
    /// The folders the project would have it in.
    pub(crate) places: Vec<PathBuf>,
    /// It has the program's name, and is not it.
    pub(crate) stub: Option<PathBuf>,
    pub(crate) way: Option<Way>,
    /// How to get it if no command does it here.
    pub(crate) how: String,
}

/// How to install it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Way {
    pub(crate) run: String,
    pub(crate) folder: PathBuf,
    /// The program that runs it, if that is not there either.
    pub(crate) needs: Option<String>,
}

impl Missing {
    /// What to offer the user, if a command installs it, or a page says how. `language` is its
    /// name in full.
    pub fn offer(&self, language: &str) -> Option<Offer> {
        let program = &self.program;
        let languages = match self.title.is_empty() {
            true => vec![language.to_string()],
            false => Vec::new(),
        };
        let mut text = match languages.is_empty() {
            true => format!("{program} is not installed."),
            false => format!("The language server, {program}, is not installed."),
        };
        let what = vec![format!("server {}", self.what)];
        let Some(way) = &self.way else {
            let (why, page) = match self.how.rsplit_once(": ") {
                Some((why, page)) => (why, page),
                None => ("", self.how.as_str()),
            };
            if !page.starts_with("https://") || page.contains(char::is_whitespace) {
                return None;
            }
            if !why.is_empty() {
                text = format!("{} {}.", text, capital(why));
            }
            return Some(Offer {
                what,
                languages,
                title: self.title.clone(),
                text,
                page: Some(page.to_string()),
                ..Offer::default()
            });
        };
        if let Some(needs) = &way.needs {
            text.push_str(&format!(" This needs {needs}, which is not here either."));
        }
        let task = Task {
            what: None,
            slot: format!("{}: {}", way.folder.display(), way.run),
            title: format!("Install {program}"),
            detail: way.run.clone(),
            command: way.run.clone(),
            folder: Some(way.folder.clone()),
        };
        Some(Offer {
            what,
            languages,
            title: self.title.clone(),
            text,
            command: way.run.clone(),
            task: way.needs.is_none().then_some(task),
            page: None,
        })
    }

    /// Whether it was installed since. Not on the UI's thread: it may have to ask the program.
    pub fn is_there(&self, path: &dyn Fn(&str) -> Option<PathBuf>) -> bool {
        let own = self.places.iter().find_map(|d| which_in(d, &self.program));
        let Some(program) = own.or_else(|| path(&self.program)) else {
            return false;
        };
        if self.stub.as_ref() != Some(&program) {
            return true;
        }
        let folder = self.way.as_ref().map(|w| w.folder.as_path());
        works(&program, folder.or(program.parent()))
    }
}

/// Whether a program can say its version.
fn works(program: &Path, folder: Option<&Path>) -> bool {
    let mut ask = background_command(program);
    ask.arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(folder) = folder {
        ask.current_dir(folder);
    }
    let Ok((mut child, mut tree)) = ProcessTree::spawn(&mut ask) else {
        return false;
    };
    let end = Instant::now() + ANSWER;
    while Instant::now() < end {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Ok(Some(status)) => return status.success(),
            Err(_) => return false,
        }
    }
    tree.kill();
    let _ = child.wait();
    false
}

/// `text` as the beginning of a sentence.
pub(crate) fn capital(text: &str) -> String {
    let mut text = text.to_string();
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

/// The program that a line for a shell runs.
pub(crate) fn runner(line: &str) -> &str {
    let mut words = line.split_whitespace().skip_while(|w| *w == "sudo");
    words.next().unwrap_or_default()
}
