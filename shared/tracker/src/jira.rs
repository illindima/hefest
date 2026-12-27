//! Jira Cloud and Jira Data Center, version 2 of the REST API: it takes text as text.

use hefest_core::config::Connection;
use hefest_core::model::ticket::{Detail, Draft, Markup, Move, Stage, Ticket};
use serde_json::{Value, json};

use crate::http::{Method, Server, base64, encoded};
use crate::{LISTED, RECENT, Tracker, day, html, list, some, text};

const FIELDS: &str = "summary,status,issuetype,labels,assignee,updated";

#[derive(Debug)]
pub struct Jira {
    server: Server,
    site: String,
    project: String,
    query: String,
    cloud: bool,
}

impl Jira {
    pub fn new(to: &Connection, token: &str) -> Jira {
        // Tokens of the cloud belong to an account, those of a server say whose they are.
        let auth = if to.user.is_empty() {
            format!("Bearer {token}")
        } else {
            format!(
                "Basic {}",
                base64(format!("{}:{token}", to.user).as_bytes())
            )
        };
        Jira {
            server: Server::new(&to.url, Some(("Authorization", auth)), &[]),
            site: to.url.trim_end_matches('/').into(),
            project: to.project.clone(),
            query: to.query.clone(),
            cloud: to.wants_user(),
        }
    }

    fn jql(&self) -> String {
        let project = self.project.replace(['"', '\\'], "");
        let mut jql = format!(
            "project = \"{project}\" AND (statusCategory != Done OR updated >= -{RECENT}d)"
        );
        if !self.query.trim().is_empty() {
            jql.push_str(&format!(" AND ({})", self.query.trim()));
        }
        jql + " ORDER BY updated DESC"
    }

    fn ticket(&self, issue: &Value) -> Ticket {
        let f = &issue["fields"];
        let key = text(&issue["key"]);
        Ticket {
            url: Some(format!("{}/browse/{key}", self.site)),
            id: key.clone(),
            key,
            title: text(&f["summary"]),
            stage: stage(&f["status"]),
            status: text(&f["status"]["name"]),
            kind: text(&f["issuetype"]["name"]),
            labels: list(&f["labels"]).map(text).collect(),
            assignee: some(&f["assignee"]["displayName"]),
            updated: day(&f["updated"]),
            body: String::new(),
        }
        .cleaned()
    }

    fn issue(ticket: &Ticket) -> String {
        format!("/rest/api/2/issue/{}", encoded(&ticket.id))
    }
}

/// Every status is in one of three categories, whatever it is called.
fn stage(status: &Value) -> Stage {
    match status["statusCategory"]["key"].as_str() {
        Some("done") => Stage::Done,
        Some("new" | "undefined") | None => Stage::Todo,
        Some(_) => Stage::Doing,
    }
}

impl Tracker for Jira {
    fn list(&self) -> Result<Vec<Ticket>, String> {
        // The cloud has given up the old address, and servers do not know the new one.
        let search = if self.cloud { "search/jql" } else { "search" };
        let jql = encoded(&self.jql());
        let path = format!("/rest/api/2/{search}?jql={jql}&maxResults={LISTED}&fields={FIELDS}");
        let found = self.server.get(&path)?;
        Ok(list(&found["issues"]).map(|i| self.ticket(i)).collect())
    }

    fn open(&self, ticket: &Ticket) -> Result<Detail, String> {
        let path = Jira::issue(ticket);
        let ask = format!("{path}?fields={FIELDS},description&expand=renderedFields");
        // Both at once: each takes a moment.
        let (issue, moves) = std::thread::scope(|s| {
            let moves = s.spawn(|| self.server.get(&format!("{path}/transitions")));
            let issue = self.server.get(&ask);
            (issue, moves.join().unwrap_or(Ok(Value::Null)))
        });
        let (issue, moves) = (issue?, moves?);
        let shown = &issue["renderedFields"];
        // Jira's own markup is hard to read: as HTML it can be shown.
        let mut found = self.ticket(&issue);
        let written = &issue["fields"]["description"];
        found.body = match shown["description"].as_str().filter(|h| !h.is_empty()) {
            Some(html) => html::to_markdown(html),
            None => text(written),
        };
        Ok(Detail {
            draft: Some(Draft::written(&found.title, &text(written), Markup::Jira)),
            moves: list(&moves["transitions"])
                .map(|t| Move {
                    id: text(&t["id"]),
                    name: text(&t["to"]["name"]),
                    stage: stage(&t["to"]),
                })
                .collect(),
            ticket: found.cleaned(),
        })
    }

    fn create(&self, title: &str, body: &str) -> Result<Ticket, String> {
        // What a project calls a task is up to it, also in which language.
        let path = format!("/rest/api/2/project/{}", encoded(&self.project));
        let project = self.server.get(&path)?;
        let kinds = || list(&project["issueTypes"]).filter(|k| k["subtask"] != json!(true));
        let kind = kinds().find(|k| k["name"] == "Task").or(kinds().next());
        let kind = kind.ok_or("This project has no kind of issue you may create")?;
        let new = json!({ "fields": {
            "project": { "key": self.project },
            "issuetype": { "id": kind["id"] },
            "summary": title,
            "description": body,
        }});
        let made = self.server.send(Method::Post, "/rest/api/2/issue", &new)?;
        let path = format!(
            "/rest/api/2/issue/{}?fields={FIELDS}",
            encoded(&text(&made["key"]))
        );
        Ok(self.ticket(&self.server.get(&path)?))
    }

    fn set(&self, ticket: &Ticket, to: &Move) -> Result<(), String> {
        let path = format!("{}/transitions", Jira::issue(ticket));
        let body = json!({ "transition": { "id": to.id } });
        self.server.send(Method::Post, &path, &body).map(drop)
    }

    fn write(&self, ticket: &Ticket, new: &Draft) -> Result<(), String> {
        let body = json!({ "fields": { "summary": new.title, "description": new.body } });
        let path = Jira::issue(ticket);
        self.server.send(Method::Put, &path, &body).map(drop)
    }
}
