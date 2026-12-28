//! What a plugin knows about projects: how to find them, what kind each is, and the commands
//! that run, test and build them.
//!
//! Commands are typed into a shell, and a folder's names may come from anyone: a name a shell
//! could take for more than a name is left out.

use std::collections::BTreeMap;

use regex::{Regex, RegexBuilder};
use serde::Deserialize;

use crate::model::task::{Task, TestAt, What};

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Projects {
    /// Each file with such a name is a project: `*.csproj`, `Cargo.toml`.
    pub files: Vec<String>,
    /// A file with settings for the projects below it; the nearest one counts.
    pub around: String,
    /// How a comment in these files begins and ends. Comments are not read.
    pub comments: Option<(String, String)>,
    /// What to find out about each project. The first rule that fits says yes, or no with
    /// `is: false`; without one it is no.
    pub flags: BTreeMap<String, Vec<Rule>>,
    /// How to find the test at the cursor.
    pub tests: Option<TestQuery>,
    pub tasks: Vec<TaskSpec>,
}

/// All that is given has to fit. Patterns are regular expressions, upper or lower case.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// In the project's file.
    pub own: Option<String>,
    /// In the file around it.
    pub around: Option<String>,
    /// In the project's name.
    pub name: Option<String>,
    /// In a file of the opened folder itself: its name, and what it has.
    pub file: Option<String>,
    pub has: Option<String>,
    pub is: Option<bool>,
}

/// A tree-sitter query. `@test`, `@class` and `@space` are the test, what groups tests and
/// what that is in, each with its `.name`; `@file.name` is a space for the whole file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct TestQuery {
    pub language: String,
    pub query: String,
    /// Between spaces and classes, and between a class and one inside it.
    pub between: String,
    pub nested: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TaskSpec {
    #[serde(rename = "do")]
    pub what: What,
    #[serde(rename = "for", default)]
    pub each: Each,
    /// For a workspace or a file: what it is called.
    #[serde(default)]
    pub files: Vec<String>,
    /// Flags the project has, and has not.
    #[serde(default)]
    pub when: Vec<String>,
    #[serde(default)]
    pub unless: Vec<String>,
    /// Only with more than one such project.
    #[serde(default)]
    pub several: bool,
    /// With one of these, the ones after it are not offered.
    #[serde(default)]
    pub enough: bool,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    pub command: String,
}

/// What there is one of a task for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Each {
    #[default]
    Project,
    /// The test at the cursor.
    Test,
    /// The class it is in.
    Class,
    /// The file that holds the projects together, around the one in front.
    Workspace,
    /// The file in front, when it is in no project.
    File,
}

/// A rule ready to use: its patterns for the project's file, the one around it and the name,
/// whether the folder has what it asks for, and what it says.
type Ready = ([Option<Regex>; 3], bool, bool);

struct Project {
    path: String,
    flags: Vec<String>,
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(f, _)| f)
}

fn file(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn stem(path: &str) -> &str {
    let file = file(path);
    file.rsplit_once('.').map_or(file, |(n, _)| n)
}

/// Whether a file is called that, where `*` is anything.
pub fn named(path: &str, patterns: &[String]) -> bool {
    let name = file(path).to_lowercase();
    patterns.iter().any(|p| {
        let p = p.to_lowercase();
        match p.split_once('*') {
            Some((start, end)) => {
                name.len() >= start.len() + end.len()
                    && name.starts_with(start)
                    && name.ends_with(end)
            }
            None => name == p,
        }
    })
}

/// Whether `folder` is `path`'s or one around it.
fn holds(folder: &str, path: &str) -> bool {
    folder.is_empty()
        || path
            .strip_prefix(folder)
            .is_some_and(|r| r.starts_with('/'))
}

fn pattern(text: &str) -> Result<Regex, String> {
    RegexBuilder::new(text)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("projects: {e}"))
}

/// Without its comments.
fn plain(text: &str, comments: Option<&(String, String)>) -> String {
    let Some((open, close)) = comments.filter(|c| !c.0.is_empty() && !c.1.is_empty()) else {
        return text.to_string();
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(open.as_str()) {
        out.push_str(before);
        rest = after.split_once(close.as_str()).map_or("", |(_, r)| r);
    }
    out.push_str(rest);
    out
}

/// Whether a shell of any kind takes it for text, also in double quotes. PowerShell ends
/// those with a curly quote, too.
fn harmless(value: &str) -> bool {
    let quote = |c| ('\u{2018}'..='\u{201f}').contains(&c);
    !value
        .chars()
        .any(|c| c.is_control() || quote(c) || "\"\\$`!%".contains(c))
}

/// Puts values in for `{name}`. In a command they are quoted where needed, and one that a
/// shell could run makes it nothing.
fn fill(text: &str, values: &[(&str, &str)], shell: bool) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        let value = after[1..].split_once('}').and_then(|(name, r)| {
            let value = values.iter().find(|v| v.0 == name)?;
            Some((value.1, r))
        });
        let Some((value, next)) = value else {
            out.push('{');
            rest = &after[1..];
            continue;
        };
        rest = next;
        if !shell {
            out.push_str(value);
            continue;
        }
        if !harmless(value) {
            return None;
        }
        let quoted = out.matches('"').count() % 2 == 1;
        // At the start of a word it would be an option, in quotes too.
        if value.starts_with('-') && (!quoted || out.ends_with(" \"") || out == "\"") {
            return None;
        }
        let word = |c: char| c.is_alphanumeric() || "/._-+".contains(c);
        if quoted || value.chars().all(word) {
            out.push_str(value);
        } else {
            out.push_str(&format!("\"{value}\""));
        }
    }
    out.push_str(rest);
    Some(out)
}

impl Projects {
    /// Whether its patterns can be used.
    pub(super) fn check(&self) -> Result<(), String> {
        for rule in self.flags.values().flatten() {
            let all = [&rule.own, &rule.around, &rule.name, &rule.has];
            for text in all.into_iter().flatten() {
                pattern(text)?;
            }
        }
        for t in &self.tasks {
            if t.command.contains(['\n', '\r']) {
                return Err("projects: a command is one line".into());
            }
            for flag in t.when.iter().chain(&t.unless) {
                if !self.flags.contains_key(flag) {
                    return Err(format!("projects: no flag {flag}"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn commands(&self) -> impl Iterator<Item = String> {
        self.tasks.iter().map(|t| t.command.clone())
    }

    pub fn is_one(&self, path: &str) -> bool {
        named(path, &self.files)
    }

    fn find(&self, files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Vec<Project> {
        let text = |path: &str| Some(plain(&read(path)?, self.comments.as_ref()));
        let shared: Vec<(&str, String)> = files
            .iter()
            .filter(|f| !self.around.is_empty() && file(f).eq_ignore_ascii_case(&self.around))
            .filter_map(|f| Some((folder(f), text(f)?)))
            .collect();
        let compile = |p: &Option<String>| p.as_deref().and_then(|p| pattern(p).ok());
        let rules: Vec<(&String, Vec<Ready>)> = self
            .flags
            .iter()
            .map(|(name, rules)| {
                let ready = rules.iter().map(|r| {
                    // The same answer for every project.
                    let there = r.file.as_ref().is_none_or(|name| {
                        let has = compile(&r.has);
                        files.iter().any(|f| f.eq_ignore_ascii_case(name))
                            && has.is_none_or(|h| read(name).is_some_and(|t| h.is_match(&t)))
                    });
                    let patterns = [compile(&r.own), compile(&r.around), compile(&r.name)];
                    (patterns, there, r.is.unwrap_or(true))
                });
                (name, ready.collect())
            })
            .collect();
        let projects = files.iter().filter(|f| self.is_one(f));
        projects
            .filter_map(|path| {
                let own = text(path)?;
                let around = shared.iter().filter(|(dir, _)| holds(dir, path));
                let around = around.max_by_key(|(dir, _)| dir.len());
                let around = around.map_or("", |(_, t)| t.as_str());
                let texts = [own.as_str(), around, stem(path)];
                let has = |(_, rules): &&(&String, Vec<Ready>)| {
                    let first = rules.iter().find(|(patterns, there, _)| {
                        let mut all = patterns.iter().zip(texts);
                        *there && all.all(|(p, t)| p.as_ref().is_none_or(|p| p.is_match(t)))
                    });
                    first.is_some_and(|r| r.2)
                };
                Some(Project {
                    path: path.clone(),
                    flags: rules.iter().filter(has).map(|r| r.0.clone()).collect(),
                })
            })
            .collect()
    }

    /// What there is to do here, and how near the closest of these projects is.
    pub(super) fn tasks(
        &self,
        what: What,
        files: &[String],
        read: &dyn Fn(&str) -> Option<String>,
        here: Option<&str>,
        at: &dyn Fn(&TestQuery) -> Option<TestAt>,
    ) -> (usize, Vec<Task>) {
        let near = |path: &str| {
            let dir = folder(path);
            here.filter(|h| holds(dir, h)).map_or(0, |_| dir.len() + 1)
        };
        let mut projects = self.find(files, read);
        projects.sort_by_key(|p| std::cmp::Reverse(near(&p.path)));
        let nearest = projects.first().map_or(0, |p| near(&p.path));
        let specs: Vec<&TaskSpec> = self.tasks.iter().filter(|t| t.what == what).collect();
        let test = self.tests.as_ref().filter(|_| what == What::Test);
        let test = test.and_then(at);
        let mut out = Vec::new();
        for spec in specs {
            let fits = |p: &&Project| {
                spec.when.iter().all(|f| p.flags.contains(f))
                    && !spec.unless.iter().any(|f| p.flags.contains(f))
            };
            let fitting: Vec<&Project> = projects.iter().filter(fits).collect();
            if spec.several && fitting.len() < 2 {
                continue;
            }
            let paths: Vec<&str> = match spec.each {
                Each::Project => fitting.iter().map(|p| p.path.as_str()).collect(),
                Each::Test | Each::Class => {
                    let own = fitting.first().filter(|p| near(&p.path) > 0);
                    own.iter().map(|p| p.path.as_str()).collect()
                }
                Each::Workspace if fitting.is_empty() => Vec::new(),
                Each::Workspace => {
                    let mut all: Vec<&str> = files
                        .iter()
                        .filter(|f| named(f, &spec.files))
                        .map(String::as_str)
                        .collect();
                    all.sort_by_key(|s| (s.matches('/').count(), *s));
                    let around = all.iter().rev().find(|s| near(s) > 0);
                    around.or(all.first()).copied().into_iter().collect()
                }
                Each::File => {
                    let alone = here.filter(|h| {
                        named(h, &spec.files) && !projects.iter().any(|p| near(&p.path) > 0)
                    });
                    alone.into_iter().collect()
                }
            };
            let before = out.len();
            for path in paths {
                let mut values = vec![
                    ("path", path),
                    ("name", stem(path)),
                    (
                        "folder",
                        if folder(path).is_empty() {
                            "."
                        } else {
                            folder(path)
                        },
                    ),
                ];
                if matches!(spec.each, Each::Test | Each::Class) {
                    let Some(at) = &test else { continue };
                    // A test on its own has no class to name.
                    let named = ["{class}", "{short}"]
                        .iter()
                        .any(|n| spec.command.contains(n));
                    if at.short.is_empty() && (named || spec.each == Each::Class) {
                        continue;
                    }
                    values.extend([("class", at.class.as_str()), ("short", at.short.as_str())]);
                    match (&at.test, spec.each) {
                        (Some(t), _) => values.push(("test", t.as_str())),
                        (None, Each::Test) => continue,
                        (None, _) => {}
                    }
                }
                let Some(command) = fill(&spec.command, &values, true) else {
                    continue;
                };
                out.push(Task {
                    what: Some(what),
                    slot: match what {
                        What::Run => command.clone(),
                        What::Test => "test".into(),
                        What::Build => "build".into(),
                    },
                    title: fill(&spec.title, &values, false).unwrap_or_default(),
                    detail: fill(&spec.detail, &values, false).unwrap_or_default(),
                    command,
                    folder: None,
                });
            }
            if spec.enough && out.len() > before {
                break;
            }
        }
        (nearest, out)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::model::files::Places;
    use crate::plugin::{Plugin, Plugins, PluginsConfig};
    use std::path::Path;

    /// A folder, with the plugins that come with Hefest.
    struct Folder<'a>(&'a [(&'a str, &'a str)]);

    impl Folder<'_> {
        fn tasks(&self, what: What, here: Option<&str>, last: Option<&str>) -> Vec<Task> {
            self.with(&Plugins::default(), what, here, None, last)
        }

        fn tests(&self, here: &str, at: &TestAt) -> Vec<Task> {
            self.with(&Plugins::default(), What::Test, Some(here), Some(at), None)
        }

        fn with(
            &self,
            plugins: &Plugins,
            what: What,
            here: Option<&str>,
            at: Option<&TestAt>,
            last: Option<&str>,
        ) -> Vec<Task> {
            let names: Vec<String> = self.0.iter().map(|f| f.0.to_string()).collect();
            let read = |path: &str| {
                let found = self.0.iter().find(|f| f.0 == path)?;
                Some(found.1.to_string())
            };
            plugins.tasks(what, &names, &read, here, &|_| at.cloned(), last)
        }
    }

    fn at(class: &str, short: &str, test: Option<&str>) -> TestAt {
        TestAt {
            class: class.into(),
            short: short.into(),
            test: test.map(Into::into),
        }
    }

    const TESTS: &str = r#"<Project Sdk="Microsoft.NET.Sdk"><PackageReference Include="Microsoft.NET.Test.Sdk" /></Project>"#;
    const EXE: &str =
        "\u{feff}<Project Sdk=\"Microsoft.NET.Sdk\"><OutputType>Exe</OutputType></Project>";

    fn titles(tasks: &[Task]) -> Vec<&str> {
        tasks.iter().map(|t| t.title.as_str()).collect()
    }

    #[test]
    fn programs_and_tests_are_told_apart() {
        let d = Folder(&[
            (
                "Api/Api.csproj",
                r#"<Project Sdk="Microsoft.NET.Sdk.Web" />"#,
            ),
            ("Api.Tests/Api.Tests.csproj", TESTS),
            (
                "Core/Core.csproj",
                "<!-- <OutputType>Exe</OutputType> --><Project />",
            ),
            ("Net.slnx", ""),
            ("play ground/play.csproj", EXE),
        ]);
        let runs = d.tasks(What::Run, Some("play ground/a/Program.cs"), None);
        assert_eq!(titles(&runs), ["Run play", "Run Api"]);
        assert_eq!(
            runs[0].command,
            "dotnet run --project \"play ground/play.csproj\""
        );
        // The one started last comes first.
        let runs = d.tasks(
            What::Run,
            Some("play ground/Program.cs"),
            Some(&runs[1].slot),
        );
        assert_eq!(titles(&runs), ["Run Api", "Run play"]);

        let one = at("Api.Tests.UsersTests", "UsersTests", Some("Finds_one"));
        let tests = d.tests("Api.Tests/UsersTests.cs", &one);
        assert_eq!(
            titles(&tests),
            ["Test Finds_one", "Test UsersTests", "Test Api.Tests"]
        );
        assert_eq!(
            tests[0].command,
            "dotnet test Api.Tests/Api.Tests.csproj --filter \"FullyQualifiedName~Api.Tests.UsersTests.Finds_one\""
        );
        assert!(tests[1].command.ends_with("~Api.Tests.UsersTests.\""));
        // A test elsewhere is no test of this project.
        assert_eq!(titles(&d.tests("Api/X.cs", &one)), ["Test Api.Tests"]);
        let builds = d.tasks(What::Build, None, None);
        assert_eq!(titles(&builds), ["Build Net"]);
        assert_eq!(builds[0].command, "dotnet build Net.slnx");
    }

    #[test]
    fn shared_settings_and_the_newer_test_runner_count() {
        let props = "<Project><OutputType>Exe</OutputType><PackageReference Include=\"xunit.v3\" /></Project>";
        let d = Folder(&[
            ("src/App/App.csproj", "<Project />"),
            (
                "src/App.Tests/App.Tests.csproj",
                r#"<PackageReference Include="xunit.v3" />"#,
            ),
            ("src/Web.Tests/Web.Tests.fsproj", "<Project />"),
            ("src/Lib/Lib.csproj", "<OutputType>Library</OutputType>"),
            ("Directory.Build.props", props),
            (
                "global.json",
                r#"{"test": {"runner": "Microsoft.Testing.Platform"}}"#,
            ),
            ("App.sln", ""),
        ]);
        assert_eq!(titles(&d.tasks(What::Run, None, None)), ["Run App"]);
        let tests = d.tests("src/App.Tests/B.cs", &at("A.B", "B", None));
        assert_eq!(
            titles(&tests),
            [
                "Test B",
                "Test App.Tests",
                "Test Web.Tests",
                "Test everything"
            ]
        );
        assert_eq!(
            tests[0].command,
            "dotnet test --project src/App.Tests/App.Tests.csproj --filter-class \"A.B\""
        );
        assert_eq!(tests[3].command, "dotnet test --solution App.sln");
        // The project's own word goes before the shared one.
        let own = Folder(&[
            ("a/a.csproj", "<IsTestProject>false</IsTestProject>"),
            ("b/b.csproj", "<OutputType>WinExe</OutputType>"),
            (
                "Directory.Build.props",
                "<OutputType>Library</OutputType><IsTestProject>true</IsTestProject>",
            ),
        ]);
        assert_eq!(titles(&own.tasks(What::Run, None, None)), ["Run b"]);
        assert!(own.tasks(What::Test, None, None).is_empty());
    }

    #[test]
    fn a_name_that_a_shell_would_run_is_left_out() {
        let d = Folder(&[
            ("$(touch x)/a.csproj", EXE),
            ("`id`.csproj", EXE),
            ("a;b&c/ok.csproj", EXE),
            ("-rf/a.csproj", EXE),
            // PowerShell takes these for quotes.
            ("a\u{201d}; calc; \u{201c}/a.csproj", EXE),
            ("a\u{201e}/a.csproj", EXE),
            ("a\u{2019}/a.csproj", EXE),
        ]);
        let runs = d.tasks(What::Run, None, None);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].command, "dotnet run --project \"a;b&c/ok.csproj\"");
        // In quotes that a command has already, too.
        let bad = at("A\" & calc", "A", None);
        let d = Folder(&[("t/t.csproj", TESTS)]);
        assert_eq!(titles(&d.tests("t/A.cs", &bad)), ["Test t"]);
        assert_eq!(
            fill("x \"{v}\"", &[("v", "a b")], true).unwrap(),
            "x \"a b\""
        );
        assert_eq!(
            fill("x {v}{w}", &[("v", "a b")], true).unwrap(),
            "x \"a b\"{w}"
        );
    }

    #[test]
    fn a_file_alone_is_a_program() {
        let d = Folder(&[("app.cs", "")]);
        assert!(!Plugins::default().has_projects(&["app.cs".to_string()]));
        let run = d.tasks(What::Run, Some("app.cs"), None);
        assert_eq!(run[0].command, "dotnet run app.cs");
    }

    #[test]
    fn another_kind_of_project_needs_only_a_plugin() {
        let yaml = r#"
name: cargo
projects:
  - files: [Cargo.toml]
    flags:
      crate: [{own: '^\s*\[package\]'}]
    tasks:
      - {do: run, when: [crate], title: "Run {folder}", command: "cargo run --manifest-path {path}"}
      - {do: test, for: test, when: [crate], title: "Test {test}", command: "cargo test {test}"}
      - {do: test, for: test, when: [crate], title: "In {class}", command: "cargo test {class}::{test}"}
      - {do: test, for: class, when: [crate], title: "All of {class}", command: "cargo test"}
    tests: {language: rust}
"#;
        // `^` is the start of the file: `(?m)` makes it that of a line.
        let yaml = yaml.replace("'^", "'(?m)^");
        let (cargo, warnings) = Plugin::from_yaml(&yaml, &|_| None).unwrap();
        assert!(warnings.is_empty());
        let plugins = Plugins::new(vec![cargo], &PluginsConfig::default());
        let d = Folder(&[
            ("Cargo.toml", "[workspace]"),
            ("crates/a/Cargo.toml", "# it\n[package]"),
            ("net/net.csproj", EXE),
        ]);
        // A test outside any class cannot be named by one.
        let alone = d.with(
            &plugins,
            What::Test,
            Some("crates/a/x.rs"),
            Some(&at("", "", Some("t"))),
            None,
        );
        assert_eq!(titles(&alone), ["Test t"]);
        assert_eq!(alone[0].command, "cargo test t");
        let run = |here| d.with(&plugins, What::Run, Some(here), None, None);
        // The kind the file in front belongs to goes first.
        assert_eq!(titles(&run("net/a.cs")), ["Run net", "Run crates/a"]);
        assert_eq!(
            titles(&run("crates/a/src/x.rs")),
            ["Run crates/a", "Run net"]
        );
    }

    #[test]
    fn every_open_folder_offers_its_projects() {
        let places = Places::new("/w/web".into(), vec!["/w/api".into()]);
        let files = ["web/App/App.csproj", "api/Api/Api.csproj"].map(String::from);
        let read = |rel: &str| {
            let exe = "<OutputType>Exe</OutputType>".to_string();
            files.iter().any(|f| f == rel).then_some(exe)
        };
        let run = |here, last| {
            let all = Plugins::default();
            all.tasks_in(&places, What::Run, &files, &read, here, &|_| None, last)
        };
        let all = run(None, None);
        assert_eq!(titles(&all), ["Run App", "Run Api"]);
        assert_eq!(all[1].folder.as_deref(), Some(Path::new("/w/api")));
        // The one of the file in front goes first, and before it the one that was run last.
        assert_eq!(
            titles(&run(Some("api/Api/A.cs"), None)),
            ["Run Api", "Run App"]
        );
        let slot = all[0].slot.clone();
        let again = run(Some("api/Api/A.cs"), Some(&slot));
        assert_eq!(titles(&again), ["Run App", "Run Api"]);
    }
}
