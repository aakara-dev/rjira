//! Terminal UI. The App is pure state: key presses queue `Job`s (network) and
//! `Effect`s (browser, clipboard, $EDITOR); the runner executes them and feeds
//! results back as `Msg`s. Tests drive the same App synchronously against a
//! fake.

mod app;
mod render;
pub mod theme;
mod time;

#[cfg(test)]
mod tests;

use std::io::Write;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind,
};
use ratatui::crossterm::execute;
use serde_json::Value;

pub use app::{App, branch_name, parse_worklog};
pub use time::now as now_unix;

use crate::backend::Backend;
use crate::jira::{
    BoardConfig, Issue, IssueTypeInfo, LinkType, Project, SearchPage, Sprint, Transition, User, adf,
};

/// Work that talks to Jira. `run` is called on a worker thread.
#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    Search {
        list: u64,
        jql: String,
        token: Option<String>,
    },
    Issue {
        key: String,
    },
    Myself,
    Transitions {
        key: String,
    },
    /// Applies the transition `id` to the first key and the transition with
    /// the same name to the others (bulk moves).
    Transition {
        keys: Vec<String>,
        id: String,
        name: String,
    },
    Comment {
        key: String,
        text: String,
    },
    Assign {
        keys: Vec<String>,
        account: Option<String>,
        label: String,
    },
    AssignableUsers {
        seq: u64,
        project: String,
        query: String,
    },
    FindUsers {
        seq: u64,
        query: String,
    },
    QuickSearch {
        seq: u64,
        jql: String,
    },
    Edit {
        key: String,
        fields: Value,
        what: String,
    },
    SetDescription {
        key: String,
        text: String,
    },
    /// Loads the description so $EDITOR can start from it.
    DescriptionForEdit {
        key: String,
    },
    IssueTypes {
        project: String,
    },
    Create {
        project: String,
        kind: String,
        summary: String,
        description: String,
    },
    Worklog {
        key: String,
        spent: String,
        comment: String,
    },
    Watch {
        keys: Vec<String>,
        account: String,
        watch: bool,
    },
    LinkTypes,
    Link {
        inward: String,
        outward: String,
        type_name: String,
        label: String,
    },
    Delete {
        key: String,
    },
    Sprints {
        board: u64,
    },
    MoveToSprint {
        keys: Vec<String>,
        sprint: u64,
        name: String,
    },
    MoveToBacklog {
        keys: Vec<String>,
    },
    Rank {
        keys: Vec<String>,
        before: Option<String>,
        after: Option<String>,
    },
    Projects,
    /// Loads a board: its columns, then the active sprint's issues (scrum)
    /// or open work (other board types).
    Board {
        seq: u64,
        board: u64,
        sprint: usize,
    },
    /// Moves a card into a column by the first transition into one of its statuses.
    MoveCard {
        key: String,
        statuses: Vec<String>,
        column: String,
    },
    HomeSection {
        seq: u64,
        idx: usize,
        jql: String,
        limit: u32,
    },
    EpicProgress {
        list: u64,
        keys: Vec<String>,
    },
    PollWatched {
        jql: String,
    },
}

/// What a board load returns.
#[derive(Debug, Clone, Default)]
pub struct BoardData {
    pub cfg: BoardConfig,
    pub sprints: Vec<Sprint>,
    pub sprint: usize,
    pub issues: Vec<Issue>,
}

/// Kanban (and team-managed) boards have no sprints: show open work and
/// anything resolved in the last two weeks, as jt does.
pub const KANBAN_JQL: &str = "resolution = Unresolved OR resolutiondate >= -14d";

#[derive(Debug)]
pub enum Msg {
    Searched {
        list: u64,
        append: bool,
        page: Result<SearchPage, String>,
    },
    Issue {
        key: String,
        issue: Result<Box<Issue>, String>,
    },
    Myself(Result<User, String>),
    Transitions {
        key: String,
        list: Result<Vec<Transition>, String>,
    },
    Users {
        seq: u64,
        users: Result<Vec<User>, String>,
    },
    QuickSearch {
        seq: u64,
        issues: Result<Vec<Issue>, String>,
    },
    EditText {
        key: String,
        text: Result<String, String>,
    },
    IssueTypes(Result<Vec<IssueTypeInfo>, String>),
    Created(Result<String, String>),
    LinkTypes(Result<Vec<LinkType>, String>),
    Sprints(Result<Vec<Sprint>, String>),
    /// A write finished; lists and the open issue are refreshed.
    Done(Result<String, String>),
    /// An issue is gone; views showing it are closed.
    Deleted(Result<String, String>),
    Projects(Result<Vec<Project>, String>),
    Board {
        seq: u64,
        data: Result<BoardData, String>,
    },
    /// A board card move failed; the board reloads to undo it on screen.
    MoveFailed(String),
    HomeSection {
        seq: u64,
        idx: usize,
        page: Result<SearchPage, String>,
    },
    EpicProgress {
        list: u64,
        progress: Vec<(String, (u32, u32))>,
    },
    Watched(Result<Vec<Issue>, String>),
}

/// What text from $EDITOR is for.
#[derive(Debug, Clone, PartialEq)]
pub enum EditFor {
    Description { key: String },
    Comment { key: String },
    CreateDescription,
}

/// Side effects outside Jira, run by the runner (and inspected by tests).
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Open(String),
    Copy(String),
    Editor { purpose: EditFor, text: String },
    Bell,
}

fn each(keys: &[String], mut f: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let mut failed = Vec::new();
    for k in keys {
        if let Err(e) = f(k) {
            failed.push(format!("{k}: {e:#}"));
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        bail!(failed.join("; "))
    }
}

fn label(keys: &[String]) -> String {
    match keys {
        [one] => one.clone(),
        _ => format!("{} issues", keys.len()),
    }
}

impl Job {
    pub fn run(self, b: &dyn Backend) -> Msg {
        let e = |e: anyhow::Error| format!("{e:#}");
        let done = |r: Result<()>, ok: String| Msg::Done(r.map(|_| ok).map_err(e));
        match self {
            Job::Search { list, jql, token } => {
                let append = token.is_some();
                let page = b.search(&jql, token.as_deref(), 50).map_err(e);
                Msg::Searched { list, append, page }
            }
            Job::Issue { key } => Msg::Issue {
                issue: b.issue(&key).map(Box::new).map_err(e),
                key,
            },
            Job::Myself => Msg::Myself(b.myself().map_err(e)),
            Job::Transitions { key } => Msg::Transitions {
                list: b.transitions(&key).map_err(e),
                key,
            },
            Job::Transition { keys, id, name } => {
                let r = each(&keys, |k| {
                    if k == keys[0] {
                        return b.transition(k, &id);
                    }
                    let ts = b.transitions(k)?;
                    match ts.iter().find(|t| t.name == name) {
                        Some(t) => b.transition(k, &t.id),
                        None => bail!("no {name:?} transition"),
                    }
                });
                done(r, format!("{} → {name}", label(&keys)))
            }
            Job::Comment { key, text } => {
                done(b.comment(&key, &text), format!("commented on {key}"))
            }
            Job::Assign {
                keys,
                account,
                label: who,
            } => done(
                each(&keys, |k| b.assign(k, account.as_deref())),
                format!("{} assigned to {who}", label(&keys)),
            ),
            Job::AssignableUsers {
                seq,
                project,
                query,
            } => Msg::Users {
                seq,
                users: b.assignable_users(&project, &query).map_err(e),
            },
            Job::FindUsers { seq, query } => Msg::Users {
                seq,
                users: b.find_users(&query).map_err(e),
            },
            Job::QuickSearch { seq, jql } => Msg::QuickSearch {
                seq,
                issues: b.search(&jql, None, 20).map(|p| p.issues).map_err(e),
            },
            Job::Edit { key, fields, what } => {
                done(b.edit(&key, fields), format!("{key}: {what} updated"))
            }
            Job::SetDescription { key, text } => done(
                b.set_description(&key, &text),
                format!("{key}: description updated"),
            ),
            Job::DescriptionForEdit { key } => {
                let text = b.issue(&key).map(|i| {
                    i.fields
                        .description
                        .as_ref()
                        .map(|d| adf::to_lines(d).join("\n"))
                        .unwrap_or_default()
                });
                Msg::EditText {
                    key,
                    text: text.map_err(e),
                }
            }
            Job::IssueTypes { project } => Msg::IssueTypes(b.issue_types(&project).map_err(e)),
            Job::Create {
                project,
                kind,
                summary,
                description,
            } => Msg::Created(b.create(&project, &kind, &summary, &description).map_err(e)),
            Job::Worklog {
                key,
                spent,
                comment,
            } => done(
                b.worklog(&key, &spent, &comment),
                format!("logged {spent} on {key}"),
            ),
            Job::Watch {
                keys,
                account,
                watch,
            } => done(
                each(&keys, |k| b.watch(k, &account, watch)),
                format!(
                    "{} {}",
                    if watch {
                        "watching"
                    } else {
                        "stopped watching"
                    },
                    label(&keys)
                ),
            ),
            Job::LinkTypes => Msg::LinkTypes(b.link_types().map_err(e)),
            Job::Link {
                inward,
                outward,
                type_name,
                label,
            } => done(b.link(&inward, &outward, &type_name), label),
            Job::Delete { key } => Msg::Deleted(b.delete(&key).map(|_| key).map_err(e)),
            Job::Sprints { board } => Msg::Sprints(b.sprints(board, "active,future").map_err(e)),
            Job::MoveToSprint { keys, sprint, name } => done(
                b.move_to_sprint(sprint, &keys),
                format!("{} → {name}", label(&keys)),
            ),
            Job::MoveToBacklog { keys } => done(
                b.move_to_backlog(&keys),
                format!("{} → backlog", label(&keys)),
            ),
            Job::Projects => Msg::Projects(b.projects().map_err(e)),
            Job::Board { seq, board, sprint } => {
                let load = || -> Result<BoardData> {
                    let cfg = b.board_config(board)?;
                    if cfg.kind.eq_ignore_ascii_case("scrum") {
                        let sprints = b.sprints(board, "active")?;
                        if sprints.is_empty() {
                            bail!("no active sprint on {}", cfg.name);
                        }
                        let sprint = sprint.min(sprints.len() - 1);
                        let issues = b.sprint_issues(sprints[sprint].id)?;
                        Ok(BoardData {
                            cfg,
                            sprints,
                            sprint,
                            issues,
                        })
                    } else {
                        let issues = b.board_issues(board, KANBAN_JQL)?;
                        Ok(BoardData {
                            cfg,
                            issues,
                            ..Default::default()
                        })
                    }
                };
                Msg::Board {
                    seq,
                    data: load().map_err(e),
                }
            }
            Job::MoveCard {
                key,
                statuses,
                column,
            } => {
                let mv = || -> Result<()> {
                    let ts = b.transitions(&key)?;
                    let t = ts
                        .iter()
                        .find(|t| t.to.as_ref().is_some_and(|s| statuses.contains(&s.id)))
                        .with_context(|| format!("{key} has no transition into {column:?}"))?;
                    b.transition(&key, &t.id)
                };
                match mv() {
                    Ok(()) => Msg::Done(Ok(format!("{key} → {column}"))),
                    Err(err) => Msg::MoveFailed(format!("{err:#}")),
                }
            }
            Job::HomeSection {
                seq,
                idx,
                jql,
                limit,
            } => Msg::HomeSection {
                seq,
                idx,
                page: b.search(&jql, None, limit).map_err(e),
            },
            Job::EpicProgress { list, keys } => Msg::EpicProgress {
                list,
                // A failed count just leaves that epic without a bar.
                progress: keys
                    .into_iter()
                    .filter_map(|k| b.epic_progress(&k).ok().map(|p| (k, p)))
                    .collect(),
            },
            Job::PollWatched { jql } => {
                Msg::Watched(b.search(&jql, None, 20).map(|p| p.issues).map_err(e))
            }
            Job::Rank {
                keys,
                before,
                after,
            } => done(
                b.rank(&keys, before.as_deref(), after.as_deref()),
                format!("ranked {}", label(&keys)),
            ),
        }
    }
}

pub fn copy(text: &str) {
    let native = arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_owned()));
    if native.is_err() {
        // No clipboard (SSH, headless Linux): OSC 52 asks the terminal to copy.
        let mut out = std::io::stdout();
        let _ = write!(
            out,
            "\x1b]52;c;{}\x07",
            crate::jira::client::base64(text.as_bytes())
        );
        let _ = out.flush();
    }
}

/// Runs $VISUAL/$EDITOR (default vi) on `text` and returns the result.
pub fn run_editor(text: &str) -> Result<String> {
    let editor = std::env::var("VISUAL")
        .ok()
        .or_else(|| std::env::var("EDITOR").ok())
        .filter(|e| !e.trim().is_empty())
        .unwrap_or_else(|| "vi".into());
    let path = std::env::temp_dir().join(format!("rjira-{}.md", std::process::id()));
    std::fs::write(&path, text)?;
    // Through sh so EDITOR may carry arguments, e.g. "code --wait".
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(&path)
        .status()
        .with_context(|| format!("running {editor}"));
    let out = std::fs::read_to_string(&path);
    let _ = std::fs::remove_file(&path);
    if !status?.success() {
        bail!("{editor} exited with an error; nothing saved");
    }
    Ok(out?)
}

pub fn run(app: App, backend: Arc<dyn Backend>) -> Result<()> {
    let mut terminal = ratatui::try_init()?;
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    let res = event_loop(&mut terminal, app, backend);
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    res
}

fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    mut app: App,
    backend: Arc<dyn Backend>,
) -> Result<()> {
    let (tx, rx) = mpsc::channel::<Msg>();
    loop {
        for job in app.take_jobs() {
            let (b, tx) = (Arc::clone(&backend), tx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(job.run(&*b));
            });
        }
        for effect in app.take_effects() {
            match effect {
                Effect::Open(url) => {
                    if let Err(err) = open::that(&url) {
                        app.toast_err(format!("cannot open browser: {err}"));
                    }
                }
                Effect::Copy(text) => copy(&text),
                Effect::Bell => {
                    let mut out = std::io::stdout();
                    let _ = out.write_all(b"\x07");
                    let _ = out.flush();
                }
                Effect::Editor { purpose, text } => {
                    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
                    ratatui::restore();
                    let edited = run_editor(&text);
                    *terminal = ratatui::try_init()?;
                    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
                    terminal.clear()?;
                    match edited {
                        Ok(t) => app.edited(purpose, &text, t),
                        Err(err) => app.toast_err(format!("{err:#}")),
                    }
                }
            }
        }
        terminal.draw(|f| app.render(f))?;
        if app.quit {
            return Ok(());
        }
        while let Ok(msg) = rx.try_recv() {
            app.handle(msg);
        }
        if event::poll(Duration::from_millis(50))? {
            match event::read()? {
                Event::Key(k) if k.kind == KeyEventKind::Press => app.key(k),
                Event::Paste(s) => app.paste(&s),
                _ => {}
            }
        }
        app.tick();
    }
}
