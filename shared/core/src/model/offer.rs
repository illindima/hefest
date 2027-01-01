//! Something that is missing and that a command puts right. The user is shown the command and
//! says whether it runs.

use std::collections::BTreeSet;

use super::task::Task;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Offer {
    /// What it is about. Each is offered once.
    pub what: Vec<String>,
    /// The languages whose files are not checked without it. None: `title` says what is amiss.
    pub languages: Vec<String>,
    pub title: String,
    pub text: String,
    /// What runs, in full.
    pub command: String,
    /// None: it cannot run here, and can only be copied.
    pub task: Option<Task>,
    /// Where to get it instead, if no command does it.
    pub page: Option<String>,
}

/// What its button does.
#[derive(Debug, Clone, PartialEq)]
pub enum Does {
    Run(Task),
    Copy(String),
    Open(String),
}

impl Does {
    pub fn label(&self) -> &'static str {
        match self {
            Does::Run(_) => "Install",
            Does::Copy(_) => "Copy the command",
            Does::Open(_) => "Open the page",
        }
    }
}

impl Offer {
    pub fn title(&self) -> String {
        match &self.languages[..] {
            [] => self.title.clone(),
            [one] => format!("{one} files are not checked"),
            [most @ .., last] => format!("{} and {last} files are not checked", most.join(", ")),
        }
    }

    pub fn does(&self) -> Does {
        match (&self.task, &self.page) {
            (Some(task), _) => Does::Run(task.clone()),
            (None, Some(page)) => Does::Open(page.clone()),
            (None, None) => Does::Copy(self.command.clone()),
        }
    }

    /// The line under what it says: what runs, or where to get it.
    pub fn line(&self) -> &str {
        self.page.as_deref().unwrap_or(&self.command)
    }

    fn same(&self, other: &Self) -> bool {
        let folder = |o: &Self| o.task.as_ref().and_then(|t| t.folder.clone());
        let both = !self.languages.is_empty() && !other.languages.is_empty();
        both && self.line() == other.line() && folder(self) == folder(other)
    }
}

/// What is offered: one at a time, and nothing twice.
#[derive(Debug, Clone, Default)]
pub struct Offers {
    waiting: Vec<Offer>,
    told: BTreeSet<String>,
}

impl Offers {
    pub fn add(&mut self, mut offer: Offer) {
        offer.what.retain(|w| self.told.insert(w.clone()));
        if offer.what.is_empty() {
            return;
        }
        // One command may be for several languages: CSS, HTML and JSON have theirs together.
        match self.waiting.iter_mut().find(|o| o.same(&offer)) {
            Some(same) => {
                same.what.append(&mut offer.what);
                let new = offer.languages.into_iter();
                let new: Vec<String> = new.filter(|l| !same.languages.contains(l)).collect();
                same.languages.extend(new);
                if same.languages.len() > 1 {
                    same.text = "Their language servers are not installed.".into();
                }
            }
            None => self.waiting.push(offer),
        }
    }

    /// The one to show.
    pub fn front(&self) -> Option<&Offer> {
        self.waiting.first()
    }

    /// How many wait, with the one in front.
    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// The one in front was answered: it does not come again.
    pub fn answered(&mut self) -> Option<Offer> {
        (!self.waiting.is_empty()).then(|| self.waiting.remove(0))
    }

    /// Everything is looked at anew: what nobody answered yet is offered again if it is still so.
    pub fn look_again(&mut self) {
        for what in self.waiting.drain(..).flat_map(|o| o.what) {
            self.told.remove(&what);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(what: &str, language: &str, command: &str) -> Offer {
        Offer {
            what: vec![what.into()],
            languages: vec![language.into()],
            text: format!("{what} is not installed."),
            command: command.into(),
            ..Offer::default()
        }
    }

    #[test]
    fn one_at_a_time_and_nothing_twice() {
        let mut all = Offers::default();
        all.add(offer("css", "CSS", "npm i -g web"));
        all.add(offer("python", "Python", "npm i -g pyright"));
        all.add(offer("html", "HTML", "npm i -g web"));
        all.add(offer("css", "CSS", "npm i -g web"));
        all.add(offer("json", "JSON", "npm i -g web"));
        assert_eq!(all.len(), 2);
        let title = |all: &Offers| all.front().map(Offer::title);
        assert_eq!(
            title(&all).as_deref(),
            Some("CSS, HTML and JSON files are not checked")
        );
        assert_eq!(all.answered().map(|o| o.what.len()), Some(3));
        // Answered or not decides whether it comes again.
        all.look_again();
        assert!(all.is_empty());
        all.add(offer("css", "CSS", "npm i -g web"));
        all.add(offer("python", "Python", "npm i -g pyright"));
        assert_eq!(
            (all.len(), title(&all)),
            (1, Some("Python files are not checked".into()))
        );
        // What has a title of its own is never put together with something else.
        let own = |what: &str| Offer {
            languages: Vec::new(),
            title: format!("{what} is not set up"),
            ..offer(what, "", "npm install")
        };
        all.add(own("web"));
        all.add(own("shop"));
        assert_eq!(all.len(), 3);
    }
}
