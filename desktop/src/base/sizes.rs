//! How large text is, and the rows and buttons around it. All of it is whole pixels, and what
//! holds an icon is even: an icon in its middle then lies on whole pixels too. Icons are drawn
//! for three sizes, 14, 18 and 20, at which they are sharp, whatever the zoom.

use std::sync::Mutex;

use crate::base::platform::MAC;

use hefest_core::config::DesktopConfig;

/// Before the first button of the title bar. On macOS: room for the red, yellow and green ones.
pub const TITLE_START: f32 = if MAC { 90. } else { 10. };
/// Minimize, maximize and close on Windows, and the signs on them.
pub const WINDOW_BUTTON: f32 = 46.;
pub const WINDOW_SIGN: f32 = 10.;
/// Where the text of a panel begins.
pub const EDGE: f32 = 14.;
/// Rows light up a little outside of it: from there to their text.
pub const INSET: f32 = 6.;
/// The corners of buttons, fields and rows.
pub const ROUND: f32 = 6.;
/// Between the icons of the bar on the left, and what is left of it in a low window.
pub const RAIL_GAP: f32 = 14.;
pub const RAIL_GAP_LEAST: f32 = 4.;
/// A card on the board: how wide it wants to be, and how wide it gets.
pub const CARD: f32 = 320.;
pub const CARD_MOST: f32 = 460.;

/// How high a line of code is for its letters.
pub const CODE_LINE: f32 = if MAC { 1.5 } else { 1.35 };

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizes {
    pub text: f32,
    /// The names in the title bar and on top of panels, which stand beside larger icons.
    pub title: f32,
    /// Second-rank text.
    pub small: f32,
    pub files: f32,
    pub files_row: f32,
    pub code: f32,
    pub code_row: f32,
    /// Code in lists and popups: as in the editor, whose zoom it does not follow far.
    pub quote: f32,
    pub terminal: f32,
    /// A row of a list or a menu.
    pub row: f32,
    /// A row with a second, smaller line.
    pub tall_row: f32,
    /// Fields and tabs.
    pub control: f32,
    /// Buttons in panels and panes.
    pub button: f32,
    /// A button within a row of a list, a fifth smaller.
    pub row_button: f32,
    /// The strip on top of a panel or a pane.
    pub head: f32,
    /// The title bar's height.
    pub bar: f32,
    /// How wide the bar on the left is, and a button in it.
    pub rail: f32,
    pub rail_button: f32,
    /// Buttons in either.
    pub bar_button: f32,
    /// A line in a field.
    pub line: f32,
    pub mono: &'static str,
}

impl Default for Sizes {
    fn default() -> Self {
        Self::of(&DesktopConfig::default())
    }
}

impl Sizes {
    pub fn of(c: &DesktopConfig) -> Self {
        let zoom = f32::from(
            c.zoom
                .clamp(*DesktopConfig::ZOOM.start(), *DesktopConfig::ZOOM.end()),
        );
        let size = |points: u16| {
            (f32::from(points.clamp(6, 40)) * zoom / 100.)
                .round()
                .max(8.)
        };
        let even = |x: f32| (x / 2.).round() * 2.;
        let (text, files) = (size(c.text_size), size(c.explorer_size));
        let editor = c.editor_zoom.clamp(
            *DesktopConfig::EDITOR_ZOOM.start(),
            *DesktopConfig::EDITOR_ZOOM.end(),
        );
        let written = size(c.editor_size);
        let code = (written * f32::from(editor) / 100.).round().max(6.);
        let small = (text - 1.).max(8.);
        let control = even(text * 2.15).max(28.);
        // One size of button everywhere, with room for the big icons.
        let button = even(text * 2.).max(26.);
        Self {
            text,
            title: text + 2.,
            small,
            files,
            files_row: even(files * 1.7).max(22.),
            code,
            code_row: (code * CODE_LINE).round(),
            quote: written.clamp(text, text + 2.),
            terminal: size(c.terminal_size),
            row: control,
            tall_row: even((text + small) * 1.62 + 8.),
            control,
            button,
            row_button: even(button * 0.8),
            head: control + 10.,
            bar: button + 18.,
            rail: button + 26.,
            rail_button: button + 10.,
            bar_button: button,
            line: even(text * 1.45),
            mono: name(&c.code_font),
        }
    }
}

/// A font's name for as long as the program runs. There are only as many as were ever set.
pub fn name(font: &str) -> &'static str {
    static KNOWN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let font = font.trim();
    if font.is_empty() || font == "Menlo" {
        return if MAC { "Menlo" } else { "Consolas" };
    }
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(name) = known.iter().find(|k| **k == font) {
        return name;
    }
    let name: &'static str = Box::leak(font.to_string().into_boxed_str());
    known.push(name);
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_stays_on_whole_pixels() {
        for zoom in [1, 70, 85, 100, 110, 130, 175, 200, 900] {
            let s = Sizes::of(&DesktopConfig {
                zoom,
                ..Default::default()
            });
            for x in [
                s.text, s.title, s.small, s.files, s.code, s.code_row, s.terminal,
            ] {
                assert_eq!(x, x.round());
            }
            for x in [
                s.row,
                s.files_row,
                s.tall_row,
                s.control,
                s.head,
                s.bar,
                s.rail,
                s.rail_button,
                s.bar_button,
            ] {
                assert_eq!(x % 2., 0., "{zoom}");
                // Room for an icon, and for the text.
                assert!(x >= 22. && x >= s.text * 1.5, "{zoom}");
            }
        }
        // Code and terminals are as large as each other, and stay so.
        for zoom in [70, 100, 130, 200] {
            let s = Sizes::of(&DesktopConfig {
                zoom,
                ..Default::default()
            });
            assert_eq!(s.code, s.terminal);
        }
        // The editor's zoom is for code alone.
        let twelve = DesktopConfig {
            editor_size: 12,
            terminal_size: 12,
            ..Default::default()
        };
        let (plain, large) = (
            Sizes::of(&twelve),
            Sizes::of(&DesktopConfig {
                editor_zoom: 150,
                ..twelve
            }),
        );
        assert_eq!((plain.code, large.code), (12., 18.));
        assert_eq!(large.code_row, (18. * CODE_LINE).round());
        let same = Sizes {
            code: plain.code,
            code_row: plain.code_row,
            ..large
        };
        assert_eq!(same, plain);
        let c = DesktopConfig {
            code_font: " Fira Code ".into(),
            ..Default::default()
        };
        assert_eq!(Sizes::of(&c).mono, "Fira Code");
        assert!(std::ptr::eq(Sizes::of(&c).mono, Sizes::of(&c).mono));
    }
}
