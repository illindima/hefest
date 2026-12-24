//! `app:` in `config.yaml` (or `mac:`, its first name): how the app with its own window looks.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MacConfig {
    pub theme: MacTheme,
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

impl Default for MacConfig {
    fn default() -> Self {
        Self {
            theme: MacTheme::Auto,
            zoom: 100,
            editor_zoom: 100,
            text_size: 12,
            explorer_size: 15,
            editor_size: 12,
            terminal_size: 11,
            code_font: "Menlo".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacTheme {
    /// As the system is.
    #[default]
    Auto,
    Dark,
    Light,
}

impl MacConfig {
    pub const ZOOM: std::ops::RangeInclusive<u16> = 70..=200;
    pub const EDITOR_ZOOM: std::ops::RangeInclusive<u16> = 50..=400;

    /// `text`, a `config.yaml`, with these zooms. Everything else in it stays as written,
    /// comments too. `None`: it is written in a way this cannot change.
    pub fn with_zooms(text: &str, zoom: u16, editor_zoom: u16) -> Option<String> {
        let was = super::Config::from_yaml(text).ok()?.0.mac;
        let mut text = text.to_string();
        if was.editor_zoom != editor_zoom {
            text = Self::with(&text, "editor_zoom", editor_zoom, |c| &mut c.editor_zoom)?;
        }
        if was.zoom != zoom {
            text = Self::with(&text, "zoom", zoom, |c| &mut c.zoom)?;
        }
        Some(text)
    }

    fn with(
        text: &str,
        key: &str,
        percent: u16,
        field: impl Fn(&mut Self) -> &mut u16,
    ) -> Option<String> {
        let named = format!("{key}:");
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        let section = lines.iter().position(|l| {
            let rest = l.strip_prefix("app:").or(l.strip_prefix("mac:"));
            let rest = rest.map(str::trim_start);
            rest.is_some_and(|r| r.is_empty() || r.starts_with('#'))
        });
        match section {
            Some(at) => {
                let inside = |l: &String| l.is_empty() || l.starts_with([' ', '#']);
                let end = lines[at + 1..].iter().position(|l| !inside(l));
                let end = end.map_or(lines.len(), |n| at + 1 + n);
                let found = lines[at + 1..end]
                    .iter()
                    .position(|l| l.trim_start().starts_with(&named));
                if let Some(n) = found {
                    let line = &mut lines[at + 1 + n];
                    let (start, rest) = line.split_once(':')?;
                    let value = rest.split('#').next().unwrap_or_default();
                    let comment = rest[value.len()..].to_string();
                    let new = format!(" {percent}");
                    // The comments stay in their column.
                    let wide = if comment.is_empty() { 0 } else { value.len() };
                    *line = format!("{start}:{new:wide$}{comment}");
                } else {
                    let first = lines[at + 1..end].iter().find(|l| {
                        let l = l.trim_start();
                        !l.is_empty() && !l.starts_with('#')
                    });
                    let indent = first.map_or(2, |l| l.len() - l.trim_start().len());
                    lines.insert(at + 1, format!("{:indent$}{named} {percent}", ""));
                }
            }
            None => {
                if lines.last().is_some_and(|l| !l.is_empty()) {
                    lines.push(String::new());
                }
                lines.push("app:".into());
                lines.push(format!("  {named} {percent}"));
            }
        }
        let new = lines.join("\n") + "\n";
        // Only what does exactly this, and nothing else.
        let (mut was, _) = super::Config::from_yaml(text).ok()?;
        *field(&mut was.mac) = percent;
        (super::Config::from_yaml(&new).ok()?.0 == was).then_some(new)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::Config;
    use super::*;

    #[test]
    fn zoom_is_changed_in_place() {
        let new = MacConfig::with_zooms(Config::template(), 110, 100).unwrap();
        let changed: Vec<_> = new
            .lines()
            .zip(Config::template().lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(changed.len(), 1);
        assert!(changed[0].0.starts_with("  zoom: 110            # percent"));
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
            assert_eq!(MacConfig::with_zooms(text, 90, 100).as_deref(), Some(want));
        }
        // Not worth guessing at, and a broken file is not touched.
        assert_eq!(MacConfig::with_zooms("mac: {zoom: 120}\n", 90, 100), None);
        assert_eq!(MacConfig::with_zooms("ui: [", 90, 100), None);
    }

    #[test]
    fn the_editor_has_a_zoom_of_its_own() {
        let new = MacConfig::with_zooms(Config::template(), 100, 130).unwrap();
        let read = Config::from_yaml(&new).unwrap().0.mac;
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
            let new = MacConfig::with_zooms(text, zooms.0, zooms.1);
            assert_eq!(new.as_deref(), Some(want));
        }
    }
}
