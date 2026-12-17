//! Board, home dashboard, epics progress, export, themes and watch
//! notifications: the views and commands ported from jt's board.go, home.go
//! and extras.go. A child of `app`, so it shares App's private state.

use std::collections::BTreeMap;
use std::time::Instant;

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use super::{App, PickItem, PickKind, Picker, Popup, View};
use crate::jira::jql::{self, ListSpec};
use crate::jira::{BoardConfig, Issue, Sprint};
use crate::tui::{BoardData, Effect, Job, theme};

// ---- board -------------------------------------------------------------------

pub struct BoardColumnView {
    pub name: String,
    pub statuses: Vec<String>,
    pub issues: Vec<Issue>,
    pub offset: usize,
}

pub struct BoardView {
    pub seq: u64,
    pub board: u64,
    pub cfg: Option<BoardConfig>,
    pub sprints: Vec<Sprint>,
    pub sprint: usize,
    pub columns: Vec<BoardColumnView>,
    /// Issues whose status is in no column.
    pub unmapped: usize,
    pub col: usize,
    pub row: usize,
    pub loading: bool,
    pub error: Option<String>,
}

impl BoardView {
    pub fn title(&self) -> String {
        if let Some(s) = self.sprints.get(self.sprint) {
            return s.name.clone();
        }
        self.cfg
            .as_ref()
            .map_or_else(|| "board".into(), |c| c.name.clone())
    }

    pub fn selected(&self) -> Option<&Issue> {
        self.columns.get(self.col)?.issues.get(self.row)
    }

    fn clamp(&mut self) {
        self.col = self.col.min(self.columns.len().saturating_sub(1));
        let n = self.columns.get(self.col).map_or(0, |c| c.issues.len());
        self.row = self.row.min(n.saturating_sub(1));
    }

    /// Sorts issues into columns by status id, keeping the selected card.
    fn group(&mut self, cfg: &BoardConfig, issues: Vec<Issue>) {
        let keep = self.selected().map(|i| i.key.clone());
        self.columns = cfg
            .columns
            .iter()
            .map(|c| BoardColumnView {
                name: c.name.clone(),
                statuses: c.statuses.clone(),
                issues: Vec::new(),
                offset: 0,
            })
            .collect();
        self.unmapped = 0;
        for is in issues {
            let id = is
                .fields
                .status
                .as_ref()
                .map_or("", |s| s.id.as_str())
                .to_owned();
            match self.columns.iter_mut().find(|c| c.statuses.contains(&id)) {
                Some(c) => c.issues.push(is),
                None => self.unmapped += 1,
            }
        }
        if let Some(k) = keep {
            for (ci, c) in self.columns.iter().enumerate() {
                if let Some(ri) = c.issues.iter().position(|i| i.key == k) {
                    (self.col, self.row) = (ci, ri);
                }
            }
        }
        self.clamp();
    }

    /// (done, total): the last column counts as done, like jt.
    pub fn progress(&self) -> (usize, usize) {
        let last = self.columns.len().saturating_sub(1);
        self.columns
            .iter()
            .enumerate()
            .fold((0, 0), |(d, t), (i, c)| {
                let done = c
                    .issues
                    .iter()
                    .filter(|is| i == last || is.status_category() == "done")
                    .count();
                (d + done, t + c.issues.len())
            })
    }
}

// ---- home --------------------------------------------------------------------

pub struct HomeSection {
    pub title: String,
    pub jql: String,
    pub limit: u32,
    pub issues: Vec<Issue>,
    pub more: bool,
    pub loading: bool,
    pub error: Option<String>,
}

pub struct HomeView {
    pub seq: u64,
    pub sections: Vec<HomeSection>,
    /// Index into the flattened rows of all sections.
    pub cursor: usize,
}

impl HomeView {
    /// (section, issue) for every row, in screen order.
    pub fn rows(&self) -> Vec<(usize, usize)> {
        self.sections
            .iter()
            .enumerate()
            .flat_map(|(s, sec)| (0..sec.issues.len()).map(move |i| (s, i)))
            .collect()
    }

    pub fn selected(&self) -> Option<&Issue> {
        let (s, i) = *self.rows().get(self.cursor)?;
        self.sections[s].issues.get(i)
    }

    /// Moves to the first row of the next (or this/previous) section.
    fn jump(&mut self, forward: bool) {
        let rows = self.rows();
        let Some(&(cur, _)) = rows.get(self.cursor) else {
            return;
        };
        if forward {
            if let Some(i) = rows.iter().position(|r| r.0 > cur) {
                self.cursor = i;
            }
            return;
        }
        let start = rows.iter().position(|r| r.0 == cur).unwrap_or(0);
        self.cursor = if start != self.cursor || start == 0 {
            start
        } else {
            let prev = rows[start - 1].0;
            rows.iter().position(|r| r.0 == prev).unwrap_or(0)
        };
    }
}

/// jt's "My work" dashboard.
fn home_sections(project: &str) -> Vec<HomeSection> {
    let reported = if project.is_empty() {
        "reporter = currentUser() AND resolution = Unresolved ORDER BY updated DESC".to_owned()
    } else {
        format!(
            "project = {} AND reporter = currentUser() AND resolution = Unresolved ORDER BY updated DESC",
            jql::quote(project)
        )
    };
    [
        ("In progress", r#"assignee = currentUser() AND statusCategory = "In Progress" ORDER BY updated DESC"#.to_owned(), 8),
        (
            "Up next",
            r#"assignee = currentUser() AND statusCategory = "To Do" AND resolution = Unresolved ORDER BY priority DESC, updated DESC"#.to_owned(),
            8,
        ),
        (
            "Due this week",
            "assignee = currentUser() AND resolution = Unresolved AND due <= endOfWeek() ORDER BY due ASC".to_owned(),
            5,
        ),
        (
            "Watching · updated in the last 2 days",
            "watcher = currentUser() AND assignee != currentUser() AND updated >= -2d ORDER BY updated DESC".to_owned(),
            6,
        ),
        ("Reported by me · open", reported, 5),
    ]
    .into_iter()
    .map(|(title, jql, limit)| HomeSection {
        title: title.into(),
        jql,
        limit,
        issues: Vec::new(),
        more: false,
        loading: true,
        error: None,
    })
    .collect()
}

/// The views `tab` cycles through, as in jt.
const CYCLE: &[&str] = &["home", "issues", "board", "sprint", "backlog", "recent"];

/// Popups showing board statistics: (title, rows of (name, done, total)).
pub type StatsSections = Vec<(String, Vec<(String, usize, usize)>)>;

fn tally(board: &BoardView, key: impl Fn(&Issue) -> String) -> Vec<(String, usize, usize)> {
    let last = board.columns.len().saturating_sub(1);
    let mut m: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (ci, c) in board.columns.iter().enumerate() {
        for is in &c.issues {
            let e = m.entry(key(is)).or_default();
            e.1 += 1;
            if ci == last || is.status_category() == "done" {
                e.0 += 1;
            }
        }
    }
    let mut v: Vec<_> = m.into_iter().map(|(k, (d, t))| (k, d, t)).collect();
    v.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    v
}

// ---- export ------------------------------------------------------------------

const EXPORT_HEADER: [&str; 7] = [
    "Key", "Type", "Status", "Priority", "Assignee", "Summary", "Updated",
];

fn export_row(i: &Issue) -> [String; 7] {
    [
        i.key.clone(),
        i.kind().to_owned(),
        i.status().to_owned(),
        i.priority().to_owned(),
        i.assignee().to_owned(),
        i.fields.summary.clone(),
        i.fields.updated.clone().unwrap_or_default(),
    ]
}

pub fn to_csv(issues: &[Issue]) -> String {
    let cell = |s: &str| {
        if s.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_owned()
        }
    };
    let mut out = EXPORT_HEADER.join(",") + "\n";
    for i in issues {
        out += &export_row(i)
            .iter()
            .map(|c| cell(c))
            .collect::<Vec<_>>()
            .join(",");
        out.push('\n');
    }
    out
}

pub fn to_markdown(issues: &[Issue]) -> String {
    let cell = |s: &str| s.replace('|', "\\|").replace(['\n', '\r'], " ");
    let mut out = format!(
        "| {} |\n|{}\n",
        EXPORT_HEADER.join(" | "),
        " --- |".repeat(EXPORT_HEADER.len())
    );
    for i in issues {
        out += &format!(
            "| {} |\n",
            export_row(i)
                .iter()
                .map(|c| cell(c))
                .collect::<Vec<_>>()
                .join(" | ")
        );
    }
    out
}

/// UTC "YYYYMMDD-HHMM" for default export names.
fn stamp(unix: i64) -> String {
    let (days, secs) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}",
        secs / 3600,
        secs % 3600 / 60
    )
}

impl App {
    // ---- opening views -------------------------------------------------------

    pub(super) fn open_home(&mut self) {
        let seq = self.id();
        let sections = home_sections(&self.project);
        for (idx, s) in sections.iter().enumerate() {
            self.jobs.push(Job::HomeSection {
                seq,
                idx,
                jql: s.jql.clone(),
                limit: s.limit,
            });
        }
        self.stack = vec![View::Home(HomeView {
            seq,
            sections,
            cursor: 0,
        })];
    }

    pub(super) fn open_board(&mut self) {
        let Some(board) = self.cfg.board_id(&self.project) else {
            return self.toast_err(format!(
                "no board for {}: run `rjira boards` and add `board: {{id: N}}` under the project in the config",
                self.project
            ));
        };
        let seq = self.id();
        self.jobs.push(Job::Board {
            seq,
            board,
            sprint: 0,
        });
        self.stack = vec![View::Board(BoardView {
            seq,
            board,
            cfg: None,
            sprints: Vec::new(),
            sprint: 0,
            columns: Vec::new(),
            unmapped: 0,
            col: 0,
            row: 0,
            loading: true,
            error: None,
        })];
    }

    /// Reloads a board view (optionally on another sprint).
    pub(super) fn reload_board(&mut self, sprint: Option<usize>) {
        let seq = self.id();
        let mut job = None;
        for v in &mut self.stack {
            if let View::Board(b) = v {
                b.seq = seq;
                b.loading = true;
                job = Some(Job::Board {
                    seq,
                    board: b.board,
                    sprint: sprint.unwrap_or(b.sprint),
                });
            }
        }
        self.jobs.extend(job);
    }

    pub(super) fn reload_home(&mut self) {
        let seq = self.id();
        let mut jobs = Vec::new();
        for v in &mut self.stack {
            if let View::Home(h) = v {
                h.seq = seq;
                for (idx, s) in h.sections.iter_mut().enumerate() {
                    s.loading = true;
                    jobs.push(Job::HomeSection {
                        seq,
                        idx,
                        jql: s.jql.clone(),
                        limit: s.limit,
                    });
                }
            }
        }
        self.jobs.extend(jobs);
    }

    pub(super) fn cycle_view(&mut self) {
        let has_board = self.cfg.board_id(&self.project).is_some();
        for _ in 0..CYCLE.len() {
            self.cycle = (self.cycle + 1) % CYCLE.len();
            if CYCLE[self.cycle] != "board" || has_board {
                break;
            }
        }
        self.exec(CYCLE[self.cycle]);
    }

    // ---- keys ----------------------------------------------------------------

    /// Board keys; false when the key isn't the board's, so the app handles it.
    pub(super) fn board_key(&mut self, k: &KeyEvent) -> bool {
        let Some(View::Board(b)) = self.stack.last_mut() else {
            return false;
        };
        match k.code {
            KeyCode::Char('h') | KeyCode::Left => {
                b.col = b.col.saturating_sub(1);
                b.clamp();
            }
            KeyCode::Char('l') | KeyCode::Right => {
                b.col += 1;
                b.clamp();
            }
            KeyCode::Char('j') | KeyCode::Down => {
                b.row += 1;
                b.clamp();
            }
            KeyCode::Char('k') | KeyCode::Up => b.row = b.row.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => b.row = 0,
            KeyCode::Char('G') | KeyCode::End => {
                b.row = usize::MAX;
                b.clamp();
            }
            KeyCode::Char('H') => self.move_card(-1),
            KeyCode::Char('L') => self.move_card(1),
            KeyCode::Char('[') if b.sprint > 0 => {
                let s = b.sprint - 1;
                self.reload_board(Some(s));
            }
            KeyCode::Char(']') if b.sprint + 1 < b.sprints.len() => {
                let s = b.sprint + 1;
                self.reload_board(Some(s));
            }
            KeyCode::Char('S') => {
                let title = b.title();
                let cols = b
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let n = c.issues.len();
                        (
                            c.name.clone(),
                            if i + 1 == b.columns.len() { n } else { 0 },
                            n,
                        )
                    })
                    .collect();
                let sections = vec![
                    ("By column".to_owned(), cols),
                    ("By type".to_owned(), tally(b, |i| i.kind().to_owned())),
                    (
                        "By assignee".to_owned(),
                        tally(b, |i| {
                            let a = i.assignee();
                            if a.is_empty() {
                                "–".into()
                            } else {
                                a.to_owned()
                            }
                        }),
                    ),
                ];
                let (done, total) = b.progress();
                self.popup = Some(Popup::Stats {
                    title,
                    sections,
                    done,
                    total,
                });
            }
            KeyCode::Enter => {
                if let Some(key) = b.selected().map(|i| i.key.clone()) {
                    self.push_detail(key);
                }
            }
            _ => return false,
        }
        true
    }

    /// H/L: moves the card on screen at once, then transitions it. A failure
    /// reloads the board, which undoes the move.
    fn move_card(&mut self, dir: i64) {
        let Some(View::Board(b)) = self.stack.last_mut() else {
            return;
        };
        let to = b.col as i64 + dir;
        if b.selected().is_none() || to < 0 || to as usize >= b.columns.len() {
            return;
        }
        let to = to as usize;
        let card = b.columns[b.col].issues.remove(b.row);
        let key = card.key.clone();
        b.columns[to].issues.insert(0, card);
        (b.col, b.row) = (to, 0);
        let (statuses, column) = (b.columns[to].statuses.clone(), b.columns[to].name.clone());
        self.toast(format!("moving {key} to {column}…"));
        self.jobs.push(Job::MoveCard {
            key,
            statuses,
            column,
        });
    }

    pub(super) fn home_key(&mut self, k: &KeyEvent) -> bool {
        let Some(View::Home(h)) = self.stack.last_mut() else {
            return false;
        };
        let n = h.rows().len();
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => {
                h.cursor = (h.cursor + 1).min(n.saturating_sub(1))
            }
            KeyCode::Char('k') | KeyCode::Up => h.cursor = h.cursor.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => h.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => h.cursor = n.saturating_sub(1),
            KeyCode::Char(']') => h.jump(true),
            KeyCode::Char('[') => h.jump(false),
            KeyCode::Char('O') => {
                let s = h.rows().get(h.cursor).map_or(0, |r| r.0);
                let sec = &h.sections[s];
                let spec = ListSpec::new("query", sec.title.clone(), sec.jql.clone());
                self.push_list(spec);
            }
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                if let Some(key) = h.selected().map(|i| i.key.clone()) {
                    self.push_detail(key);
                }
            }
            _ => return false,
        }
        true
    }

    // ---- results -------------------------------------------------------------

    pub(super) fn handle_board(&mut self, seq: u64, data: Result<BoardData, String>) {
        let mut err = None;
        for v in &mut self.stack {
            if let View::Board(b) = v
                && b.seq == seq
            {
                b.loading = false;
                match &data {
                    Ok(d) => {
                        b.error = None;
                        b.sprints = d.sprints.clone();
                        b.sprint = d.sprint;
                        b.group(&d.cfg, d.issues.clone());
                        b.cfg = Some(d.cfg.clone());
                    }
                    Err(e) => {
                        b.error = Some(e.clone());
                        err = Some(e.clone());
                    }
                }
            }
        }
        if let Some(e) = err {
            self.toast_err(e);
        }
    }

    pub(super) fn handle_home(
        &mut self,
        seq: u64,
        idx: usize,
        page: Result<crate::jira::SearchPage, String>,
    ) {
        for v in &mut self.stack {
            if let View::Home(h) = v
                && h.seq == seq
                && let Some(s) = h.sections.get_mut(idx)
            {
                s.loading = false;
                match &page {
                    Ok(p) => {
                        s.issues = p.issues.clone();
                        s.more = p.has_more();
                        s.error = None;
                    }
                    Err(e) => s.error = Some(e.clone()),
                }
                h.cursor = h.cursor.min(h.rows().len().saturating_sub(1));
            }
        }
    }

    /// Queues child counts for epics, six jobs at most (jt's parallelism).
    pub(super) fn queue_epic_progress(&mut self, list: u64, keys: Vec<String>) {
        if keys.is_empty() {
            return;
        }
        let per = keys.len().div_ceil(6);
        for chunk in keys.chunks(per) {
            self.jobs.push(Job::EpicProgress {
                list,
                keys: chunk.to_vec(),
            });
        }
    }

    pub(super) fn handle_epic_progress(&mut self, list: u64, progress: Vec<(String, (u32, u32))>) {
        for v in &mut self.stack {
            if let View::List(l) = v
                && l.id == list
            {
                l.progress.extend(progress.iter().cloned());
            }
        }
    }

    // ---- notifications -------------------------------------------------------

    /// Starts a poll when the interval has passed; called from tick().
    pub(super) fn maybe_poll(&mut self) {
        if self.watch_every.is_zero() || self.watch_pending || Instant::now() < self.watch_next {
            return;
        }
        // Overlap polls so an update between two of them never slips through.
        let mins = (self.watch_every.as_secs() / 60 * 2).max(2);
        self.watch_pending = true;
        self.jobs.push(Job::PollWatched {
            jql: format!(
                "(watcher = currentUser() OR assignee = currentUser()) AND updated >= -{mins}m ORDER BY updated DESC"
            ),
        });
    }

    /// The first poll only records what was seen, so starting rjira never
    /// floods toasts; later ones report issues whose `updated` changed.
    pub(super) fn handle_watched(&mut self, r: Result<Vec<Issue>, String>) {
        self.watch_pending = false;
        self.watch_next = Instant::now() + self.watch_every;
        let Ok(issues) = r else { return }; // transient; try next time
        let mut fresh = Vec::new();
        for i in issues {
            let updated = i.fields.updated.clone().unwrap_or_default();
            let prev = self.watch_seen.insert(i.key.clone(), updated.clone());
            if self.watch_primed && prev.as_deref() != Some(updated.as_str()) {
                fresh.push(i);
            }
        }
        self.watch_primed = true;
        let Some(first) = fresh.first() else { return };
        let text = if fresh.len() == 1 {
            format!("{} updated · {}", first.key, first.fields.summary)
        } else {
            format!("{} watched issues updated ({}, …)", fresh.len(), first.key)
        };
        self.toast(text);
        if self.cfg.tui.bell {
            self.effects.push(Effect::Bell);
        }
        self.refresh();
    }

    // ---- commands --------------------------------------------------------------

    /// Issues of the top view, for :export.
    fn exportable(&self) -> Option<(String, Vec<Issue>)> {
        match self.stack.last()? {
            View::List(l) => Some((
                l.spec.name.clone(),
                l.visible().iter().map(|&i| l.issues[i].clone()).collect(),
            )),
            View::Board(b) => Some((
                "board".into(),
                b.columns.iter().flat_map(|c| c.issues.clone()).collect(),
            )),
            View::Home(h) => Some((
                "home".into(),
                h.sections.iter().flat_map(|s| s.issues.clone()).collect(),
            )),
            View::Detail(_) => None,
        }
    }

    /// `:export [csv|md] [path]` or `:export path.ext`.
    pub(super) fn export(&mut self, arg: &str) {
        let Some((name, issues)) = self.exportable() else {
            return self.toast_err("nothing to export in this view");
        };
        let (mut format, mut path) = arg
            .split_once(' ')
            .map_or((arg.trim(), ""), |(f, p)| (f.trim(), p.trim()));
        if format.is_empty() {
            format = "csv";
        } else if format.contains('.') {
            path = format;
            format = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
        }
        let format = if format == "markdown" { "md" } else { format };
        let text = match format {
            "csv" => to_csv(&issues),
            "md" => to_markdown(&issues),
            other => {
                return self.toast_err(format!("export format must be csv or md, got {other:?}"));
            }
        };
        let path = if path.is_empty() {
            format!("rjira-{name}-{}.{format}", stamp(crate::tui::now_unix()))
        } else {
            path.to_owned()
        };
        match std::fs::write(&path, text) {
            Ok(()) => {
                let abs =
                    std::fs::canonicalize(&path).map_or(path.clone(), |p| p.display().to_string());
                self.toast(format!("exported {} issues to {abs}", issues.len()));
            }
            Err(e) => self.toast_err(format!("cannot write {path}: {e}")),
        }
    }

    /// Saves config changes when running for real; tests keep them in memory.
    fn persist(&mut self, what: &str) {
        if !self.persist {
            return self.toast(format!("{what} (not saved: test mode)"));
        }
        match self.cfg.save() {
            Ok(_) => self.toast(what.to_owned()),
            Err(e) => self.toast_err(format!("{what}, but saving the config failed: {e:#}")),
        }
    }

    pub(super) fn save_query(&mut self, name: &str) {
        let Some(View::List(l)) = self.stack.last() else {
            return self.toast_err("open a list to save its query");
        };
        if name.is_empty() || name.contains(char::is_whitespace) {
            return self.toast_err("usage: :save NAME (one word)");
        }
        let q = l.spec.jql.clone();
        self.cfg.saved_queries.insert(name.to_owned(), q);
        self.persist(&format!(
            "saved query {name}: use :{name} or *{name} in search"
        ));
    }

    pub(super) fn set_theme(&mut self, name: &str) {
        if !theme::set(name) {
            return self.toast_err(format!(
                "unknown theme {name:?} (have: {})",
                theme::names().join(", ")
            ));
        }
        self.cfg.theme = theme::pal().name.to_owned();
        self.persist(&format!("theme {}", theme::pal().name));
    }

    pub(super) fn theme_picker(&mut self) {
        let items = theme::names()
            .into_iter()
            .map(|n| {
                PickItem::new(
                    n,
                    if n == theme::pal().name {
                        "current"
                    } else {
                        ""
                    },
                    n,
                )
            })
            .collect();
        self.popup = Some(Popup::Picker(
            Picker::new("theme", PickKind::Theme).with_items(items),
        ));
    }

    /// ctrl+p: saved projects at once, then every project the account can see.
    pub(super) fn project_picker(&mut self) {
        let mut fixed: Vec<PickItem> = self
            .cfg
            .projects
            .iter()
            .filter(|(_, p)| !p.project.key.is_empty())
            .map(|(name, p)| {
                PickItem::new(&p.project.key, format!("saved as {name}"), &p.project.key)
            })
            .collect();
        // With my_projects set, offer only those and never list the site.
        let scope = self.cfg.scope();
        if !scope.is_empty() {
            fixed.retain(|f| scope.contains(&f.value));
            for k in &scope {
                if !fixed.iter().any(|f| &f.value == k) {
                    fixed.push(PickItem::new(k, "my_projects", k));
                }
            }
            let mut p = Picker::new("switch project", PickKind::Project);
            p.fixed = fixed;
            self.popup = Some(Popup::Picker(p));
            return;
        }
        let mut p = Picker::new("switch project", PickKind::Project).loading();
        p.fixed = fixed;
        self.popup = Some(Popup::Picker(p));
        self.jobs.push(Job::Projects);
    }

    pub(super) fn handle_projects(&mut self, r: Result<Vec<crate::jira::Project>, String>) {
        let Some(Popup::Picker(p)) = &mut self.popup else {
            return;
        };
        if p.kind != PickKind::Project {
            return;
        }
        p.loading = false;
        match r {
            Ok(ps) => {
                let saved: Vec<String> = p.fixed.iter().map(|f| f.value.clone()).collect();
                p.items = ps
                    .into_iter()
                    .filter(|x| !saved.contains(&x.key))
                    .map(|x| PickItem::new(&x.key, &x.name, &x.key))
                    .collect();
            }
            // Saved projects still work without the live list.
            Err(e) => self.toast_err(format!("cannot list projects: {e}")),
        }
    }

    /// `:project -` goes back to the previous project, like `cd -`.
    pub(super) fn previous_project(&mut self) {
        match self.prev_project.clone() {
            Some(p) => self.switch_project(p),
            None => self.toast_err("no previous project"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_formats_utc() {
        assert_eq!(stamp(0), "19700101-0000");
        assert_eq!(stamp(1_797_500_000), "20261217-0933");
    }

    #[test]
    fn csv_and_markdown_escape() {
        let i: Issue = serde_json::from_value(serde_json::json!({
            "key": "A-1", "fields": {"summary": "a, \"b\" | c\nd", "status": {"name": "To Do"}}
        }))
        .unwrap();
        let csv = to_csv(std::slice::from_ref(&i));
        assert!(csv.starts_with("Key,Type,Status,Priority,Assignee,Summary,Updated\n"));
        assert!(csv.contains("\"a, \"\"b\"\" | c\nd\""), "{csv}");
        let md = to_markdown(&[i]);
        assert!(md.contains("a, \"b\" \\| c d"), "{md}");
        assert!(md.lines().nth(1).unwrap().starts_with("| --- |"));
    }
}
