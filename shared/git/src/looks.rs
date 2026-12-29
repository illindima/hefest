//! When to look at a repository again. Agents save files all the time: only those are looked at,
//! and the machine rests between two looks, the longer the more one costs.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// With more files than this, all of them are looked at.
const FEW: usize = 200;
/// How much longer a rest is than the look before it, and its bounds.
const RATIO: u32 = 4;
const SHORTEST: Duration = Duration::from_millis(200);
const LONGEST: Duration = Duration::from_secs(30);

/// How long to do nothing after a look nobody asked for.
pub fn rest(took: Duration) -> Duration {
    (took * RATIO).clamp(SHORTEST, LONGEST)
}

/// What has to be looked at again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Due {
    #[default]
    Nothing,
    /// These files and folders, as the repository calls them.
    These(BTreeSet<String>),
    All,
}

impl Due {
    /// Where git keeps what it did itself. No file in a repository can be called this.
    pub const GIT: &str = ".git";

    pub fn add(&mut self, path: String) {
        let name = path.rsplit('/').next().unwrap_or(&path);
        // What these say is about other files.
        if path.is_empty() || matches!(name, ".gitattributes" | ".gitignore" | ".gitmodules") {
            *self = Due::All;
        }
        match self {
            Due::Nothing => *self = Due::These(BTreeSet::from([path])),
            Due::These(all) if all.len() >= FEW => *self = Due::All,
            Due::These(all) => _ = all.insert(path),
            Due::All => {}
        }
    }
}

/// What to do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Nothing,
    /// Look, and call [`Looks::done`].
    Look(Due),
    /// Wait, call [`Looks::woke`], and ask again.
    Wait(Duration),
}

/// One look at a time, and rests between them.
#[derive(Debug, Default)]
pub struct Looks {
    due: Due,
    running: bool,
    waiting: bool,
    /// Somebody asked for it: they do not wait.
    asked: bool,
    rests: Option<Instant>,
}

impl Looks {
    pub fn ask(&mut self) {
        self.due = Due::All;
        self.asked = true;
    }

    /// `None`: anything may have changed.
    pub fn changed(&mut self, path: Option<String>) {
        match path {
            Some(path) => self.due.add(path),
            None => self.due = Due::All,
        }
    }

    pub fn all_due(&self) -> bool {
        self.due == Due::All
    }

    pub fn next(&mut self, now: Instant) -> Next {
        if self.running || self.due == Due::Nothing {
            return Next::Nothing;
        }
        let left = self.rests.map(|t| t.saturating_duration_since(now));
        if let Some(left) = left.filter(|l| !self.asked && !l.is_zero()) {
            if std::mem::replace(&mut self.waiting, true) {
                return Next::Nothing;
            }
            return Next::Wait(left);
        }
        (self.running, self.asked) = (true, false);
        Next::Look(std::mem::take(&mut self.due))
    }

    pub fn woke(&mut self) {
        self.waiting = false;
    }

    pub fn done(&mut self, took: Duration, now: Instant) {
        self.running = false;
        self.rests = Some(now + rest(took));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn these(paths: &[&str]) -> Next {
        let paths = paths.iter().map(|p| p.to_string());
        Next::Look(Due::These(paths.collect()))
    }

    #[test]
    fn one_look_at_a_time_and_rests_between() {
        let (mut l, start) = (Looks::default(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(l.next(at(0)), Next::Nothing);
        l.changed(Some("a".into()));
        assert_eq!(l.next(at(0)), these(&["a"]));
        // While that runs, others are kept for the next one.
        l.changed(Some("b".into()));
        l.changed(Some("c".into()));
        assert_eq!(l.next(at(50)), Next::Nothing);
        l.done(Duration::from_millis(100), at(100));
        assert_eq!(l.next(at(200)), Next::Wait(Duration::from_millis(300)));
        assert_eq!(l.next(at(300)), Next::Nothing, "it waits already");
        l.woke();
        assert_eq!(l.next(at(500)), these(&["b", "c"]));
        l.done(Duration::from_millis(100), at(600));
        assert_eq!(l.next(at(5000)), Next::Nothing);
    }

    #[test]
    fn who_asks_does_not_wait() {
        let (mut l, start) = (Looks::default(), Instant::now());
        l.ask();
        assert_eq!(l.next(start), Next::Look(Due::All));
        l.ask();
        assert_eq!(l.next(start), Next::Nothing);
        l.done(Duration::from_secs(60), start);
        assert_eq!(l.next(start), Next::Look(Due::All));
        l.done(Duration::from_secs(60), start);
        l.changed(None);
        assert_eq!(l.next(start), Next::Wait(LONGEST));
    }

    #[test]
    fn many_files_or_rules_are_everything() {
        let mut due = Due::default();
        due.add("a.txt".into());
        assert!(matches!(due, Due::These(_)));
        due.add("dir/.gitattributes".into());
        assert_eq!(due, Due::All);
        let mut many = Due::default();
        (0..500).for_each(|i| many.add(format!("{i}.txt")));
        assert_eq!(many, Due::All);
    }
}
