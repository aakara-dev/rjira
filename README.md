# rjira

A keyboard-driven **Jira Cloud** client for the terminal: a k9s-style UI to
browse issues, change status, comment and assign, plus a small CLI for
scripts. One static binary, written in Rust.

It replaces `jt` (Go). Your jt config and `JT_API_TOKEN` keep working; see
[Coming from jt](#coming-from-jt).

## 1. Install

**Homebrew (macOS and Linux, Apple Silicon or Intel):**

```sh
brew install aakara-dev/tap/rjira
rjira --version                 # expected: rjira 0.1.0
```

That's the whole install: one prebuilt binary with shell completions. You
don't need Rust or Go. To upgrade later, run `brew upgrade rjira`.

**Without Homebrew:** download the archive for your platform from the
[releases page](https://github.com/aakara-dev/rjira/releases), unpack it, and
put `rjira` on your `PATH`.

**From source:** `cargo install --locked --git https://github.com/aakara-dev/rjira`

## 2. Set up

You need an API token. Create one at
<https://id.atlassian.com/manage-profile/security/api-tokens>, then:

```sh
export RJIRA_API_TOKEN=...      # put this in your shell profile, not in a repo
rjira init                      # site URL, your Atlassian email, default project
rjira doctor                    # checks everything below
```

Expected `doctor` output:

```text
  ok    config     ~/.config/rjira/config.yml
  ok    server     https://<site>.atlassian.net
  ok    token      from environment (RJIRA_API_TOKEN)
  ok    reachable  Jira 1001.0.0-SNAPSHOT (Cloud)
  ok    auth       signed in as <you>
  ok    project    DATA
```

Instead of the environment, you can store the token in `~/.netrc`
(`machine <site>.atlassian.net login <email> password <token>`) or in the OS
keyring under service `rjira`, with your email as the account.

## 3. Use the UI

Run `rjira`. It opens on **Assigned to me**.

It isn't read-only. Select an issue and:

| Key | Does |
|---|---|
| `t` | change status (pick a transition) |
| `c` | comment (`enter` new line, `ctrl+s` send) |
| `a` / `A` | assign (type a name) / assign to me |
| `o` | open in the browser |
| `y` / `Y` | copy key / URL |
| `enter` | full issue: description, comments, URL |

Whenever an issue is selected, the status bar shows the main keys.

Getting around:

| Key | Does |
|---|---|
| `j` `k` `gg` `G` `ctrl+d` `ctrl+u` | move |
| `esc` / `h` / `q` | back (`q` quits at the top) |
| `/` | filter the current list |
| `space` | menu: lists, another user, switch project |
| `:` | command line, see below |
| `ctrl+k` | search: text as you type, `#12` jump to key, `>JQL`, `@name`, `*saved` |
| `ctrl+p` | switch project |
| `ctrl+r` | refresh |
| `?` | all keys |

Commands (`:`):

| Command | Shows |
|---|---|
| `:mine` `:issues` `:sprint` `:backlog` `:recent` `:watching` `:reported` `:bugs` `:updated` | built-in lists |
| `:user ada` (or `space U`) | **someone else's** unresolved issues, across projects |
| `:query NAME` / `:query JQL` | a saved query from the config, or raw JQL |
| `:project OPS` | switch project |
| `:DATA-12` | open an issue |

Long lists load more pages as you scroll.

## 4. Use the CLI

```sh
rjira list mine                      # also: issues sprint backlog recent bugs ..., or a saved query name
rjira list --jql 'status = Blocked' --plain   # tab-separated, for scripts
rjira view DATA-12
rjira move DATA-12 "In Progress"     # by transition or target status name
rjira comment DATA-12 "Deployed to staging"
git log -1 --format=%B | rjira comment DATA-12 -   # comment from stdin
rjira open DATA-12
rjira -p ops list                    # any command in another project
```

## Config

`~/.config/rjira/config.yml` (`RJIRA_CONFIG_FILE` overrides it):

```yaml
server: https://<site>.atlassian.net
login: you@example.com        # your Atlassian account email
installation: Cloud
current_project: data
projects:
  data: {project: {key: DATA}}
  ops:  {project: {key: OPS}}
saved_queries:                # :query NAME and *name in search
  blocked: project = {project} AND status = Blocked
tui:
  start: mine                 # or issues, sprint, backlog, ...
```

The token never goes in this file.

## Troubleshooting

Run `rjira doctor` first. It stops at the first failed check and prints a fix.

| Symptom | Cause and fix |
|---|---|
| `Jira 401` | Wrong `login` (must be your Atlassian **email**) or an expired or revoked token. Create a new token. |
| `Jira 404` on an issue you can see in the browser | The token belongs to a different account than `login`. |
| `cannot reach` | Wrong site URL, or VPN/proxy down. |
| `not supported yet` | `installation` isn't Cloud. rjira supports Jira Cloud only for now. |
| Copy does nothing over SSH | rjira falls back to OSC 52. Enable clipboard access for it in your terminal (for tmux: `set -g set-clipboard on`). |

Reads are retried up to 3 times when Jira rate-limits (429) or a gateway
fails (502/503/504). Writes (status, comment, assign) are never retried, so
they can't happen twice.

## Coming from jt

- If `~/.config/rjira/config.yml` doesn't exist, rjira reads
  `~/.config/jt/config.yml` as-is.
- `JT_API_TOKEN` (and jira-cli's `JIRA_API_TOKEN`) still work, and the `jt`
  keyring entry is checked too.
- Not in rjira yet: board/kanban view, creating and editing issues, worklogs,
  links, watch, epics, standup, branches, aliases and Jira Data Center. Keep
  `jt` around for those until they land.

## Development

```sh
cargo test                                   # unit and UI tests (fake Jira, no network)
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

The UI is pure state (`src/tui/app.rs`): keys queue jobs, worker threads call
Jira, and results come back as messages. Tests in `src/tui/tests.rs` drive it
against a fake backend and assert on the rendered screen.

### Releasing

```sh
# bump version in Cargo.toml, commit, then:
git tag v0.2.0 && git push origin main v0.2.0
gh run watch                                  # builds 4 targets, publishes the release
scripts/update-tap.sh v0.2.0                  # writes Formula/rjira.rb in aakara-dev/homebrew-tap
brew update && brew upgrade rjira
```

`DRY_RUN=1 scripts/update-tap.sh v0.2.0` prints the formula without committing.

## License

MIT, see [LICENSE](LICENSE). Ported behaviour from
[ankitpokhrel/jira-cli](https://github.com/ankitpokhrel/jira-cli) (MIT) via jt.
