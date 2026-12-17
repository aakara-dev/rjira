use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

#[path = "views.rs"]
mod views;
pub use views::{BoardView, HomeView, StatsSections};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use super::{EditFor, Effect, Job, Msg};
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
    /// Keys marked with v/V for bulk actions.
    pub marked: BTreeSet<String>,
    /// Epics lists: key -> (done, total) children.
    pub progress: HashMap<String, (u32, u32)>,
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
    Board(BoardView),
    Home(HomeView),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PickItem {
    pub label: String,
    pub detail: String,
    pub value: String,
}

impl PickItem {
    fn new(label: impl Into<String>, detail: impl Into<String>, value: impl Into<String>) -> Self {
        PickItem {
            label: label.into(),
            detail: detail.into(),
            value: value.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PickKind {
    Transition { keys: Vec<String> },
    Assign { keys: Vec<String> },
    User,
    Project,
    EditField { key: String },
    Priority { key: String },
    LinkType { key: String },
    Sprint { keys: Vec<String> },
    Theme,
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
    fn new(title: impl Into<String>, kind: PickKind) -> Self {
        Picker {
            title: title.into(),
            kind,
            items: Vec::new(),
            fixed: Vec::new(),
            remote: None,
            query: String::new(),
            cursor: 0,
            loading: false,
            seq: 0,
        }
    }

    fn with_items(mut self, items: Vec<PickItem>) -> Self {
        self.items = items;
        self
    }

    fn loading(mut self) -> Self {
        self.loading = true;
        self
    }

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

/// What a one-line input popup is for.
#[derive(Debug, Clone, PartialEq)]
pub enum InputFor {
    Summary {
        key: String,
    },
    Labels {
        key: String,
    },
    Worklog {
        key: String,
    },
    /// `outward`: the current issue is the outward side ("KEY blocks OTHER").
    LinkTarget {
        key: String,
        type_name: String,
        outward: bool,
        verb: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct CreateForm {
    pub project: String,
    pub types: Vec<String>,
    pub kind: usize,
    pub summary: String,
    pub description: String,
    /// 0 type, 1 summary, 2 description.
    pub focus: u8,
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
    Input {
        title: String,
        text: String,
        purpose: InputFor,
    },
    Confirm {
        text: String,
        job: Job,
    },
    Create(CreateForm),
    Stats {
        title: String,
        sections: StatsSections,
        done: usize,
        total: usize,
    },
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
    ('h', "my work (home)", "home"),
    ('k', "board", "board"),
    ('s', "active sprint", "sprint"),
    ('e', "epics", "epics"),
    ('B', "backlog", "backlog"),
    ('r', "recently viewed", "recent"),
    ('w', "watching", "watching"),
    ('b', "open bugs", "bugs"),
    ('u', "updated today", "updated"),
    ('n', "new issue", "new"),
    ('p', "switch project", "project"),
    ('?', "help", "help"),
    ('q', "quit", "q"),
];

/// Jira's default priority scheme, as jt offered it.
const PRIORITIES: &[&str] = &["Highest", "High", "Medium", "Low", "Lowest"];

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
    /// The create form while $EDITOR or the request is running, so a failure
    /// or the editor's return can bring it back intact.
    stashed_create: Option<CreateForm>,
    /// Body rows from the last render, for page moves.
    pub(super) page_rows: usize,
    /// Preview pane beside lists (toggle with p).
    pub preview: bool,
    prev_project: Option<String>,
    /// Position in the tab cycle of views.
    cycle: usize,
    /// Watched-issue polling; zero disables.
    pub(super) watch_every: Duration,
    pub(super) watch_next: Instant,
    watch_pending: bool,
    watch_primed: bool,
    watch_seen: HashMap<String, String>,
    /// Whether :save and :theme write the config file (off in tests).
    pub persist: bool,
}

fn ctrl(k: &KeyEvent, c: char) -> bool {
    k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char(c)
}

fn plain_char(k: &KeyEvent) -> Option<char> {
    match k.code {
        KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => Some(c),
        _ => None,
    }
}

/// Splits "1h 30m fixed it" into ("1h 30m", "fixed it"); jt's rule: the
/// input must start with one or more durations like 2h, 1.5d or 45m.
pub fn parse_worklog(input: &str) -> Result<(String, String), String> {
    let s = input.trim();
    let b = s.as_bytes();
    let (mut i, mut end) = (0, 0);
    loop {
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i < b.len() && b[i] == b'.' && i > start {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        if i == start || i >= b.len() || !matches!(b[i], b'w' | b'd' | b'h' | b'm') {
            break;
        }
        i += 1;
        if i < b.len() && b[i].is_ascii_alphanumeric() && !b[i].is_ascii_digit() {
            break; // "2hours": not a duration token
        }
        end = i;
        while i < b.len() && b[i] == b' ' {
            i += 1;
        }
    }
    if end == 0 {
        return Err("start with a duration like 2h, 1h 30m or 1d".into());
    }
    Ok((s[..end].trim().to_owned(), s[end..].trim().to_owned()))
}

/// jt's branch naming: feat/KEY-slug, or fix/ for bugs.
pub fn branch_name(key: &str, summary: &str, kind: &str) -> String {
    const MAX: usize = 40;
    let prefix = if kind.eq_ignore_ascii_case("bug") {
        "fix"
    } else {
        "feat"
    };
    let mut slug = String::new();
    for c in summary.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug = slug.trim_matches('-').to_owned();
    if slug.len() > MAX {
        slug.truncate(MAX);
        if let Some(i) = slug.rfind('-').filter(|&i| i > MAX / 2) {
            slug.truncate(i);
        }
        slug = slug.trim_matches('-').to_owned();
    }
    let mut name = format!("{prefix}/{}", key.to_uppercase());
    if !slug.is_empty() {
        name.push('-');
        name.push_str(&slug);
    }
    name
}

fn keys_label(keys: &[String]) -> String {
    match keys {
        [one] => one.clone(),
        _ => format!("{} issues", keys.len()),
    }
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
            stashed_create: None,
            page_rows: 20,
            preview: true,
            prev_project: None,
            cycle: 1,
            watch_every: Duration::ZERO,
            watch_next: Instant::now(),
            watch_pending: false,
            watch_primed: false,
            watch_seen: HashMap::new(),
            persist: false,
        };
        if !app.cfg.theme.is_empty() && !super::theme::set(&app.cfg.theme) {
            app.toast_err(format!(
                "unknown theme {:?}; using {}",
                app.cfg.theme,
                super::theme::pal().name
            ));
        }
        match crate::config::parse_interval(app.cfg.tui.watch_interval.as_deref()) {
            Ok(d) => {
                app.watch_every = d;
                // The first poll only records a baseline.
                app.watch_next = Instant::now();
            }
            Err(e) => app.toast_err(format!("{e:#}; notifications are off")),
        }
        let start = start
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| app.cfg.tui.start.clone());
        if jql::is_issue_key(&start.to_uppercase()) {
            app.replace(jql::builtin("mine", &app.project).expect("builtin"));
            app.push_detail(start.to_uppercase());
        } else if start == "home" {
            app.open_home();
            app.cycle = 0;
        } else if start == "board" && app.cfg.board_id(&app.project).is_some() {
            app.open_board();
            app.cycle = 2;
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
        self.maybe_poll();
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
            marked: BTreeSet::new(),
            progress: HashMap::new(),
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
                View::Board(_) | View::Home(_) => {}
            }
        }
        self.jobs.extend(jobs);
        self.reload_board(None);
        self.reload_home();
    }

    /// Number of marked issues in the current list.
    pub fn marked(&self) -> usize {
        match self.stack.last() {
            Some(View::List(l)) => l.marked.len(),
            _ => 0,
        }
    }

    pub fn selected(&self) -> Option<Issue> {
        match self.stack.last()? {
            View::List(l) => l.selected().cloned(),
            View::Detail(d) => Some(d.issue.as_deref().cloned().unwrap_or_else(|| Issue {
                key: d.key.clone(),
                ..Default::default()
            })),
            View::Board(b) => b.selected().cloned(),
            View::Home(h) => h.selected().cloned(),
        }
    }

    /// Marked issues in list order, else the selected one.
    fn targets(&self) -> Vec<String> {
        if let Some(View::List(l)) = self.stack.last()
            && !l.marked.is_empty()
        {
            return l
                .issues
                .iter()
                .filter(|i| l.marked.contains(&i.key))
                .map(|i| i.key.clone())
                .collect();
        }
        self.selected().map(|i| vec![i.key]).unwrap_or_default()
    }

    fn clear_marks(&mut self) {
        if let Some(View::List(l)) = self.stack.last_mut() {
            l.marked.clear();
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
                let mut epics = Vec::new();
                if let Some(l) = self.stack.iter_mut().find_map(|v| match v {
                    View::List(l) if l.id == list => Some(l),
                    _ => None,
                }) {
                    l.loading = false;
                    match page {
                        Ok(p) => {
                            if l.spec.name == "epics" {
                                epics = p.issues.iter().map(|i| i.key.clone()).collect();
                            }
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
                                let keys: BTreeSet<&str> =
                                    l.issues.iter().map(|i| i.key.as_str()).collect();
                                l.marked.retain(|k| keys.contains(k.as_str()));
                                let vis = l.visible();
                                l.cursor = keep
                                    .and_then(|k| vis.iter().position(|&i| l.issues[i].key == k))
                                    .unwrap_or(l.cursor)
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
                self.queue_epic_progress(list, epics);
            }
            Msg::Projects(r) => self.handle_projects(r),
            Msg::Board { seq, data } => self.handle_board(seq, data),
            Msg::MoveFailed(e) => {
                self.toast_err(e);
                self.reload_board(None);
            }
            Msg::HomeSection { seq, idx, page } => self.handle_home(seq, idx, page),
            Msg::EpicProgress { list, progress } => self.handle_epic_progress(list, progress),
            Msg::Watched(r) => self.handle_watched(r),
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
                if !matches!(&p.kind, PickKind::Transition { keys } if keys.first() == Some(&key)) {
                    return;
                }
                match list {
                    Ok(ts) => {
                        p.loading = false;
                        p.items = ts
                            .into_iter()
                            .map(|t| {
                                let to = t.to.map(|s| format!("→ {}", s.name)).unwrap_or_default();
                                PickItem::new(t.name, to, t.id)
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
                            .map(|u| {
                                PickItem::new(
                                    u.display_name,
                                    u.email_address.unwrap_or_default(),
                                    u.account_id,
                                )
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
            Msg::EditText { key, text } => match text {
                Ok(text) => self.effects.push(Effect::Editor {
                    purpose: EditFor::Description { key },
                    text,
                }),
                Err(e) => self.toast_err(e),
            },
            Msg::IssueTypes(r) => {
                let Some(Popup::Create(f)) = &mut self.popup else {
                    return;
                };
                match r {
                    Ok(types) => {
                        // Sub-tasks need a parent, which this form does not ask for.
                        f.types = types
                            .into_iter()
                            .filter(|t| !t.subtask)
                            .map(|t| t.name)
                            .collect();
                        f.kind = f.types.iter().position(|t| t == "Task").unwrap_or(0);
                        f.loading = false;
                    }
                    Err(e) => {
                        self.popup = None;
                        self.toast_err(format!("cannot load issue types: {e}"));
                    }
                }
            }
            Msg::Created(r) => match r {
                Ok(key) => {
                    self.stashed_create = None;
                    self.toast(format!("created {key}"));
                    self.refresh();
                    self.push_detail(key);
                }
                Err(e) => {
                    // Bring the form back so nothing typed is lost.
                    if let Some(f) = self.stashed_create.take() {
                        self.popup = Some(Popup::Create(f));
                    }
                    self.toast_err(e);
                }
            },
            Msg::LinkTypes(r) => {
                let Some(Popup::Picker(p)) = &mut self.popup else {
                    return;
                };
                if !matches!(p.kind, PickKind::LinkType { .. }) {
                    return;
                }
                match r {
                    Ok(types) => {
                        p.loading = false;
                        p.items = types
                            .into_iter()
                            .flat_map(|t| {
                                let out =
                                    PickItem::new(&t.outward, &t.name, format!("out|{}", t.name));
                                // Symmetric types ("relates to") read the same both ways.
                                let inward = (t.inward != t.outward).then(|| {
                                    PickItem::new(&t.inward, &t.name, format!("in|{}", t.name))
                                });
                                std::iter::once(out).chain(inward)
                            })
                            .collect();
                    }
                    Err(e) => {
                        self.popup = None;
                        self.toast_err(e);
                    }
                }
            }
            Msg::Sprints(r) => {
                let Some(Popup::Picker(p)) = &mut self.popup else {
                    return;
                };
                if !matches!(p.kind, PickKind::Sprint { .. }) {
                    return;
                }
                match r {
                    Ok(sprints) if sprints.is_empty() => {
                        self.popup = None;
                        self.toast_err("no active or future sprints on this board");
                    }
                    Ok(sprints) => {
                        p.loading = false;
                        p.items = sprints
                            .into_iter()
                            .map(|s| PickItem::new(s.name, s.state, s.id.to_string()))
                            .collect();
                    }
                    Err(e) => {
                        self.popup = None;
                        self.toast_err(e);
                    }
                }
            }
            Msg::Done(r) => match r {
                Ok(t) => {
                    self.toast(t);
                    self.refresh();
                }
                Err(e) => self.toast_err(e),
            },
            Msg::Deleted(r) => match r {
                Ok(key) => {
                    self.stack
                        .retain(|v| !matches!(v, View::Detail(d) if d.key == key));
                    for v in &mut self.stack {
                        if let View::List(l) = v {
                            l.issues.retain(|i| i.key != key);
                            l.cursor = l.cursor.min(l.visible().len().saturating_sub(1));
                        }
                    }
                    self.toast(format!("deleted {key}"));
                }
                Err(e) => self.toast_err(e),
            },
        }
    }

    /// Text came back from $EDITOR.
    pub fn edited(&mut self, purpose: EditFor, original: &str, text: String) {
        match purpose {
            EditFor::Description { key } => {
                if text.trim() == original.trim() {
                    self.toast("no changes");
                } else {
                    self.toast(format!("saving {key}…"));
                    self.jobs.push(Job::SetDescription {
                        key,
                        text: text.trim_end().to_owned(),
                    });
                }
            }
            EditFor::Comment { key } => {
                self.popup = Some(Popup::Comment {
                    key,
                    text: text.trim_end().to_owned(),
                    armed: false,
                });
            }
            EditFor::CreateDescription => {
                let mut f = self.stashed_create.take().unwrap_or_default();
                f.description = text.trim_end().to_owned();
                self.popup = Some(Popup::Create(f));
            }
        }
    }

    // ---- input -------------------------------------------------------------

    pub fn paste(&mut self, s: &str) {
        let first = s.lines().next().unwrap_or("");
        match &mut self.popup {
            Some(Popup::Comment { text, .. }) => text.push_str(s),
            Some(Popup::Cmdline(line)) => line.push_str(first),
            Some(Popup::Search(se)) => se.input.push_str(first),
            Some(Popup::Input { text, .. }) => text.push_str(first),
            Some(Popup::Create(f)) => match f.focus {
                1 => f.summary.push_str(first),
                2 => f.description.push_str(s),
                _ => {}
            },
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

        if !k.modifiers.contains(KeyModifiers::CONTROL) && (self.board_key(&k) || self.home_key(&k))
        {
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
                let depth = self.stack.len();
                match self.stack.last_mut() {
                    Some(View::List(l)) if !l.marked.is_empty() => l.marked.clear(),
                    Some(View::List(l)) if !l.filter.is_empty() => l.filter.clear(),
                    _ if depth > 1 => {
                        self.stack.pop();
                    }
                    _ => {}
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
            KeyCode::Char('v') => {
                if let Some(View::List(l)) = self.stack.last_mut()
                    && let Some(key) = l.selected().map(|i| i.key.clone())
                {
                    if !l.marked.remove(&key) {
                        l.marked.insert(key);
                    }
                    self.move_by(1);
                }
            }
            KeyCode::Char('V') => {
                if let Some(View::List(l)) = self.stack.last_mut() {
                    let vis: Vec<String> = l
                        .visible()
                        .iter()
                        .map(|&i| l.issues[i].key.clone())
                        .collect();
                    if vis.iter().all(|k| l.marked.contains(k)) {
                        l.marked.clear();
                    } else {
                        l.marked.extend(vis);
                    }
                }
            }
            KeyCode::Tab => self.cycle_view(),
            KeyCode::Char('p') => {
                self.preview = !self.preview;
                self.toast(if self.preview {
                    "preview on (needs 110+ columns)"
                } else {
                    "preview off"
                });
            }
            KeyCode::Char('K') => self.rank(-1),
            KeyCode::Char('J') => self.rank(1),
            KeyCode::Char('n') => self.create_form(),
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                if let Some(View::List(l)) = self.stack.last()
                    && let Some(i) = l.selected()
                {
                    let key = i.key.clone();
                    self.push_detail(key);
                }
            }
            KeyCode::Char(
                c @ ('t' | 'c' | 'a' | 'A' | 'o' | 'y' | 'Y' | 'e' | 'E' | 'w' | 'W' | 'L' | 'D'
                | 'm' | 'B' | 'b'),
            ) => self.action(c),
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
            Some(View::Board(_) | View::Home(_)) => {}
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

    /// K/J: moves the selected issue up or down one place and ranks it there.
    fn rank(&mut self, dir: i64) {
        let Some(View::List(l)) = self.stack.last_mut() else {
            return;
        };
        if !l.filter.is_empty() {
            return self.toast("clear the filter to rank");
        }
        let (cur, n) = (l.cursor, l.issues.len());
        let other = cur as i64 + dir;
        if l.issues.get(cur).is_none() || other < 0 || other as usize >= n {
            return;
        }
        let other = other as usize;
        let key = l.issues[cur].key.clone();
        let neighbour = l.issues[other].key.clone();
        l.issues.swap(cur, other);
        l.cursor = other;
        let (before, after) = if dir < 0 {
            (Some(neighbour), None)
        } else {
            (None, Some(neighbour))
        };
        self.jobs.push(Job::Rank {
            keys: vec![key],
            before,
            after,
        });
    }

    fn action(&mut self, c: char) {
        let Some(issue) = self.selected() else {
            return self.toast("no issue selected");
        };
        let key = issue.key.clone();
        let keys = self.targets();
        match c {
            't' => {
                self.jobs.push(Job::Transitions {
                    key: keys[0].clone(),
                });
                let title = format!("move {} to", keys_label(&keys));
                self.popup = Some(Popup::Picker(
                    Picker::new(title, PickKind::Transition { keys }).loading(),
                ));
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
                    fixed.push(PickItem::new("me", &me.display_name, &me.account_id));
                }
                fixed.push(PickItem::new("unassigned", "remove the assignee", ""));
                let mut p = Picker::new(
                    format!("assign {} (type a name)", keys_label(&keys)),
                    PickKind::Assign { keys },
                );
                p.fixed = fixed;
                p.remote = Some(Remote::Assignable {
                    project: Self::project_of(&key),
                });
                self.popup = Some(Popup::Picker(p));
            }
            'A' => match &self.me {
                Some(me) => {
                    let account = Some(me.account_id.clone());
                    self.jobs.push(Job::Assign {
                        keys,
                        account,
                        label: "me".into(),
                    });
                    self.clear_marks();
                }
                None => self.toast_err("your account is still loading; try again"),
            },
            'e' => {
                let items = vec![
                    PickItem::new("summary", &issue.fields.summary, "summary"),
                    PickItem::new("priority", issue.priority(), "priority"),
                    PickItem::new("labels", issue.fields.labels.join(" "), "labels"),
                    PickItem::new("description", "in $EDITOR", "description"),
                    PickItem::new("assignee", issue.assignee(), "assignee"),
                ];
                let p = Picker::new(format!("edit {key}"), PickKind::EditField { key })
                    .with_items(items);
                self.popup = Some(Popup::Picker(p));
            }
            'E' => self.edit_description(&issue),
            'w' => {
                self.popup = Some(Popup::Input {
                    title: format!("log work on {key} (e.g. 1h 30m reviewed PR)"),
                    text: String::new(),
                    purpose: InputFor::Worklog { key },
                })
            }
            'W' => match &self.me {
                Some(me) => {
                    let watching = issue.fields.watches.as_ref().is_some_and(|w| w.is_watching);
                    self.jobs.push(Job::Watch {
                        keys,
                        account: me.account_id.clone(),
                        watch: !watching,
                    });
                    self.clear_marks();
                }
                None => self.toast_err("your account is still loading; try again"),
            },
            'L' => {
                self.jobs.push(Job::LinkTypes);
                self.popup = Some(Popup::Picker(
                    Picker::new(format!("{key} …"), PickKind::LinkType { key }).loading(),
                ));
            }
            'D' => {
                self.popup = Some(Popup::Confirm {
                    text: format!(
                        "Delete {key}? This cannot be undone. y deletes, any other key cancels."
                    ),
                    job: Job::Delete { key },
                })
            }
            'm' => {
                let project = Self::project_of(&key);
                match self.cfg.board_id(&project) {
                    Some(board) => {
                        self.jobs.push(Job::Sprints { board });
                        let p = Picker::new(format!("move {} to sprint", keys_label(&keys)), PickKind::Sprint { keys });
                        self.popup = Some(Popup::Picker(p.loading()));
                    }
                    None => self.toast_err(format!("no board for {project}: add `board: {{id: N}}` under the project in the config")),
                }
            }
            'B' => {
                self.toast(format!("moving {} to the backlog…", keys_label(&keys)));
                self.jobs.push(Job::MoveToBacklog { keys });
                self.clear_marks();
            }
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
            'b' => {
                let name = branch_name(&key, &issue.fields.summary, issue.kind());
                self.toast(format!("copied {name}"));
                self.effects.push(Effect::Copy(name));
            }
            _ => {}
        }
    }

    fn edit_description(&mut self, issue: &Issue) {
        let key = issue.key.clone();
        // Lists don't fetch descriptions; the detail view has it already.
        let loaded = matches!(self.stack.last(), Some(View::Detail(d)) if d.issue.is_some());
        if loaded {
            let text = issue
                .fields
                .description
                .as_ref()
                .map(|d| crate::jira::adf::to_lines(d).join("\n"))
                .unwrap_or_default();
            self.effects.push(Effect::Editor {
                purpose: EditFor::Description { key },
                text,
            });
        } else {
            self.jobs.push(Job::DescriptionForEdit { key });
        }
    }

    fn create_form(&mut self) {
        if self.project.is_empty() {
            return self.toast_err("no project selected: switch with ctrl+p");
        }
        self.jobs.push(Job::IssueTypes {
            project: self.project.clone(),
        });
        self.popup = Some(Popup::Create(CreateForm {
            project: self.project.clone(),
            focus: 1,
            loading: true,
            ..Default::default()
        }));
    }

    fn user_picker(&mut self, query: &str) {
        let mut p = Picker::new("issues assigned to (type a name)", PickKind::User);
        p.remote = Some(Remote::Users);
        p.query = query.to_owned();
        self.popup = Some(Popup::Picker(p));
        self.picker_changed();
    }

    fn switch_project(&mut self, key: String) {
        let key = key.to_uppercase();
        if key != self.project {
            self.prev_project = Some(std::mem::replace(&mut self.project, key));
        }
        // Stay on the same kind of view in the new project.
        match self.stack.first() {
            Some(View::Home(_)) => self.open_home(),
            Some(View::Board(_)) if self.cfg.board_id(&self.project).is_some() => self.open_board(),
            first => {
                let name = match first {
                    Some(View::List(l)) if jql::BUILTIN.contains(&l.spec.name.as_str()) => {
                        l.spec.name.clone()
                    }
                    _ => "issues".into(),
                };
                let spec = jql::builtin(&name, &self.project).expect("builtin");
                self.replace(spec);
            }
        }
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
            Popup::Help | Popup::Stats { .. } => {} // any key closes
            Popup::Leader => {
                if let KeyCode::Char(c) = k.code
                    && let Some((_, _, cmd)) = LEADER.iter().find(|(key, _, _)| *key == c)
                {
                    self.exec(cmd);
                }
            }
            Popup::Confirm { job, .. } => {
                if matches!(k.code, KeyCode::Char('y' | 'Y')) {
                    self.jobs.push(job);
                } else {
                    self.toast("cancelled");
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
            Popup::Input {
                title,
                mut text,
                purpose,
            } => match k.code {
                KeyCode::Esc => {}
                KeyCode::Enter => {
                    if let Err(e) = self.submit_input(purpose.clone(), text.trim()) {
                        self.toast_err(e);
                        self.popup = Some(Popup::Input {
                            title,
                            text,
                            purpose,
                        });
                    }
                }
                KeyCode::Backspace => {
                    text.pop();
                    self.popup = Some(Popup::Input {
                        title,
                        text,
                        purpose,
                    });
                }
                _ => {
                    if let Some(c) = plain_char(&k) {
                        text.push(c);
                    }
                    self.popup = Some(Popup::Input {
                        title,
                        text,
                        purpose,
                    });
                }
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
                if ctrl(&k, 'e') {
                    self.effects.push(Effect::Editor {
                        purpose: EditFor::Comment { key },
                        text,
                    });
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
                    _ => {
                        if let Some(c) = plain_char(&k) {
                            text.push(c);
                        }
                        self.popup = Some(Popup::Comment {
                            key,
                            text,
                            armed: false,
                        });
                    }
                }
            }
            Popup::Create(mut f) => {
                if ctrl(&k, 's') {
                    if f.loading || f.types.is_empty() {
                        self.toast_err("issue types are still loading");
                    } else if f.summary.trim().is_empty() {
                        self.toast_err("a summary is required");
                    } else {
                        self.jobs.push(Job::Create {
                            project: f.project.clone(),
                            kind: f.types[f.kind].clone(),
                            summary: f.summary.trim().to_owned(),
                            description: f.description.clone(),
                        });
                        self.toast(format!("creating in {}…", f.project));
                        self.stashed_create = Some(f);
                        return;
                    }
                    self.popup = Some(Popup::Create(f));
                    return;
                }
                if ctrl(&k, 'e') {
                    let text = f.description.clone();
                    self.stashed_create = Some(f);
                    self.effects.push(Effect::Editor {
                        purpose: EditFor::CreateDescription,
                        text,
                    });
                    return;
                }
                match k.code {
                    KeyCode::Esc => return,
                    KeyCode::Tab => f.focus = (f.focus + 1) % 3,
                    KeyCode::BackTab => f.focus = (f.focus + 2) % 3,
                    KeyCode::Left if f.focus == 0 && !f.types.is_empty() => {
                        f.kind = (f.kind + f.types.len() - 1) % f.types.len()
                    }
                    KeyCode::Right if f.focus == 0 && !f.types.is_empty() => {
                        f.kind = (f.kind + 1) % f.types.len()
                    }
                    KeyCode::Enter if f.focus < 2 => f.focus += 1,
                    KeyCode::Enter => f.description.push('\n'),
                    KeyCode::Backspace => {
                        match f.focus {
                            1 => f.summary.pop(),
                            2 => f.description.pop(),
                            _ => None,
                        };
                    }
                    _ => {
                        if let Some(c) = plain_char(&k) {
                            match f.focus {
                                1 => f.summary.push(c),
                                2 => f.description.push(c),
                                _ => {}
                            }
                        }
                    }
                }
                self.popup = Some(Popup::Create(f));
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
                    _ => {
                        if let Some(c) = plain_char(&k) {
                            p.query.push(c);
                            self.popup = Some(Popup::Picker(p));
                            return self.picker_changed();
                        }
                    }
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
                    let spec = ListSpec::new(
                        "search",
                        format!("Search: {text}"),
                        jql::text_search(&self.project, &text),
                    );
                    return self.push_list(spec);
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
                    _ => {
                        let typed = plain_char(&k);
                        if let Some(c) = typed {
                            s.input.push(c);
                        }
                        self.popup = Some(Popup::Search(s));
                        if typed.is_some() {
                            self.search_changed();
                        }
                    }
                }
            }
        }
    }

    fn submit_input(&mut self, purpose: InputFor, text: &str) -> Result<(), String> {
        match purpose {
            InputFor::Summary { key } => {
                if text.is_empty() {
                    return Err("a summary is required".into());
                }
                self.jobs.push(Job::Edit {
                    key,
                    fields: json!({ "summary": text }),
                    what: "summary".into(),
                });
            }
            InputFor::Labels { key } => {
                let labels: Vec<&str> = text.split([' ', ',']).filter(|l| !l.is_empty()).collect();
                self.jobs.push(Job::Edit {
                    key,
                    fields: json!({ "labels": labels }),
                    what: "labels".into(),
                });
            }
            InputFor::Worklog { key } => {
                let (spent, comment) = parse_worklog(text)?;
                self.jobs.push(Job::Worklog {
                    key,
                    spent,
                    comment,
                });
            }
            InputFor::LinkTarget {
                key,
                type_name,
                outward,
                verb,
            } => {
                let other = text.to_uppercase();
                let other = if other.chars().all(|c| c.is_ascii_digit()) && !other.is_empty() {
                    format!("{}-{other}", Self::project_of(&key))
                } else {
                    other
                };
                if !jql::is_issue_key(&other) {
                    return Err(format!("not an issue key: {other}"));
                }
                // Jira reads a link as "<outwardIssue> <outward> <inwardIssue>".
                let (inward, outward_key) = if outward {
                    (other.clone(), key.clone())
                } else {
                    (key.clone(), other.clone())
                };
                self.jobs.push(Job::Link {
                    inward,
                    outward: outward_key,
                    type_name,
                    label: format!("{key} {verb} {other}"),
                });
            }
        }
        Ok(())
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
            PickKind::Transition { keys } => {
                self.toast(format!("moving {}…", keys_label(&keys)));
                self.jobs.push(Job::Transition {
                    keys,
                    id: it.value,
                    name: it.label,
                });
                self.clear_marks();
            }
            PickKind::Assign { keys } => {
                let (account, label) = if it.value.is_empty() {
                    (None, "nobody".into())
                } else {
                    (Some(it.value), it.label)
                };
                self.jobs.push(Job::Assign {
                    keys,
                    account,
                    label,
                });
                self.clear_marks();
            }
            PickKind::User => self.replace(jql::user_list(&it.value, &it.label)),
            PickKind::Project => self.switch_project(it.value),
            PickKind::Theme => self.set_theme(&it.value),
            PickKind::EditField { key } => {
                let issue = self.selected().unwrap_or_default();
                match it.value.as_str() {
                    "summary" => {
                        self.popup = Some(Popup::Input {
                            title: format!("summary of {key}"),
                            text: issue.fields.summary.clone(),
                            purpose: InputFor::Summary { key },
                        })
                    }
                    "labels" => {
                        self.popup = Some(Popup::Input {
                            title: format!("labels of {key} (space or comma separated)"),
                            text: issue.fields.labels.join(" "),
                            purpose: InputFor::Labels { key },
                        })
                    }
                    "priority" => {
                        let items = PRIORITIES
                            .iter()
                            .map(|p| PickItem::new(*p, "", *p))
                            .collect();
                        let p =
                            Picker::new(format!("priority of {key}"), PickKind::Priority { key })
                                .with_items(items);
                        self.popup = Some(Popup::Picker(p));
                    }
                    "description" => self.edit_description(&issue),
                    "assignee" => self.action('a'),
                    _ => {}
                }
            }
            PickKind::Priority { key } => {
                self.jobs.push(Job::Edit {
                    key,
                    fields: json!({ "priority": { "name": it.value } }),
                    what: "priority".into(),
                });
            }
            PickKind::LinkType { key } => {
                let (dir, name) = it
                    .value
                    .split_once('|')
                    .unwrap_or(("out", it.value.as_str()));
                self.popup = Some(Popup::Input {
                    title: format!("{key} {} … (issue key)", it.label),
                    text: String::new(),
                    purpose: InputFor::LinkTarget {
                        key,
                        type_name: name.to_owned(),
                        outward: dir == "out",
                        verb: it.label,
                    },
                });
            }
            PickKind::Sprint { keys } => match it.value.parse() {
                Ok(sprint) => {
                    self.toast(format!("moving {} to {}…", keys_label(&keys), it.label));
                    self.jobs.push(Job::MoveToSprint {
                        keys,
                        sprint,
                        name: it.label,
                    });
                    self.clear_marks();
                }
                Err(_) => self.toast_err("bad sprint id"),
            },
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
            "new" | "create" => self.create_form(),
            "project" | "p" | "proj" => {
                if arg.is_empty() {
                    self.project_picker();
                } else if arg == "-" {
                    self.previous_project();
                } else {
                    let key = self.cfg.resolve_project(arg);
                    self.switch_project(key);
                }
            }
            "open" if jql::is_issue_key(&arg.to_uppercase()) => {
                self.effects
                    .push(Effect::Open(self.cfg.browse_url(&arg.to_uppercase())));
            }
            "home" | "dash" | "dashboard" | "work" => {
                self.cycle = 0;
                self.open_home();
            }
            "board" | "kanban" | "b" => {
                self.cycle = 2;
                self.open_board();
            }
            "epic" if !arg.is_empty() => {
                self.push_list(jql::epic_children(&arg.to_uppercase(), self.cfg.is_cloud()))
            }
            "save" => self.save_query(arg),
            "theme" if arg.is_empty() => self.theme_picker(),
            "theme" => self.set_theme(arg),
            "export" | "x" => self.export(arg),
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

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn worklog_needs_a_leading_duration() {
        assert_eq!(
            parse_worklog("1h 30m reviewed PR"),
            Ok(("1h 30m".into(), "reviewed PR".into()))
        );
        assert_eq!(parse_worklog("2h"), Ok(("2h".into(), String::new())));
        assert_eq!(
            parse_worklog("1.5d spike"),
            Ok(("1.5d".into(), "spike".into()))
        );
        assert_eq!(parse_worklog("1h30m x"), Ok(("1h30m".into(), "x".into())));
        assert!(parse_worklog("soon").is_err());
        assert!(parse_worklog("2hours").is_err());
    }

    #[test]
    fn branch_names_match_jt() {
        assert_eq!(
            branch_name("data-12", "Add retry to the loader!", "Story"),
            "feat/DATA-12-add-retry-to-the-loader"
        );
        assert_eq!(
            branch_name("DATA-3", "Nightly job fails", "Bug"),
            "fix/DATA-3-nightly-job-fails"
        );
        assert_eq!(
            branch_name(
                "A-1",
                "A very long summary that goes on and on beyond forty characters",
                "Task"
            ),
            "feat/A-1-a-very-long-summary-that-goes-on-and-on"
        );
        assert_eq!(branch_name("A-1", "!!!", "Task"), "feat/A-1");
    }
}
