use std::sync::Mutex;

use anyhow::{Result, bail};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use super::{App, EditFor, Effect, Job};
use crate::backend::Backend;
use crate::config::Config;
use crate::jira::{
    BoardColumn, BoardConfig, Issue, IssueTypeInfo, LinkType, Project, SearchPage, Sprint,
    Transition, User,
};

fn issue(key: &str, summary: &str, status: &str) -> Issue {
    serde_json::from_value(json!({"key": key, "fields": {
        "summary": summary,
        "status": {"id": status_id(status), "name": status, "statusCategory": {"key": "indeterminate"}},
        "issuetype": {"name": "Story"},
        "assignee": {"accountId": "acc-ada", "displayName": "Ada Lovelace"},
        "updated": "2026-01-01T00:00:00.000+0000",
        "description": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Load orders into the lake."}]}]},
        "comment": {"total": 1, "comments": [{"author": {"displayName": "Alan Turing"}, "created": "2026-01-01T00:00:00.000+0000",
            "body": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Looks good"}]}]}}]}
    }}))
    .unwrap()
}

fn status_id(name: &str) -> &'static str {
    match name {
        "To Do" => "1",
        "In Progress" => "3",
        _ => "5",
    }
}

#[derive(Default)]
struct Fake {
    /// "scrum" boards load the active sprint; anything else open work.
    board_kind: String,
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
            {"id": "11", "name": "Start work", "to": {"id": "3", "name": "In Progress"}},
            {"id": "31", "name": "Done", "to": {"id": "5", "name": "Done"}}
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
    fn edit(&self, key: &str, fields: serde_json::Value) -> Result<()> {
        self.log(format!("edit {key} {fields}"));
        Ok(())
    }
    fn set_description(&self, key: &str, text: &str) -> Result<()> {
        self.log(format!("describe {key} {text}"));
        Ok(())
    }
    fn create(
        &self,
        project: &str,
        kind: &str,
        summary: &str,
        description: &str,
    ) -> Result<String> {
        self.log(format!("create {project} {kind} {summary} | {description}"));
        Ok("DATA-99".into())
    }
    fn issue_types(&self, project: &str) -> Result<Vec<IssueTypeInfo>> {
        self.log(format!("types {project}"));
        Ok(["Bug", "Task", "Sub-task"]
            .iter()
            .map(|n| IssueTypeInfo {
                name: (*n).into(),
                subtask: *n == "Sub-task",
            })
            .collect())
    }
    fn worklog(&self, key: &str, spent: &str, comment: &str) -> Result<()> {
        self.log(format!("worklog {key} {spent} | {comment}"));
        Ok(())
    }
    fn watch(&self, key: &str, account: &str, watch: bool) -> Result<()> {
        self.log(format!("watch {key} {account} {watch}"));
        Ok(())
    }
    fn link_types(&self) -> Result<Vec<LinkType>> {
        Ok(vec![LinkType {
            name: "Blocks".into(),
            inward: "is blocked by".into(),
            outward: "blocks".into(),
        }])
    }
    fn link(&self, inward: &str, outward: &str, type_name: &str) -> Result<()> {
        self.log(format!("link in={inward} out={outward} {type_name}"));
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<()> {
        self.log(format!("delete {key}"));
        Ok(())
    }
    fn sprints(&self, board: u64, states: &str) -> Result<Vec<Sprint>> {
        self.log(format!("sprints {board} {states}"));
        Ok(vec![Sprint {
            id: 7,
            name: "Sprint 7".into(),
            state: "active".into(),
            end_date: Some("2026-12-20T10:00:00.000Z".into()),
        }])
    }
    fn move_to_sprint(&self, sprint: u64, keys: &[String]) -> Result<()> {
        self.log(format!("sprint {sprint} {}", keys.join(",")));
        Ok(())
    }
    fn move_to_backlog(&self, keys: &[String]) -> Result<()> {
        self.log(format!("backlog {}", keys.join(",")));
        Ok(())
    }
    fn projects(&self) -> Result<Vec<Project>> {
        self.log("projects".into());
        Ok(["DATA", "OPS", "FIN"]
            .iter()
            .map(|k| Project {
                key: (*k).into(),
                name: format!("{k} team"),
            })
            .collect())
    }
    fn board_config(&self, board: u64) -> Result<BoardConfig> {
        self.log(format!("board {board}"));
        let col = |n: &str, id: &str| BoardColumn {
            name: n.into(),
            statuses: vec![id.into()],
        };
        Ok(BoardConfig {
            name: "DATA board".into(),
            kind: if self.board_kind.is_empty() {
                "simple".into()
            } else {
                self.board_kind.clone()
            },
            columns: vec![col("To Do", "1"), col("In Progress", "3"), col("Done", "5")],
        })
    }
    fn board_issues(&self, board: u64, jql: &str) -> Result<Vec<Issue>> {
        self.log(format!("board issues {board} {jql}"));
        Ok(self.issues.clone())
    }
    fn sprint_issues(&self, sprint: u64) -> Result<Vec<Issue>> {
        self.log(format!("sprint issues {sprint}"));
        Ok(self.issues.clone())
    }
    fn epic_progress(&self, epic: &str) -> Result<(u32, u32)> {
        self.log(format!("progress {epic}"));
        Ok((1, 3))
    }
    fn rank(&self, keys: &[String], before: Option<&str>, after: Option<&str>) -> Result<()> {
        self.log(format!(
            "rank {} before={} after={}",
            keys.join(","),
            before.unwrap_or("-"),
            after.unwrap_or("-")
        ));
        Ok(())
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
            "server: https://ex.atlassian.net\nlogin: me@x.com\ninstallation: Cloud\nprojects:\n  data: {project: {key: DATA}, board: {id: 5}}\n  ops: {project: {key: OPS}}\n",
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
        s.contains("t status · c comment · e edit · a assign"),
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

fn has(h: &H, call: &str) -> bool {
    h.fake.calls().iter().any(|c| c == call)
}

#[test]
fn edit_summary_labels_and_priority() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char('e'));
    h.typ("summ");
    h.key(KeyCode::Enter);
    assert!(h.screen().contains("summary of DATA-1"));
    for _ in 0.."Summary 1".len() {
        h.key(KeyCode::Backspace);
    }
    h.typ("Load orders");
    h.key(KeyCode::Enter);
    assert!(
        has(&h, r#"edit DATA-1 {"summary":"Load orders"}"#),
        "{:?}",
        h.fake.calls()
    );

    h.key(KeyCode::Char('e'));
    h.typ("lab");
    h.key(KeyCode::Enter);
    h.typ("etl, nightly");
    h.key(KeyCode::Enter);
    assert!(
        has(&h, r#"edit DATA-1 {"labels":["etl","nightly"]}"#),
        "{:?}",
        h.fake.calls()
    );

    h.key(KeyCode::Char('e'));
    h.typ("prio");
    h.key(KeyCode::Enter);
    h.typ("high");
    h.key(KeyCode::Enter);
    assert!(
        has(&h, r#"edit DATA-1 {"priority":{"name":"Highest"}}"#)
            || has(&h, r#"edit DATA-1 {"priority":{"name":"High"}}"#)
    );
}

#[test]
fn description_goes_through_the_editor() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char('E'));
    // From a list the description is fetched first.
    assert!(has(&h, "issue DATA-1"));
    let Some(Effect::Editor { purpose, text }) = h.effects.pop() else {
        panic!("{:?}", h.effects)
    };
    assert_eq!(
        purpose,
        EditFor::Description {
            key: "DATA-1".into()
        }
    );
    assert_eq!(text, "Load orders into the lake.");
    h.app.edited(purpose.clone(), &text, text.clone());
    h.pump();
    assert!(h.screen().contains("no changes"));
    h.app.edited(purpose, &text, "New text\n".into());
    h.pump();
    assert!(has(&h, "describe DATA-1 New text"));
}

#[test]
fn worklog_requires_a_duration() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char('w'));
    h.typ("reviewed");
    h.key(KeyCode::Enter);
    assert!(
        h.screen().contains("start with a duration"),
        "the prompt stays open"
    );
    assert!(h.app.popup.is_some());
    for _ in 0.."reviewed".len() {
        h.key(KeyCode::Backspace);
    }
    h.typ("1h 30m reviewed PR");
    h.key(KeyCode::Enter);
    assert!(
        has(&h, "worklog DATA-1 1h 30m | reviewed PR"),
        "{:?}",
        h.fake.calls()
    );
}

#[test]
fn watch_link_and_branch() {
    let mut h = H::new(Fake::new(2));
    h.key(KeyCode::Char('W'));
    assert!(has(&h, "watch DATA-1 acc-me true"));

    h.key(KeyCode::Char('L'));
    assert!(h.screen().contains("is blocked by"));
    h.key(KeyCode::Enter); // "blocks"
    h.typ("2");
    h.key(KeyCode::Enter);
    // "DATA-1 blocks DATA-2": DATA-1 is the outward issue.
    assert!(
        has(&h, "link in=DATA-2 out=DATA-1 Blocks"),
        "{:?}",
        h.fake.calls()
    );

    h.key(KeyCode::Char('b'));
    assert_eq!(
        h.effects.last(),
        Some(&Effect::Copy("feat/DATA-1-summary-1".into()))
    );
}

#[test]
fn delete_asks_first() {
    let mut h = H::new(Fake::new(2));
    h.key(KeyCode::Char('D'));
    assert!(h.screen().contains("Delete DATA-1?"));
    h.key(KeyCode::Char('n'));
    assert!(!has(&h, "delete DATA-1"));
    h.key(KeyCode::Char('D'));
    h.key(KeyCode::Char('y'));
    assert!(has(&h, "delete DATA-1"));
    let s = h.screen();
    assert!(
        s.contains("deleted DATA-1") && !s.contains("Summary 1 "),
        "{s}"
    );
}

#[test]
fn marks_apply_actions_to_all_marked_issues() {
    let mut h = H::new(Fake::new(3));
    h.key(KeyCode::Char('v'));
    h.key(KeyCode::Char('v'));
    assert!(h.screen().contains("2 marked"));
    h.key(KeyCode::Char('m'));
    assert!(has(&h, "sprints 5 active,future"));
    h.key(KeyCode::Enter);
    assert!(has(&h, "sprint 7 DATA-1,DATA-2"), "{:?}", h.fake.calls());
    assert_eq!(h.app.marked(), 0, "marks clear after an action");

    h.key(KeyCode::Char('V'));
    h.key(KeyCode::Char('t'));
    h.typ("start");
    h.key(KeyCode::Enter);
    let calls = h.fake.calls();
    for k in ["DATA-1", "DATA-2", "DATA-3"] {
        assert!(calls.contains(&format!("transition {k} 11")), "{calls:?}");
    }
    assert!(h.screen().contains("3 issues → Start work"));

    h.key(KeyCode::Char('V'));
    h.key(KeyCode::Char('B'));
    assert!(has(&h, "backlog DATA-1,DATA-2,DATA-3"));
}

#[test]
fn rank_swaps_rows_and_calls_agile_rank() {
    let mut h = H::new(Fake::new(3));
    h.key(KeyCode::Char('J'));
    assert!(has(&h, "rank DATA-1 before=- after=DATA-2"));
    // The refresh keeps the server's order; rank the last row up.
    h.key(KeyCode::Char('G'));
    h.key(KeyCode::Char('K'));
    assert!(
        has(&h, "rank DATA-3 before=DATA-2 after=-"),
        "{:?}",
        h.fake.calls()
    );
    h.key(KeyCode::Char('/'));
    h.typ("3");
    h.key(KeyCode::Enter);
    h.key(KeyCode::Char('K'));
    assert!(h.screen().contains("clear the filter to rank"));
}

#[test]
fn sprint_move_without_board_explains_config() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char(':'));
    h.typ("project ops");
    h.key(KeyCode::Enter);
    h.app.handle(super::Msg::Searched {
        list: 0,
        append: false,
        page: Ok(SearchPage::default()),
    });
    // OPS has no board; use the detail of a known key to have a selection.
    h.key(KeyCode::Char(':'));
    h.typ("OPS-1");
    h.key(KeyCode::Enter);
    h.key(KeyCode::Char('m'));
    assert!(h.screen().contains("no board for OPS"), "{}", h.screen());
}

#[test]
fn create_issue_form() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Char('n'));
    assert!(has(&h, "types DATA"));
    let s = h.screen();
    assert!(
        s.contains("new issue in DATA") && s.contains("‹ Task ›"),
        "{s}"
    );
    h.ctrl('s');
    assert!(h.screen().contains("a summary is required"));
    h.typ("Nightly load");
    h.key(KeyCode::Tab); // description
    h.typ("details");
    h.key(KeyCode::BackTab);
    h.key(KeyCode::BackTab); // type
    h.key(KeyCode::Left);
    h.ctrl('s');
    assert!(
        has(&h, "create DATA Bug Nightly load | details"),
        "{:?}",
        h.fake.calls()
    );
    assert!(has(&h, "issue DATA-99"), "the new issue opens");
    assert!(
        h.effects.is_empty(),
        "typing in the form must not open or copy anything: {:?}",
        h.effects
    );
}

fn cmd(h: &mut H, line: &str) {
    h.key(KeyCode::Char(':'));
    h.typ(line);
    h.key(KeyCode::Enter);
}

#[test]
fn board_groups_cards_by_status_and_moves_them() {
    let mut fake = Fake::new(3);
    fake.issues[0] = issue("DATA-1", "Summary 1", "To Do");
    let mut h = H::new(fake);
    cmd(&mut h, "board");
    assert!(has(&h, "board 5"));
    assert!(
        h.fake
            .calls()
            .iter()
            .any(|c| c.starts_with("board issues 5 resolution = Unresolved"))
    );
    let s = h.screen();
    assert!(
        s.contains("TO DO 1") && s.contains("IN PROGRESS 2") && s.contains("DONE 0"),
        "{s}"
    );
    assert!(s.contains("DATA board") && s.contains("0/3 done"), "{s}");

    // l to In Progress, L moves the card to Done via the transition into status 5.
    h.key(KeyCode::Char('l'));
    h.key(KeyCode::Char('L'));
    assert!(has(&h, "transition DATA-2 31"), "{:?}", h.fake.calls());
    assert!(h.screen().contains("DATA-2 → Done"));

    // No transition leads into To Do: the move fails and the board reloads.
    h.key(KeyCode::Char('l'));
    h.key(KeyCode::Char('h'));
    h.key(KeyCode::Char('H'));
    let s = h.screen();
    assert!(s.contains("has no transition into \"To Do\""), "{s}");
    assert!(s.contains("TO DO 1"), "the failed move is undone: {s}");

    h.key(KeyCode::Char('S'));
    let s = h.screen();
    assert!(
        s.contains("By assignee") && s.contains("Ada Lovelace"),
        "{s}"
    );
    h.key(KeyCode::Esc);
    h.key(KeyCode::Enter);
    assert!(
        h.screen().contains("Load orders into the lake."),
        "enter opens the card"
    );
}

#[test]
fn scrum_board_shows_the_active_sprint() {
    let mut fake = Fake::new(2);
    fake.board_kind = "scrum".into();
    let mut h = H::new(fake);
    cmd(&mut h, "board");
    assert!(
        has(&h, "sprints 5 active") && has(&h, "sprint issues 7"),
        "{:?}",
        h.fake.calls()
    );
    assert!(h.screen().contains("Sprint 7"));
}

#[test]
fn home_dashboard_sections_open_issues_and_lists() {
    let mut h = H::new(Fake::new(2));
    cmd(&mut h, "home");
    let s = h.screen();
    for t in [
        "In progress",
        "Up next",
        "Due this week",
        "Watching",
        "Reported by me",
    ] {
        assert!(s.contains(t), "{t}: {s}");
    }
    assert!(
        h.fake
            .calls()
            .iter()
            .any(|c| c.contains(r#"project = "DATA" AND reporter = currentUser()"#))
    );
    h.key(KeyCode::Char(']'));
    h.key(KeyCode::Enter);
    assert!(has(&h, "issue DATA-1"));
    h.key(KeyCode::Esc);
    h.key(KeyCode::Char('O'));
    assert!(
        h.screen().contains("Up next"),
        "O opens the section as a list"
    );
}

#[test]
fn epics_list_shows_child_progress_and_epic_opens_children() {
    let mut h = H::new(Fake::new(2));
    cmd(&mut h, "epics");
    assert!(
        h.fake
            .calls()
            .iter()
            .any(|c| c.starts_with(r#"search project = "DATA" AND issuetype = Epic"#))
    );
    assert!(has(&h, "progress DATA-1") && has(&h, "progress DATA-2"));
    assert!(h.screen().contains("1/3"), "{}", h.screen());
    cmd(&mut h, "epic data-1");
    assert!(has(&h, "search parent = DATA-1 ORDER BY rank ASC token=-"));
}

#[test]
fn preview_pane_toggles() {
    let mut h = H::new(Fake::new(1));
    assert!(h.screen().contains("enter for description"));
    h.key(KeyCode::Char('p'));
    assert!(!h.screen().contains("enter for description"));
}

#[test]
fn export_writes_csv_and_markdown() {
    let dir = std::env::temp_dir().join(format!("rjira-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut h = H::new(Fake::new(2));
    let md = dir.join("out.md");
    cmd(&mut h, &format!("export md {}", md.display()));
    let text = std::fs::read_to_string(&md).unwrap();
    assert!(
        text.starts_with("| Key | Type | Status |") && text.contains("| DATA-2 |"),
        "{text}"
    );
    let csv = dir.join("out.csv");
    cmd(&mut h, &format!("export {}", csv.display()));
    assert!(
        std::fs::read_to_string(&csv)
            .unwrap()
            .starts_with("Key,Type,Status")
    );
    assert!(h.screen().contains("exported 2 issues"));
    cmd(&mut h, "export xml");
    assert!(h.screen().contains("must be csv or md"));
    h.key(KeyCode::Enter);
    cmd(&mut h, "export");
    assert!(h.screen().contains("nothing to export"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn theme_and_saved_query_update_the_config() {
    let mut h = H::new(Fake::new(1));
    cmd(&mut h, "theme");
    assert!(h.screen().contains("gruvbox"));
    h.key(KeyCode::Esc);
    cmd(&mut h, "theme bogus");
    assert!(h.screen().contains("unknown theme"));
    cmd(&mut h, "theme nord");
    assert_eq!(h.app.cfg.theme, "nord");
    assert!(h.screen().contains("not saved: test mode"));
    super::theme::set("tokyonight");

    cmd(&mut h, "issues");
    cmd(&mut h, "save open-data");
    assert_eq!(
        h.app.cfg.saved_queries["open-data"],
        r#"project = "DATA" ORDER BY updated DESC"#
    );
    cmd(&mut h, "open-data");
    assert!(h.screen().contains("open-data"));
}

#[test]
fn project_picker_lists_every_project_and_dash_goes_back() {
    let mut h = H::new(Fake::new(1));
    h.ctrl('p');
    assert!(has(&h, "projects"));
    let s = h.screen();
    assert!(s.contains("saved as data") && s.contains("FIN team"), "{s}");
    assert!(
        !s.contains("DATA team"),
        "saved projects are not listed twice: {s}"
    );
    h.typ("fin");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.project, "FIN");
    cmd(&mut h, "project -");
    assert_eq!(h.app.project, "DATA");
}

#[test]
fn project_picker_with_my_projects_skips_the_site_list() {
    let mut h = H::new(Fake::new(1));
    h.app.cfg.my_projects = vec!["data".into(), "INFRA".into()];
    h.ctrl('p');
    let s = h.screen();
    assert!(s.contains("saved as data") && s.contains("INFRA"), "{s}");
    assert!(!s.contains("FIN team") && !s.contains("OPS"), "{s}");
    assert!(
        !has(&h, "projects"),
        "the site's project list is not fetched"
    );
    h.typ("infra");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.project, "INFRA");
}

#[test]
fn tab_cycles_views() {
    let mut h = H::new(Fake::new(1));
    h.key(KeyCode::Tab);
    assert!(h.screen().contains("DATA board"), "issues → board");
    h.key(KeyCode::Tab);
    assert!(h.screen().contains("Active sprint"));
    for _ in 0..3 {
        h.key(KeyCode::Tab);
    }
    assert!(h.screen().contains("In progress"), "wraps round to home");
}

#[test]
fn watched_issue_updates_notify_after_the_first_poll() {
    let mut h = H::new(Fake::new(2));
    h.app.cfg.tui.bell = true;
    h.app.watch_every = std::time::Duration::from_secs(60);
    let poll = |h: &mut H| {
        h.app.watch_next = std::time::Instant::now();
        h.app.tick();
        h.pump();
    };
    poll(&mut h);
    assert!(h.fake.calls().iter().any(|c| {
        c.contains("watcher = currentUser() OR assignee = currentUser()") && c.contains("-2m")
    }));
    assert!(
        !h.screen().contains("updated ·"),
        "the first poll is a baseline"
    );
    poll(&mut h);
    assert!(!h.screen().contains("updated ·"), "nothing changed");
    h.fake.issues[1].fields.updated = Some("2026-12-17T10:00:00.000+0000".into());
    poll(&mut h);
    assert!(
        h.screen().contains("DATA-2 updated · Summary 2"),
        "{}",
        h.screen()
    );
    assert_eq!(h.effects.last(), Some(&Effect::Bell));
}
