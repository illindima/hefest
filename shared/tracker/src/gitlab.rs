//! Issues of a GitLab project, on gitlab.com and on a server of one's own.

use hefest_core::config::Connection;
use hefest_core::model::ticket::{Detail, Draft, Move, Stage, Ticket};
use serde_json::{Value, json};

use crate::github::stage;
use crate::http::{Method, Server, encoded};
use crate::{DONE, LISTED, Tracker, day, list, some, text};

#[derive(Debug)]
pub struct Gitlab {
    server: Server,
    issues: String,
}

impl Gitlab {
    pub fn new(to: &Connection, token: &str) -> Gitlab {
        let auth = ("PRIVATE-TOKEN", token.to_string());
        Gitlab {
            server: Server::new(&to.url, Some(auth), &[]),
            issues: format!("/api/v4/projects/{}/issues", encoded(&to.project)),
        }
    }

    fn ticket(issue: &Value) -> Ticket {
        let labels: Vec<String> = list(&issue["labels"]).map(text).collect();
        let open = issue["state"] == "opened";
        let number = issue["iid"].as_u64().unwrap_or_default();
        Ticket {
            key: format!("#{number}"),
            id: number.to_string(),
            title: text(&issue["title"]),
            stage: stage(open, &labels),
            status: if open { "Open" } else { "Closed" }.into(),
            kind: String::new(),
            labels,
            assignee: some(&issue["assignees"][0]["name"]),
            url: some(&issue["web_url"]),
            updated: day(&issue["updated_at"]),
            body: text(&issue["description"]),
        }
        .cleaned()
    }

    fn some_of(&self, state: &str, most: usize) -> Result<Vec<Ticket>, String> {
        let ask = format!(
            "{}?state={state}&order_by=updated_at&per_page={most}",
            self.issues
        );
        let found = self.server.get(&ask)?;
        Ok(list(&found).map(Gitlab::ticket).collect())
    }
}

impl Tracker for Gitlab {
    fn list(&self) -> Result<Vec<Ticket>, String> {
        let mut all = self.some_of("opened", LISTED)?;
        all.extend(self.some_of("closed", DONE)?);
        Ok(all)
    }

    fn open(&self, ticket: &Ticket) -> Result<Detail, String> {
        let path = format!("{}/{}", self.issues, encoded(&ticket.id));
        let ticket = Gitlab::ticket(&self.server.get(&path)?);
        let (id, name, stage) = match ticket.stage {
            Stage::Done => ("reopen", "Open", Stage::Todo),
            _ => ("close", "Closed", Stage::Done),
        };
        Ok(Detail {
            draft: Some(Draft::of(&ticket)),
            ticket,
            moves: vec![Move {
                id: id.into(),
                name: name.into(),
                stage,
            }],
        })
    }

    fn create(&self, title: &str, body: &str) -> Result<Ticket, String> {
        let new = json!({ "title": title, "description": body });
        let made = self.server.send(Method::Post, &self.issues, &new)?;
        Ok(Gitlab::ticket(&made))
    }

    fn set(&self, ticket: &Ticket, to: &Move) -> Result<(), String> {
        let path = format!("{}/{}", self.issues, encoded(&ticket.id));
        let body = json!({ "state_event": to.id });
        self.server.send(Method::Put, &path, &body).map(drop)
    }

    fn write(&self, ticket: &Ticket, new: &Draft) -> Result<(), String> {
        let path = format!("{}/{}", self.issues, encoded(&ticket.id));
        let body = json!({ "title": new.title, "description": new.body });
        self.server.send(Method::Put, &path, &body).map(drop)
    }
}
