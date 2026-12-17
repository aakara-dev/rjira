//! The slice of the Jira API the TUI needs, as a trait so the UI is tested
//! against a fake (same idea as jt's internal/tui/backend.go).

use anyhow::Result;
use serde_json::Value;

use crate::jira::{
    BoardConfig, Client, Issue, IssueTypeInfo, LinkType, Project, SearchPage, Sprint, Transition,
    User,
};

pub trait Backend: Send + Sync {
    fn search(&self, jql: &str, page_token: Option<&str>, max: u32) -> Result<SearchPage>;
    fn issue(&self, key: &str) -> Result<Issue>;
    fn myself(&self) -> Result<User>;
    fn transitions(&self, key: &str) -> Result<Vec<Transition>>;
    fn transition(&self, key: &str, id: &str) -> Result<()>;
    fn comment(&self, key: &str, text: &str) -> Result<()>;
    fn assign(&self, key: &str, account_id: Option<&str>) -> Result<()>;
    fn assignable_users(&self, project: &str, query: &str) -> Result<Vec<User>>;
    fn find_users(&self, query: &str) -> Result<Vec<User>>;
    fn edit(&self, key: &str, fields: Value) -> Result<()>;
    fn set_description(&self, key: &str, text: &str) -> Result<()>;
    fn create(&self, project: &str, kind: &str, summary: &str, description: &str)
    -> Result<String>;
    fn issue_types(&self, project: &str) -> Result<Vec<IssueTypeInfo>>;
    fn worklog(&self, key: &str, spent: &str, comment: &str) -> Result<()>;
    fn watch(&self, key: &str, account_id: &str, watch: bool) -> Result<()>;
    fn link_types(&self) -> Result<Vec<LinkType>>;
    fn link(&self, inward: &str, outward: &str, type_name: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
    fn sprints(&self, board_id: u64, states: &str) -> Result<Vec<Sprint>>;
    fn move_to_sprint(&self, sprint_id: u64, keys: &[String]) -> Result<()>;
    fn move_to_backlog(&self, keys: &[String]) -> Result<()>;
    fn rank(&self, keys: &[String], before: Option<&str>, after: Option<&str>) -> Result<()>;
    fn projects(&self) -> Result<Vec<Project>>;
    fn board_config(&self, board_id: u64) -> Result<BoardConfig>;
    fn board_issues(&self, board_id: u64, jql: &str) -> Result<Vec<Issue>>;
    fn sprint_issues(&self, sprint_id: u64) -> Result<Vec<Issue>>;
    fn epic_progress(&self, epic: &str) -> Result<(u32, u32)>;
}

impl Backend for Client {
    fn search(&self, jql: &str, page_token: Option<&str>, max: u32) -> Result<SearchPage> {
        Client::search(self, jql, page_token, max)
    }
    fn issue(&self, key: &str) -> Result<Issue> {
        Client::issue(self, key)
    }
    fn myself(&self) -> Result<User> {
        Client::myself(self)
    }
    fn transitions(&self, key: &str) -> Result<Vec<Transition>> {
        Client::transitions(self, key)
    }
    fn transition(&self, key: &str, id: &str) -> Result<()> {
        Client::transition(self, key, id)
    }
    fn comment(&self, key: &str, text: &str) -> Result<()> {
        Client::add_comment(self, key, text)
    }
    fn assign(&self, key: &str, account_id: Option<&str>) -> Result<()> {
        Client::assign(self, key, account_id)
    }
    fn assignable_users(&self, project: &str, query: &str) -> Result<Vec<User>> {
        Client::assignable_users(self, project, query)
    }
    fn find_users(&self, query: &str) -> Result<Vec<User>> {
        Client::find_users(self, query)
    }
    fn edit(&self, key: &str, fields: Value) -> Result<()> {
        Client::edit(self, key, fields)
    }
    fn set_description(&self, key: &str, text: &str) -> Result<()> {
        Client::set_description(self, key, text)
    }
    fn create(
        &self,
        project: &str,
        kind: &str,
        summary: &str,
        description: &str,
    ) -> Result<String> {
        Client::create(self, project, kind, summary, description, None)
    }
    fn issue_types(&self, project: &str) -> Result<Vec<IssueTypeInfo>> {
        Client::issue_types(self, project)
    }
    fn worklog(&self, key: &str, spent: &str, comment: &str) -> Result<()> {
        Client::worklog(self, key, spent, comment)
    }
    fn watch(&self, key: &str, account_id: &str, watch: bool) -> Result<()> {
        Client::watch(self, key, account_id, watch)
    }
    fn link_types(&self) -> Result<Vec<LinkType>> {
        Client::link_types(self)
    }
    fn link(&self, inward: &str, outward: &str, type_name: &str) -> Result<()> {
        Client::link(self, inward, outward, type_name)
    }
    fn delete(&self, key: &str) -> Result<()> {
        Client::delete(self, key)
    }
    fn sprints(&self, board_id: u64, states: &str) -> Result<Vec<Sprint>> {
        Client::sprints(self, board_id, states)
    }
    fn move_to_sprint(&self, sprint_id: u64, keys: &[String]) -> Result<()> {
        Client::move_to_sprint(self, sprint_id, keys)
    }
    fn move_to_backlog(&self, keys: &[String]) -> Result<()> {
        Client::move_to_backlog(self, keys)
    }
    fn rank(&self, keys: &[String], before: Option<&str>, after: Option<&str>) -> Result<()> {
        Client::rank(self, keys, before, after)
    }
    fn projects(&self) -> Result<Vec<Project>> {
        Client::projects(self)
    }
    fn board_config(&self, board_id: u64) -> Result<BoardConfig> {
        Client::board_config(self, board_id)
    }
    fn board_issues(&self, board_id: u64, jql: &str) -> Result<Vec<Issue>> {
        Client::board_issues(self, board_id, jql)
    }
    fn sprint_issues(&self, sprint_id: u64) -> Result<Vec<Issue>> {
        Client::sprint_issues(self, sprint_id)
    }
    fn epic_progress(&self, epic: &str) -> Result<(u32, u32)> {
        Client::epic_progress(self, epic)
    }
}
