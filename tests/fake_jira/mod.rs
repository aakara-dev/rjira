//! A stateful fake Jira Cloud, enough of REST v3 and the agile API for
//! rjira's reads and writes. Like the real API it rejects bad credentials and
//! malformed bodies, so a client bug shows up as a failing test, not as a
//! silently accepted request.
//!
//! Used by tests/cli.rs and by `cargo run --example fake_jira`, which serves
//! it for driving the TUI by hand.

#![allow(dead_code)] // each user needs a different part of it

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

pub const LOGIN: &str = "me@example.com";
pub const TOKEN: &str = "fake-token";
pub const PROJECT: &str = "DATA";

#[derive(Debug, Clone)]
pub struct Link {
    pub id: u64,
    pub type_name: String,
    pub inward: String,
    pub outward: String,
}

#[derive(Debug, Clone)]
pub struct Worklog {
    pub key: String,
    pub time_spent: String,
    pub comment: Option<Value>,
}

#[derive(Debug, Default)]
pub struct State {
    /// key -> fields, as Jira returns them.
    pub issues: BTreeMap<String, Value>,
    /// Rank order (first = top).
    pub order: Vec<String>,
    pub links: Vec<Link>,
    pub worklogs: Vec<Worklog>,
    /// key -> watcher account ids.
    pub watchers: BTreeMap<String, Vec<String>>,
    /// key -> sprint id (None = backlog).
    pub sprint: BTreeMap<String, Option<u64>>,
    pub next_id: u64,
    pub next_link: u64,
    /// "METHOD path?query" of every request, in order.
    pub log: Vec<String>,
}

pub struct FakeJira {
    pub url: String,
    pub state: Arc<Mutex<State>>,
}

fn user(id: &str, name: &str) -> Value {
    json!({"accountId": id, "displayName": name, "accountType": "atlassian", "active": true,
           "emailAddress": format!("{}@example.com", name.split(' ').next().unwrap().to_lowercase())})
}

fn me() -> Value {
    user("acc-me", "Me Myself")
}

fn people() -> Vec<Value> {
    vec![
        me(),
        user("acc-ada", "Ada Lovelace"),
        user("acc-alan", "Alan Turing"),
    ]
}

fn status(name: &str) -> Value {
    let cat = match name {
        "Done" => "done",
        "In Progress" | "In Review" => "indeterminate",
        _ => "new",
    };
    let id = match name {
        "To Do" => "10000",
        "In Progress" => "3",
        "In Review" => "10001",
        _ => "10002",
    };
    json!({"id": id, "name": name, "statusCategory": {"key": cat}})
}

const TRANSITIONS: &[(&str, &str)] = &[
    ("11", "To Do"),
    ("21", "In Progress"),
    ("31", "In Review"),
    ("41", "Done"),
];

const LINK_TYPES: &[(&str, &str, &str)] = &[
    ("Blocks", "is blocked by", "blocks"),
    ("Relates", "relates to", "relates to"),
    ("Duplicate", "is duplicated by", "duplicates"),
];

const NOW: &str = "2026-12-17T09:00:00.000+0000";

fn adf(text: &str) -> Value {
    json!({"type": "doc", "version": 1, "content": [{"type": "paragraph", "content": [{"type": "text", "text": text}]}]})
}

impl State {
    fn seed(&mut self) {
        let rows = [
            (
                "Load orders into the lake",
                "In Progress",
                "Story",
                Some("acc-me"),
            ),
            (
                "Nightly job fails on empty partitions",
                "To Do",
                "Bug",
                Some("acc-ada"),
            ),
            ("Document the retry policy", "To Do", "Task", None),
        ];
        for (summary, st, kind, who) in rows {
            let key = self.new_key();
            let assignee = who
                .and_then(|id| people().into_iter().find(|u| u["accountId"] == id))
                .unwrap_or(Value::Null);
            self.issues.insert(
                key.clone(),
                json!({
                    "summary": summary, "status": status(st), "issuetype": {"name": kind},
                    "priority": {"name": "Medium"}, "assignee": assignee, "reporter": me(),
                    "labels": [], "components": [], "created": NOW, "updated": NOW,
                    "description": adf(&format!("About {summary}.")),
                    "comment": {"total": 0, "comments": []},
                }),
            );
            self.order.push(key.clone());
            // Seeded work is in the active sprint, so the scrum board has cards.
            self.sprint.insert(key, Some(7));
        }
    }

    fn new_key(&mut self) -> String {
        self.next_id += 1;
        format!("{PROJECT}-{}", self.next_id)
    }

    /// The issue as GET /issue returns it, with computed watches and links.
    fn issue_json(&self, key: &str) -> Option<Value> {
        let mut fields = self.issues.get(key)?.clone();
        let w = self.watchers.get(key).cloned().unwrap_or_default();
        fields["watches"] =
            json!({"isWatching": w.iter().any(|a| a == "acc-me"), "watchCount": w.len()});
        let brief = |k: &str| {
            let f = &self.issues[k];
            json!({"key": k, "fields": {"summary": f["summary"], "status": f["status"]}})
        };
        let ty = |name: &str| {
            let (n, i, o) = LINK_TYPES.iter().find(|t| t.0 == name).unwrap();
            json!({"name": n, "inward": i, "outward": o})
        };
        // Seen from the outward issue the other side is "outwardIssue"
        // ("A blocks B"); from the inward one it is "inwardIssue".
        let links: Vec<Value> = self
            .links
            .iter()
            .filter_map(|l| {
                if l.outward == key && self.issues.contains_key(&l.inward) {
                    Some(json!({"id": l.id.to_string(), "type": ty(&l.type_name), "outwardIssue": brief(&l.inward)}))
                } else if l.inward == key && self.issues.contains_key(&l.outward) {
                    Some(json!({"id": l.id.to_string(), "type": ty(&l.type_name), "inwardIssue": brief(&l.outward)}))
                } else {
                    None
                }
            })
            .collect();
        fields["issuelinks"] = json!(links);
        fields["subtasks"] = json!([]);
        Some(json!({"key": key, "fields": fields}))
    }
}

struct Req {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    auth: Option<String>,
    body: String,
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_req(stream: &TcpStream) -> Option<Req> {
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let (mut len, mut auth) = (0usize, None);
    loop {
        let mut h = String::new();
        r.read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (k, v) = h.split_once(':')?;
        match k.to_ascii_lowercase().as_str() {
            "content-length" => len = v.trim().parse().ok()?,
            "authorization" => auth = Some(v.trim().to_owned()),
            _ => {}
        }
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).ok()?;
    let (path, q) = target.split_once('?').unwrap_or((&target, ""));
    let query = q
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (url_decode(k), url_decode(v))
        })
        .collect();
    Some(Req {
        method,
        path: path.to_owned(),
        query,
        auth,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn reply(mut stream: TcpStream, status: u16, body: &Value) {
    let text = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
}

fn err(status: u16, msg: &str) -> (u16, Value) {
    (status, json!({"errorMessages": [msg], "errors": {}}))
}

fn basic_auth() -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let input = format!("{LOGIN}:{TOKEN}");
    let mut out = String::new();
    for chunk in input.as_bytes().chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    format!("Basic {out}")
}

fn keys_of(body: &Value) -> Option<Vec<String>> {
    body["issues"]
        .as_array()?
        .iter()
        .map(|k| k.as_str().map(str::to_owned))
        .collect()
}

fn handle(st: &mut State, req: &Req) -> (u16, Value) {
    if req.auth.as_deref() != Some(basic_auth().as_str()) {
        return err(401, "Client must be authenticated to access this resource.");
    }
    let body: Value = if req.body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_str(&req.body) {
            Ok(v) => v,
            Err(_) => return err(400, "Unexpected character in JSON body"),
        }
    };
    let (api, path) = if let Some(p) = req.path.strip_prefix("/rest/api/3") {
        ("v3", p)
    } else if let Some(p) = req.path.strip_prefix("/rest/agile/1.0") {
        ("agile", p)
    } else {
        return err(404, "not found");
    };
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let m = req.method.as_str();
    let q = |k: &str| req.query.get(k).cloned().unwrap_or_default();
    let exists = |st: &State, k: &str| st.issues.contains_key(k);
    match (api, m, seg.as_slice()) {
        ("v3", "GET", ["serverInfo"]) => (
            200,
            json!({"version": "1001.0.0-SNAPSHOT", "deploymentType": "Cloud"}),
        ),
        ("v3", "GET", ["myself"]) => (200, me()),
        ("v3", "GET", ["search", "jql"]) => {
            let jql = q("jql");
            let text = jql
                .split("text ~ \"")
                .nth(1)
                .and_then(|r| r.split(['*', '"']).next())
                .map(str::to_lowercase);
            let issues: Vec<Value> = st
                .order
                .iter()
                .filter(|k| {
                    text.as_ref().is_none_or(|t| {
                        st.issues[*k]["summary"]
                            .as_str()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(t)
                    })
                })
                .filter_map(|k| st.issue_json(k))
                .collect();
            (200, json!({"issues": issues, "isLast": true}))
        }
        ("v3", "POST", ["issue"]) => {
            let f = &body["fields"];
            let (Some(project), Some(kind), Some(summary)) = (
                f["project"]["key"].as_str(),
                f["issuetype"]["name"].as_str(),
                f["summary"].as_str(),
            ) else {
                return err(400, "project, issuetype and summary are required");
            };
            if project != PROJECT {
                return err(400, "valid project is required");
            }
            if !["Bug", "Task", "Story"].contains(&kind) {
                return err(400, "Specify a valid issue type");
            }
            let key = st.new_key();
            st.issues.insert(
                key.clone(),
                json!({
                    "summary": summary, "status": status("To Do"), "issuetype": {"name": kind},
                    "priority": {"name": "Medium"}, "assignee": null, "reporter": me(),
                    "labels": [], "components": [], "created": NOW, "updated": NOW,
                    "description": f.get("description").cloned().unwrap_or(Value::Null),
                    "comment": {"total": 0, "comments": []},
                }),
            );
            st.order.insert(0, key.clone());
            st.sprint.insert(key.clone(), None);
            (201, json!({"id": st.next_id.to_string(), "key": key}))
        }
        ("v3", "GET", ["issue", key]) => match st.issue_json(key) {
            Some(i) => (200, i),
            None => err(
                404,
                "Issue does not exist or you do not have permission to see it.",
            ),
        },
        ("v3", "PUT", ["issue", key]) => {
            if !exists(st, key) {
                return err(
                    404,
                    "Issue does not exist or you do not have permission to see it.",
                );
            }
            let Some(fields) = body["fields"].as_object() else {
                return err(400, "fields is required");
            };
            for (k, v) in fields {
                let ok = match k.as_str() {
                    "summary" => v.as_str().is_some_and(|s| !s.is_empty()),
                    "labels" => v.as_array().is_some_and(|a| {
                        a.iter()
                            .all(|l| l.as_str().is_some_and(|s| !s.contains(' ')))
                    }),
                    "priority" => ["Highest", "High", "Medium", "Low", "Lowest"]
                        .contains(&v["name"].as_str().unwrap_or("")),
                    "description" => v["type"] == "doc",
                    _ => false,
                };
                if !ok {
                    return err(
                        400,
                        &format!(
                            "Field '{k}' cannot be set. It is not on the appropriate screen, or unknown."
                        ),
                    );
                }
            }
            let issue = st.issues.get_mut(*key).unwrap();
            for (k, v) in fields {
                issue[k] = v.clone();
            }
            (204, Value::Null)
        }
        ("v3", "DELETE", ["issue", key]) => {
            if st.issues.remove(*key).is_none() {
                return err(
                    404,
                    "Issue does not exist or you do not have permission to see it.",
                );
            }
            st.order.retain(|k| k != key);
            (204, Value::Null)
        }
        ("v3", "GET", ["issue", key, "transitions"]) if exists(st, key) => {
            let ts: Vec<Value> = TRANSITIONS
                .iter()
                .map(|(id, to)| json!({"id": id, "name": to, "to": status(to)}))
                .collect();
            (200, json!({"transitions": ts}))
        }
        ("v3", "POST", ["issue", key, "transitions"]) if exists(st, key) => {
            let id = body["transition"]["id"].as_str().unwrap_or("");
            match TRANSITIONS.iter().find(|t| t.0 == id) {
                Some((_, to)) => {
                    st.issues.get_mut(*key).unwrap()["status"] = status(to);
                    (204, Value::Null)
                }
                None => err(400, "Transition id is not valid for this issue."),
            }
        }
        ("v3", "POST", ["issue", key, "comment"]) if exists(st, key) => {
            if body["body"]["type"] != "doc" {
                return err(400, "Comment body is not valid ADF");
            }
            let c = &mut st.issues.get_mut(*key).unwrap()["comment"];
            c["comments"]
                .as_array_mut()
                .unwrap()
                .push(json!({"author": me(), "created": NOW, "body": body["body"]}));
            c["total"] = json!(c["comments"].as_array().unwrap().len());
            (201, json!({"id": "1"}))
        }
        ("v3", "PUT", ["issue", key, "assignee"]) if exists(st, key) => {
            let Some(id) = body.get("accountId") else {
                return err(400, "accountId is required");
            };
            let who = match id.as_str() {
                None => Value::Null,
                Some(id) => match people().into_iter().find(|u| u["accountId"] == id) {
                    Some(u) => u,
                    None => return err(400, "User cannot be assigned issues."),
                },
            };
            st.issues.get_mut(*key).unwrap()["assignee"] = who;
            (204, Value::Null)
        }
        ("v3", "POST", ["issue", key, "worklog"]) if exists(st, key) => {
            let Some(t) = body["timeSpent"].as_str() else {
                return err(400, "timeSpent is required");
            };
            if body.get("comment").is_some_and(|c| c["type"] != "doc") {
                return err(400, "Worklog comment is not valid ADF");
            }
            st.worklogs.push(Worklog {
                key: key.to_string(),
                time_spent: t.into(),
                comment: body.get("comment").cloned(),
            });
            (201, json!({"id": "10000"}))
        }
        ("v3", "POST", ["issue", key, "watchers"]) if exists(st, key) => {
            // Cloud takes the account id as a bare JSON string.
            let Some(id) = body.as_str() else {
                return err(400, "The request body must be an account id string");
            };
            let w = st.watchers.entry(key.to_string()).or_default();
            if !w.iter().any(|a| a == id) {
                w.push(id.into());
            }
            (204, Value::Null)
        }
        ("v3", "DELETE", ["issue", key, "watchers"]) if exists(st, key) => {
            let id = q("accountId");
            if id.is_empty() {
                return err(400, "accountId is required");
            }
            st.watchers
                .entry(key.to_string())
                .or_default()
                .retain(|a| *a != id);
            (204, Value::Null)
        }
        ("v3", "GET", ["user", "assignable", "search"]) | ("v3", "GET", ["user", "search"]) => {
            let needle = q("query").to_lowercase();
            let us: Vec<Value> = people()
                .into_iter()
                .filter(|u| {
                    u["displayName"]
                        .as_str()
                        .unwrap()
                        .to_lowercase()
                        .contains(&needle)
                        || u["emailAddress"].as_str().unwrap().contains(&needle)
                })
                .collect();
            (200, json!(us))
        }
        ("v3", "GET", ["issueLinkType"]) => {
            let ts: Vec<Value> = LINK_TYPES
                .iter()
                .enumerate()
                .map(|(i, (n, inw, out))| json!({"id": i.to_string(), "name": n, "inward": inw, "outward": out}))
                .collect();
            (200, json!({"issueLinkTypes": ts}))
        }
        ("v3", "POST", ["issueLink"]) => {
            let (Some(ty), Some(inw), Some(out)) = (
                body["type"]["name"].as_str(),
                body["inwardIssue"]["key"].as_str(),
                body["outwardIssue"]["key"].as_str(),
            ) else {
                return err(400, "type, inwardIssue and outwardIssue are required");
            };
            if !LINK_TYPES.iter().any(|t| t.0 == ty) {
                return err(404, "No issue link type with name found.");
            }
            if !exists(st, inw) || !exists(st, out) {
                return err(
                    404,
                    "Issue does not exist or you do not have permission to see it.",
                );
            }
            st.next_link += 1;
            let id = 9000 + st.next_link;
            st.links.push(Link {
                id,
                type_name: ty.into(),
                inward: inw.into(),
                outward: out.into(),
            });
            (201, Value::Null)
        }
        ("v3", "DELETE", ["issueLink", id]) => {
            let before = st.links.len();
            st.links.retain(|l| l.id.to_string() != *id);
            if st.links.len() == before {
                err(404, "No issue link with id exists.")
            } else {
                (204, Value::Null)
            }
        }
        ("v3", "GET", ["project", "search"]) => (
            200,
            json!({"values": [{"key": PROJECT, "name": "Data platform"}]}),
        ),
        ("v3", "GET", ["project", p]) if *p == PROJECT => (
            200,
            json!({"key": PROJECT, "issueTypes": [
                {"name": "Bug", "subtask": false}, {"name": "Task", "subtask": false},
                {"name": "Story", "subtask": false}, {"name": "Sub-task", "subtask": true}]}),
        ),
        ("v3", "GET", ["project", p, "versions"]) if *p == PROJECT => (
            200,
            json!([{"name": "1.0", "released": true, "archived": false, "releaseDate": "2026-11-01"},
                   {"name": "1.1", "released": false, "archived": false}]),
        ),
        ("agile", "GET", ["board"]) => (
            200,
            json!({"values": [{"id": 1, "name": "DATA board", "type": "scrum"}]}),
        ),
        ("agile", "GET", ["board", "1", "sprint"]) => {
            let all = [
                json!({"id": 7, "name": "Sprint 7", "state": "active", "endDate": "2026-12-24T17:00:00.000Z"}),
                json!({"id": 8, "name": "Sprint 8", "state": "future"}),
            ];
            let states = q("state");
            let values: Vec<&Value> = all
                .iter()
                .filter(|s| states.is_empty() || states.split(',').any(|w| s["state"] == w))
                .collect();
            (200, json!({ "values": values }))
        }
        ("agile", "GET", ["board", "1", "configuration"]) => {
            let col = |n: &str, id: &str| json!({"name": n, "statuses": [{"id": id}]});
            (
                200,
                json!({"id": 1, "name": "DATA board", "type": "scrum", "columnConfig": {"columns": [
                    col("To Do", "10000"), col("In Progress", "3"), col("In Review", "10001"), col("Done", "10002")]}}),
            )
        }
        ("agile", "GET", ["board", "1", "issue"]) | ("agile", "GET", ["sprint", _, "issue"]) => {
            let sprint = seg
                .get(1)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|_| seg[0] == "sprint");
            let issues: Vec<Value> = st
                .order
                .iter()
                .filter(|k| sprint.is_none() || st.sprint.get(*k).copied().flatten() == sprint)
                .filter_map(|k| st.issue_json(k))
                .collect();
            let n = issues.len();
            (
                200,
                json!({"startAt": 0, "maxResults": 100, "total": n, "issues": issues}),
            )
        }
        ("agile", "POST", ["sprint", id, "issue"]) => {
            let Ok(id) = id.parse::<u64>() else {
                return err(404, "sprint not found");
            };
            if ![7, 8].contains(&id) {
                return err(404, "sprint not found");
            }
            let Some(keys) = keys_of(&body) else {
                return err(400, "issues is required");
            };
            for k in keys {
                if !exists(st, &k) {
                    return err(400, &format!("Issue {k} does not exist"));
                }
                st.sprint.insert(k, Some(id));
            }
            (204, Value::Null)
        }
        ("agile", "POST", ["backlog", "issue"]) => {
            let Some(keys) = keys_of(&body) else {
                return err(400, "issues is required");
            };
            for k in keys {
                st.sprint.insert(k, None);
            }
            (204, Value::Null)
        }
        ("agile", "PUT", ["issue", "rank"]) => {
            let Some(keys) = keys_of(&body) else {
                return err(400, "issues is required");
            };
            let (before, after) = (
                body["rankBeforeIssue"].as_str(),
                body["rankAfterIssue"].as_str(),
            );
            let Some(anchor) = before.or(after) else {
                return err(400, "rankBeforeIssue or rankAfterIssue is required");
            };
            if !st.order.iter().any(|k| k == anchor) {
                return err(400, "rank anchor does not exist");
            }
            st.order.retain(|k| !keys.contains(k));
            let mut at = st.order.iter().position(|k| k == anchor).unwrap();
            if after.is_some() {
                at += 1;
            }
            for (i, k) in keys.into_iter().enumerate() {
                st.order.insert(at + i, k);
            }
            (204, Value::Null)
        }
        _ => err(404, &format!("no fake route for {m} {}", req.path)),
    }
}

impl FakeJira {
    /// Serves on 127.0.0.1:`port` (0 picks a free one) on a background thread.
    pub fn start(port: u16) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind fake Jira");
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut st = State::default();
        st.seed();
        let state = Arc::new(Mutex::new(st));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                // A connection per thread, with a read timeout: an idle
                // connection (a browser preconnect) must not stall the rest.
                let shared = Arc::clone(&shared);
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    let Some(req) = read_req(&stream) else {
                        return;
                    };
                    let (status, body) = {
                        let mut st = shared.lock().unwrap();
                        let q: Vec<String> =
                            req.query.iter().map(|(k, v)| format!("{k}={v}")).collect();
                        let (status, body) = handle(&mut st, &req);
                        let mut line =
                            format!("{} {}?{} -> {status}", req.method, req.path, q.join("&"));
                        if !req.body.is_empty() {
                            let compact: Vec<&str> = req.body.split_whitespace().collect();
                            line.push(' ');
                            line.push_str(&compact.join(" "));
                        }
                        st.log.push(line);
                        (status, body)
                    };
                    reply(stream, status, &body);
                });
            }
        });
        FakeJira { url, state }
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn field(&self, key: &str, name: &str) -> Value {
        self.state()
            .issues
            .get(key)
            .map(|f| f[name].clone())
            .unwrap_or(Value::Null)
    }

    /// A config file for this server.
    pub fn config(&self) -> String {
        format!(
            "server: {}\nlogin: {LOGIN}\ninstallation: Cloud\ncurrent_project: data\nprojects:\n  data: {{project: {{key: {PROJECT}}}, board: {{id: 1}}}}\n",
            self.url
        )
    }
}
