//! Keeps the computer awake while an agent works, or while the window is open (`awake:`).

use gpui::prelude::*;
use gpui::{Context, IntoElement, px};
use hefest_core::config::AwakeWhen;
use hefest_sys::awake::{Awake, Keeper, keep_setting};

use crate::picker::Choice;
use crate::ui::{icon, tip};
use crate::workspace::Workspace;

/// Tests do not keep the computer awake.
pub fn keeper() -> Keeper {
    Keeper::new(match cfg!(test) {
        true => Awake::pretend,
        false => Awake::start,
    })
}

impl Workspace {
    /// Follows the settings and what the agents do.
    pub fn stay_awake(&mut self, cx: &mut Context<Self>) {
        let was = self.awake.holds();
        let want = self.config.awake.wants(self.agents.working() > 0);
        if let Err(e) = self.awake.keep(want) {
            self.warn(e, cx);
        } else if was != self.awake.holds() {
            cx.notify();
        }
    }

    pub fn set_awake(&mut self, when: AwakeWhen, cx: &mut Context<Self>) {
        self.config.awake.when = when;
        self.awake_changed(cx);
    }

    pub fn toggle_awake_screen(&mut self, cx: &mut Context<Self>) {
        self.config.awake.screen = !self.config.awake.screen;
        self.awake_changed(cx);
    }

    fn awake_changed(&mut self, cx: &mut Context<Self>) {
        let awake = self.config.awake;
        // Other windows follow the file.
        let kept = self.config_file().map(|f| keep_setting(&f, awake));
        self.say_only("The computer ", awake.said(), cx);
        if let Some(Err(e)) = kept {
            self.warn(format!("Only until Hefest ends: {e}"), cx);
        }
        cx.notify();
    }

    fn awake_menu(&self) -> Vec<Choice> {
        let now = self.config.awake;
        let sign = |on| if on { "done" } else { "todo" };
        let when = |when: AwakeWhen| {
            Choice::new(sign(now.when == when), when.title(), move |w, _, cx| {
                w.set_awake(when, cx);
            })
        };
        let mut menu: Vec<Choice> = AwakeWhen::ALL.map(when).into();
        let screen = match now.screen {
            true => "Let the screen turn off and lock",
            false => "Keep the screen on too",
        };
        menu.push(Choice::new("eye", screen, |w, _, cx| {
            w.toggle_awake_screen(cx);
        }));
        menu
    }

    /// Orange while it keeps the computer awake.
    pub fn awake_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let color = if self.awake.holds() { t.ember } else { t.dim };
        let about = match (self.awake.holds(), self.config.awake.when) {
            (true, _) => "The computer is kept awake",
            (false, AwakeWhen::Off) => "Keep the computer awake",
            (false, _) => "It stays awake once an agent works",
        };
        crate::ui::bare_button("awake", t)
            .debug_selector(|| "awake".into())
            .size(px(t.size.bar_button))
            .ml_1()
            .child(icon("cup-big", color))
            // It would cover the menu.
            .when(self.menu.is_none(), |d| d.tooltip(tip(about, "", t)))
            .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                let at = gpui::point(e.position().x, px(this.theme.size.bar - 4.));
                this.open_menu(at, this.awake_menu(), cx);
            }))
    }
}
