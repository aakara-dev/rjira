//! The slice of the Jira API the TUI needs, as a trait so the UI is tested
//! against a fake (same idea as jt's internal/tui/backend.go).

use anyhow::Result;

use crate::jira::{Client, Issue, SearchPage, Transition, User};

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
}
