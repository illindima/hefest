//! Gets build settings (`compile_commands.json`) for a server from a project's own tools,
//! without changing the project: they are kept in Hefest's folder, and so is what is built.
//!
//! CMake and Meson write the file themselves. Xcode only says how it would compile each file;
//! that is written down here, and the project is built once beside it, since a file can only be
//! checked when the modules it imports are there.
//!
//! All of this runs code of the project: only in a folder the user trusts (`servers::plan`).

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use hefest_sys::process::{ProcessTree, background_command};
use serde::Deserialize;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};

use crate::needs::{Found, changed};

const FILE: &str = "compile_commands.json";
/// Beside it: when it was used last.
const USED: &str = "used";
/// Settings nobody used for so long are removed.
const KEPT: Duration = Duration::from_secs(60 * 60 * 24 * 60);
/// No project's schemes are all asked.
const MOST_SCHEMES: usize = 12;

/// Settings for one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Making {
    /// The project's file and the folder it is in.
    project: PathBuf,
    folder: PathBuf,
    program: PathBuf,
    args: Vec<String>,
    xcode: bool,
    /// Where they are kept.
    out: PathBuf,
}

impl Making {
    pub(crate) fn of(
        found: &Found,
        file: &Path,
        top: &Path,
        path: &dyn Fn(&str) -> Option<PathBuf>,
        made: &Path,
    ) -> Option<Making> {
        debug_assert!(file.starts_with(&found.folder));
        found.need.make.iter().find_map(|m| {
            let project = found.project(&m.file, !m.xcode(), top)?;
            let program = path(&m.command)?;
            let folder = project.parent()?.to_path_buf();
            let mut hash = DefaultHasher::new();
            (&project, &m.command).hash(&mut hash);
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            Some(Making {
                out: made.join(format!("{name}-{:016x}", hash.finish())),
                args: m.args.clone(),
                xcode: m.xcode(),
                program,
                folder,
                project,
            })
        })
    }

    pub fn settings(&self) -> PathBuf {
        self.out.join(FILE)
    }

    /// The arguments with the folders put in. `None` if there is no way from `root` to it.
    pub(crate) fn fill(&self, args: &[String], root: &Path) -> Option<Vec<String>> {
        let near = relative(root, &self.out);
        let each = args.iter().map(|a| {
            if a.contains("{made:relative}") {
                return Some(a.replace("{made:relative}", near.as_ref()?.to_str()?));
            }
            let a = a.replace("{made}", self.out.to_str()?);
            Some(a.replace("{folder}", self.folder.to_str()?))
        });
        each.collect()
    }

    fn name(&self) -> String {
        let name = if self.xcode {
            self.project.file_stem()
        } else {
            self.folder.file_name()
        };
        name.unwrap_or_default().to_string_lossy().into_owned()
    }

    fn tool(&self) -> String {
        if self.xcode {
            return "Xcode".into();
        }
        let name = self.program.file_stem().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    /// Changes when the project's own file does.
    fn stamp(&self) -> Option<(SystemTime, u64)> {
        // The projects of Xcode are folders.
        let inner = ["project.pbxproj", "contents.xcworkspacedata"].map(|f| self.project.join(f));
        let file = inner.iter().find(|f| f.is_file());
        changed(file.unwrap_or(&self.project))
    }
}

/// The way from one folder to another.
fn relative(from: &Path, to: &Path) -> Option<PathBuf> {
    let (mut a, mut b) = (from.components().peekable(), to.components().peekable());
    while a.peek().is_some() && a.peek() == b.peek() {
        a.next();
        b.next();
    }
    let mut out = PathBuf::new();
    for c in a {
        match c {
            Component::Normal(_) => out.push(".."),
            _ => return None,
        }
    }
    out.extend(b);
    (!out.has_root()).then_some(out)
}

// ---- the jobs ------------------------------------------------------------------------------

/// How far a job is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The settings are there; whether they are other ones than before, and what they are for.
    Settings(bool, Covered),
    /// All is done, and whether what was built is new.
    Done(bool),
    Failed(String),
}

/// What the settings are for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Covered {
    files: HashSet<PathBuf>,
    modules: HashSet<String>,
}

/// What a job says, from its own thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    out: PathBuf,
    step: Step,
}

/// What to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Then {
    /// Start the servers again: they read their settings only once.
    pub restart: bool,
    pub say: Option<String>,
}

type Tell = Arc<dyn Fn(Made) + Send + Sync>;

/// The program that runs, and whether it is to stop.
#[derive(Default)]
struct Running {
    tree: Option<ProcessTree>,
    stopped: bool,
}

struct Job {
    making: Making,
    /// The files it was asked about, also those no scheme has.
    asked: HashSet<PathBuf>,
    covered: Covered,
    stamp: Option<(SystemTime, u64)>,
    running: Option<Arc<Mutex<Running>>>,
    /// Something changed while it ran.
    again: bool,
    /// Said once.
    failed: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(r) = &self.running {
            let mut r = lock(r);
            r.stopped = true;
            r.tree = None;
        }
    }
}

fn lock(r: &Mutex<Running>) -> std::sync::MutexGuard<'_, Running> {
    r.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The projects Hefest gets settings for, as long as it runs.
#[derive(Default)]
pub struct Makers {
    jobs: HashMap<PathBuf, Job>,
    tell: Option<Tell>,
}

impl fmt::Debug for Makers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.jobs.keys()).finish()
    }
}

impl Makers {
    /// `tell` is called from other threads; what it gets goes to [`Self::on_made`].
    pub fn new(tell: impl Fn(Made) + Send + Sync + 'static) -> Self {
        Makers {
            jobs: HashMap::new(),
            tell: Some(Arc::new(tell)),
        }
    }

    /// Whether it can start anything.
    pub fn ready(&self) -> bool {
        self.tell.is_some()
    }

    /// Whether a project's settings are on their way.
    pub fn busy(&self, folder: &Path) -> bool {
        let mut all = self.jobs.values();
        all.any(|j| j.running.is_some() && folder.starts_with(&j.making.folder))
    }

    /// A file is open that needs these settings. What to say, if it takes a while.
    pub fn want(&mut self, making: &Making, file: &Path) -> Option<String> {
        self.tell.as_ref()?;
        let first = !self.jobs.contains_key(&making.out);
        let job = self.jobs.entry(making.out.clone()).or_insert_with(|| Job {
            making: making.clone(),
            asked: HashSet::new(),
            covered: Covered::default(),
            stamp: None,
            running: None,
            again: false,
            failed: false,
        });
        let new = job.asked.insert(file.to_path_buf());
        // Others say for all files at once how they are built.
        if first || (new && making.xcode && !job.covered.files.contains(file)) {
            self.start(&making.out);
        }
        let waits = first && !making.settings().is_file();
        waits.then(|| {
            format!(
                "Getting the build settings of {} from {}…",
                making.name(),
                making.tool()
            )
        })
    }

    /// A file was saved: what other files are checked with may be old now.
    pub fn saved(&mut self, file: &Path) {
        let stale = |job: &Job| {
            let own = file.file_name() == job.making.project.file_name();
            let swift = file.extension().is_some_and(|e| e == "swift");
            // The files of one module are checked as they are. Another module has to be built.
            let one = job.covered.modules.len() < 2 && job.covered.files.contains(file);
            file.starts_with(&job.making.folder) && (own || (job.making.xcode && swift && !one))
        };
        self.start_all(stale);
    }

    /// Looks whether a project's file changed, by whoever.
    pub fn look(&mut self) {
        let changed = |job: &Job| job.running.is_none() && job.stamp != job.making.stamp();
        self.start_all(changed);
    }

    /// Whether there is something to look at.
    pub fn any(&self) -> bool {
        !self.jobs.is_empty()
    }

    fn start_all(&mut self, which: impl Fn(&Job) -> bool) {
        let all = self.jobs.iter().filter(|(_, j)| which(j));
        for out in all.map(|(out, _)| out.clone()).collect::<Vec<_>>() {
            self.start(&out);
        }
    }

    fn start(&mut self, out: &Path) {
        let (Some(job), Some(tell)) = (self.jobs.get_mut(out), self.tell.clone()) else {
            return;
        };
        if job.running.is_some() {
            job.again = true;
            return;
        }
        job.stamp = job.making.stamp();
        let running = Arc::new(Mutex::new(Running::default()));
        let work = Work {
            making: job.making.clone(),
            asked: job.asked.clone(),
            running: running.clone(),
        };
        let out = out.to_path_buf();
        let started = std::thread::Builder::new()
            .name("lsp-settings".into())
            .spawn(move || {
                let say = |step| {
                    if !lock(&work.running).stopped {
                        tell(Made {
                            out: out.clone(),
                            step,
                        });
                    }
                };
                let last = match work.run(&say) {
                    Ok(new) => Step::Done(new),
                    Err(e) => Step::Failed(e.to_string()),
                };
                say(last);
            });
        match started {
            Ok(_) => job.running = Some(running),
            Err(e) => tracing::warn!("lsp settings thread: {e}"),
        }
    }

    pub fn on_made(&mut self, made: Made) -> Then {
        let mut then = Then::default();
        let Some(job) = self.jobs.get_mut(&made.out) else {
            return then;
        };
        let done = !matches!(made.step, Step::Settings(..));
        match made.step {
            Step::Settings(new, covered) => {
                job.covered = covered;
                then.restart = new;
            }
            Step::Done(new) => {
                then.restart = new;
                job.failed = false;
            }
            Step::Failed(why) => {
                tracing::warn!("{}: {why}", job.making.project.display());
                if !std::mem::replace(&mut job.failed, true) {
                    then.say = Some(format!(
                        "{} could not say how {} is built: {why}",
                        job.making.tool(),
                        job.making.name()
                    ));
                }
            }
        }
        if done {
            job.running = None;
            if std::mem::take(&mut job.again) {
                self.start(&made.out);
            }
        }
        then
    }
}

// ---- one job -------------------------------------------------------------------------------

struct Work {
    making: Making,
    asked: HashSet<PathBuf>,
    running: Arc<Mutex<Running>>,
}

impl Work {
    /// Whether something was built that the servers have not seen.
    fn run(&self, say: &dyn Fn(Step)) -> io::Result<bool> {
        let m = &self.making;
        std::fs::create_dir_all(&m.out)?;
        std::fs::write(m.out.join(USED), "")?;
        if let Some(all) = m.out.parent() {
            remove_old(all, KEPT);
        }
        if m.xcode {
            return self.xcode(say);
        }
        let before = std::fs::read(m.settings()).ok();
        let args = m
            .fill(&m.args, &m.folder)
            .ok_or_else(|| io::Error::other("the folder's name cannot be written"))?;
        self.call(&args, &mut |_| Ok(()))?;
        let after = std::fs::read(m.settings())
            .map_err(|_| io::Error::other(format!("it wrote no {FILE}")))?;
        say(Step::Settings(
            before.as_ref() != Some(&after),
            Covered::default(),
        ));
        Ok(false)
    }

    /// Runs the program in the project's folder; `read` gets what it prints.
    fn call(
        &self,
        args: &[String],
        read: &mut dyn FnMut(&mut dyn BufRead) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut cmd = background_command(&self.making.program);
        cmd.args(args)
            .current_dir(&self.making.folder)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = {
            let mut running = lock(&self.running);
            if running.stopped {
                return Err(io::Error::other("stopped"));
            }
            let (child, tree) = ProcessTree::spawn(&mut cmd)?;
            running.tree = Some(tree);
            child
        };
        let errors = child.stderr.take().map(|mut e| {
            std::thread::spawn(move || {
                let mut kept = Vec::new();
                let _ = e.by_ref().take(256 * 1024).read_to_end(&mut kept);
                // The rest is not kept, but a full pipe would stop the program.
                let _ = io::copy(&mut e, &mut io::sink());
                kept
            })
        });
        let mut out = Kept::default();
        let mut result = Ok(());
        if let Some(stdout) = child.stdout.take() {
            let mut all = BufReader::new(stdout);
            result = read(&mut all);
            let _ = io::copy(&mut all, &mut out);
        }
        let ended = child.wait()?;
        // Only what is still running may be ended by its number.
        if let Some(tree) = lock(&self.running).tree.take() {
            tree.forget();
        }
        if ended.success() {
            return result;
        }
        let errors = errors.and_then(|e| e.join().ok()).unwrap_or_default();
        let texts = [errors, out.0].map(|t| String::from_utf8_lossy(&t).into_owned());
        Err(io::Error::other(reason(&texts)))
    }

    fn xcode(&self, say: &dyn Fn(Step)) -> io::Result<bool> {
        let m = &self.making;
        let kind = match m.project.extension().and_then(|e| e.to_str()) {
            Some("xcworkspace") => "-workspace",
            _ => "-project",
        };
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let project = [kind.to_string(), text(&m.project)];
        let mut list = Vec::new();
        let args = [&project[..], &["-list".into(), "-json".into()]].concat();
        self.call(&args, &mut |r| {
            to_json(r)?;
            list = schemes(&serde_json::from_reader(r)?);
            Ok(())
        })?;
        let name = m.name();
        list.sort_by_key(|s| *s != name);
        let built = m.out.join("build");
        let of = |scheme: &str| {
            let mut args = project.to_vec();
            let more = ["-scheme", scheme, "-derivedDataPath", &text(&built)];
            args.extend(more.map(str::to_string));
            args.extend(XCODE.map(str::to_string));
            args
        };
        let mut all = Settings::new(&m.folder);
        let (mut main, mut failed) = (None, None);
        for scheme in list.iter().take(MOST_SCHEMES) {
            let mut args = of(scheme);
            args.extend(["-showBuildSettingsForIndex".into(), "-json".into()]);
            let had = all.commands.len();
            let read = self.call(&args, &mut |r| {
                to_json(r)?;
                let mut from = serde_json::Deserializer::from_reader(r);
                Each(&mut |file, how| all.add(file, how))
                    .deserialize(&mut from)
                    .map_err(io::Error::from)
            });
            if let Err(e) = read {
                failed.get_or_insert(e);
                continue;
            }
            // The one that has the files that are open is built.
            if all.commands.len() > had {
                main = Some(scheme);
            }
            if self.asked.iter().all(|f| all.covered.files.contains(f)) {
                break;
            }
        }
        let Some(main) = main else {
            let none = || io::Error::other("it has no scheme with files to compile");
            return Err(failed.unwrap_or_else(none));
        };
        let new = all.write(&m.out)?;
        say(Step::Settings(new, all.covered));
        let before = modules(&built);
        let mut args = of(main);
        args.extend(["-quiet".into(), "build".into()]);
        // Code with mistakes in it does not build. What it imports was built all the same.
        if let Err(e) = self.call(&args, &mut |_| Ok(())) {
            tracing::info!("building {}: {e}", m.project.display());
        }
        Ok(modules(&built) != before)
    }
}

/// For both, what is asked and what is built: the settings name the folders that are built.
const XCODE: [&str; 3] = [
    // Only for this computer's processor, or the modules do not fit the settings.
    "ONLY_ACTIVE_ARCH=YES",
    "CODE_SIGNING_ALLOWED=NO",
    "COMPILER_INDEX_STORE_ENABLE=NO",
];

/// The end of what a program printed.
#[derive(Default)]
struct Kept(Vec<u8>);

impl io::Write for Kept {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        const MOST: usize = 64 * 1024;
        self.0.extend_from_slice(data);
        if self.0.len() > 2 * MOST {
            self.0.drain(..self.0.len() - MOST);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The line that says why a program failed.
fn reason(texts: &[String]) -> String {
    let lines = || texts.iter().flat_map(|t| t.lines()).map(str::trim);
    let error = lines().find(|l| l.to_lowercase().contains("error"));
    let line = error.or_else(|| lines().rfind(|l| !l.is_empty()));
    let plain = |c: &char| !c.is_control();
    line.unwrap_or("it stopped")
        .chars()
        .filter(plain)
        .take(200)
        .collect()
}

/// Skips what is said before the JSON begins.
fn to_json(r: &mut dyn BufRead) -> io::Result<()> {
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            return Err(io::Error::other("it said nothing"));
        }
        if buf[0] == b'{' {
            return Ok(());
        }
        let line = buf.iter().position(|b| *b == b'\n');
        let n = line.map_or(buf.len(), |n| n + 1);
        r.consume(n);
    }
}

fn schemes(about: &Value) -> Vec<String> {
    let of = |k: &str| about[k]["schemes"].as_array();
    let all = of("workspace").or_else(|| of("project"));
    let all = all.into_iter().flatten().filter_map(Value::as_str);
    all.map(str::to_string).collect()
}

/// The modules that were built and when, to see whether there are other ones.
fn modules(built: &Path) -> Vec<(PathBuf, Option<(SystemTime, u64)>)> {
    let inside = |dir: &Path| {
        let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
        all.map(|e| e.path()).collect::<Vec<_>>()
    };
    let is = |p: &Path, end: &str| p.extension().is_some_and(|e| e == end);
    let mut out = Vec::new();
    for dir in inside(&built.join("Build/Products")) {
        for p in inside(&dir) {
            let name = p.file_stem().unwrap_or_default().to_os_string();
            let folder = if is(&p, "framework") {
                let mut inner = PathBuf::from(name);
                inner.set_extension("swiftmodule");
                p.join("Modules").join(inner)
            } else {
                p
            };
            if is(&folder, "swiftmodule") {
                let files = inside(&folder).into_iter().filter(|f| is(f, "swiftmodule"));
                out.extend(files.map(|f| (f.clone(), changed(&f))));
            }
        }
    }
    out.sort();
    out
}

/// How Xcode compiles a file.
#[derive(Deserialize)]
struct How {
    #[serde(rename = "swiftASTCommandArguments", default)]
    swift: Option<Vec<String>>,
    #[serde(rename = "swiftASTModuleName", default)]
    module: Option<String>,
    #[serde(rename = "clangASTCommandArguments", default)]
    clang: Option<Vec<String>>,
}

/// Reads targets, each with its files, one file at a time: every one of them comes with the
/// names of all the others.
struct Each<'a>(&'a mut dyn FnMut(String, How));

impl<'de> DeserializeSeed<'de> for Each<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Each<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("targets")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while map.next_key::<IgnoredAny>()?.is_some() {
            map.next_value_seed(Files(&mut *self.0))?;
        }
        Ok(())
    }
}

struct Files<'a>(&'a mut dyn FnMut(String, How));

impl<'de> DeserializeSeed<'de> for Files<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Files<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("files")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some((file, how)) = map.next_entry()? {
            (self.0)(file, how);
        }
        Ok(())
    }
}

/// `compile_commands.json` as it is put together from what Xcode says.
struct Settings {
    folder: PathBuf,
    /// Xcode leaves out the `/private` that `/tmp` and `/var` are in.
    private: bool,
    commands: Vec<Value>,
    /// The names of the Swift files of each module, in a file of their own.
    lists: HashMap<String, String>,
    covered: Covered,
}

impl Settings {
    fn new(folder: &Path) -> Self {
        Settings {
            folder: folder.to_path_buf(),
            private: folder.starts_with("/private"),
            commands: Vec::new(),
            lists: HashMap::new(),
            covered: Covered::default(),
        }
    }

    fn whole(&self, text: String) -> String {
        let short = text.starts_with("/tmp/") || text.starts_with("/var/");
        match self.private && short {
            true => format!("/private{text}"),
            false => text,
        }
    }

    fn add(&mut self, file: String, how: How) {
        let file = self.whole(file);
        let (mut args, swift) = match (how.swift, how.clang) {
            (Some(a), _) if !a.is_empty() => (a, true),
            (_, Some(a)) if !a.is_empty() => (a, false),
            _ => return,
        };
        // A file may be in several targets. The first one counts.
        if !self.covered.files.insert(PathBuf::from(&file)) {
            return;
        }
        args = args.into_iter().map(|a| self.whole(a)).collect();
        if swift {
            let (files, mut rest): (Vec<_>, Vec<_>) =
                args.into_iter().partition(|a| a.ends_with(".swift"));
            let quoted = |f: &String| {
                let f = f.replace('\\', "\\\\").replace('"', "\\\"");
                format!("\"{f}\"\n")
            };
            let list: String = files.iter().map(quoted).collect();
            let mut hash = DefaultHasher::new();
            list.hash(&mut hash);
            let name = format!("{:016x}.files", hash.finish());
            rest.push(format!("@{{made}}/{name}"));
            self.lists.entry(name).or_insert(list);
            self.covered.modules.extend(how.module);
            args = rest;
        }
        args.insert(0, if swift { "swiftc" } else { "clang" }.into());
        self.commands.push(json!({
            "directory": self.folder,
            "file": file,
            "arguments": args,
        }));
    }

    /// Whether they are other ones than those that are there.
    fn write(&self, out: &Path) -> io::Result<bool> {
        for (name, list) in &self.lists {
            hefest_sys::files::write_whole(&out.join(name), list.as_bytes())?;
        }
        let text = serde_json::to_string(&self.commands)?;
        // As it stands in JSON, without the quotes.
        let place = serde_json::to_string(&out.to_string_lossy())?;
        let text = text.replace("@{made}", &format!("@{}", place.trim_matches('"')));
        let file = out.join(FILE);
        if std::fs::read(&file).is_ok_and(|old| old == text.as_bytes()) {
            return Ok(false);
        }
        hefest_sys::files::write_whole(&file, text.as_bytes())?;
        // Lists of files that were other ones then.
        for old in std::fs::read_dir(out)?.flatten() {
            let name = old.file_name().to_string_lossy().into_owned();
            if name.ends_with(".files") && !self.lists.contains_key(&name) {
                let _ = std::fs::remove_file(old.path());
            }
        }
        Ok(true)
    }
}

/// Removes the settings that were not used for so long. Only what was made here is touched.
fn remove_old(all: &Path, kept: Duration) {
    for dir in std::fs::read_dir(all).into_iter().flatten().flatten() {
        let used = std::fs::symlink_metadata(dir.path().join(USED));
        let old = used.and_then(|m| m.modified()).ok();
        let old = old.and_then(|t| t.elapsed().ok()).is_some_and(|e| e > kept);
        if old && dir.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(dir.path());
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[cfg(unix)]
    use std::sync::mpsc::Receiver;
    use std::sync::mpsc::channel;

    const SAID: &str = r#"note: one line before it
{"Shop": {
  "/tmp/w/App/A.swift": {"outputFilePath": "/a.o", "swiftASTModuleName": "Shop",
    "swiftASTCommandArguments": ["-module-name", "Shop", "/tmp/w/App/A.swift", "/tmp/w/App/B \"b\".swift", "-I", "/tmp/m"]},
  "/tmp/w/App/B \"b\".swift": {"swiftASTModuleName": "Shop",
    "swiftASTCommandArguments": ["-module-name", "Shop", "/tmp/w/App/A.swift", "/tmp/w/App/B \"b\".swift", "-I", "/tmp/m"]},
  "/tmp/w/C/a.c": {"clangASTCommandArguments": ["-x", "c", "/tmp/w/C/a.c"]},
  "/tmp/w/App/Assets.xcassets": {"toolchains": []}
}, "Other": {"/tmp/w/App/A.swift": {"swiftASTCommandArguments": ["-second"]}}}"#;

    fn settings(folder: &str) -> Settings {
        let mut all = Settings::new(Path::new(folder));
        let mut r = BufReader::with_capacity(16, SAID.as_bytes());
        to_json(&mut r).unwrap();
        let mut from = serde_json::Deserializer::from_reader(r);
        let add = &mut |file, how| all.add(file, how);
        Each(add).deserialize(&mut from).unwrap();
        all
    }

    #[test]
    fn what_xcode_says_becomes_settings_for_a_server() {
        let dir = tempfile::tempdir().unwrap();
        let all = settings("/tmp/w");
        assert_eq!((all.commands.len(), all.lists.len()), (3, 1));
        assert_eq!(all.covered.modules.len(), 1);
        std::fs::write(dir.path().join("old.files"), "").unwrap();
        assert!(all.write(dir.path()).unwrap());
        assert!(!all.write(dir.path()).unwrap(), "nothing new");
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        let made: Value = serde_json::from_str(&text).unwrap();
        let args = made[0]["arguments"].as_array().unwrap();
        assert_eq!(
            args[..5],
            ["swiftc", "-module-name", "Shop", "-I", "/tmp/m"]
        );
        // The names of the module's files are written once, not once for each file.
        let list = args[5].as_str().unwrap().strip_prefix('@').unwrap();
        assert_eq!(
            std::fs::read_to_string(list).unwrap(),
            "\"/tmp/w/App/A.swift\"\n\"/tmp/w/App/B \\\"b\\\".swift\"\n"
        );
        assert_eq!(made[1]["arguments"], made[0]["arguments"]);
        assert_eq!(
            made[2]["arguments"],
            json!(["clang", "-x", "c", "/tmp/w/C/a.c"])
        );
        assert!(!dir.path().join("old.files").exists());
        // Xcode's names for files are the ones the editor has.
        let private = settings("/private/tmp/w");
        assert_eq!(private.commands[2]["file"], "/private/tmp/w/C/a.c");
        assert_eq!(private.commands[2]["arguments"][3], "/private/tmp/w/C/a.c");
    }

    #[test]
    fn small_things() {
        let way = |a: &str, b: &str| relative(Path::new(a), Path::new(b));
        assert_eq!(way("/a/b/c", "/a/x/y"), Some("../../x/y".into()));
        assert_eq!(way("/a", "/a/x"), Some("x".into()));
        let list = json!({"workspace": {"schemes": ["A", "B"]}});
        assert_eq!(schemes(&list), ["A", "B"]);
        assert_eq!(schemes(&json!({"project": {"schemes": ["C"]}})), ["C"]);
        assert!(to_json(&mut &b"no such project\n"[..]).is_err());
        let said = [
            "one\n".into(),
            "two\nxcodebuild: error: no Xcode\nmore".into(),
        ];
        assert_eq!(reason(&said), "xcodebuild: error: no Xcode");
        assert_eq!(reason(&["a\nb\n\n".into()]), "b");
    }

    #[test]
    fn only_settings_nobody_uses_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        for d in ["used", "not-ours"] {
            std::fs::create_dir(dir.path().join(d)).unwrap();
        }
        std::fs::write(dir.path().join("used").join(USED), "").unwrap();
        remove_old(dir.path(), Duration::from_secs(60));
        assert!(dir.path().join("used").exists());
        std::thread::sleep(Duration::from_millis(20));
        remove_old(dir.path(), Duration::from_millis(1));
        let left = std::fs::read_dir(dir.path()).unwrap().flatten();
        let left: Vec<_> = left.map(|e| e.file_name()).collect();
        assert_eq!(left, ["not-ours"]);
    }

    #[cfg(unix)]
    fn making(dir: &Path, script: &str) -> Making {
        std::fs::write(dir.join("project.txt"), "1").unwrap();
        Making {
            project: dir.join("project.txt"),
            folder: dir.to_path_buf(),
            program: "/bin/sh".into(),
            args: ["-c", script, "sh", "{made}"].map(str::to_string).to_vec(),
            xcode: false,
            out: dir.join("made/one"),
        }
    }

    #[cfg(unix)]
    fn makers() -> (Makers, Receiver<Made>) {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let tell = move |made| drop(tx.lock().unwrap().send(made));
        (Makers::new(tell), rx)
    }

    #[cfg(unix)]
    fn next(makers: &mut Makers, from: &Receiver<Made>) -> Then {
        makers.on_made(from.recv_timeout(Duration::from_secs(20)).unwrap())
    }

    #[cfg(unix)]
    #[test]
    fn a_projects_own_tool_writes_them_and_again_when_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut all, said) = makers();
        let m = making(dir.path(), "cp project.txt \"$1/compile_commands.json\"");
        let file = dir.path().join("a.c");
        assert!(all.want(&m, &file).unwrap().contains("from sh…"));
        assert!(
            next(&mut all, &said).restart,
            "the server has not seen them"
        );
        assert_eq!(next(&mut all, &said), Then::default());
        // Another file has nothing to add, and nothing changed.
        assert_eq!(all.want(&m, &dir.path().join("b.c")), None);
        all.look();
        all.saved(&file);
        assert!(all.jobs.values().all(|j| j.running.is_none()));
        std::fs::write(dir.path().join("project.txt"), "22").unwrap();
        all.look();
        assert!(next(&mut all, &said).restart);
        assert!(!next(&mut all, &said).restart);
        // Saved as it was: asked, and the same.
        all.saved(&dir.path().join("project.txt"));
        assert!(!next(&mut all, &said).restart);
        assert!(!next(&mut all, &said).restart);
        assert_eq!(std::fs::read_to_string(m.settings()).unwrap(), "22");
    }

    #[cfg(unix)]
    #[test]
    fn a_failure_is_said_once_and_a_running_one_ends_with_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let (mut all, said) = makers();
        let m = making(dir.path(), "echo 'error: no compiler' >&2; exit 1");
        all.want(&m, &dir.path().join("a.c"));
        let why = next(&mut all, &said).say.unwrap();
        assert!(why.ends_with("is built: error: no compiler"), "{why}");
        all.saved(&dir.path().join("project.txt"));
        assert_eq!(next(&mut all, &said), Then::default());

        let (mut all, said) = makers();
        let other = tempfile::tempdir().unwrap();
        let m = making(other.path(), "echo $$ > pid; exec sleep 60");
        all.want(&m, &other.path().join("a.c"));
        let pid = other.path().join("pid");
        let read = || std::fs::read_to_string(&pid).unwrap_or_default();
        while !read().ends_with('\n') {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(all);
        // It says nothing any more, and its thread ends: that needs the program to end.
        let end = said.recv_timeout(Duration::from_secs(20));
        assert_eq!(end, Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
    }

    /// With the real tools: `HEFEST_TRY` is a file in a project that is not set up, and
    /// `HEFEST_TRY_AS` its language.
    #[test]
    #[ignore = "needs a project and its tools"]
    #[allow(clippy::print_stdout)]
    fn a_real_project_is_checked() {
        use crate::client::{Client, Event};
        use crate::servers::{Folder, plan};
        use hefest_core::{config::LspConfig, plugin::Plugins};
        let file = PathBuf::from(std::env::var("HEFEST_TRY").unwrap());
        let key = std::env::var("HEFEST_TRY_AS").unwrap();
        let root = PathBuf::from(std::env::var("HEFEST_TRY_IN").unwrap());
        let state = tempfile::tempdir().unwrap();
        let made = std::fs::canonicalize(state.path()).unwrap().join("made");
        let folder = Folder {
            root: &root,
            trusted: true,
            made: Some(&made),
        };
        let see = || {
            let (config, which) = (LspConfig::default(), hefest_sys::shells::which);
            plan(&config, &Plugins::default(), &key, &file, &which, folder)
        };
        let check = |what: &str| {
            let (tx, rx) = channel();
            let plan = see();
            let tx = Mutex::new(tx);
            let on = move |e| drop(tx.lock().unwrap().send(e));
            let client = Client::spawn(&plan.servers[0], &root, Box::new(on)).unwrap();
            client.open(&file, &key, 1, &std::fs::read_to_string(&file).unwrap());
            let mut last = None;
            while let Ok(event) = rx.recv_timeout(Duration::from_secs(6)) {
                if let Event::Diagnostics { items, .. } = event {
                    last = Some(items);
                }
            }
            let all = last.unwrap_or_default();
            println!("{what}: hidden {}, server says:", plan.unready.is_some());
            for d in all {
                println!("  {}", d.message.lines().next().unwrap_or_default());
            }
        };
        check("before");
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let mut all = Makers::new(move |m| drop(tx.lock().unwrap().send(m)));
        println!("{:?}", all.want(&see().making.unwrap(), &file));
        loop {
            let made = rx.recv_timeout(Duration::from_secs(100)).unwrap();
            let last = !matches!(made.step, Step::Settings(..));
            println!("{:?}", all.on_made(made));
            if last {
                break;
            }
        }
        check("after");
    }
}
