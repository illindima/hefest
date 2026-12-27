//! One of something for each repository that is open, with one of them shown.

use std::ops::{Deref, DerefMut};

/// Stands for the one that is worked on: the one that is shown, or for a while another
/// ([`Each::enter`]), such as when an answer comes that is about it.
#[derive(Debug)]
pub struct Each<T> {
    /// By their numbers, which are never used again. There is always at least one.
    all: Vec<(u64, T)>,
    shown: usize,
    at: usize,
    next: u64,
}

impl<T> Deref for Each<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.all[self.at].1
    }
}

impl<T> DerefMut for Each<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.all[self.at].1
    }
}

impl<T: Default> Default for Each<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> Each<T> {
    pub fn new(first: T) -> Self {
        Self {
            all: vec![(0, first)],
            shown: 0,
            at: 0,
            next: 1,
        }
    }

    pub fn push(&mut self, one: T) -> u64 {
        let id = self.next;
        self.next += 1;
        self.all.push((id, one));
        id
    }

    /// Starts over with others, the first of which is shown.
    pub fn restart(&mut self, first: T) {
        self.all.clear();
        (self.shown, self.at) = (0, 0);
        self.push(first);
    }

    /// The last one stays.
    pub fn remove(&mut self, id: u64) -> Option<T> {
        let i = self.place(id).filter(|_| self.all.len() > 1)?;
        let (shown, at) = (self.shown_id(), self.id());
        let gone = self.all.remove(i).1;
        self.shown = self.place(shown).unwrap_or(0);
        self.at = self.place(at).unwrap_or(self.shown);
        Some(gone)
    }

    fn place(&self, id: u64) -> Option<usize> {
        self.all.iter().position(|(i, _)| *i == id)
    }

    /// The number of the one worked on.
    pub fn id(&self) -> u64 {
        self.all[self.at].0
    }

    pub fn shown_id(&self) -> u64 {
        self.all[self.shown].0
    }

    /// Whether the one worked on is the one that is shown.
    pub fn is_shown(&self) -> bool {
        self.at == self.shown
    }

    /// Whether another one is shown now, and worked on.
    pub fn show(&mut self, id: u64) -> bool {
        let Some(i) = self.place(id) else {
            return false;
        };
        let new = i != self.shown;
        self.shown = i;
        self.at = i;
        new
    }

    /// Works on another one. The answer is for [`Each::leave`]; nothing if it is gone.
    pub fn enter(&mut self, id: u64) -> Option<Entered> {
        let i = self.place(id)?;
        let before = (!self.is_shown()).then(|| self.id());
        self.at = i;
        Some(Entered(before))
    }

    /// Back to what was worked on before: the shown one if that was it, also when another one
    /// is shown by now.
    pub fn leave(&mut self, before: Entered) {
        let before = before.0.and_then(|id| self.place(id));
        self.at = before.unwrap_or(self.shown);
    }

    pub fn iter(&self) -> impl Iterator<Item = (u64, &T)> {
        self.all.iter().map(|(id, one)| (*id, one))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (u64, &mut T)> {
        self.all.iter_mut().map(|(id, one)| (*id, one))
    }

    pub fn ids(&self) -> Vec<u64> {
        self.all.iter().map(|(id, _)| *id).collect()
    }

    pub fn find(&self, is_it: impl Fn(&T) -> bool) -> Option<u64> {
        let mut all = self.iter();
        all.find(|(_, one)| is_it(one)).map(|(id, _)| id)
    }
}

/// What was worked on before.
#[derive(Debug)]
#[must_use]
pub struct Entered(Option<u64>);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn work_on_another_one_does_not_change_what_is_shown() {
        let mut each = Each::new("web");
        let web = each.id();
        let api = each.push("api");
        let docs = each.push("docs");
        let one = each.enter(api).unwrap();
        assert!(*each == "api" && !each.is_shown());
        let two = each.enter(docs).unwrap();
        assert_eq!(*each, "docs");
        each.leave(two);
        assert_eq!(*each, "api");
        each.leave(one);
        assert!(*each == "web" && each.is_shown());
        // What is shown changes meanwhile.
        let one = each.enter(api).unwrap();
        assert!(each.show(docs) && !each.show(docs));
        each.leave(one);
        assert_eq!(*each, "docs");
        // One goes.
        let one = each.enter(api).unwrap();
        assert_eq!(each.remove(docs), Some("docs"));
        assert_eq!((*each, each.shown_id()), ("api", web));
        each.leave(one);
        assert_eq!(each.remove(web), Some("web"));
        assert_eq!(*each, "api");
        assert_eq!(each.remove(api), None, "the last one stays");
        assert!(each.enter(web).is_none() && !each.show(web));
        each.restart("new");
        assert!(*each == "new" && each.is_shown() && ![web, api, docs].contains(&each.id()));
    }
}
