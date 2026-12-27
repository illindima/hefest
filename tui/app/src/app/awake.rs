//! Keeps the computer awake while an agent works, or while Hefest is open (`awake:`).

use std::path::PathBuf;

use hefest_core::AgentStatus;
use hefest_sys::awake::{Awake, Keeper, keep_setting};
use hefest_tui_state::StatusLevel;

use super::App;

/// Tests do not keep the computer awake.
pub(super) fn keeper() -> Keeper {
    Keeper::new(match cfg!(test) {
        true => Awake::pretend,
        false => Awake::start,
    })
}

impl App {
    /// Keeps the settings that are changed here in `path`.
    pub fn set_config_file(&mut self, path: PathBuf) {
        self.config_file = Some(path);
    }

    /// Follows the settings and what the agents do.
    pub(super) fn stay_awake(&mut self) {
        let work = |a: &hefest_core::AgentInfo| a.status == AgentStatus::Working;
        let working = self.state.agents.values().any(work);
        let kept = self.awake.keep(self.state.config.awake.wants(working));
        self.state.awake = self.awake.holds();
        if let Err(e) = kept {
            tracing::warn!("{e}");
            self.state.set_status(e, StatusLevel::Warn);
        }
    }

    /// It was changed from the palette.
    pub(super) fn keep_awake_setting(&mut self) {
        let awake = self.state.config.awake;
        let kept = self.config_file.as_ref().map(|f| keep_setting(f, awake));
        match kept {
            Some(Err(e)) => {
                let said = format!("{}. Only until Hefest ends: {e}", awake.said());
                self.set_status(said, StatusLevel::Warn);
            }
            _ => self.set_status(awake.said(), StatusLevel::Info),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use hefest_core::config::{AwakeWhen, Config};
    use hefest_core::{AgentInfo, PaneId};
    use hefest_tui_state::{Action, AppState, KeepAwake, Keymap};
    use hefest_tui_view::{Glyphs, Theme};

    use super::*;

    #[tokio::test]
    async fn the_computer_stays_awake_while_an_agent_works() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(Config::default(), Keymap::defaults());
        let theme = Theme::new(Default::default(), true);
        let layout = dir.path().join("layout.json");
        let mut a = App::new(state, theme, Glyphs::unicode(), layout);
        let file = dir.path().join("config.yaml");
        std::fs::write(&file, "ui:\n  theme: light # mine\n").unwrap();
        a.set_config_file(file.clone());
        let mut agent = AgentInfo::new("claude", "claude 1".into());
        agent.status = AgentStatus::Working;
        a.state.agents.insert(PaneId(1), agent);
        let read = || std::fs::read_to_string(&file).unwrap();
        a.stay_awake();
        assert!(!a.state.awake);
        a.dispatch(Action::KeepAwake(KeepAwake::When(AwakeWhen::Agents)));
        assert!(a.state.awake);
        assert!(read().contains("theme: light # mine") && read().contains("when: agents"));
        a.dispatch(Action::KeepAwake(KeepAwake::Screen));
        assert!(a.state.awake && read().contains("screen: false"));
        a.state.agents.get_mut(&PaneId(1)).unwrap().status = AgentStatus::NeedsYou;
        a.dispatch(Action::FocusNext);
        assert!(!a.state.awake);
    }
}
