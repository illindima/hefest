//! Colors for light and dark appearance.
//!
//! Soft, solid surfaces and crisp text, with little color: `ember` marks only what is live (the
//! caret, unsaved work, an agent at work), `ask` what waits for you. What you press is green,
//! `accent`; links are blue, `steel`.

use gpui::{Hsla, WindowAppearance, rgb, rgba};
use hefest_core::config::mac::{MacConfig, MacTheme};
use hefest_core::model::diagnostic::Severity;
use hefest_core::model::git::Change;
use hefest_editor::Hl;

use crate::base::sizes::Sizes;

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub text: Hsla,
    pub dim: Hsla,
    pub faint: Hsla,
    pub ember: Hsla,
    pub steel: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    /// The window itself.
    pub window: Hsla,
    /// What you work on: code, terminals, lists.
    pub plate: Hsla,
    /// What is beside it: the side panel.
    pub well: Hsla,
    /// Behind what waits for you, its text, and a line in it.
    pub ask: Hsla,
    pub ask_text: Hsla,
    pub ask_line: Hsla,
    pub popup: Hsla,
    pub field: Hsla,
    pub line: Hsla,
    /// Around buttons.
    pub edge: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub selection: Hsla,
    pub current_line: Hsla,
    pub found: Hsla,
    pub thumb: Hsla,
    pub added: Hsla,
    pub modified: Hsla,
    pub removed: Hsla,
    /// The 16 terminal colors.
    pub ansi: [u32; 16],
    pub size: Sizes,
}

const DARK: [u32; 16] = [
    0x3a3f45, 0xe08a84, 0x9cc29a, 0xd9b36c, 0x8fb4e0, 0xc9a6d8, 0x86bcc0, 0xc8ccd3, 0x737a84,
    0xeaa19c, 0xb3d3b1, 0xe6c78c, 0xabc8ea, 0xd8bce4, 0xa0ced1, 0xf0f2f4,
];
const LIGHT: [u32; 16] = [
    0x2a2d33, 0xa83a2c, 0x23633d, 0x80591a, 0x2f5f9a, 0x7a4a86, 0x1f6670, 0x6b727b, 0x5a6069,
    0x96301f, 0x1d5a35, 0x744f14, 0x25528a, 0x6c3e78, 0x185a63, 0x868d95,
];

impl Theme {
    pub fn of(appearance: WindowAppearance, config: &MacConfig) -> Self {
        Self {
            size: Sizes::of(config),
            ..match config.theme {
                MacTheme::Auto => Self::system(appearance),
                MacTheme::Dark => Self::dark(),
                MacTheme::Light => Self::light(),
            }
        }
    }

    fn system(appearance: WindowAppearance) -> Self {
        #[cfg(feature = "drive")]
        if std::env::var_os("HEFEST_LIGHT").is_some() {
            return Self::light();
        }
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
            _ => Self::light(),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            text: rgb(0xe4e6ea).into(),
            dim: rgb(0xbcc2ca).into(),
            faint: rgb(0x8d949e).into(),
            ember: rgb(0xf08a4b).into(),
            steel: rgb(0x8fb4e0).into(),
            accent: rgb(0x7fb3a8).into(),
            on_accent: rgb(0x10201c).into(),
            window: rgb(0x15171a).into(),
            plate: rgb(0x1c1e22).into(),
            popup: rgb(0x25282d).into(),
            field: rgba(0xffffff0a).into(),
            line: rgba(0xffffff12).into(),
            edge: rgba(0xffffff26).into(),
            hover: rgba(0xffffff0d).into(),
            active: rgba(0xffffff1a).into(),
            selection: rgba(0x7fb3a840).into(),
            current_line: rgba(0xffffff08).into(),
            found: rgba(0xd9b36c45).into(),
            thumb: rgba(0xffffff30).into(),
            added: rgb(0x9cc29a).into(),
            modified: rgb(0xd9b36c).into(),
            removed: rgb(0xe08a84).into(),
            well: rgb(0x191b1f).into(),
            ask: rgb(0x322c1c).into(),
            ask_text: rgb(0xead7a4).into(),
            ask_line: rgba(0xead7a433).into(),
            ansi: DARK,
            size: Sizes::default(),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            text: rgb(0x2a2d33).into(),
            dim: rgb(0x4f555e).into(),
            faint: rgb(0x6b727b).into(),
            ember: rgb(0xc8550f).into(),
            steel: rgb(0x2f5f9a).into(),
            accent: rgb(0x2d6b5f).into(),
            on_accent: rgb(0xffffff).into(),
            window: rgb(0xeceeec).into(),
            plate: rgb(0xfbfcfb).into(),
            popup: rgb(0xffffff).into(),
            field: rgba(0x20302808).into(),
            line: rgba(0x2030281c).into(),
            edge: rgba(0x20302836).into(),
            hover: rgba(0x2030280d).into(),
            active: rgba(0x2030281c).into(),
            selection: rgba(0x2d6b5f30).into(),
            current_line: rgba(0x20302809).into(),
            found: rgba(0xe8c05a70).into(),
            thumb: rgba(0x20302833).into(),
            added: rgb(0x23633d).into(),
            modified: rgb(0x80591a).into(),
            removed: rgb(0xa83a2c).into(),
            well: rgb(0xf5f7f5).into(),
            ask: rgb(0xf8efd6).into(),
            ask_text: rgb(0x5a430f).into(),
            ask_line: rgba(0x5a430f33).into(),
            ansi: LIGHT,
            size: Sizes::default(),
        }
    }

    pub fn change(&self, change: &Change) -> Hsla {
        match change {
            Change::Added | Change::Untracked => self.added,
            Change::Deleted => self.removed,
            _ => self.modified,
        }
    }

    /// The icon of a file and its color, by what kind of file it is.
    pub fn file(&self, path: &str) -> (&'static str, Hsla) {
        let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
        let kind = name.rsplit_once('.').map_or("", |p| p.1);
        let (image, dark, light) = match kind {
            "rs" | "swift" | "java" | "kt" | "zig" => ("file-code", 0xd8a070, 0x98500a),
            "js" | "mjs" | "cjs" | "jsx" | "py" | "sql" => ("file-code", 0xe3bf7a, 0x946000),
            "ts" | "tsx" | "go" | "c" | "h" | "cpp" | "hpp" | "cs" | "css" | "scss" => {
                ("file-code", 0x74aef0, 0x2a63d6)
            }
            "html" | "vue" | "svelte" | "rb" | "xml" => ("file-code", 0xe8898f, 0xb93a3f),
            "sh" | "zsh" | "bash" | "fish" | "ps1" => ("file-code", 0x93c98a, 0x26803a),
            "toml" | "yaml" | "yml" | "json" | "ini" | "env" => ("file-code", 0xc08be0, 0x8b34a8),
            "md" | "txt" | "rst" | "adoc" => ("file-text", 0x7fb0ea, 0x2b68b8),
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico" | "icns" => {
                ("file-image", 0x5fbcc9, 0x0a7385)
            }
            _ => return ("file", self.dim),
        };
        (image, rgb(if self.dark { dark } else { light }).into())
    }

    pub fn severity(&self, s: Severity) -> Hsla {
        match s {
            Severity::Error => self.removed,
            Severity::Warning => self.modified,
            Severity::Info | Severity::Hint => self.steel,
        }
    }

    pub fn syntax(&self, hl: Hl) -> Hsla {
        let (dark, light) = match hl {
            Hl::Keyword => (0xc9a6d8, 0x7a4a86),
            Hl::Function | Hl::Heading => (0x8fb4e0, 0x2f5f9a),
            Hl::Type | Hl::Constructor | Hl::Module => (0xd9b36c, 0x80591a),
            Hl::String | Hl::Literal => (0x9cc29a, 0x3c6a39),
            Hl::Number | Hl::Constant | Hl::Escape | Hl::Attribute | Hl::Label => {
                (0xd8a583, 0x8f4a1c)
            }
            Hl::Comment => (0x99a1ab, 0x5f6670),
            Hl::VariableBuiltin | Hl::Property | Hl::Tag => (0xdf9f9b, 0x9c403a),
            Hl::Operator | Hl::Link => (0x86bcc0, 0x1f6670),
            Hl::Punctuation => (0xa9b0b9, 0x5a6069),
            Hl::Emphasis => (0xe4e6ea, 0x2a2d33),
        };
        rgb(if self.dark { dark } else { light }).into()
    }
}
