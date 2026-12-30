//! The colors everything is drawn in, from the palette of a theme (`hefest_core::config::theme`).
//!
//! Soft, solid surfaces and crisp text, with little color: `ember` marks only what is live (the
//! caret, unsaved work, an agent at work), `ask` what waits for you. What you press is green,
//! `accent`; links are blue, `steel`.

use gpui::{Hsla, WindowAppearance, rgb, rgba};
use hefest_core::config::ThemeName;
use hefest_core::config::desktop::{DesktopConfig, DesktopTheme};
use hefest_core::model::diagnostic::Severity;
use hefest_core::model::git::Change;
use hefest_editor::Hl;

use crate::base::sizes::Sizes;

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub name: ThemeName,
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

fn thin(color: u32, alpha: u32) -> Hsla {
    rgba(color << 8 | alpha).into()
}

impl Theme {
    pub fn of(appearance: WindowAppearance, config: &DesktopConfig) -> Self {
        let name = match config.theme {
            DesktopTheme::Auto => Self::system(appearance),
            DesktopTheme::Is(name) => name,
        };
        Self {
            size: Sizes::of(config),
            ..Self::named(name)
        }
    }

    fn system(appearance: WindowAppearance) -> ThemeName {
        #[cfg(feature = "drive")]
        if std::env::var_os("HEFEST_LIGHT").is_some() {
            return ThemeName::Light;
        }
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeName::Dark,
            _ => ThemeName::Light,
        }
    }

    pub fn named(name: ThemeName) -> Self {
        let p = name.palette();
        let solid = |c: u32| -> Hsla { rgb(c).into() };
        let veil = |alpha: u32| thin(p.veil, alpha);
        // How much of the veil lies over each: field, line, edge, hover, active, current line and
        // thumb.
        let [field, line, edge, hover, active, current, thumb] = match (p.strong, p.dark) {
            (true, _) => [0x14, 0x4d, 0x80, 0x1f, 0x38, 0x14, 0x66],
            (_, true) => [0x0a, 0x12, 0x26, 0x0d, 0x1a, 0x08, 0x30],
            (_, false) => [0x08, 0x1c, 0x36, 0x0d, 0x1c, 0x09, 0x33],
        };
        Self {
            name,
            dark: p.dark,
            text: solid(p.text),
            dim: solid(p.dim),
            faint: solid(p.faint),
            ember: solid(p.ember),
            steel: solid(p.steel),
            accent: solid(p.accent),
            on_accent: solid(p.on_accent),
            window: solid(p.window),
            plate: solid(p.plate),
            well: solid(p.well),
            popup: solid(p.popup),
            field: veil(field),
            line: veil(line),
            edge: veil(edge),
            hover: veil(hover),
            active: veil(active),
            selection: thin(p.accent, if p.dark { 0x40 } else { 0x30 }),
            current_line: veil(current),
            found: thin(p.found, if p.dark { 0x45 } else { 0x70 }),
            thumb: veil(thumb),
            added: solid(p.added),
            modified: solid(p.modified),
            removed: solid(p.removed),
            ask: solid(p.ask),
            ask_text: solid(p.ask_text),
            ask_line: thin(p.ask_text, 0x33),
            ansi: p.ansi,
            size: Sizes::default(),
        }
    }

    #[cfg(test)]
    pub fn dark() -> Self {
        Self::named(ThemeName::Dark)
    }

    /// What comes in during a merge. What is there already is `steel`.
    pub fn incoming(&self) -> Hsla {
        gpui::rgb(self.ansi[5]).into()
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
        let p = self.name.palette();
        rgb(match hl {
            Hl::Keyword => p.keyword,
            Hl::Function | Hl::Heading => p.function,
            Hl::Type | Hl::Constructor | Hl::Module => p.kind,
            Hl::String | Hl::Literal => p.string,
            Hl::Number | Hl::Constant | Hl::Escape | Hl::Attribute | Hl::Label => p.number,
            Hl::Comment => p.comment,
            Hl::VariableBuiltin | Hl::Property | Hl::Tag => p.property,
            Hl::Operator | Hl::Link => p.operator,
            Hl::Punctuation => p.punctuation,
            Hl::Emphasis => p.text,
        })
        .into()
    }
}
