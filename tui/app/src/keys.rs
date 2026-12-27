//! `hefest keys`: shows every key, paste and mouse event as Hefest reads it. For finding out
//! what a terminal sends: whether `cmd+z` reaches programs at all, whether `ctrl+shift+b`
//! differs from `ctrl+b`, what `option+left` arrives as. `esc` twice quits.

use std::io::{self, Write};

use hefest_core::model::input::{InputEvent, MouseKind};
use hefest_core::{Key, KeyCode};
use hefest_sys::TerminalGuard;
use hefest_sys::terminal::TerminalOptions;

/// One line describing `event`; None for events not worth a line (plain mouse moves).
fn describe(event: &InputEvent) -> Option<String> {
    Some(match event {
        InputEvent::Key(key) => format!("key    {key}"),
        InputEvent::Paste(text) => {
            let shown: String = text.chars().take(40).collect();
            let more = if text.chars().count() > 40 { "…" } else { "" };
            format!(
                "paste  {} chars: {:?}{more}  (the terminal pasted its clipboard)",
                text.chars().count(),
                shown
            )
        }
        InputEvent::Mouse(m) if m.kind == MouseKind::Moved => return None,
        InputEvent::Mouse(m) => format!("mouse  {:?} at {},{} {:?}", m.kind, m.x, m.y, m.mods),
        InputEvent::Resize { width, height } => format!("resize {width}×{height}"),
        other => format!("{other:?}"),
    })
}

fn is_esc(event: &InputEvent) -> bool {
    matches!(event, InputEvent::Key(Key { code: KeyCode::Esc, mods }) if *mods == Default::default())
}

pub fn run(full_keyboard: bool, use_cmd: bool) -> anyhow::Result<()> {
    let _guard = TerminalGuard::enter(TerminalOptions {
        mouse: true,
        kitty_keyboard: full_keyboard,
    })?;
    let mut out = io::stdout();
    let header = [
        "hefest keys: press keys to see what Hefest receives. esc twice quits.".to_string(),
        format!(
            "keyboard protocol: {} · main modifier: {}",
            if full_keyboard {
                "on (every key reported exactly)"
            } else {
                "off (ctrl+shift+letter arrives as ctrl+letter; cmd never arrives)"
            },
            if use_cmd { "cmd" } else { "ctrl" }
        ),
        "nothing printed for a key: the terminal kept it (a menu shortcut, for example).".into(),
        String::new(),
    ];
    for line in header {
        write!(out, "{line}\r\n")?;
    }
    out.flush()?;
    let mut escapes = 0;
    loop {
        let Some(event) = hefest_sys::input::translate(crossterm::event::read()?) else {
            continue;
        };
        if let Some(line) = describe(&event) {
            write!(out, "{line}\r\n")?;
            out.flush()?;
        }
        if is_esc(&event) {
            escapes += 1;
            if escapes == 2 {
                return Ok(());
            }
        } else {
            escapes = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_core::model::input::{Mouse, MouseButton};

    #[test]
    fn events_read_plainly() {
        let key = Key::parse("cmd+z").unwrap();
        assert_eq!(describe(&InputEvent::Key(key)).unwrap(), "key    cmd+z");
        let paste = describe(&InputEvent::Paste("hello".into())).unwrap();
        assert!(paste.starts_with("paste  5 chars: \"hello\""), "{paste}");
        let moved = Mouse {
            kind: MouseKind::Moved,
            x: 1,
            y: 2,
            mods: Default::default(),
        };
        assert_eq!(describe(&InputEvent::Mouse(moved)), None);
        let click = Mouse {
            kind: MouseKind::Down(MouseButton::Left),
            ..moved
        };
        assert!(
            describe(&InputEvent::Mouse(click))
                .unwrap()
                .starts_with("mouse")
        );
        assert!(is_esc(&InputEvent::Key(Key::plain(KeyCode::Esc))));
        assert!(!is_esc(&InputEvent::Key(Key::parse("shift+esc").unwrap())));
    }
}
