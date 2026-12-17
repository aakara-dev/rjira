//! Built-in issue lists and JQL helpers (port of jt's internal/tui/queries.go).

#[derive(Debug, Clone, PartialEq)]
pub struct ListSpec {
    pub name: String,
    pub title: String,
    pub jql: String,
}

impl ListSpec {
    pub fn new(name: &str, title: impl Into<String>, jql: impl Into<String>) -> Self {
        ListSpec {
            name: name.into(),
            title: title.into(),
            jql: jql.into(),
        }
    }
}

/// Quotes a JQL string literal so names with spaces, quotes or reserved words
/// cannot change the query.
pub fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn and(clauses: &[&str]) -> String {
    clauses
        .iter()
        .filter(|c| !c.trim().is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn ordered(jql: String, order: &str) -> String {
    if jql.to_uppercase().contains("ORDER BY") {
        jql
    } else {
        format!("{jql} ORDER BY {order}")
    }
}

fn project_clause(project: &str) -> String {
    if project.is_empty() {
        String::new()
    } else {
        format!("project = {}", quote(project))
    }
}

pub const BUILTIN: &[&str] = &[
    "mine", "issues", "sprint", "backlog", "recent", "watching", "reported", "epics", "bugs",
    "updated",
];

/// The JQL for an epic's children: Cloud links them with `parent`, Data
/// Center with the "Epic Link" field.
pub fn epic_clause(key: &str, cloud: bool) -> String {
    if cloud {
        format!("parent = {key}")
    } else {
        format!("\"Epic Link\" = {key}")
    }
}

/// Issues in an epic.
pub fn epic_children(key: &str, cloud: bool) -> ListSpec {
    ListSpec::new(
        "epic",
        format!("Epic {key}"),
        format!("{} ORDER BY rank ASC", epic_clause(key, cloud)),
    )
}

pub fn builtin(name: &str, project: &str) -> Option<ListSpec> {
    let p = project_clause(project);
    let in_p = |t: &str| {
        if project.is_empty() {
            t.to_owned()
        } else {
            format!("{t} · {project}")
        }
    };
    Some(match name {
        "mine" | "my" => ListSpec::new(
            "mine",
            "Assigned to me",
            ordered(
                and(&["assignee = currentUser()", "resolution = Unresolved"]),
                "updated DESC",
            ),
        ),
        "issues" | "is" | "list" => ListSpec::new(
            "issues",
            in_p("Issues"),
            ordered(and(&[&p]), "updated DESC"),
        ),
        "sprint" | "sp" => ListSpec::new(
            "sprint",
            in_p("Active sprint"),
            ordered(
                and(&[&p, "sprint in openSprints()"]),
                "status ASC, rank ASC",
            ),
        ),
        "backlog" | "bl" => ListSpec::new(
            "backlog",
            in_p("Backlog"),
            ordered(
                and(&[
                    &p,
                    "sprint is EMPTY",
                    "resolution = Unresolved",
                    "issuetype not in subTaskIssueTypes()",
                ]),
                "rank ASC",
            ),
        ),
        "recent" | "history" => ListSpec::new(
            "recent",
            "Recently viewed",
            "issuekey in issueHistory() ORDER BY lastViewed DESC",
        ),
        "watching" | "watch" => ListSpec::new(
            "watching",
            "Watching",
            ordered("watcher = currentUser()".into(), "updated DESC"),
        ),
        "reported" => ListSpec::new(
            "reported",
            "Reported by me",
            ordered("reporter = currentUser()".into(), "created DESC"),
        ),
        "epics" | "epic" => ListSpec::new(
            "epics",
            in_p("Epics"),
            ordered(and(&[&p, "issuetype = Epic"]), "status ASC, updated DESC"),
        ),
        "bugs" => ListSpec::new(
            "bugs",
            in_p("Open bugs"),
            ordered(
                and(&[&p, "issuetype = Bug", "resolution = Unresolved"]),
                "priority DESC",
            ),
        ),
        "updated" => ListSpec::new(
            "updated",
            in_p("Updated today"),
            ordered(and(&[&p, "updated >= startOfDay()"]), "updated DESC"),
        ),
        _ => return None,
    })
}

/// Someone else's unresolved issues across all projects, like :mine.
pub fn user_list(account_id: &str, display_name: &str) -> ListSpec {
    ListSpec::new(
        "user",
        format!("Assigned to {display_name}"),
        ordered(
            and(&[
                &format!("assignee = {}", quote(account_id)),
                "resolution = Unresolved",
            ]),
            "updated DESC",
        ),
    )
}

/// Free-text search in the current project.
pub fn text_search(project: &str, text: &str) -> String {
    let words = format!("{}*", text.trim().trim_end_matches('*'));
    ordered(
        and(&[
            &project_clause(project),
            &format!("text ~ {}", quote(&words)),
        ]),
        "updated DESC",
    )
}

/// Limits a query to the given projects unless it already names a project:
/// `project in ("A", "B") AND (<query>) ORDER BY ...`.
pub fn scoped(jql: &str, keys: &[String]) -> String {
    if keys.is_empty() || mentions_project(jql) {
        return jql.to_owned();
    }
    let upper = jql.to_uppercase();
    let (filter, order) = match upper.rfind("ORDER BY") {
        Some(i) => (jql[..i].trim(), jql[i..].trim()),
        None => (jql.trim(), ""),
    };
    let list = keys.iter().map(|k| quote(k)).collect::<Vec<_>>().join(", ");
    let mut out = format!("project in ({list})");
    if !filter.is_empty() {
        out.push_str(&format!(" AND ({filter})"));
    }
    if !order.is_empty() {
        out.push(' ');
        out.push_str(order);
    }
    out
}

/// True when the query has a `project` clause (outside of quoted text).
fn mentions_project(jql: &str) -> bool {
    let mut plain = String::new();
    let mut in_quote = false;
    let mut prev = ' ';
    for c in jql.chars() {
        if c == '"' && prev != '\\' {
            in_quote = !in_quote;
        } else if !in_quote {
            plain.push(c.to_ascii_lowercase());
        }
        prev = c;
    }
    plain
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|w| w == "project")
}

/// Substitutes {project} and {me} in saved queries.
pub fn expand(jql: &str, project: &str) -> String {
    jql.replace("{{project}}", project)
        .replace("{project}", project)
        .replace("{me}", "currentUser()")
}

/// True for an issue key like DATA-12.
pub fn is_issue_key(s: &str) -> bool {
    let Some((p, n)) = s.split_once('-') else {
        return false;
    };
    !p.is_empty()
        && p.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !n.is_empty()
        && n.chars().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_scope_to_project() {
        assert_eq!(
            builtin("issues", "DATA").unwrap().jql,
            r#"project = "DATA" ORDER BY updated DESC"#
        );
        assert_eq!(
            builtin("mine", "DATA").unwrap().jql,
            "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"
        );
        assert!(builtin("nope", "DATA").is_none());
    }

    #[test]
    fn scoping_limits_to_my_projects() {
        let keys = vec!["DATA".to_owned(), "OPS".to_owned()];
        assert_eq!(
            scoped("assignee = currentUser() ORDER BY updated DESC", &keys),
            r#"project in ("DATA", "OPS") AND (assignee = currentUser()) ORDER BY updated DESC"#
        );
        assert_eq!(
            scoped("a = 1 OR b = 2", &keys),
            r#"project in ("DATA", "OPS") AND (a = 1 OR b = 2)"#
        );
        assert_eq!(
            scoped("ORDER BY created", &keys),
            r#"project in ("DATA", "OPS") ORDER BY created"#
        );
        // A query that picks its own project is left alone ...
        let own = r#"project = "FIN" AND status = Done"#;
        assert_eq!(scoped(own, &keys), own);
        assert_eq!(scoped("PROJECT in (X)", &keys), "PROJECT in (X)");
        // ... but the word inside quoted text does not count.
        assert!(scoped(r#"text ~ "project plan""#, &keys).starts_with("project in"));
        assert_eq!(scoped("x = 1", &[]), "x = 1");
    }

    #[test]
    fn quoting_blocks_injection() {
        assert_eq!(quote(r#"o"brien \ x"#), r#""o\"brien \\ x""#);
        assert_eq!(
            user_list("712020:abc", "Ada").jql,
            r#"assignee = "712020:abc" AND resolution = Unresolved ORDER BY updated DESC"#
        );
    }

    #[test]
    fn keys_and_expansion() {
        assert!(is_issue_key("DATA-12"));
        assert!(!is_issue_key("12-DATA"));
        assert!(!is_issue_key("DATA-"));
        assert_eq!(
            expand("project = {project} AND assignee = {me}", "OPS"),
            "project = OPS AND assignee = currentUser()"
        );
        assert_eq!(
            text_search("DATA", "retry"),
            r#"project = "DATA" AND text ~ "retry*" ORDER BY updated DESC"#
        );
    }
}
