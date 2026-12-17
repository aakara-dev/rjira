//! Serves the test fake Jira for trying rjira without a real site:
//!
//!   cargo run --example fake_jira -- 8089 > /tmp/fake.yml
//!   RJIRA_CONFIG_FILE=/tmp/fake.yml RJIRA_API_TOKEN=fake-token cargo run
//!
//! Prints a config for it on stdout, then logs every request to stderr.
//! State lives in memory and is lost on exit.

#[path = "../tests/fake_jira/mod.rs"]
mod fake_jira;

fn main() {
    let port = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let fake = fake_jira::FakeJira::start(port);
    print!("{}", fake.config());
    eprintln!("fake Jira at {} (token: {})", fake.url, fake_jira::TOKEN);
    let mut seen = 0;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let st = fake.state();
        for line in &st.log[seen..] {
            eprintln!("{line}");
        }
        seen = st.log.len();
    }
}
