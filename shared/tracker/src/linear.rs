//! Issues of a team in Linear, which is asked in GraphQL.

use hefest_core::config::Connection;
use hefest_core::model::ticket::{Detail, Move, Stage, Ticket};
use serde_json::{Value, json};

use crate::http::{Method, Server};
use crate::{DONE, LISTED, Tracker, day, list, remark, some, text};

const FIELDS: &str = "id identifier title url updatedAt state { name type } \
                      assignee { displayName } labels(first: 10) { nodes { name } }";

#[derive(Debug)]
pub struct Linear {
    server: Server,
    team: String,
}

fn stage(state: &Value) -> Stage {
    match state["type"].as_str() {
        Some("started") => Stage::Doing,
        Some("completed" | "canceled" | "duplicate") => Stage::Done,
        _ => Stage::Todo,
    }
}

impl Linear {
    pub fn new(to: &Connection, token: &str) -> Linear {
        let auth = ("Authorization", token.to_string());
        Linear {
            server: Server::new(&to.url, Some(auth), &[]),
            team: to.project.clone(),
        }
    }

    fn ask(&self, query: &str, with: Value) -> Result<Value, String> {
        let body = json!({ "query": query, "variables": with });
        let mut said = self.server.send(Method::Post, "/graphql", &body)?;
        // What went wrong comes with an answer that looks fine.
        if let Some(e) = said["errors"][0]["message"].as_str() {
            return Err(format!("Linear: {e}"));
        }
        Ok(said["data"].take())
    }

    fn ticket(issue: &Value) -> Ticket {
        Ticket {
            key: text(&issue["identifier"]),
            id: text(&issue["id"]),
            title: text(&issue["title"]),
            stage: stage(&issue["state"]),
            status: text(&issue["state"]["name"]),
            kind: String::new(),
            labels: list(&issue["labels"]["nodes"])
                .map(|l| text(&l["name"]))
                .collect(),
            assignee: some(&issue["assignee"]["displayName"]),
            url: some(&issue["url"]),
            updated: day(&issue["updatedAt"]),
            body: text(&issue["description"]),
        }
        .cleaned()
    }
}

impl Tracker for Linear {
    fn list(&self) -> Result<Vec<Ticket>, String> {
        let part = |name: &str, state: &str, most: usize| {
            format!(
                "{name}: issues(first: {most}, orderBy: updatedAt, filter: \
                 {{ team: {{ key: {{ eq: $team }} }}, state: {{ type: {{ {state} }} }} }}) \
                 {{ nodes {{ {FIELDS} }} }} "
            )
        };
        let query = format!(
            "query($team: String!) {{ {}{}}}",
            part(
                "open",
                r#"nin: ["completed", "canceled", "duplicate"]"#,
                LISTED
            ),
            part("done", r#"eq: "completed""#, DONE),
        );
        let found = self.ask(&query, json!({ "team": self.team }))?;
        let nodes = ["open", "done"].into_iter();
        let all = nodes.flat_map(|n| list(&found[n]["nodes"]).map(Linear::ticket));
        Ok(all.collect())
    }

    fn open(&self, ticket: &Ticket) -> Result<Detail, String> {
        let query = format!(
            "query($id: String!) {{ issue(id: $id) {{ {FIELDS} description \
             team {{ states {{ nodes {{ id name type position }} }} }} \
             comments(first: 100) {{ nodes {{ body createdAt user {{ displayName }} }} }} }} }}"
        );
        let found = self.ask(&query, json!({ "id": ticket.id }))?;
        let issue = &found["issue"];
        let ticket = Linear::ticket(issue);
        let mut states: Vec<&Value> = list(&issue["team"]["states"]["nodes"]).collect();
        let place = |s: &Value| s["position"].as_f64().unwrap_or_default();
        states.sort_by(|a, b| {
            let order = |s| Stage::ALL.iter().position(|x| *x == stage(s));
            order(a).cmp(&order(b)).then(place(a).total_cmp(&place(b)))
        });
        let mut said: Vec<&Value> = list(&issue["comments"]["nodes"]).collect();
        said.sort_by_key(|c| text(&c["createdAt"]));
        Ok(Detail {
            moves: states
                .into_iter()
                .filter(|s| s["name"].as_str() != Some(&ticket.status))
                .map(|s| Move {
                    id: text(&s["id"]),
                    name: text(&s["name"]),
                    stage: stage(s),
                })
                .collect(),
            remarks: said
                .into_iter()
                .map(|c| remark(&c["user"]["displayName"], &c["createdAt"], text(&c["body"])))
                .collect(),
            ticket,
        })
    }

    fn create(&self, title: &str, body: &str) -> Result<Ticket, String> {
        let query = "query($team: String!) { teams(first: 1, filter: { key: { eq: $team } }) \
                     { nodes { id } } }";
        let found = self.ask(query, json!({ "team": self.team }))?;
        let team = found["teams"]["nodes"][0]["id"].as_str();
        let team = team.ok_or(format!("Linear has no team {}", self.team))?;
        let query = format!(
            "mutation($new: IssueCreateInput!) \
             {{ issueCreate(input: $new) {{ success issue {{ {FIELDS} }} }} }}"
        );
        let new = json!({ "teamId": team, "title": title, "description": body });
        let made = self.ask(&query, json!({ "new": new }))?;
        match &made["issueCreate"]["issue"] {
            Value::Null => Err("Linear did not create it".into()),
            issue => Ok(Linear::ticket(issue)),
        }
    }

    fn set(&self, ticket: &Ticket, to: &Move) -> Result<(), String> {
        let query = "mutation($id: String!, $to: IssueUpdateInput!) \
                     { issueUpdate(id: $id, input: $to) { success } }";
        let with = json!({ "id": ticket.id, "to": { "stateId": to.id } });
        self.ask(query, with).map(drop)
    }

    fn say(&self, ticket: &Ticket, said: &str) -> Result<(), String> {
        let query = "mutation($new: CommentCreateInput!) \
                     { commentCreate(input: $new) { success } }";
        let with = json!({ "new": { "issueId": ticket.id, "body": said } });
        self.ask(query, with).map(drop)
    }
}
