//! What goes on in the open folder, in a sentence or two: both welcome screens begin with it.

/// What a part of the sentence is about, so that it can stand out, and lead there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum About {
    /// Only words between the others.
    Nothing,
    Project,
    Branch,
    Changes,
    Working,
    Waiting,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Glance<'a> {
    pub project: &'a str,
    /// `None` without git. Those of several repositories, with commas between them.
    pub branch: Option<&'a str>,
    pub changes: usize,
    /// So many agents are at work, and so many wait for an answer.
    pub working: usize,
    pub waiting: usize,
}

/// `three`, `12`
pub fn number(n: usize) -> String {
    let words = [
        "no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    words.get(n).map_or(n.to_string(), |w| w.to_string())
}

/// The same at the start of a sentence.
fn large(n: usize) -> String {
    let word = number(n);
    let mut letters = word.chars();
    let first = letters.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(letters).collect()
}

impl Glance<'_> {
    pub fn say(&self) -> Vec<(String, About)> {
        let plain = |text: &str| (text.to_string(), About::Nothing);
        let mut out = vec![(self.project.to_string(), About::Project)];
        match self.branch {
            None => out.push(plain(" is open.")),
            Some(branch) => {
                let branch = match branch.rsplit_once(", ") {
                    Some((others, last)) => format!("{others} and {last}"),
                    None => branch.to_string(),
                };
                out.extend([plain(" is on "), (branch, About::Branch)]);
                let changes = match self.changes {
                    0 => None,
                    1 => Some("1 change".to_string()),
                    n => Some(format!("{n} changes")),
                };
                match changes {
                    Some(text) => {
                        out.extend([plain(" with "), (text, About::Changes), plain(".")]);
                    }
                    None => out.push(plain(", and nothing has changed.")),
                }
            }
        }
        let (work, wait) = (self.working, self.waiting);
        if work > 0 {
            let who = match work {
                1 => "One agent".to_string(),
                n => format!("{} agents", large(n)),
            };
            let are = if work == 1 { "is" } else { "are" };
            out.push(plain(" "));
            out.push((format!("{who} {are} at work"), About::Working));
        }
        if wait > 0 {
            let waits = if wait == 1 { "waits" } else { "wait" };
            let who = match (work, wait) {
                (0, 1) => "One agent".to_string(),
                (0, n) => format!("{} agents", large(n)),
                (_, n) => number(n),
            };
            out.push(plain(if work > 0 { ", and " } else { " " }));
            out.push((format!("{who} {waits} for you"), About::Waiting));
        }
        if work + wait > 0 {
            out.push(plain("."));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_as_a_sentence() {
        let said = |branch, changes, working, waiting| {
            let g = Glance {
                project: "shop",
                branch,
                changes,
                working,
                waiting,
            };
            g.say().into_iter().map(|p| p.0).collect::<String>()
        };
        let main = Some("main");
        for (is, want) in [
            (said(None, 0, 0, 0), "shop is open."),
            (
                said(main, 0, 0, 0),
                "shop is on main, and nothing has changed.",
            ),
            (
                said(main, 1, 1, 0),
                "shop is on main with 1 change. One agent is at work.",
            ),
            (
                said(main, 3, 2, 1),
                "shop is on main with 3 changes. Two agents are at work, and one waits for you.",
            ),
            (
                said(Some("main, dev"), 12, 0, 2),
                "shop is on main and dev with 12 changes. Two agents wait for you.",
            ),
            (said(None, 0, 10, 0), "shop is open. 10 agents are at work."),
        ] {
            assert_eq!(is, want);
        }
    }

    #[test]
    fn what_matters_can_be_told_apart() {
        let g = Glance {
            project: "shop",
            branch: Some("main"),
            changes: 2,
            working: 1,
            waiting: 1,
        };
        let about: Vec<_> = g.say().into_iter().map(|p| p.1).collect();
        for each in [
            About::Project,
            About::Branch,
            About::Changes,
            About::Working,
            About::Waiting,
        ] {
            assert_eq!(about.iter().filter(|a| **a == each).count(), 1);
        }
    }
}
