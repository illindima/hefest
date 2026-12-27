//! Choosing a theme from the palette, and keeping it (`ui.theme`).

use hefest_sys::files::change_settings;
use hefest_tui_state::StatusLevel;
use hefest_tui_view::Theme;

use super::App;

impl App {
    pub(super) fn keep_theme(&mut self) {
        let name = self.state.config.ui.theme;
        self.theme = Theme::new(name, self.theme.truecolor);
        let kept = self.config_file.as_ref().map(|f| {
            let by_hand = "set ui.theme in config.yaml by hand";
            change_settings(f, |text| name.written_for_terminal(text), by_hand)
        });
        let said = format!("Theme: {}", name.title());
        match kept {
            Some(Err(e)) => {
                let said = format!("{said}. Only until Hefest ends: {e}");
                self.set_status(said, StatusLevel::Warn);
            }
            _ if !self.theme.truecolor => {
                let said = format!("{said}. This terminal has 16 colors, so it changes little");
                self.set_status(said, StatusLevel::Warn);
            }
            _ => self.set_status(said, StatusLevel::Info),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use hefest_core::config::{Config, ThemeName};
    use hefest_tui_state::{Action, AppState, Keymap};
    use hefest_tui_view::Glyphs;

    use super::*;

    #[tokio::test]
    async fn a_theme_is_shown_at_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(Config::default(), Keymap::defaults());
        let theme = Theme::new(Default::default(), true);
        let layout = dir.path().join("layout.json");
        let mut a = App::new(state, theme, Glyphs::unicode(), layout);
        let file = dir.path().join("config.yaml");
        std::fs::write(&file, "ui:\n  theme: light # mine\napp:\n  theme: nord\n").unwrap();
        a.set_config_file(file.clone());
        a.dispatch(Action::SetTheme(ThemeName::TokyoNight));
        assert_eq!(a.theme.name, ThemeName::TokyoNight);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("theme: tokyo_night # mine") && text.contains("  theme: nord"));
    }
}
