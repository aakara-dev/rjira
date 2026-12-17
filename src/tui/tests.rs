use std::sync::Mutex;

use anyhow::{Result, bail};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use super::{App, Effect, Job};
use crate::backend::Backend;
use crate::config::Config;
use crate::jira::{Issue, SearchPage, Transition, User};

fn issue(key: &str, summary: &str, status: &str) -> Issue {
    serde_json::from_value(json!({"key": key, "fields": {
        "summary": summary,
        "status": {"name": status, "statusCategory": {"key": "indeterminate"}},
        "issuetype": {"name": "Story"},
        "assignee": {"accountId": "acc-ada", "displayName": "Ada Lovelace"},
        "updated": "2026-01-01T00:00:00.000+0000",
        "description": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Load orders into the lake."}]}]},
        "comment": {"total": 1, "comments": [{"author": {"displayName": "Alan Turing"}, "created": "2026-01-01T00:00:00.000+0000",
            "body": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Looks good"}]}]}}]}
    }}))
    .unwrap()
}

#[derive(Default)]
struct Fake {
    issues: Vec<Issue>,
    /// When set, the first page returns only `page_size` issues and a token.
    page_size: Option<usize>,
    calls: Mutex<Vec<String>>,
}

impl Fake {
    fn new(n: usize) -> Self {
        let issues = (1..=n)
            .map(|i| issue(&format!("DATA-{i}"), &format!("Summary {i}"), "In Progress"))
            .collect();
        Fake {
            issues,
            ..Default::default()
        }
    }
    fn log(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Backend for Fake {
    fn search(&self, jql: &str, token: Option<&str>, _max: u32) -> Result<SearchPage> {
        self.log(format!("search {jql} token={}", token.unwrap_or("-")));
        let (issues, next) = match (self.page_size, token) {
            (Some(n), None) => (self.issues[..n].to_vec(), Some("page2".to_owned())),
            (Some(n), Some(_)) => (self.issues[n..].to_vec(), None),
            (None, _) => (self.issues.clone(), None),
        };
        Ok(SearchPage {
            issues,
            next_page_token: next.clone(),
            is_last: Some(next.is_none()),
        })
    }
    fn issue(&self, key: &str) -> Result<Issue> {
        self.log(format!("issue {key}"));
        match self.issues.iter().find(|i| i.key == key) {
            Some(i) => Ok(i.clone()),
            None => bail!("Jira 404: Issue does not exist"),
        }
    }
    fn myself(&self) -> Result<User> {
        Ok(User {
            account_id: "acc-me".into(),
            display_name: "Me".into(),
            ..Default::default()
        })
    }
    fn transitions(&self, key: &str) -> Result<Vec<Transition>> {
        self.log(format!("transitions {key}"));
        Ok(serde_json::from_value(json!([
            {"id": "11", "name": "Start work", "to": {"name": "In Progress"}},
            {"id": "31", "name": "Done", "to": {"name": "Done"}}
        ]))?)
    }
    fn transition(&self, key: &str, id: &str) -> Result<()> {
        self.log(format!("transition {key} {id}"));
        Ok(())
    }
    fn comment(&self, key: &str, text: &str) -> Result<()> {
        self.log(format!("comment {key} {text}"));
        Ok(())
    }
    fn assign(&self, key: &str, account: Option<&str>) -> Result<()> {
        self.log(format!("assign {key} {}", account.unwrap_or("none")));
        Ok(())
    }
    fn assignable_users(&self, project: &str, query: &str) -> Result<Vec<User>> {
        self.log(format!("assignable {project} {query}"));
        Ok(vec![User {
            account_id: "acc-alan".into(),
            display_name: "Alan Turing".into(),
            ..Default::default()
        }])
    }
    fn find_users(&self, query: &str) -> Result<Vec<User>> {
        self.log(format!("users {query}"));
        Ok(vec![User {
            account_id: "acc-ada".into(),
            display_name: "Ada Lovelace".into(),
            ..Default::default()
        }])
    }
}

struct H {
    app: App,
    fake: Fake,
    effects: Vec<Effect>,
}

impl H {
    fn new(fake: Fake) -> Self {
        let cfg: Config = serde_yaml_ng::from_str(
            "server: https://ex.atlassian.net\nlogin: me@x.com\ninstallation: Cloud\nprojects:\n  data: {project: {key: DATA}}\n  ops: {project: {key: OPS}}\n",
        )
        .unwrap();
        let mut h = H {
            app: App::new(cfg, "DATA".into(), None),
            fake,
            effects: Vec::new(),
        };
        h.pump();
        h
    }

    /// Runs queued jobs to completion, as the worker threads would.
    fn pump(&mut self) {
        loop {
            let jobs = self.app.take_jobs();
            self.effects.extend(self.app.take_effects());
            if jobs.is_empty() {
                return;
            }
            for j in jobs {
                let msg = j.run(&self.fake);
                self.app.handle(msg);
            }
        }
    }

    fn key(&mut self, code: KeyCode) {
        self.app.key(KeyEvent::new(code, KeyModifiers::NONE));
        self.pump();
    }

    fn ctrl(&mut self, c: char) {
        self.app
            .key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        self.pump();
    }

    fn typ(&mut self, s: &str) {
        for c in s.chars() {
            self.key(KeyCode::Char(c));
        }
    }

    fn screen(&mut self) -> String {
        let mut t = Terminal::new(TestBackend::new(120, 30)).unwrap();
        t.draw(|f| self.app.render(f)).unwrap();
        let buf = t.backend().buffer().clone();
        let w = buf.area().width as usize;
        buf.content()
            .chunks(w)
            .map(|row| {
                row.iter()
                    .map(|c| c.symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[test]
fn starts_on_my_issues_and_names_write_actions() {
    let mut h = H::new(Fake::new(3));
    let s = h.screen();
    assert!(s.contains("Assigned to me (3)"), "{s}");
    assert!(s.contains("DATA-1") && s.contains("Summary 1") && s.contains("Ada Lovelace"));
    assert!(
        s.contains("t status · c comment · a assign · o browser"),
        "{s}"
    );
    assert!(h.fake.calls()[0].starts_with("search assignee = currentUser()"));
}

#[test]
fn transition_picker_moves_issue_and_refreshes() {
    let mut h = H::new(Fake::new(2));
    h.key(KeyCode::Char('j'));
    h.key(KeyCode::Char('t'));
    let s = h.screen();
    assert!(
        s.contains("move DATA-2 to") && s.contains("Start work") && s.contains("→ In Progress"),
        "{s}"
    );
    h.typ("don");
    h.key(KeyCode::Enter);
    let calls = h.fake.calls();
    assert!(
        calls.contains(&"transition DATA-2 31".to_owned()),
        "{calls:?}"
    );
    assert!(
        calls.last().unwrap().starts_with("search "),
        "the list reloads after a change"
    );
    assert!(h.screen().contains("DATA-2 → Done"));
}

#[test]
fn comment_is_sent_with_ctrl_s_and_esc_needs_confirming() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char('c'));
    h.typ("hello");
    h.key(KeyCode::Enter);
    h.typ("world");
    h.key(KeyCode::Esc);
    assert!(h.app.popup.is_some(), "one esc keeps a non-empty draft");
    h.ctrl('s');
    assert!(
        h.fake
            .calls()
            .contains(&"comment DATA-1 hello\nworld".to_owned())
    );
    assert!(h.app.popup.is_none());
}

#[test]
fn assign_to_me_and_via_picker_use_account_ids() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char('A'));
    assert!(h.fake.calls().contains(&"assign DATA-1 acc-me".to_owned()));

    h.key(KeyCode::Char('a'));
    h.typ("al");
    assert!(h.fake.calls().contains(&"assignable DATA al".to_owned()));
    assert!(h.screen().contains("Alan Turing"));
    // Fixed entries ("me", "unassigned") are filtered by the query, so the
    // remote match is first.
    h.key(KeyCode::Enter);
    assert!(
        h.fake
            .calls()
            .contains(&"assign DATA-1 acc-alan".to_owned())
    );
}

#[test]
fn user_command_lists_someone_elses_issues() {
    let mut h = H::new(Fake::new(2));
    h.key(KeyCode::Char(':'));
    h.typ("user ada");
    h.key(KeyCode::Enter);
    assert!(h.fake.calls().contains(&"users ada".to_owned()));
    h.key(KeyCode::Enter);
    let last = h.fake.calls().last().unwrap().clone();
    assert_eq!(
        last,
        r#"search assignee = "acc-ada" AND resolution = Unresolved ORDER BY updated DESC token=-"#
    );
    assert!(h.screen().contains("Assigned to Ada Lovelace (2)"));
}

#[test]
fn leader_menu_opens_user_picker() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char(' '));
    assert!(h.screen().contains("another user's issues"));
    h.key(KeyCode::Char('U'));
    assert!(h.screen().contains("issues assigned to"));
}

#[test]
fn detail_shows_url_description_and_comments() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Enter);
    let s = h.screen();
    assert!(s.contains("https://ex.atlassian.net/browse/DATA-1"), "{s}");
    assert!(s.contains("Load orders into the lake."));
    assert!(s.contains("Comments (1)") && s.contains("Alan Turing") && s.contains("Looks good"));
    h.key(KeyCode::Char('q'));
    assert!(
        h.screen().contains("Assigned to me"),
        "q goes back before quitting"
    );
    assert!(!h.app.quit);
}

#[test]
fn open_and_copy_are_effects() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char('o'));
    h.key(KeyCode::Char('Y'));
    h.key(KeyCode::Char('y'));
    assert_eq!(
        h.effects,
        [
            Effect::Open("https://ex.atlassian.net/browse/DATA-1".into()),
            Effect::Copy("https://ex.atlassian.net/browse/DATA-1".into()),
            Effect::Copy("DATA-1".into())
        ]
    );
}

#[test]
fn scrolling_near_the_end_fetches_the_next_page_by_token() {
    let mut fake = Fake::new(30);
    fake.page_size = Some(15);
    let mut h = H::new(fake);
    assert!(h.screen().contains("Assigned to me (15+)"));
    h.key(KeyCode::Char('G'));
    assert!(h.fake.calls().iter().any(|c| c.ends_with("token=page2")));
    assert!(h.screen().contains("Assigned to me (30)"));
}

#[test]
fn quick_search_runs_text_jql_and_opens_result() {
    let mut h = H::new(Fake::new(2));
    h.ctrl('k');
    h.typ("retry");
    assert!(
        h.fake
            .calls()
            .iter()
            .any(|c| c.starts_with(r#"search project = "DATA" AND text ~ "retry*""#))
    );
    h.key(KeyCode::Enter);
    assert!(h.fake.calls().contains(&"issue DATA-1".to_owned()));
}

#[test]
fn hash_search_jumps_to_key_in_current_project() {
    let mut h = H::new(Fake::new(2));
    h.ctrl('k');
    h.typ("#2");
    h.key(KeyCode::Enter);
    assert!(h.fake.calls().contains(&"issue DATA-2".to_owned()));
}

#[test]
fn filter_narrows_the_list() {
    let mut h = H::new(Fake::new(12));
    h.key(KeyCode::Char('/'));
    h.typ("summary 1");
    let s = h.screen();
    assert!(s.contains("(4/12)"), "{s}"); // 1, 10, 11, 12
    h.key(KeyCode::Esc);
    assert!(h.screen().contains("(12)"));
}

#[test]
fn project_switch_rebuilds_the_list() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char(':'));
    h.typ("issues");
    h.key(KeyCode::Enter);
    h.key(KeyCode::Char(':'));
    h.typ("project ops");
    h.key(KeyCode::Enter);
    assert!(
        h.fake
            .calls()
            .last()
            .unwrap()
            .starts_with(r#"search project = "OPS""#)
    );
    assert_eq!(h.app.project, "OPS");
}

#[test]
fn unknown_command_shows_error_toast() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char(':'));
    h.typ("bogus");
    h.key(KeyCode::Enter);
    assert!(h.screen().contains("unknown command: bogus"));
}

#[test]
fn quit_from_root() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char('q'));
    assert!(h.app.quit);
}

#[test]
fn myself_job_is_queued_first() {
    let cfg = Config::default();
    let mut app = App::new(cfg, "DATA".into(), Some("DATA-7".into()));
    let jobs = app.take_jobs();
    assert_eq!(jobs[0], Job::Myself);
    assert!(jobs.contains(&Job::Issue {
        key: "DATA-7".into()
    }));
}
