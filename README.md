# rjira

A keyboard-driven **Jira Cloud and Data Center / Server** client for the terminal: a k9s-style UI to
browse issues, change status, comment and assign, plus a small CLI for
scripts. One static binary, written in Rust.

It replaces `jt` (Go). Your jt config and `JT_API_TOKEN` keep working; see
[Coming from jt](#coming-from-jt).

## 1. Install

**Homebrew (macOS on Apple Silicon; Linux on ARM or x86_64):**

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
| `e` | edit summary, priority, labels, description or assignee |
| `E` | edit the description in `$EDITOR` |
| `n` | new issue (`tab` moves between fields, `ctrl+s` creates) |
| `w` | log work: `1h 30m reviewed PR` (must start with a duration) |
| `W` | watch / unwatch |
| `L` | link to another issue (`blocks`, `relates to`, ...) |
| `m` / `B` | move to a sprint / to the backlog |
| `K` / `J` | rank up / down |
| `D` | delete (asks first) |
| `o` | open in the browser |
| `y` / `Y` / `b` | copy key / URL / git branch name (`feat/KEY-slug`, `fix/` for bugs) |
| `enter` | full issue: description, links, sub-tasks, comments, URL |

Mark issues with `v` (or all with `V`), then `t`, `a`, `A`, `W`, `m` or `B`
act on all marked issues. `esc` clears the marks. In the comment box and the
new-issue form, `ctrl+e` opens `$EDITOR` (`$VISUAL` first, default `vi`).

`m` needs the board id: run `rjira boards` and add it to the project in the
config (`board: {id: 42}`). Kanban boards have no sprints, so Jira answers
"The board does not support sprints".

Whenever an issue is selected, the status bar shows the main keys.

Getting around:

| Key | Does |
|---|---|
| `j` `k` `gg` `G` `ctrl+d` `ctrl+u` | move |
| `esc` / `h` / `q` | back (`q` quits at the top) |
| `/` | filter the current list |
| `tab` | cycle views: home, issues, board, sprint, backlog, recent |
| `p` | toggle the preview pane beside lists (110+ columns wide) |
| `space` | menu: lists, another user, switch project |
| `:` | command line, see below |
| `ctrl+k` | search: text as you type, `#12` jump to key, `>JQL`, `@name`, `*saved` |
| `ctrl+p` | switch project: saved ones first, then every project you can see |
| `ctrl+r` | refresh |
| `?` | all keys |

Commands (`:`):

| Command | Shows |
|---|---|
| `:mine` `:issues` `:sprint` `:backlog` `:recent` `:watching` `:reported` `:bugs` `:updated` | built-in lists |
| `:user ada` (or `space U`) | **someone else's** unresolved issues, across projects |
| `:query NAME` / `:query JQL` | a saved query from the config, or raw JQL |
| `:project OPS` / `:project -` | switch project / back to the previous one |
| `:home` | **My work**: in progress, up next, due this week, watching, reported |
| `:board` | the project's board: the active sprint (scrum) or open work |
| `:epics` / `:epic KEY` | epics with child progress bars / the issues in an epic |
| `:save NAME` | save the current list's JQL as `:NAME` (and `*NAME` in search) |
| `:theme [NAME]` | tokyonight, catppuccin, gruvbox or nord (saved to the config) |
| `:export [csv\|md] [path]` | write the current view's issues to a file |
| `:DATA-12` | open an issue |

Long lists load more pages as you scroll.

On the **board**, `h`/`l` pick a column, `j`/`k` a card, `H`/`L` move the
card one column left or right (rjira picks the transition into that
column's status), `[`/`]` switch sprints and `S` shows stats. The other issue
keys (`t`, `c`, `a`, `e`, ...) work on the selected card. Scrum boards show
the active sprint; kanban and team-managed boards show open work plus
anything resolved in the last two weeks.

On **home**, `[`/`]` jump between sections and `O` opens a section as a list.

**Notifications**: every 5 minutes rjira checks issues you watch or are
assigned and shows a message when one changed since the last check. The first
check only records the current state. Set `tui.watch_interval` (`30s`, `5m`,
`1h`, or `0` to turn it off) and `tui.bell: true` for a terminal bell.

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

rjira create -t Bug -s "Nightly load fails" -d -  < notes.md
rjira edit DATA-12 --priority High --labels "etl nightly"
rjira edit DATA-12 -e                # description in $EDITOR
rjira assign DATA-12 ada             # name or email, "me" or "none"
rjira worklog DATA-12 1h 30m reviewed PR
rjira link DATA-12 blocks DATA-13    # or "is blocked by", "relates to", ...
rjira unlink DATA-12 DATA-13
rjira watch DATA-12                  # --off to stop
rjira delete DATA-12                 # type the key to confirm, or --yes
git switch -c "$(rjira branch DATA-12)"

rjira boards                         # board ids, for `board:` in the config
rjira sprint list                    # active and future sprints
rjira sprint add 57 DATA-12 DATA-13
rjira backlog DATA-12
rjira rank DATA-12 --before DATA-9
rjira releases                       # unreleased fix versions (--all for every one)
rjira project list                   # projects you can see
rjira project use ops                # make it the default

rjira standup --copy                 # yesterday / today / blockers as markdown
rjira find retry                     # same syntax as ctrl+k: #12 >JQL @name *saved
rjira me; rjira serverinfo
```

Aliases live in the config and expand to rjira commands; `$1`, `$2` are
arguments and any extra arguments are appended:

```yaml
aliases:
  start: move $1 "In Progress"     # rjira start DATA-12
  wip: list --jql 'assignee = currentUser() AND statusCategory = "In Progress"'
```

## Config

`~/.config/rjira/config.yml` (`RJIRA_CONFIG_FILE` overrides it):

```yaml
server: https://<site>.atlassian.net
login: you@example.com        # your Atlassian account email
installation: Cloud
current_project: data
projects:
  data: {project: {key: DATA}, board: {id: 42}}   # board: for sprints (m)
  ops:  {project: {key: OPS}}
my_projects: [DATA, OPS]      # optional: picker and every search use only these
saved_queries:                # :query NAME and *name in search
  blocked: project = {project} AND status = Blocked
theme: tokyonight              # catppuccin, gruvbox, nord
tui:
  start: mine                 # or home, board, issues, sprint, backlog, ...
  watch_interval: 5m          # 0 turns notifications off
  bell: false
```

The token never goes in this file.

`my_projects` is for sites with many projects. When it is set, the project
picker (ctrl+p) lists only these projects and never asks Jira for the full
list. Every search (mine, watching, recent, home, text search, your own JQL)
is limited to `project in (...)` of them, unless the query already names a
project. `rjira project list --all` still lists every project you can see.

For **Jira Data Center / Server**, set `installation: Local` (any value other
than `Cloud` works) and choose the auth:

```yaml
server: https://jira.example.com   # your base URL, including any context path
installation: Local
auth_type: bearer                  # personal access token (Jira 8.14+)
login: jdoe                        # your username; optional with bearer
```

With `auth_type: bearer`, `RJIRA_API_TOKEN` holds a personal access token
(avatar > Profile > Personal Access Tokens). With `auth_type: basic` it holds
the password for `login`. On Data Center rjira uses REST v2, sends comments and
descriptions as plain text (wiki markup), and puts issues into an epic through
the Epic Link field.

## Troubleshooting

Run `rjira doctor` first. It stops at the first failed check and prints a fix.

| Symptom | Cause and fix |
|---|---|
| `Jira 401` | Wrong `login` (must be your Atlassian **email**) or an expired or revoked token. Create a new token. |
| `Jira 404` on an issue you can see in the browser | The token belongs to a different account than `login`. |
| `cannot reach` | Wrong site URL, or VPN/proxy down. |
| `Jira 401` on Data Center | With `auth_type: bearer`, the personal access token expired or was revoked. With `basic`, check `login` (your username) and the password, or switch to a personal access token. |
| `Jira 404` for every request on Data Center | `installation` is still `Cloud` (rjira calls `/rest/api/3`, which Data Center lacks). Set `installation: Local`. |
| Copy does nothing over SSH | rjira falls back to OSC 52. Enable clipboard access for it in your terminal (for tmux: `set -g set-clipboard on`). |

Reads are retried up to 3 times when Jira rate-limits (429) or a gateway
fails (502/503/504). Writes (status, comment, assign, create, ...) are never
retried, so they can't happen twice.

## Coming from jt

- If `~/.config/rjira/config.yml` doesn't exist, rjira reads
  `~/.config/jt/config.yml` as-is.
- `JT_API_TOKEN` (and jira-cli's `JIRA_API_TOKEN`) still work, and the `jt`
  keyring entry is checked too.
- Aliases use the same `aliases:` key but expand to rjira commands; jt's
  `issue list ...` expansions need rewriting.
- Epics use Cloud's `parent = KEY`; jt's `"Epic Link"` is Data Center only.
- Not in rjira yet: Jira Data Center.

## Development

```sh
cargo test                                   # unit and UI tests (fake Jira, no network)
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

The UI is pure state (`src/tui/app.rs`): keys queue jobs, worker threads call
Jira, and results come back as messages. Tests in `src/tui/tests.rs` drive it
against a fake backend and assert on the rendered screen.

`tests/cli.rs` runs the real binary against a stateful fake Jira
(`tests/fake_jira/`). The fake checks credentials and request bodies like
Cloud does, so every write (create, edit, move, comment, assign, worklog,
watch, link, sprint, rank, delete) is exercised end to end without a real
site. To try the UI against it:

```sh
cargo run --example fake_jira -- 8089 > /tmp/fake-jira.yml   # logs requests to stderr
RJIRA_CONFIG_FILE=/tmp/fake-jira.yml RJIRA_API_TOKEN=fake-token cargo run
```

It starts with DATA-1..3; state is lost when it exits.

### Releasing

```sh
# bump version in Cargo.toml, commit, then:
git tag v0.2.0 && git push origin main v0.2.0
gh run watch                                  # builds Linux, publishes the release; then scripts/release-mac.sh vX.Y.Z
scripts/update-tap.sh v0.2.0                  # writes Formula/rjira.rb in aakara-dev/homebrew-tap
brew update && brew upgrade rjira
```

`DRY_RUN=1 scripts/update-tap.sh v0.2.0` prints the formula without committing.

Step-by-step release, rollback and failure recovery: [docs/RUNBOOK.md](docs/RUNBOOK.md).

## License

MIT, see [LICENSE](LICENSE). Ported behaviour from
[ankitpokhrel/jira-cli](https://github.com/ankitpokhrel/jira-cli) (MIT) via jt.
