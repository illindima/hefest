//! `config.yaml`: opening it, and following what is saved in it. The app writes to it only
//! when asked: `⌘,` creates it, `⌘+`, `⌘-` and the wheel with `⌘` change the zoom in it, and a
//! theme that is chosen is kept there.

use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use gpui::{Context, ScrollEvent, Window, prelude::*};
use hefest_core::config::desktop::DesktopTheme;
use hefest_core::config::{Config, DesktopConfig, ThemeName};

use crate::base::theme::Theme;
use crate::panes::Item;
use crate::workspace::picker::{Choice, Picker, Source};
use crate::workspace::{Workspace, read_config, read_plugins};

const LOOK: Duration = Duration::from_millis(700);
/// Percent a press of `⌘+` adds.
const STEP: u16 = 10;
/// The wheel changes the zoom many times in a moment: it is written when that is over.
const SETTLED: Duration = Duration::from_millis(400);

/// What `⌘+`, `⌘-` or (`None`) `⌘0` make of a zoom.
pub fn step(now: u16, up: Option<bool>, all: &RangeInclusive<u16>) -> u16 {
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
        let now = self.config.desktop.zoom;
        let to = step(now, up, &DesktopConfig::ZOOM);
        self.config.desktop.zoom = to;
        // Back to how it was is that for all of it.
        let code =
            up.is_none() && std::mem::replace(&mut self.config.desktop.editor_zoom, 100) != 100;
        self.zoomed(code || to != now, format!("Zoom {to} %"), window, cx);
    }

    /// For code and diffs alone, on top of that.
    pub fn zoom_editor(&mut self, up: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.config.desktop.editor_zoom;
        let to = step(now, up, &DesktopConfig::EDITOR_ZOOM);
        self.config.desktop.editor_zoom = to;
        self.zoomed(to != now, format!("Zoom {to} % in the editor"), window, cx);
    }

    /// The wheel with `⌘` held makes everything larger or smaller, wherever the pointer is.
    /// Code and pictures do it themselves: what is under the pointer stays there.
    pub fn wheel_zoom(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let over = self.pane_at(e.position);
        let item = over.and_then(|id| self.groups.get(&id)?.current());
        let own = matches!(
            item,
            Some(Item::Editor(_) | Item::Diff(_) | Item::Preview(_))
        );
        let covered = self.picker.is_some() || self.search.popup.is_some();
        if !e.modifiers.secondary(cx) || own && !covered {
            return;
        }
        cx.stop_propagation();
        if let Some(up) = self.turns.turn(e.delta) {
            self.zoom_by(Some(up), window, cx);
        }
    }

    /// Every theme, with what it looks like. Going through them shows each in the whole window.
    pub fn pick_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = [DesktopTheme::Auto].into_iter();
        let all: Vec<_> = all.chain(ThemeName::ALL.map(DesktopTheme::Is)).collect();
        let now = self.config.desktop.theme;
        let at = all.iter().position(|t| *t == now).unwrap_or(0);
        let choices = all.into_iter().map(|to| {
            let (title, about) = match to {
                DesktopTheme::Auto => ("As the system is", "Hefest Dark or Hefest Light"),
                DesktopTheme::Is(name) => (name.title(), name.about()),
            };
            let choice = Choice::new("theme", title, move |w, window, cx| {
                w.set_theme(to, window, cx);
            });
            let choice = choice
                .detail(about)
                .words(about)
                .look(move |w, window, cx| {
                    w.look_at_theme(to, window, cx);
                });
            let choice = choice.hint(if to == now { "now" } else { "" });
            match to {
                DesktopTheme::Auto => choice,
                DesktopTheme::Is(name) => choice.theme(name),
            }
        });
        let (from, theme) = (Source::Choices(choices.collect()), self.theme);
        let picker = cx.new(|cx| Picker::new("Choose a theme", from, theme, cx).at(at));
        self.show_picker(picker, window, cx);
    }

    /// Only as long as the list is open.
    fn look_at_theme(&mut self, to: DesktopTheme, window: &Window, cx: &mut Context<Self>) {
        self.looking = true;
        let was = std::mem::replace(&mut self.config.desktop.theme, to);
        self.restyle(window, cx);
        self.config.desktop.theme = was;
    }

    /// Nothing was chosen, or it is about to be.
    pub fn end_look(&mut self, window: &Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.looking) {
            self.restyle(window, cx);
        }
    }

    pub fn set_theme(&mut self, to: DesktopTheme, window: &Window, cx: &mut Context<Self>) {
        self.tried("ChooseTheme");
        if self.config.desktop.theme == to {
            return;
        }
        self.config.desktop.theme = to;
        self.restyle(window, cx);
        let new = |text: &str| DesktopConfig::with_theme(text, to);
        self.keep_in_file("The theme", "app.theme", new, cx);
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

    /// The sizes the app comes with, whatever `config.yaml` says until now.
    pub fn default_sizes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keeping_zoom = None;
        self.config.desktop.reset_sizes();
        self.restyle(window, cx);
        self.say("Text is as large as at first".into(), cx);
        let by_hand = "app.text_size, explorer_size, editor_size and terminal_size";
        let new = DesktopConfig::with_default_sizes;
        self.keep_in_file("The size of text", by_hand, new, cx);
    }

    fn keep_zoom(&mut self, cx: &mut Context<Self>) {
        let (zoom, editor) = (self.config.desktop.zoom, self.config.desktop.editor_zoom);
        let new = |text: &str| DesktopConfig::with_zooms(text, zoom, editor);
        self.keep_in_file("The zoom", "app.zoom and app.editor_zoom", new, cx);
    }

    /// Writes one thing to `config.yaml` and leaves the rest of it as it is.
    pub fn keep_in_file(
        &mut self,
        what: &str,
        by_hand: &str,
        change: impl Fn(&str) -> Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.config_file() else {
            return;
        };
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::template().into(),
            Err(e) => return self.warn(format!("Cannot read {}: {e}", file.display()), cx),
        };
        match change(&text) {
            Some(new) if new == text => {}
            Some(new) => {
                if let Err(e) = write(&file, &new) {
                    self.warn(format!("{what} is not kept: {e}"), cx);
                }
            }
            None => self.warn(
                format!("{what} is not kept: set {by_hand} in config.yaml by hand"),
                cx,
            ),
        }
    }

    /// Draws everything again in the colors and sizes that are set.
    pub fn restyle(&mut self, window: &Window, cx: &mut Context<Self>) {
        let theme = Theme::of(window.appearance(), &self.config.desktop);
        self.theme = theme;
        for i in self.items() {
            i.set_theme(theme, cx);
        }
        for (_, git) in self.git.iter() {
            git.set_theme(theme, cx);
        }
        self.search.set_theme(theme, cx);
        if let Some(board) = &self.board {
            board.update(cx, |b, cx| b.set_theme(theme, cx));
        }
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
                config.desktop.zoom = self.config.desktop.zoom;
                config.desktop.editor_zoom = self.config.desktop.editor_zoom;
            }
            let files = self.config.files;
            let layout = std::mem::replace(&mut self.config, config).desktop.layout;
            if files != self.config.files {
                self.relist(cx);
            }
            if layout != self.config.desktop.layout {
                self.layout_changed(window, cx);
            }
            let editor = self.config.editor.clone();
            for e in self.editors() {
                e.update(cx, |e, _| {
                    e.ed.auto_close = editor.auto_close;
                    e.inline = editor.blame;
                });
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
    crate::base::files::write(file, text.as_bytes())
}
