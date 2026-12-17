//! CLI write actions and reports, ported from jt's cobra commands.

use std::io::{IsTerminal, Read, Write};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::config::Config;
use crate::jira::{Client, Issue, User, jql};

/// Reads `-` as stdin, anything else as given.
pub fn text_arg(s: &str) -> Result<String> {
    if s == "-" {
        let mut out = String::new();
        std::io::stdin().read_to_string(&mut out)?;
        Ok(out)
    } else {
        Ok(s.to_owned())
    }
}

fn project_of(key: &str) -> &str {
    key.split('-').next().unwrap_or(key)
}

/// Resolves "me", "none" or a name/email to an account id, the username on
/// Data Center (None = unassign).
pub fn resolve_assignee(client: &Client, key: &str, who: &str) -> Result<(Option<String>, String)> {
    match who.to_lowercase().as_str() {
        "me" => {
            let me = client.myself()?;
            return Ok((Some(me.account_id), me.display_name));
        }
        "none" | "-" | "unassigned" => return Ok((None, "nobody".into())),
        _ => {}
    }
    let users = client.assignable_users(project_of(key), who)?;
    let exact: Vec<&User> = users
        .iter()
        .filter(|u| {
            u.display_name.eq_ignore_ascii_case(who)
                || u.email_address
                    .as_deref()
                    .is_some_and(|e| e.eq_ignore_ascii_case(who))
        })
        .collect();
    let pick = match (exact.as_slice(), users.as_slice()) {
        ([one], _) => *one,
        (_, [one]) => one,
        (_, []) => bail!("no assignable user matches {who:?} in {}", project_of(key)),
        _ => bail!(
            "{who:?} matches several people: {}; be more specific",
            users
                .iter()
                .map(|u| u.display_name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    Ok((Some(pick.account_id.clone()), pick.display_name.clone()))
}

/// Asks to type the key before deleting, so a slip can't delete.
pub fn confirm_delete(key: &str, yes: bool) -> Result<()> {
    if yes {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        bail!("refusing to delete {key} without --yes when not on a terminal");
    }
    eprint!("Delete {key} permanently? Type the key to confirm: ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    if !line.trim().eq_ignore_ascii_case(key) {
        bail!("not confirmed; {key} kept");
    }
    Ok(())
}

pub struct EditArgs {
    pub summary: Option<String>,
    pub priority: Option<String>,
    pub labels: Option<String>,
    pub description: Option<String>,
}

/// Builds the `fields` object for PUT /issue; the description is converted
/// by `client` (ADF on Cloud, plain text on Data Center).
pub fn edit_fields(a: &EditArgs, client: &Client) -> Value {
    let mut f = json!({});
    if let Some(s) = &a.summary {
        f["summary"] = json!(s);
    }
    if let Some(p) = &a.priority {
        f["priority"] = json!({ "name": p });
    }
    if let Some(l) = &a.labels {
        let labels: Vec<&str> = l.split([' ', ',']).filter(|s| !s.is_empty()).collect();
        f["labels"] = json!(labels);
    }
    if let Some(d) = &a.description {
        f["description"] = client.text_value(d);
    }
    f
}

/// Finds the link type for a verb or name: "blocks" (outward), "is blocked
/// by" (inward) or "Blocks" (name, read as outward). Returns (name, key is
/// the outward side).
pub fn resolve_link(client: &Client, verb: &str) -> Result<(String, bool)> {
    let types = client.link_types()?;
    let v = verb.to_lowercase();
    if let Some(t) = types
        .iter()
        .find(|t| t.outward.to_lowercase() == v || t.name.to_lowercase() == v)
    {
        return Ok((t.name.clone(), true));
    }
    if let Some(t) = types.iter().find(|t| t.inward.to_lowercase() == v) {
        return Ok((t.name.clone(), false));
    }
    let known: Vec<String> = types
        .iter()
        .flat_map(|t| [t.outward.clone(), t.inward.clone()])
        .collect();
    bail!("unknown link {verb:?}; one of: {}", known.join(", "))
}

pub fn unlink(client: &Client, key: &str, other: &str) -> Result<usize> {
    let issue = client.issue(key)?;
    let ids: Vec<&str> = issue
        .fields
        .issue_links
        .iter()
        .filter(|l| {
            [&l.inward_issue, &l.outward_issue].iter().any(|i| {
                i.as_ref()
                    .is_some_and(|i| i.key.eq_ignore_ascii_case(other))
            })
        })
        .map(|l| l.id.as_str())
        .collect();
    if ids.is_empty() {
        bail!("{key} has no link to {other}");
    }
    for id in &ids {
        client.unlink(id)?;
    }
    Ok(ids.len())
}

/// jt's standup: what you moved yesterday, what's in progress, blockers.
pub fn standup(client: &Client, cfg: &Config, since: Option<&str>, links: bool) -> Result<String> {
    let since = match since {
        Some(s) => {
            let ok = s.len() > 1
                && s[..s.len() - 1].chars().all(|c| c.is_ascii_digit())
                && s.ends_with(['d', 'h']);
            if !ok {
                bail!("--since must look like 1d or 12h");
            }
            format!("-{s}")
        }
        None => {
            // Monday looks back to Friday. Uses UTC: close enough for a day boundary.
            let days = crate::tui::now_unix().div_euclid(86_400);
            let weekday = (days + 4).rem_euclid(7); // 0 = Sunday
            let back = match weekday {
                1 => 3,
                0 => 2,
                _ => 1,
            };
            format!("startOfDay(-{back})")
        }
    };
    let sections: [(&str, Vec<String>); 3] = [
        (
            "Yesterday",
            vec![
                format!("status changed BY currentUser() AFTER {since} ORDER BY updated DESC"),
                format!("worklogAuthor = currentUser() AND worklogDate >= {since} ORDER BY updated DESC"),
            ],
        ),
        (
            "Today",
            vec![r#"assignee = currentUser() AND statusCategory = "In Progress" ORDER BY priority DESC, updated DESC"#.into()],
        ),
        (
            "Blockers",
            vec![
                // "Flagged" only exists with Jira Software; fall back to the status.
                "assignee = currentUser() AND resolution = Unresolved AND (status = Blocked OR Flagged is not EMPTY)".into(),
                "assignee = currentUser() AND resolution = Unresolved AND status = Blocked".into(),
            ],
        ),
    ];
    let mut out = String::new();
    for (n, (title, queries)) in sections.iter().enumerate() {
        let mut issues: Vec<Issue> = Vec::new();
        for (i, q) in queries.iter().enumerate() {
            let res = client.search(q, None, 50);
            let page = match res {
                Err(_) if *title == "Blockers" && i == 0 => continue,
                r => r.with_context(|| title.to_string())?,
            };
            for is in page.issues {
                if !issues.iter().any(|x| x.key == is.key) {
                    issues.push(is);
                }
            }
            if *title == "Blockers" {
                break;
            }
        }
        if n > 0 {
            out.push('\n');
        }
        out.push_str(&format!("**{title}**\n"));
        if issues.is_empty() {
            out.push_str("- nothing\n");
        }
        for is in issues {
            let key = if links {
                format!("[{}]({})", is.key, cfg.browse_url(&is.key))
            } else {
                is.key.clone()
            };
            out.push_str(&format!(
                "- {key} {} — {}\n",
                is.fields.summary,
                is.status()
            ));
        }
    }
    Ok(out)
}

/// What `find` searches: same syntax as the TUI's ctrl+k.
pub enum Find {
    Jql(String),
    Key(String),
    User(String),
}

pub fn find_query(cfg: &Config, project: &str, input: &str) -> Result<Find> {
    let input = input.trim();
    if let Some(q) = input.strip_prefix('>') {
        return Ok(Find::Jql(q.trim().to_owned()));
    }
    if let Some(k) = input.strip_prefix('#') {
        let k = k.trim().to_uppercase();
        let key = if k.chars().all(|c| c.is_ascii_digit()) {
            format!("{project}-{k}")
        } else {
            k
        };
        if !jql::is_issue_key(&key) {
            bail!("not an issue key: {key}");
        }
        return Ok(Find::Key(key));
    }
    if let Some(name) = input.strip_prefix('@') {
        return Ok(Find::User(name.trim().to_owned()));
    }
    if let Some(name) = input.strip_prefix('*') {
        let name = name.trim();
        return match cfg.saved_queries.get(name) {
            Some(q) => Ok(Find::Jql(jql::expand(q, project))),
            None => bail!("no saved query {name:?}"),
        };
    }
    if input.is_empty() {
        bail!("nothing to search for");
    }
    Ok(Find::Jql(jql::text_search(project, input)))
}

/// Splits an alias expansion like a shell would for simple quoting, and
/// substitutes $1.. with the given args; unused args are appended.
pub fn expand_alias(expansion: &str, args: &[String]) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let (mut cur, mut quote, mut any) = (String::new(), None::<char>, false);
    for c in expansion.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            (None, c) => cur.push(c),
        }
    }
    if quote.is_some() {
        bail!("unclosed quote in alias {expansion:?}");
    }
    if any || !cur.is_empty() {
        words.push(cur);
    }
    let mut used = vec![false; args.len()];
    let mut out = Vec::new();
    for w in words {
        if let Some(n) = w.strip_prefix('$').and_then(|n| n.parse::<usize>().ok()) {
            let Some(a) = n.checked_sub(1).and_then(|i| args.get(i)) else {
                bail!("alias needs argument ${n}");
            };
            used[n - 1] = true;
            out.push(a.clone());
        } else {
            out.push(w);
        }
    }
    out.extend(
        args.iter()
            .zip(used)
            .filter(|(_, u)| !u)
            .map(|(a, _)| a.clone()),
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_expansion_quotes_and_positionals() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            expand_alias(r#"move $1 "In Progress""#, &a(&["DATA-1"])).unwrap(),
            a(&["move", "DATA-1", "In Progress"])
        );
        assert_eq!(
            expand_alias("list mine", &a(&["--plain"])).unwrap(),
            a(&["list", "mine", "--plain"])
        );
        assert!(expand_alias("move $2", &a(&["x"])).is_err());
        assert!(expand_alias("move 'x", &[]).is_err());
    }

    #[test]
    fn edit_fields_only_sets_given_fields() {
        let f = edit_fields(
            &EditArgs {
                summary: None,
                priority: Some("High".into()),
                labels: Some("a, b".into()),
                description: None,
            },
            &Client::new("http://localhost", "me", "tok"),
        );
        assert_eq!(
            f,
            json!({"priority": {"name": "High"}, "labels": ["a", "b"]})
        );
    }

    #[test]
    fn find_syntax() {
        let cfg = Config::default();
        assert!(matches!(find_query(&cfg, "DATA", "#12").unwrap(), Find::Key(k) if k == "DATA-12"));
        assert!(
            matches!(find_query(&cfg, "DATA", ">status = Done").unwrap(), Find::Jql(q) if q == "status = Done")
        );
        assert!(matches!(find_query(&cfg, "DATA", "@ada").unwrap(), Find::User(u) if u == "ada"));
        assert!(find_query(&cfg, "DATA", "*nope").is_err());
        assert!(
            matches!(find_query(&cfg, "DATA", "retry").unwrap(), Find::Jql(q) if q.contains("text ~"))
        );
    }
}
