//! `app:` in `config.yaml` (or `mac:`, its first name): how the app with its own window looks.

use serde::{Deserialize, Serialize};

use super::ThemeName;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopConfig {
    pub theme: DesktopTheme,
    pub layout: AppLayout,
    /// Percent, for all text and the rows it is in.
    pub zoom: u16,
    /// Percent on top of that, for code and diffs alone.
    pub editor_zoom: u16,
    pub text_size: u16,
    pub explorer_size: u16,
    pub editor_size: u16,
    pub terminal_size: u16,
    pub code_font: String,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            theme: DesktopTheme::Auto,
            layout: AppLayout::Solo,
            zoom: 100,
            editor_zoom: 100,
            text_size: 13,
            explorer_size: 13,
            editor_size: Self::CODE,
            terminal_size: Self::CODE,
            code_font: "Menlo".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DesktopTheme {
    /// Dark or light, as the system is.
    #[default]
    Auto,
    Is(ThemeName),
}

impl DesktopTheme {
    const AUTO: &str = "auto";

    pub fn written(self) -> &'static str {
        match self {
            Self::Auto => Self::AUTO,
            Self::Is(name) => name.written(),
        }
    }
}

impl Serialize for DesktopTheme {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(self.written())
    }
}

impl<'de> Deserialize<'de> for DesktopTheme {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        use serde::de::{Error, IntoDeserializer};
        let name = String::deserialize(from)?;
        if name == Self::AUTO {
            return Ok(Self::Auto);
        }
        let known: Result<_, serde::de::value::Error> =
            ThemeName::deserialize(name.as_str().into_deserializer());
        known.map(Self::Is).map_err(D::Error::custom)
    }
}

/// What is around the panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppLayout {
    /// Only your work, beside the bar on the left. Until 0.13 these were `menu` and `shelf`,
    /// which files of that time still say.
    #[default]
    #[serde(alias = "menu")]
    Solo,
    /// Sessions on a shelf below your work. A third one, `crew` (first `agents`), was this with
    /// other panes, until 0.16.
    #[serde(alias = "shelf", alias = "crew", alias = "agents")]
    Parallel,
}

impl AppLayout {
    pub const ALL: [Self; 2] = [Self::Solo, Self::Parallel];

    pub fn title(self) -> &'static str {
        match self {
            Self::Solo => "Solo",
            Self::Parallel => "Parallel",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Solo => "One project, with its files, panes and agents",
            Self::Parallel => "Several sessions at once, a card for each",
        }
    }

    /// The one it is not.
    pub fn other(self) -> Self {
        match self {
            Self::Solo => Self::Parallel,
            Self::Parallel => Self::Solo,
        }
    }
}

impl DesktopConfig {
    pub const ZOOM: std::ops::RangeInclusive<u16> = 70..=200;
    pub const EDITOR_ZOOM: std::ops::RangeInclusive<u16> = 50..=400;
    /// Code and terminals as in Visual Studio Code, which has other sizes for macOS.
    const CODE: u16 = if cfg!(target_os = "macos") { 12 } else { 14 };

    /// Takes back every size and zoom that was set.
    pub fn reset_sizes(&mut self) {
        let new = Self::default();
        (self.zoom, self.editor_zoom) = (new.zoom, new.editor_zoom);
        (self.text_size, self.explorer_size) = (new.text_size, new.explorer_size);
        (self.editor_size, self.terminal_size) = (new.editor_size, new.terminal_size);
    }

    /// `config.yaml` with that done. What it does not mention needs no mention.
    pub fn with_default_sizes(text: &str) -> Option<String> {
        let new = Self::default();
        let was = super::Config::from_yaml(text).ok()?.0.desktop;
        let mut text = Self::with_zooms(text, new.zoom, new.editor_zoom)?;
        type Field = fn(&mut DesktopConfig) -> &mut u16;
        let sizes: [(&str, Field); 4] = [
            ("text_size", |c| &mut c.text_size),
            ("explorer_size", |c| &mut c.explorer_size),
            ("editor_size", |c| &mut c.editor_size),
            ("terminal_size", |c| &mut c.terminal_size),
        ];
        for (key, field) in sizes {
            let to = *field(&mut new.clone());
            if *field(&mut was.clone()) != to {
                text = Self::with(&text, key, to, field)?;
            }
        }
        Some(text)
    }

    /// `text`, a `config.yaml`, with these zooms. Everything else in it stays as written,
    /// comments too. `None`: it is written in a way this cannot change.
    pub fn with_zooms(text: &str, zoom: u16, editor_zoom: u16) -> Option<String> {
        let was = super::Config::from_yaml(text).ok()?.0.desktop;
        let mut text = text.to_string();
        if was.editor_zoom != editor_zoom {
            text = Self::with(&text, "editor_zoom", editor_zoom, |c| &mut c.editor_zoom)?;
        }
        if was.zoom != zoom {
            text = Self::with(&text, "zoom", zoom, |c| &mut c.zoom)?;
        }
        Some(text)
    }

    /// The same with another layout.
    pub fn with_layout(text: &str, layout: AppLayout) -> Option<String> {
        let value = match layout {
            AppLayout::Solo => "solo",
            AppLayout::Parallel => "parallel",
        };
        super::edit::set(text, &["app", "mac"], "layout", value, |c| {
            c.desktop.layout = layout;
        })
    }

    /// The same with another theme.
    pub fn with_theme(text: &str, theme: DesktopTheme) -> Option<String> {
        super::edit::set(text, &["app", "mac"], "theme", theme.written(), |c| {
            c.desktop.theme = theme;
        })
    }

    fn with(
        text: &str,
        key: &str,
        percent: u16,
        field: impl Fn(&mut Self) -> &mut u16,
    ) -> Option<String> {
        let value = percent.to_string();
        super::edit::set(text, &["app", "mac"], key, &value, |c| {
            *field(&mut c.desktop) = percent;
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::Config;
    use super::*;

    #[test]
    fn zoom_is_changed_in_place() {
        let new = DesktopConfig::with_zooms(Config::template(), 110, 100).unwrap();
        let changed: Vec<_> = new
            .lines()
            .zip(Config::template().lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].0, "  zoom: 110");
        for (text, want) in [
            ("", "app:\n  zoom: 90\n"),
            (
                "ui:\n  theme: light\n",
                "ui:\n  theme: light\n\napp:\n  zoom: 90\n",
            ),
            (
                "app:\n    text_size: 14\nui: {}\n",
                "app:\n    zoom: 90\n    text_size: 14\nui: {}\n",
            ),
            ("mac:\n  zoom: 120 # big\n", "mac:\n  zoom: 90  # big\n"),
        ] {
            assert_eq!(
                DesktopConfig::with_zooms(text, 90, 100).as_deref(),
                Some(want)
            );
        }
        // Not worth guessing at, and a broken file is not touched.
        assert_eq!(
            DesktopConfig::with_zooms("mac: {zoom: 120}\n", 90, 100),
            None
        );
        assert_eq!(DesktopConfig::with_zooms("ui: [", 90, 100), None);
    }

    #[test]
    fn sizes_go_back_to_what_they_were_at_first() {
        // As earlier versions wrote it into every new file.
        let old = "app:\n  editor_zoom: 90\n  zoom: 100\n  text_size: 14        # menus\n  \
                   explorer_size: 14\n  editor_size: 16      # code\n  terminal_size: 16\n  \
                   layout: parallel\n";
        let new = DesktopConfig::with_default_sizes(old).unwrap();
        let read = Config::from_yaml(&new).unwrap().0.desktop;
        let want = DesktopConfig {
            layout: AppLayout::Parallel,
            ..Default::default()
        };
        assert_eq!(read, want);
        assert!(new.contains("# menus") && new.contains("# code"));
        let mut set = Config::from_yaml(old).unwrap().0.desktop;
        set.reset_sizes();
        assert_eq!(set, want);
        for same in ["", Config::template()] {
            assert_eq!(
                DesktopConfig::with_default_sizes(same).as_deref(),
                Some(same)
            );
        }
    }

    #[test]
    fn the_layout_is_changed_in_place() {
        for text in [Config::template(), "", "mac:\n  zoom: 120 # big\n"] {
            let new = DesktopConfig::with_layout(text, AppLayout::Parallel).unwrap();
            let read = Config::from_yaml(&new).unwrap().0.desktop.layout;
            assert_eq!(read, AppLayout::Parallel);
            let back = DesktopConfig::with_layout(&new, read.other()).unwrap();
            assert_eq!(
                Config::from_yaml(&back).unwrap().0,
                Config::from_yaml(text).unwrap().0
            );
        }
    }

    #[test]
    fn the_layouts_are_still_known_by_their_old_names() {
        // Crew, or agents, is gone. It was Parallel with other panes.
        let names: [&[&str]; 2] = [&["solo", "menu"], &["parallel", "shelf", "crew", "agents"]];
        for (layout, names) in AppLayout::ALL.into_iter().zip(names) {
            for name in names {
                let text = format!("app:\n  layout: {name} # mine\n");
                let read = Config::from_yaml(&text).unwrap().0.desktop.layout;
                assert_eq!(read, layout, "{name}");
                // Changed once, it has the new one.
                let new = DesktopConfig::with_layout(&text, layout.other()).unwrap();
                let title = layout.other().title().to_lowercase();
                assert!(new.contains(&format!("layout: {title} ")), "{new}");
            }
        }
    }

    #[test]
    fn the_theme_is_changed_in_place() {
        let all = ThemeName::ALL.map(DesktopTheme::Is);
        for theme in all.into_iter().chain([DesktopTheme::Auto]) {
            for text in [Config::template(), "", "ui:\n  theme: paper\n"] {
                let new = DesktopConfig::with_theme(text, theme).unwrap();
                let read = Config::from_yaml(&new).unwrap().0;
                assert_eq!(read.desktop.theme, theme);
                assert_eq!(read.ui, Config::from_yaml(text).unwrap().0.ui);
            }
        }
        let wrong = Config::from_yaml("app:\n  theme: neon\n").unwrap_err();
        assert!(wrong.to_string().contains("tokyo_night"), "{wrong}");
    }

    #[test]
    fn the_editor_has_a_zoom_of_its_own() {
        let new = DesktopConfig::with_zooms(Config::template(), 100, 130).unwrap();
        let read = Config::from_yaml(&new).unwrap().0.desktop;
        assert_eq!((read.zoom, read.editor_zoom), (100, 130));
        for (text, zooms, want) in [
            // What is already so is not written.
            ("ui: {}\n", (100, 100), "ui: {}\n"),
            (
                "app:\n  zoom: 90\n",
                (90, 120),
                "app:\n  editor_zoom: 120\n  zoom: 90\n",
            ),
            (
                "app:\n  editor_zoom: 120\n  zoom: 90\n",
                (80, 110),
                "app:\n  editor_zoom: 110\n  zoom: 80\n",
            ),
        ] {
            let new = DesktopConfig::with_zooms(text, zooms.0, zooms.1);
            assert_eq!(new.as_deref(), Some(want));
        }
    }
}
