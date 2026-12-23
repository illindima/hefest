//! `app:` in `config.yaml` (or `mac:`, its first name): how the app with its own window looks.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MacConfig {
    pub theme: MacTheme,
    /// Percent, for all text and the rows it is in.
    pub zoom: u16,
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

    /// `text`, a `config.yaml`, with another zoom. Everything else in it stays as written,
    /// comments too. `None`: it is written in a way this cannot change.
    pub fn with_zoom(text: &str, zoom: u16) -> Option<String> {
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
                    .position(|l| l.trim_start().starts_with("zoom:"));
                if let Some(n) = found {
                    let line = &mut lines[at + 1 + n];
                    let (key, rest) = line.split_once(':')?;
                    let value = rest.split('#').next().unwrap_or_default();
                    let comment = rest[value.len()..].to_string();
                    let new = format!(" {zoom}");
                    // The comments stay in their column.
                    let wide = if comment.is_empty() { 0 } else { value.len() };
                    *line = format!("{key}:{new:wide$}{comment}");
                } else {
                    let first = lines[at + 1..end].iter().find(|l| {
                        let l = l.trim_start();
                        !l.is_empty() && !l.starts_with('#')
                    });
                    let indent = first.map_or(2, |l| l.len() - l.trim_start().len());
                    lines.insert(at + 1, format!("{:indent$}zoom: {zoom}", ""));
                }
            }
            None => {
                if lines.last().is_some_and(|l| !l.is_empty()) {
                    lines.push(String::new());
                }
                lines.push("app:".into());
                lines.push(format!("  zoom: {zoom}"));
            }
        }
        let new = lines.join("\n") + "\n";
        // Only what does exactly this, and nothing else.
        let (mut was, _) = super::Config::from_yaml(text).ok()?;
        was.mac.zoom = zoom;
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
        let new = MacConfig::with_zoom(Config::template(), 110).unwrap();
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
            assert_eq!(MacConfig::with_zoom(text, 90).as_deref(), Some(want));
        }
        // Not worth guessing at, and a broken file is not touched.
        assert_eq!(MacConfig::with_zoom("mac: {zoom: 120}\n", 90), None);
        assert_eq!(MacConfig::with_zoom("ui: [", 90), None);
    }
}
