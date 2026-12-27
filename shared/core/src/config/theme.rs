//! The themes, for the app and the terminal version alike: their names in `config.yaml` (`theme`),
//! and what each color is for. The colors themselves are in `palettes`.

use serde::{Deserialize, Serialize};

use super::palettes;

/// A theme by its name in the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeName {
    #[default]
    Dark,
    Forge,
    Contrast,
    Nord,
    TokyoNight,
    Catppuccin,
    Gruvbox,
    RosePine,
    Light,
    Paper,
    CatppuccinLatte,
    GruvboxLight,
    RosePineDawn,
}

impl ThemeName {
    /// The dark ones, then the light ones.
    pub const ALL: [Self; 13] = [
        Self::Dark,
        Self::Forge,
        Self::Contrast,
        Self::Nord,
        Self::TokyoNight,
        Self::Catppuccin,
        Self::Gruvbox,
        Self::RosePine,
        Self::Light,
        Self::Paper,
        Self::CatppuccinLatte,
        Self::GruvboxLight,
        Self::RosePineDawn,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Dark => "Hefest Dark",
            Self::Forge => "Forge",
            Self::Contrast => "High Contrast",
            Self::Nord => "Nord",
            Self::TokyoNight => "Tokyo Night",
            Self::Catppuccin => "Catppuccin Mocha",
            Self::Gruvbox => "Gruvbox",
            Self::RosePine => "Rosé Pine",
            Self::Light => "Hefest Light",
            Self::Paper => "Paper",
            Self::CatppuccinLatte => "Catppuccin Latte",
            Self::GruvboxLight => "Gruvbox Light",
            Self::RosePineDawn => "Rosé Pine Dawn",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Dark => "Dark: cool grey and quiet",
            Self::Forge => "Dark: warm, like charcoal",
            Self::Contrast => "Dark: black and white, with clear lines",
            Self::Nord => "Dark: blue grey, like ice",
            Self::TokyoNight => "Dark: deep blue with bright code",
            Self::Catppuccin => "Dark: soft pastels",
            Self::Gruvbox => "Dark: brown and gold",
            Self::RosePine => "Dark: plum and rose",
            Self::Light => "Light: cool and clear",
            Self::Paper => "Light: warm, for long reading",
            Self::CatppuccinLatte => "Light: soft pastels",
            Self::GruvboxLight => "Light: cream and brown",
            Self::RosePineDawn => "Light: cream and rose",
        }
    }

    /// As it is written in the settings.
    pub fn written(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Forge => "forge",
            Self::Contrast => "contrast",
            Self::Nord => "nord",
            Self::TokyoNight => "tokyo_night",
            Self::Catppuccin => "catppuccin",
            Self::Gruvbox => "gruvbox",
            Self::RosePine => "rose_pine",
            Self::Light => "light",
            Self::Paper => "paper",
            Self::CatppuccinLatte => "catppuccin_latte",
            Self::GruvboxLight => "gruvbox_light",
            Self::RosePineDawn => "rose_pine_dawn",
        }
    }

    pub fn palette(self) -> &'static Palette {
        match self {
            Self::Dark => &palettes::DARK,
            Self::Forge => &palettes::FORGE,
            Self::Contrast => &palettes::CONTRAST,
            Self::Nord => &palettes::NORD,
            Self::TokyoNight => &palettes::TOKYO,
            Self::Catppuccin => &palettes::MOCHA,
            Self::Gruvbox => &palettes::GRUVBOX,
            Self::RosePine => &palettes::ROSE,
            Self::Light => &palettes::LIGHT,
            Self::Paper => &palettes::PAPER,
            Self::CatppuccinLatte => &palettes::LATTE,
            Self::GruvboxLight => &palettes::GRUVBOX_LIGHT,
            Self::RosePineDawn => &palettes::DAWN,
        }
    }

    /// `text`, a `config.yaml`, with this theme for the terminal version. Everything else in it
    /// stays as written. `None`: it is written in a way this cannot change.
    pub fn written_for_terminal(self, text: &str) -> Option<String> {
        super::edit::set(text, &["ui"], "theme", self.written(), |c| {
            c.ui.theme = self;
        })
    }
}

/// The colors of a theme, each `0xrrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    /// Lines and edges stand out.
    pub strong: bool,
    /// The window itself, what is beside your work, your work, and what lies over it.
    pub window: u32,
    pub well: u32,
    pub plate: u32,
    pub popup: u32,
    /// Laid over those, thinly, for lines and what the pointer is on.
    pub veil: u32,
    pub text: u32,
    pub dim: u32,
    pub faint: u32,
    /// Only what is live: the caret, unsaved work, an agent at work.
    pub ember: u32,
    /// Links.
    pub steel: u32,
    /// What you press, and the text on it.
    pub accent: u32,
    pub on_accent: u32,
    pub modified: u32,
    pub added: u32,
    pub removed: u32,
    /// Behind what a search found.
    pub found: u32,
    /// Behind what waits for you, and its text.
    pub ask: u32,
    pub ask_text: u32,
    pub keyword: u32,
    pub function: u32,
    pub kind: u32,
    pub string: u32,
    pub number: u32,
    pub comment: u32,
    pub property: u32,
    pub operator: u32,
    pub punctuation: u32,
    /// The 16 colors of a terminal.
    pub ansi: [u32; 16],
}

/// `a` with `part` (0 to 1) of `b` in it.
pub fn mix(a: u32, b: u32, part: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |all, shift| {
        let of = |c: u32| ((c >> shift) & 0xff) as f32;
        let c = of(a) + (of(b) - of(a)) * part;
        all | (c.round().clamp(0., 255.) as u32) << shift
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::Config;
    use super::*;

    /// How well one color reads on another, from 1 to 21 (WCAG).
    fn contrast(a: u32, b: u32) -> f32 {
        let light = |c: u32| {
            let part = |shift: u32| {
                let x = ((c >> shift) & 0xff) as f32 / 255.;
                match x <= 0.03928 {
                    true => x / 12.92,
                    false => ((x + 0.055) / 1.055).powf(2.4),
                }
            };
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
        };
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        a.max(b) / a.min(b)
    }

    #[test]
    fn every_theme_can_be_read() {
        for name in ThemeName::ALL {
            let p = name.palette();
            let least = |what: &str, colors: &[u32], on: &[u32], want: f32| {
                for c in colors {
                    for back in on {
                        let is = contrast(*c, *back);
                        assert!(
                            is >= want,
                            "{name:?}: {what} {c:06x} on {back:06x}: {is:.1}"
                        );
                    }
                }
            };
            let all = [p.window, p.well, p.plate, p.popup];
            least("text", &[p.text], &all, 6.5);
            least("dim", &[p.dim], &all, 5.);
            least("faint", &[p.faint], &all[..3], 4.1);
            least(
                "code",
                &[
                    p.keyword,
                    p.function,
                    p.kind,
                    p.string,
                    p.number,
                    p.comment,
                    p.property,
                    p.operator,
                    p.punctuation,
                ],
                &[p.plate],
                4.5,
            );
            let marks = [p.ember, p.steel, p.modified, p.added, p.removed, p.accent];
            least("marks", &marks, &[p.plate, p.well], 4.);
            least("a button", &[p.on_accent], &[p.accent], 4.5);
            least("a question", &[p.ask_text], &[p.ask], 6.);
            assert_eq!(p.dark, contrast(p.plate, 0) < contrast(p.plate, 0xffffff));
        }
    }

    #[test]
    fn a_theme_is_kept_by_its_name() {
        for name in ThemeName::ALL {
            let text = name.written_for_terminal(Config::template()).unwrap();
            assert_eq!(Config::from_yaml(&text).unwrap().0.ui.theme, name);
            assert!(name.about().starts_with(match name.palette().dark {
                true => "Dark: ",
                false => "Light: ",
            }));
            // The settings list what there is.
            let listed = Config::template().matches(name.written()).count();
            assert!(listed >= 1, "{}", name.written());
        }
    }

    #[test]
    fn colors_are_mixed() {
        assert_eq!(mix(0x000000, 0xffffff, 0.5), 0x808080);
        assert_eq!(mix(0x102030, 0xffffff, 0.), 0x102030);
    }
}
