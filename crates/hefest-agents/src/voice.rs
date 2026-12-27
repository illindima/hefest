//! The agents' own voice modes. Each program listens by itself, with the user's account and
//! settings; Hefest presses the keys for it, and reads from its screen whether it hears.
//!
//! | Program | Dictating | A spoken conversation |
//! |---|---|---|
//! | Claude Code | `/voice hold`, then a held key; `/voice tap`, a key twice | made of its dictation, see [`crate::chat`] |
//! | Codex | | `F8` |
//! | Copilot | `ctrl+x v` | |
//! | Kiro | a held space | |

use std::path::{Path, PathBuf};

use hefest_core::{Key, KeyCode, Mods};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// What is said becomes text in the prompt.
    Dictate,
    /// Talking with the agent, which answers aloud.
    Call,
}

/// What a program can do by itself.
pub fn kinds(program: &str) -> &'static [Kind] {
    match program {
        "claude" => &[Kind::Dictate, Kind::Call],
        "codex" => &[Kind::Call],
        "copilot" | "kiro" => &[Kind::Dictate],
        _ => &[],
    }
}

/// How something is said to a program.
#[derive(Debug, Clone, PartialEq)]
pub enum Press {
    /// Pressed again and again for as long as one talks, as a held key is.
    Hold(Key),
    Keys(Vec<Key>),
    /// A line for its empty prompt, sent with Enter.
    Line(&'static str),
    Nothing,
}

/// How Claude Code is set.
#[derive(Debug, Clone, PartialEq)]
pub struct Claude {
    pub on: bool,
    /// A tap starts and a tap sends, in place of a held key.
    pub tap: bool,
    pub key: Key,
}

fn space() -> Key {
    Key::new(KeyCode::Char(' '), Mods::NONE)
}

impl Default for Claude {
    fn default() -> Self {
        Self {
            on: false,
            tap: false,
            key: space(),
        }
    }
}

/// The folder of Claude Code's settings.
pub fn claude_dir() -> Option<PathBuf> {
    let moved = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let home = || Some(std::env::home_dir()?.join(".claude"));
    moved.filter(|p| p.is_absolute()).or_else(home)
}

impl Claude {
    /// What the user chose, by `/voice` or by hand. Only read.
    pub fn read(dir: &Path) -> Self {
        let json = |name: &str| -> Option<Value> {
            serde_json::from_slice(&std::fs::read(dir.join(name)).ok()?).ok()
        };
        let settings = json("settings.json").unwrap_or_default();
        let voice = &settings["voice"];
        let old = settings["voiceEnabled"].as_bool();
        Self {
            on: voice["enabled"].as_bool().or(old).unwrap_or(false),
            tap: voice["mode"] == "tap",
            key: json("keybindings.json")
                .and_then(|k| talk_key(&k))
                .unwrap_or(space()),
        }
    }
}

/// The key the user gave to talking.
fn talk_key(bindings: &Value) -> Option<Key> {
    let all = bindings["bindings"].as_array()?.iter();
    let chat = all.filter(|b| b["context"] == "Chat" || b["context"] == "Global");
    let mut keys = chat.filter_map(|b| b["bindings"].as_object()).flatten();
    let (name, _) = keys.find(|(_, what)| *what == "voice:pushToTalk")?;
    let name = name.replace("meta+", "alt+").replace("option+", "alt+");
    Key::parse(&name.replace("opt+", "alt+")).ok()
}

pub fn start(program: &str, kind: Kind, claude: &Claude) -> Press {
    match (program, kind) {
        // It has calls of its own for a few accounts. To all others `/voice call` says "Unknown mode".
        // Asks for the microphone, too, if it has to.
        ("claude", _) if !claude.on => Press::Line("/voice hold"),
        ("claude", _) if claude.tap => Press::Keys(vec![claude.key]),
        ("claude", _) => Press::Hold(claude.key),
        ("kiro", Kind::Dictate) => Press::Hold(space()),
        _ => other(program, kind),
    }
}

pub fn stop(program: &str, kind: Kind, claude: &Claude) -> Press {
    match (program, kind) {
        ("claude", _) if claude.tap => Press::Keys(vec![claude.key]),
        _ => other(program, kind),
    }
}

/// Those where the same keys start and stop.
fn other(program: &str, kind: Kind) -> Press {
    let ctrl_x = Key::new(KeyCode::Char('x'), Mods::CTRL);
    match (program, kind) {
        ("codex", Kind::Call) => Press::Keys(vec![Key::new(KeyCode::F(8), Mods::NONE)]),
        ("copilot", Kind::Dictate) => {
            Press::Keys(vec![ctrl_x, Key::new(KeyCode::Char('v'), Mods::NONE)])
        }
        _ => Press::Nothing,
    }
}

/// What the screen says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// Nothing.
    No,
    Starting,
    Listening,
    /// The last words are being written.
    Writing,
    /// It ended, or cannot be, and why in the program's words.
    Over(String),
}

/// Whether the screen of a program shows what it hears. Of the others Hefest only knows what
/// it pressed itself.
pub fn shows(program: &str) -> bool {
    program == "claude"
}

/// Claude Code's dictation, from the lines around its prompt: those further up are talk.
pub fn dictation(screen: &str, cursor: usize) -> Seen {
    let near = screen.lines().skip(cursor.saturating_sub(2));
    let near = near.collect::<Vec<_>>().join("\n").to_lowercase();
    let has = |what: &str| near.contains(what);
    if has("keep holding") {
        Seen::Starting
    } else if has("listening…") || has("tap to send") {
        Seen::Listening
    } else if has("transcribing…") {
        Seen::Writing
    } else {
        Seen::No
    }
}

/// What Claude Code answers to `/voice` in this order on the screen. It may be from before:
/// compare with what was there.
pub fn answers(screen: &str) -> Vec<(bool, String)> {
    const ON: [&str; 1] = ["Turned on voice mode"];
    const OFF: [&str; 7] = [
        "Unknown mode",
        "Voice mode ",
        "/voice needs ",
        "voice mode needs ",
        "Can't change voice mode",
        "Microphone access is denied",
        "No audio recording tool",
    ];
    let line = |l: &str| {
        // Without its bullet.
        let l = l.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '/');
        let any = |all: &[&str]| all.iter().any(|a| l.starts_with(a));
        (any(&ON), any(&OFF), l.trim().to_string())
    };
    let known = screen.lines().map(line).filter(|(on, off, _)| *on || *off);
    known.map(|(on, _, l)| (on, l)).collect()
}

/// The newest answer, if it came after `before` was read.
pub fn newest(before: &[(bool, String)], now: &[(bool, String)]) -> Option<(bool, String)> {
    // Scrolling takes away from the front.
    let old = before.ends_with(now);
    now.last().filter(|_| !old).cloned()
}

/// Only the letters of what is in Claude Code's prompt, words that are still being heard among
/// them. Its cursor dances to the voice, so the rest does not count.
pub fn spoken(screen: &str) -> String {
    let lines: Vec<&str> = screen.lines().collect();
    let Some(at) = lines.iter().rposition(|l| l.trim_start().starts_with('❯')) else {
        return String::new();
    };
    let own = lines[at..].iter();
    let own = own.take_while(|l| !l.trim_start().starts_with('─'));
    own.flat_map(|l| l.chars())
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Whether nothing is typed in Claude Code's prompt. `left` and `right`: its line beside the
/// cursor, without what is only a hint.
pub fn empty_prompt(left: &str, right: &str) -> bool {
    matches!(left.trim(), "❯" | ">") && right.trim().is_empty()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn claude_is_used_the_way_it_is_set() {
        let dir = std::env::temp_dir().join(format!("hefest-voice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let set = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        let c = Claude::read(&dir);
        assert_eq!(c, Claude::default());
        // Off: it is turned on first.
        assert_eq!(
            start("claude", Kind::Dictate, &c),
            Press::Line("/voice hold")
        );
        set("settings.json", r#"{"voice": {"enabled": true}}"#);
        let c = Claude::read(&dir);
        assert_eq!(start("claude", Kind::Dictate, &c), Press::Hold(space()));
        assert_eq!(stop("claude", Kind::Dictate, &c), Press::Nothing);
        set(
            "settings.json",
            r#"{"voice": {"enabled": true, "mode": "tap"}}"#,
        );
        set(
            "keybindings.json",
            r#"{"bindings": [{"context": "Chat", "bindings": {"space": null, "meta+k": "voice:pushToTalk"}}]}"#,
        );
        let c = Claude::read(&dir);
        let k = Press::Keys(vec![Key::new(KeyCode::Char('k'), Mods::ALT)]);
        assert_eq!(start("claude", Kind::Dictate, &c), k);
        assert_eq!(stop("claude", Kind::Dictate, &c), k);
        set("settings.json", r#"{"voiceEnabled": true}"#);
        assert!(Claude::read(&dir).on);
        set("settings.json", "not json");
        assert!(!Claude::read(&dir).on);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_kind_can_be_started_and_ended() {
        let c = Claude::default();
        for program in ["claude", "codex", "copilot", "kiro"] {
            for kind in kinds(program) {
                assert_ne!(start(program, *kind, &c), Press::Nothing, "{program}");
                let held = matches!(start(program, *kind, &c), Press::Hold(_));
                let off = program == "claude";
                assert!(held || off || stop(program, *kind, &c) != Press::Nothing);
            }
        }
        assert!(kinds("my-agent").is_empty());
    }

    #[test]
    fn the_screen_says_whether_it_hears() {
        let screen = "● You said: listening… is a word\n\n\n────\n❯ fix the\n────\n  listening…";
        assert_eq!(dictation(screen, 4), Seen::Listening);
        assert_eq!(
            dictation("● listening…\n\n\n\n────\n❯ \n────\n", 5),
            Seen::No
        );
        assert_eq!(dictation("❯ \n───\n  keep holding…", 0), Seen::Starting);
        assert_eq!(
            dictation("❯ \n───\n ● REC · tap to send", 0),
            Seen::Listening
        );
    }

    #[test]
    fn only_a_new_answer_counts() {
        let no = "Unknown mode: \"call\". Use hold, tap, or off.";
        let before = answers(&format!("  ⎿  {no}\n\n❯ "));
        assert_eq!(before, [(false, no.to_string())]);
        assert_eq!(newest(&before, &before), None);
        let now = answers(&format!("  ⎿  {no}\n  ⎿  Turned on voice mode (hold).\n❯ "));
        assert!(newest(&before, &now).unwrap().0);
        // The oldest scrolled away.
        assert_eq!(newest(&now, &now[1..]), None);
        assert_eq!(newest(&now, &[]), None);
        let no = answers("∷ /voice needs a Claude subscription. This session uses a key.");
        assert!(!no[0].0 && no[0].1.starts_with("/voice needs"));
        // What was typed is no answer.
        assert!(answers("❯ /voice hold").is_empty());
    }

    #[test]
    fn what_is_said_is_read_from_the_prompt() {
        let screen =
            "❯ old request\n\n● Done.\n────\n❯ fix the ▃\n  rounding, please▁\n────\n  listening…";
        assert_eq!(spoken(screen), "fixtheroundingplease");
        assert_eq!(spoken("────\n❯ ▅\n────\n  listening…"), "");
        assert_eq!(spoken("no prompt"), "");
    }

    #[test]
    fn a_line_goes_into_an_empty_prompt_only() {
        assert!(empty_prompt("❯ ", ""));
        assert!(!empty_prompt("❯ hello", ""));
        assert!(!empty_prompt("❯ ", "hello"));
        assert!(!empty_prompt("! ls", "") && !empty_prompt("", ""));
    }
}
