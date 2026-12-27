//! Each service against a small server that answers as its documentation says.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use hefest_core::config::{Connection, Service};
use hefest_core::model::ticket::{Stage, Ticket};
use hefest_tracker::{Tracker, connect};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
struct Asked {
    /// `GET /path?query`
    line: String,
    head: String,
    body: Value,
}

struct Fake {
    url: String,
    asked: Arc<Mutex<Vec<Asked>>>,
}

/// Answers with the first of `answers` whose words are all in the request (its line and body).
fn serve(answers: Vec<(&'static [&'static str], Value)>) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked: Arc<Mutex<Vec<Asked>>> = Arc::default();
    let seen = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut bytes = Vec::new();
            let mut part = [0; 4096];
            let (head, body) = loop {
                let n = stream.read(&mut part).unwrap();
                bytes.extend_from_slice(&part[..n]);
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    assert!(n > 0);
                    continue;
                };
                let length = head.lines().find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    (name.eq_ignore_ascii_case("content-length"))
                        .then(|| value.trim().parse().ok())?
                });
                if n == 0 || body.len() >= length.unwrap_or(0) {
                    break (head.to_string(), body.to_string());
                }
            };
            let line = head.lines().next().unwrap().replace(" HTTP/1.1", "");
            let all = format!("{line} {body}");
            let found = answers
                .iter()
                .find(|(words, _)| words.iter().all(|w| all.contains(w)));
            let (code, answer) = match found {
                Some((_, Value::Null)) => ("204 No Content", String::new()),
                Some((_, v)) => ("200 OK", v.to_string()),
                None => ("404 Not Found", json!({ "message": "What?" }).to_string()),
            };
            seen.lock().unwrap().push(Asked {
                line,
                head,
                body: serde_json::from_str(&body).unwrap_or_default(),
            });
            let length = answer.len();
            let _ = write!(
                stream,
                "HTTP/1.1 {code}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{answer}"
            );
        }
    });
    Fake { url, asked }
}

impl Fake {
    fn connection(&self, service: Service, project: &str) -> Connection {
        let mut c = Connection::from_address(Service::Github.example()).unwrap();
        c.service = service;
        c.url = self.url.clone();
        c.project = project.into();
        c
    }

    fn connect(&self, service: Service, project: &str) -> Box<dyn Tracker> {
        connect(&self.connection(service, project), "secret").unwrap()
    }

    fn last(&self) -> Asked {
        self.asked.lock().unwrap().last().unwrap().clone()
    }
}

fn brief(all: &[Ticket]) -> Vec<(&str, Stage, &str)> {
    all.iter()
        .map(|t| (t.key.as_str(), t.stage, t.status.as_str()))
        .collect()
}

#[test]
fn jira() {
    let issue = |key: &str, category: &str, status: &str| {
        json!({ "key": key, "fields": {
            "summary": "Cart forgets", "labels": ["web"], "issuetype": { "name": "Bug" },
            "status": { "name": status, "statusCategory": { "key": category } },
            "assignee": { "displayName": "Olha" }, "updated": "2026-12-24T10:00:00.000+0000",
        }})
    };
    let mut whole = issue("SHOP-1", "indeterminate", "In Review");
    whole["fields"]["comment"] = json!({ "comments": [
        { "author": { "displayName": "Ivan" }, "created": "2026-12-25T01:00:00.000+0000",
          "body": "*Same*" }] });
    whole["renderedFields"] = json!({
        "description": "<p>It is <b>empty</b></p>",
        "comment": { "comments": [{ "body": "<b>Same</b> here" }] },
    });
    let fake = serve(vec![
        (
            &["GET /rest/api/2/search?jql="],
            json!({ "issues": [issue("SHOP-1", "indeterminate", "In Review"),
                               issue("SHOP-2", "new", "Backlog"), issue("SHOP-3", "done", "Shipped")] }),
        ),
        (
            &["GET /rest/api/2/issue/SHOP-1/transitions"],
            json!({ "transitions": [{ "id": "31", "name": "Ship it",
                "to": { "name": "Shipped", "statusCategory": { "key": "done" } } }] }),
        ),
        (&["POST /rest/api/2/issue/SHOP-1/transitions"], Value::Null),
        (
            &["POST /rest/api/2/issue/SHOP-1/comment"],
            json!({ "id": "1" }),
        ),
        (&["GET /rest/api/2/issue/SHOP-1?"], whole),
        (
            &["GET /rest/api/2/project/SHOP"],
            json!({ "issueTypes": [{ "id": "5", "name": "Unteraufgabe", "subtask": true },
                                   { "id": "7", "name": "Aufgabe", "subtask": false }] }),
        ),
        (&["POST /rest/api/2/issue "], json!({ "key": "SHOP-9" })),
        (
            &["GET /rest/api/2/issue/SHOP-9?"],
            issue("SHOP-9", "new", "Backlog"),
        ),
    ]);
    let jira = fake.connect(Service::Jira, "SHOP");
    let all = jira.list().unwrap();
    assert_eq!(
        brief(&all),
        [
            ("SHOP-1", Stage::Doing, "In Review"),
            ("SHOP-2", Stage::Todo, "Backlog"),
            ("SHOP-3", Stage::Done, "Shipped")
        ]
    );
    let asked = fake.last();
    assert!(
        asked.line.contains("project%20%3D%20%22SHOP%22"),
        "{}",
        asked.line
    );
    assert!(asked.head.contains("Authorization: Bearer secret"));
    assert_eq!(all[0].url, Some(format!("{}/browse/SHOP-1", fake.url)));

    let detail = jira.open(&all[0]).unwrap();
    assert_eq!(detail.ticket.body, "It is **empty**");
    assert_eq!(detail.remarks[0].text, "**Same** here");
    assert_eq!(detail.remarks[0].date, "2026-12-25");
    assert_eq!(
        (detail.moves[0].name.as_str(), detail.moves[0].stage),
        ("Shipped", Stage::Done)
    );
    jira.set(&all[0], &detail.moves[0]).unwrap();
    assert_eq!(fake.last().body, json!({ "transition": { "id": "31" } }));
    jira.say(&all[0], "Say \"hi\"\n\\ and ü").unwrap();
    assert_eq!(fake.last().body, json!({ "body": "Say \"hi\"\n\\ and ü" }));
    assert_eq!(jira.create("New", "Text").unwrap().key, "SHOP-9");
    let asked = fake.asked.lock().unwrap().clone();
    let made = asked
        .iter()
        .find(|a| a.line == "POST /rest/api/2/issue")
        .unwrap();
    assert_eq!(made.body["fields"]["issuetype"], json!({ "id": "7" }));
    let unknown = Ticket {
        id: "SHOP-77".into(),
        ..Ticket::default()
    };
    let error = jira.open(&unknown).unwrap_err();
    assert!(
        error.contains("not found") && error.contains("What?"),
        "{error}"
    );
}

#[test]
fn azure() {
    let item = |id: u64, state: &str| {
        json!({ "id": id, "fields": {
            "System.Title": "Cart forgets", "System.State": state, "System.WorkItemType": "Bug",
            "System.Tags": "web; cart", "System.AssignedTo": { "displayName": "Olha" },
            "System.ChangedDate": "2026-12-24T10:00:00.1Z",
            "System.Description": "<div>It is empty</div>",
            "Microsoft.VSTS.TCM.ReproSteps": "<ol><li>Sign in</li></ol>",
        }})
    };
    let state = |name: &str, category: &str| json!({ "name": name, "category": category });
    let fake = serve(vec![
        (
            &["POST /My%20Shop/_apis/wit/wiql?$top="],
            json!({ "workItems": [{ "id": 12 }, { "id": 7 }] }),
        ),
        (
            &["GET /My%20Shop/_apis/wit/workitems?ids=12,7&"],
            json!({ "value": [item(7, "New"), item(12, "Active")] }),
        ),
        (
            &["/_apis/wit/workitemtypes/Bug/states"],
            json!({ "value": [state("New", "Proposed"), state("Active", "InProgress"),
                              state("Closed", "Completed"), state("Removed", "Removed")] }),
        ),
        (
            &["GET /My%20Shop/_apis/wit/workitems/12/comments"],
            json!({ "comments": [
                { "text": "Second", "createdBy": { "displayName": "Ivan" }, "createdDate": "2026-12-25T1" },
                { "text": "<p>First</p>", "createdBy": { "displayName": "Olha" }, "createdDate": "2026-12-24T1" }] }),
        ),
        (
            &["POST /My%20Shop/_apis/wit/workitems/12/comments"],
            json!({ "id": 1 }),
        ),
        (
            &["GET /My%20Shop/_apis/wit/workitems/12?"],
            item(12, "Active"),
        ),
        (
            &["PATCH /My%20Shop/_apis/wit/workitems/12?"],
            item(12, "Closed"),
        ),
        (
            &["POST /My%20Shop/_apis/wit/workitems/$Task?"],
            item(13, "New"),
        ),
    ]);
    let azure = fake.connect(Service::Azure, "My Shop");
    let all = azure.list().unwrap();
    assert_eq!(
        brief(&all),
        [("#12", Stage::Doing, "Active"), ("#7", Stage::Todo, "New")]
    );
    // ":secret"
    assert!(
        fake.last()
            .head
            .contains("Authorization: Basic OnNlY3JldA==")
    );
    assert_eq!(all[0].labels, ["web", "cart"]);
    let detail = azure.open(&all[0]).unwrap();
    assert_eq!(
        detail.ticket.body,
        "It is empty\n\n## Steps to reproduce\n\n1. Sign in"
    );
    let said: Vec<_> = detail.remarks.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(said, ["First", "Second"]);
    let names: Vec<_> = detail.moves.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["New", "Closed"]);
    azure.set(&all[0], &detail.moves[1]).unwrap();
    let asked = fake.last();
    assert!(
        asked
            .head
            .contains("Content-Type: application/json-patch+json")
    );
    assert_eq!(asked.body[0]["value"], "Closed");
    azure.say(&all[0], "a < b\nc").unwrap();
    assert_eq!(fake.last().body, json!({ "text": "a &lt; b<br>c" }));
    assert_eq!(azure.create("New", "").unwrap().key, "#13");
}

#[test]
fn github() {
    let issue = |n: u64, state: &str, labels: &[&str]| {
        let labels: Vec<Value> = labels.iter().map(|l| json!({ "name": l })).collect();
        json!({ "number": n, "title": "Cart forgets", "state": state, "labels": labels,
            "body": "It is empty", "assignees": [{ "login": "olha" }],
            "html_url": format!("https://github.com/acme/shop/issues/{n}"),
            "updated_at": "2026-12-24T10:00:00Z" })
    };
    let mut pull = issue(3, "open", &[]);
    pull["pull_request"] = json!({ "url": "x" });
    let fake = serve(vec![
        (
            &["GET /repos/acme/shop/issues?state=open"],
            json!([
                issue(1, "open", &["status: in progress"]),
                pull,
                issue(2, "open", &["bug"])
            ]),
        ),
        (
            &["GET /repos/acme/shop/issues?state=closed"],
            json!([issue(4, "closed", &[])]),
        ),
        (
            &["GET /repos/acme/shop/issues/1/comments"],
            json!([{ "user": { "login": "ivan" }, "created_at": "2026-12-25T1", "body": "Same" }]),
        ),
        (&["GET /repos/acme/shop/issues/1"], issue(1, "open", &[])),
        (
            &["PATCH /repos/acme/shop/issues/1"],
            issue(1, "closed", &[]),
        ),
        (
            &["POST /repos/acme/shop/issues/1/comments"],
            json!({ "id": 1 }),
        ),
        (&["POST /repos/acme/shop/issues"], issue(5, "open", &[])),
    ]);
    let github = fake.connect(Service::Github, "acme/shop");
    let all = github.list().unwrap();
    assert_eq!(
        brief(&all),
        [
            ("#1", Stage::Doing, "Open"),
            ("#2", Stage::Todo, "Open"),
            ("#4", Stage::Done, "Closed")
        ]
    );
    let detail = github.open(&all[0]).unwrap();
    assert_eq!(
        (detail.ticket.body.as_str(), detail.remarks.len()),
        ("It is empty", 1)
    );
    github.set(&all[0], &detail.moves[0]).unwrap();
    assert_eq!(
        fake.last().body,
        json!({ "state": "closed", "state_reason": "completed" })
    );
    github.say(&all[0], "Done").unwrap();
    assert_eq!(github.create("New", "").unwrap().key, "#5");
}

#[test]
fn gitlab() {
    let issue = |n: u64, state: &str| {
        json!({ "iid": n, "title": "Cart forgets", "state": state, "labels": ["bug"],
            "description": "It is empty", "assignees": [], "updated_at": "2026-12-24T1",
            "web_url": format!("https://gitlab.com/acme/shop/-/issues/{n}") })
    };
    let fake = serve(vec![
        (
            &["GET /api/v4/projects/acme%2Fshop/issues?state=opened"],
            json!([issue(1, "opened")]),
        ),
        (
            &["GET /api/v4/projects/acme%2Fshop/issues?state=closed"],
            json!([issue(2, "closed")]),
        ),
        (
            &["GET /api/v4/projects/acme%2Fshop/issues/1/notes"],
            json!([{ "body": "closed", "system": true, "author": { "name": "x" }, "created_at": "2026-12-25T1" },
                   { "body": "Same", "system": false, "author": { "name": "Ivan" }, "created_at": "2026-12-25T1" }]),
        ),
        (
            &["GET /api/v4/projects/acme%2Fshop/issues/1"],
            issue(1, "opened"),
        ),
        (
            &["PUT /api/v4/projects/acme%2Fshop/issues/1"],
            issue(1, "closed"),
        ),
        (
            &["POST /api/v4/projects/acme%2Fshop/issues/1/notes"],
            json!({ "id": 1 }),
        ),
        (
            &["POST /api/v4/projects/acme%2Fshop/issues"],
            issue(3, "opened"),
        ),
    ]);
    let gitlab = fake.connect(Service::Gitlab, "acme/shop");
    let all = gitlab.list().unwrap();
    assert_eq!(
        brief(&all),
        [("#1", Stage::Todo, "Open"), ("#2", Stage::Done, "Closed")]
    );
    assert!(fake.last().head.contains("PRIVATE-TOKEN: secret"));
    let detail = gitlab.open(&all[0]).unwrap();
    assert_eq!(detail.remarks.len(), 1);
    gitlab.set(&all[0], &detail.moves[0]).unwrap();
    assert_eq!(fake.last().body, json!({ "state_event": "close" }));
    gitlab.say(&all[0], "Done").unwrap();
    assert_eq!(gitlab.create("New", "").unwrap().key, "#3");
}

#[test]
fn linear() {
    let state = |id: &str, name: &str, kind: &str, position: f64| json!({ "id": id, "name": name, "type": kind, "position": position });
    let issue = |key: &str, state: Value| {
        json!({ "id": format!("id-{key}"), "identifier": key, "title": "Cart forgets",
            "url": "https://linear.app/acme/issue/ENG-1", "updatedAt": "2026-12-24T1",
            "state": state, "assignee": null, "labels": { "nodes": [{ "name": "web" }] } })
    };
    let mut whole = issue("ENG-1", state("b", "Doing", "started", 2.));
    whole["description"] = json!("It is empty");
    whole["team"] = json!({ "states": { "nodes": [state("c", "Done", "completed", 3.),
        state("b", "Doing", "started", 2.), state("r", "Review", "started", 5.),
        state("a", "Backlog", "backlog", 0.)] } });
    whole["comments"] = json!({ "nodes": [
        { "body": "Two", "createdAt": "2026-12-25T2", "user": { "displayName": "Ivan" } },
        { "body": "One", "createdAt": "2026-12-25T1", "user": null }] });
    let fake = serve(vec![
        (
            &["open: issues"],
            json!({ "data": {
            "open": { "nodes": [issue("ENG-1", state("b", "Doing", "started", 2.))] },
            "done": { "nodes": [issue("ENG-2", state("c", "Done", "completed", 3.))] } } }),
        ),
        (
            &["issue(id: $id)", "id-ENG-1"],
            json!({ "data": { "issue": whole } }),
        ),
        (
            &["issueUpdate"],
            json!({ "errors": [{ "message": "Not allowed" }], "data": null }),
        ),
        (
            &["commentCreate"],
            json!({ "data": { "commentCreate": { "success": true } } }),
        ),
        (
            &["teams(first: 1"],
            json!({ "data": { "teams": { "nodes": [{ "id": "team" }] } } }),
        ),
        (
            &["issueCreate"],
            json!({ "data": { "issueCreate": { "success": true,
            "issue": issue("ENG-3", state("a", "Backlog", "backlog", 0.)) } } }),
        ),
    ]);
    let linear = fake.connect(Service::Linear, "ENG");
    let all = linear.list().unwrap();
    assert_eq!(
        brief(&all),
        [
            ("ENG-1", Stage::Doing, "Doing"),
            ("ENG-2", Stage::Done, "Done")
        ]
    );
    assert_eq!(fake.last().line, "POST /graphql");
    let detail = linear.open(&all[0]).unwrap();
    let names: Vec<_> = detail.moves.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["Backlog", "Review", "Done"]);
    let said: Vec<_> = detail.remarks.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(said, ["One", "Two"]);
    let error = linear.set(&all[0], &detail.moves[0]).unwrap_err();
    assert_eq!(error, "Linear: Not allowed");
    linear.say(&all[0], "Done").unwrap();
    assert_eq!(linear.create("New", "").unwrap().key, "ENG-3");
}

#[test]
fn nothing_is_asked_without_a_token_or_unprotected() {
    let fake = serve(Vec::new());
    let mut to = fake.connection(Service::Github, "acme/shop");
    assert!(connect(&to, " ").is_err());
    to.url = "http://jira.acme.example".into();
    assert!(connect(&to, "secret").is_err());
    let mut cloud = Connection::from_address(Service::Jira.example()).unwrap();
    assert!(connect(&cloud, "secret").unwrap_err().contains("account"));
    cloud.user = "olha@acme.example".into();
    let shown = format!("{:?}", connect(&cloud, "secret").unwrap());
    assert!(
        !shown.contains("secret") && !shown.contains("c2VjcmV0"),
        "{shown}"
    );
    assert!(fake.asked.lock().unwrap().is_empty());
}

#[test]
fn a_tracker_is_kept_only_when_it_answers() {
    use hefest_tracker::desk::Desk;
    let dir = tempfile::tempdir().unwrap();
    let desk = Desk::new(&dir.path().join("config"), &dir.path().join("data"));
    let fake = serve(vec![(&["GET /repos/acme/shop/issues"], json!([]))]);
    let wrong = fake.connection(Service::Github, "acme/other");
    assert!(desk.connect(wrong, "secret").is_err());
    assert!(desk.sources(&[]).0.is_empty());

    let name = desk.connect(fake.connection(Service::Github, "acme/shop"), "secret");
    assert_eq!(name.unwrap(), "shop");
    let (sources, _) = desk.sources(&[]);
    assert_eq!(desk.tracker(&sources[0]).unwrap().list(), Ok(Vec::new()));
    let file = std::fs::read_to_string(desk.trackers_file()).unwrap();
    assert!(
        file.contains("acme/shop") && !file.contains("secret"),
        "{file}"
    );
    let hefest_core::config::Source::Tracker(c) = &sources[0] else {
        panic!("{sources:?}");
    };
    desk.drop(c).unwrap();
    assert!(desk.sources(&[]).0.is_empty());
    let tokens = std::fs::read_to_string(dir.path().join("data/tracker-tokens.json")).unwrap();
    assert!(!tokens.contains("secret"));
}
