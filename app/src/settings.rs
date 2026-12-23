//! `config.yaml`: opening it, and following what is saved in it. The app writes to it only
//! when asked: `⌘,` creates it, and `⌘+` and `⌘-` change the zoom in it.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use gpui::{Context, Window};
use hefest_core::config::{Config, MacConfig};

use crate::theme::Theme;
use crate::workspace::{Workspace, read_config, read_plugins};

const LOOK: Duration = Duration::from_millis(700);
/// Percent a press of `⌘+` adds.
const STEP: u16 = 10;

impl Workspace {
    fn config_file(&self) -> Option<PathBuf> {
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
        let (now, all) = (self.config.mac.zoom, MacConfig::ZOOM);
        let to = match up {
            None => 100,
            Some(true) => now.saturating_add(STEP),
            Some(false) => now.saturating_sub(STEP),
        }
        .clamp(*all.start(), *all.end());
        self.config.mac.zoom = to;
        self.restyle(window, cx);
        self.say_only("Zoom ", format!("Zoom {to} %"), cx);
        // Kept for the next start; other windows follow it too.
        let Some(file) = self.config_file().filter(|_| to != now) else {
            return;
        };
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::template().into(),
            Err(e) => return self.warn(format!("Cannot read {}: {e}", file.display()), cx),
        };
        match MacConfig::with_zoom(&text, to) {
            Some(new) => {
                if let Err(e) = write(&file, &new) {
                    self.warn(format!("Cannot keep the zoom: {e}"), cx);
                }
            }
            None => self.warn(
                "The zoom is not kept: set app.zoom in config.yaml by hand".into(),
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
        self.git.set_theme(theme, cx);
        self.search.set_theme(theme, cx);
        self.brain.set_theme(theme, cx);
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
