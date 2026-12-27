//! Colors and glyph sets. Themes adapt to the terminal: true color where available,
//! the 16 ANSI colors otherwise (which also respects the user's terminal palette).

use hefest_core::config::theme::mix;
use hefest_core::config::{IconMode, Palette, ThemeName};
use hefest_editor::Hl;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;

#[derive(Debug, Clone)]
pub struct Theme {
    pub name: ThemeName,
    /// The terminal shows any color, not only its 16.
    pub truecolor: bool,
    /// What lies behind everything. `Reset`: whatever the terminal has.
    pub bg: Color,
    pub fg: Color,
    pub dim: Color,
    pub accent: Color,
    pub border: Color,
    pub border_focused: Color,
    pub bar_bg: Color,
    pub bar_fg: Color,
    pub tab_active_bg: Color,
    pub tab_active_fg: Color,
    pub badge_fg: Color,
    pub badge_normal: Color,
    pub badge_palette: Color,
    pub badge_pending: Color,
    pub info: Color,
    pub warn: Color,
    pub error: Color,
    pub selection_bg: Color,
    pub popup_bg: Color,
    pub matched: Color,
    pub syntax: SyntaxColors,
    /// Editor: line numbers, current line number, search match background.
    pub gutter: Color,
    pub gutter_active: Color,
    pub search_bg: Color,
    /// The match the cursor is on (find bar), and other uses of the word under the cursor.
    pub current_match_bg: Color,
    pub occurrence_bg: Color,
    /// Diffs and git: added/removed/modified text, line backgrounds, and the stronger
    /// backgrounds of the words that changed within a line.
    pub added: Color,
    pub removed: Color,
    pub modified: Color,
    pub added_bg: Color,
    pub removed_bg: Color,
    pub added_word_bg: Color,
    pub removed_word_bg: Color,
}

/// Colors for tree-sitter highlight groups.
#[derive(Debug, Clone, Copy)]
pub struct SyntaxColors {
    pub keyword: Color,
    pub function: Color,
    pub type_: Color,
    pub string: Color,
    pub number: Color,
    pub comment: Color,
    pub property: Color,
    pub operator: Color,
    pub punctuation: Color,
    pub attribute: Color,
    pub tag: Color,
    pub module: Color,
    pub builtin: Color,
}

impl SyntaxColors {
    const DARK: Self = Self {
        keyword: Color::Rgb(0xc6, 0x78, 0xdd),
        function: Color::Rgb(0x61, 0xaf, 0xef),
        type_: Color::Rgb(0xe5, 0xc0, 0x7b),
        string: Color::Rgb(0x98, 0xc3, 0x79),
        number: Color::Rgb(0xd1, 0x9a, 0x66),
        comment: Color::Rgb(0x6b, 0x73, 0x82),
        property: Color::Rgb(0xe0, 0x6c, 0x75),
        operator: Color::Rgb(0x56, 0xb6, 0xc2),
        punctuation: Color::Rgb(0x9d, 0xa5, 0xb4),
        attribute: Color::Rgb(0xd1, 0x9a, 0x66),
        tag: Color::Rgb(0xe0, 0x6c, 0x75),
        module: Color::Rgb(0xe5, 0xc0, 0x7b),
        builtin: Color::Rgb(0xe0, 0x6c, 0x75),
    };
    const LIGHT: Self = Self {
        keyword: Color::Rgb(0xa6, 0x26, 0xa4),
        function: Color::Rgb(0x40, 0x78, 0xf2),
        type_: Color::Rgb(0xc1, 0x84, 0x01),
        string: Color::Rgb(0x50, 0xa1, 0x4f),
        number: Color::Rgb(0x98, 0x68, 0x01),
        comment: Color::Rgb(0xa0, 0xa1, 0xa7),
        property: Color::Rgb(0xe4, 0x56, 0x49),
        operator: Color::Rgb(0x01, 0x84, 0xbc),
        punctuation: Color::Rgb(0x6b, 0x72, 0x80),
        attribute: Color::Rgb(0x98, 0x68, 0x01),
        tag: Color::Rgb(0xe4, 0x56, 0x49),
        module: Color::Rgb(0xc1, 0x84, 0x01),
        builtin: Color::Rgb(0xe4, 0x56, 0x49),
    };
    const ANSI: Self = Self {
        keyword: Color::Magenta,
        function: Color::Blue,
        type_: Color::Yellow,
        string: Color::Green,
        number: Color::Yellow,
        comment: Color::DarkGray,
        property: Color::Red,
        operator: Color::Cyan,
        punctuation: Color::Reset,
        attribute: Color::Yellow,
        tag: Color::Red,
        module: Color::Yellow,
        builtin: Color::Red,
    };
}

fn rgb(c: u32) -> Color {
    Color::from_u32(c)
}

impl Theme {
    pub fn new(name: ThemeName, truecolor: bool) -> Self {
        match (name, truecolor) {
            (ThemeName::Dark, true) => Self {
                name,
                truecolor,
                bg: Color::Reset,
                fg: Color::Rgb(0xd8, 0xde, 0xe9),
                dim: Color::Rgb(0x7a, 0x84, 0x96),
                accent: Color::Rgb(0xf5, 0x9e, 0x42),
                border: Color::Rgb(0x4c, 0x56, 0x6a),
                border_focused: Color::Rgb(0xf5, 0x9e, 0x42),
                bar_bg: Color::Rgb(0x23, 0x27, 0x30),
                bar_fg: Color::Rgb(0xb8, 0xc0, 0xcc),
                tab_active_bg: Color::Rgb(0x3b, 0x42, 0x52),
                tab_active_fg: Color::Rgb(0xec, 0xef, 0xf4),
                badge_fg: Color::Rgb(0x1b, 0x1e, 0x24),
                badge_normal: Color::Rgb(0x88, 0xc0, 0xd0),
                badge_palette: Color::Rgb(0xb4, 0x8e, 0xad),
                badge_pending: Color::Rgb(0xf5, 0x9e, 0x42),
                info: Color::Rgb(0x88, 0xc0, 0xd0),
                warn: Color::Rgb(0xeb, 0xcb, 0x8b),
                error: Color::Rgb(0xe0, 0x6c, 0x75),
                selection_bg: Color::Rgb(0x3b, 0x42, 0x52),
                popup_bg: Color::Rgb(0x1f, 0x23, 0x2b),
                matched: Color::Rgb(0xf5, 0x9e, 0x42),
                syntax: SyntaxColors::DARK,
                gutter: Color::Rgb(0x4c, 0x56, 0x6a),
                gutter_active: Color::Rgb(0xb8, 0xc0, 0xcc),
                search_bg: Color::Rgb(0x5a, 0x4a, 0x24),
                current_match_bg: Color::Rgb(0x9a, 0x6a, 0x1c),
                occurrence_bg: Color::Rgb(0x34, 0x3d, 0x4f),
                added: Color::Rgb(0x98, 0xc3, 0x79),
                removed: Color::Rgb(0xe0, 0x6c, 0x75),
                modified: Color::Rgb(0xe5, 0xc0, 0x7b),
                added_bg: Color::Rgb(0x24, 0x36, 0x2a),
                removed_bg: Color::Rgb(0x3d, 0x24, 0x2a),
                added_word_bg: Color::Rgb(0x2f, 0x5a, 0x37),
                removed_word_bg: Color::Rgb(0x6a, 0x2c, 0x35),
            },
            (ThemeName::Light, true) => Self {
                name,
                truecolor,
                bg: Color::Reset,
                fg: Color::Rgb(0x2e, 0x34, 0x40),
                dim: Color::Rgb(0x6b, 0x72, 0x80),
                accent: Color::Rgb(0xc2, 0x5e, 0x00),
                border: Color::Rgb(0xb8, 0xbe, 0xc9),
                border_focused: Color::Rgb(0xc2, 0x5e, 0x00),
                bar_bg: Color::Rgb(0xe5, 0xe9, 0xf0),
                bar_fg: Color::Rgb(0x3b, 0x42, 0x52),
                tab_active_bg: Color::Rgb(0xff, 0xff, 0xff),
                tab_active_fg: Color::Rgb(0x2e, 0x34, 0x40),
                badge_fg: Color::Rgb(0xff, 0xff, 0xff),
                badge_normal: Color::Rgb(0x2f, 0x6f, 0x9f),
                badge_palette: Color::Rgb(0x8a, 0x4f, 0x9e),
                badge_pending: Color::Rgb(0xc2, 0x5e, 0x00),
                info: Color::Rgb(0x2f, 0x6f, 0x9f),
                warn: Color::Rgb(0x9a, 0x6a, 0x00),
                error: Color::Rgb(0xb4, 0x2b, 0x36),
                selection_bg: Color::Rgb(0xdb, 0xe2, 0xee),
                popup_bg: Color::Rgb(0xf7, 0xf8, 0xfa),
                matched: Color::Rgb(0xc2, 0x5e, 0x00),
                syntax: SyntaxColors::LIGHT,
                gutter: Color::Rgb(0xb8, 0xbe, 0xc9),
                gutter_active: Color::Rgb(0x3b, 0x42, 0x52),
                search_bg: Color::Rgb(0xfa, 0xe3, 0xb0),
                current_match_bg: Color::Rgb(0xf5, 0xb8, 0x4a),
                occurrence_bg: Color::Rgb(0xe3, 0xe8, 0xf2),
                added: Color::Rgb(0x2a, 0x7d, 0x3a),
                removed: Color::Rgb(0xb4, 0x2b, 0x36),
                modified: Color::Rgb(0x9a, 0x6a, 0x00),
                added_bg: Color::Rgb(0xe6, 0xf6, 0xe6),
                removed_bg: Color::Rgb(0xfb, 0xe8, 0xea),
                added_word_bg: Color::Rgb(0xb9, 0xe6, 0xbf),
                removed_word_bg: Color::Rgb(0xf4, 0xbf, 0xc5),
            },
            (_, true) => Self::of(name),
            (_, false) => {
                let dark = name.palette().dark;
                Self {
                    name,
                    truecolor,
                    bg: Color::Reset,
                    fg: Color::Reset,
                    dim: if dark { Color::DarkGray } else { Color::Gray },
                    accent: Color::Yellow,
                    border: if dark { Color::DarkGray } else { Color::Gray },
                    border_focused: Color::Yellow,
                    bar_bg: if dark { Color::Black } else { Color::White },
                    bar_fg: Color::Reset,
                    tab_active_bg: Color::Blue,
                    tab_active_fg: Color::White,
                    badge_fg: Color::Black,
                    badge_normal: Color::Cyan,
                    badge_palette: Color::Magenta,
                    badge_pending: Color::Yellow,
                    info: Color::Cyan,
                    warn: Color::Yellow,
                    error: Color::Red,
                    selection_bg: Color::Blue,
                    popup_bg: Color::Reset,
                    matched: Color::Yellow,
                    syntax: SyntaxColors::ANSI,
                    gutter: if dark { Color::DarkGray } else { Color::Gray },
                    gutter_active: Color::Reset,
                    search_bg: if dark { Color::DarkGray } else { Color::Yellow },
                    current_match_bg: if dark {
                        Color::Yellow
                    } else {
                        Color::LightYellow
                    },
                    occurrence_bg: if dark { Color::Black } else { Color::Gray },
                    added: Color::Green,
                    removed: Color::Red,
                    modified: Color::Yellow,
                    // 16 colors: no subtle backgrounds; text color carries the meaning and
                    // changed words are reversed.
                    added_bg: Color::Reset,
                    removed_bg: Color::Reset,
                    added_word_bg: Color::Green,
                    removed_word_bg: Color::Red,
                }
            }
        }
    }

    /// One of the palettes that the app has too. They bring their own background: most would not
    /// be legible on that of just any terminal.
    fn of(name: ThemeName) -> Self {
        let p: &Palette = name.palette();
        let on = |color: u32, part: f32| rgb(mix(p.plate, color, part));
        let (line, word) = if p.dark { (0.16, 0.36) } else { (0.14, 0.32) };
        Self {
            name,
            truecolor: true,
            bg: rgb(p.plate),
            fg: rgb(p.text),
            dim: rgb(p.faint),
            accent: rgb(p.ember),
            border: on(p.text, if p.strong { 0.6 } else { 0.26 }),
            border_focused: rgb(p.ember),
            bar_bg: rgb(p.window),
            bar_fg: rgb(p.dim),
            tab_active_bg: on(p.text, 0.14),
            tab_active_fg: rgb(p.text),
            badge_fg: rgb(p.plate),
            badge_normal: rgb(p.accent),
            badge_palette: rgb(p.keyword),
            badge_pending: rgb(p.ember),
            info: rgb(p.steel),
            warn: rgb(p.modified),
            error: rgb(p.removed),
            selection_bg: on(p.accent, 0.28),
            popup_bg: rgb(p.popup),
            matched: rgb(p.ember),
            syntax: SyntaxColors {
                keyword: rgb(p.keyword),
                function: rgb(p.function),
                type_: rgb(p.kind),
                string: rgb(p.string),
                number: rgb(p.number),
                comment: rgb(p.comment),
                property: rgb(p.property),
                operator: rgb(p.operator),
                punctuation: rgb(p.punctuation),
                attribute: rgb(p.number),
                tag: rgb(p.property),
                module: rgb(p.kind),
                builtin: rgb(p.property),
            },
            gutter: on(p.text, 0.4),
            gutter_active: rgb(p.dim),
            search_bg: on(p.found, 0.3),
            current_match_bg: on(p.found, 0.5),
            occurrence_bg: on(p.steel, 0.2),
            added: rgb(p.added),
            removed: rgb(p.removed),
            modified: rgb(p.modified),
            added_bg: on(p.added, line),
            removed_bg: on(p.removed, line),
            added_word_bg: on(p.added, word),
            removed_word_bg: on(p.removed, word),
        }
    }

    /// Lays its background under all that was drawn without one.
    pub fn fill(&self, buf: &mut Buffer) {
        if self.bg == Color::Reset {
            return;
        }
        for cell in &mut buf.content {
            if cell.bg == Color::Reset {
                cell.bg = self.bg;
            }
            if cell.fg == Color::Reset {
                cell.fg = self.fg;
            }
        }
    }

    pub fn text(&self) -> Style {
        Style::new().fg(self.fg)
    }

    pub fn dimmed(&self) -> Style {
        Style::new().fg(self.dim)
    }

    pub fn heading(&self) -> Style {
        Style::new().fg(self.accent).add_modifier(Modifier::BOLD)
    }

    pub fn key_hint(&self) -> Style {
        Style::new().fg(self.accent)
    }

    /// Style for a syntax highlight group (foreground and modifiers only).
    pub fn hl(&self, hl: Hl) -> Style {
        let c = &self.syntax;
        let fg = |color| Style::new().fg(color);
        match hl {
            Hl::Keyword => fg(c.keyword),
            Hl::Function => fg(c.function),
            Hl::Type | Hl::Constructor => fg(c.type_),
            Hl::String | Hl::Literal => fg(c.string),
            Hl::Escape | Hl::Operator => fg(c.operator),
            Hl::Number | Hl::Constant => fg(c.number),
            Hl::Comment => fg(c.comment).add_modifier(Modifier::ITALIC),
            Hl::VariableBuiltin => fg(c.builtin).add_modifier(Modifier::ITALIC),
            Hl::Property => fg(c.property),
            Hl::Punctuation => fg(c.punctuation),
            Hl::Attribute | Hl::Label => fg(c.attribute),
            Hl::Tag => fg(c.tag),
            Hl::Module => fg(c.module),
            Hl::Heading => fg(c.function).add_modifier(Modifier::BOLD),
            Hl::Link => fg(c.function).add_modifier(Modifier::UNDERLINED),
            Hl::Emphasis => Style::new().add_modifier(Modifier::ITALIC),
        }
    }
}

/// Characters that differ between Unicode-capable and ASCII-only terminals.
#[derive(Debug, Clone)]
pub struct Glyphs {
    /// Non-ASCII glyphs (box drawing, symbols) are allowed.
    pub unicode: bool,
    pub border: border::Set<'static>,
    pub border_focused: border::Set<'static>,
    pub prompt: &'static str,
    pub dot: &'static str,
    pub ellipsis: &'static str,
    pub zoom: &'static str,
    pub cursor: &'static str,
    pub tab_icon: &'static str,
    pub branch: &'static str,
    pub ahead: &'static str,
    pub behind: &'static str,
    /// Gutter mark for added/modified lines, and for deleted lines.
    pub change_bar: &'static str,
    pub deleted_mark: &'static str,
    pub expanded: &'static str,
    pub collapsed: &'static str,
    pub check: &'static str,
}

const ASCII_BORDER: border::Set<'static> = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

const ASCII_BORDER_FOCUSED: border::Set<'static> = border::Set {
    top_left: "#",
    top_right: "#",
    bottom_left: "#",
    bottom_right: "#",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "=",
    horizontal_bottom: "=",
};

impl Glyphs {
    /// `unicode` comes from capability detection and only matters for `IconMode::Auto`.
    pub fn new(mode: IconMode, unicode: bool) -> Self {
        match mode {
            IconMode::Ascii => Self::ascii(),
            IconMode::Auto if !unicode => Self::ascii(),
            IconMode::Auto => Self::unicode(),
            IconMode::Nerd => Self {
                tab_icon: "\u{f489} ", // nf-oct-terminal
                branch: "\u{e0a0} ",   // nf-pl-branch
                ..Self::unicode()
            },
        }
    }

    pub fn unicode() -> Self {
        Self {
            unicode: true,
            border: border::ROUNDED,
            border_focused: border::THICK,
            prompt: "›",
            dot: "·",
            ellipsis: "…",
            zoom: "⤢",
            cursor: "▏",
            tab_icon: "",
            branch: "⎇ ",
            ahead: "⇡",
            behind: "⇣",
            change_bar: "▎",
            deleted_mark: "▁",
            expanded: "▾",
            collapsed: "▸",
            check: "✓",
        }
    }

    pub fn ascii() -> Self {
        Self {
            unicode: false,
            border: ASCII_BORDER,
            border_focused: ASCII_BORDER_FOCUSED,
            prompt: ">",
            dot: "-",
            ellipsis: "...",
            zoom: "[Z]",
            cursor: "_",
            tab_icon: "",
            branch: "",
            ahead: "^",
            behind: "v",
            change_bar: "|",
            deleted_mark: "_",
            expanded: "v",
            collapsed: ">",
            check: "ok",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_brings_its_own_background() {
        let area = ratatui::layout::Rect::new(0, 0, 2, 1);
        for name in ThemeName::ALL {
            let theme = Theme::new(name, true);
            let mut buf = Buffer::empty(area);
            buf[(1, 0)].bg = Color::Red;
            theme.fill(&mut buf);
            // The first two are as they always were: on what the terminal has.
            let own = !matches!(name, ThemeName::Dark | ThemeName::Light);
            assert_eq!(buf[(0, 0)].bg != Color::Reset, own, "{name:?}");
            assert_eq!(buf[(0, 0)].fg != Color::Reset, own);
            assert_eq!(buf[(1, 0)].bg, Color::Red);
            // Few colors: those of the terminal, whichever theme it is.
            assert_eq!(Theme::new(name, false).bg, Color::Reset);
        }
    }
}
