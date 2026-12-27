//! What somebody wants to say about a problem, and how it gets to those who make Hefest: to
//! the server of this build, or else as an issue on GitHub that a browser opens, filled in.
//!
//! Nothing is sent by itself, and everything that would be is shown first. Paths of the
//! user's, names, addresses and what looks like a password are taken out before that.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};

use crate::{REPO, server};

/// Lines of the log that go along, when they do.
const LINES: usize = 120;
/// GitHub refuses longer addresses.
const LONGEST: usize = 7000;
const CRASH: &str = "crash.txt";
/// One that was told, and may still be reported.
const TOLD: &str = "crash-last.txt";
/// After so long it has nothing to do with what somebody writes about.
const OLD: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub kind: &'static str,
    pub text: String,
    /// How to answer, if they want an answer.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reply: String,
    pub version: String,
    /// `app` or `terminal`.
    pub part: &'static str,
    pub system: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crash: Option<String>,
}

/// macOS 26.3, aarch64. Asked once: a program has to be run for it.
fn system() -> String {
    static SYSTEM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SYSTEM.get_or_init(ask_system).clone()
}

fn ask_system() -> String {
    let name = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let version = (name == "macOS").then(|| {
        let mut cmd = hefest_sys::process::background_command("/usr/bin/sw_vers");
        crate::run(cmd.arg("-productVersion")).ok()
    });
    let version = version.flatten().map(|v| format!(" {v}"));
    let arch = std::env::consts::ARCH;
    format!("{name}{}, {arch}", version.unwrap_or_default())
}

impl Report {
    pub fn new(part: &'static str, version: &str, text: &str) -> Self {
        Self {
            kind: "problem",
            text: text.trim().to_string(),
            version: version.to_string(),
            part,
            system: system(),
            ..Self::default()
        }
    }

    /// All of it, as it is sent.
    pub fn shown(&self) -> String {
        let mut s = format!("Hefest {} ({}), {}\n", self.version, self.part, self.system);
        if !self.reply.is_empty() {
            s.push_str(&format!("Answer to: {}\n", self.reply));
        }
        s.push_str(&format!("\n{}\n", self.text));
        for (title, text) in [("Crash", &self.crash), ("Log", &self.log)] {
            if let Some(text) = text {
                s.push_str(&format!("\n{title}:\n{}\n", text.trim_end()));
            }
        }
        s
    }

    /// A new issue with this in it. What is too long is left out, from the log first.
    pub fn issue(&self) -> String {
        let title = self.text.lines().next().unwrap_or("A problem");
        let title: String = title.chars().take(80).collect();
        let start = format!(
            "https://github.com/{REPO}/issues/new?title={}&body=",
            hefest_sys::encoded(&title)
        );
        // Issues are public: no address to answer to.
        let mut open = Self {
            reply: String::new(),
            ..self.clone()
        };
        let fits = |open: &Self| {
            let body = hefest_sys::encoded(&open.shown());
            (start.len() + body.len() <= LONGEST).then_some(body)
        };
        if fits(&open).is_none() {
            open.log = None;
        }
        // Where it happened is said first, so the rest can go before what the user wrote.
        while fits(&open).is_none() && open.crash.is_some() {
            open.crash = open.crash.as_deref().and_then(shorter);
        }
        while fits(&open).is_none() && !open.text.is_empty() {
            open.text = shorter(&open.text).unwrap_or_default();
        }
        let body = fits(&open).unwrap_or_default();
        start + &body
    }

    /// Sends it to the server; the number it has there.
    pub fn send(&self) -> anyhow::Result<String> {
        #[derive(Deserialize)]
        struct Kept {
            id: String,
        }
        let server = server::ours().context("this build of Hefest has no server")?;
        let mut child = server
            .curl()
            .args([
                "--retry",
                "0",
                "--max-time",
                "30",
                "-H",
                "content-type: application/json",
            ])
            .args(["--data-binary", "@-"])
            .arg(server.address("reports"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("running curl (is it installed?)")?;
        if let Some(mut input) = child.stdin.take() {
            input.write_all(&serde_json::to_vec(self)?)?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            if said.contains("error: 429") {
                bail!("the server has too many reports just now; try again later");
            }
            bail!("{}", said.trim());
        }
        let kept: Kept = serde_json::from_slice(&out.stdout).context("reading the answer")?;
        Ok(kept
            .id
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect())
    }
}

/// The first three quarters of it, or nothing.
fn shorter(text: &str) -> Option<String> {
    let keep = text.chars().count() * 3 / 4;
    (keep > 0).then(|| text.chars().take(keep).collect())
}

/// Whether reports go to a server. Else they become an issue on GitHub, which is public.
pub fn has_server() -> bool {
    server::ours().is_some()
}

/// `text` without what says who somebody is or lets others in.
pub fn clean(text: &str) -> String {
    let home = std::env::home_dir().map(|h| h.to_string_lossy().into_owned());
    clean_for(text, home.as_deref().unwrap_or_default())
}

fn clean_for(text: &str, home: &str) -> String {
    let mut text = text.to_string();
    let name = home.rsplit(['/', '\\']).next().unwrap_or_default();
    if home.len() > 3 {
        text = text.replace(home, "~");
        // As Rust prints it.
        text = text.replace(&home.replace('\\', "\\\\"), "~");
    }
    let of_word = |c: char| c.is_alphanumeric() || "@._+-=~%".contains(c);
    let mut out = String::with_capacity(text.len());
    // Whether what comes next is a secret: its name was said.
    let mut secret = false;
    let mut rest = text.as_str();
    while let Some(first) = rest.chars().next() {
        if !of_word(first) {
            out.push(first);
            secret &= first != '\n';
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let end = rest.find(|c| !of_word(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        // `password=…` is one word, `password: …` and `password = "…"` are several.
        let named = word.split_once('=').filter(|(_, value)| !value.is_empty());
        let named = named.filter(|(what, _)| is_secret(what));
        if named.is_some() || secret && !between(word) {
            // To its end, whatever is in it.
            let ends = |c: char| c.is_whitespace() || "\"'`,;&)}]<>".contains(c);
            let from = named.map_or(0, |(what, _)| what.len() + 1);
            out.push_str(&word[..from]);
            out.push_str("<hidden>");
            rest = &rest[from..];
            rest = &rest[rest.find(ends).unwrap_or(rest.len())..];
            secret = false;
            continue;
        }
        rest = after;
        out.push_str(&hidden(word, name));
        secret = secret || is_secret(word.trim_end_matches('='));
    }
    out
}

/// What may stand between the name of a secret and the secret.
fn between(word: &str) -> bool {
    let words = ["bearer", "basic", "digest", "is"];
    word.bytes().all(|b| b == b'=') || words.iter().any(|w| word.eq_ignore_ascii_case(w))
}

/// Whether it names a password, a key or the like.
fn is_secret(word: &str) -> bool {
    const NAMES: [&str; 10] = [
        "token",
        "password",
        "passwd",
        "secret",
        "apikey",
        "api_key",
        "access_key",
        "private_key",
        "authorization",
        "bearer",
    ];
    let word = word.to_lowercase().replace('-', "_");
    NAMES.iter().any(|s| word.ends_with(s))
}

fn hidden(word: &str, name: &str) -> String {
    const STARTS: [&str; 10] = [
        "sk-",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "glpat-",
        "xox",
        "AKIA",
        "eyJ",
        "ATATT",
    ];
    if let Some((what, value)) = word.split_once('=')
        && !value.is_empty()
    {
        return format!("{what}={}", hidden(value, name));
    }
    // Also `password@server` in an address, and `name@computer`.
    if word
        .split_once('@')
        .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
    {
        return "<address>".into();
    }
    let long = word.len() >= 32
        && word.bytes().any(|b| b.is_ascii_digit())
        && word.bytes().any(|b| b.is_ascii_alphabetic());
    if long
        || STARTS
            .iter()
            .any(|s| word.starts_with(s) && word.len() > 12)
    {
        return "<hidden>".into();
    }
    if name.len() < 3 || !word.contains(name) {
        return word.to_string();
    }
    // Also as a part, as in `-Users-olena-shop`.
    let part = |p: &str| if p == name { "<user>" } else { p }.to_string();
    let mut out = String::new();
    let mut rest = word;
    while let Some(at) = rest.find(|c: char| !c.is_alphanumeric()) {
        let sign = rest[at..].chars().next().map_or(1, char::len_utf8);
        out += &part(&rest[..at]);
        out += &rest[at..at + sign];
        rest = &rest[at + sign..];
    }
    out + &part(rest)
}

/// The last lines of the newest log, cleaned.
pub fn log(dir: &Path) -> Option<String> {
    let logs = std::fs::read_dir(dir).ok()?.flatten();
    let logs = logs.filter(|f| f.path().extension().is_some_and(|e| e == "log"));
    let newest = logs.max_by_key(|f| f.file_name())?;
    let text = String::from_utf8_lossy(&std::fs::read(newest.path()).ok()?).into_owned();
    let lines: Vec<_> = text.lines().collect();
    let last = lines[lines.len().saturating_sub(LINES)..].join("\n");
    (!last.trim().is_empty()).then(|| clean(&last))
}

/// From now on, when a part of Hefest gives up (a panic), what it said is kept in `state_dir`,
/// for the next start to ask about. What happens then otherwise still happens.
pub fn watch(state_dir: PathBuf, part: &'static str, version: &'static str) {
    let next = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let trace = std::backtrace::Backtrace::force_capture();
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("?");
        let text = format!("Hefest {version} ({part}), thread {name}\n{info}\n\n{trace}");
        let short: String = clean(&text).chars().take(10_000).collect();
        let _ = std::fs::write(state_dir.join(CRASH), short);
        next(info);
    }));
}

/// Whether Hefest crashed since somebody last asked.
pub fn crashed(state_dir: &Path) -> bool {
    std::fs::rename(state_dir.join(CRASH), state_dir.join(TOLD)).is_ok()
}

/// What was kept of a crash not long ago.
pub fn crash(state_dir: &Path) -> Option<String> {
    crashed(state_dir);
    let file = state_dir.join(TOLD);
    let at = file.metadata().and_then(|m| m.modified()).ok()?;
    if at.elapsed().is_ok_and(|age| age > OLD) {
        forget(state_dir);
        return None;
    }
    let text = std::fs::read_to_string(&file).ok()?;
    (!text.trim().is_empty()).then_some(text)
}

/// It was reported.
pub fn forget(state_dir: &Path) {
    let _ = std::fs::remove_file(state_dir.join(TOLD));
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn what_says_who_somebody_is_is_taken_out() {
        let home = "/Users/olena";
        for (text, clean) in [
            (
                "reading /Users/olena/shop/a.rs: gone",
                "reading ~/shop/a.rs: gone",
            ),
            ("owner olena, not olenas", "owner <user>, not olenas"),
            ("mail olena.k@example.com!", "mail <address>!"),
            (
                "Authorization: Bearer abc.def",
                "Authorization: Bearer <hidden>",
            ),
            ("password: hunter2 next", "password: <hidden> next"),
            ("url?token=abc&page=2", "url?token=<hidden>&page=2"),
            ("key ghp_0123456789abcdef", "key <hidden>"),
            ("at 3f786850e387550fdab836ed7e6dc881de23001b", "at <hidden>"),
            (
                "hefest_tui_state::update at line 12",
                "hefest_tui_state::update at line 12",
            ),
            ("token = \"abc123\", on", "token = \"<hidden>\", on"),
            (
                "TOKEN='abc' password=\"x y\"",
                "TOKEN='<hidden>' password=\"<hidden> y\"",
            ),
            ("x-api-key: abc", "x-api-key: <hidden>"),
            (
                "Authorization: Basic b2xlbmE6cHc=",
                "Authorization: Basic <hidden>",
            ),
            (
                "AWS_SECRET_ACCESS_KEY=ab/cd+e next",
                "AWS_SECRET_ACCESS_KEY=<hidden> next",
            ),
            ("https://me:pw@host/a", "https://me:<address>/a"),
            (
                "olena@macbook in -Users-olena-shop",
                "<address> in -Users-<user>-shop",
            ),
            ("Не вдалося: файл", "Не вдалося: файл"),
        ] {
            assert_eq!(clean_for(text, home), clean);
        }
        let home = r"C:\Users\olena";
        assert_eq!(clean_for(r"C:\Users\olena\a.rs", home), r"~\a.rs");
        assert_eq!(
            clean_for(r#""C:\\Users\\olena\\a.rs""#, home),
            r#""~\\a.rs""#
        );
        assert_eq!(clean_for("as it is", ""), "as it is");
    }

    #[test]
    fn an_issue_fits_in_an_address_and_leaves_the_reply_out() {
        let mut r = Report::new("app", "0.11.0", "It froze & burned\nwhen I typed");
        r.reply = "olena@example.com".into();
        r.log = Some("line one".into());
        let url = r.issue();
        assert!(url.starts_with(
            "https://github.com/illindima/hefest/issues/new?title=It%20froze%20%26%20burned&body="
        ));
        assert!(url.contains("line%20one") && !url.contains("olena"));
        assert!(r.shown().contains("olena@example.com"));
        r.log = Some("ї".repeat(5000));
        r.crash = Some("it stopped here".into());
        let url = r.issue();
        assert!(url.len() <= LONGEST && url.contains("it%20stopped%20here"));
        r.crash = Some("at some place\n".repeat(800));
        let url = r.issue();
        assert!(url.len() <= LONGEST && url.contains("at%20some%20place"));
        assert!(url.contains("when%20I%20typed"));
        r.text = "щось ".repeat(3000);
        let url = r.issue();
        assert!(url.len() <= LONGEST && url.contains("Hefest%200.11.0"));
    }

    #[test]
    fn a_crash_is_kept_and_told_once() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!crashed(dir.path()));
        assert_eq!(crash(dir.path()), None);
        watch(dir.path().into(), "app", "0.11.0");
        let gone = std::thread::Builder::new().name("worker".into());
        let gone = gone.spawn(|| panic!("out of cheese")).unwrap().join();
        // Other tests may panic on purpose.
        let _ = std::panic::take_hook();
        assert!(gone.is_err());
        assert!(crashed(dir.path()) && !crashed(dir.path()));
        let text = crash(dir.path()).unwrap();
        assert!(
            text.contains("thread worker") && text.contains("out of cheese"),
            "{text}"
        );
        forget(dir.path());
        assert_eq!(crash(dir.path()), None);
    }

    #[test]
    fn the_end_of_the_newest_log_goes_along() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(log(dir.path()), None);
        std::fs::write(dir.path().join("hefest.2026-12-24.log"), "old").unwrap();
        let many: Vec<_> = (0..500).map(|n| format!("line {n}")).collect();
        std::fs::write(dir.path().join("hefest.2026-12-25.log"), many.join("\n")).unwrap();
        let text = log(dir.path()).unwrap();
        assert_eq!(text.lines().count(), LINES);
        assert!(text.ends_with("line 499"));
    }
}
