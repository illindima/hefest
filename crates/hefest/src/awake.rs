//! `hefest awake`: keeps the computer awake from any shell, on every system the same way.

use std::ffi::{OsStr, OsString};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use hefest_sys::awake::Awake;

const LOOK: Duration = Duration::from_secs(1);

#[derive(Debug, Default, PartialEq)]
struct Wish {
    screen_off: bool,
    time: Option<Duration>,
    command: Vec<OsString>,
}

impl Wish {
    fn of(words: Vec<OsString>) -> anyhow::Result<Self> {
        let mut wish = Self::default();
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            match word.to_string_lossy().as_ref() {
                "--screen-off" => wish.screen_off = true,
                "--for" => {
                    let time = words
                        .next()
                        .context("--for needs a time, such as 90m or 2h")?;
                    wish.time = Some(time_of(&time)?);
                }
                "--" => wish.command = words.by_ref().collect(),
                other if other.starts_with('-') => {
                    bail!(
                        "unknown argument `{other}`: there are --for TIME, --screen-off and -- COMMAND"
                    )
                }
                _ => wish.command = [word].into_iter().chain(words.by_ref()).collect(),
            }
        }
        if wish.time.is_some() && !wish.command.is_empty() {
            bail!("a time or a command, not both: it stays awake while the command runs");
        }
        Ok(wish)
    }
}

/// `90m`, `2h`, `45s`.
fn time_of(text: &OsStr) -> anyhow::Result<Duration> {
    let text = text.to_string_lossy();
    let wrong = || format!("`{text}` is not a time such as 45s, 90m or 2h");
    let unit = match text.chars().last() {
        Some('s') => 1,
        Some('m') => 60,
        Some('h') => 3600,
        _ => bail!(wrong()),
    };
    let n: u64 = text[..text.len() - 1].parse().with_context(wrong)?;
    let seconds = n
        .checked_mul(unit)
        .filter(|s| (1..=365 * 24 * 3600).contains(s));
    Ok(Duration::from_secs(seconds.with_context(wrong)?))
}

/// `1h 30m`
fn words_of(time: Duration) -> String {
    let s = time.as_secs();
    let parts = [(s / 3600, 'h'), (s / 60 % 60, 'm'), (s % 60, 's')];
    let parts = parts.iter().filter(|p| p.0 > 0);
    let parts: Vec<String> = parts.map(|(n, unit)| format!("{n}{unit}")).collect();
    parts.join(" ")
}

#[allow(clippy::print_stdout)]
pub fn run(words: Vec<OsString>) -> anyhow::Result<()> {
    let wish = Wish::of(words)?;
    let mut awake = Awake::start(!wish.screen_off).context("cannot keep the computer awake")?;
    if let Some((program, args)) = wish.command.split_first() {
        let ended = Command::new(program).args(args).status();
        drop(awake);
        let name = program.to_string_lossy();
        let ended = ended.with_context(|| format!("cannot run {name}"))?;
        if !ended.success() {
            std::process::exit(ended.code().unwrap_or(1));
        }
        return Ok(());
    }
    let screen = match wish.screen_off {
        true => "the screen may turn off",
        false => "the screen stays on",
    };
    let until = match wish.time {
        Some(t) => format!("for {}, or until you press ctrl+c", words_of(t)),
        None => "until you press ctrl+c".into(),
    };
    println!("The computer stays awake {until}; {screen}.");
    let end = wish.time.map(|t| Instant::now() + t);
    loop {
        let left = end.map_or(LOOK, |e| e.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(LOOK));
        if !awake.holds() {
            bail!("the system let go: the computer may sleep again");
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn wish(words: &[&str]) -> anyhow::Result<Wish> {
        Wish::of(words.iter().map(OsString::from).collect())
    }

    #[test]
    fn words_become_a_wish() {
        assert_eq!(wish(&[]).unwrap(), Wish::default());
        let w = wish(&["--screen-off", "--for", "90m"]).unwrap();
        assert!(w.screen_off);
        assert_eq!(w.time, Some(Duration::from_secs(5400)));
        assert_eq!(words_of(Duration::from_secs(5400)), "1h 30m");
        // What follows the command is the command's.
        for words in [&["make", "--for", "x"][..], &["--", "make", "--for", "x"]] {
            assert_eq!(wish(words).unwrap().command, ["make", "--for", "x"]);
        }
        for wrong in [
            &["--for"][..],
            &["--for", "2"],
            &["--for", "0m"],
            &["--for", "é"],
            &["--for", "99999999999999999999h"],
            &["--for", "2h", "make"],
            &["--screen"],
        ] {
            wish(wrong).unwrap_err();
        }
    }
}
