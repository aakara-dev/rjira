//! Finds the API token. The source is reported (for `doctor`), never the value.

use crate::config::{self, Config};

pub struct Token {
    pub value: String,
    pub source: String,
}

/// Lookup order: env (RJIRA_/JT_/JIRA_API_TOKEN), ~/.netrc, then the OS
/// keyring under "rjira" and jt's "jt", keyed by the login.
pub fn find(cfg: &Config) -> Option<Token> {
    for prefix in ["RJIRA_", "JT_", "JIRA_"] {
        let name = format!("{prefix}API_TOKEN");
        if let Ok(v) = std::env::var(&name)
            && !v.is_empty()
        {
            return Some(Token {
                value: v,
                source: format!("environment ({name})"),
            });
        }
    }
    if let Some(v) = netrc_password(cfg) {
        return Some(Token {
            value: v,
            source: "~/.netrc".into(),
        });
    }
    for service in ["rjira", "jt"] {
        if let Ok(entry) = keyring::Entry::new(service, &cfg.login)
            && let Ok(v) = entry.get_password()
            && !v.is_empty()
        {
            return Some(Token {
                value: v,
                source: format!("OS keyring (service {service})"),
            });
        }
    }
    None
}

fn host_of(server: &str) -> &str {
    let rest = server.split_once("://").map_or(server, |(_, r)| r);
    rest.split(['/', ':']).next().unwrap_or(rest)
}

fn netrc_password(cfg: &Config) -> Option<String> {
    let path = config::env("NETRC")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".netrc")))?;
    let text = std::fs::read_to_string(path).ok()?;
    parse_netrc(&text, host_of(&cfg.server), &cfg.login)
}

/// Returns the password of the `machine` entry for host whose login matches
/// (or has none).
fn parse_netrc(text: &str, host: &str, login: &str) -> Option<String> {
    let mut words = text.split_whitespace();
    let (mut machine, mut user, mut pass): (Option<&str>, Option<&str>, Option<&str>) =
        (None, None, None);
    let matches =
        |m: Option<&str>, u: Option<&str>| m == Some(host) && (u.is_none() || u == Some(login));
    while let Some(w) = words.next() {
        match w {
            "machine" | "default" => {
                if matches(machine, user) && pass.is_some() {
                    return pass.map(str::to_owned);
                }
                machine = if w == "machine" { words.next() } else { None };
                user = None;
                pass = None;
            }
            "login" => user = words.next(),
            "password" => pass = words.next(),
            _ => {}
        }
    }
    if matches(machine, user) {
        pass.map(str::to_owned)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netrc_matches_host_and_login() {
        let text = "machine other.net login a password x\nmachine ex.atlassian.net login me@x.com password secret\n";
        assert_eq!(
            parse_netrc(text, "ex.atlassian.net", "me@x.com").as_deref(),
            Some("secret")
        );
        assert_eq!(parse_netrc(text, "ex.atlassian.net", "you@x.com"), None);
        assert_eq!(parse_netrc(text, "missing.net", "me@x.com"), None);
    }

    #[test]
    fn host_strips_scheme_port_and_path() {
        assert_eq!(host_of("https://ex.atlassian.net/"), "ex.atlassian.net");
        assert_eq!(host_of("http://127.0.0.1:8080"), "127.0.0.1");
    }
}
