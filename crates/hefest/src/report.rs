//! `hefest report`: asks what happened, shows what would be sent, and sends it after a yes.

use std::io::{BufRead, Write};

use hefest_sys::Paths;
use hefest_update::report::{self, Report};

use crate::update::CURRENT;

pub fn run(paths: &Paths) -> anyhow::Result<()> {
    let (input, mut out) = (std::io::stdin().lock(), std::io::stdout().lock());
    ask(input, &mut out, paths, report::has_server(), &|r| {
        if report::has_server() {
            return Ok(format!("Thank you. It has the number {}.", r.send()?));
        }
        let url = r.issue();
        let opened = hefest_sys::outside::open(url.as_ref());
        Ok(match opened.is_ok() {
            true => "Your browser shows it. It is sent once you press Create there.".into(),
            false => format!("Open this in a browser to send it:\n{url}"),
        })
    })
}

fn ask(
    mut input: impl BufRead,
    out: &mut impl Write,
    paths: &Paths,
    server: bool,
    send: &dyn Fn(&Report) -> anyhow::Result<String>,
) -> anyhow::Result<()> {
    let mut line = |out: &mut dyn Write, question: &str| -> std::io::Result<Option<String>> {
        write!(out, "{question}")?;
        out.flush()?;
        let mut s = String::new();
        let n = input.read_line(&mut s)?;
        Ok((n > 0).then(|| s.trim().to_string()))
    };
    let crash = report::crash(&paths.state_dir);
    if crash.is_some() {
        writeln!(out, "Hefest crashed a short time ago. That goes along.\n")?;
    }
    writeln!(
        out,
        "What happened, and what should have happened? An empty line ends it."
    )?;
    let mut text = Vec::new();
    while let Some(l) = line(out, "> ")?.filter(|l| !l.is_empty()) {
        text.push(l);
    }
    if text.is_empty() && crash.is_none() {
        writeln!(out, "Nothing is sent.")?;
        return Ok(());
    }
    let mut r = Report::new("terminal", CURRENT, &text.join("\n"));
    r.crash = crash;
    let yes = |s: Option<String>| s.is_some_and(|s| matches!(s.as_str(), "y" | "Y" | "yes"));
    if server {
        let question = "An address, if you want an answer (or nothing): ";
        r.reply = line(out, question)?.unwrap_or_default();
    }
    let question = "Add the end of Hefest's log? You see it before it is sent. [y/N] ";
    if yes(line(out, question)?) {
        r.log = report::log(&paths.log_dir());
    }
    let bar = "-".repeat(60);
    writeln!(out, "\n{bar}\n{}{bar}\n", printable(&r.shown()))?;
    let question = match server {
        true => "Send this to Hefest's makers? [y/N] ",
        false => "Open this as an issue on GitHub, where everybody can read it? [y/N] ",
    };
    if !yes(line(out, question)?) {
        writeln!(out, "Nothing is sent.")?;
        return Ok(());
    }
    writeln!(out, "{}", printable(&send(&r)?))?;
    report::forget(&paths.state_dir);
    Ok(())
}

/// A log can have what would move the cursor.
fn printable(text: &str) -> String {
    let shown = |c: char| if c.is_control() && c != '\n' { ' ' } else { c };
    text.chars().map(shown).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn nothing_is_sent_without_a_yes_to_what_is_shown() {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| dir.path().join(n);
        let paths = Paths {
            config_dir: at("c"),
            data_dir: at("d"),
            state_dir: at("s"),
            brain_dir: at("b"),
        };
        std::fs::create_dir_all(paths.log_dir()).unwrap();
        std::fs::write(paths.log_dir().join("hefest.1.log"), "it \x1b[2J went on").unwrap();
        let sent = RefCell::new(Vec::new());
        let answer = |typed: &str, server: bool| {
            let mut out = Vec::new();
            let send = |r: &Report| {
                sent.borrow_mut().push(r.clone());
                Ok("Thank you.".to_string())
            };
            ask(typed.as_bytes(), &mut out, &paths, server, &send).unwrap();
            String::from_utf8(out).unwrap()
        };
        for no in [
            "",
            "\n",
            "It froze\n",
            "It froze\n\n\n\n\n",
            "It froze\n\n\nn\nn\n",
        ] {
            assert!(answer(no, true).contains("Nothing is sent."), "{no:?}");
        }
        assert!(sent.borrow().is_empty());
        let said = answer("It froze\nwhile typing\n\no@example.com\ny\ny\n", true);
        assert!(
            said.contains("it  [2J went on") && said.ends_with("Thank you.\n"),
            "{said}"
        );
        let r = sent.borrow_mut().pop().unwrap();
        assert_eq!(r.text, "It froze\nwhile typing");
        assert_eq!(r.reply, "o@example.com");
        assert!(r.log.unwrap().contains("went on"));
        // An issue is public: it asks for no address.
        let said = answer("It froze\n\nn\ny\n", false);
        assert!(said.contains("everybody can read it") && !said.contains("An address"));
        assert_eq!(sent.borrow_mut().pop().unwrap().log, None);
    }
}
