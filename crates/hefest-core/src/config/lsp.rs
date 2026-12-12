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
    /// Per language (lowercase name, as in the status bar): the server to run instead of
    /// the built-in choice. An empty `command` turns checking off for that language.
    pub servers: BTreeMap<String, ServerConfig>,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            inline_messages: true,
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

/// A server to try for a language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSpec {
    pub command: String,
    pub args: Vec<String>,
    /// How to install it, for the hint when none is found.
    pub install: &'static str,
}

/// A built-in server: (command, args, how to install it).
type Builtin = (&'static str, &'static [&'static str], &'static str);

/// Built-in servers per language key, the most common first.
const BUILTIN: &[(&str, &[Builtin])] = &[
    (
        "rust",
        &[("rust-analyzer", &[], "rustup component add rust-analyzer")],
    ),
    (
        "typescript",
        &[(
            "typescript-language-server",
            &["--stdio"],
            "npm i -g typescript typescript-language-server",
        )],
    ),
    (
        "tsx",
        &[(
            "typescript-language-server",
            &["--stdio"],
            "npm i -g typescript typescript-language-server",
        )],
    ),
    (
        "javascript",
        &[(
            "typescript-language-server",
            &["--stdio"],
            "npm i -g typescript typescript-language-server",
        )],
    ),
    (
        "python",
        &[
            ("pyright-langserver", &["--stdio"], "npm i -g pyright"),
            (
                "basedpyright-langserver",
                &["--stdio"],
                "pip install basedpyright",
            ),
            ("pylsp", &[], "pip install python-lsp-server"),
        ],
    ),
    (
        "go",
        &[("gopls", &[], "go install golang.org/x/tools/gopls@latest")],
    ),
    ("c", &[("clangd", &[], "install clangd (LLVM)")]),
    ("c++", &[("clangd", &[], "install clangd (LLVM)")]),
    (
        "c#",
        &[("csharp-ls", &[], "dotnet tool install -g csharp-ls")],
    ),
    ("ruby", &[("ruby-lsp", &[], "gem install ruby-lsp")]),
    (
        "php",
        &[("intelephense", &["--stdio"], "npm i -g intelephense")],
    ),
    (
        "lua",
        &[("lua-language-server", &[], "install lua-language-server")],
    ),
    (
        "shell",
        &[(
            "bash-language-server",
            &["start"],
            "npm i -g bash-language-server",
        )],
    ),
    ("zig", &[("zls", &[], "install zls")]),
    (
        "dart",
        &[("dart", &["language-server"], "install the Dart SDK")],
    ),
    (
        "haskell",
        &[(
            "haskell-language-server-wrapper",
            &["--lsp"],
            "ghcup install hls",
        )],
    ),
    (
        "swift",
        &[("sourcekit-lsp", &[], "install Xcode or a Swift toolchain")],
    ),
    (
        "kotlin",
        &[(
            "kotlin-language-server",
            &[],
            "install kotlin-language-server",
        )],
    ),
    (
        "elixir",
        &[
            ("elixir-ls", &[], "install elixir-ls"),
            ("lexical", &[], "install lexical"),
        ],
    ),
    ("nix", &[("nil", &[], "nix profile install nixpkgs#nil")]),
    (
        "hcl",
        &[("terraform-ls", &["serve"], "install terraform-ls")],
    ),
    (
        "css",
        &[(
            "vscode-css-language-server",
            &["--stdio"],
            "npm i -g vscode-langservers-extracted",
        )],
    ),
    (
        "html",
        &[(
            "vscode-html-language-server",
            &["--stdio"],
            "npm i -g vscode-langservers-extracted",
        )],
    ),
    (
        "json",
        &[(
            "vscode-json-language-server",
            &["--stdio"],
            "npm i -g vscode-langservers-extracted",
        )],
    ),
    (
        "yaml",
        &[(
            "yaml-language-server",
            &["--stdio"],
            "npm i -g yaml-language-server",
        )],
    ),
];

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
    /// The servers to try for a language, in order: the configured one alone, else the
    /// built-in ones. Empty when checking is off for it (or everywhere).
    pub fn candidates(&self, key: &str) -> Vec<ServerSpec> {
        if !self.enabled {
            return Vec::new();
        }
        if let Some(s) = self.servers.get(key) {
            if s.command.trim().is_empty() {
                return Vec::new();
            }
            return vec![ServerSpec {
                command: s.command.clone(),
                args: s.args.clone(),
                install: "",
            }];
        }
        BUILTIN
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, list)| {
                list.iter()
                    .map(|(command, args, install)| ServerSpec {
                        command: (*command).to_string(),
                        args: args.iter().map(|a| (*a).to_string()).collect(),
                        install,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_configured_and_disabled_servers() {
        let mut c = LspConfig::default();
        assert_eq!(c.candidates("rust")[0].command, "rust-analyzer");
        assert_eq!(c.candidates("python").len(), 3);
        assert!(c.candidates("markdown").is_empty());
        c.servers.insert(
            "python".into(),
            ServerConfig {
                command: "pylsp".into(),
                args: vec![],
            },
        );
        c.servers.insert("rust".into(), ServerConfig::default());
        assert_eq!(c.candidates("python").len(), 1);
        assert!(
            c.candidates("rust").is_empty(),
            "an empty command turns it off"
        );
        c.enabled = false;
        assert!(c.candidates("go").is_empty());
        assert_eq!(language_id(&language_key("TSX")), "typescriptreact");
        assert_eq!(language_id("rust"), "rust");
    }
}
