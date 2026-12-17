//! Jira REST shapes (Cloud v3 and Data Center v2): only the fields rjira reads.

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Issue {
    pub key: String,
    #[serde(default)]
    pub fields: Fields,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Fields {
    pub summary: String,
    pub status: Option<Status>,
    #[serde(rename = "issuetype")]
    pub issue_type: Option<Named>,
    pub priority: Option<Named>,
    pub assignee: Option<User>,
    pub reporter: Option<User>,
    pub labels: Vec<String>,
    pub components: Vec<Named>,
    pub parent: Option<Box<Issue>>,
    pub created: Option<String>,
    pub updated: Option<String>,
    /// ADF on Cloud, a wiki-markup string on Data Center; rendered by `adf`.
    pub description: Option<Value>,
    pub comment: Option<CommentPage>,
    pub watches: Option<Watches>,
    #[serde(rename = "issuelinks")]
    pub issue_links: Vec<IssueLink>,
    pub subtasks: Vec<Issue>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Watches {
    pub is_watching: bool,
    pub watch_count: u32,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IssueLink {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: LinkType,
    pub inward_issue: Option<Box<Issue>>,
    pub outward_issue: Option<Box<Issue>>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct LinkType {
    pub name: String,
    pub inward: String,
    pub outward: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub struct Sprint {
    pub id: u64,
    pub name: String,
    pub state: String,
    pub end_date: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct IssueTypeInfo {
    pub name: String,
    pub subtask: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    pub id: String,
    pub name: String,
    pub status_category: Option<StatusCategory>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct StatusCategory {
    /// "new", "indeterminate" or "done".
    pub key: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Named {
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(from = "RawUser")]
pub struct User {
    /// What the API takes to name this user: the accountId on Cloud, the
    /// username (`name`) on Data Center.
    pub account_id: String,
    pub display_name: String,
    pub email_address: Option<String>,
    /// "atlassian" for people; apps and bots have other values. Cloud only.
    pub account_type: Option<String>,
    pub active: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawUser {
    account_id: String,
    name: String,
    display_name: String,
    email_address: Option<String>,
    account_type: Option<String>,
    active: Option<bool>,
}

impl From<RawUser> for User {
    fn from(r: RawUser) -> Self {
        User {
            account_id: if r.account_id.is_empty() {
                r.name
            } else {
                r.account_id
            },
            display_name: r.display_name,
            email_address: r.email_address,
            account_type: r.account_type,
            active: r.active,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CommentPage {
    pub comments: Vec<Comment>,
    pub total: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Comment {
    pub author: Option<User>,
    pub body: Value,
    pub created: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Transition {
    pub id: String,
    pub name: String,
    pub to: Option<Status>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchPage {
    pub issues: Vec<Issue>,
    pub next_page_token: Option<String>,
    pub is_last: Option<bool>,
}

impl SearchPage {
    pub fn has_more(&self) -> bool {
        self.next_page_token.is_some() && self.is_last != Some(true)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ServerInfo {
    pub version: String,
    pub deployment_type: String,
}

impl Issue {
    pub fn status(&self) -> &str {
        self.fields.status.as_ref().map_or("", |s| s.name.as_str())
    }

    pub fn status_category(&self) -> &str {
        self.fields
            .status
            .as_ref()
            .and_then(|s| s.status_category.as_ref())
            .map_or("", |c| c.key.as_str())
    }

    pub fn assignee(&self) -> &str {
        self.fields
            .assignee
            .as_ref()
            .map_or("", |u| u.display_name.as_str())
    }

    pub fn kind(&self) -> &str {
        self.fields
            .issue_type
            .as_ref()
            .map_or("", |t| t.name.as_str())
    }

    pub fn priority(&self) -> &str {
        self.fields
            .priority
            .as_ref()
            .map_or("", |p| p.name.as_str())
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Project {
    pub key: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Board {
    pub id: u64,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Version {
    pub name: String,
    pub released: bool,
    pub archived: bool,
    pub release_date: Option<String>,
}

/// An agile board's columns, each mapped to status ids.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoardConfig {
    pub name: String,
    /// "scrum", "kanban" or "simple" (team-managed).
    pub kind: String,
    pub columns: Vec<BoardColumn>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoardColumn {
    pub name: String,
    pub statuses: Vec<String>,
}
