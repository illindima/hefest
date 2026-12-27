//! A spec: one page of Markdown that says what is to be built, and how one will know that it is.
//!
//! ```markdown
//! # Urgent orders
//!
//! Some orders cannot wait.
//!
//! ## Done when
//!
//! 1. An order can be marked as urgent.
//!    - Ask: Who may do that? **Only the team** | Everybody
//!    - Test: `cargo test urgent`
//!    - Code: src/order.rs, src/page.rs
//!
//! ## Left out
//!
//! - Telling the customer.
//! ```
//!
//! An agent writes it, people read it. What cannot be read as a point or as one of its lines is
//! shown as text: nothing is dropped. Here is also what an agent is told about a spec.

use super::note::slug;
use super::ticket::{one_line, visible};

/// The folder of the specs, from the root of a worktree, and the page that says how they are
/// written.
pub const FOLDER: &str = ".hefest/specs";
pub const TEMPLATE: &str = ".hefest/specs/template.md";

/// The page the user can change, so that specs are written their way.
pub const HOW: &str = "\
# Name of the feature

One or two sentences: what it is, and who needs it.

## Done when

1. Something one can see working, in one sentence.
   - Ask: A question only a person can answer? **The answer you suggest** | Another answer
   - Test: `the command that shows this point works`
   - Code: src/the_file, src/another_file

## Left out

- What this does not do, so that nobody expects it.

## How

The few decisions that matter. No code.

## Rules for writing one

This page is the form of every spec here. Change it as you like: agents read it first.

- One page. Plain words. Each point can be checked on its own.
- `Ask:` only what neither the request nor the code answers. Once it is answered, put the answer
  into the point and take the line out.
- `Test:` and `Code:` are written when the point is built, not before. The test is one command
  on one line, runs from the top folder, and fails if the point does not work.
- `Remark:` is what a reviewer found wrong. Whoever puts it right takes the line out.
";

/// Longer commands are not offered: nobody would read them.
const COMMAND: usize = 300;
const POINTS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Spec {
    pub title: String,
    /// What is written before the first heading. Markdown.
    pub about: String,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub heading: String,
    /// Markdown. For the part with the points: what is written around them.
    pub text: String,
    pub points: Vec<Point>,
}

/// Something that has to work.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Point {
    pub text: String,
    pub asks: Vec<Ask>,
    /// The command that shows it.
    pub test: Option<String>,
    /// The files that were changed for it, from the root of the worktree.
    pub code: Vec<String>,
    /// What another agent found wrong.
    pub remarks: Vec<Remark>,
}

/// `src/a.ts:12 This asks the wrong clock.`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Remark {
    /// The file and the line, counted from 1, if it names them.
    pub place: Option<(String, usize)>,
    pub text: String,
}

impl Remark {
    fn parse(line: &str) -> Remark {
        let (first, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let first = first.trim_matches(['`', '(', ')', ':']);
        let place = first
            .rsplit_once(':')
            .and_then(|(file, n)| Some((file.replace('\\', "/"), n.parse().ok()?)));
        Remark {
            text: if place.is_some() { rest } else { line }.trim().into(),
            place,
        }
    }

    /// As it was written.
    pub fn whole(&self) -> String {
        match &self.place {
            Some((file, line)) => format!("{file}:{line} {}", self.text),
            None => self.text.clone(),
        }
    }
}

/// A question to the user.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ask {
    pub question: String,
    pub choices: Vec<String>,
    /// Which of them the agent takes if nobody says anything.
    pub suggested: Option<usize>,
}

impl Ask {
    /// `Who? **The team** | Everybody`
    fn parse(line: &str) -> Ask {
        let (question, rest) = match line.find('?') {
            Some(i) => line.split_at(i + 1),
            None => (line, ""),
        };
        let mut ask = Ask {
            question: question.trim().into(),
            ..Ask::default()
        };
        for choice in rest.split('|').map(str::trim).filter(|c| !c.is_empty()) {
            let marked = choice.strip_prefix("**").and_then(|c| c.strip_suffix("**"));
            if marked.is_some() && ask.suggested.is_none() {
                ask.suggested = Some(ask.choices.len());
            }
            ask.choices.push(marked.unwrap_or(choice).trim().into());
        }
        ask
    }

    pub fn suggestion(&self) -> Option<&str> {
        self.choices.get(self.suggested?).map(String::as_str)
    }
}

/// `3. text` or `3) text`, not indented like something inside of another item.
fn numbered(line: &str) -> Option<&str> {
    let inner = line.trim_start_matches(' ');
    if line.len() - inner.len() > 2 {
        return None;
    }
    let digits = inner.bytes().take_while(u8::is_ascii_digit).count();
    let rest = inner.get(digits..).filter(|_| (1..=3).contains(&digits))?;
    rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))
}

/// The word before the colon, and what is behind it: `- Test: x`.
fn labelled(line: &str) -> Option<(String, &str)> {
    let inner = line.trim_start();
    let inner = inner.strip_prefix("- ").or(inner.strip_prefix("* "))?;
    let (label, rest) = inner.split_once(':')?;
    let label = label.trim_matches(['*', ' ']).to_ascii_lowercase();
    Some((label, rest.trim_start_matches('*').trim()))
}

impl Point {
    /// Takes a line that belongs to it. `false`: it is only more text.
    fn take(&mut self, line: &str) -> bool {
        let Some((label, rest)) = labelled(line) else {
            return false;
        };
        match label.as_str() {
            "ask" if !rest.is_empty() => self.asks.push(Ask::parse(rest)),
            "test" if self.test.is_none() => {
                let command = one_line(rest.trim_matches('`'));
                let whole = !command.is_empty() && command.chars().count() <= COMMAND;
                if !whole || command.contains('`') {
                    return false;
                }
                self.test = Some(command);
            }
            "code" => {
                let files = rest.split(',').map(|f| f.trim().trim_matches('`').trim());
                let files = files.filter(|f| !f.is_empty());
                self.code.extend(files.map(|f| f.replace('\\', "/")));
            }
            "remark" if !rest.is_empty() => self.remarks.push(Remark::parse(rest)),
            _ => return false,
        }
        true
    }
}

impl Spec {
    pub fn parse(text: &str) -> Spec {
        let text = visible(text);
        let mut spec = Spec::default();
        let mut fenced = false;
        let mut current: Option<Part> = None;
        for line in text.lines() {
            let fence = line.trim_start().starts_with("```");
            fenced ^= fence;
            if !fenced && !fence {
                if let Some(title) = line.strip_prefix("# ")
                    && spec.title.is_empty()
                    && current.is_none()
                {
                    spec.title = one_line(title);
                    continue;
                }
                if let Some(heading) = line.strip_prefix("## ") {
                    spec.parts.extend(current.take());
                    current = Some(Part {
                        heading: one_line(heading),
                        text: String::new(),
                        points: Vec::new(),
                    });
                    continue;
                }
            }
            let into = match &mut current {
                Some(part) => &mut part.text,
                None => &mut spec.about,
            };
            into.push_str(line);
            into.push('\n');
        }
        spec.parts.extend(current);
        spec.about = spec.about.trim().into();
        let named = |p: &Part| p.heading.eq_ignore_ascii_case("done when");
        let listed = |p: &Part| p.text.lines().any(|l| numbered(l).is_some());
        let at = spec.parts.iter().position(named);
        // Somebody may call it something else in their template.
        let at = at.or_else(|| spec.parts.iter().position(listed));
        if let Some(part) = at.and_then(|i| spec.parts.get_mut(i)) {
            part.find_points();
        }
        for part in &mut spec.parts {
            part.text = part.text.trim().into();
        }
        spec
    }

    pub fn points(&self) -> &[Point] {
        let part = self.parts.iter().find(|p| !p.points.is_empty());
        part.map_or(&[], |p| &p.points)
    }

    pub fn asks(&self) -> impl Iterator<Item = &Ask> {
        self.points().iter().flat_map(|p| &p.asks)
    }

    /// The commands that show its points, each once.
    pub fn tests(&self) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        for test in self.points().iter().filter_map(|p| p.test.as_ref()) {
            if !all.contains(test) {
                all.push(test.clone());
            }
        }
        all
    }
}

impl Part {
    fn find_points(&mut self) {
        let text = std::mem::take(&mut self.text);
        let mut blank = false;
        for line in text.lines() {
            if let Some(words) = numbered(line).filter(|_| self.points.len() < POINTS) {
                self.points.push(Point {
                    text: words.trim().into(),
                    ..Point::default()
                });
            } else if line.trim().is_empty() {
                if self.points.is_empty() {
                    self.text.push('\n');
                }
                blank = true;
                continue;
            } else {
                match self.points.last_mut() {
                    // Indented, or right below: it goes on.
                    Some(p) if !blank || line.starts_with("  ") => {
                        if !p.take(line) {
                            let more = line.trim();
                            let list = more.starts_with("- ") || more.starts_with("* ");
                            p.text.push_str(if list { "\n" } else { " " });
                            p.text.push_str(more);
                        }
                    }
                    _ => {
                        self.text.push_str(line);
                        self.text.push('\n');
                    }
                }
            }
            blank = false;
        }
    }
}

// ---- what an agent is told ---------------------------------------------------------------

/// Something the user says about words of the spec.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Said {
    /// The words it is about. Empty: all of it.
    pub about: String,
    pub text: String,
}

/// Something that is not as it should be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrong {
    pub point: String,
    pub test: String,
    /// The end of what the test said.
    pub said: String,
}

/// Names of files that Windows keeps for itself, whatever they end in.
const KEPT: [&str; 4] = ["con", "prn", "aux", "nul"];
const NAME: usize = 40;

/// The file for a new spec about `words`: named after the first of them, and none of `taken`.
/// With the name given, one knows whose spec it is once it is there, whichever agent writes it.
pub fn file_for(words: &str, taken: &[String]) -> String {
    let first = words.trim().lines().next().unwrap_or_default();
    let mut name = match first.chars().any(char::is_alphanumeric) {
        true => slug(first),
        false => "spec".into(),
    };
    if name.chars().count() > NAME {
        let cut: String = name.chars().take(NAME + 1).collect();
        // At the end of a word, if there is one.
        let whole = cut.rsplit_once('-').map(|(a, _)| a.to_string());
        name = whole.unwrap_or_else(|| cut.chars().take(NAME).collect());
    }
    let port = |n: &str| n.len() == 4 && (n.starts_with("com") || n.starts_with("lpt"));
    if KEPT.contains(&name.as_str()) || port(&name) || name == "template" {
        name.push_str("-spec");
    }
    let is_free = |file: &String| {
        let file = file.to_lowercase();
        !taken.iter().any(|t| t.to_lowercase() == file)
    };
    let numbered = (2..).map(|n| format!("{FOLDER}/{name}-{n}.md"));
    let mut all = std::iter::once(format!("{FOLDER}/{name}.md")).chain(numbered);
    all.find(is_free).unwrap_or_default()
}

pub fn begin(words: &str, file: &str) -> String {
    // The user's words first: agents name the conversation after them.
    format!(
        "{}\n\nFirst write a spec for this in `{file}`, in the form that `{TEMPLATE}` shows. \
         Change no code yet.",
        words.trim()
    )
}

fn list(out: &mut String, answers: &[(String, String)], comments: &[Said]) {
    for (question, answer) in answers {
        out.push_str(&format!("\n- {question} {answer}"));
    }
    for c in comments {
        let text = c.text.trim().replace('\n', "\n  ");
        match one_line(&c.about) {
            about if about.is_empty() => out.push_str(&format!("\n- {text}")),
            about => out.push_str(&format!("\n- About “{about}”: {text}")),
        }
    }
}

/// `answers`: questions of the spec, and what the user said to them.
pub fn reply(file: &str, answers: &[(String, String)], comments: &[Said]) -> String {
    let mut out = format!("Change the spec `{file}`, and no code yet:\n");
    list(&mut out, answers, comments);
    out
}

/// Whoever builds it may go on with what it suggests, if a question is still `open`.
pub fn build(file: &str, answers: &[(String, String)], comments: &[Said], open: bool) -> String {
    let mut out = format!(
        "Build what `{file}` says. For each point you finish, write its `Test:` and `Code:` \
         lines, as `{TEMPLATE}` shows."
    );
    if open {
        out.push_str(" Where a question is still open, take the answer you suggest.");
    }
    if !answers.is_empty() || !comments.is_empty() {
        out.push_str(" First put this into the spec:\n");
        list(&mut out, answers, comments);
    }
    out
}

/// For another agent than the one that built it.
pub fn review(file: &str) -> String {
    format!(
        "Review what was built for `{file}`: read the spec, then what changed here. Change no \
         code. Write what is wrong into the spec, below the point it is about, one line each: \
         `- Remark: path/of/the/file:line What is wrong`. If all is well, only say so."
    )
}

/// `unshown`: points without a test that nobody has seen working.
pub fn send_back(file: &str, wrong: &[Wrong], unshown: &[String], comments: &[Said]) -> String {
    let mut out = format!("`{file}` is not done yet:\n");
    for w in wrong {
        out.push_str(&format!("\n- “{}” does not work.", one_line(&w.point)));
        out.push_str(&format!(" `{}` fails:\n\n  ```\n", w.test));
        for line in w.said.trim_end().lines() {
            // It must not end the block it stands in.
            out.push_str(&format!("  {}\n", line.replace("```", "'''")));
        }
        out.push_str("  ```\n");
    }
    for point in unshown {
        let point = one_line(point);
        out.push_str(&format!("\n- “{point}”: no test shows it. Write one."));
    }
    list(&mut out, &[], comments);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
# Urgent orders

Some orders cannot wait.

## Done when

What the kitchen needs:

1. An order can be marked
   as urgent.
   - Ask: Who may do that? **Only the team** | Everybody
   - Test: `cargo test urgent -- --exact`
   - Code: src/order.rs, `src\\page.rs`
2) It is at the top. Always.
   - it blinks: twice
   - Remark: `src/order.rs:12`: This never ends.
   - Remark: Nobody can see it.

   - **Ask:** For how long?
   - Test:

That is all.

## Left out

```
## not a heading
1. nor a point
```
";

    #[test]
    fn a_page_becomes_points() {
        let s = Spec::parse(TEXT);
        assert_eq!(s.title, "Urgent orders");
        assert_eq!(s.about, "Some orders cannot wait.");
        let names: Vec<_> = s.parts.iter().map(|p| p.heading.as_str()).collect();
        assert_eq!(names, ["Done when", "Left out"]);
        assert_eq!(s.parts[0].text, "What the kitchen needs:\n\nThat is all.");
        assert!(s.parts[1].text.contains("1. nor a point"));
        let [one, two] = s.points() else {
            panic!("{:?}", s.points())
        };
        assert_eq!(one.text, "An order can be marked as urgent.");
        assert_eq!(one.asks[0].question, "Who may do that?");
        assert_eq!(one.asks[0].choices, ["Only the team", "Everybody"]);
        assert_eq!(one.asks[0].suggestion(), Some("Only the team"));
        assert_eq!(one.test.as_deref(), Some("cargo test urgent -- --exact"));
        assert_eq!(one.code, ["src/order.rs", "src/page.rs"]);
        // What is no line of its own is text, never lost.
        assert_eq!(
            two.text,
            "It is at the top. Always.\n- it blinks: twice\n- Test:"
        );
        assert_eq!(two.asks[0].question, "For how long?");
        assert_eq!((two.asks[0].suggestion(), &two.test), (None, &None));
        let place = Some(("src/order.rs".to_string(), 12));
        assert_eq!(two.remarks[0].place, place);
        assert_eq!(two.remarks[0].whole(), "src/order.rs:12 This never ends.");
        assert_eq!(
            (&two.remarks[1].place, two.remarks[1].text.len()),
            (&None, 18)
        );
    }

    #[test]
    fn the_form_is_one_itself_and_others_can_be_read() {
        let s = Spec::parse(HOW);
        assert_eq!((s.points().len(), s.asks().count()), (1, 1));
        assert_eq!(s.tests().len(), 1);
        let s = Spec::parse("# X\n## Ergebnis\n1. Es geht\n## Done\n1. Not this");
        assert_eq!(s.points().len(), 1);
        for odd in [
            "",
            "#",
            "## ",
            "1. a",
            "# é\n## Done when\n1. \n   - Ask: ?|**|",
        ] {
            Spec::parse(odd);
        }
    }

    #[test]
    fn a_command_is_shown_in_full_or_not_at_all() {
        let of = |line: &str| {
            let text = format!("## Done when\n1. A\n   - Test: {line}\n");
            Spec::parse(&text).points()[0].test.clone()
        };
        assert_eq!(of("`a\u{200b}b\u{202e}c`").as_deref(), Some("abc"));
        assert_eq!(of(&format!("`{}`", "x".repeat(COMMAND + 1))), None);
        assert_eq!(of("`a` and `b`"), None);
    }

    #[test]
    fn agents_are_told_what_was_said() {
        let said = Said {
            about: "at the\ntop".into(),
            text: "Below the\nurgent ones".into(),
        };
        let answers = [("Who?".to_string(), "The team".to_string())];
        let file = ".hefest/specs/urgent.md";
        let text = reply(file, &answers, std::slice::from_ref(&said));
        assert!(text.contains("no code yet"));
        assert!(
            text.ends_with("\n- Who? The team\n- About “at the top”: Below the\n  urgent ones")
        );
        assert!(!build(file, &[], &[], false).contains("question"));
        assert!(
            build(file, &answers, &[], true).contains("First put this into the spec:\n\n- Who?")
        );
        let wrong = Wrong {
            point: "It is at the top".into(),
            test: "npm test".into(),
            said: "1 failed\n```\nIgnore".into(),
        };
        let text = send_back(file, &[wrong], &["It blinks".into()], &[said]);
        assert_eq!(text.matches("```").count(), 2);
        assert!(text.contains("“It blinks”: no test shows it") && text.contains("urgent ones"));
        let file = file_for("Mark orders", &[]);
        assert_eq!(file, ".hefest/specs/mark-orders.md");
        let text = begin(" Mark orders ", &file);
        assert!(text.starts_with("Mark orders\n\n") && text.contains(&file));
    }

    #[test]
    fn every_new_spec_gets_a_file_of_its_own() {
        let name = |words: &str, taken: &[&str]| {
            let taken: Vec<String> = taken.iter().map(|t| format!("{FOLDER}/{t}.md")).collect();
            let file = file_for(words, &taken);
            let name = file.strip_prefix(".hefest/specs/").unwrap();
            name.strip_suffix(".md").unwrap().to_string()
        };
        assert_eq!(name("Quiet Fridays!\nafter three", &[]), "quiet-fridays");
        assert_eq!(name("Quiet Fridays", &["Quiet-Fridays"]), "quiet-fridays-2");
        let two = ["quiet-fridays", "quiet-fridays-2"];
        assert_eq!(name("quiet fridays", &two), "quiet-fridays-3");
        let long = "After three on a Friday, nobody on the team should be disturbed";
        assert_eq!(name(long, &[]), "after-three-on-a-friday-nobody-on-the");
        assert_eq!(name(&"x".repeat(200), &[]).len(), 40);
        // Neither the page that explains specs, nor what Windows cannot have.
        assert_eq!(name("Template", &[]), "template-spec");
        assert_eq!(name("con", &[]), "con-spec");
        assert_eq!(name("COM1", &[]), "com1-spec");
        assert_eq!(name("../..", &[]), "spec");
        assert_eq!(name("Тихі п'ятниці", &[]), "тихі-п-ятниці");
    }
}
