//! Colors for light and dark appearance.
//!
//! Dark islands lie on a lighter, solid frame. `ember` is heat, and marks only what is live: the caret, unsaved work, an agent at work. What you select or
//! press is blue: `accent` as a fill, `steel` as a line or text.

use gpui::{Hsla, WindowAppearance, rgb, rgba};
use hefest_core::config::mac::{MacConfig, MacTheme};
use hefest_core::model::diagnostic::Severity;
use hefest_core::model::git::Change;
use hefest_editor::Hl;

use crate::sizes::Sizes;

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
    /// The islands that lie on it.
    pub plate: Hsla,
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
    0x3b4252, 0xe8727b, 0x93c98a, 0xe3bf7a, 0x74aef0, 0xc08be0, 0x5fbcc9, 0xc8ced9, 0x6b7382,
    0xf0868e, 0xaad9a2, 0xf0d197, 0x92c2f7, 0xd3a5ee, 0x7fd0db, 0xf2f4f8,
];
const LIGHT: [u32; 16] = [
    0x24292f, 0xc9353c, 0x26803a, 0x946000, 0x2a63d6, 0x8b34a8, 0x0a7385, 0x6e7781, 0x57606a,
    0xb52a30, 0x237a31, 0x855600, 0x1f4fb0, 0x7f2491, 0x086b7a, 0x8c959f,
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
            text: rgb(0xdbe1ea).into(),
            dim: rgb(0xa3abb8).into(),
            faint: rgb(0x6a7484).into(),
            ember: rgb(0xff8b3d).into(),
            steel: rgb(0x7fb0ea).into(),
            accent: rgb(0x3a71d6).into(),
            on_accent: rgb(0xffffff).into(),
            window: rgb(0x2b2d31).into(),
            plate: rgb(0x1c1d21).into(),
            popup: rgb(0x292b30).into(),
            field: rgba(0xffffff0a).into(),
            line: rgba(0xffffff14).into(),
            edge: rgba(0xffffff29).into(),
            hover: rgba(0xffffff0d).into(),
            active: rgba(0xffffff1a).into(),
            selection: rgba(0x7fb0ea3d).into(),
            current_line: rgba(0xffffff08).into(),
            found: rgba(0xe3bf7a45).into(),
            thumb: rgba(0xffffff30).into(),
            added: rgb(0x93c98a).into(),
            modified: rgb(0xe3bf7a).into(),
            removed: rgb(0xe8727b).into(),
            ansi: DARK,
            size: Sizes::default(),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            text: rgb(0x1f262f).into(),
            dim: rgb(0x5b6675).into(),
            faint: rgb(0x98a2af).into(),
            ember: rgb(0xd9580d).into(),
            steel: rgb(0x2b68b8).into(),
            accent: rgb(0x2f6bd6).into(),
            on_accent: rgb(0xffffff).into(),
            window: rgb(0xe9ebef).into(),
            plate: rgb(0xffffff).into(),
            popup: rgb(0xffffff).into(),
            field: rgba(0x0f1f3308).into(),
            line: rgba(0x0f1f331a).into(),
            edge: rgba(0x0f1f3333).into(),
            hover: rgba(0x0f1f330d).into(),
            active: rgba(0x0f1f331a).into(),
            selection: rgba(0x2b68b833).into(),
            current_line: rgba(0x0f1f3308).into(),
            found: rgba(0xffd24a70).into(),
            thumb: rgba(0x0f1f3333).into(),
            added: rgb(0x26803a).into(),
            modified: rgb(0x946000).into(),
            removed: rgb(0xc9353c).into(),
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
            Hl::Keyword => (0xc08be0, 0x8b34a8),
            Hl::Function => (0x74aef0, 0x2a63d6),
            Hl::Type | Hl::Constructor | Hl::Module => (0xe3bf7a, 0x946000),
            Hl::String | Hl::Literal => (0x93c98a, 0x26803a),
            Hl::Number | Hl::Constant | Hl::Escape | Hl::Attribute | Hl::Label => {
                (0xd8a070, 0x98500a)
            }
            Hl::Comment => (0x748092, 0x76818f),
            Hl::VariableBuiltin | Hl::Property | Hl::Tag => (0xe8898f, 0xb93a3f),
            Hl::Operator | Hl::Link => (0x5fbcc9, 0x0a7385),
            Hl::Punctuation => (0x9da8b8, 0x5b6675),
            Hl::Heading => (0x74aef0, 0x2a63d6),
            Hl::Emphasis => (0xdbe1ea, 0x1f262f),
        };
        rgb(if self.dark { dark } else { light }).into()
    }
}
