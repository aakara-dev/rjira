mod auth;
mod backend;
mod config;
mod jira;
mod tui;

use std::io::{BufRead, IsTerminal, Read, Write};

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};

use config::Config;
use jira::{Client, Issue, adf, jql};

#[derive(Parser)]
#[command(name = "rjira", version, about = "Keyboard-driven Jira Cloud TUI and CLI", long_about = None)]
struct Cli {
    /// Saved project name or Jira project key (or set RJIRA_PROJECT)
    #[arg(short, long, global = true)]
    project: Option<String>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Set up server, login and project
    Init,
    /// Check config, token, connectivity, auth and project
    Doctor,
    /// List issues: a built-in list (mine, issues, sprint, backlog, recent,
    /// watching, reported, bugs, updated), a saved query, or --jql
    #[command(alias = "ls")]
    List {
        #[arg(default_value = "issues")]
        list: String,
        /// Raw JQL instead of a named list
        #[arg(long)]
        jql: Option<String>,
        /// Tab-separated output without headers, for scripts
        #[arg(long)]
        plain: bool,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Show an issue with its description and comments
    #[command(alias = "v")]
    View { key: String },
    /// Open an issue (or the project) in the browser
    #[command(alias = "o")]
    Open { key: Option<String> },
    /// Transition an issue, e.g. rjira move DATA-12 "In Progress"
    Move { key: String, status: String },
    /// Add a comment; use - to read it from stdin
    Comment { key: String, text: String },
    /// Open the terminal UI (the default with no command)
    Ui { key: Option<String> },
    /// Print shell completions: bash, zsh, fish, elvish or powershell
    Completions { shell: clap_complete::Shell },
    /// Print the version
    Version,
}

fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("rjira: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let sel = cli.project.as_deref();
    match cli.cmd {
        Some(Cmd::Init) => init(),
        Some(Cmd::Doctor) => {
            if doctor(sel) {
                Ok(())
            } else {
                std::process::exit(1)
            }
        }
        Some(Cmd::List {
            list,
            jql,
            plain,
            limit,
        }) => {
            let (cfg, client) = connect()?;
            let project = cfg.project_key(sel);
            let query = match (
                jql,
                jql::builtin(&list, &project),
                cfg.saved_queries.get(&list),
            ) {
                (Some(q), _, _) => q,
                (None, Some(spec), _) => spec.jql,
                (None, None, Some(saved)) => jql::expand(saved, &project),
                (None, None, None) => bail!(
                    "unknown list {list:?}; try one of: {}",
                    jql::BUILTIN.join(", ")
                ),
            };
            let issues = collect(&client, &query, limit)?;
            print_issues(&issues, plain);
            Ok(())
        }
        Some(Cmd::View { key }) => {
            let (cfg, client) = connect()?;
            let issue = client.issue(&key.to_uppercase())?;
            print_issue(&cfg, &issue);
            Ok(())
        }
        Some(Cmd::Open { key }) => {
            let (cfg, _) = load()?;
            let url = match key {
                Some(k) => cfg.browse_url(&k.to_uppercase()),
                None => format!(
                    "{}/browse/{}",
                    cfg.server.trim_end_matches('/'),
                    cfg.project_key(sel)
                ),
            };
            open::that(&url).with_context(|| format!("opening {url}"))?;
            println!("{url}");
            Ok(())
        }
        Some(Cmd::Move { key, status }) => {
            let (_, client) = connect()?;
            let key = key.to_uppercase();
            let t = client.move_to(&key, &status)?;
            println!("{key}: {}", t.to.map_or(t.name, |s| s.name));
            Ok(())
        }
        Some(Cmd::Comment { key, text }) => {
            let (_, client) = connect()?;
            let text = if text == "-" {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                s
            } else {
                text
            };
            if text.trim().is_empty() {
                bail!("empty comment");
            }
            client.add_comment(&key.to_uppercase(), &text)?;
            println!("commented on {}", key.to_uppercase());
            Ok(())
        }
        Some(Cmd::Completions { shell }) => {
            clap_complete::generate(shell, &mut Cli::command(), "rjira", &mut std::io::stdout());
            Ok(())
        }
        Some(Cmd::Version) => {
            println!("rjira {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(Cmd::Ui { key }) => ui(sel, key),
        None => {
            if !std::io::stdout().is_terminal() {
                Cli::command().print_help()?;
                return Ok(());
            }
            ui(sel, None)
        }
    }
}

fn ui(sel: Option<&str>, key: Option<String>) -> Result<()> {
    let (cfg, client) = connect()?;
    let project = cfg.project_key(sel);
    let app = tui::App::new(cfg, project, key);
    tui::run(app, std::sync::Arc::new(client))
}

fn load() -> Result<(Config, std::path::PathBuf)> {
    let path = config::read_path()?;
    if !path.exists() {
        bail!("no config at {}; run 'rjira init'", path.display());
    }
    Ok((Config::load(&path)?, path))
}

fn connect() -> Result<(Config, Client)> {
    let (cfg, _) = load()?;
    if !cfg.is_cloud() {
        bail!(
            "installation {:?} is not supported yet: rjira currently works with Jira Cloud only",
            cfg.installation
        );
    }
    let token = auth::find(&cfg).context("no API token: export RJIRA_API_TOKEN=... (create one at https://id.atlassian.com/manage-profile/security/api-tokens)")?;
    let client = Client::new(&cfg.server, &cfg.login, &token.value);
    Ok((cfg, client))
}

/// Follows page tokens until `limit` issues are collected.
fn collect(client: &Client, query: &str, limit: u32) -> Result<Vec<Issue>> {
    let mut out = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let page = client.search(query, token.as_deref(), (limit - out.len() as u32).min(100))?;
        let more = page.has_more();
        token = page.next_page_token.clone();
        out.extend(page.issues);
        if !more || out.len() as u32 >= limit {
            return Ok(out);
        }
    }
}

fn print_issues(issues: &[Issue], plain: bool) {
    if plain {
        for i in issues {
            println!(
                "{}\t{}\t{}\t{}\t{}",
                i.key,
                i.kind(),
                i.status(),
                i.assignee(),
                i.fields.summary
            );
        }
        return;
    }
    if issues.is_empty() {
        println!("no issues");
        return;
    }
    let w =
        |f: &dyn Fn(&Issue) -> usize, min: usize| issues.iter().map(f).max().unwrap_or(0).max(min);
    let (kw, sw, aw) = (
        w(&|i| i.key.len(), 3),
        w(&|i| i.status().chars().count(), 6).min(20),
        w(&|i| i.assignee().chars().count(), 8).min(20),
    );
    println!(
        "{:kw$}  {:sw$}  {:aw$}  SUMMARY",
        "KEY", "STATUS", "ASSIGNEE"
    );
    for i in issues {
        println!(
            "{:kw$}  {:sw$}  {:aw$}  {}",
            i.key,
            clip(i.status(), sw),
            clip(i.assignee(), aw),
            i.fields.summary
        );
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        s.chars().take(n.saturating_sub(1)).chain(['…']).collect()
    }
}

fn print_issue(cfg: &Config, i: &Issue) {
    let f = &i.fields;
    println!("{}  {}  [{}]", i.key, f.summary, i.status());
    println!("{}\n", cfg.browse_url(&i.key));
    let row = |k: &str, v: &str| println!("{k:<10} {}", if v.is_empty() { "-" } else { v });
    row("Type", i.kind());
    row("Priority", i.priority());
    row("Assignee", i.assignee());
    row(
        "Reporter",
        f.reporter.as_ref().map_or("", |u| u.display_name.as_str()),
    );
    row("Labels", &f.labels.join(", "));
    row("Updated", f.updated.as_deref().unwrap_or(""));
    if let Some(d) = &f.description {
        println!("\n{}", adf::to_lines(d).join("\n"));
    }
    if let Some(c) = &f.comment {
        println!("\n--- Comments ({}) ---", c.total);
        for cm in &c.comments {
            println!(
                "\n{} · {}",
                cm.author.as_ref().map_or("?", |u| u.display_name.as_str()),
                cm.created
            );
            println!("{}", adf::to_lines(&cm.body).join("\n"));
        }
    }
}

fn prompt(label: &str, default: &str) -> Result<String> {
    if default.is_empty() {
        print!("{label}: ")
    } else {
        print!("{label} [{default}]: ")
    }
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().lock().read_line(&mut s)?;
    let s = s.trim();
    Ok(if s.is_empty() {
        default.to_owned()
    } else {
        s.to_owned()
    })
}

fn init() -> Result<()> {
    let existing = config::read_path()
        .ok()
        .filter(|p| p.exists())
        .and_then(|p| Config::load(&p).ok())
        .unwrap_or_default();
    let mut cfg = existing.clone();
    cfg.server = prompt(
        "Jira site URL (https://<site>.atlassian.net)",
        &existing.server,
    )?
    .trim_end_matches('/')
    .to_owned();
    cfg.login = prompt("Atlassian account email", &existing.login)?;
    cfg.installation = "Cloud".into();
    let Some(token) = auth::find(&cfg) else {
        bail!(
            "no API token found. Create one at https://id.atlassian.com/manage-profile/security/api-tokens, then `export RJIRA_API_TOKEN=...` (in your shell profile) and rerun 'rjira init'"
        );
    };
    let client = Client::new(&cfg.server, &cfg.login, &token.value);
    let me = client.myself().context("signing in failed")?;
    println!(
        "signed in as {} (token from {})",
        me.display_name, token.source
    );
    let key = prompt("Default project key", &existing.project_key(None))?.to_uppercase();
    if !key.is_empty() {
        let name = key.to_lowercase();
        cfg.projects.entry(name.clone()).or_default().project.key = key;
        cfg.current_project = name;
    }
    let path = cfg.save()?;
    println!("saved {}", path.display());
    Ok(())
}

/// Runs the checks in dependency order, printing a fix for each failure.
fn doctor(sel: Option<&str>) -> bool {
    let ok = |name: &str, detail: &str| println!("  ok    {name:<10} {detail}");
    let fail = |name: &str, detail: &str, fix: &str| {
        println!("  FAIL  {name:<10} {detail}");
        println!("        {:<10} fix: {fix}", "");
        false
    };
    let Ok(path) = config::read_path() else {
        return fail("config", "cannot resolve the config path", "set HOME");
    };
    if !path.exists() {
        return fail(
            "config",
            &format!("not found at {}", path.display()),
            "run 'rjira init'",
        );
    }
    let cfg = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            return fail(
                "config",
                &format!("{e:#}"),
                "fix the YAML or rerun 'rjira init'",
            );
        }
    };
    ok("config", &path.display().to_string());
    if cfg.server.is_empty() {
        return fail("server", "no server in config", "rerun 'rjira init'");
    }
    ok("server", &cfg.server);
    if !cfg.is_cloud() {
        return fail(
            "cloud",
            &format!("installation is {:?}", cfg.installation),
            "rjira supports Jira Cloud only for now",
        );
    }
    let Some(token) = auth::find(&cfg) else {
        return fail(
            "token",
            "no API token found",
            "export RJIRA_API_TOKEN=..., add it to ~/.netrc, or store it in the OS keyring (service rjira)",
        );
    };
    ok("token", &format!("from {}", token.source));
    let client = Client::new(&cfg.server, &cfg.login, &token.value);
    match client.server_info() {
        Ok(info) => ok(
            "reachable",
            &format!("Jira {} ({})", info.version, info.deployment_type),
        ),
        Err(e) => {
            return fail(
                "reachable",
                &format!("{e:#}"),
                "check the URL, VPN or proxy",
            );
        }
    }
    match client.myself() {
        Ok(me) => ok("auth", &format!("signed in as {}", me.display_name)),
        Err(e) => {
            return fail(
                "auth",
                &format!("{e:#}"),
                "login must be your Atlassian email; create a new API token if it expired",
            );
        }
    }
    let key = cfg.project_key(sel);
    if key.is_empty() {
        return fail(
            "project",
            "no project selected",
            "rerun 'rjira init' or pass -p KEY",
        );
    }
    match client.search(&format!("project = {}", jql::quote(&key)), None, 1) {
        Ok(_) => ok("project", &key),
        Err(e) => {
            return fail(
                "project",
                &format!("{key}: {e:#}"),
                "check the key and that you can browse it",
            );
        }
    }
    true
}
