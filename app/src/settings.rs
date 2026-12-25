//! `config.yaml`: opening it, and following what is saved in it. The app writes to it only
//! when asked: `⌘,` creates it, and `⌘+`, `⌘-` and the wheel with `⌘` change the zoom in it.

use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use gpui::{Context, ScrollDelta, Window};
use hefest_core::config::{Config, MacConfig};

use crate::platform::MAC;
use crate::theme::Theme;
use crate::workspace::{Workspace, read_config, read_plugins};

const LOOK: Duration = Duration::from_millis(700);
/// Percent a press of `⌘+` adds.
const STEP: u16 = 10;
/// The wheel changes the zoom many times in a moment: it is written when that is over.
const SETTLED: Duration = Duration::from_millis(400);
/// How far fingers move on a trackpad for one step of the zoom, in pixels.
const PULL: f32 = 40.;

/// Turns of the wheel with `⌘` held, as steps of the zoom.
#[derive(Debug, Default)]
pub struct Turns(f32);

impl Turns {
    /// `Some(true)`: larger. At most one step for one event, however fast it goes.
    pub fn turn(&mut self, delta: ScrollDelta) -> Option<bool> {
        let part = match delta {
            // A slow notch can be a tenth of a line on macOS, where each comes alone. On
            // Windows it is a line or more, and fine wheels send parts of it.
            ScrollDelta::Lines(d) if MAC && d.y != 0. => d.y.signum(),
            ScrollDelta::Lines(d) => d.y.clamp(-1., 1.),
            ScrollDelta::Pixels(d) => (f32::from(d.y) / PULL).clamp(-1., 1.),
        };
        if part * self.0 < 0. {
            self.0 = 0.;
        }
        self.0 += part;
        // A little less than one: three thirds may not make a whole.
        let up = (self.0.abs() > 0.99).then_some(self.0 > 0.)?;
        self.0 = 0.;
        Some(up)
    }
}

/// What `⌘+`, `⌘-` or (`None`) `⌘0` make of a zoom.
fn step(now: u16, up: Option<bool>, all: &RangeInclusive<u16>) -> u16 {
    match up {
        None => 100,
        Some(true) => now.saturating_add(STEP),
        Some(false) => now.saturating_sub(STEP),
    }
    .clamp(*all.start(), *all.end())
}

impl Workspace {
    pub fn config_file(&self) -> Option<PathBuf> {
        Some(self.paths.as_ref()?.config_file())
    }

    /// Opens the settings to edit, with every one listed the first time.
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.config_file() else {
            return self.warn("There is no home folder to keep settings in".into(), cx);
        };
        if !file.exists()
            && let Err(e) = write(&file, Config::template())
        {
            return self.warn(format!("Cannot create {}: {e}", file.display()), cx);
        }
        self.open_file(&file, window, cx);
    }

    /// `None`: back to 100 %.
    pub fn zoom_by(&mut self, up: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.config.mac.zoom;
        let to = step(now, up, &MacConfig::ZOOM);
        self.config.mac.zoom = to;
        self.zoomed(to != now, format!("Zoom {to} %"), window, cx);
    }

    /// The same for code and diffs alone.
    pub fn zoom_editor(&mut self, up: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.config.mac.editor_zoom;
        let to = step(now, up, &MacConfig::EDITOR_ZOOM);
        self.config.mac.editor_zoom = to;
        self.zoomed(to != now, format!("Zoom {to} % in the editor"), window, cx);
    }

    fn zoomed(&mut self, new: bool, say: String, window: &mut Window, cx: &mut Context<Self>) {
        self.say_only("Zoom ", say, cx);
        if !new {
            return;
        }
        self.restyle(window, cx);
        // Kept for the next start; other windows follow it too.
        self.keeping_zoom = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLED).await;
            let _ = this.update(cx, |this, cx| {
                this.keep_zoom(cx);
                this.keeping_zoom = None;
            });
        }));
    }

    fn keep_zoom(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.config_file() else {
            return;
        };
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::template().into(),
            Err(e) => return self.warn(format!("Cannot read {}: {e}", file.display()), cx),
        };
        let mac = &self.config.mac;
        match MacConfig::with_zooms(&text, mac.zoom, mac.editor_zoom) {
            Some(new) if new == text => {}
            Some(new) => {
                if let Err(e) = write(&file, &new) {
                    self.warn(format!("Cannot keep the zoom: {e}"), cx);
                }
            }
            None => self.warn(
                "The zoom is not kept: set app.zoom and app.editor_zoom in config.yaml by hand"
                    .into(),
                cx,
            ),
        }
    }

    /// Draws everything again in the colors and sizes that are set.
    pub fn restyle(&mut self, window: &Window, cx: &mut Context<Self>) {
        let theme = Theme::of(window.appearance(), &self.config.mac);
        self.theme = theme;
        for i in self.items() {
            i.set_theme(theme, cx);
        }
        for (_, git) in self.git.iter() {
            git.set_theme(theme, cx);
        }
        self.search.set_theme(theme, cx);
        self.brain.set_theme(theme, cx);
        self.tickets.set_theme(theme, cx);
        if let Some((picker, ..)) = &self.picker {
            picker.update(cx, |p, cx| p.set_theme(theme, cx));
        }
        cx.notify();
    }

    /// Reads the settings again whenever the file changes.
    pub fn follow_settings(&self, window: &Window, cx: &mut Context<Self>) {
        let Some(file) = self.config_file() else {
            return;
        };
        let data = self.paths.as_ref().map(|p| p.data_dir.clone());
        // A plugin that is added, updated or removed changes its folder, too.
        let plugins = hefest_plugins::folder(&data.unwrap_or_default());
        let changed = |f: &PathBuf| -> Option<SystemTime> { f.metadata().ok()?.modified().ok() };
        let stamp = move || (changed(&file), changed(&plugins));
        let mut last = stamp();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let now = stamp();
                if now == last {
                    continue;
                }
                last = now;
                let read = this.update_in(cx, |this, window, cx| this.read_settings(window, cx));
                if read.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn read_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (config, problem) = read_config(self.paths.as_ref());
        // A file that cannot be read changes nothing.
        if let Some(mut config) = config {
            let (plugins, wrong) = read_plugins(self.paths.as_ref(), &mut config);
            self.plugins = plugins;
            self.started.any.set(None);
            if let Some(wrong) = wrong {
                self.warn(wrong, cx);
            }
            if self.keeping_zoom.is_some() {
                // Newer than the file, which gets it in a moment.
                config.mac.zoom = self.config.mac.zoom;
                config.mac.editor_zoom = self.config.mac.editor_zoom;
            }
            self.config = config;
            let auto_close = self.config.editor.auto_close;
            for e in self.editors() {
                e.update(cx, |e, _| e.ed.auto_close = auto_close);
            }
            self.restyle(window, cx);
            self.restyle_diffs(cx);
        }
        if let Some(problem) = problem {
            self.warn(problem, cx);
        }
    }
}

fn write(file: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    crate::files::write(file, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    #[test]
    fn the_wheel_zooms_a_step_at_a_time() {
        let mut turns = Turns::default();
        let lines = |y| ScrollDelta::Lines(point(0., y));
        assert_eq!(turns.turn(lines(3.)), Some(true));
        assert_eq!(turns.turn(lines(-3.)), Some(false));
        // A trackpad has to go some way, and turning back starts again.
        let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
        let mut went = |all: &[f32]| -> Vec<Option<bool>> {
            all.iter().map(|y| turns.turn(pixels(*y))).collect()
        };
        assert_eq!(went(&[15., 15., 15.]), [None, None, Some(true)]);
        assert_eq!(went(&[30., -15., -30.]), [None, None, Some(false)]);
        assert_eq!(went(&[900., 0.]), [Some(true), None]);
    }
}
