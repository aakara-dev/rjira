use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

use super::app::{App, BoardView, DetailView, HomeView, LEADER, ListView, Popup, View};
use super::time;
use crate::jira::{Issue, adf};

use super::theme::pal;

fn status_color(category: &str) -> Color {
    match category {
        "done" => pal().success,
        "indeterminate" => pal().warn,
        _ => pal().info,
    }
}

/// Pads or truncates to exactly `w` characters.
fn fit(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n <= w {
        format!("{s}{}", " ".repeat(w - n))
    } else if w == 0 {
        String::new()
    } else {
        s.chars().take(w - 1).chain(['…']).collect()
    }
}

fn muted(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(pal().muted))
}

impl App {
    pub fn render(&mut self, f: &mut Frame) {
        let [body, bar] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
        self.page_rows = body.height.saturating_sub(1) as usize;
        let now = time::now();
        match self.stack.last_mut() {
            Some(View::List(l)) => {
                // The preview pane needs room; jt shows it from 110 columns.
                if self.preview && body.width >= 110 {
                    let [left, sep, right] = Layout::horizontal([
                        Constraint::Percentage(60),
                        Constraint::Length(1),
                        Constraint::Min(10),
                    ])
                    .areas(body);
                    render_list(f, left, l, now);
                    let bar: Vec<Line> = (0..sep.height).map(|_| Line::from(muted("│"))).collect();
                    f.render_widget(Paragraph::new(bar), sep);
                    render_preview(f, right, l.selected(), now);
                } else {
                    render_list(f, body, l, now);
                }
            }
            Some(View::Board(b)) => render_board(f, body, b),
            Some(View::Home(h)) => render_home(f, body, h, now),
            Some(View::Detail(d)) => render_detail(f, body, d, &self.cfg.browse_url(&d.key), now),
            None => {}
        }
        self.render_bar(f, bar);
        self.render_popup(f, body);
    }

    fn render_bar(&self, f: &mut Frame, area: Rect) {
        let crumbs: Vec<String> = self
            .stack
            .iter()
            .map(|v| match v {
                View::List(l) => l.spec.title.clone(),
                View::Detail(d) => d.key.clone(),
                View::Board(b) => b.title(),
                View::Home(_) => "My work".into(),
            })
            .collect();
        let mut left = vec![
            Span::styled(
                " rjira ",
                Style::new()
                    .fg(pal().bar_bg)
                    .bg(pal().accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    " {} ",
                    if self.project.is_empty() {
                        "no project"
                    } else {
                        &self.project
                    }
                ),
                Style::new().fg(pal().text).bg(pal().sel_bg),
            ),
            Span::styled(
                format!(" {}", crumbs.join(" › ")),
                Style::new().fg(pal().muted),
            ),
        ];
        let right = match &self.toast {
            Some(t) => Span::styled(
                format!("{} ", t.text),
                Style::new().fg(if t.err { pal().error } else { pal().success }),
            ),
            // Write actions only live behind keys, so name them whenever an
            // issue is selected; otherwise the UI reads as view-only.
            None if self.marked() > 0 => muted(format!(
                "{} marked · t a A W m B act on all · esc clears ",
                self.marked()
            )),
            None if matches!(self.stack.last(), Some(View::Board(_))) => {
                muted("h/l column · H/L move card · S stats · t c a e · ? keys ")
            }
            None if matches!(self.stack.last(), Some(View::Home(_))) => {
                muted("[ ] section · O as list · enter open · tab views · ? keys ")
            }
            None if self.selected().is_some() => {
                muted("t status · c comment · e edit · a assign · w log · o browser · ? keys ")
            }
            None => muted("space menu · : cmd · ctrl+k search · ? help "),
        };
        let used: usize = left
            .iter()
            .map(|s| s.content.chars().count())
            .sum::<usize>()
            + right.content.chars().count();
        left.push(Span::raw(
            " ".repeat((area.width as usize).saturating_sub(used)),
        ));
        left.push(right);
        f.render_widget(
            Paragraph::new(Line::from(left)).style(Style::new().bg(pal().bar_bg)),
            area,
        );
    }

    fn render_popup(&self, f: &mut Frame, body: Rect) {
        let Some(p) = &self.popup else { return };
        match p {
            Popup::Cmdline(line) => {
                let area = Rect {
                    x: body.x,
                    y: body.bottom().saturating_sub(3),
                    width: body.width.min(80),
                    height: 3,
                };
                draw_box(
                    f,
                    area,
                    "command",
                    vec![Line::from(vec![
                        Span::styled(":", Style::new().fg(pal().accent)),
                        Span::raw(format!("{line}█")),
                    ])],
                );
            }
            Popup::Help => {
                let rows: &[(&str, &str)] = &[
                    ("j/k ↓/↑  gg/G  ctrl+d/u", "move"),
                    ("tab", "cycle home, issues, board, sprint, backlog, recent"),
                    ("p", "toggle the preview pane (110+ columns)"),
                    (
                        "board: h/l  H/L  [ ]  S",
                        "column · move card · sprint · stats",
                    ),
                    ("home: [ ]  O", "next/prev section · open section as list"),
                    ("enter / l", "open issue"),
                    ("esc / h / q", "back (q quits at the top)"),
                    ("/", "filter the list"),
                    ("t", "change status (transition)"),
                    ("c", "comment (ctrl+s sends, ctrl+e $EDITOR)"),
                    ("e / E", "edit a field / description in $EDITOR"),
                    ("a / A", "assign / assign to me"),
                    ("n", "new issue"),
                    ("w", "log work (1h 30m comment)"),
                    ("W", "watch / unwatch"),
                    ("L", "link to another issue"),
                    ("m / B", "move to sprint / backlog"),
                    ("v / V", "mark / mark all (bulk t a A W m B)"),
                    ("K / J", "rank up / down"),
                    ("D", "delete (asks first)"),
                    ("o", "open in browser"),
                    ("y / Y / b", "copy key / URL / git branch name"),
                    ("space", "menu: lists, other user, project"),
                    (
                        ":",
                        "command: :mine :user NAME :project KEY|- :query JQL :KEY-12",
                    ),
                    (
                        ":home :board :epics",
                        ":epic KEY  :save NAME  :theme  :export csv|md [path]",
                    ),
                    ("ctrl+k", "search: text, #12, >JQL, @name, *saved"),
                    ("ctrl+p", "switch project"),
                    ("ctrl+r", "refresh"),
                    ("ctrl+c", "quit"),
                ];
                let lines = rows
                    .iter()
                    .map(|(k, d)| {
                        Line::from(vec![
                            Span::styled(fit(k, 26), Style::new().fg(pal().accent)),
                            Span::raw(*d),
                        ])
                    })
                    .collect();
                draw_box(
                    f,
                    centered(body, 80, rows.len() as u16 + 2),
                    "keys · any key closes",
                    lines,
                );
            }
            Popup::Stats {
                title,
                sections,
                done,
                total,
            } => {
                let pct = if *total > 0 { done * 100 / total } else { 0 };
                let mut lines = vec![Line::from(vec![
                    Span::styled(
                        format!("{pct}% done"),
                        Style::new().fg(pal().accent).add_modifier(Modifier::BOLD),
                    ),
                    muted(format!("  {done} of {total} issues")),
                ])];
                for (name, rows) in sections {
                    lines.push(Line::raw(""));
                    lines.push(Line::from(Span::styled(
                        name.clone(),
                        Style::new().fg(pal().accent2).add_modifier(Modifier::BOLD),
                    )));
                    for (label, d, t) in rows {
                        let mut l = vec![Span::raw(format!("{} ", fit(label, 22)))];
                        l.extend(bar(*d, *t, 20));
                        l.push(muted(format!(" {d}/{t}")));
                        lines.push(Line::from(l));
                    }
                }
                let h = lines.len() as u16 + 2;
                draw_box(
                    f,
                    centered(body, 60, h),
                    &format!("stats · {title} · any key closes"),
                    lines,
                );
            }
            Popup::Leader => {
                let lines = LEADER
                    .iter()
                    .map(|(k, d, _)| {
                        Line::from(vec![
                            Span::styled(format!(" {k}  "), Style::new().fg(pal().accent)),
                            Span::raw(*d),
                        ])
                    })
                    .collect();
                draw_box(
                    f,
                    centered(body, 40, LEADER.len() as u16 + 2),
                    "space",
                    lines,
                );
            }
            Popup::Comment { key, text, .. } => {
                let area = centered(body, 90, body.height * 2 / 3);
                let mut lines: Vec<Line> =
                    text.split('\n').map(|l| Line::raw(l.to_owned())).collect();
                if let Some(last) = lines.last_mut() {
                    last.push_span(Span::styled("█", Style::new().fg(pal().accent)));
                }
                f.render_widget(Clear, area);
                f.render_widget(
                    Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                        Block::bordered()
                            .border_style(Style::new().fg(pal().accent))
                            .title(format!(" comment on {key} "))
                            .title_bottom(" ctrl+s send · enter new line · esc cancel "),
                    ),
                    area,
                );
            }
            Popup::Picker(p) => {
                let shown = p.shown();
                let mut lines = vec![
                    Line::from(vec![
                        Span::styled("› ", Style::new().fg(pal().accent)),
                        Span::raw(format!("{}█", p.query)),
                    ]),
                    Line::raw(""),
                ];
                if p.loading {
                    lines.push(Line::from(muted("loading…")));
                } else if shown.is_empty() {
                    let hint = if p.remote.is_some() && p.query.trim().chars().count() < 2 {
                        "type at least 2 letters"
                    } else {
                        "no matches"
                    };
                    lines.push(Line::from(muted(hint)));
                }
                for (i, it) in shown.iter().enumerate() {
                    let style = if i == p.cursor {
                        Style::new()
                            .bg(pal().sel_bg)
                            .fg(pal().text)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::new().fg(pal().text)
                    };
                    lines.push(Line::from(vec![
                        Span::styled(format!(" {} ", it.label), style),
                        muted(format!(" {}", it.detail)),
                    ]));
                }
                draw_box(
                    f,
                    centered(body, 70, (lines.len() as u16 + 2).clamp(8, 20)),
                    &p.title,
                    lines,
                );
            }
            Popup::Input { title, text, .. } => {
                draw_box(
                    f,
                    centered(body, 80, 3),
                    title,
                    vec![Line::from(vec![
                        Span::styled("› ", Style::new().fg(pal().accent)),
                        Span::raw(format!("{text}█")),
                    ])],
                );
            }
            Popup::Confirm { text, .. } => {
                let area = centered(body, 70, 4);
                f.render_widget(Clear, area);
                f.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        text.clone(),
                        Style::new().fg(pal().text),
                    )))
                    .wrap(Wrap { trim: true })
                    .block(
                        Block::bordered()
                            .border_style(Style::new().fg(pal().error))
                            .title(" confirm "),
                    ),
                    area,
                );
            }
            Popup::Create(c) => {
                let focus = |i: u8| {
                    if c.focus == i {
                        Style::new().fg(pal().accent).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new().fg(pal().muted)
                    }
                };
                let cursor = |i: u8| if c.focus == i { "█" } else { "" };
                let kind = if c.loading {
                    "loading…".to_owned()
                } else {
                    c.types.get(c.kind).cloned().unwrap_or_else(|| "–".into())
                };
                let mut lines = vec![
                    Line::from(vec![
                        Span::styled(" Type     ", focus(0)),
                        Span::styled(format!("‹ {kind} ›"), Style::new().fg(pal().text)),
                    ]),
                    Line::from(vec![
                        Span::styled(" Summary  ", focus(1)),
                        Span::styled(
                            format!("{}{}", c.summary, cursor(1)),
                            Style::new().fg(pal().text),
                        ),
                    ]),
                    Line::raw(""),
                    Line::from(Span::styled(" Description", focus(2))),
                ];
                let desc: Vec<&str> = c.description.split('\n').collect();
                let n = desc.len();
                for (i, l) in desc.into_iter().enumerate() {
                    let tail = if i + 1 == n { cursor(2) } else { "" };
                    lines.push(Line::raw(format!("  {l}{tail}")));
                }
                let area = centered(body, 90, body.height * 2 / 3);
                f.render_widget(Clear, area);
                f.render_widget(
                    Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                        Block::bordered()
                            .border_style(Style::new().fg(pal().accent))
                            .title(format!(" new issue in {} ", c.project))
                            .title_bottom(" tab next · ←/→ type · ctrl+e $EDITOR · ctrl+s create · esc cancel "),
                    ),
                    area,
                );
            }
            Popup::Search(s) => {
                let mut lines = vec![
                    Line::from(vec![
                        Span::styled("› ", Style::new().fg(pal().accent)),
                        Span::raw(format!("{}█", s.input)),
                    ]),
                    Line::raw(""),
                ];
                if s.loading {
                    lines.push(Line::from(muted("searching…")));
                } else if s.results.is_empty() {
                    lines.push(Line::from(muted(
                        "text searches as you type · #12 key · >JQL · @name · *saved query",
                    )));
                }
                for (i, is) in s.results.iter().enumerate() {
                    let style = if i == s.cursor {
                        Style::new().bg(pal().sel_bg).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new()
                    };
                    lines.push(Line::from(vec![
                        Span::styled(format!(" {} ", fit(&is.key, 10)), style.fg(pal().accent)),
                        Span::styled(is.fields.summary.clone(), style.fg(pal().text)),
                    ]));
                }
                let area = centered(body, 90, (lines.len() as u16 + 2).clamp(8, 24));
                f.render_widget(Clear, area);
                f.render_widget(
                    Paragraph::new(lines).block(
                        Block::bordered()
                            .border_style(Style::new().fg(pal().accent))
                            .title(" search ")
                            .title_bottom(" enter open · ctrl+o browser · ctrl+q as list · esc "),
                    ),
                    area,
                );
            }
        }
    }
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width.saturating_sub(2));
    let h = height.min(area.height.saturating_sub(2));
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 3,
        width: w,
        height: h,
    }
}

fn draw_box(f: &mut Frame, area: Rect, title: &str, lines: Vec<Line>) {
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_style(Style::new().fg(pal().accent))
                .title(format!(" {title} ")),
        ),
        area,
    );
}

fn render_list(f: &mut Frame, area: Rect, l: &mut ListView, now: i64) {
    let vis = l.visible();
    let count = if l.filter.is_empty() {
        format!("{}", l.issues.len())
    } else {
        format!("{}/{}", vis.len(), l.issues.len())
    };
    let more = if l.next.is_some() { "+" } else { "" };
    let marks = if l.marked.is_empty() {
        String::new()
    } else {
        format!(" · {} marked", l.marked.len())
    };
    let mut header = vec![Span::styled(
        format!(" {} ({count}{more}{marks}) ", l.spec.title),
        Style::new().fg(pal().accent).add_modifier(Modifier::BOLD),
    )];
    if l.filtering || !l.filter.is_empty() {
        header.push(Span::styled(
            format!(" /{}{} ", l.filter, if l.filtering { "█" } else { "" }),
            Style::new().fg(pal().warn),
        ));
    }
    header.push(muted(format!(" {}", l.spec.jql)));
    let mut lines = vec![Line::from(header)];

    let rows = area.height.saturating_sub(1) as usize;
    if l.cursor < l.offset {
        l.offset = l.cursor;
    } else if rows > 0 && l.cursor >= l.offset + rows {
        l.offset = l.cursor + 1 - rows;
    }
    if vis.is_empty() {
        let msg = match (&l.error, l.loading) {
            (Some(e), _) => {
                Line::from(Span::styled(format!("  {e}"), Style::new().fg(pal().error)))
            }
            (None, true) => Line::from(muted("  loading…")),
            (None, false) => Line::from(muted("  no issues")),
        };
        lines.push(msg);
    }
    let w = area.width as usize;
    let key_w = vis
        .iter()
        .map(|&i| l.issues[i].key.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let (status_w, who_w, age_w) = (14, if w > 100 { 18 } else { 12 }, 4);
    let summary_w = w.saturating_sub(2 + key_w + 1 + status_w + 1 + 1 + who_w + 1 + age_w + 1);
    for (row, &i) in vis.iter().enumerate().skip(l.offset).take(rows) {
        let is: &Issue = &l.issues[i];
        let selected = row == l.cursor;
        let marked = l.marked.contains(&is.key);
        let base = if selected {
            Style::new().bg(pal().sel_bg)
        } else {
            Style::new()
        };
        lines.push(Line::from(vec![
            Span::styled(
                match (selected, marked) {
                    (true, true) => "▌●",
                    (true, false) => "▌ ",
                    (false, true) => " ●",
                    (false, false) => "  ",
                },
                base.fg(if marked { pal().warn } else { pal().accent }),
            ),
            Span::styled(
                fit(&is.key, key_w),
                base.fg(pal().accent).add_modifier(if selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
            ),
            Span::styled(" ", base),
            Span::styled(
                fit(is.status(), status_w),
                base.fg(status_color(is.status_category())),
            ),
            Span::styled(" ", base),
            Span::styled(fit(&is.fields.summary, summary_w), base.fg(pal().text)),
            Span::styled(" ", base),
            match l.progress.get(&is.key) {
                Some(&(d, t)) if l.spec.name == "epics" => {
                    let mut spans = bar(d as usize, t as usize, 6);
                    spans.push(Span::styled(
                        fit(&format!(" {d}/{t}"), who_w.saturating_sub(6)),
                        base.fg(pal().muted),
                    ));
                    Span::styled(
                        spans.iter().map(|s| s.content.as_ref()).collect::<String>(),
                        base.fg(pal().success),
                    )
                }
                _ => Span::styled(fit(is.assignee(), who_w), base.fg(pal().muted)),
            },
            Span::styled(" ", base),
            Span::styled(
                fit(&time::ago(is.fields.updated.as_deref(), now), age_w),
                base.fg(pal().muted),
            ),
            Span::styled(" ", base),
        ]));
    }
    if l.loading && !vis.is_empty() {
        lines.push(Line::from(muted("  loading more…")));
    }
    f.render_widget(Paragraph::new(lines), area);
}

fn render_detail(f: &mut Frame, area: Rect, d: &mut DetailView, url: &str, now: i64) {
    let Some(is) = &d.issue else {
        let line = match &d.error {
            Some(e) => Line::from(Span::styled(format!("  {e}"), Style::new().fg(pal().error))),
            None => Line::from(muted(format!("  loading {}…", d.key))),
        };
        f.render_widget(Paragraph::new(line), area);
        return;
    };
    let fl = &is.fields;
    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                format!(" {} ", is.key),
                Style::new().fg(pal().accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {} ", is.status()),
                Style::new()
                    .fg(status_color(is.status_category()))
                    .add_modifier(Modifier::BOLD),
            ),
            muted(format!(
                " {} · {}",
                is.kind(),
                if is.priority().is_empty() {
                    "no priority"
                } else {
                    is.priority()
                }
            )),
        ]),
        Line::from(vec![muted(format!(" {url}")), muted("  (o open · Y copy)")]),
        Line::raw(""),
        Line::from(Span::styled(
            format!(" {}", fl.summary),
            Style::new().fg(pal().text).add_modifier(Modifier::BOLD),
        )),
        Line::raw(""),
    ];
    let dash = |s: &str| {
        if s.is_empty() {
            "–".to_owned()
        } else {
            s.to_owned()
        }
    };
    let meta = [
        ("Assignee", dash(is.assignee())),
        (
            "Reporter",
            dash(fl.reporter.as_ref().map_or("", |u| u.display_name.as_str())),
        ),
        ("Labels", dash(&fl.labels.join(", "))),
        (
            "Components",
            dash(
                &fl.components
                    .iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        ),
        (
            "Parent",
            dash(fl.parent.as_ref().map_or("", |p| p.key.as_str())),
        ),
        (
            "Watchers",
            fl.watches.as_ref().map_or("–".into(), |w| {
                format!(
                    "{}{}",
                    w.watch_count,
                    if w.is_watching { " (you)" } else { "" }
                )
            }),
        ),
        ("Created", dash(&time::ago(fl.created.as_deref(), now))),
        ("Updated", dash(&time::ago(fl.updated.as_deref(), now))),
    ];
    for (k, v) in meta {
        lines.push(Line::from(vec![
            muted(format!(" {} ", fit(k, 11))),
            Span::styled(v, Style::new().fg(pal().text)),
        ]));
    }
    let section = |title: String| {
        Line::from(Span::styled(
            format!(" {title}"),
            Style::new().fg(pal().accent).add_modifier(Modifier::BOLD),
        ))
    };
    lines.push(Line::raw(""));
    lines.push(section("Description".into()));
    match &fl.description {
        Some(desc) if !desc.is_null() => lines.extend(
            adf::to_lines(desc)
                .into_iter()
                .map(|l| Line::raw(format!("   {l}"))),
        ),
        _ => lines.push(Line::from(muted("   no description"))),
    }
    let row = |rel: &str, i: &Issue| {
        Line::from(vec![
            muted(format!("   {} ", fit(rel, 16))),
            Span::styled(format!("{} ", i.key), Style::new().fg(pal().accent)),
            Span::styled(
                format!("{} ", i.status()),
                Style::new().fg(status_color(i.status_category())),
            ),
            Span::styled(i.fields.summary.clone(), Style::new().fg(pal().text)),
        ])
    };
    if !fl.issue_links.is_empty() {
        lines.push(Line::raw(""));
        lines.push(section("Links".into()));
        for link in &fl.issue_links {
            if let Some(o) = &link.outward_issue {
                lines.push(row(&link.kind.outward, o));
            }
            if let Some(i) = &link.inward_issue {
                lines.push(row(&link.kind.inward, i));
            }
        }
    }
    if !fl.subtasks.is_empty() {
        lines.push(Line::raw(""));
        lines.push(section(format!("Sub-tasks ({})", fl.subtasks.len())));
        for st in &fl.subtasks {
            lines.push(row("sub-task", st));
        }
    }
    if let Some(c) = &fl.comment {
        lines.push(Line::raw(""));
        lines.push(section(format!("Comments ({})", c.total)));
        for cm in &c.comments {
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::styled(
                    format!(
                        "   {}",
                        cm.author.as_ref().map_or("?", |u| u.display_name.as_str())
                    ),
                    Style::new().fg(pal().info),
                ),
                muted(format!(" · {}", time::ago(Some(&cm.created), now))),
            ]));
            lines.extend(
                adf::to_lines(&cm.body)
                    .into_iter()
                    .map(|l| Line::raw(format!("   {l}"))),
            );
        }
    }
    let max = (lines.len() as u16).saturating_sub(area.height / 2);
    d.scroll = d.scroll.min(max);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((d.scroll, 0)),
        area,
    );
}

/// A completion bar: `done` of `total` as ━ in green, the rest as ─.
fn bar(done: usize, total: usize, width: usize) -> Vec<Span<'static>> {
    if total == 0 {
        return vec![muted("─".repeat(width))];
    }
    let filled = (done * width / total).min(width);
    vec![
        Span::styled("━".repeat(filled), Style::new().fg(pal().success)),
        muted("─".repeat(width - filled)),
    ]
}

fn initials(name: &str) -> String {
    let s: String = name
        .split_whitespace()
        .filter_map(|p| p.chars().next())
        .take(2)
        .collect();
    if s.is_empty() {
        "--".into()
    } else {
        s.to_uppercase()
    }
}

fn render_preview(f: &mut Frame, area: Rect, issue: Option<&Issue>, now: i64) {
    let Some(is) = issue else { return };
    let w = area.width.saturating_sub(2) as usize;
    let kv = |k: &str, v: &str| {
        Line::from(vec![
            muted(format!(" {}", fit(k, 10))),
            Span::styled(
                fit(if v.is_empty() { "–" } else { v }, w.saturating_sub(10)),
                Style::new().fg(pal().text),
            ),
        ])
    };
    let lines = vec![
        Line::from(vec![
            Span::styled(
                format!(" {} ", is.key),
                Style::new().fg(pal().accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                is.status().to_owned(),
                Style::new().fg(status_color(is.status_category())),
            ),
        ]),
        Line::from(Span::styled(
            format!(" {}", is.fields.summary),
            Style::new().fg(pal().text).add_modifier(Modifier::BOLD),
        )),
        Line::raw(""),
        kv("Type", is.kind()),
        kv("Priority", is.priority()),
        kv("Assignee", is.assignee()),
        kv(
            "Reporter",
            is.fields
                .reporter
                .as_ref()
                .map_or("", |u| u.display_name.as_str()),
        ),
        kv("Labels", &is.fields.labels.join(", ")),
        kv("Updated", &time::ago(is.fields.updated.as_deref(), now)),
        Line::raw(""),
        Line::from(muted(" enter for description and comments")),
    ];
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn render_board(f: &mut Frame, area: Rect, b: &mut BoardView) {
    if b.columns.is_empty() {
        let line = match (&b.error, b.loading) {
            (Some(e), _) => {
                Line::from(Span::styled(format!("  {e}"), Style::new().fg(pal().error)))
            }
            (None, true) => Line::from(muted("  loading board…")),
            (None, false) => Line::from(muted("  board has no columns")),
        };
        f.render_widget(Paragraph::new(line), area);
        return;
    }
    // Header: title, sprint info, progress.
    let (done, total) = b.progress();
    let mut left = vec![Span::styled(
        format!(" {} ", b.title()),
        Style::new().fg(pal().accent).add_modifier(Modifier::BOLD),
    )];
    match b.sprints.get(b.sprint) {
        Some(s) => {
            if let Some(end) = s.end_date.as_deref().and_then(time::parse) {
                let left_s = end - time::now();
                let when = time::span(left_s.abs());
                left.push(muted(if left_s >= 0 {
                    format!(" {when} left")
                } else {
                    format!(" {when} overdue")
                }));
            }
            if b.sprints.len() > 1 {
                left.push(muted(format!(
                    "  sprint {}/{}  [ ]",
                    b.sprint + 1,
                    b.sprints.len()
                )));
            }
        }
        None => left.push(muted(format!(
            " {}",
            b.cfg.as_ref().map_or("", |c| c.kind.as_str())
        ))),
    }
    let mut right = bar(done, total, 24);
    right.push(muted(format!(" {done}/{total} done")));
    if b.unmapped > 0 {
        right.push(Span::styled(
            format!("  {} not on board", b.unmapped),
            Style::new().fg(pal().warn),
        ));
    }
    if b.loading {
        right.push(Span::styled(" ⟳", Style::new().fg(pal().warn)));
    }
    let used: usize = left
        .iter()
        .chain(right.iter())
        .map(|s| s.content.chars().count())
        .sum();
    left.push(Span::raw(
        " ".repeat((area.width as usize).saturating_sub(used + 1)),
    ));
    left.extend(right);
    let [head, _, body] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(area);
    f.render_widget(Paragraph::new(Line::from(left)), head);

    // As many columns as fit (26+ wide), scrolled to keep the selected one.
    let n = b.columns.len();
    let visible = (body.width as usize / 26).clamp(1, n);
    let first = b.col.saturating_sub(visible / 2).min(n - visible);
    let widths = vec![Constraint::Fill(1); visible];
    let cols = Layout::horizontal(widths).spacing(1).split(body);
    const CARD_H: u16 = 4;
    for (slot, ci) in (first..first + visible).enumerate() {
        let area = cols[slot];
        let selected_col = ci == b.col;
        let c = &mut b.columns[ci];
        let head_style = if selected_col {
            Style::new()
                .bg(pal().accent)
                .fg(pal().bar_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new()
                .bg(pal().bar_bg)
                .fg(pal().text)
                .add_modifier(Modifier::BOLD)
        };
        let title = fit(
            &format!(" {} {}", c.name.to_uppercase(), c.issues.len()),
            area.width as usize,
        );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(title, head_style))),
            Rect { height: 1, ..area },
        );
        let slots = ((area.height.saturating_sub(2)) / CARD_H).max(1) as usize;
        if selected_col {
            if b.row < c.offset {
                c.offset = b.row;
            } else if b.row >= c.offset + slots {
                c.offset = b.row + 1 - slots;
            }
        }
        if c.issues.is_empty() {
            f.render_widget(
                Paragraph::new(muted(" empty")),
                Rect {
                    y: area.y + 1,
                    height: 1,
                    ..area
                },
            );
        }
        for (i, is) in c.issues.iter().enumerate().skip(c.offset).take(slots) {
            let y = area.y + 1 + (i - c.offset) as u16 * CARD_H;
            if y + CARD_H > area.bottom() {
                break;
            }
            let sel = selected_col && i == b.row;
            let inner_w = area.width.saturating_sub(4) as usize;
            let who = initials(is.assignee());
            let top_left = is.key.clone();
            let pad = inner_w.saturating_sub(top_left.chars().count() + who.chars().count());
            let lines = vec![
                Line::from(vec![
                    Span::styled(
                        top_left,
                        Style::new().fg(pal().accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(who, Style::new().fg(pal().accent2)),
                ]),
                Line::from(Span::styled(
                    fit(&is.fields.summary, inner_w),
                    Style::new().fg(pal().text),
                )),
            ];
            let block = Block::bordered()
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(Style::new().fg(if sel { pal().accent } else { pal().sel_bg }))
                .padding(ratatui::widgets::Padding::horizontal(1));
            let style = if sel {
                Style::new().bg(pal().sel_bg)
            } else {
                Style::new()
            };
            f.render_widget(
                Paragraph::new(lines).block(block).style(style),
                Rect {
                    x: area.x,
                    y,
                    width: area.width,
                    height: CARD_H,
                },
            );
        }
        let more = c.issues.len().saturating_sub(c.offset + slots);
        if more > 0 {
            let y = area.y + 1 + slots as u16 * CARD_H;
            if y < area.bottom() {
                f.render_widget(
                    Paragraph::new(muted(format!(" ↓ {more} more"))),
                    Rect {
                        y,
                        height: 1,
                        ..area
                    },
                );
            }
        }
    }
}

fn render_home(f: &mut Frame, area: Rect, h: &mut HomeView, now: i64) {
    let w = area.width as usize;
    let summary_w = w.saturating_sub(2 + 10 + 1 + 14 + 1 + 4 + 2);
    let mut lines: Vec<Line> = Vec::new();
    let (mut sel_line, mut row) = (0, 0);
    for sec in &h.sections {
        let count = match (&sec.error, sec.loading) {
            (Some(e), _) => Span::styled(format!("✖ {e}"), Style::new().fg(pal().error)),
            (None, true) => Span::styled("⟳", Style::new().fg(pal().warn)),
            (None, false) => muted(format!(
                "{}{}",
                sec.issues.len(),
                if sec.more { "+" } else { "" }
            )),
        };
        let title = format!(" {} ", sec.title);
        let rule = w.saturating_sub(title.chars().count() + count.content.chars().count() + 2);
        lines.push(Line::from(vec![
            Span::styled(
                title,
                Style::new().fg(pal().accent2).add_modifier(Modifier::BOLD),
            ),
            count,
            muted(format!(" {}", "─".repeat(rule))),
        ]));
        if sec.issues.is_empty() && !sec.loading && sec.error.is_none() {
            lines.push(Line::from(muted("   nothing here")));
        }
        for is in &sec.issues {
            // Compare rows, not issues: one issue can be in several sections.
            let selected = row == h.cursor;
            if selected {
                sel_line = lines.len();
            }
            let base = if selected {
                Style::new().bg(pal().sel_bg)
            } else {
                Style::new()
            };
            lines.push(Line::from(vec![
                Span::styled(if selected { " ▌" } else { "  " }, base.fg(pal().accent)),
                Span::styled(fit(&is.key, 10), base.fg(pal().accent)),
                Span::styled(" ", base),
                Span::styled(fit(&is.fields.summary, summary_w), base.fg(pal().text)),
                Span::styled(" ", base),
                Span::styled(
                    fit(is.status(), 14),
                    base.fg(status_color(is.status_category())),
                ),
                Span::styled(" ", base),
                Span::styled(
                    fit(&time::ago(is.fields.updated.as_deref(), now), 4),
                    base.fg(pal().muted),
                ),
            ]));
            row += 1;
        }
        lines.push(Line::raw(""));
    }
    let height = area.height as usize;
    let start = if sel_line >= height {
        sel_line + 2 - height
    } else {
        0
    };
    let lines: Vec<Line> = lines.into_iter().skip(start).take(height).collect();
    f.render_widget(Paragraph::new(lines), area);
}
