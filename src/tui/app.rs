use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{Effect, Job, Msg};
use crate::config::Config;
use crate::jira::jql::{self, ListSpec};
use crate::jira::{Issue, User};

pub struct ListView {
    pub id: u64,
    pub spec: ListSpec,
    pub issues: Vec<Issue>,
    pub cursor: usize,
    pub offset: usize,
    pub loading: bool,
    pub next: Option<String>,
    pub error: Option<String>,
    pub filter: String,
    pub filtering: bool,
}

impl ListView {
    /// Indices of issues matching the filter (key, summary, status, assignee).
    pub fn visible(&self) -> Vec<usize> {
        let f = self.filter.to_lowercase();
        (0..self.issues.len())
            .filter(|&i| {
                let is = &self.issues[i];
                f.is_empty()
                    || [
                        is.key.as_str(),
                        is.fields.summary.as_str(),
                        is.status(),
                        is.assignee(),
                    ]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&f))
            })
            .collect()
    }

    pub fn selected(&self) -> Option<&Issue> {
        self.visible().get(self.cursor).map(|&i| &self.issues[i])
    }
}

pub struct DetailView {
    pub key: String,
    pub issue: Option<Box<Issue>>,
    pub error: Option<String>,
    pub scroll: u16,
}

pub enum View {
    List(ListView),
    Detail(DetailView),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PickItem {
    pub label: String,
    pub detail: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PickKind {
    Transition { key: String },
    Assign { key: String },
    User,
    Project,
}

/// Where a picker gets items as you type; None filters `items` locally.
#[derive(Debug, Clone, PartialEq)]
pub enum Remote {
    Assignable { project: String },
    Users,
}

pub struct Picker {
    pub title: String,
    pub kind: PickKind,
    pub items: Vec<PickItem>,
    /// Always offered (e.g. "me", "unassigned"), filtered by the query.
    pub fixed: Vec<PickItem>,
    pub remote: Option<Remote>,
    pub query: String,
    pub cursor: usize,
    pub loading: bool,
    pub seq: u64,
}

impl Picker {
    pub fn shown(&self) -> Vec<&PickItem> {
        let q = self.query.to_lowercase();
        let local = |it: &&PickItem| {
            q.is_empty()
                || it.label.to_lowercase().contains(&q)
                || it.detail.to_lowercase().contains(&q)
        };
        let mut out: Vec<&PickItem> = self.fixed.iter().filter(local).collect();
        if self.remote.is_some() {
            out.extend(self.items.iter());
        } else {
            out.extend(self.items.iter().filter(local));
        }
        out
    }
}

pub struct Search {
    pub input: String,
    pub results: Vec<Issue>,
    pub cursor: usize,
    pub seq: u64,
    pub loading: bool,
}

pub enum Popup {
    Cmdline(String),
    Picker(Picker),
    Comment {
        key: String,
        text: String,
        armed: bool,
    },
    Search(Search),
    Help,
    Leader,
}

pub struct Toast {
    pub text: String,
    pub err: bool,
    until: Instant,
}

/// The `space` menu: key, description, command line it runs.
pub const LEADER: &[(char, &str, &str)] = &[
    ('/', "search", "search"),
    ('m', "assigned to me", "mine"),
    ('U', "another user's issues", "user"),
    ('i', "project issues", "issues"),
    ('s', "active sprint", "sprint"),
    ('B', "backlog", "backlog"),
    ('r', "recently viewed", "recent"),
    ('w', "watching", "watching"),
    ('b', "open bugs", "bugs"),
    ('u', "updated today", "updated"),
    ('p', "switch project", "project"),
    ('?', "help", "help"),
    ('q', "quit", "q"),
];

pub struct App {
    pub cfg: Config,
    pub project: String,
    pub me: Option<User>,
    pub stack: Vec<View>,
    pub popup: Option<Popup>,
    pub toast: Option<Toast>,
    pub quit: bool,
    jobs: Vec<Job>,
    effects: Vec<Effect>,
    next_id: u64,
    pending_g: bool,
    /// Body rows from the last render, for page moves.
    pub(super) page_rows: usize,
}

fn ctrl(k: &KeyEvent, c: char) -> bool {
    k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char(c)
}

impl App {
    pub fn new(cfg: Config, project: String, start: Option<String>) -> Self {
        let mut app = App {
            cfg,
            project,
            me: None,
            stack: Vec::new(),
            popup: None,
            toast: None,
            quit: false,
            jobs: vec![Job::Myself],
            effects: Vec::new(),
            next_id: 0,
            pending_g: false,
            page_rows: 20,
        };
        let start = start
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| app.cfg.tui.start.clone());
        if jql::is_issue_key(&start.to_uppercase()) {
            app.replace(jql::builtin("mine", &app.project).expect("builtin"));
            app.push_detail(start.to_uppercase());
        } else {
            let spec = jql::builtin(&start, &app.project)
                .or_else(|| jql::builtin("mine", &app.project))
                .expect("builtin");
            app.replace(spec);
        }
        app
    }

    pub fn take_jobs(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.jobs)
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            err: false,
            until: Instant::now() + Duration::from_secs(4),
        });
    }

    pub fn toast_err(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            err: true,
            until: Instant::now() + Duration::from_secs(8),
        });
    }

    pub fn tick(&mut self) {
        if self
            .toast
            .as_ref()
            .is_some_and(|t| Instant::now() >= t.until)
        {
            self.toast = None;
        }
    }

    // ---- views -------------------------------------------------------------

    fn new_list(&mut self, spec: ListSpec) -> ListView {
        let id = self.id();
        self.jobs.push(Job::Search {
            list: id,
            jql: spec.jql.clone(),
            token: None,
        });
        ListView {
            id,
            spec,
            issues: Vec::new(),
            cursor: 0,
            offset: 0,
            loading: true,
            next: None,
            error: None,
            filter: String::new(),
            filtering: false,
        }
    }

    /// Swaps the whole stack for a list, keeping navigation shallow (like k9s).
    fn replace(&mut self, spec: ListSpec) {
        let v = self.new_list(spec);
        self.stack = vec![View::List(v)];
    }

    fn push_list(&mut self, spec: ListSpec) {
        let v = self.new_list(spec);
        self.stack.push(View::List(v));
    }

    fn push_detail(&mut self, key: String) {
        self.jobs.push(Job::Issue { key: key.clone() });
        self.stack.push(View::Detail(DetailView {
            key,
            issue: None,
            error: None,
            scroll: 0,
        }));
    }

    fn refresh(&mut self) {
        let mut jobs = Vec::new();
        for v in &mut self.stack {
            match v {
                View::List(l) => {
                    l.loading = true;
                    jobs.push(Job::Search {
                        list: l.id,
                        jql: l.spec.jql.clone(),
                        token: None,
                    });
                }
                View::Detail(d) => jobs.push(Job::Issue { key: d.key.clone() }),
            }
        }
        self.jobs.extend(jobs);
    }

    pub fn selected(&self) -> Option<Issue> {
        match self.stack.last()? {
            View::List(l) => l.selected().cloned(),
            View::Detail(d) => Some(d.issue.as_deref().cloned().unwrap_or_else(|| Issue {
                key: d.key.clone(),
                ..Default::default()
            })),
        }
    }

    fn project_of(key: &str) -> String {
        key.split('-').next().unwrap_or(key).to_owned()
    }

    // ---- results -----------------------------------------------------------

    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Searched { list, append, page } => {
                let mut err = None;
                if let Some(l) = self.stack.iter_mut().find_map(|v| match v {
                    View::List(l) if l.id == list => Some(l),
                    _ => None,
                }) {
                    l.loading = false;
                    match page {
                        Ok(p) => {
                            l.next = if p.has_more() {
                                p.next_page_token.clone()
                            } else {
                                None
                            };
                            if append {
                                l.issues.extend(p.issues);
                            } else {
                                let keep = l.selected().map(|i| i.key.clone());
                                l.issues = p.issues;
                                let vis = l.visible();
                                l.cursor = keep
                                    .and_then(|k| vis.iter().position(|&i| l.issues[i].key == k))
                                    .unwrap_or(0)
                                    .min(vis.len().saturating_sub(1));
                            }
                            l.error = None;
                        }
                        Err(e) => {
                            l.error = Some(e.clone());
                            err = Some(e);
                        }
                    }
                }
                if let Some(e) = err {
                    self.toast_err(e);
                }
            }
            Msg::Issue { key, issue } => {
                let mut err = None;
                for v in &mut self.stack {
                    if let View::Detail(d) = v
                        && d.key == key
                    {
                        match &issue {
                            Ok(i) => {
                                d.issue = Some(i.clone());
                                d.error = None;
                            }
                            Err(e) => {
                                d.error = Some(e.clone());
                                err = Some(e.clone());
                            }
                        }
                    }
                }
                if let Some(e) = err {
                    self.toast_err(e);
                }
            }
            Msg::Myself(r) => match r {
                Ok(u) => self.me = Some(u),
                Err(e) => self.toast_err(format!("cannot load your account: {e}")),
            },
            Msg::Transitions { key, list } => {
                let Some(Popup::Picker(p)) = &mut self.popup else {
                    return;
                };
                if p.kind != (PickKind::Transition { key }) {
                    return;
                }
                match list {
                    Ok(ts) => {
                        p.loading = false;
                        p.items = ts
                            .into_iter()
                            .map(|t| PickItem {
                                detail: t.to.map(|s| format!("→ {}", s.name)).unwrap_or_default(),
                                label: t.name,
                                value: t.id,
                            })
                            .collect();
                    }
                    Err(e) => {
                        self.popup = None;
                        self.toast_err(e);
                    }
                }
            }
            Msg::Users { seq, users } => {
                let Some(Popup::Picker(p)) = &mut self.popup else {
                    return;
                };
                if p.seq != seq {
                    return; // a newer query is in flight
                }
                p.loading = false;
                match users {
                    Ok(us) => {
                        p.items = us
                            .into_iter()
                            .map(|u| PickItem {
                                detail: u.email_address.clone().unwrap_or_default(),
                                label: u.display_name,
                                value: u.account_id,
                            })
                            .collect();
                        p.cursor = 0;
                    }
                    Err(e) => self.toast_err(e),
                }
            }
            Msg::QuickSearch { seq, issues } => {
                let Some(Popup::Search(s)) = &mut self.popup else {
                    return;
                };
                if s.seq != seq {
                    return;
                }
                s.loading = false;
                match issues {
                    Ok(is) => {
                        s.results = is;
                        s.cursor = 0;
                    }
                    Err(e) => self.toast_err(e),
                }
            }
            Msg::Done { text, changed } => match text {
                Ok(t) => {
                    self.toast(t);
                    let _ = changed;
                    self.refresh();
                }
                Err(e) => self.toast_err(e),
            },
        }
    }

    // ---- input -------------------------------------------------------------

    pub fn paste(&mut self, s: &str) {
        let first = s.lines().next().unwrap_or("");
        match &mut self.popup {
            Some(Popup::Comment { text, .. }) => text.push_str(s),
            Some(Popup::Cmdline(line)) => line.push_str(first),
            Some(Popup::Search(se)) => se.input.push_str(first),
            Some(Popup::Picker(p)) => {
                p.query.push_str(first);
                self.picker_changed();
            }
            _ => {
                if let Some(View::List(l)) = self.stack.last_mut()
                    && l.filtering
                {
                    l.filter.push_str(first);
                }
            }
        }
    }

    pub fn key(&mut self, k: KeyEvent) {
        if ctrl(&k, 'c') {
            self.quit = true;
            return;
        }
        if let Some(p) = self.popup.take() {
            self.popup_key(p, k);
            return;
        }
        if let Some(View::List(l)) = self.stack.last_mut()
            && l.filtering
        {
            match k.code {
                KeyCode::Esc => {
                    l.filtering = false;
                    l.filter.clear();
                }
                KeyCode::Enter => l.filtering = false,
                KeyCode::Backspace => {
                    l.filter.pop();
                }
                KeyCode::Char(c) => l.filter.push(c),
                _ => {}
            }
            l.cursor = 0;
            l.offset = 0;
            return;
        }

        let was_g = std::mem::take(&mut self.pending_g);
        if ctrl(&k, 'k') {
            return self.open_search(String::new());
        }
        if ctrl(&k, 'p') {
            return self.project_picker();
        }
        if ctrl(&k, 'r') {
            self.toast("refreshing…");
            return self.refresh();
        }
        if ctrl(&k, 'd') || ctrl(&k, 'u') {
            let step = (self.page_rows / 2).max(1) as i64;
            return self.move_by(if ctrl(&k, 'd') { step } else { -step });
        }
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return;
        }
        match k.code {
            KeyCode::Char(':') => self.popup = Some(Popup::Cmdline(String::new())),
            KeyCode::Char(' ') => self.popup = Some(Popup::Leader),
            KeyCode::Char('?') => self.popup = Some(Popup::Help),
            KeyCode::Char('q') => {
                if self.stack.len() > 1 {
                    self.stack.pop();
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left => {
                if let Some(View::List(l)) = self.stack.last_mut()
                    && !l.filter.is_empty()
                {
                    l.filter.clear();
                } else if self.stack.len() > 1 {
                    self.stack.pop();
                }
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_by(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_by(-1),
            KeyCode::PageDown => self.move_by(self.page_rows as i64),
            KeyCode::PageUp => self.move_by(-(self.page_rows as i64)),
            KeyCode::Char('G') | KeyCode::End => self.move_by(i64::MAX / 2),
            KeyCode::Char('g') if was_g => self.move_by(i64::MIN / 2),
            KeyCode::Home => self.move_by(i64::MIN / 2),
            KeyCode::Char('g') => self.pending_g = true,
            KeyCode::Char('/') => {
                if let Some(View::List(l)) = self.stack.last_mut() {
                    l.filtering = true;
                }
            }
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                if let Some(View::List(l)) = self.stack.last()
                    && let Some(i) = l.selected()
                {
                    let key = i.key.clone();
                    self.push_detail(key);
                }
            }
            KeyCode::Char(c @ ('t' | 'c' | 'a' | 'A' | 'o' | 'y' | 'Y')) => self.action(c),
            _ => {}
        }
    }

    fn move_by(&mut self, delta: i64) {
        let rows = self.page_rows;
        let mut fetch = None;
        match self.stack.last_mut() {
            Some(View::List(l)) => {
                let n = l.visible().len();
                if n == 0 {
                    return;
                }
                l.cursor = (l.cursor as i64 + delta).clamp(0, n as i64 - 1) as usize;
                // Fetch the next page before the cursor reaches the end.
                if l.cursor + 10 >= n
                    && !l.loading
                    && l.filter.is_empty()
                    && let Some(t) = l.next.clone()
                {
                    l.loading = true;
                    fetch = Some(Job::Search {
                        list: l.id,
                        jql: l.spec.jql.clone(),
                        token: Some(t),
                    });
                }
            }
            Some(View::Detail(d)) => {
                let step = if delta.abs() > rows as i64 * 4 {
                    delta.signum() * 10_000
                } else {
                    delta
                };
                d.scroll = (d.scroll as i64 + step).clamp(0, u16::MAX as i64) as u16;
            }
            None => {}
        }
        self.jobs.extend(fetch);
    }

    fn action(&mut self, c: char) {
        let Some(issue) = self.selected() else {
            return self.toast("no issue selected");
        };
        let key = issue.key.clone();
        match c {
            't' => {
                self.jobs.push(Job::Transitions { key: key.clone() });
                self.popup = Some(Popup::Picker(Picker {
                    title: format!("move {key} to"),
                    kind: PickKind::Transition { key },
                    items: Vec::new(),
                    fixed: Vec::new(),
                    remote: None,
                    query: String::new(),
                    cursor: 0,
                    loading: true,
                    seq: 0,
                }));
            }
            'c' => {
                self.popup = Some(Popup::Comment {
                    key,
                    text: String::new(),
                    armed: false,
                })
            }
            'a' => {
                let mut fixed = Vec::new();
                if let Some(me) = &self.me {
                    fixed.push(PickItem {
                        label: "me".into(),
                        detail: me.display_name.clone(),
                        value: me.account_id.clone(),
                    });
                }
                fixed.push(PickItem {
                    label: "unassigned".into(),
                    detail: "remove the assignee".into(),
                    value: String::new(),
                });
                self.popup = Some(Popup::Picker(Picker {
                    title: format!("assign {key} (type a name)"),
                    remote: Some(Remote::Assignable {
                        project: Self::project_of(&key),
                    }),
                    kind: PickKind::Assign { key },
                    items: Vec::new(),
                    fixed,
                    query: String::new(),
                    cursor: 0,
                    loading: false,
                    seq: 0,
                }));
            }
            'A' => match &self.me {
                Some(me) => {
                    let account = Some(me.account_id.clone());
                    self.jobs.push(Job::Assign {
                        key,
                        account,
                        label: "me".into(),
                    });
                }
                None => self.toast_err("your account is still loading; try again"),
            },
            'o' => {
                self.effects.push(Effect::Open(self.cfg.browse_url(&key)));
                self.toast(format!("opened {key} in the browser"));
            }
            'y' => {
                self.effects.push(Effect::Copy(key.clone()));
                self.toast(format!("copied {key}"));
            }
            'Y' => {
                self.effects.push(Effect::Copy(self.cfg.browse_url(&key)));
                self.toast("copied URL");
            }
            _ => {}
        }
    }

    fn user_picker(&mut self, query: &str) {
        self.popup = Some(Popup::Picker(Picker {
            title: "issues assigned to (type a name)".into(),
            kind: PickKind::User,
            items: Vec::new(),
            fixed: Vec::new(),
            remote: Some(Remote::Users),
            query: query.to_owned(),
            cursor: 0,
            loading: false,
            seq: 0,
        }));
        self.picker_changed();
    }

    fn project_picker(&mut self) {
        let items: Vec<PickItem> = self
            .cfg
            .projects
            .iter()
            .filter(|(_, p)| !p.project.key.is_empty())
            .map(|(name, p)| PickItem {
                label: name.clone(),
                detail: p.project.key.clone(),
                value: p.project.key.clone(),
            })
            .collect();
        if items.is_empty() {
            return self.toast("no saved projects: use :project KEY");
        }
        self.popup = Some(Popup::Picker(Picker {
            title: "switch project".into(),
            kind: PickKind::Project,
            items,
            fixed: Vec::new(),
            remote: None,
            query: String::new(),
            cursor: 0,
            loading: false,
            seq: 0,
        }));
    }

    fn switch_project(&mut self, key: String) {
        self.project = key.to_uppercase();
        let name = match self.stack.first() {
            Some(View::List(l)) if jql::BUILTIN.contains(&l.spec.name.as_str()) => {
                l.spec.name.clone()
            }
            _ => "issues".into(),
        };
        let spec = jql::builtin(&name, &self.project).expect("builtin");
        self.replace(spec);
        self.toast(format!("project {}", self.project));
    }

    /// Re-queries a remote picker after its query changed.
    fn picker_changed(&mut self) {
        let next = self.id();
        let Some(Popup::Picker(p)) = &mut self.popup else {
            return;
        };
        p.cursor = 0;
        let Some(remote) = p.remote.clone() else {
            return;
        };
        if p.query.trim().chars().count() < 2 {
            p.items.clear();
            p.loading = false;
            return;
        }
        p.seq = next;
        p.loading = true;
        let query = p.query.trim().to_owned();
        self.jobs.push(match remote {
            Remote::Assignable { project } => Job::AssignableUsers {
                seq: next,
                project,
                query,
            },
            Remote::Users => Job::FindUsers { seq: next, query },
        });
    }

    fn open_search(&mut self, input: String) {
        self.popup = Some(Popup::Search(Search {
            input,
            results: Vec::new(),
            cursor: 0,
            seq: 0,
            loading: false,
        }));
        self.search_changed();
    }

    fn search_changed(&mut self) {
        let next = self.id();
        let project = self.project.clone();
        let Some(Popup::Search(s)) = &mut self.popup else {
            return;
        };
        s.cursor = 0;
        let text = s.input.trim();
        // Only plain text searches live; the prefixed modes act on enter.
        if text.chars().count() < 2 || text.starts_with(['#', '>', '@', '*']) {
            s.results.clear();
            s.loading = false;
            return;
        }
        s.seq = next;
        s.loading = true;
        self.jobs.push(Job::QuickSearch {
            seq: next,
            jql: jql::text_search(&project, text),
        });
    }

    fn popup_key(&mut self, popup: Popup, k: KeyEvent) {
        match popup {
            Popup::Help => {} // any key closes
            Popup::Leader => {
                if let KeyCode::Char(c) = k.code
                    && let Some((_, _, cmd)) = LEADER.iter().find(|(key, _, _)| *key == c)
                {
                    self.exec(cmd);
                }
            }
            Popup::Cmdline(mut line) => match k.code {
                KeyCode::Esc => {}
                KeyCode::Enter => self.exec(&line),
                KeyCode::Backspace if line.is_empty() => {}
                KeyCode::Backspace => {
                    line.pop();
                    self.popup = Some(Popup::Cmdline(line));
                }
                KeyCode::Char(c) => {
                    line.push(c);
                    self.popup = Some(Popup::Cmdline(line));
                }
                _ => self.popup = Some(Popup::Cmdline(line)),
            },
            Popup::Comment {
                key,
                mut text,
                armed,
            } => {
                if ctrl(&k, 's') {
                    if text.trim().is_empty() {
                        self.toast_err("empty comment");
                        self.popup = Some(Popup::Comment {
                            key,
                            text,
                            armed: false,
                        });
                    } else {
                        self.toast(format!("sending comment to {key}…"));
                        self.jobs.push(Job::Comment { key, text });
                    }
                    return;
                }
                match k.code {
                    // A non-empty draft needs a second esc, so one stray key
                    // never throws away a long comment.
                    KeyCode::Esc if text.trim().is_empty() || armed => {}
                    KeyCode::Esc => {
                        self.toast("esc again to discard · ctrl+s to send");
                        self.popup = Some(Popup::Comment {
                            key,
                            text,
                            armed: true,
                        });
                    }
                    KeyCode::Enter => {
                        text.push('\n');
                        self.popup = Some(Popup::Comment {
                            key,
                            text,
                            armed: false,
                        });
                    }
                    KeyCode::Backspace => {
                        text.pop();
                        self.popup = Some(Popup::Comment {
                            key,
                            text,
                            armed: false,
                        });
                    }
                    KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                        text.push(c);
                        self.popup = Some(Popup::Comment {
                            key,
                            text,
                            armed: false,
                        });
                    }
                    _ => self.popup = Some(Popup::Comment { key, text, armed }),
                }
            }
            Popup::Picker(mut p) => {
                let n = p.shown().len();
                match k.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => {
                        if let Some(it) = p.shown().get(p.cursor).map(|i| (*i).clone()) {
                            return self.pick(p.kind, it);
                        }
                    }
                    KeyCode::Down => p.cursor = (p.cursor + 1).min(n.saturating_sub(1)),
                    KeyCode::Up => p.cursor = p.cursor.saturating_sub(1),
                    _ if ctrl(&k, 'n') => p.cursor = (p.cursor + 1).min(n.saturating_sub(1)),
                    _ if ctrl(&k, 'p') => p.cursor = p.cursor.saturating_sub(1),
                    KeyCode::Backspace => {
                        p.query.pop();
                        self.popup = Some(Popup::Picker(p));
                        return self.picker_changed();
                    }
                    KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                        p.query.push(c);
                        self.popup = Some(Popup::Picker(p));
                        return self.picker_changed();
                    }
                    _ => {}
                }
                self.popup = Some(Popup::Picker(p));
            }
            Popup::Search(mut s) => {
                let sel = s.results.get(s.cursor).map(|i| i.key.clone());
                if ctrl(&k, 'o') {
                    if let Some(key) = sel {
                        self.effects.push(Effect::Open(self.cfg.browse_url(&key)));
                    }
                    return;
                }
                if ctrl(&k, 'q') && !s.input.trim().is_empty() {
                    let text = s.input.trim().to_owned();
                    return self.push_list(ListSpec::new(
                        "search",
                        format!("Search: {text}"),
                        jql::text_search(&self.project, &text),
                    ));
                }
                match k.code {
                    KeyCode::Esc => {}
                    KeyCode::Enter => self.search_enter(s.input.trim(), sel),
                    KeyCode::Down => {
                        s.cursor = (s.cursor + 1).min(s.results.len().saturating_sub(1));
                        self.popup = Some(Popup::Search(s));
                    }
                    KeyCode::Up => {
                        s.cursor = s.cursor.saturating_sub(1);
                        self.popup = Some(Popup::Search(s));
                    }
                    KeyCode::Backspace => {
                        s.input.pop();
                        self.popup = Some(Popup::Search(s));
                        self.search_changed();
                    }
                    KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                        s.input.push(c);
                        self.popup = Some(Popup::Search(s));
                        self.search_changed();
                    }
                    _ => self.popup = Some(Popup::Search(s)),
                }
            }
        }
    }

    fn search_enter(&mut self, input: &str, selected: Option<String>) {
        if let Some(rest) = input.strip_prefix('#') {
            let rest = rest.trim().to_uppercase();
            let key = if rest.chars().all(|c| c.is_ascii_digit()) {
                format!("{}-{rest}", self.project)
            } else {
                rest
            };
            if jql::is_issue_key(&key) {
                self.push_detail(key);
            } else {
                self.toast_err(format!("not an issue key: {key}"));
            }
        } else if let Some(q) = input.strip_prefix('>') {
            self.push_list(ListSpec::new("query", "JQL", q.trim()));
        } else if let Some(name) = input.strip_prefix('@') {
            self.user_picker(name.trim());
        } else if let Some(name) = input.strip_prefix('*') {
            self.exec(&format!("query {}", name.trim()));
        } else if let Some(key) = selected {
            self.push_detail(key);
        }
    }

    fn pick(&mut self, kind: PickKind, it: PickItem) {
        match kind {
            PickKind::Transition { key } => {
                self.toast(format!("moving {key}…"));
                self.jobs.push(Job::Transition {
                    key,
                    id: it.value,
                    name: it.label,
                });
            }
            PickKind::Assign { key } => {
                let (account, label) = if it.value.is_empty() {
                    (None, "nobody".into())
                } else {
                    (Some(it.value), it.label)
                };
                self.jobs.push(Job::Assign {
                    key,
                    account,
                    label,
                });
            }
            PickKind::User => self.replace(jql::user_list(&it.value, &it.label)),
            PickKind::Project => self.switch_project(it.value),
        }
    }

    /// Runs a ":" command line.
    pub fn exec(&mut self, line: &str) {
        let line = line.trim().trim_start_matches(':');
        let (name, arg) = line
            .split_once(' ')
            .map_or((line, ""), |(n, a)| (n, a.trim()));
        match name {
            "" => {}
            "q" | "quit" | "q!" => self.quit = true,
            "help" | "h" => self.popup = Some(Popup::Help),
            "search" | "s" | "find" => self.open_search(arg.to_owned()),
            "user" | "who" => self.user_picker(arg),
            "project" | "p" => {
                if arg.is_empty() {
                    self.project_picker();
                } else {
                    let key = self.cfg.resolve_project(arg);
                    self.switch_project(key);
                }
            }
            "open" if jql::is_issue_key(&arg.to_uppercase()) => {
                self.effects
                    .push(Effect::Open(self.cfg.browse_url(&arg.to_uppercase())));
            }
            "query" | "jql" => {
                if arg.is_empty() {
                    return self.open_search(">".into());
                }
                match self.cfg.saved_queries.get(arg) {
                    Some(q) => {
                        let q = jql::expand(q, &self.project);
                        self.push_list(ListSpec::new("query", arg, q));
                    }
                    None => self.push_list(ListSpec::new("query", "JQL", arg)),
                }
            }
            _ => {
                if let Some(spec) = jql::builtin(name, &self.project) {
                    self.replace(spec);
                } else if let Some(q) = self.cfg.saved_queries.get(name) {
                    let q = jql::expand(q, &self.project);
                    self.push_list(ListSpec::new("query", name, q));
                } else if jql::is_issue_key(&name.to_uppercase()) {
                    self.push_detail(name.to_uppercase());
                } else {
                    self.toast_err(format!("unknown command: {name}"));
                }
            }
        }
    }
}
