//! Config file: ~/.config/rjira/config.yml. If that does not exist yet, the
//! Go jt config (~/.config/jt/config.yml) is read instead so an existing setup
//! works unchanged; the first save writes rjira's own copy.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub server: String,
    /// Cloud: the Atlassian account email. Data Center: the username (only
    /// needed for basic auth and to look the token up in netrc/keyring).
    pub login: String,
    pub installation: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub auth_type: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub current_project: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, SavedProject>,
    /// Top-level project, as `jt init` wrote it.
    #[serde(skip_serializing_if = "ProjectRef::is_empty")]
    pub project: ProjectRef,
    /// `name: "move $1 \"In Progress\""` runs as `rjira move ARG "In Progress"`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub aliases: BTreeMap<String, String>,
    /// Top-level board, as `jt init` wrote it: `{id: 1, ...}`.
    #[serde(skip_serializing_if = "serde_yaml_ng::Value::is_null")]
    pub board: serde_yaml_ng::Value,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub saved_queries: BTreeMap<String, String>,
    /// Project keys (or saved project names) to work in. When set, the
    /// project picker offers only these and every search is limited to
    /// them, so a site with thousands of projects is never listed or scanned.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub my_projects: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub theme: String,
    pub tui: TuiConfig,
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct SavedProject {
    pub project: ProjectRef,
    /// jt stores either "" or a map here; kept opaque so a round trip keeps it.
    #[serde(skip_serializing_if = "serde_yaml_ng::Value::is_null")]
    pub board: serde_yaml_ng::Value,
}

#[derive(Debug, Default, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ProjectRef {
    pub key: String,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub kind: String,
}

impl ProjectRef {
    fn is_empty(&self) -> bool {
        self.key.is_empty() && self.kind.is_empty()
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct TuiConfig {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start: String,
    /// How often to poll watched issues, e.g. "5m" or "30s"; "0" disables.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watch_interval: Option<String>,
    /// Ring the terminal bell on notifications.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bell: bool,
}

/// Parses "90s", "5m", "1h" or "0" (off); unset means jt's default, 5m.
pub fn parse_interval(s: Option<&str>) -> Result<std::time::Duration> {
    let s = s.unwrap_or("5m").trim();
    if s == "0" {
        return Ok(std::time::Duration::ZERO);
    }
    let bad = || format!("bad tui.watch_interval {s:?}: use 30s, 5m, 1h or 0");
    let (n, unit) = s.split_at(s.len().saturating_sub(1));
    let n: u64 = n.parse().with_context(bad)?;
    let secs = match unit {
        "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        _ => anyhow::bail!(bad()),
    };
    Ok(std::time::Duration::from_secs(secs))
}

/// Reads an env var under the rjira prefix, then the jt and jira-cli ones, so
/// existing shells keep working.
pub fn env(name: &str) -> Option<String> {
    ["RJIRA_", "JT_", "JIRA_"]
        .iter()
        .filter_map(|p| std::env::var(format!("{p}{name}")).ok())
        .find(|v| !v.is_empty())
}

fn config_home() -> Result<PathBuf> {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(x));
    }
    // ~/.config on every OS, matching jt (not ~/Library/Application Support).
    Ok(dirs::home_dir()
        .context("no home directory")?
        .join(".config"))
}

/// Where rjira writes its config.
pub fn own_path() -> Result<PathBuf> {
    if let Some(p) = env("CONFIG_FILE") {
        return Ok(PathBuf::from(p));
    }
    Ok(config_home()?.join("rjira").join("config.yml"))
}

/// The file to read: rjira's own, else jt's, else rjira's (not yet created).
pub fn read_path() -> Result<PathBuf> {
    let own = own_path()?;
    if own.exists() || env("CONFIG_FILE").is_some() {
        return Ok(own);
    }
    let jt = config_home()?.join("jt").join("config.yml");
    Ok(if jt.exists() { jt } else { own })
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        serde_yaml_ng::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// Writes rjira's own config. The token never goes here.
    pub fn save(&self) -> Result<PathBuf> {
        let path = own_path()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_yaml_ng::to_string(self)?;
        let tmp = path.with_extension("yml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }

    /// Anything but Cloud (jira-cli and jt write "Local") is Data Center or
    /// Server.
    pub fn is_cloud(&self) -> bool {
        self.installation.is_empty() || self.installation.eq_ignore_ascii_case("cloud")
    }

    /// Data Center auth: `auth_type: bearer` sends the token as a personal
    /// access token; `basic` (or unset, with a login) uses login + password.
    pub fn uses_bearer(&self) -> bool {
        !self.is_cloud()
            && (self.auth_type.eq_ignore_ascii_case("bearer")
                || (self.auth_type.is_empty() && self.login.is_empty()))
    }

    /// Resolves a selector (saved project name or Jira key) to a project key.
    pub fn resolve_project(&self, selector: &str) -> String {
        match self.projects.get(selector) {
            Some(p) if !p.project.key.is_empty() => p.project.key.clone(),
            _ => selector.to_uppercase(),
        }
    }

    /// The active project key: -p/RJIRA_PROJECT, then current_project, then
    /// the top-level project.
    pub fn project_key(&self, selector: Option<&str>) -> String {
        if let Some(s) = selector
            .map(str::to_owned)
            .or_else(|| env("PROJECT"))
            .filter(|s| !s.is_empty())
        {
            return self.resolve_project(&s);
        }
        if let Some(p) = self
            .projects
            .get(&self.current_project)
            .filter(|p| !p.project.key.is_empty())
        {
            return p.project.key.clone();
        }
        self.project.key.clone()
    }

    /// The agile board for a project key: the saved project's board, else
    /// the top-level one when it belongs to the same project.
    pub fn board_id(&self, project_key: &str) -> Option<u64> {
        let id = |v: &serde_yaml_ng::Value| {
            v.get("id")
                .and_then(|i| i.as_u64().or_else(|| i.as_str()?.parse().ok()))
        };
        self.projects
            .values()
            .filter(|p| p.project.key.eq_ignore_ascii_case(project_key))
            .find_map(|p| id(&p.board))
            .or_else(|| {
                (self.project.key.is_empty() || self.project.key.eq_ignore_ascii_case(project_key))
                    .then(|| id(&self.board))
                    .flatten()
            })
    }

    /// `my_projects` as project keys, in order and without duplicates.
    pub fn scope(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for s in &self.my_projects {
            let k = self.resolve_project(s.trim());
            if !k.is_empty() && !out.contains(&k) {
                out.push(k);
            }
        }
        out
    }

    pub fn browse_url(&self, key: &str) -> String {
        format!("{}/browse/{key}", self.server.trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JT: &str = r#"
server: https://example.atlassian.net
login: me@example.com
installation: Cloud
current_project: data
projects:
  data:
    project: {key: DATA, type: classic}
    board: {id: 142, name: Data, type: scrum}
  ops:
    project: {key: OPS}
    board: ""
project: {key: TOP}
saved_queries:
  blocked: project = {project} AND status = Blocked
aliases:
  start: issue move $1 "In Progress"
tui: {start: mine, watch_interval: 5m}
"#;

    #[test]
    fn reads_jt_config_and_ignores_unknown_keys() {
        let c: Config = serde_yaml_ng::from_str(JT).unwrap();
        assert!(c.is_cloud());
        assert_eq!(c.project_key(None), "DATA");
        assert_eq!(c.project_key(Some("ops")), "OPS");
        assert_eq!(
            c.project_key(Some("misc")),
            "MISC",
            "an unsaved selector is used as a key"
        );
        assert_eq!(
            c.saved_queries["blocked"],
            "project = {project} AND status = Blocked"
        );
        assert_eq!(c.tui.start, "mine");
        assert_eq!(c.board_id("DATA"), Some(142));
        assert_eq!(
            c.board_id("OPS"),
            None,
            "an empty board string means no board"
        );
        assert_eq!(
            c.browse_url("DATA-1"),
            "https://example.atlassian.net/browse/DATA-1"
        );
    }

    #[test]
    fn scope_resolves_saved_names_and_dedups() {
        let mut c: Config = serde_yaml_ng::from_str(JT).unwrap();
        assert!(c.scope().is_empty());
        c.my_projects = vec!["data".into(), "fin".into(), "DATA".into()];
        assert_eq!(c.scope(), ["DATA", "FIN"]);
    }

    #[test]
    fn data_center_auth_type() {
        let c: Config = serde_yaml_ng::from_str(
            "server: https://jira.corp\ninstallation: Local\nauth_type: bearer\nlogin: me\n",
        )
        .unwrap();
        assert!(!c.is_cloud());
        assert!(c.uses_bearer());
        let c: Config =
            serde_yaml_ng::from_str("installation: Local\nauth_type: basic\nlogin: me\n").unwrap();
        assert!(!c.uses_bearer());
        let c: Config = serde_yaml_ng::from_str("installation: Local\n").unwrap();
        assert!(c.uses_bearer(), "no login means a personal access token");
        let c: Config = serde_yaml_ng::from_str("auth_type: bearer\n").unwrap();
        assert!(!c.uses_bearer(), "Cloud always uses basic auth");
    }

    #[test]
    fn round_trip_keeps_projects_and_board() {
        let c: Config = serde_yaml_ng::from_str(JT).unwrap();
        let again: Config =
            serde_yaml_ng::from_str(&serde_yaml_ng::to_string(&c).unwrap()).unwrap();
        assert_eq!(again.projects["data"].project.key, "DATA");
        assert_eq!(again.projects["data"].board["id"].as_i64(), Some(142));
    }
}
