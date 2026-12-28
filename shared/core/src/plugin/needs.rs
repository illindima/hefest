//! What a project needs before a server can check it: installed packages, or build settings.
//! Without them the server reports errors the code does not have.

use regex::{Regex, RegexBuilder};
use serde::Deserialize;

use super::one_or_many;

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Need {
    /// What such a project has, in the file's folder or the nearest one above it. `*` is
    /// anything: `*.xcodeproj`.
    #[serde(deserialize_with = "one_or_many")]
    pub files: Vec<String>,
    /// Only if one of these files has this (a regular expression).
    pub holds: Option<String>,
    /// One of these beside it says that it is set up. In the same folder, this counts more.
    #[serde(deserialize_with = "one_or_many")]
    pub ready: Vec<String>,
    /// `ready` may also be in a folder above.
    pub above: bool,
    /// The server reads `ready` only when it starts.
    pub once: bool,
    /// Only problems with these codes are false. None: all of them are.
    #[serde(deserialize_with = "one_or_many")]
    pub codes: Vec<String>,
    /// Without a problem with one of these codes, nothing is false.
    #[serde(deserialize_with = "one_or_many")]
    pub signs: Vec<String>,
    /// How Hefest gets the settings itself. The first whose file and program are there.
    pub make: Vec<Make>,
    /// What the server is told then; `{made}` is the folder they are in, `{made:relative}` the
    /// same as seen from the opened folder.
    pub args: Vec<String>,
    /// What the user can run to set it up. The first that fits.
    pub install: Vec<Step>,
    /// Why there are no errors to see.
    pub missing: String,
}

/// A way to get build settings (`compile_commands.json`) without changing the project.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Make {
    /// The project's file. `*` is anything.
    pub file: String,
    /// `{folder}` in `args` is the outermost folder with that file, `{made}` where to write.
    /// `xcodebuild` without `args` is Hefest's own way with Xcode's projects.
    pub command: String,
    pub args: Vec<String>,
}

impl Make {
    pub fn xcode(&self) -> bool {
        self.command == "xcodebuild" && self.args.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Step {
    /// Only if this is there, in the project's folder or above it: that is where it runs.
    pub has: Option<String>,
    /// Only if one of the project's files has this (a regular expression).
    pub holds: Option<String>,
    pub run: String,
}

fn pattern(text: &str) -> Result<Regex, String> {
    let made = RegexBuilder::new(text).case_insensitive(true).build();
    made.map_err(|e| format!("needs: {e}"))
}

/// Whether one of the texts has it, if anything is wanted.
fn any(texts: &[String], wanted: Option<&str>) -> bool {
    let Some(wanted) = wanted else { return true };
    pattern(wanted).is_ok_and(|p| texts.iter().any(|t| p.is_match(t)))
}

impl Need {
    /// Whether one of its files, by their texts, has what it asks for.
    pub fn counts(&self, texts: &[String]) -> bool {
        any(texts, self.holds.as_deref())
    }

    pub(super) fn check(&self) -> Result<(), String> {
        if self.files.is_empty() || self.ready.is_empty() || self.missing.trim().is_empty() {
            return Err("needs: files, ready and missing are needed".into());
        }
        // They are looked for beside the project's file, not somewhere else.
        let inside = |p: &String| {
            let sound =
                |part: &str| !part.is_empty() && part != ".." && !part.contains([':', '\\']);
            p.split('/').all(sound)
        };
        let steps = self.install.iter().filter_map(|s| s.has.as_ref());
        if !self.ready.iter().chain(steps).all(inside) {
            return Err("needs: ready and has are names inside the project".into());
        }
        if self.files.iter().any(|f| f.contains(['/', '\\'])) {
            return Err("needs: files are names, not paths".into());
        }
        if self
            .make
            .iter()
            .any(|m| m.file.is_empty() || m.command.trim().is_empty())
        {
            return Err("needs: make needs a file and a command".into());
        }
        let bad = |s: &Step| s.run.trim().is_empty() || s.run.contains(['\n', '\r']);
        if self.install.iter().any(bad) {
            return Err("needs: install needs one line to run".into());
        }
        let all = self.install.iter().filter_map(|s| s.holds.as_ref());
        for p in self.holds.iter().chain(all) {
            pattern(p)?;
        }
        Ok(())
    }

    /// Every program it may start, and what it may offer to run.
    pub(super) fn commands(&self) -> Vec<String> {
        let makes = self.make.iter().map(|m| {
            let mut all = vec![m.command.as_str()];
            all.extend(m.args.iter().map(String::as_str));
            all.join(" ")
        });
        makes
            .chain(self.install.iter().map(|s| s.run.clone()))
            .collect()
    }
}

impl Step {
    /// Whether it is for a project whose files are these texts.
    pub fn fits(&self, texts: &[String]) -> bool {
        any(texts, self.holds.as_deref())
    }
}
