//! Plugins: what Hefest knows about a language or a tool, as a `plugin.yaml`. The ones that
//! come with Hefest (`languages/` beside this) and installed ones have the same format.
//! `docs/PLUGINS.md` describes it.

mod needs;
mod projects;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use serde::{Deserialize, Deserializer, Serialize};

pub use needs::{Make, Need, Step};
pub use projects::{Projects, TestQuery, named};

use crate::config::{AgentsConfig, ConfigError, CustomAgent};
use crate::model::files::Places;
use crate::model::task::{Task, TestAt, What};

/// The manifest's name in a plugin's folder.
pub const FILE: &str = "plugin.yaml";

/// Which plugins to use.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginsConfig {
    /// Names of plugins to leave out, installed or built in.
    pub off: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Plugin {
    /// Lowercase letters, digits and `-`. An installed plugin goes before a built-in one of
    /// the same name.
    pub name: String,
    pub description: String,
    pub servers: Vec<Server>,
    pub projects: Vec<Projects>,
    pub agents: BTreeMap<String, CustomAgent>,
    pub commands: Vec<PluginCommand>,
    /// The text of the files its arguments name (`{text:file}`).
    #[serde(skip)]
    pub texts: BTreeMap<String, String>,
}

/// A language server.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Server {
    /// A tool that comes on top of a language's own server, under this name in `lsp.servers`.
    /// Without one it is the language's own server, of which a file has one.
    pub id: Option<String>,
    /// For messages. Empty: the program's name.
    pub name: String,
    /// Lowercase, as the status bar names them.
    pub languages: Vec<String>,
    /// All have to hold.
    pub when: Vec<Condition>,
    /// Languages whose own server is not needed beside this one: nothing is said if it is not
    /// there.
    pub replaces: Vec<String>,
    /// The first of these there is.
    pub run: Vec<Run>,
    /// Its settings, by the section it asks for.
    pub settings: serde_yaml_ng::Value,
    /// It formats the file, before the language's own server.
    pub formats: bool,
    /// How it fixes what its linter finds: a kind of code action, or a method (with a `/`).
    pub fixer: Option<String>,
    /// For `{modules}`: packages whose `node_modules` it has to be told about.
    pub modules: Vec<String>,
    /// Said when none of `run` is there. A language's own server has a text for that.
    pub missing: String,
    /// What a project needs before this server can check it.
    pub needs: Vec<Need>,
}

/// A program that may be the server.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Run {
    pub command: String,
    pub args: Vec<String>,
    pub from: From,
    /// All have to hold.
    pub when: Vec<Condition>,
    /// None may hold.
    pub unless: Vec<Condition>,
    /// Commands that install it for the user, each a line for a shell. The first whose program
    /// is there is offered.
    #[serde(deserialize_with = "one_or_many")]
    pub install: Vec<String>,
    /// Commands that add it to the project instead, run in the folder `when` of the server found.
    /// The first that fits. `{major:package}` becomes the major version of a package it uses.
    pub add: Vec<Step>,
    /// How to get it where none of these can run.
    pub how: String,
    /// The program is there without the server, and says one of these when it starts.
    #[serde(deserialize_with = "one_or_many")]
    pub absent: Vec<String>,
    /// It reports problems only to clients that say they will ask for them.
    pub ask: bool,
    /// It only reads the project's files and never runs any of its code, so it may also start
    /// in a folder the user has not trusted (from `PATH`).
    pub untrusted: bool,
}

/// Where a program is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum From {
    #[default]
    Path,
    /// What the project installed: `node_modules/.bin` or its virtual environment.
    Project,
    /// The project's, else the one on `PATH`.
    Either,
}

/// Something in the file's folder or the nearest one above it that has it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Condition {
    /// One of these.
    #[serde(deserialize_with = "one_or_many")]
    pub has: Vec<String>,
    /// And this is not inside.
    pub without: Option<String>,
    pub near: Near,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Near {
    #[default]
    File,
    /// Around the program itself, behind any links.
    Program,
}

/// A command in the palette that runs in a terminal.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct PluginCommand {
    pub title: String,
    pub description: String,
    pub run: String,
}

impl PluginCommand {
    pub fn task(&self) -> Task {
        Task {
            what: None,
            slot: self.run.clone(),
            title: self.title.clone(),
            detail: self.description.clone(),
            command: self.run.clone(),
            folder: None,
        }
    }
}

/// Signs a terminal acts on instead of showing, or that change how others are shown.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}'
            | '\u{ffa0}' | '\u{e0000}'..='\u{e0fff}')
}

fn one_or_many<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        One(String),
        Many(Vec<String>),
    }
    Ok(match Either::deserialize(d)? {
        Either::One(s) => vec![s],
        Either::Many(all) => all,
    })
}

impl Plugin {
    /// Reads a manifest. `text` gives the text of the plugin's other files.
    pub fn from_yaml(
        yaml: &str,
        text: &dyn Fn(&str) -> Option<String>,
    ) -> Result<(Plugin, Vec<String>), ConfigError> {
        let (mut plugin, warnings) = crate::config::parse::<Plugin>(yaml, FILE)?;
        let fail = |m: String| Err(ConfigError::new(m));
        let ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if plugin.name.is_empty()
            || plugin.name.len() > 40
            || plugin.name.starts_with('-')
            || !plugin.name.chars().all(ok)
        {
            return fail("name: lowercase letters, digits and - are needed".into());
        }
        for s in &plugin.servers {
            if s.languages.is_empty() || s.run.iter().any(|r| r.command.trim().is_empty()) {
                return fail("servers: each needs languages, and a command to run".into());
            }
            for arg in s.run.iter().flat_map(|r| &r.args) {
                let name = arg.strip_prefix("{text:").and_then(|a| a.strip_suffix('}'));
                let Some(name) = name else { continue };
                let Some(found) = text(name) else {
                    return fail(format!("no file {name} in the plugin"));
                };
                plugin.texts.insert(name.to_string(), found);
            }
        }
        for r in plugin.servers.iter().flat_map(|s| &s.run) {
            let mut lines = r.install.iter().chain(r.add.iter().map(|s| &s.run));
            if lines.any(|l| l.trim().is_empty() || l.contains(['\n', '\r'])) {
                return fail("servers: install and add need one line to run".into());
            }
        }
        for n in plugin.servers.iter().flat_map(|s| &s.needs) {
            n.check().map_err(ConfigError::new)?;
        }
        for c in &plugin.commands {
            // A line for a shell, and one only.
            if c.title.trim().is_empty() || c.run.trim().is_empty() || c.run.contains(['\n', '\r'])
            {
                return fail("commands: each needs a title, and one line to run".into());
            }
        }
        for p in &plugin.projects {
            p.check().map_err(ConfigError::new)?;
        }
        // They are read before the plugin is installed: nothing may hide a part of them.
        let titles = plugin.commands.iter().map(|c| c.title.clone());
        let shown = plugin.runs().into_iter().chain(titles);
        if let Some(bad) = shown.into_iter().find(|t| t.contains(hidden)) {
            return fail(format!("signs that cannot be seen in {bad:?}"));
        }
        Ok((plugin, warnings))
    }

    /// Every program it may start and command it may type, to read before installing it.
    pub fn runs(&self) -> Vec<String> {
        let line = |command: &str, args: &[String]| {
            let mut all = vec![command];
            all.extend(args.iter().map(String::as_str));
            all.join(" ")
        };
        let server = |r: &Run| {
            let mut out = line(&r.command, &r.args);
            if r.from != From::Path {
                out.push_str("  (the project's own, if it has one)");
            }
            if r.untrusted {
                out.push_str("  (also in folders you do not trust)");
            }
            out
        };
        let servers = self.servers.iter().flat_map(|s| &s.run);
        let mut out: Vec<String> = servers.map(server).collect();
        for r in self.servers.iter().flat_map(|s| &s.run) {
            out.extend(r.install.iter().cloned());
            out.extend(r.add.iter().map(|s| s.run.clone()));
        }
        let needs = self.servers.iter().flat_map(|s| &s.needs);
        out.extend(needs.flat_map(Need::commands));
        out.extend(self.agents.values().map(|a| line(&a.command, &a.args)));
        out.extend(self.commands.iter().map(|c| c.run.clone()));
        out.extend(self.projects.iter().flat_map(Projects::commands));
        let mut seen = BTreeSet::new();
        out.retain(|r| seen.insert(r.clone()));
        out
    }

    /// What it tells its servers, which may name programs for them to run.
    pub fn settings(&self) -> Vec<String> {
        let all = self.servers.iter().filter(|s| !s.settings.is_null());
        all.filter_map(|s| serde_yaml_ng::to_string(&s.settings).ok())
            .collect()
    }

    /// What it is for, in a few words.
    pub fn offers(&self) -> String {
        let languages = self.servers.iter().flat_map(|s| &s.languages);
        let languages: BTreeSet<&str> = languages.map(String::as_str).collect();
        let mut out = Vec::new();
        if !languages.is_empty() {
            let all: Vec<&str> = languages.into_iter().collect();
            out.push(format!("language server ({})", all.join(", ")));
        }
        if !self.projects.is_empty() {
            out.push("run and test".into());
        }
        if !self.agents.is_empty() {
            let all: Vec<&str> = self.agents.keys().map(String::as_str).collect();
            out.push(format!("agents ({})", all.join(", ")));
        }
        if !self.commands.is_empty() {
            out.push("commands".into());
        }
        out.join(", ")
    }
}

macro_rules! built_in {
    ($($name:literal $([$($file:literal),*])?),* $(,)?) => {
        /// The plugins that come with Hefest. A file's servers start in this order.
        const BUILT_IN: &[(&str, &[(&str, &str)])] = &[
            $((
                include_str!(concat!("../../languages/", $name, "/plugin.yaml")),
                &[$($((
                    $file,
                    include_str!(concat!("../../languages/", $name, "/", $file)),
                )),*)?],
            )),*
        ];
    };
}

built_in!(
    "rust",
    "typescript",
    "angular",
    "eslint-prettier"["server.js"],
    "python",
    "dotnet",
    "go",
    "clang",
    "ruby",
    "php",
    "lua",
    "shell",
    "zig",
    "dart",
    "haskell",
    "swift",
    "kotlin",
    "elixir",
    "nix",
    "terraform",
    "web",
    "yaml",
);

/// Read when first needed: a start without a project in it does not wait for them.
static READ: LazyLock<Vec<Plugin>> = LazyLock::new(|| {
    let read = |(yaml, files): &(&str, &[(&str, &str)])| {
        let text = |name: &str| {
            let file = files.iter().find(|f| f.0 == name)?;
            Some(file.1.to_string())
        };
        // A test reads each of them.
        Plugin::from_yaml(yaml, &text).ok().map(|p| p.0)
    };
    BUILT_IN.iter().filter_map(read).collect()
});

/// The plugins in use.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plugins {
    installed: Vec<Plugin>,
    off: Vec<String>,
}

impl Plugins {
    pub fn new(installed: Vec<Plugin>, config: &PluginsConfig) -> Self {
        Self {
            installed,
            off: config.off.clone(),
        }
    }

    /// The ones that come with Hefest, whether in use or not.
    pub fn built_in() -> &'static [Plugin] {
        &READ
    }

    fn installed(&self) -> impl Iterator<Item = &Plugin> {
        self.installed
            .iter()
            .filter(|p| !self.off.contains(&p.name))
    }

    /// Those in use, installed ones first.
    pub fn iter(&self) -> impl Iterator<Item = &Plugin> {
        let own = |p: &&Plugin| {
            !self.off.contains(&p.name) && !self.installed.iter().any(|i| i.name == p.name)
        };
        self.installed().chain(READ.iter().filter(own))
    }

    /// The servers for a language, with the plugin each is from.
    pub fn servers(&self, language: &str) -> impl Iterator<Item = (&Plugin, &Server)> {
        let all = self
            .iter()
            .flat_map(|p| p.servers.iter().map(move |s| (p, s)));
        all.filter(move |(_, s)| s.languages.iter().any(|l| l == language))
    }

    /// Commands for the palette. Only installed plugins have any.
    pub fn commands(&self) -> impl Iterator<Item = &PluginCommand> {
        self.installed().flat_map(|p| &p.commands)
    }

    /// Adds the plugins' agents to the configured ones, which go first.
    pub fn add_agents(&self, config: &mut AgentsConfig) {
        for (name, agent) in self.installed().flat_map(|p| &p.agents) {
            let known = config.custom.entry(name.clone());
            known.or_insert_with(|| agent.clone());
        }
    }

    /// Whether these files (from the folder) have a project to run or test.
    pub fn has_projects(&self, files: &[String]) -> bool {
        let mut all = self.iter().flat_map(|p| &p.projects);
        all.any(|p| files.iter().any(|f| p.is_one(f)))
    }

    /// The same in several folders, each on its own. The one of the file in front goes first.
    #[allow(clippy::too_many_arguments)]
    pub fn tasks_in(
        &self,
        places: &Places,
        what: What,
        files: &[String],
        read: &dyn Fn(&str) -> Option<String>,
        here: Option<&str>,
        at: &dyn Fn(&TestQuery) -> Option<TestAt>,
        last: Option<&str>,
    ) -> Vec<Task> {
        if !places.many() {
            return self.tasks(what, files, read, here, at, last);
        }
        let here = here.and_then(|h| places.split(h));
        let mut out = Vec::new();
        for place in places.all() {
            let inner = |f: &String| {
                let (of, rest) = places.split(f)?;
                (of == place).then(|| rest.to_string())
            };
            let files: Vec<String> = files.iter().filter_map(inner).collect();
            let read = |rel: &str| read(&places.join(place, rel));
            let here = here.filter(|(of, _)| *of == place).map(|h| h.1);
            let at = |q: &TestQuery| here.and_then(|_| at(q));
            let found = self.tasks(what, &files, &read, here, &at, None);
            let found = found.into_iter().map(|mut t| {
                t.slot = format!("{}: {}", place.name, t.slot);
                t.detail = match t.detail.is_empty() {
                    true => place.name.clone(),
                    false => format!("{}: {}", place.name, t.detail),
                };
                t.folder = Some(place.path.clone());
                t
            });
            match here.is_some() {
                true => drop(out.splice(0..0, found)),
                false => out.extend(found),
            }
        }
        if what == What::Run {
            out.sort_by_key(|t| Some(t.slot.as_str()) != last);
        }
        out
    }

    /// What can be run, tested or built. `here` is the file in front, `read` gives a file's
    /// text, `at` finds the test at the cursor, and `last` is the slot that ran last.
    pub fn tasks(
        &self,
        what: What,
        files: &[String],
        read: &dyn Fn(&str) -> Option<String>,
        here: Option<&str>,
        at: &dyn Fn(&TestQuery) -> Option<TestAt>,
        last: Option<&str>,
    ) -> Vec<Task> {
        let all = self.iter().flat_map(|p| &p.projects);
        let mut found: Vec<(usize, Vec<Task>)> =
            all.map(|p| p.tasks(what, files, read, here, at)).collect();
        // The kind of project the file in front belongs to goes first.
        found.sort_by_key(|(near, _)| std::cmp::Reverse(*near));
        let mut out: Vec<Task> = found.into_iter().flat_map(|(_, tasks)| tasks).collect();
        if what == What::Run {
            // Stable: the others keep their order.
            out.sort_by_key(|t| Some(t.slot.as_str()) != last);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn every_built_in_plugin_is_read_without_complaint() {
        for (yaml, files) in BUILT_IN {
            let text = |name: &str| {
                let file = files.iter().find(|f| f.0 == name)?;
                Some(file.1.to_string())
            };
            let (plugin, warnings) = Plugin::from_yaml(yaml, &text).unwrap();
            assert!(warnings.is_empty(), "{}: {warnings:?}", plugin.name);
            assert!(!plugin.description.is_empty(), "{}", plugin.name);
        }
        assert_eq!(Plugins::built_in().len(), BUILT_IN.len());
        // Each has a folder of its name, and each folder is built in.
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/languages");
        let folders = std::fs::read_dir(dir).unwrap().flatten();
        let mut folders: Vec<_> = folders
            .filter(|f| f.path().is_dir())
            .map(|f| f.file_name().into_string().unwrap())
            .collect();
        let mut names: Vec<_> = READ.iter().map(|p| p.name.clone()).collect();
        folders.sort();
        names.sort();
        assert_eq!(names, folders);
    }

    #[test]
    fn an_installed_plugin_goes_before_a_built_in_one_and_either_can_be_off() {
        let yaml = "name: go\nservers:\n  - languages: [go]\n    run: [{command: mine}]\n";
        let (mine, _) = Plugin::from_yaml(yaml, &none).unwrap();
        let first = |p: &Plugins| {
            let found = p.servers("go").next();
            found.map(|(_, s)| s.run[0].command.clone())
        };
        let off = |names: &[&str]| PluginsConfig {
            off: names.iter().map(|n| (*n).to_string()).collect(),
        };
        assert_eq!(first(&Plugins::default()).as_deref(), Some("gopls"));
        let with = Plugins::new(vec![mine.clone()], &off(&[]));
        assert_eq!(first(&with).as_deref(), Some("mine"));
        assert_eq!(with.servers("go").count(), 1);
        assert_eq!(first(&Plugins::new(vec![mine], &off(&["go"]))), None);
    }

    #[test]
    fn agents_and_commands_are_added_and_bad_manifests_refused() {
        let yaml = "name: more\nagents:\n  aider: {command: aider, args: [--dark]}\ncommands:\n  - {title: 'Pods', run: k9s}\n";
        let (more, _) = Plugin::from_yaml(yaml, &none).unwrap();
        assert_eq!(more.runs(), ["aider --dark", "k9s"]);
        assert_eq!(more.offers(), "agents (aider), commands");
        let all = Plugins::new(vec![more], &PluginsConfig::default());
        assert_eq!(all.commands().next().unwrap().task().command, "k9s");
        let mut agents = AgentsConfig::default();
        all.add_agents(&mut agents);
        assert_eq!(agents.custom["aider"].command, "aider");
        // What the user wrote stays.
        agents.custom.get_mut("aider").unwrap().command = "own".into();
        all.add_agents(&mut agents);
        assert_eq!(agents.custom["aider"].command, "own");

        for bad in [
            "description: no name",
            "name: ../up",
            "name: a\nservers: [{languages: [go]}, {run: [{command: x}]}]",
            "name: a\nservers: [{languages: [go], run: [{command: x, args: ['{text:no.js}']}]}]",
            "name: a\ncommands: [{title: T, run: \"a\\nb\"}]",
            "name: a\ncommands: [{title: T, run: \"a\\e[2Kb\"}]",
            "name: a\nservers: [{languages: [go], needs: [{ready: [x], missing: m}]}]",
            "name: a\nservers: [{languages: [go], needs: [{files: [x], holds: '(', ready: [x], missing: m}]}]",
            "name: a\nservers: [{languages: [go], needs: [{files: [x], ready: [../x], missing: m}]}]",
            "name: a\nservers: [{languages: [go], needs: [{files: [x], ready: [x], missing: m, install: [{run: \"a\\nb\"}]}]}]",
            "name: a\nservers: [{languages: [go], run: [{command: x, install: \"a\\nb\"}]}]",
            "name: a\nservers: [{languages: [go], run: [{command: x, install: [a, \"b\\u202e\"]}]}]",
            "name: a\nprojects: [{files: ['*.x'], flags: {f: [{own: '('}]}}]",
        ] {
            assert!(Plugin::from_yaml(bad, &none).is_err(), "{bad}");
        }
        let (_, warnings) = Plugin::from_yaml("name: a\nserver: []", &none).unwrap();
        assert_eq!(warnings.len(), 1);
    }
}
