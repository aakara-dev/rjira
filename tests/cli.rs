//! End-to-end: the real rjira binary against the fake Jira in fake_jira/.
//! Every write goes through clap, the HTTP client and the fake's validation,
//! then the test checks the fake's state.

mod fake_jira;

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use fake_jira::FakeJira;
use serde_json::json;

struct Env {
    fake: FakeJira,
    home: PathBuf,
}

static N: AtomicU32 = AtomicU32::new(0);

/// Runs a command, killing it after 20s so a hang fails instead of stalling.
fn output(mut c: Command, input: Option<&str>) -> Output {
    use std::io::Write;
    let mut child = c
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(i) = input {
        child.stdin.take().unwrap().write_all(i.as_bytes()).unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "rjira {:?} hung for 20s and was killed",
                c.get_args().collect::<Vec<_>>()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

impl Env {
    fn new() -> Self {
        let fake = FakeJira::start(0);
        let home = std::env::temp_dir().join(format!(
            "rjira-e2e-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.yml"), fake.config()).unwrap();
        Env { fake, home }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rjira"));
        // Keep the developer's real Jira settings out of the test.
        for (k, _) in std::env::vars() {
            if ["RJIRA_", "JT_", "JIRA_"].iter().any(|p| k.starts_with(p)) {
                c.env_remove(k);
            }
        }
        c.args(args)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.home)
            .env("RJIRA_CONFIG_FILE", self.home.join("config.yml"))
            .env("RJIRA_API_TOKEN", fake_jira::TOKEN)
            // Both: rjira prefers $VISUAL, and a real editor would hang here.
            .env("VISUAL", "false")
            .env("EDITOR", "false");
        c
    }

    /// Runs rjira and returns stdout; panics with stderr on failure.
    fn ok(&self, args: &[&str]) -> String {
        let out = output(self.cmd(args), None);
        let (o, e) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert!(out.status.success(), "rjira {args:?} failed:\n{e}\n{o}");
        o.into_owned()
    }

    /// Runs rjira expecting failure; returns stderr.
    fn fails(&self, args: &[&str]) -> String {
        let out = output(self.cmd(args), None);
        assert!(!out.status.success(), "rjira {args:?} should fail");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    fn stdin(&self, args: &[&str], input: &str) -> String {
        let out = output(self.cmd(args), Some(input));
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[test]
fn doctor_and_reads() {
    let e = Env::new();
    let d = e.ok(&["doctor"]);
    assert!(!d.contains("FAIL"), "{d}");
    let list = e.ok(&["list", "--plain"]);
    assert_eq!(list.lines().count(), 3, "{list}");
    assert!(e.ok(&["view", "data-2"]).contains("Nightly job fails"));
    assert_eq!(e.ok(&["me"]), "Me Myself\tacc-me\n");
    assert!(e.ok(&["serverinfo"]).contains("Cloud"));
    assert_eq!(e.ok(&["boards"]), "1\tscrum\tDATA board\n");
    assert_eq!(
        e.ok(&["sprint", "list"]),
        "7\tactive\tSprint 7\n8\tfuture\tSprint 8\n"
    );
    assert_eq!(e.ok(&["releases"]), "1.1\tunreleased\t\n");
    assert_eq!(e.ok(&["releases", "--all"]).lines().count(), 2);
    assert_eq!(e.ok(&["project", "list"]), "DATA\tData platform\n");
    assert_eq!(
        e.ok(&["branch", "DATA-2"]),
        "fix/DATA-2-nightly-job-fails-on-empty-partitions\n"
    );
    assert!(e.ok(&["find", "retry", "--plain"]).contains("DATA-3"));
    assert!(e.fails(&["view", "DATA-99"]).contains("404"));
}

#[test]
fn bad_token_is_a_401_with_a_hint() {
    let e = Env::new();
    let mut c = e.cmd(&["list"]);
    c.env("RJIRA_API_TOKEN", "wrong");
    let out = output(c, None);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("401"));
}

#[test]
fn create_edit_and_view() {
    let e = Env::new();
    let out = e.stdin(
        &["create", "-t", "Bug", "-s", "Loader drops rows", "-d", "-"],
        "Seen on 2026-12-16.\n\nOnly in prod.",
    );
    let key = out.split('\t').next().unwrap().to_owned();
    assert_eq!(key, "DATA-4");
    assert!(out.trim_end().ends_with("/browse/DATA-4"), "{out}");
    let desc = e.fake.field(&key, "description");
    assert_eq!(desc["type"], "doc");
    assert_eq!(
        desc["content"].as_array().unwrap().len(),
        2,
        "blank line splits paragraphs"
    );

    assert!(
        e.fails(&["create", "-t", "Epicc", "-s", "x"])
            .contains("valid issue type")
    );

    e.ok(&[
        "edit",
        &key,
        "--summary",
        "Loader drops rows on retry",
        "--priority",
        "High",
        "--labels",
        "etl, nightly",
    ]);
    assert_eq!(e.fake.field(&key, "summary"), "Loader drops rows on retry");
    assert_eq!(e.fake.field(&key, "priority"), json!({"name": "High"}));
    assert_eq!(e.fake.field(&key, "labels"), json!(["etl", "nightly"]));
    e.ok(&["edit", &key, "--labels", ""]);
    assert_eq!(e.fake.field(&key, "labels"), json!([]));
    e.ok(&["edit", &key, "-d", "Rewritten."]);
    assert!(e.ok(&["view", &key]).contains("Rewritten."));
    assert!(
        e.fails(&["edit", &key, "--priority", "Urgent"])
            .contains("cannot be set")
    );
    assert!(e.ok(&["edit", &key]).contains("nothing to change"));
    // $EDITOR=false exits non-zero: nothing is saved.
    assert!(e.fails(&["edit", &key, "-e"]).contains("nothing saved"));
    assert!(e.ok(&["view", &key]).contains("Rewritten."));
}

#[test]
fn move_comment_assign() {
    let e = Env::new();
    assert_eq!(
        e.ok(&["move", "DATA-3", "in progress"]),
        "DATA-3: In Progress\n"
    );
    assert_eq!(e.fake.field("DATA-3", "status")["name"], "In Progress");
    assert!(e.fails(&["move", "DATA-3", "Shipped"]).contains("Shipped"));

    e.ok(&["comment", "DATA-3", "Deployed to staging"]);
    e.stdin(&["comment", "DATA-3", "-"], "from\nstdin");
    let c = e.fake.field("DATA-3", "comment");
    assert_eq!(c["total"], 2);
    assert!(e.ok(&["view", "DATA-3"]).contains("Deployed to staging"));

    assert_eq!(
        e.ok(&["assign", "DATA-3", "ada"]),
        "DATA-3 assigned to Ada Lovelace\n"
    );
    assert_eq!(e.fake.field("DATA-3", "assignee")["accountId"], "acc-ada");
    e.ok(&["assign", "DATA-3", "alan@example.com"]);
    assert_eq!(e.fake.field("DATA-3", "assignee")["accountId"], "acc-alan");
    e.ok(&["assign", "DATA-3", "me"]);
    assert_eq!(e.fake.field("DATA-3", "assignee")["accountId"], "acc-me");
    e.ok(&["assign", "DATA-3", "none"]);
    assert!(e.fake.field("DATA-3", "assignee").is_null());
    assert!(
        e.fails(&["assign", "DATA-3", "a"])
            .contains("several people")
    );
    assert!(
        e.fails(&["assign", "DATA-3", "grace"])
            .contains("no assignable user")
    );
}

#[test]
fn worklog_watch_link_unlink() {
    let e = Env::new();
    e.ok(&["worklog", "DATA-1", "1h", "30m", "reviewed", "PR"]);
    e.ok(&["log", "data-1", "2d"]);
    {
        let st = e.fake.state();
        assert_eq!(st.worklogs.len(), 2);
        assert_eq!(st.worklogs[0].time_spent, "1h 30m");
        assert_eq!(st.worklogs[0].comment.as_ref().unwrap()["type"], "doc");
        assert_eq!(st.worklogs[1].time_spent, "2d");
        assert!(st.worklogs[1].comment.is_none());
    }
    assert!(
        e.fails(&["worklog", "DATA-1", "soon"])
            .contains("start with a duration")
    );

    e.ok(&["watch", "DATA-1"]);
    assert_eq!(e.fake.state().watchers["DATA-1"], ["acc-me"]);
    assert!(e.ok(&["view", "DATA-1"]).contains("1 (you)"));
    e.ok(&["watch", "DATA-1", "--off"]);
    assert!(e.fake.state().watchers["DATA-1"].is_empty());

    e.ok(&["link", "DATA-1", "blocks", "DATA-2"]);
    e.ok(&["link", "DATA-3", "is blocked by", "DATA-1"]);
    {
        let st = e.fake.state();
        // "A blocks B": A is the outward issue.
        assert_eq!(
            (st.links[0].outward.as_str(), st.links[0].inward.as_str()),
            ("DATA-1", "DATA-2")
        );
        assert_eq!(
            (st.links[1].outward.as_str(), st.links[1].inward.as_str()),
            ("DATA-1", "DATA-3")
        );
    }
    let v = e.ok(&["view", "DATA-2"]);
    assert!(v.contains("is blocked by") && v.contains("DATA-1"), "{v}");
    assert!(
        e.fails(&["link", "DATA-1", "fixes", "DATA-2"])
            .contains("unknown link")
    );

    assert!(
        e.ok(&["unlink", "DATA-2", "DATA-1"])
            .contains("removed 1 link")
    );
    assert_eq!(e.fake.state().links.len(), 1);
    assert!(e.fails(&["unlink", "DATA-2", "DATA-1"]).contains("no link"));
}

#[test]
fn sprints_backlog_rank() {
    let e = Env::new();
    e.ok(&["sprint", "add", "7", "DATA-1", "data-2"]);
    assert_eq!(e.fake.state().sprint["DATA-2"], Some(7));
    assert!(
        e.fails(&["sprint", "add", "99", "DATA-1"])
            .contains("sprint not found")
    );
    e.ok(&["backlog", "DATA-2"]);
    assert_eq!(e.fake.state().sprint["DATA-2"], None);
    assert_eq!(e.fake.state().sprint["DATA-1"], Some(7));

    e.ok(&["rank", "DATA-3", "--before", "DATA-1"]);
    assert_eq!(e.fake.state().order, ["DATA-3", "DATA-1", "DATA-2"]);
    e.ok(&["rank", "DATA-3", "--after", "DATA-2"]);
    assert_eq!(e.fake.state().order, ["DATA-1", "DATA-2", "DATA-3"]);
    let first = e.ok(&["list", "--plain"]);
    assert!(first.starts_with("DATA-1"), "{first}");
}

#[test]
fn delete_needs_confirmation() {
    let e = Env::new();
    assert!(e.fails(&["delete", "DATA-3"]).contains("--yes"));
    assert!(e.fake.state().issues.contains_key("DATA-3"));
    e.ok(&["delete", "DATA-3", "--yes"]);
    assert!(!e.fake.state().issues.contains_key("DATA-3"));
    assert!(e.fails(&["delete", "DATA-3", "--yes"]).contains("404"));
}

#[test]
fn project_use_and_aliases() {
    let e = Env::new();
    let cfg = e.home.join("config.yml");
    let mut text = std::fs::read_to_string(&cfg).unwrap();
    text.push_str("aliases:\n  start: move $1 \"In Progress\"\n  bugs: list --jql 'issuetype = Bug' --plain\n");
    std::fs::write(&cfg, text).unwrap();
    assert_eq!(e.ok(&["start", "DATA-3"]), "DATA-3: In Progress\n");
    assert!(e.ok(&["bugs"]).contains("DATA-"));
    assert!(e.ok(&["alias"]).contains("start\tmove $1"));
    assert!(e.fails(&["start"]).contains("needs argument $1"));

    e.ok(&["project", "use", "DATA"]);
    assert!(
        std::fs::read_to_string(&cfg)
            .unwrap()
            .contains("current_project: data")
    );
}

#[test]
fn standup_sections() {
    let e = Env::new();
    let s = e.ok(&["standup", "--since", "2d", "--links"]);
    for h in ["**Yesterday**", "**Today**", "**Blockers**"] {
        assert!(s.contains(h), "{s}");
    }
    assert!(s.contains("/browse/DATA-1)"), "{s}");
    let log = e.fake.state().log.join("\n");
    assert!(log.contains("AFTER -2d"), "{log}");
    assert!(
        e.fails(&["standup", "--since", "yesterday"])
            .contains("--since")
    );
}
