//! Blocking Jira Cloud REST v3 client.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::adf;
use super::types::{
    Board, BoardColumn, BoardConfig, Issue, IssueTypeInfo, LinkType, Project, SearchPage,
    ServerInfo, Sprint, Transition, User, Version,
};

/// Fields requested for lists and issue views. Asking for *all would also
/// return every custom field, which is most of the payload on large sites.
const FIELDS: &str = "summary,status,issuetype,priority,assignee,reporter,labels,components,parent,created,updated,watches";
const DETAIL_FIELDS: &str = "summary,status,issuetype,priority,assignee,reporter,labels,components,parent,created,updated,watches,description,comment,issuelinks,subtasks";

const MAX_ATTEMPTS: u32 = 3;
const MAX_DELAY: Duration = Duration::from_secs(10);

pub struct Client {
    agent: ureq::Agent,
    base: String,
    auth: String,
    retry_base: Duration,
}

/// A Jira API failure with the HTTP status, so callers can tell 401 from 404.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hint = match self.status {
            401 => " (check the login email and API token)",
            403 => " (no permission)",
            404 => " (not found, or no permission to see it)",
            _ => "",
        };
        write!(f, "Jira {}: {}{hint}", self.status, self.message)
    }
}

impl std::error::Error for ApiError {}

enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Client {
    pub fn new(server: &str, login: &str, token: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(concat!("rjira/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Client {
            agent,
            base: server.trim_end_matches('/').to_owned(),
            auth: format!("Basic {}", base64(format!("{login}:{token}").as_bytes())),
            retry_base: Duration::from_millis(500),
        }
    }

    #[cfg(test)]
    pub fn with_retry_base(mut self, d: Duration) -> Self {
        self.retry_base = d;
        self
    }

    fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<String> {
        // Paths under /rest/ (the agile API) are used as given; others are
        // platform REST v3.
        let url = if path.starts_with("/rest/") {
            format!("{}{path}", self.base)
        } else {
            format!("{}/rest/api/3{path}", self.base)
        };
        for attempt in 1.. {
            let res = match method {
                Method::Get | Method::Delete => {
                    let r = if matches!(method, Method::Get) {
                        self.agent.get(&url)
                    } else {
                        self.agent.delete(&url)
                    };
                    let mut r = r
                        .header("Authorization", &self.auth)
                        .header("Accept", "application/json");
                    for (k, v) in query {
                        r = r.query(*k, *v);
                    }
                    r.call()
                }
                Method::Post | Method::Put => {
                    let mut r = if matches!(method, Method::Post) {
                        self.agent.post(&url)
                    } else {
                        self.agent.put(&url)
                    };
                    r = r
                        .header("Authorization", &self.auth)
                        .header("Accept", "application/json");
                    for (k, v) in query {
                        r = r.query(*k, *v);
                    }
                    r.send_json(body.cloned().unwrap_or(Value::Null))
                }
            };
            let mut res = res.map_err(|e| anyhow!("cannot reach {}: {e}", self.base))?;
            let status = res.status().as_u16();
            // Only GETs are retried: repeating a write could add a comment twice.
            if matches!(method, Method::Get)
                && attempt < MAX_ATTEMPTS
                && matches!(status, 429 | 502 | 503 | 504)
            {
                let after = res
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                std::thread::sleep(self.retry_delay(after.as_deref(), attempt));
                continue;
            }
            let text = res.body_mut().read_to_string().unwrap_or_default();
            if (200..300).contains(&status) {
                return Ok(text);
            }
            return Err(ApiError {
                status,
                message: error_message(&text),
            }
            .into());
        }
        unreachable!("the retry loop always returns")
    }

    fn retry_delay(&self, retry_after: Option<&str>, attempt: u32) -> Duration {
        if let Some(secs) = retry_after.and_then(|v| v.trim().parse::<u64>().ok()) {
            return Duration::from_secs(secs).min(MAX_DELAY);
        }
        let jitter = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos()) as u64
            % (self.retry_base.as_millis() as u64 / 2 + 1);
        (self.retry_base * 2u32.pow(attempt - 1) + Duration::from_millis(jitter)).min(MAX_DELAY)
    }

    fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let text = self.send(Method::Get, path, query, None)?;
        serde_json::from_str(&text).map_err(|e| anyhow!("unexpected response from {path}: {e}"))
    }

    pub fn server_info(&self) -> Result<ServerInfo> {
        self.get("/serverInfo", &[])
    }

    pub fn myself(&self) -> Result<User> {
        self.get("/myself", &[])
    }

    /// One page of results; pass the previous page's token to continue.
    pub fn search(&self, jql: &str, page_token: Option<&str>, max: u32) -> Result<SearchPage> {
        let max = max.to_string();
        let mut q = vec![
            ("jql", jql),
            ("fields", FIELDS),
            ("maxResults", max.as_str()),
        ];
        if let Some(t) = page_token {
            q.push(("nextPageToken", t));
        }
        self.get("/search/jql", &q)
    }

    pub fn issue(&self, key: &str) -> Result<Issue> {
        self.get(&format!("/issue/{key}"), &[("fields", DETAIL_FIELDS)])
    }

    pub fn transitions(&self, key: &str) -> Result<Vec<Transition>> {
        #[derive(serde::Deserialize)]
        struct R {
            transitions: Vec<Transition>,
        }
        Ok(self
            .get::<R>(&format!("/issue/{key}/transitions"), &[])?
            .transitions)
    }

    pub fn transition(&self, key: &str, id: &str) -> Result<()> {
        self.send(
            Method::Post,
            &format!("/issue/{key}/transitions"),
            &[],
            Some(&json!({"transition": {"id": id}})),
        )?;
        Ok(())
    }

    /// Moves an issue to the transition whose name or target status matches
    /// (case-insensitive) and returns the transition used.
    pub fn move_to(&self, key: &str, status: &str) -> Result<Transition> {
        let ts = self.transitions(key)?;
        let t = ts
            .iter()
            .find(|t| {
                t.name.eq_ignore_ascii_case(status)
                    || t.to
                        .as_ref()
                        .is_some_and(|s| s.name.eq_ignore_ascii_case(status))
            })
            .cloned();
        match t {
            Some(t) => {
                self.transition(key, &t.id)?;
                Ok(t)
            }
            None => {
                let names: Vec<_> = ts.iter().map(|t| t.name.as_str()).collect();
                bail!(
                    "{key} cannot move to {status:?}; available: {}",
                    names.join(", ")
                )
            }
        }
    }

    pub fn add_comment(&self, key: &str, text: &str) -> Result<()> {
        self.send(
            Method::Post,
            &format!("/issue/{key}/comment"),
            &[],
            Some(&json!({"body": adf::from_text(text)})),
        )?;
        Ok(())
    }

    /// Assigns by Cloud account id; `None` unassigns.
    pub fn assign(&self, key: &str, account_id: Option<&str>) -> Result<()> {
        self.send(
            Method::Put,
            &format!("/issue/{key}/assignee"),
            &[],
            Some(&json!({"accountId": account_id})),
        )?;
        Ok(())
    }

    pub fn assignable_users(&self, project: &str, query: &str) -> Result<Vec<User>> {
        self.get(
            "/user/assignable/search",
            &[("project", project), ("query", query), ("maxResults", "20")],
        )
    }

    /// People matching a name or email, excluding apps and deactivated users.
    pub fn find_users(&self, query: &str) -> Result<Vec<User>> {
        let users: Vec<User> =
            self.get("/user/search", &[("query", query), ("maxResults", "20")])?;
        Ok(users
            .into_iter()
            .filter(|u| {
                u.account_type.as_deref().is_none_or(|t| t == "atlassian")
                    && u.active != Some(false)
            })
            .collect())
    }

    /// Sets fields, e.g. `{"summary": "x"}` or `{"labels": ["a"]}`.
    pub fn edit(&self, key: &str, fields: Value) -> Result<()> {
        let body = json!({ "fields": fields });
        self.send(Method::Put, &format!("/issue/{key}"), &[], Some(&body))?;
        Ok(())
    }

    pub fn set_description(&self, key: &str, text: &str) -> Result<()> {
        self.edit(key, json!({ "description": adf::from_text(text) }))
    }

    /// Creates an issue and returns its key.
    pub fn create(
        &self,
        project: &str,
        issue_type: &str,
        summary: &str,
        description: &str,
        parent: Option<&str>,
    ) -> Result<String> {
        let mut fields = json!({
            "project": {"key": project},
            "issuetype": {"name": issue_type},
            "summary": summary,
        });
        if !description.trim().is_empty() {
            fields["description"] = adf::from_text(description);
        }
        if let Some(p) = parent.filter(|p| !p.is_empty()) {
            fields["parent"] = json!({ "key": p });
        }
        let text = self.send(
            Method::Post,
            "/issue",
            &[],
            Some(&json!({ "fields": fields })),
        )?;
        let v: Value = serde_json::from_str(&text)?;
        v["key"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("Jira did not return the new issue key"))
    }

    /// Issue types available in a project.
    pub fn issue_types(&self, project: &str) -> Result<Vec<IssueTypeInfo>> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct P {
            issue_types: Vec<IssueTypeInfo>,
        }
        Ok(self
            .get::<P>(&format!("/project/{project}"), &[])?
            .issue_types)
    }

    /// Logs time like "1h 30m" with an optional comment.
    pub fn worklog(&self, key: &str, time_spent: &str, comment: &str) -> Result<()> {
        let mut body = json!({ "timeSpent": time_spent });
        if !comment.trim().is_empty() {
            body["comment"] = adf::from_text(comment);
        }
        self.send(
            Method::Post,
            &format!("/issue/{key}/worklog"),
            &[],
            Some(&body),
        )?;
        Ok(())
    }

    pub fn watch(&self, key: &str, account_id: &str, watch: bool) -> Result<()> {
        let path = format!("/issue/{key}/watchers");
        if watch {
            // Cloud takes the account id as a bare JSON string.
            self.send(Method::Post, &path, &[], Some(&json!(account_id)))?;
        } else {
            self.send(Method::Delete, &path, &[("accountId", account_id)], None)?;
        }
        Ok(())
    }

    pub fn link_types(&self) -> Result<Vec<LinkType>> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct R {
            issue_link_types: Vec<LinkType>,
        }
        Ok(self.get::<R>("/issueLinkType", &[])?.issue_link_types)
    }

    /// Jira reads a link as "<outward_key> <type.outward> <inward_key>",
    /// e.g. "A-1 blocks A-2" is outward A-1, inward A-2.
    pub fn link(&self, inward_key: &str, outward_key: &str, type_name: &str) -> Result<()> {
        let body = json!({
            "type": {"name": type_name},
            "inwardIssue": {"key": inward_key},
            "outwardIssue": {"key": outward_key},
        });
        self.send(Method::Post, "/issueLink", &[], Some(&body))?;
        Ok(())
    }

    pub fn unlink(&self, link_id: &str) -> Result<()> {
        self.send(Method::Delete, &format!("/issueLink/{link_id}"), &[], None)?;
        Ok(())
    }

    pub fn delete(&self, key: &str) -> Result<()> {
        self.send(Method::Delete, &format!("/issue/{key}"), &[], None)?;
        Ok(())
    }

    /// Sprints of a board in the given comma-separated states.
    pub fn sprints(&self, board_id: u64, states: &str) -> Result<Vec<Sprint>> {
        #[derive(serde::Deserialize)]
        struct R {
            values: Vec<Sprint>,
        }
        let path = format!("/rest/agile/1.0/board/{board_id}/sprint");
        Ok(self
            .get::<R>(&path, &[("state", states), ("maxResults", "50")])?
            .values)
    }

    pub fn move_to_sprint(&self, sprint_id: u64, keys: &[String]) -> Result<()> {
        let path = format!("/rest/agile/1.0/sprint/{sprint_id}/issue");
        self.send(Method::Post, &path, &[], Some(&json!({ "issues": keys })))?;
        Ok(())
    }

    pub fn move_to_backlog(&self, keys: &[String]) -> Result<()> {
        let body = json!({ "issues": keys });
        self.send(
            Method::Post,
            "/rest/agile/1.0/backlog/issue",
            &[],
            Some(&body),
        )?;
        Ok(())
    }

    /// Projects visible to you (first 100).
    pub fn projects(&self) -> Result<Vec<Project>> {
        #[derive(serde::Deserialize)]
        struct R {
            values: Vec<Project>,
        }
        Ok(self
            .get::<R>(
                "/project/search",
                &[("maxResults", "100"), ("orderBy", "key")],
            )?
            .values)
    }

    /// Agile boards of a project.
    pub fn boards(&self, project: &str) -> Result<Vec<Board>> {
        #[derive(serde::Deserialize)]
        struct R {
            values: Vec<Board>,
        }
        let q = [("projectKeyOrId", project), ("maxResults", "50")];
        Ok(self.get::<R>("/rest/agile/1.0/board", &q)?.values)
    }

    /// The board's name, type and columns (with the status ids in each).
    pub fn board_config(&self, board_id: u64) -> Result<BoardConfig> {
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Id {
            id: String,
        }
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Col {
            name: String,
            statuses: Vec<Id>,
        }
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Cols {
            columns: Vec<Col>,
        }
        #[derive(serde::Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct R {
            name: String,
            #[serde(rename = "type")]
            kind: String,
            column_config: Cols,
        }
        let r: R = self.get(
            &format!("/rest/agile/1.0/board/{board_id}/configuration"),
            &[],
        )?;
        Ok(BoardConfig {
            name: r.name,
            kind: r.kind,
            columns: r
                .column_config
                .columns
                .into_iter()
                .map(|c| BoardColumn {
                    name: c.name,
                    statuses: c.statuses.into_iter().map(|s| s.id).collect(),
                })
                .collect(),
        })
    }

    /// Issues of a board (optionally narrowed by JQL), all pages up to 500.
    pub fn board_issues(&self, board_id: u64, jql: &str) -> Result<Vec<Issue>> {
        self.agile_issues(&format!("/rest/agile/1.0/board/{board_id}/issue"), jql)
    }

    /// Issues in a sprint, all pages up to 500.
    pub fn sprint_issues(&self, sprint_id: u64) -> Result<Vec<Issue>> {
        self.agile_issues(&format!("/rest/agile/1.0/sprint/{sprint_id}/issue"), "")
    }

    /// The agile API still pages by startAt/total, unlike /search/jql.
    fn agile_issues(&self, path: &str, jql: &str) -> Result<Vec<Issue>> {
        #[derive(serde::Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct R {
            issues: Vec<Issue>,
            total: usize,
        }
        let mut out = Vec::new();
        loop {
            let start = out.len().to_string();
            let mut q = vec![
                ("fields", FIELDS),
                ("maxResults", "100"),
                ("startAt", start.as_str()),
            ];
            if !jql.is_empty() {
                q.push(("jql", jql));
            }
            let page: R = self.get(path, &q)?;
            let n = page.issues.len();
            out.extend(page.issues);
            if n == 0 || out.len() >= page.total || out.len() >= 500 {
                return Ok(out);
            }
        }
    }

    /// (done, total) children of an epic, counted over all pages up to 1000.
    pub fn epic_progress(&self, epic: &str) -> Result<(u32, u32)> {
        let jql = format!("parent = {epic}");
        let (mut done, mut total, mut token) = (0, 0, None::<String>);
        loop {
            let mut q = vec![
                ("jql", jql.as_str()),
                ("fields", "status"),
                ("maxResults", "100"),
            ];
            if let Some(t) = &token {
                q.push(("nextPageToken", t.as_str()));
            }
            let page: SearchPage = self.get("/search/jql", &q)?;
            for i in &page.issues {
                total += 1;
                if i.status_category() == "done" {
                    done += 1;
                }
            }
            if !page.has_more() || total >= 1000 {
                return Ok((done, total));
            }
            token = page.next_page_token;
        }
    }

    /// Fix versions (releases) of a project.
    pub fn versions(&self, project: &str) -> Result<Vec<Version>> {
        self.get(&format!("/project/{project}/versions"), &[])
    }

    /// Ranks issues before or after another issue (agile API).
    pub fn rank(&self, keys: &[String], before: Option<&str>, after: Option<&str>) -> Result<()> {
        let mut body = json!({ "issues": keys });
        if let Some(b) = before {
            body["rankBeforeIssue"] = json!(b);
        }
        if let Some(a) = after {
            body["rankAfterIssue"] = json!(a);
        }
        self.send(Method::Put, "/rest/agile/1.0/issue/rank", &[], Some(&body))?;
        Ok(())
    }
}

/// Joins Jira's errorMessages and field errors; falls back to the raw body.
fn error_message(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        let t = body.trim();
        return if t.is_empty() {
            "no details".into()
        } else {
            t.chars().take(200).collect()
        };
    };
    let mut parts: Vec<String> = v["errorMessages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m.as_str().map(str::to_owned))
        .collect();
    if let Some(errs) = v["errors"].as_object() {
        parts.extend(
            errs.iter()
                .map(|(k, m)| format!("{k}: {}", m.as_str().unwrap_or_default())),
        );
    }
    if parts.is_empty() {
        body.chars().take(200).collect()
    } else {
        parts.join("; ")
    }
}

pub(crate) fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for c in input.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jira::testserver::{Reply, TestServer};

    fn json_of(body: &str) -> Value {
        serde_json::from_str(body).unwrap()
    }

    fn client(srv: &TestServer) -> Client {
        Client::new(&srv.url, "me@x.com", "tok").with_retry_base(Duration::from_millis(1))
    }

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn search_sends_fields_and_page_token_with_basic_auth() {
        let srv = TestServer::start(vec![Reply::json(
            200,
            r#"{"issues":[{"key":"A-1","fields":{"summary":"x"}}],"nextPageToken":"t2"}"#,
        )]);
        let page = client(&srv).search("project = A", Some("t1"), 50).unwrap();
        assert_eq!(page.issues[0].key, "A-1");
        assert!(page.has_more());
        let req = &srv.requests()[0];
        assert!(
            req.line.starts_with("GET /rest/api/3/search/jql?"),
            "{}",
            req.line
        );
        assert!(req.line.contains("nextPageToken=t1"));
        assert!(req.line.contains("fields=summary%2Cstatus"));
        assert_eq!(
            req.header("authorization"),
            Some(format!("Basic {}", base64(b"me@x.com:tok")).as_str())
        );
    }

    #[test]
    fn get_retries_transient_errors() {
        let srv = TestServer::start(vec![
            Reply::json(503, "{}"),
            Reply::json(429, "{}"),
            Reply::json(200, r#"{"version":"1001.0.0"}"#),
        ]);
        assert_eq!(client(&srv).server_info().unwrap().version, "1001.0.0");
        assert_eq!(srv.requests().len(), 3);
    }

    #[test]
    fn writes_are_never_retried() {
        let srv = TestServer::start(vec![Reply::json(503, "{}"), Reply::json(201, "{}")]);
        assert!(client(&srv).add_comment("A-1", "hi").is_err());
        assert_eq!(srv.requests().len(), 1, "a POST must not be repeated");
    }

    #[test]
    fn errors_carry_jira_messages_and_status() {
        let srv = TestServer::start(vec![Reply::json(
            404,
            r#"{"errorMessages":["Issue does not exist"],"errors":{}}"#,
        )]);
        let err = client(&srv).issue("A-9").unwrap_err();
        let api = err.downcast_ref::<ApiError>().unwrap();
        assert_eq!(api.status, 404);
        assert!(err.to_string().contains("Issue does not exist"));
    }

    #[test]
    fn assign_uses_account_id_and_null_to_unassign() {
        let srv = TestServer::start(vec![Reply::json(204, ""), Reply::json(204, "")]);
        let c = client(&srv);
        c.assign("A-1", Some("acc-1")).unwrap();
        c.assign("A-1", None).unwrap();
        let reqs = srv.requests();
        assert!(
            reqs[0]
                .line
                .starts_with("PUT /rest/api/3/issue/A-1/assignee")
        );
        assert_eq!(json_of(&reqs[0].body), json!({"accountId": "acc-1"}));
        assert_eq!(json_of(&reqs[1].body), json!({"accountId": null}));
    }

    #[test]
    fn watch_posts_a_bare_account_id_and_unwatch_deletes() {
        let srv = TestServer::start(vec![Reply::json(204, ""), Reply::json(204, "")]);
        let c = client(&srv);
        c.watch("A-1", "acc-1", true).unwrap();
        c.watch("A-1", "acc-1", false).unwrap();
        let reqs = srv.requests();
        assert!(
            reqs[0]
                .line
                .starts_with("POST /rest/api/3/issue/A-1/watchers ")
        );
        assert_eq!(json_of(&reqs[0].body), json!("acc-1"));
        assert!(
            reqs[1]
                .line
                .starts_with("DELETE /rest/api/3/issue/A-1/watchers?accountId=acc-1 "),
            "{}",
            reqs[1].line
        );
    }

    #[test]
    fn link_and_delete_bodies() {
        let srv = TestServer::start(vec![Reply::json(201, ""), Reply::json(204, "")]);
        let c = client(&srv);
        c.link("A-2", "A-1", "Blocks").unwrap();
        c.delete("A-3").unwrap();
        let reqs = srv.requests();
        assert!(reqs[0].line.starts_with("POST /rest/api/3/issueLink "));
        assert_eq!(
            json_of(&reqs[0].body),
            json!({"type": {"name": "Blocks"}, "inwardIssue": {"key": "A-2"}, "outwardIssue": {"key": "A-1"}})
        );
        assert!(reqs[1].line.starts_with("DELETE /rest/api/3/issue/A-3 "));
    }

    #[test]
    fn agile_calls_use_the_agile_base() {
        let sprints = r#"{"values":[{"id":7,"name":"Sprint 7","state":"active"}]}"#;
        let srv = TestServer::start(vec![
            Reply::json(200, sprints),
            Reply::json(204, ""),
            Reply::json(204, ""),
            Reply::json(204, ""),
        ]);
        let c = client(&srv);
        let s = c.sprints(5, "active,future").unwrap();
        assert_eq!(s[0].name, "Sprint 7");
        let keys = vec!["A-1".to_owned(), "A-2".to_owned()];
        c.move_to_sprint(7, &keys).unwrap();
        c.move_to_backlog(&keys).unwrap();
        c.rank(&keys[..1], Some("A-9"), None).unwrap();
        let reqs = srv.requests();
        assert!(
            reqs[0]
                .line
                .starts_with("GET /rest/agile/1.0/board/5/sprint?state=active%2Cfuture"),
            "{}",
            reqs[0].line
        );
        assert!(
            reqs[1]
                .line
                .starts_with("POST /rest/agile/1.0/sprint/7/issue ")
        );
        assert_eq!(json_of(&reqs[1].body), json!({"issues": ["A-1", "A-2"]}));
        assert!(
            reqs[2]
                .line
                .starts_with("POST /rest/agile/1.0/backlog/issue ")
        );
        assert!(reqs[3].line.starts_with("PUT /rest/agile/1.0/issue/rank "));
        assert_eq!(
            json_of(&reqs[3].body),
            json!({"issues": ["A-1"], "rankBeforeIssue": "A-9"})
        );
    }

    #[test]
    fn create_returns_the_new_key_and_worklog_sends_time_spent() {
        let srv = TestServer::start(vec![
            Reply::json(201, r#"{"id":"1","key":"A-9"}"#),
            Reply::json(201, "{}"),
        ]);
        let c = client(&srv);
        assert_eq!(c.create("A", "Task", "Do it", "", None).unwrap(), "A-9");
        c.worklog("A-9", "1h 30m", "").unwrap();
        let reqs = srv.requests();
        assert_eq!(
            json_of(&reqs[0].body),
            json!({"fields": {"project": {"key": "A"}, "issuetype": {"name": "Task"}, "summary": "Do it"}})
        );
        assert_eq!(json_of(&reqs[1].body), json!({"timeSpent": "1h 30m"}));
    }

    #[test]
    fn comment_body_is_adf() {
        let srv = TestServer::start(vec![Reply::json(201, "{}")]);
        client(&srv).add_comment("A-1", "hello").unwrap();
        let body: Value = serde_json::from_str(&srv.requests()[0].body).unwrap();
        assert_eq!(body["body"]["type"], "doc");
        assert_eq!(body["body"]["content"][0]["content"][0]["text"], "hello");
    }

    #[test]
    fn move_to_matches_transition_or_target_status() {
        let ts = r#"{"transitions":[{"id":"11","name":"Start work","to":{"name":"In Progress"}},{"id":"31","name":"Done","to":{"name":"Done"}}]}"#;
        let srv = TestServer::start(vec![Reply::json(200, ts), Reply::json(204, "")]);
        let t = client(&srv).move_to("A-1", "in progress").unwrap();
        assert_eq!(t.id, "11");
        assert_eq!(
            json_of(&srv.requests()[1].body),
            json!({"transition": {"id": "11"}})
        );

        let srv = TestServer::start(vec![Reply::json(200, ts)]);
        let err = client(&srv)
            .move_to("A-1", "Blocked")
            .unwrap_err()
            .to_string();
        assert!(err.contains("available: Start work, Done"), "{err}");
    }

    #[test]
    fn find_users_drops_apps_and_inactive() {
        let body = r#"[{"accountId":"a","displayName":"Ada","accountType":"atlassian","active":true},
                       {"accountId":"b","displayName":"Bot","accountType":"app","active":true},
                       {"accountId":"c","displayName":"Old","accountType":"atlassian","active":false}]"#;
        let srv = TestServer::start(vec![Reply::json(200, body)]);
        let users = client(&srv).find_users("a").unwrap();
        assert_eq!(
            users
                .iter()
                .map(|u| u.display_name.as_str())
                .collect::<Vec<_>>(),
            ["Ada"]
        );
    }
}
