//! Azure DevOps, in the cloud and on a server of one's own.

use std::collections::HashMap;
use std::sync::Mutex;

use hefest_core::config::Connection;
use hefest_core::model::ticket::{Detail, Move, Stage, Ticket};
use serde_json::{Value, json};

use crate::http::{Method, Server, base64, encoded};
use crate::{LISTED, RECENT, Tracker, day, html, list, remark, some, text};

const API: &str = "api-version=7.1";
const COMMENTS: &str = "api-version=7.1-preview.4";
const PATCH: &str = "application/json-patch+json";
const FIELDS: &str = "System.Title,System.State,System.WorkItemType,System.Tags,\
                      System.AssignedTo,System.ChangedDate";

#[derive(Debug)]
pub struct Azure {
    server: Server,
    /// The address of the project.
    site: String,
    project: String,
    query: String,
    /// The states of each type of work item, which do not change while one looks.
    states: Mutex<HashMap<String, Vec<Move>>>,
}

impl Azure {
    pub fn new(to: &Connection, token: &str) -> Azure {
        let auth = format!("Basic {}", base64(format!(":{token}").as_bytes()));
        let base = to.url.trim_end_matches('/');
        Azure {
            server: Server::new(base, Some(("Authorization", auth)), &[]),
            site: format!("{base}/{}", encoded(&to.project)),
            project: format!("/{}", encoded(&to.project)),
            query: to.query.clone(),
            states: Mutex::default(),
        }
    }

    fn wiql(&self) -> String {
        let more = match self.query.trim() {
            "" => String::new(),
            query => format!(" AND ({query})"),
        };
        format!(
            "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @project \
             AND [System.WorkItemType] NOT IN ('Test Case', 'Test Plan', 'Test Suite', \
             'Shared Steps', 'Shared Parameter') \
             AND ([System.State] NOT IN ('Closed', 'Done', 'Completed', 'Removed') \
             OR [System.ChangedDate] >= @Today - {RECENT}){more} \
             ORDER BY [System.ChangedDate] DESC"
        )
    }

    fn states(&self, kind: &str) -> Result<Vec<Move>, String> {
        let lock = || self.states.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(known) = lock().get(kind) {
            return Ok(known.clone());
        }
        let path = format!(
            "{}/_apis/wit/workitemtypes/{}/states?{API}",
            self.project,
            encoded(kind)
        );
        let found = self.server.get(&path)?;
        let states: Vec<Move> = list(&found["value"])
            .filter(|s| s["category"] != "Removed")
            .map(|s| Move {
                id: text(&s["name"]),
                name: text(&s["name"]),
                stage: match s["category"].as_str() {
                    Some("Proposed") => Stage::Todo,
                    Some("Completed") => Stage::Done,
                    // Resolved: somebody still has to look at it.
                    _ => Stage::Doing,
                },
            })
            .collect();
        lock().insert(kind.into(), states.clone());
        Ok(states)
    }

    fn ticket(&self, item: &Value) -> Result<Ticket, String> {
        let f = &item["fields"];
        let id = item["id"].as_u64().unwrap_or_default().to_string();
        let (kind, status) = (text(&f["System.WorkItemType"]), text(&f["System.State"]));
        let states = self.states(&kind)?;
        let state = states.iter().find(|s| s.name == status);
        let tags = f["System.Tags"].as_str().unwrap_or_default();
        Ok(Ticket {
            key: format!("#{id}"),
            url: Some(format!("{}/_workitems/edit/{id}", self.site)),
            id,
            title: text(&f["System.Title"]),
            // One that was removed is in no other state.
            stage: state.map_or(Stage::Done, |s| s.stage),
            status,
            kind,
            labels: tags
                .split(';')
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect(),
            assignee: some(&f["System.AssignedTo"]["displayName"]),
            updated: day(&f["System.ChangedDate"]),
            body: String::new(),
        }
        .cleaned())
    }

    fn item(&self, ticket: &Ticket) -> String {
        format!(
            "{}/_apis/wit/workitems/{}",
            self.project,
            encoded(&ticket.id)
        )
    }
}

impl Tracker for Azure {
    fn list(&self) -> Result<Vec<Ticket>, String> {
        let path = format!("{}/_apis/wit/wiql?$top={LISTED}&{API}", self.project);
        let ask = json!({ "query": self.wiql() });
        let found = self.server.send(Method::Post, &path, &ask)?;
        let ids: Vec<String> = list(&found["workItems"])
            .filter_map(|i| Some(i["id"].as_u64()?.to_string()))
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let path = format!(
            "{}/_apis/wit/workitems?ids={}&fields={FIELDS}&{API}",
            self.project,
            ids.join(",")
        );
        let items = self.server.get(&path)?;
        let mut all: Vec<Ticket> = list(&items["value"])
            .map(|i| self.ticket(i))
            .collect::<Result<_, _>>()?;
        // The answer need not be in the order that was asked for.
        all.sort_by_key(|t| ids.iter().position(|id| *id == t.id));
        Ok(all)
    }

    fn open(&self, ticket: &Ticket) -> Result<Detail, String> {
        let path = self.item(ticket);
        let (item, said) = std::thread::scope(|s| {
            let said = format!("{path}/comments?$top=50&{COMMENTS}");
            let said = s.spawn(move || self.server.get(&said));
            let item = self.server.get(&format!("{path}?{API}"));
            (item, said.join().unwrap_or(Ok(Value::Null)))
        });
        let (item, said) = (item?, said?);
        let mut found = self.ticket(&item)?;
        let parts = [
            ("", "System.Description"),
            ("Steps to reproduce", "Microsoft.VSTS.TCM.ReproSteps"),
            (
                "Acceptance criteria",
                "Microsoft.VSTS.Common.AcceptanceCriteria",
            ),
        ];
        for (title, field) in parts {
            let part = html::to_markdown(item["fields"][field].as_str().unwrap_or_default());
            if part.is_empty() {
                continue;
            }
            if !found.body.is_empty() {
                found.body.push_str("\n\n");
            }
            if !title.is_empty() {
                found.body.push_str(&format!("## {title}\n\n"));
            }
            found.body.push_str(&part);
        }
        let mut remarks: Vec<_> = list(&said["comments"])
            .map(|c| {
                let said = html::to_markdown(c["text"].as_str().unwrap_or_default());
                remark(&c["createdBy"]["displayName"], &c["createdDate"], said)
            })
            .collect();
        // The last one comes first.
        remarks.reverse();
        let moves = self.states(&found.kind)?;
        Ok(Detail {
            moves: moves
                .into_iter()
                .filter(|m| m.name != found.status)
                .collect(),
            remarks,
            ticket: found.cleaned(),
        })
    }

    fn create(&self, title: &str, body: &str) -> Result<Ticket, String> {
        let add = |field: &str, value: &str| json!({ "op": "add", "path": format!("/fields/{field}"), "value": value });
        let mut new = vec![add("System.Title", title)];
        if !body.is_empty() {
            new.push(add("System.Description", &html::from_text(body)));
        }
        let path = format!("{}/_apis/wit/workitems/$Task?{API}", self.project);
        let made = self
            .server
            .ask(Method::Post, &path, Some(&Value::Array(new)), PATCH)?;
        self.ticket(&made)
    }

    fn set(&self, ticket: &Ticket, to: &Move) -> Result<(), String> {
        let change = json!([{ "op": "add", "path": "/fields/System.State", "value": to.id }]);
        let path = format!("{}?{API}", self.item(ticket));
        let done = self.server.ask(Method::Patch, &path, Some(&change), PATCH);
        done.map(drop)
    }

    fn say(&self, ticket: &Ticket, said: &str) -> Result<(), String> {
        let path = format!("{}/comments?{COMMENTS}", self.item(ticket));
        let body = json!({ "text": html::from_text(said) });
        self.server.send(Method::Post, &path, &body).map(drop)
    }
}
