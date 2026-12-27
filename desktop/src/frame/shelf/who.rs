//! Who is on the shelf: a session or an agent, and what a click on its card means.

use super::*;

/// Which session a card is of. `None` is the one in front.
pub type To = Option<Entity<Workspace>>;

pub struct Card<'a> {
    /// Its number in the window. Without one: an agent whose folder is not open.
    pub session: Option<(usize, &'a Workspace, To)>,
    /// What wants something from you is first.
    pub agents: Vec<Who<'a>>,
}

impl Card<'_> {
    pub fn to(&self) -> Option<To> {
        self.session.as_ref().map(|(_, _, to)| to.clone())
    }

    pub fn key(&self) -> String {
        match (&self.session, self.agents.first()) {
            (Some((i, ..)), _) => format!("session-{i}"),
            (_, Some(w)) => w.key().0,
            _ => String::new(),
        }
    }
}

/// An agent to go to.
#[derive(Clone)]
pub enum Aim {
    Here(u64),
    Behind(Box<Background>),
}

impl Aim {
    pub fn of(w: &Who) -> Self {
        match w {
            Who::Here(a) => Aim::Here(a.id),
            Who::Behind(b) => Aim::Behind(Box::new((*b).clone())),
        }
    }
}

/// An agent of a session, or one that runs without one.
pub enum Who<'a> {
    Here(&'a Agent),
    Behind(&'a Background),
}

impl Who<'_> {
    pub fn key(&self) -> (String, u64) {
        match self {
            Who::Here(a) => (a.id.to_string(), a.info.since),
            Who::Behind(b) => (b.id.clone(), b.since),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Who::Here(a) => &a.info.name,
            Who::Behind(b) => &b.name,
        }
    }

    pub fn program(&self) -> &str {
        match self {
            Who::Here(a) => &a.info.program,
            Who::Behind(b) => &b.program,
        }
    }

    pub fn here(&self) -> Option<&Agent> {
        match self {
            Who::Here(a) => Some(a),
            Who::Behind(_) => None,
        }
    }

    pub fn behind(&self) -> Option<&Background> {
        match self {
            Who::Here(_) => None,
            Who::Behind(b) => Some(b),
        }
    }

    pub fn request(&self) -> Option<&Request> {
        match self {
            Who::Here(a) => a.info.request.as_ref(),
            Who::Behind(b) => b.request.as_ref(),
        }
    }

    /// It wants something, or has something new to show.
    pub fn waits(&self) -> bool {
        match self {
            Who::Here(a) => a.info.waits(),
            Who::Behind(b) => b.needs_you(),
        }
    }

    pub fn works(&self) -> bool {
        match self {
            Who::Here(a) => a.info.status == AgentStatus::Working,
            Who::Behind(b) => b.status == Some(AgentStatus::Working),
        }
    }

    pub fn done(&self) -> bool {
        matches!(self, Who::Here(a) if a.info.status == AgentStatus::Done && !a.info.seen)
    }
}
