//! Blocking Jira Cloud REST v3 client.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::adf;
use super::types::{Issue, SearchPage, ServerInfo, Transition, User};

/// Fields requested for lists and issue views. Asking for *all would also
/// return every custom field, which is most of the payload on large sites.
const FIELDS: &str =
    "summary,status,issuetype,priority,assignee,reporter,labels,components,parent,created,updated";
const DETAIL_FIELDS: &str = "summary,status,issuetype,priority,assignee,reporter,labels,components,parent,created,updated,description,comment";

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
        let url = format!("{}/rest/api/3{path}", self.base);
        for attempt in 1.. {
            let res = match method {
                Method::Get => {
                    let mut r = self
                        .agent
                        .get(&url)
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
            // Only GETs are retried: repeating a POST/PUT could add a comment twice.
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
