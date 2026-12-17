//! Terminal UI. The App is pure state: key presses queue `Job`s (network) and
//! `Effect`s (browser, clipboard); the runner executes them and feeds results
//! back as `Msg`s. Tests drive the same App synchronously against a fake.

mod app;
mod render;
mod time;

#[cfg(test)]
mod tests;

use std::io::Write;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind,
};
use ratatui::crossterm::execute;

pub use app::App;

use crate::backend::Backend;
use crate::jira::{Issue, SearchPage, Transition, User};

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
    Transition {
        key: String,
        id: String,
        name: String,
    },
    Comment {
        key: String,
        text: String,
    },
    Assign {
        key: String,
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
}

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
    /// A write finished; `changed` names the issue to refresh.
    Done {
        text: Result<String, String>,
        changed: String,
    },
}

/// Side effects outside Jira, run by the runner (and inspected by tests).
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Open(String),
    Copy(String),
}

impl Job {
    pub fn run(self, b: &dyn Backend) -> Msg {
        let e = |e: anyhow::Error| format!("{e:#}");
        match self {
            Job::Search { list, jql, token } => {
                let append = token.is_some();
                Msg::Searched {
                    list,
                    append,
                    page: b.search(&jql, token.as_deref(), 50).map_err(e),
                }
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
            Job::Transition { key, id, name } => Msg::Done {
                text: b
                    .transition(&key, &id)
                    .map(|_| format!("{key} → {name}"))
                    .map_err(e),
                changed: key,
            },
            Job::Comment { key, text } => Msg::Done {
                text: b
                    .comment(&key, &text)
                    .map(|_| format!("commented on {key}"))
                    .map_err(e),
                changed: key,
            },
            Job::Assign {
                key,
                account,
                label,
            } => Msg::Done {
                text: b
                    .assign(&key, account.as_deref())
                    .map(|_| format!("{key} assigned to {label}"))
                    .map_err(e),
                changed: key,
            },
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
        }
    }
}

fn apply_effect(effect: Effect) -> Option<String> {
    match effect {
        Effect::Open(url) => open::that(&url)
            .err()
            .map(|e| format!("cannot open browser: {e}")),
        Effect::Copy(text) => {
            let native = arboard::Clipboard::new().and_then(|mut c| c.set_text(text.clone()));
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
            None
        }
    }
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
            if let Some(err) = apply_effect(effect) {
                app.toast_err(err);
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
