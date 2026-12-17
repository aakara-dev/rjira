mod auth;
mod backend;
mod commands;
mod config;
mod jira;
mod tui;

use std::io::{BufRead, IsTerminal, Read, Write};

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};

use config::Config;
use jira::{Client, Issue, adf, jql};

#[derive(Parser)]
#[command(name = "rjira", version, about = "Keyboard-driven Jira TUI and CLI (Cloud and Data Center)", long_about = None)]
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
    /// Create an issue and print its key
    #[command(alias = "new")]
    Create {
        /// Issue type, e.g. Task, Bug, Story
        #[arg(short = 't', long = "type", default_value = "Task")]
        kind: String,
        #[arg(short, long)]
        summary: String,
        /// Description text, or - for stdin
        #[arg(short, long)]
        description: Option<String>,
        /// Parent issue (epic or, for sub-tasks, the parent)
        #[arg(long)]
        parent: Option<String>,
    },
    /// Change fields; -e edits the description in $EDITOR
    Edit {
        key: String,
        #[arg(short, long)]
        summary: Option<String>,
        #[arg(long)]
        priority: Option<String>,
        /// Replace labels, space or comma separated ("" clears)
        #[arg(long)]
        labels: Option<String>,
        /// New description text, or - for stdin
        #[arg(short, long)]
        description: Option<String>,
        #[arg(short, long, conflicts_with = "description")]
        editor: bool,
    },
    /// Assign to a person (name or email), "me" or "none"
    Assign { key: String, who: String },
    /// Delete an issue (asks you to type the key unless --yes)
    Delete {
        key: String,
        #[arg(long)]
        yes: bool,
    },
    /// Link issues, e.g. rjira link DATA-1 blocks DATA-2
    Link {
        key: String,
        verb: String,
        other: String,
    },
    /// Remove links between two issues
    Unlink { key: String, other: String },
    /// Watch an issue (--off to stop)
    Watch {
        key: String,
        #[arg(long)]
        off: bool,
    },
    /// Log work, e.g. rjira worklog DATA-1 1h 30m reviewed PR
    #[command(alias = "log")]
    Worklog {
        key: String,
        #[arg(required = true, num_args = 1.., trailing_var_arg = true)]
        text: Vec<String>,
    },
    /// Print the git branch name for an issue (feat/KEY-slug, fix/ for bugs)
    Branch { key: String },
    /// Sprints of the project's board
    #[command(subcommand)]
    Sprint(SprintCmd),
    /// Move issues to the backlog
    Backlog {
        #[arg(required = true)]
        keys: Vec<String>,
    },
    /// Rank an issue before or after another
    Rank {
        key: String,
        #[arg(long, conflicts_with = "after", required_unless_present = "after")]
        before: Option<String>,
        #[arg(long)]
        after: Option<String>,
    },
    /// Agile boards of the project (ids for `board:` in the config)
    Boards,
    /// Jira projects you can see; `project use` sets the default
    #[command(subcommand)]
    Project(ProjectCmd),
    /// Fix versions of the project (unreleased unless --all)
    Releases {
        #[arg(long)]
        all: bool,
    },
    /// Yesterday, today and blockers, as markdown
    #[command(alias = "st")]
    Standup {
        /// How far back "yesterday" goes, e.g. 1d or 12h (default: last working day)
        #[arg(long)]
        since: Option<String>,
        /// Copy the summary to the clipboard
        #[arg(short = 'y', long)]
        copy: bool,
        /// Render keys as markdown links
        #[arg(long)]
        links: bool,
    },
    /// Search like ctrl+k: text, #12, >JQL, @name, *saved
    Find {
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        /// Print the JQL instead of searching
        #[arg(long)]
        jql: bool,
        #[arg(long)]
        plain: bool,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Show who you are logged in as
    Me,
    /// Show Jira server details
    Serverinfo,
    /// List aliases from the config
    Alias,
    /// Open the terminal UI (the default with no command)
    Ui { key: Option<String> },
    /// Print shell completions: bash, zsh, fish, elvish or powershell
    Completions { shell: clap_complete::Shell },
    /// Print the version
    Version,
}

#[derive(Subcommand)]
enum SprintCmd {
    /// Active and future sprints
    List {
        /// Board id (default: the project's board from the config)
        #[arg(long)]
        board: Option<u64>,
        #[arg(long, default_value = "active,future")]
        state: String,
    },
    /// Move issues into a sprint
    Add {
        sprint: u64,
        #[arg(required = true)]
        keys: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ProjectCmd {
    /// Your projects (my_projects in the config); --all lists every
    /// project you can see on the site
    List {
        #[arg(long)]
        all: bool,
    },
    /// Make a saved project name or key the default
    Use { project: String },
}

fn main() {
    if let Err(e) = run(parse()) {
        eprintln!("rjira: {e:#}");
        std::process::exit(1);
    }
}

/// Parses argv, expanding a config alias in the command position first.
fn parse() -> Cli {
    let args: Vec<String> = std::env::args().collect();
    if let Some(name) = args.get(1).filter(|a| !a.starts_with('-'))
        && Cli::command().find_subcommand(name).is_none()
        && let Ok(path) = config::read_path()
        && let Ok(cfg) = Config::load(&path)
        && let Some(exp) = cfg.aliases.get(name)
    {
        match commands::expand_alias(exp, &args[2..]) {
            Ok(rest) => return Cli::parse_from(std::iter::once(args[0].clone()).chain(rest)),
            Err(e) => {
                eprintln!("rjira: alias {name}: {e:#}");
                std::process::exit(2);
            }
        }
    }
    Cli::parse()
}

fn upper(keys: &[String]) -> Vec<String> {
    keys.iter().map(|k| k.to_uppercase()).collect()
}

fn board_for(cfg: &Config, project: &str) -> Result<u64> {
    cfg.board_id(project).with_context(|| {
        format!("no board for {project}: run 'rjira boards' and add `board: {{id: N}}` under the project in the config")
    })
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
        Some(Cmd::Create {
            kind,
            summary,
            description,
            parent,
        }) => {
            let (cfg, client) = connect()?;
            let project = cfg.project_key(sel);
            if project.is_empty() {
                bail!("no project: pass -p KEY or run 'rjira project use KEY'");
            }
            let desc = description
                .as_deref()
                .map(commands::text_arg)
                .transpose()?
                .unwrap_or_default();
            let parent = parent.map(|p| p.to_uppercase());
            let key = client.create(&project, &kind, &summary, &desc, parent.as_deref())?;
            println!("{key}\t{}", cfg.browse_url(&key));
            Ok(())
        }
        Some(Cmd::Edit {
            key,
            summary,
            priority,
            labels,
            description,
            editor,
        }) => {
            let (_, client) = connect()?;
            let key = key.to_uppercase();
            let description = if editor {
                let issue = client.issue(&key)?;
                let old = issue
                    .fields
                    .description
                    .as_ref()
                    .map(|d| adf::to_lines(d).join("\n"))
                    .unwrap_or_default();
                let new = tui::run_editor(&old)?;
                (new.trim() != old.trim()).then(|| new.trim_end().to_owned())
            } else {
                description.as_deref().map(commands::text_arg).transpose()?
            };
            let args = commands::EditArgs {
                summary,
                priority,
                labels,
                description,
            };
            let fields = commands::edit_fields(&args, &client);
            if fields.as_object().is_none_or(|o| o.is_empty()) {
                println!("{key}: nothing to change");
                return Ok(());
            }
            let names: Vec<String> = fields
                .as_object()
                .into_iter()
                .flat_map(|o| o.keys().cloned())
                .collect();
            client.edit(&key, fields)?;
            println!("{key}: updated {}", names.join(", "));
            Ok(())
        }
        Some(Cmd::Assign { key, who }) => {
            let (_, client) = connect()?;
            let key = key.to_uppercase();
            let (id, name) = commands::resolve_assignee(&client, &key, &who)?;
            client.assign(&key, id.as_deref())?;
            println!("{key} assigned to {name}");
            Ok(())
        }
        Some(Cmd::Delete { key, yes }) => {
            let (_, client) = connect()?;
            let key = key.to_uppercase();
            commands::confirm_delete(&key, yes)?;
            client.delete(&key)?;
            println!("deleted {key}");
            Ok(())
        }
        Some(Cmd::Link { key, verb, other }) => {
            let (_, client) = connect()?;
            let (key, other) = (key.to_uppercase(), other.to_uppercase());
            let (name, key_is_outward) = commands::resolve_link(&client, &verb)?;
            // Jira reads a link as "<outwardIssue> <outward> <inwardIssue>".
            if key_is_outward {
                client.link(&other, &key, &name)?;
            } else {
                client.link(&key, &other, &name)?;
            }
            println!("{key} {verb} {other}");
            Ok(())
        }
        Some(Cmd::Unlink { key, other }) => {
            let (_, client) = connect()?;
            let (key, other) = (key.to_uppercase(), other.to_uppercase());
            let n = commands::unlink(&client, &key, &other)?;
            println!("removed {n} link(s) between {key} and {other}");
            Ok(())
        }
        Some(Cmd::Watch { key, off }) => {
            let (_, client) = connect()?;
            let key = key.to_uppercase();
            let me = client.myself()?;
            client.watch(&key, &me.account_id, !off)?;
            println!(
                "{} {key}",
                if off { "stopped watching" } else { "watching" }
            );
            Ok(())
        }
        Some(Cmd::Worklog { key, text }) => {
            let (_, client) = connect()?;
            let key = key.to_uppercase();
            let (spent, comment) =
                tui::parse_worklog(&text.join(" ")).map_err(anyhow::Error::msg)?;
            client.worklog(&key, &spent, &comment)?;
            println!("logged {spent} on {key}");
            Ok(())
        }
        Some(Cmd::Branch { key }) => {
            let (_, client) = connect()?;
            let issue = client.issue(&key.to_uppercase())?;
            println!(
                "{}",
                tui::branch_name(&issue.key, &issue.fields.summary, issue.kind())
            );
            Ok(())
        }
        Some(Cmd::Sprint(SprintCmd::List { board, state })) => {
            let (cfg, client) = connect()?;
            let board = match board {
                Some(b) => b,
                None => board_for(&cfg, &cfg.project_key(sel))?,
            };
            for s in client.sprints(board, &state)? {
                println!("{}\t{}\t{}", s.id, s.state, s.name);
            }
            Ok(())
        }
        Some(Cmd::Sprint(SprintCmd::Add { sprint, keys })) => {
            let (_, client) = connect()?;
            let keys = upper(&keys);
            client.move_to_sprint(sprint, &keys)?;
            println!("moved {} to sprint {sprint}", keys.join(", "));
            Ok(())
        }
        Some(Cmd::Backlog { keys }) => {
            let (_, client) = connect()?;
            let keys = upper(&keys);
            client.move_to_backlog(&keys)?;
            println!("moved {} to the backlog", keys.join(", "));
            Ok(())
        }
        Some(Cmd::Rank { key, before, after }) => {
            let (_, client) = connect()?;
            let key = key.to_uppercase();
            let (b, a) = (
                before.map(|s| s.to_uppercase()),
                after.map(|s| s.to_uppercase()),
            );
            client.rank(std::slice::from_ref(&key), b.as_deref(), a.as_deref())?;
            println!("ranked {key}");
            Ok(())
        }
        Some(Cmd::Boards) => {
            let (cfg, client) = connect()?;
            for b in client.boards(&cfg.project_key(sel))? {
                println!("{}\t{}\t{}", b.id, b.kind, b.name);
            }
            Ok(())
        }
        Some(Cmd::Project(ProjectCmd::List { all })) => {
            let (cfg, client) = connect()?;
            let scope = cfg.scope();
            if !all && !scope.is_empty() {
                for k in scope {
                    println!("{k}");
                }
                return Ok(());
            }
            for p in client.projects()? {
                println!("{}\t{}", p.key, p.name);
            }
            Ok(())
        }
        Some(Cmd::Project(ProjectCmd::Use { project })) => {
            let (mut cfg, _) = load()?;
            let key = cfg.resolve_project(&project);
            let name = cfg
                .projects
                .iter()
                .find(|(n, p)| n.as_str() == project || p.project.key.eq_ignore_ascii_case(&key))
                .map(|(n, _)| n.clone());
            match name {
                Some(n) => cfg.current_project = n,
                None => {
                    cfg.current_project = String::new();
                    cfg.project.key = key.to_uppercase();
                }
            }
            let path = cfg.save()?;
            println!(
                "default project {} (saved to {})",
                cfg.project_key(None),
                path.display()
            );
            Ok(())
        }
        Some(Cmd::Releases { all }) => {
            let (cfg, client) = connect()?;
            for v in client.versions(&cfg.project_key(sel))? {
                if !all && (v.released || v.archived) {
                    continue;
                }
                let state = if v.released {
                    "released"
                } else if v.archived {
                    "archived"
                } else {
                    "unreleased"
                };
                println!(
                    "{}\t{state}\t{}",
                    v.name,
                    v.release_date.unwrap_or_default()
                );
            }
            Ok(())
        }
        Some(Cmd::Standup { since, copy, links }) => {
            let (cfg, client) = connect()?;
            let out = commands::standup(&client, &cfg, since.as_deref(), links)?;
            print!("{out}");
            if copy {
                tui::copy(&out);
                eprintln!("copied to the clipboard");
            }
            Ok(())
        }
        Some(Cmd::Find {
            query,
            jql: print_jql,
            plain,
            limit,
        }) => {
            let (cfg, client) = connect()?;
            let project = cfg.project_key(sel);
            let query = match commands::find_query(&cfg, &project, &query.join(" "))? {
                commands::Find::Jql(q) => q,
                commands::Find::Key(k) => {
                    print_issue(&cfg, &client.issue(&k)?);
                    return Ok(());
                }
                commands::Find::User(name) => {
                    let users = client.find_users(&name)?;
                    match users.as_slice() {
                        [u] => jql::user_list(&u.account_id, &u.display_name).jql,
                        [] => bail!("no user matches {name:?}"),
                        _ => bail!(
                            "{name:?} matches several people: {}",
                            users
                                .iter()
                                .map(|u| u.display_name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    }
                }
            };
            if print_jql {
                println!("{query}");
                return Ok(());
            }
            print_issues(&collect(&client, &query, limit)?, plain);
            Ok(())
        }
        Some(Cmd::Me) => {
            let (_, client) = connect()?;
            let me = client.myself()?;
            println!("{}\t{}", me.display_name, me.account_id);
            Ok(())
        }
        Some(Cmd::Serverinfo) => {
            let (_, client) = connect()?;
            let s = client.server_info()?;
            println!("deployment\t{}\nversion\t{}", s.deployment_type, s.version);
            Ok(())
        }
        Some(Cmd::Alias) => {
            let (cfg, _) = load()?;
            if cfg.aliases.is_empty() {
                println!(
                    "no aliases; add them under `aliases:` in the config, e.g. start: 'move $1 \"In Progress\"'"
                );
            }
            for (k, v) in &cfg.aliases {
                println!("{k}\t{v}");
            }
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
    let mut app = tui::App::new(cfg, project, key);
    app.persist = true;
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
    let token = auth::find(&cfg).with_context(|| no_token_hint(&cfg))?;
    let client = client_for(&cfg, &token.value).with_scope(cfg.scope());
    Ok((cfg, client))
}

fn client_for(cfg: &Config, token: &str) -> Client {
    if cfg.is_cloud() {
        Client::new(&cfg.server, &cfg.login, token)
    } else {
        Client::data_center(&cfg.server, &cfg.login, token, cfg.uses_bearer())
    }
}

fn no_token_hint(cfg: &Config) -> String {
    if cfg.is_cloud() {
        "no API token: export RJIRA_API_TOKEN=... (create one at https://id.atlassian.com/manage-profile/security/api-tokens)".into()
    } else if cfg.uses_bearer() {
        "no token: export RJIRA_API_TOKEN=<personal access token> (create one in Jira under your avatar > Profile > Personal Access Tokens)".into()
    } else {
        "no password: export RJIRA_API_TOKEN=<your Jira password>, or set auth_type: bearer and use a personal access token".into()
    }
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
    if let Some(w) = &f.watches {
        let you = if w.is_watching { " (you)" } else { "" };
        row("Watchers", &format!("{}{you}", w.watch_count));
    }
    if let Some(d) = &f.description {
        println!("\n{}", adf::to_lines(d).join("\n"));
    }
    let brief = |rel: &str, o: &Issue| {
        println!(
            "  {rel:<16} {}  {}  [{}]",
            o.key,
            o.fields.summary,
            o.status()
        )
    };
    if !f.issue_links.is_empty() {
        println!("\n--- Links ---");
        for l in &f.issue_links {
            if let Some(o) = &l.outward_issue {
                brief(&l.kind.outward, o);
            }
            if let Some(o) = &l.inward_issue {
                brief(&l.kind.inward, o);
            }
        }
    }
    if !f.subtasks.is_empty() {
        println!("\n--- Sub-tasks ---");
        for st in &f.subtasks {
            brief("sub-task", st);
        }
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
        "Jira URL (https://<site>.atlassian.net or your Data Center URL)",
        &existing.server,
    )?
    .trim_end_matches('/')
    .to_owned();
    let default_kind = if cfg.server.contains(".atlassian.net") || existing.is_cloud() {
        "cloud"
    } else {
        "datacenter"
    };
    let kind = prompt("Installation (cloud / datacenter)", default_kind)?.to_lowercase();
    if kind.starts_with('c') {
        cfg.installation = "Cloud".into();
        cfg.auth_type = "basic".into();
        cfg.login = prompt("Atlassian account email", &existing.login)?;
    } else {
        // "Local" is what jira-cli and jt write for Data Center / Server.
        cfg.installation = "Local".into();
        let default_auth = if existing.auth_type.is_empty() {
            "bearer"
        } else {
            &existing.auth_type
        };
        cfg.auth_type = prompt(
            "Auth (bearer = personal access token, basic = username + password)",
            default_auth,
        )?
        .to_lowercase();
        cfg.login = prompt("Jira username", &existing.login)?;
    }
    let Some(token) = auth::find(&cfg) else {
        bail!(
            "{}; put it in your shell profile and rerun 'rjira init'",
            no_token_hint(&cfg)
        );
    };
    let client = client_for(&cfg, &token.value);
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
    if cfg.is_cloud() {
        ok("install", "Cloud");
    } else {
        let auth = if cfg.uses_bearer() {
            "personal access token"
        } else {
            "basic"
        };
        ok("install", &format!("Data Center / Server ({auth} auth)"));
    }
    let Some(token) = auth::find(&cfg) else {
        return fail(
            "token",
            "no token found",
            &format!(
                "{}; or add it to ~/.netrc, or store it in the OS keyring (service rjira)",
                no_token_hint(&cfg)
            ),
        );
    };
    ok("token", &format!("from {}", token.source));
    let client = client_for(&cfg, &token.value);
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
                if cfg.is_cloud() {
                    "login must be your Atlassian email; create a new API token if it expired"
                } else if cfg.uses_bearer() {
                    "create a new personal access token if it expired or was revoked"
                } else {
                    "check the username and password, or switch to auth_type: bearer"
                },
            );
        }
    }
    let scope = cfg.scope();
    if scope.is_empty() {
        ok("scope", "all projects (set my_projects to limit searches)");
    } else {
        ok("scope", &scope.join(", "));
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
