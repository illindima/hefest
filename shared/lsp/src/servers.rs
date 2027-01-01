//! Which servers check a file, by what the plugins say. Most languages have one; some files
//! have several: TypeScript, Angular for the templates, and the project's own ESLint and
//! Prettier; a type checker and Ruff for Python.
//!
//! Programs installed in the project (`node_modules/.bin` or a virtual environment, there or
//! in a folder above, up to the opened folder or its repository) go before the ones on `PATH`:
//! they are the versions it was written for.
//!
//! Most servers run code of the project: its own tools, its build scripts, its settings. They
//! start only in a folder the user trusts.

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use hefest_core::config::LspConfig;
use hefest_core::plugin::{Condition, From as Place, Near, Plugin, Plugins, Run, Server, Step};
use hefest_sys::paths::OsDirs;
use hefest_sys::shells::which_in;
use serde_json::Value;

use crate::make::Making;
use crate::missing::{Missing, Way, runner};
use crate::needs::{self, Unready};

/// A server to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// Files with the same one share the server.
    pub id: String,
    /// For messages.
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// It reports problems only to clients that say they will ask for them.
    pub ask: bool,
    /// Its settings, by the section it asks for.
    pub settings: Value,
    /// It starts in the opened folder. One in a folder that is not trusted starts outside: a
    /// program of its own may be looked for where it starts.
    pub inside: bool,
    /// What is missing if it only says that it is not there.
    stub: Option<(Vec<String>, Missing)>,
}

/// How a server is asked to fix a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// By a method of its own.
    Method(String),
    /// For a code action of this kind.
    Action(String),
}

impl From<&str> for Fix {
    fn from(how: &str) -> Self {
        if how.contains('/') {
            Fix::Method(how.to_string())
        } else {
            Fix::Action(how.to_string())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    pub servers: Vec<Launch>,
    pub missing: Vec<Missing>,
    /// The server that formats the file, when a tool for that is there (Prettier, Ruff).
    /// Otherwise the language's own server may.
    pub formatter: Option<String>,
    /// The server with a linter that fixes the file (ESLint, Ruff).
    pub fixer: Option<(String, Fix)>,
    /// Something there was not started because the folder is not trusted.
    pub held: bool,
    /// The project is not set up for its server: some of what that reports is not so.
    pub unready: Option<Unready>,
    /// The settings Hefest can get for it, whether it did before or not.
    pub making: Option<Making>,
}

/// The nearest `name` in one of these folders.
fn nearest<'p>(mut dirs: impl Iterator<Item = &'p Path>, name: &str) -> Option<PathBuf> {
    dirs.find_map(|d| Some(d.join(name)).filter(|p| p.exists()))
}

/// The topmost folder whose programs count for the opened one: itself, or the repository it is
/// a part of. That has to be the user's own, in their home folder: above it, anyone with an
/// account here may have put a `node_modules`.
pub(crate) fn top(root: &Path, home: Option<&Path>) -> PathBuf {
    let home = home.filter(|h| root.starts_with(h));
    let mut above = root
        .ancestors()
        .take_while(|d| home.is_some_and(|h| d.starts_with(h)));
    let repository = above.find(|d| d.join(".git").exists());
    repository.unwrap_or(root).to_path_buf()
}

impl Launch {
    /// It was started in `root`, stopped and said `why`: what is missing, if that was only
    /// something in its place.
    pub fn absent(&self, language: &str, root: &Path, why: &str) -> Option<Missing> {
        let (signs, missing) = self.stub.as_ref()?;
        if !signs.iter().any(|s| why.contains(s.as_str())) {
            return None;
        }
        let mut missing = missing.clone();
        missing.what = language.to_string();
        // What is there depends on the folder: a project may name its own version of Rust.
        if let Some(way) = missing.way.as_mut().filter(|_| self.inside) {
            way.folder = root.to_path_buf();
        }
        Some(missing)
    }

    pub fn new(name: &str, program: PathBuf, args: Vec<String>) -> Self {
        Launch {
            id: format!("{} {}", program.display(), args.join(" ")),
            name: name.to_string(),
            ask: false,
            settings: Value::Null,
            inside: true,
            stub: None,
            program,
            args,
        }
    }
}

struct Finder<'a> {
    file: &'a Path,
    /// Nothing above this folder counts.
    top: PathBuf,
    /// Finds a program on `PATH`.
    path: &'a dyn Fn(&str) -> Option<PathBuf>,
    trusted: bool,
    held: Cell<bool>,
}

impl Finder<'_> {
    /// The file's folder and those above it that count.
    fn dirs(&self) -> impl Iterator<Item = &Path> {
        let all = self.file.ancestors().skip(1);
        all.take_while(|d| d.starts_with(&self.top))
    }

    /// A folder's virtual environment, and where its programs are.
    fn environment(&self) -> Option<PathBuf> {
        self.dirs().find_map(|d| {
            let mut names = [".venv", "venv"].into_iter().map(|n| d.join(n));
            names.find(|v| v.join("pyvenv.cfg").is_file())
        })
    }

    fn in_environment(&self, program: &str) -> Option<PathBuf> {
        let env = self.environment()?;
        let mut dirs = ["bin", "Scripts"].into_iter().map(|d| env.join(d));
        dirs.find_map(|d| which_in(&d, program))
    }

    fn local(&self, program: &str) -> Option<PathBuf> {
        let mut dirs = self.dirs();
        dirs.find_map(|d| which_in(&d.join("node_modules").join(".bin"), program))
            .or_else(|| self.in_environment(program))
    }

    /// How to get one of these: a command that can run here, else one that could.
    fn way(&self, runs: &[&Run], server: &Server) -> Option<Way> {
        let runs_here = |line: &str| (self.path)(runner(line)).is_some();
        let way = |run: String, folder: PathBuf| Way {
            needs: (!runs_here(&run)).then(|| runner(&run).to_string()),
            run,
            folder,
        };
        let there = |s: &&Step| {
            let wanted = s.has.as_ref();
            wanted.is_none_or(|n| nearest(self.dirs(), n).is_some())
        };
        if let Some(step) = runs.iter().flat_map(|r| &r.add).find(there) {
            let wanted = server.when.iter().flat_map(|c| &c.has);
            let has = |d: &&Path| wanted.clone().any(|n| d.join(n).exists());
            let folder = self.dirs().find(has).unwrap_or(&self.top);
            return Some(way(with_major(&step.run, self.file), folder.to_path_buf()));
        }
        // Not in the project: its own settings could say where packages come from.
        let home = OsDirs::detect().home?;
        // Before there was `how`, it was said here, as in "install clangd (LLVM)".
        let all = || {
            let all = runs.iter().flat_map(|r| &r.install);
            all.filter(|l| runner(l) != "install")
        };
        let how = runs.iter().any(|r| !r.how.is_empty());
        let line = all().find(|l| runs_here(l));
        let line = line.or_else(|| all().next().filter(|_| !how))?;
        Some(way(line.clone(), home))
    }

    /// Of a tool, `title` says what it is missed for.
    fn missing(&self, what: &str, title: &str, runs: &[&Run], server: &Server) -> Missing {
        let way = self.way(runs, server);
        let program = runs.first().map_or("", |r| &r.command);
        // What the user reads is what will run: `pyright` may come by another way.
        let of = |r: &&&Run| way.as_ref().is_some_and(|w| r.install.contains(&w.run));
        let program = runs.iter().find(of).map_or(program, |r| &r.command);
        let old = || runs.iter().flat_map(|r| &r.install).next();
        let how = runs.iter().map(|r| &r.how).find(|h| !h.is_empty());
        let page = how.cloned().unwrap_or_default();
        let how = way.as_ref().map(|w| &w.run).or(how).or_else(old);
        let how = how.map_or(String::new(), |h| format!(" To install it: {h}"));
        let title = with_major(title, self.file);
        let text = match title.is_empty() {
            true => format!("{what} files are not checked: no {program}.{how}"),
            false if how.is_empty() => title.clone(),
            false => format!("{title}: no {program}.{how}"),
        };
        let bins = [
            "node_modules/.bin",
            ".venv/bin",
            ".venv/Scripts",
            "venv/bin",
            "venv/Scripts",
        ];
        let places = self.dirs().flat_map(|d| bins.iter().map(|b| d.join(b)));
        let places = runs
            .iter()
            .any(|r| r.from != Place::Path)
            .then(|| places.collect());
        // Adding something to a project runs code of it.
        let adds = runs.iter().any(|r| !r.add.is_empty());
        Missing {
            what: what.to_string(),
            text,
            title,
            program: program.to_string(),
            places: places.unwrap_or_default(),
            stub: None,
            how: page,
            way: way.filter(|_| self.trusted || !adds),
        }
    }

    fn holds(&self, c: &Condition, program: Option<&Path>) -> bool {
        let real = match (c.near, program.map(std::fs::canonicalize)) {
            (Near::File, _) => None,
            (Near::Program, Some(Ok(p))) => Some(p),
            (Near::Program, _) => return false,
        };
        let find = |name: &String| match &real {
            None => nearest(self.dirs(), name),
            Some(p) => nearest(p.ancestors().skip(1), name),
        };
        let mut found = c.has.iter().filter_map(find);
        found.any(|p| c.without.as_ref().is_none_or(|w| !p.join(w).exists()))
    }

    fn applies(&self, server: &Server) -> bool {
        server.when.iter().all(|c| self.holds(c, None))
    }

    /// Whether this is the one to run, found at `program`.
    fn fits(&self, run: &Run, program: &Path) -> bool {
        run.when.iter().all(|c| self.holds(c, Some(program)))
            && !run.unless.iter().any(|c| self.holds(c, Some(program)))
    }

    /// The first of these the project has, else the first there is.
    fn first<'r>(&self, runs: &'r [Run]) -> Option<(&'r Run, PathBuf)> {
        let look = |r: &'r Run, program: Option<PathBuf>| {
            let program = program.filter(|p| self.fits(r, p))?;
            Some((r, program))
        };
        let own = runs.iter().filter(|r| r.from != Place::Path);
        let own = own.filter_map(|r| look(r, self.local(&r.command)));
        let rest = runs.iter().filter(|r| r.from != Place::Project);
        let rest = rest.filter_map(|r| look(r, (self.path)(&r.command)));
        own.chain(rest).next()
    }

    /// The one that may start: in a folder that is not trusted, only from `PATH` and only if it
    /// runs nothing of the project.
    fn allowed<'r>(&self, runs: &'r [Run]) -> Option<(&'r Run, PathBuf)> {
        let found = self.first(runs)?;
        if self.trusted {
            return Some(found);
        }
        let mut safe = runs
            .iter()
            .filter(|r| r.untrusted && r.from != Place::Project);
        let safe = safe.find_map(|r| {
            let program = (self.path)(&r.command).filter(|p| self.fits(r, p))?;
            Some((r, program))
        });
        if safe.is_none() {
            self.held.set(true);
        }
        safe
    }

    /// The folders that hold these packages, for the file and for the program.
    fn modules(&self, names: &[String], program: &Path) -> String {
        let mut dirs: Vec<PathBuf> = Vec::new();
        for name in names {
            let package = nearest(self.dirs(), &format!("node_modules/{name}"));
            let mut around = package.iter().flat_map(|p| p.ancestors());
            dirs.extend(
                around
                    .find(|d| d.ends_with("node_modules"))
                    .map(Path::to_path_buf),
            );
        }
        // A server has to be told where its own parts are, too.
        let real = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
        for dir in real.ancestors().chain(program.ancestors()).skip(1) {
            if dir.ends_with("node_modules") {
                dirs.push(dir.to_path_buf());
            }
            let inner = dir.join("node_modules");
            if names.iter().any(|n| inner.join(n).is_dir()) {
                dirs.push(inner);
            }
        }
        let mut seen = HashSet::new();
        dirs.retain(|d| seen.insert(d.clone()));
        let places: Vec<_> = dirs.iter().map(|d| d.to_string_lossy()).collect();
        places.join(",")
    }

    /// Settings with the environment's Python put in; none if they need one and there is none.
    fn settings(&self, settings: &impl serde::Serialize) -> Value {
        fn fill(value: &mut Value, python: Option<&str>) -> bool {
            match value {
                Value::String(s) if s == "{python}" => match python {
                    Some(p) => *s = p.to_string(),
                    None => return false,
                },
                Value::Array(all) => return all.iter_mut().all(|v| fill(v, python)),
                Value::Object(all) => return all.values_mut().all(|v| fill(v, python)),
                _ => {}
            }
            true
        }
        let mut out = serde_json::to_value(settings).unwrap_or_default();
        let python = self.in_environment("python");
        let python = python.as_ref().map(|p| p.to_string_lossy());
        if fill(&mut out, python.as_deref()) {
            out
        } else {
            Value::Null
        }
    }

    /// The server a plugin describes, or the configured one in its place.
    fn launch(
        &self,
        server: &Server,
        texts: Option<&BTreeMap<String, String>>,
        plugin: &str,
        configured: Option<&Run>,
    ) -> Option<Launch> {
        let runs = configured.map_or(&server.run[..], std::slice::from_ref);
        let (run, program) = self.allowed(runs)?;
        let mut places = None;
        let mut id = vec![program.to_string_lossy().into_owned()];
        let mut args = Vec::new();
        for arg in &run.args {
            let name = arg.strip_prefix("{text:").and_then(|a| a.strip_suffix('}'));
            if let Some(text) = name.and_then(|n| texts?.get(n)) {
                // The name says as much as the text.
                id.push(format!("{plugin}/{arg}"));
                args.push(text.clone());
                continue;
            }
            let arg = if arg.contains("{modules}") {
                let places = places.get_or_insert_with(|| self.modules(&server.modules, &program));
                arg.replace("{modules}", places)
            } else {
                arg.clone()
            };
            id.push(arg.clone());
            args.push(arg);
        }
        let settings = self.settings(&server.settings);
        if !settings.is_null() {
            id.push(settings.to_string());
        }
        let name = if server.name.is_empty() || configured.is_some() {
            &run.command
        } else {
            &server.name
        };
        let stub = (!run.absent.is_empty()).then(|| {
            let mut missing = self.missing("", "", &[run], server);
            missing.stub = Some(program.clone());
            (run.absent.clone(), missing)
        });
        Some(Launch {
            stub,
            id: id.join(" "),
            name: name.clone(),
            program,
            args,
            // Also when it is the user who names it.
            ask: server.run.iter().any(|r| r.ask && r.command == run.command),
            settings,
            inside: self.trusted,
        })
    }
}

impl Plan {
    /// For one of several open folders: it does not share its servers with the others.
    pub fn for_folder(mut self, folder: &Path) -> Self {
        let own = |id: &mut String| *id = format!("{}: {id}", folder.display());
        self.servers.iter_mut().for_each(|s| own(&mut s.id));
        self.formatter.iter_mut().for_each(own);
        self.fixer.iter_mut().for_each(|f| own(&mut f.0));
        self.unready.iter_mut().for_each(|u| own(&mut u.server));
        self
    }

    /// Looks at what the project needs for this server, and tells the server where the
    /// settings are that Hefest got for it.
    fn set_up(
        &mut self,
        mut launch: Launch,
        known: &Server,
        find: &Finder,
        config: &LspConfig,
        folder: &Folder,
    ) -> Launch {
        let found = needs::look(&known.needs, find.file, &find.top);
        let Some(found) = found.filter(|f| f.ready.is_none()) else {
            return launch;
        };
        // One the user names in place of the known ones may not know these arguments.
        let ours = launch.program.file_stem().is_some_and(|p| {
            let mut all = known.run.iter();
            all.any(|r| Some(r.command.as_str()) == p.to_str())
        });
        if let Some(made) = folder.made
            && config.prepare
            && folder.trusted
            && ours
            && let Some(making) = Making::of(&found, find.file, &find.top, find.path, made)
        {
            let there = making.settings().is_file();
            let args = there.then(|| making.fill(&found.need.args, folder.root));
            self.making = Some(making);
            if let Some(args) = args.flatten() {
                launch.id = format!("{} {}", launch.id, args.join(" "));
                launch.args.extend(args);
                return launch;
            }
        }
        if config.hide_false_errors {
            self.unready = Some(Unready::new(&found, &launch.id, &find.top));
        }
        launch
    }
}

/// The opened folder a file is in.
#[derive(Debug, Clone, Copy)]
pub struct Folder<'a> {
    pub root: &'a Path,
    /// Whether it may run code of its own.
    pub trusted: bool,
    /// Where Hefest keeps the settings it gets for projects. Without it, it gets none.
    pub made: Option<&'a Path>,
}

/// The servers for `file`, in the language `key`. `path` finds a program on `PATH`.
pub fn plan(
    config: &LspConfig,
    plugins: &Plugins,
    key: &str,
    file: &Path,
    path: &dyn Fn(&str) -> Option<PathBuf>,
    folder: Folder,
) -> Plan {
    let mut plan = Plan::default();
    if !config.enabled {
        return plan;
    }
    let find = Finder {
        file,
        top: top(folder.root, OsDirs::detect().home.as_deref()),
        path,
        trusted: folder.trusted,
        held: Cell::new(false),
    };
    let configured = |name: &str| {
        let named = config.servers.get(name)?;
        Some(Run {
            command: named.command.clone(),
            args: named.args.clone(),
            from: Place::Either,
            ..Run::default()
        })
    };
    let (tools, own): (Vec<_>, Vec<_>) = plugins.servers(key).partition(|(_, s)| s.id.is_some());
    let tools: Vec<(&Plugin, &Server, &str)> = tools
        .into_iter()
        .filter_map(|(p, s)| Some((p, s, s.id.as_deref()?)))
        .filter(|(_, s, id)| !config.off(id) && find.applies(s))
        .collect();

    let named = configured(key);
    let replaced = tools
        .iter()
        .any(|(_, s, _)| s.replaces.iter().any(|l| l == key));
    if let Some(run) = named.filter(|_| !config.off(key)) {
        // What is known about the language's own server holds for the configured one.
        let none = Server::default();
        let known = own.first().map_or(&none, |(_, s)| *s);
        match find.launch(known, None, "", Some(&run)) {
            Some(server) => {
                let server = plan.set_up(server, known, &find, config, &folder);
                plan.servers.push(server);
            }
            None if find.held.get() => plan.held = true,
            None => plan.missing.push(find.missing(key, "", &[&run], &none)),
        }
    } else if !config.off(key) {
        let own: Vec<_> = own.into_iter().filter(|(_, s)| find.applies(s)).collect();
        let mut found = own
            .iter()
            .filter_map(|(p, s)| Some((*s, find.launch(s, Some(&p.texts), &p.name, None)?)));
        if let Some((known, server)) = found.next() {
            let server = plan.set_up(server, known, &find, config, &folder);
            plan.servers.push(server);
        } else if find.held.get() {
            plan.held = true;
        } else if !replaced {
            let runs: Vec<&Run> = own.iter().flat_map(|(_, s)| &s.run).collect();
            if !runs.is_empty() {
                let none = Server::default();
                let server = own.first().map_or(&none, |(_, s)| *s);
                plan.missing.push(find.missing(key, "", &runs, server));
            }
        }
    }
    for (plugin, server, id) in tools {
        let run = configured(id);
        find.held.set(false);
        let found = find.launch(server, Some(&plugin.texts), &plugin.name, run.as_ref());
        match (found, run) {
            (Some(found), _) => {
                if server.formats && plan.formatter.is_none() {
                    plan.formatter = Some(found.id.clone());
                }
                if let (Some(how), None) = (&server.fixer, &plan.fixer) {
                    plan.fixer = Some((found.id.clone(), Fix::from(how.as_str())));
                }
                plan.servers.push(found);
            }
            (None, _) if find.held.get() => plan.held = true,
            (None, Some(run)) => {
                let title = format!("{id} is not used: no {}.", run.command);
                plan.missing.push(find.missing(id, &title, &[&run], server));
            }
            (None, None) if !server.missing.is_empty() => {
                let runs: Vec<&Run> = server.run.iter().collect();
                plan.missing
                    .push(find.missing(id, &server.missing, &runs, server));
            }
            (None, None) => {}
        }
    }
    plan
}

/// `{major:package}` in a text becomes the major version of a package the project uses, for
/// tools that have to be of the same version. `latest`, where that is not known.
fn with_major(text: &str, file: &Path) -> String {
    let Some((before, rest)) = text.split_once("{major:") else {
        return text.to_string();
    };
    let Some((package, after)) = rest.split_once('}') else {
        return text.to_string();
    };
    let version = |path: PathBuf, at: &[&str]| -> Option<u32> {
        let text = hefest_sys::files::read(&path, 1024 * 1024).ok()?;
        let all: serde_json::Value = serde_json::from_slice(&text).ok()?;
        let found = at.iter().try_fold(&all, |v, key| v.get(key))?.as_str()?;
        // `^20.1.0`, `~20`, `>=20 <21`: the first number.
        let digits = found.trim_start_matches(|c: char| !c.is_ascii_digit());
        let end = digits.find(|c: char| !c.is_ascii_digit());
        digits[..end.unwrap_or(digits.len())].parse().ok()
    };
    let known = file.ancestors().skip(1).find_map(|dir| {
        let installed = dir.join("node_modules").join(package).join("package.json");
        let wanted = |of| version(dir.join("package.json"), &[of, package]);
        version(installed, &["version"])
            .or_else(|| wanted("dependencies"))
            .or_else(|| wanted("devDependencies"))
    });
    let known = known.map_or("latest".into(), |v| v.to_string());
    format!("{before}{known}{after}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_core::config::lsp::ServerConfig;
    use std::env::consts::EXE_SUFFIX;

    fn touch(root: &Path, files: &[&str]) {
        for f in files {
            // Windows knows programs by their ending.
            let program = f.contains("bin/");
            let ending = if program { EXE_SUFFIX } else { "" };
            let p = root.join(format!("{f}{ending}"));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }

    fn open(root: &Path, trusted: bool) -> Folder<'_> {
        Folder {
            root,
            trusted,
            made: None,
        }
    }

    /// The test's folder: the one the system made for it.
    fn base(file: &Path) -> &Path {
        let temp = std::env::temp_dir();
        let own = |d: &&Path| d.parent() == Some(&temp);
        file.ancestors().find(own).unwrap_or(Path::new("/"))
    }

    /// With the plugins that come with Hefest.
    fn plan(
        config: &LspConfig,
        key: &str,
        file: &Path,
        path: &dyn Fn(&str) -> Option<PathBuf>,
    ) -> Plan {
        super::plan(
            config,
            &Plugins::default(),
            key,
            file,
            path,
            open(base(file), true),
        )
    }

    fn names(plan: &Plan) -> Vec<&str> {
        plan.servers.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn typescript_has_the_server_its_version_needs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(
            root,
            &[
                "old/node_modules/typescript/lib/tsserver.js",
                "new/node_modules/typescript/lib/getExePath.js",
                "new/node_modules/.bin/tsc",
            ],
        );
        let config = LspConfig::default();
        let on_path = |p: &str| Some(PathBuf::from("/bin").join(p));
        let old = plan(&config, "typescript", &root.join("old/src/a.ts"), &on_path);
        assert_eq!(names(&old), ["typescript-language-server"]);
        let new = plan(&config, "tsx", &root.join("new/src/deep/a.tsx"), &on_path);
        assert_eq!(names(&new), ["tsc"]);
        assert_eq!(new.servers[0].args, ["--lsp", "--stdio"]);
        assert!(
            new.servers[0].program.starts_with(root),
            "the project's own"
        );
        // Nothing installed: said, with what to do.
        let none = plan(&config, "typescript", &root.join("old/src/a.ts"), &|_| None);
        assert!(none.servers.is_empty());
        assert!(
            none.missing[0]
                .text
                .contains("npm i -g typescript-language-server")
        );
    }

    #[test]
    fn python_is_checked_in_its_environment() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(
            root,
            &[
                "api/.venv/pyvenv.cfg",
                "api/.venv/bin/python",
                "api/.venv/bin/basedpyright-langserver",
                "api/.venv/bin/ruff",
            ],
        );
        let mut config = LspConfig::default();
        let on_path = |p: &str| Some(PathBuf::from("/bin").join(p));
        let api = plan(&config, "python", &root.join("api/src/a.py"), &on_path);
        // The project's checker, though another is on PATH.
        assert_eq!(names(&api), ["basedpyright-langserver", "ruff"]);
        let python = root.join(format!("api/.venv/bin/python{EXE_SUFFIX}"));
        let known = &api.servers[0].settings["python"]["pythonPath"];
        assert_eq!(known.as_str().map(Path::new), Some(&*python));
        assert!(api.servers[1].program.starts_with(root));
        assert_eq!(api.formatter.as_ref(), Some(&api.servers[1].id));
        // Elsewhere: what is on PATH, with nothing to say about packages.
        let other = plan(&config, "python", &root.join("b.py"), &on_path);
        assert_eq!(names(&other), ["pyright-langserver", "ruff"]);
        assert!(other.servers[0].settings.is_null());
        config
            .servers
            .insert("ruff".into(), ServerConfig::default());
        let plain = plan(&config, "python", &root.join("b.py"), &on_path);
        assert_eq!(
            (names(&plain), plain.formatter.clone()),
            (vec!["pyright-langserver"], None)
        );
    }

    #[test]
    fn csharp_prefers_roslyn_and_keeps_it_quiet() {
        let config = LspConfig::default();
        let file = Path::new("/w/Api/Program.cs");
        let both = plan(&config, "c#", file, &|p| {
            Some(PathBuf::from("/bin").join(p))
        });
        assert_eq!(names(&both), ["roslyn-language-server"]);
        assert!(both.servers[0].ask);
        assert!(
            both.servers[0]
                .args
                .ends_with(&["--telemetryLevel".into(), "off".into()])
        );
        let old = |p: &str| (p == "csharp-ls").then(|| PathBuf::from("/bin/csharp-ls"));
        let one = plan(&config, "c#", file, &old);
        assert_eq!(
            (names(&one), one.servers[0].ask),
            (vec!["csharp-ls"], false)
        );
    }

    #[test]
    fn a_web_file_has_every_tool_its_project_uses() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(
            root,
            &[
                "node_modules/typescript/lib/tsserver.js",
                "node_modules/@angular/core/package.json",
                "node_modules/@angular/language-service/package.json",
                "node_modules/.bin/ngserver",
                "node_modules/.bin/typescript-language-server",
                "node_modules/eslint/package.json",
                "node_modules/prettier/package.json",
            ],
        );
        let mut config = LspConfig::default();
        let node = |p: &str| (p == "node").then(|| PathBuf::from("/bin/node"));
        let see = |config: &LspConfig, key: &str, file: &str| {
            plan(config, key, &root.join("apps/shop/src").join(file), &node)
        };
        let ts = see(&config, "typescript", "a.component.ts");
        let (lint, style) = ("ESLint", "Prettier");
        assert_eq!(
            names(&ts),
            ["typescript-language-server", "ngserver", lint, style]
        );
        assert_eq!(ts.formatter.as_ref(), Some(&ts.servers[3].id));
        let fix = Fix::Method("hefest/fix".into());
        assert_eq!(ts.fixer, Some((ts.servers[2].id.clone(), fix)));
        // Open with another folder, it has the same servers for itself.
        let own = ts.clone().for_folder(Path::new("/w/api"));
        assert_eq!(own.formatter.as_ref(), Some(&own.servers[3].id));
        assert_eq!(own.fixer.unwrap().0, own.servers[2].id);
        assert_ne!(own.servers[2].id, ts.servers[2].id);
        assert!(ts.servers[2].args[1].contains("publishDiagnostics"));
        assert!(ts.servers[2].id.len() < 200, "without the text");
        assert!(ts.missing.is_empty());
        let modules = root.join("node_modules");
        assert!(ts.servers[1].args[2].contains(&*modules.to_string_lossy()));
        let html = see(&config, "html", "a.component.html");
        assert_eq!(names(&html), ["ngserver", lint, style]);
        // The language's own server helps with the rest of a page, but nobody has to have it.
        assert!(html.missing.is_empty());
        let both = |p: &str| {
            let there = p == "vscode-html-language-server";
            node(p).or_else(|| there.then(|| PathBuf::from("/bin/html")))
        };
        let html = root.join("apps/shop/src/a.component.html");
        let html = plan(&config, "html", &html, &both);
        assert_eq!(
            names(&html)[..2],
            ["vscode-html-language-server", "ngserver"]
        );
        // Other languages have nothing to do with either.
        let rust = see(&config, "rust", "main.rs");
        assert!(rust.servers.is_empty() && rust.formatter.is_none());

        // Each can be turned off.
        for name in ["angular", "eslint"] {
            config.servers.insert(name.into(), ServerConfig::default());
        }
        let ts = see(&config, "typescript", "a.component.ts");
        assert_eq!(names(&ts), ["typescript-language-server", style]);
        assert_eq!((ts.fixer.is_none(), ts.formatter.is_some()), (true, true));
        assert_eq!(ts.servers[1].args[2..], ["no-eslint"]);
        // Or be another program.
        let own = ServerConfig {
            command: "node".into(),
            args: vec!["lint.js".into()],
        };
        config.servers.insert("eslint".into(), own);
        let ts = see(&config, "typescript", "a.component.ts");
        assert_eq!(ts.servers[1].args, ["lint.js"]);
        assert!(ts.fixer.is_some());
        config.enabled = false;
        assert_eq!(see(&config, "typescript", "a.ts"), Plan::default());
    }

    #[test]
    fn a_missing_tool_is_asked_for_in_the_projects_version() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(root, &["angular.json"]);
        let file = root.join("src/app.component.html");
        let said = || {
            let found = plan(&LspConfig::default(), "html", &file, &|_| None);
            let angular = found.missing.into_iter().find(|m| m.what == "angular");
            angular.unwrap().text
        };
        assert!(
            said().ends_with("@angular/language-server@latest"),
            "{}",
            said()
        );
        let package = |text: &str| std::fs::write(root.join("package.json"), text).unwrap();
        package(r#"{"dependencies": {"@angular/core": "^20.3.0"}}"#);
        assert!(
            said().ends_with("@angular/language-server@20"),
            "{}",
            said()
        );
        // Whatever stands there, only a number gets into a command.
        package(r#"{"dependencies": {"@angular/core": "; rm 1; x"}}"#);
        assert!(said().ends_with("@angular/language-server@1"), "{}", said());
        // What is installed counts more.
        let core = root.join("node_modules/@angular/core");
        std::fs::create_dir_all(&core).unwrap();
        std::fs::write(core.join("package.json"), r#"{"version": "22.3.4"}"#).unwrap();
        assert!(
            said().ends_with("@angular/language-server@22"),
            "{}",
            said()
        );
    }

    /// Finds these programs on `PATH`, and no others.
    fn only<'a>(all: &'a [&str]) -> impl Fn(&str) -> Option<PathBuf> + 'a {
        |p| all.contains(&p).then(|| PathBuf::from("/bin").join(p))
    }

    #[test]
    fn what_is_missing_is_offered_by_an_installer_that_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let offer = |key: &str, file: &str, there: &[&str]| {
            let found = plan(
                &LspConfig::default(),
                key,
                &dir.path().join(file),
                &only(there),
            );
            found.missing[0].offer(key)
        };
        let first = offer("python", "a.py", &["npm", "brew", "uv"]).unwrap();
        assert_eq!(first.command, "npm i -g pyright");
        assert_eq!(first.what, ["server python"]);
        assert!(first.text.contains("pyright-langserver"), "{}", first.text);
        // Not in the project: what is in it could say where packages come from.
        let task = first.task.unwrap();
        assert_eq!(
            (task.command, task.folder),
            (first.command, OsDirs::detect().home)
        );
        assert_eq!(
            offer("python", "a.py", &["brew", "uv"]).unwrap().command,
            "brew install pyright"
        );
        let other = offer("python", "a.py", &["pipx"]).unwrap();
        assert_eq!(other.command, "pipx install basedpyright");
        assert!(
            other.text.contains("basedpyright-langserver"),
            "{}",
            other.text
        );
        // With none of them, it is said what it takes, and nothing can run.
        let none = offer("python", "a.py", &[]).unwrap();
        assert_eq!(
            (none.command.as_str(), none.task),
            ("npm i -g pyright", None)
        );
        assert!(none.text.contains("needs npm"), "{}", none.text);
        // `sudo` is always there; what it runs may not be.
        let c = offer("c", "a.c", &["sudo"]).unwrap();
        assert_eq!((c.command.as_str(), c.task), ("", None));
        assert!(c.page.is_some_and(|p| p.contains("clangd.llvm.org")));
        let c = offer("c", "a.c", &["sudo", "apt"]).unwrap();
        assert_eq!(c.command, "sudo apt install clangd");
        // Where no command does it, it says where to get it.
        let swift = plan(
            &LspConfig::default(),
            "swift",
            Path::new("/w/a.swift"),
            &only(&["brew"]),
        );
        let page = swift.missing[0].offer("Swift").unwrap();
        assert_eq!(page.page.as_deref(), Some("https://www.swift.org/install"));
        assert!(page.text.contains("It is a part of Xcode"), "{}", page.text);
        assert!(
            swift.missing[0].text.contains("swift.org"),
            "{}",
            swift.missing[0].text
        );
    }

    #[test]
    fn words_in_place_of_a_command_are_never_run() {
        let plugin = "name: old\nservers:\n  - languages: [sql]\n    run: [{command: sqls, install: install sqls (Go)}]\n";
        let (plugin, _) = Plugin::from_yaml(plugin, &|_| None).unwrap();
        let plugins = Plugins::new(vec![plugin], &Default::default());
        let file = Path::new("/w/a.sql");
        let there = only(&["install", "npm"]);
        let config = LspConfig::default();
        let found = super::plan(
            &config,
            &plugins,
            "sql",
            file,
            &there,
            open(base(file), true),
        );
        assert_eq!(found.missing[0].offer("SQL"), None);
        assert!(
            found.missing[0]
                .text
                .ends_with("To install it: install sqls (Go)")
        );
    }

    #[test]
    fn a_projects_tool_is_added_to_it_once_it_is_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(
            root,
            &["web/angular.json", "web/src/app/a.html", "pnpm-lock.yaml"],
        );
        let file = root.join("web/src/app/a.html");
        let there = only(&["npm", "pnpm"]);
        let config = LspConfig::default();
        let angular = |trusted: bool| {
            let folder = open(root, trusted);
            let found = super::plan(&config, &Plugins::default(), "html", &file, &there, folder);
            let mut all = found.missing.into_iter();
            all.find(|m| m.what == "angular").unwrap()
        };
        assert_eq!(
            angular(false).offer("HTML"),
            None,
            "it would run code of the project"
        );
        let missing = angular(true);
        let offer = missing.offer("HTML").unwrap();
        assert_eq!(offer.title(), "Angular templates are not checked");
        assert_eq!(offer.command, "pnpm add -D @angular/language-server@latest");
        assert_eq!(offer.task.unwrap().folder, Some(root.join("web")));
        assert!(!missing.is_there(&there));
        touch(root, &["web/node_modules/.bin/ngserver"]);
        assert!(missing.is_there(&there));
    }

    /// What rustup has in place of a part that is not installed.
    #[cfg(unix)]
    #[test]
    fn something_in_its_place_is_not_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(root, &["bin/rust-analyzer", "a.rs"]);
        let program = root.join("bin/rust-analyzer");
        let write = |code: u8| {
            // By another process: see `write_program` in hefest-git's tests.
            let text = format!("#!/bin/sh\ntest \"$1\" = --version && exit {code}\n");
            let mut sh = std::process::Command::new("/bin/sh");
            sh.args(["-c", r#"printf %s "$1" > "$0""#])
                .arg(&program)
                .arg(text);
            assert!(sh.status().unwrap().success());
        };
        write(1);
        let there = |p: &str| match p {
            "rust-analyzer" => Some(program.clone()),
            "rustup" => Some(PathBuf::from("/bin/rustup")),
            _ => None,
        };
        let found = plan(&LspConfig::default(), "rust", &root.join("a.rs"), &there);
        let server = &found.servers[0];
        assert_eq!(server.absent("rust", root, "it crashed"), None);
        let why = "the server stopped: error: Unknown binary 'rust-analyzer' in official toolchain 'stable'.";
        let missing = server.absent("rust", root, why).unwrap();
        let offer = missing.offer("Rust").unwrap();
        assert_eq!(offer.command, "rustup component add rust-analyzer");
        assert_eq!(offer.what, ["server rust"]);
        // For the version of Rust this project uses.
        assert_eq!(offer.task.unwrap().folder.as_deref(), Some(root));
        assert!(!missing.is_there(&there));
        write(0);
        assert!(missing.is_there(&there));
    }

    #[test]
    fn a_configured_server_goes_before_the_built_in_ones() {
        let mut config = LspConfig::default();
        let on_path = |p: &str| Some(PathBuf::from("/bin").join(p));
        let own = |command: &str| ServerConfig {
            command: command.into(),
            args: vec!["--mine".into()],
        };
        config
            .servers
            .insert("c#".into(), own("roslyn-language-server"));
        let file = Path::new("/w/a.cs");
        let found = plan(&config, "c#", file, &on_path);
        assert_eq!(found.servers[0].args, ["--mine"]);
        assert!(found.servers[0].ask, "still known to need it");
        let none = plan(&config, "c#", file, &|_| None);
        assert_eq!(
            none.missing[0].text,
            "c# files are not checked: no roslyn-language-server."
        );
        config.servers.insert("c#".into(), ServerConfig::default());
        assert_eq!(plan(&config, "c#", file, &on_path), Plan::default());
        // A language without a plugin can have one, too.
        config.servers.insert("sql".into(), own("sqls"));
        let sql = plan(&config, "sql", Path::new("/w/a.sql"), &on_path);
        assert_eq!(names(&sql), ["sqls"]);
    }

    #[test]
    fn a_folder_that_is_not_trusted_runs_nothing_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(
            root,
            &[
                "node_modules/typescript/lib/getExePath.js",
                "node_modules/.bin/tsc",
                "node_modules/.bin/ngserver",
                "node_modules/.bin/vscode-css-language-server",
                "node_modules/@angular/core/package.json",
                "node_modules/eslint/package.json",
                "node_modules/prettier/package.json",
                ".venv/pyvenv.cfg",
                ".venv/bin/python",
                ".venv/bin/ruff",
                ".venv/bin/pyright-langserver",
            ],
        );
        let config = LspConfig::default();
        let everything = |p: &str| Some(PathBuf::from("/bin").join(p));
        let nothing = |_: &str| None;
        let see = |key: &str, path: &dyn Fn(&str) -> Option<PathBuf>| {
            let file = root.join("src/a");
            let folder = open(root, false);
            super::plan(&config, &Plugins::default(), key, &file, path, folder)
        };
        for key in [
            "typescript",
            "tsx",
            "javascript",
            "python",
            "css",
            "html",
            "rust",
            "c#",
            "ruby",
        ] {
            for plan in [see(key, &everything), see(key, &nothing)] {
                for s in &plan.servers {
                    assert!(s.program.starts_with("/bin"), "{key}: {s:?}");
                    assert!(
                        [
                            "ruff",
                            "vscode-css-language-server",
                            "vscode-html-language-server"
                        ]
                        .contains(&&*s.name),
                        "{key}: {s:?}"
                    );
                    assert!(s.settings.is_null() && !s.inside);
                }
            }
        }
        // Said, instead of that something is missing.
        let ts = see("typescript", &everything);
        assert_eq!((ts.held, ts.missing.len(), ts.servers.len()), (true, 0, 0));
        // Those that only read may start, but not the project's copy of them.
        let py = see("python", &everything);
        assert_eq!((names(&py), py.held), (vec!["ruff"], true));
        assert!(see("css", &nothing).held);
        // One from the user's settings runs the project's code as well as any other.
        let mut own = LspConfig::default();
        let server = ServerConfig {
            command: "mine".into(),
            args: vec![],
        };
        own.servers.insert("go".into(), server);
        let go = super::plan(
            &own,
            &Plugins::default(),
            "go",
            &root.join("a.go"),
            &everything,
            open(root, false),
        );
        assert!(go.held && go.servers.is_empty());
        // Nothing there to start: nothing to ask about.
        let lua = see("lua", &nothing);
        assert_eq!((lua.held, lua.missing.len()), (false, 1));
    }

    #[test]
    fn programs_above_the_folder_are_not_the_projects() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let (repo, package) = (home.join("repo"), home.join("repo/packages/a"));
        let loose = home.join("loose");
        for d in [&repo.join(".git"), &package, &loose] {
            std::fs::create_dir_all(d).unwrap();
        }
        assert_eq!(top(&package, Some(&home)), repo);
        assert_eq!(top(&repo, Some(&home)), repo);
        assert_eq!(top(&loose, Some(&home)), loose);
        // Outside the home folder anyone may have put a `.git` above.
        assert_eq!(top(&package, Some(&loose)), package);
        assert_eq!(top(&package, None), package);

        touch(
            dir.path(),
            &[
                "node_modules/eslint/package.json",
                ".venv/pyvenv.cfg",
                ".venv/bin/ruff",
            ],
        );
        let see = |key: &str| {
            let (config, file) = (LspConfig::default(), loose.join("a"));
            super::plan(
                &config,
                &Plugins::default(),
                key,
                &file,
                &|_| None,
                open(&loose, true),
            )
        };
        assert!(see("python").servers.is_empty() && see("typescript").servers.is_empty());
    }

    /// What a file's project needs, with every program there.
    fn unready(key: &str, file: &Path) -> Option<Unready> {
        let on_path = |p: &str| Some(PathBuf::from("/bin").join(p));
        plan(&LspConfig::default(), key, file, &on_path).unready
    }

    #[test]
    fn swift_in_an_xcode_project_needs_its_settings() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(
            root,
            &[
                "light/Light.xcodeproj/project.pbxproj",
                "light/App/Main.swift",
                "light/Core/Package.swift",
                "both/Both.xcodeproj/project.pbxproj",
                "both/buildServer.json",
                "space/Space.xcworkspace/contents.xcworkspacedata",
                "loose/a.swift",
            ],
        );
        let see = |file: &str| unready("swift", &root.join(file));
        let app = see("light/App/Main.swift").unwrap();
        assert_eq!(app.folder, root.join("light"));
        assert!(
            app.text.starts_with("Errors in light are hidden: "),
            "{}",
            app.text
        );
        // A package inside is set up, though both have the same server.
        assert_eq!(see("light/Core/Sources/Core/a.swift"), None);
        assert_eq!(see("both/App/a.swift"), None);
        assert!(see("space/App/a.swift").is_some());
        assert_eq!(see("loose/a.swift"), None);
        let on_path = |p: &str| Some(PathBuf::from("/bin").join(p));
        let id = |file: &str| {
            let plan = plan(&LspConfig::default(), "swift", &root.join(file), &on_path);
            plan.servers[0].id.clone()
        };
        assert_eq!(app.server, id("light/App/Main.swift"));
        assert_eq!(app.server, id("light/Core/Sources/Core/a.swift"));
        // The user may want to see them all.
        let config = LspConfig {
            hide_false_errors: false,
            ..LspConfig::default()
        };
        let all = plan(
            &config,
            "swift",
            &root.join("light/App/Main.swift"),
            &on_path,
        );
        assert_eq!((all.unready, all.servers.len()), (None, 1));
    }

    #[test]
    fn each_language_knows_what_its_projects_need() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |file: &str, text: &str| {
            let p = root.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        let run = |key: &str, file: &str| {
            let found = unready(key, &root.join(file))?;
            let install = found.install.map(|i| (i.folder, i.run));
            Some(install.map(|(f, r)| {
                let folder = f.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                (folder, r)
            }))
        };
        let step = |folder: &str, run: &str| Some(Some((folder.to_string(), run.to_string())));

        // Packages of a workspace are installed where its lock file is.
        write("web/package.json", r#"{"workspaces": ["packages/*"]}"#);
        write("web/pnpm-lock.yaml", "");
        write(
            "web/packages/a/package.json",
            r#"{"devDependencies": {"vite": "7"}}"#,
        );
        write("web/packages/b/package.json", r#"{"dependencies": {}}"#);
        assert_eq!(
            run("typescript", "web/packages/a/a.ts"),
            step("web", "pnpm install")
        );
        assert_eq!(run("tsx", "web/packages/b/b.tsx"), None, "it needs none");
        write("web/node_modules/vite/package.json", "{}");
        assert_eq!(run("typescript", "web/packages/a/a.ts"), None);
        write("js/package.json", r#"{"dependencies": {"a": "1"}}"#);
        assert_eq!(run("javascript", "js/src/a.js"), step("js", "npm install"));

        write("py/requirements-dev.txt", "");
        assert_eq!(run("python", "py/a.py"), Some(None));
        write("py/uv.lock", "");
        assert_eq!(run("python", "py/a.py"), step("py", "uv sync"));
        write("py/.venv/pyvenv.cfg", "");
        assert_eq!(run("python", "py/a.py"), None);

        write("api/src/Api.csproj", "");
        assert_eq!(run("c#", "api/src/a.cs"), step("api/src", "dotnet restore"));
        write("api/src/obj/project.assets.json", "");
        assert_eq!(run("c#", "api/src/a.cs"), None);

        write(
            "app/pubspec.yaml",
            "dependencies:\n  flutter:\n    sdk: flutter\n",
        );
        assert_eq!(
            run("dart", "app/lib/a.dart"),
            step("app", "flutter pub get")
        );
        write("app/pubspec.yaml", "name: a\n");
        assert_eq!(run("dart", "app/lib/a.dart"), step("app", "dart pub get"));

        write("php/composer.json", r#"{"require": {"php": ">=8"}}"#);
        assert_eq!(run("php", "php/a.php"), None, "it needs none");
        write(
            "php/composer.json",
            r#"{"require": {"php": ">=8", "a/b": "1"}}"#,
        );
        assert_eq!(run("php", "php/a.php"), step("php", "composer install"));

        write("c/Makefile", "");
        assert_eq!(run("c", "c/src/a.c"), Some(None));
        write("c/build/compile_commands.json", "[]");
        assert_eq!(run("c++", "c/src/a.cpp"), None);
        for (key, file) in [("rust", "a.rs"), ("go", "a.go"), ("kotlin", "a.kt")] {
            assert_eq!(run(key, file), None);
        }
    }

    #[test]
    fn settings_that_hefest_got_are_handed_to_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(
            root,
            &[
                "w/CMakeLists.txt",
                "w/src/CMakeLists.txt",
                "w/src/a.c",
                "w/App.xcodeproj/project.pbxproj",
                "w/App/a.swift",
            ],
        );
        let made = root.join("state/made");
        let config = LspConfig::default();
        let on_path = |p: &str| Some(PathBuf::from("/bin").join(p));
        let see = |config: &LspConfig, key: &str, file: &str, trusted: bool| {
            let root = root.join("w");
            let folder = Folder {
                made: Some(&made),
                ..open(&root, trusted)
            };
            let file = root.join(file);
            super::plan(config, &Plugins::default(), key, &file, &on_path, folder)
        };
        for (key, file) in [("c", "src/a.c"), ("swift", "App/a.swift")] {
            let before = see(&config, key, file, true);
            let making = before.making.unwrap();
            assert!(before.unready.is_some() && making.settings().starts_with(&made));
            std::fs::create_dir_all(making.settings().parent().unwrap()).unwrap();
            std::fs::write(making.settings(), "[]").unwrap();
            let after = see(&config, key, file, true);
            assert!(after.unready.is_none(), "{key}");
            assert_eq!(
                after.making.as_ref(),
                Some(&making),
                "it is kept up to date"
            );
            let args = &after.servers[0].args;
            let last = Path::new(
                args.last()
                    .unwrap()
                    .trim_start_matches("--compile-commands-dir="),
            );
            let there = root.join("w").join(last).join("compile_commands.json");
            assert!(there.is_file(), "{key}: {args:?}");
            assert_ne!(after.servers[0].id, before.servers[0].id);
            // Its tools run code of the project.
            assert_eq!(see(&config, key, file, false).making, None);
            let off = LspConfig {
                prepare: false,
                ..config.clone()
            };
            let off = see(&off, key, file, true);
            assert!(off.making.is_none() && off.unready.is_some());
        }
    }
}
