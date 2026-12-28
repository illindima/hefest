//! Language servers: which program checks which language.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LspConfig {
    /// Start language servers for open files (errors and warnings in the editor).
    pub enabled: bool,
    /// Show each problem's message at the end of its line.
    pub inline_messages: bool,
    /// Get build settings from Xcode, CMake and Meson when a project has none for its
    /// server, and keep them in Hefest's own folder. Only in folders the user trusts.
    pub prepare: bool,
    /// Hide the errors a server reports only because the project is not set up yet.
    pub hide_false_errors: bool,
    /// Per language (lowercase name, as in the status bar): the server to run instead of
    /// the built-in choice. An empty `command` turns checking off for that language.
    /// `angular`, `eslint`, `prettier` and `ruff` name the tools that come on top.
    pub servers: BTreeMap<String, ServerConfig>,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            inline_messages: true,
            prepare: true,
            hide_false_errors: true,
            servers: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub command: String,
    pub args: Vec<String>,
}

/// The key of a language name: `Rust` → `rust`, `C++` → `c++`.
pub fn language_key(name: &str) -> String {
    name.to_lowercase()
}

/// The LSP `languageId` for a language key.
pub fn language_id(key: &str) -> &str {
    match key {
        "tsx" => "typescriptreact",
        "c++" => "cpp",
        "c#" => "csharp",
        "shell" => "shellscript",
        "protocol buffers" => "proto",
        "makefile" => "makefile",
        other => other,
    }
}

impl LspConfig {
    /// Whether a language or tool was given an empty command.
    pub fn off(&self, name: &str) -> bool {
        let named = self.servers.get(name);
        !self.enabled || named.is_some_and(|s| s.command.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_can_be_turned_off() {
        let mut c = LspConfig::default();
        c.servers.insert("rust".into(), ServerConfig::default());
        assert!(c.off("rust"), "an empty command turns it off");
        assert!(!c.off("go"));
        c.enabled = false;
        assert!(c.off("go"));
        assert_eq!(language_id(&language_key("TSX")), "typescriptreact");
        assert_eq!(language_id("rust"), "rust");
    }
}
