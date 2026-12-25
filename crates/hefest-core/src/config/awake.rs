//! `awake:` in `config.yaml`: when the computer is kept from going to sleep by itself.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AwakeConfig {
    pub when: AwakeWhen,
    /// The screen stays on, too. A computer whose screen is on does not lock itself.
    pub screen: bool,
}

impl Default for AwakeConfig {
    fn default() -> Self {
        Self {
            when: AwakeWhen::Off,
            screen: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwakeWhen {
    #[default]
    Off,
    /// While an agent works.
    Agents,
    /// While Hefest is open.
    Open,
}

impl AwakeWhen {
    pub const ALL: [Self; 3] = [Self::Off, Self::Agents, Self::Open];

    pub fn title(self) -> &'static str {
        match self {
            Self::Off => "Let the computer sleep",
            Self::Agents => "Stay awake while an agent works",
            Self::Open => "Stay awake while Hefest is open",
        }
    }

    fn written(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Agents => "agents",
            Self::Open => "open",
        }
    }
}

impl AwakeConfig {
    /// Whether to keep the computer awake now, and if so, whether its screen, too.
    pub fn wants(self, agents_work: bool) -> Option<bool> {
        let now = match self.when {
            AwakeWhen::Off => false,
            AwakeWhen::Agents => agents_work,
            AwakeWhen::Open => true,
        };
        now.then_some(self.screen)
    }

    /// What is so from now on, in a sentence.
    pub fn said(self) -> String {
        let screen = match self.screen {
            true => "with the screen on",
            false => "but the screen may turn off and lock",
        };
        match self.when {
            AwakeWhen::Off => "The computer goes to sleep as it always does".into(),
            AwakeWhen::Agents => format!("The computer stays awake while an agent works, {screen}"),
            AwakeWhen::Open => format!("The computer stays awake while Hefest is open, {screen}"),
        }
    }

    /// `text`, a `config.yaml`, with this in it. All else stays as written. `None`: it is
    /// written in a way this cannot change.
    pub fn written(self, text: &str) -> Option<String> {
        let was = super::Config::from_yaml(text).ok()?.0.awake;
        let mut text = text.to_string();
        if was.screen != self.screen {
            let value = self.screen.to_string();
            text = super::edit::set(&text, &["awake"], "screen", &value, |c| {
                c.awake.screen = self.screen;
            })?;
        }
        if was.when != self.when {
            text = super::edit::set(&text, &["awake"], "when", self.when.written(), |c| {
                c.awake.when = self.when;
            })?;
        }
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::Config;
    use super::*;

    #[test]
    fn awake_only_when_there_is_a_reason() {
        let of = |when, screen| AwakeConfig { when, screen };
        assert_eq!(AwakeConfig::default().wants(true), None);
        assert_eq!(of(AwakeWhen::Agents, true).wants(false), None);
        assert_eq!(of(AwakeWhen::Agents, true).wants(true), Some(true));
        assert_eq!(of(AwakeWhen::Open, false).wants(false), Some(false));
    }

    #[test]
    fn it_is_written_into_the_settings() {
        for when in AwakeWhen::ALL {
            for screen in [true, false] {
                let awake = AwakeConfig { when, screen };
                for text in [Config::template(), "", "ui:\n  theme: light\n", "awake:\n"] {
                    let new = awake.written(text).unwrap();
                    let read = Config::from_yaml(&new).unwrap().0;
                    assert_eq!(read.awake, awake, "{new}");
                    assert!(new.contains("theme: light") == text.contains("theme: light"));
                }
            }
        }
        let on = AwakeConfig {
            when: AwakeWhen::Agents,
            screen: true,
        };
        let new = on.written(Config::template()).unwrap();
        assert!(new.contains("\n  when: agents         # off"), "{new}");
        assert_eq!(on.written("awake: {when: off}\n"), None);
    }
}
