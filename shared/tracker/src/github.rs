//! Issues of a GitHub repository, on github.com and on a server of one's own.

use hefest_core::config::Connection;
use hefest_core::model::ticket::{Detail, Draft, Move, Stage, Ticket};
use serde_json::{Value, json};

use crate::http::{Method, Server, encoded};
use crate::{DONE, LISTED, Tracker, day, list, some, text};

#[derive(Debug)]
pub struct Github {
    server: Server,
    issues: String,
}

/// GitHub's own issues are open or closed. Teams say with a label that somebody is at it.
pub fn stage(open: bool, labels: &[String]) -> Stage {
    let doing = |l: &String| {
        let l = l.rsplit([':', '/']).next().unwrap_or(l);
        Stage::parse(l) == Some(Stage::Doing)
    };
    match open {
        false => Stage::Done,
        true if labels.iter().any(doing) => Stage::Doing,
        true => Stage::Todo,
    }
}

impl Github {
    pub fn new(to: &Connection, token: &str) -> Github {
        // No version is asked for: servers of one's own refuse those they do not know.
        let headers = ["Accept: application/vnd.github+json"];
        let auth = ("Authorization", format!("Bearer {token}"));
        let repo: Vec<String> = to.project.split('/').map(encoded).collect();
        Github {
            server: Server::new(&to.url, Some(auth), &headers),
            issues: format!("/repos/{}/issues", repo.join("/")),
        }
    }

    fn ticket(issue: &Value) -> Ticket {
        let labels: Vec<String> = list(&issue["labels"]).map(|l| text(&l["name"])).collect();
        let open = issue["state"] == "open";
        let number = issue["number"].as_u64().unwrap_or_default();
        Ticket {
            key: format!("#{number}"),
            id: number.to_string(),
            title: text(&issue["title"]),
            stage: stage(open, &labels),
            status: match issue["state_reason"].as_str() {
                _ if open => "Open".into(),
                Some("not_planned") => "Not planned".into(),
                Some("duplicate") => "Duplicate".into(),
                _ => "Closed".into(),
            },
            kind: text(&issue["type"]["name"]),
            labels,
            assignee: some(&issue["assignees"][0]["login"]),
            url: some(&issue["html_url"]),
            updated: day(&issue["updated_at"]),
            body: text(&issue["body"]),
        }
        .cleaned()
    }

    fn some_of(&self, state: &str, most: usize) -> Result<Vec<Ticket>, String> {
        let ask = format!(
            "{}?state={state}&sort=updated&direction=desc&per_page={most}",
            self.issues
        );
        let found = self.server.get(&ask)?;
        // GitHub counts pull requests as issues.
        let issues = list(&found).filter(|i| i["pull_request"].is_null());
        Ok(issues.map(Github::ticket).collect())
    }
}

impl Tracker for Github {
    fn list(&self) -> Result<Vec<Ticket>, String> {
        let mut all = self.some_of("open", LISTED)?;
        all.extend(self.some_of("closed", DONE)?);
        Ok(all)
    }

    fn open(&self, ticket: &Ticket) -> Result<Detail, String> {
        let path = format!("{}/{}", self.issues, encoded(&ticket.id));
        let issue = self.server.get(&path)?;
        let ticket = Github::ticket(&issue);
        let to = |id: &str, name: &str, stage| Move {
            id: id.into(),
            name: name.into(),
            stage,
        };
        let moves = if ticket.stage == Stage::Done {
            vec![to("reopened", "Open", Stage::Todo)]
        } else {
            vec![
                to("completed", "Closed", Stage::Done),
                to("not_planned", "Not planned", Stage::Done),
            ]
        };
        Ok(Detail {
            draft: Some(Draft::of(&ticket)),
            ticket,
            moves,
        })
    }

    fn create(&self, title: &str, body: &str) -> Result<Ticket, String> {
        let new = json!({ "title": title, "body": body });
        let made = self.server.send(Method::Post, &self.issues, &new)?;
        Ok(Github::ticket(&made))
    }

    fn set(&self, ticket: &Ticket, to: &Move) -> Result<(), String> {
        let path = format!("{}/{}", self.issues, encoded(&ticket.id));
        let state = if to.stage == Stage::Done {
            "closed"
        } else {
            "open"
        };
        let body = json!({ "state": state, "state_reason": to.id });
        self.server.send(Method::Patch, &path, &body).map(drop)
    }

    fn write(&self, ticket: &Ticket, new: &Draft) -> Result<(), String> {
        let path = format!("{}/{}", self.issues, encoded(&ticket.id));
        let body = json!({ "title": new.title, "body": new.body });
        self.server.send(Method::Patch, &path, &body).map(drop)
    }
}
