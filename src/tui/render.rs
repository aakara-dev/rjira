use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

use super::app::{App, DetailView, LEADER, ListView, Popup, View};
use super::time;
use crate::jira::{Issue, adf};

// tokyonight, as in jt's default theme.
const ACCENT: Color = Color::Rgb(122, 162, 247);
const MUTED: Color = Color::Rgb(86, 95, 137);
const TEXT: Color = Color::Rgb(192, 202, 245);
const GREEN: Color = Color::Rgb(158, 206, 106);
const YELLOW: Color = Color::Rgb(224, 175, 104);
const RED: Color = Color::Rgb(247, 118, 142);
const CYAN: Color = Color::Rgb(125, 207, 255);
const SEL_BG: Color = Color::Rgb(41, 46, 66);
const BAR_BG: Color = Color::Rgb(31, 35, 53);

fn status_color(category: &str) -> Color {
    match category {
        "done" => GREEN,
        "indeterminate" => YELLOW,
        _ => CYAN,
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
    Span::styled(s.into(), Style::new().fg(MUTED))
}

impl App {
    pub fn render(&mut self, f: &mut Frame) {
        let [body, bar] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
        self.page_rows = body.height.saturating_sub(1) as usize;
        let now = time::now();
        match self.stack.last_mut() {
            Some(View::List(l)) => render_list(f, body, l, now),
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
            })
            .collect();
        let mut left = vec![
            Span::styled(
                " rjira ",
                Style::new()
                    .fg(BAR_BG)
                    .bg(ACCENT)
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
                Style::new().fg(TEXT).bg(SEL_BG),
            ),
            Span::styled(format!(" {}", crumbs.join(" › ")), Style::new().fg(MUTED)),
        ];
        let right = match &self.toast {
            Some(t) => Span::styled(
                format!("{} ", t.text),
                Style::new().fg(if t.err { RED } else { GREEN }),
            ),
            // Write actions only live behind keys, so name them whenever an
            // issue is selected; otherwise the UI reads as view-only.
            None if self.marked() > 0 => muted(format!(
                "{} marked · t a A W m B act on all · esc clears ",
                self.marked()
            )),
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
            Paragraph::new(Line::from(left)).style(Style::new().bg(BAR_BG)),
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
                        Span::styled(":", Style::new().fg(ACCENT)),
                        Span::raw(format!("{line}█")),
                    ])],
                );
            }
            Popup::Help => {
                let rows: &[(&str, &str)] = &[
                    ("j/k ↓/↑  gg/G  ctrl+d/u", "move"),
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
                        "command: :mine :user NAME :project KEY :query JQL :KEY-12",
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
                            Span::styled(fit(k, 26), Style::new().fg(ACCENT)),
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
            Popup::Leader => {
                let lines = LEADER
                    .iter()
                    .map(|(k, d, _)| {
                        Line::from(vec![
                            Span::styled(format!(" {k}  "), Style::new().fg(ACCENT)),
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
                    last.push_span(Span::styled("█", Style::new().fg(ACCENT)));
                }
                f.render_widget(Clear, area);
                f.render_widget(
                    Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                        Block::bordered()
                            .border_style(Style::new().fg(ACCENT))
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
                        Span::styled("› ", Style::new().fg(ACCENT)),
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
                            .bg(SEL_BG)
                            .fg(TEXT)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::new().fg(TEXT)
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
                        Span::styled("› ", Style::new().fg(ACCENT)),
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
                        Style::new().fg(TEXT),
                    )))
                    .wrap(Wrap { trim: true })
                    .block(
                        Block::bordered()
                            .border_style(Style::new().fg(RED))
                            .title(" confirm "),
                    ),
                    area,
                );
            }
            Popup::Create(c) => {
                let focus = |i: u8| {
                    if c.focus == i {
                        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new().fg(MUTED)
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
                        Span::styled(format!("‹ {kind} ›"), Style::new().fg(TEXT)),
                    ]),
                    Line::from(vec![
                        Span::styled(" Summary  ", focus(1)),
                        Span::styled(format!("{}{}", c.summary, cursor(1)), Style::new().fg(TEXT)),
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
                            .border_style(Style::new().fg(ACCENT))
                            .title(format!(" new issue in {} ", c.project))
                            .title_bottom(" tab next · ←/→ type · ctrl+e $EDITOR · ctrl+s create · esc cancel "),
                    ),
                    area,
                );
            }
            Popup::Search(s) => {
                let mut lines = vec![
                    Line::from(vec![
                        Span::styled("› ", Style::new().fg(ACCENT)),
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
                        Style::new().bg(SEL_BG).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new()
                    };
                    lines.push(Line::from(vec![
                        Span::styled(format!(" {} ", fit(&is.key, 10)), style.fg(ACCENT)),
                        Span::styled(is.fields.summary.clone(), style.fg(TEXT)),
                    ]));
                }
                let area = centered(body, 90, (lines.len() as u16 + 2).clamp(8, 24));
                f.render_widget(Clear, area);
                f.render_widget(
                    Paragraph::new(lines).block(
                        Block::bordered()
                            .border_style(Style::new().fg(ACCENT))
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
                .border_style(Style::new().fg(ACCENT))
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
        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
    )];
    if l.filtering || !l.filter.is_empty() {
        header.push(Span::styled(
            format!(" /{}{} ", l.filter, if l.filtering { "█" } else { "" }),
            Style::new().fg(YELLOW),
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
            (Some(e), _) => Line::from(Span::styled(format!("  {e}"), Style::new().fg(RED))),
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
            Style::new().bg(SEL_BG)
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
                base.fg(if marked { YELLOW } else { ACCENT }),
            ),
            Span::styled(
                fit(&is.key, key_w),
                base.fg(ACCENT).add_modifier(if selected {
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
            Span::styled(fit(&is.fields.summary, summary_w), base.fg(TEXT)),
            Span::styled(" ", base),
            Span::styled(fit(is.assignee(), who_w), base.fg(MUTED)),
            Span::styled(" ", base),
            Span::styled(
                fit(&time::ago(is.fields.updated.as_deref(), now), age_w),
                base.fg(MUTED),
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
            Some(e) => Line::from(Span::styled(format!("  {e}"), Style::new().fg(RED))),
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
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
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
            Style::new().fg(TEXT).add_modifier(Modifier::BOLD),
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
            Span::styled(v, Style::new().fg(TEXT)),
        ]));
    }
    let section = |title: String| {
        Line::from(Span::styled(
            format!(" {title}"),
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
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
            Span::styled(format!("{} ", i.key), Style::new().fg(ACCENT)),
            Span::styled(
                format!("{} ", i.status()),
                Style::new().fg(status_color(i.status_category())),
            ),
            Span::styled(i.fields.summary.clone(), Style::new().fg(TEXT)),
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
                    Style::new().fg(CYAN),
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
