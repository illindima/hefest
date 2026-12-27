//! Tickets: the project's own in `.hefest/tasks/` ([`own`]), and those of Jira, Azure DevOps,
//! GitHub, GitLab and Linear ([`connect`]). All of them are a [`Tracker`].
//!
//! Which servers are asked is the user's choice alone (`trackers.yaml` beside `config.yaml`): a
//! project's files cannot make Hefest send a token anywhere.

mod azure;
pub mod desk;
mod github;
mod gitlab;
mod html;
mod http;
mod jira;
mod linear;
pub mod own;
pub mod tokens;

use hefest_core::config::{Connection, Service};
use hefest_core::model::ticket::{Detail, Draft, Move, Ticket};
use serde_json::Value;

/// Days for which something done is still listed, where the tracker can tell.
const RECENT: u32 = 14;
/// How many are listed at most, and how many of those that are done where the days do not say.
const LISTED: usize = 100;
const DONE: usize = 20;

/// Where tickets are. Everything here blocks: call it off the UI thread.
pub trait Tracker: std::fmt::Debug + Send + Sync {
    /// Those to do, in progress, and done lately; the last changed first.
    fn list(&self) -> Result<Vec<Ticket>, String>;
    fn open(&self, ticket: &Ticket) -> Result<Detail, String>;
    fn create(&self, title: &str, body: &str) -> Result<Ticket, String>;
    fn set(&self, ticket: &Ticket, to: &Move) -> Result<(), String>;
    /// Writes its title and description, whatever is there.
    fn write(&self, ticket: &Ticket, new: &Draft) -> Result<(), String>;

    /// Gives it another title and description, unless they are not `old` any more: what somebody
    /// else wrote meanwhile is not written over.
    fn change(&self, ticket: &Ticket, old: &Draft, new: &Draft) -> Result<(), String> {
        if new.title.trim().is_empty() {
            return Err("A task needs a title".into());
        }
        let now = self.open(ticket)?.draft;
        let now = now.ok_or("It has a form that would be lost here")?;
        if now.says_the_same(new) {
            return Ok(());
        }
        if !now.says_the_same(old) || now.markup != old.markup {
            return Err("Somebody else has changed it meanwhile. It is not saved.".into());
        }
        self.write(ticket, new)
    }
}

/// `token` belongs to the server of this connection.
pub fn connect(to: &Connection, token: &str) -> Result<Box<dyn Tracker>, String> {
    to.check()?;
    let token = token.trim();
    if token.is_empty() {
        return Err(format!("{} has no token yet: connect it again", to.name));
    }
    if to.wants_user() && to.user.is_empty() {
        return Err(format!(
            "{}: Jira Cloud wants the address of your account, too (user in trackers.yaml)",
            to.name
        ));
    }
    Ok(match to.service {
        Service::Jira => Box::new(jira::Jira::new(to, token)),
        Service::Azure => Box::new(azure::Azure::new(to, token)),
        Service::Github => Box::new(github::Github::new(to, token)),
        Service::Gitlab => Box::new(gitlab::Gitlab::new(to, token)),
        Service::Linear => Box::new(linear::Linear::new(to, token)),
    })
}

// ---- reading answers -----------------------------------------------------------------------

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn some(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

/// `2026-12-25T10:00:00Z` → `2026-12-25`.
fn day(v: &Value) -> Option<String> {
    let day = v.as_str()?.get(..10)?;
    day.bytes()
        .all(|b| b.is_ascii_digit() || b == b'-')
        .then(|| day.to_string())
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
