# Runbook: rjira releases and installs

**Owner:** rjira maintainer  ·  **Escalation:** none beyond the maintainer; open an issue on `aakara-dev/rjira`
**Dashboards:** https://github.com/aakara-dev/rjira/actions  ·  **Source:** `aakara-dev/rjira`, formula in `aakara-dev/homebrew-tap` (`Formula/rjira.rb`)

## What this does
A `v*` tag on `aakara-dev/rjira` makes `.github/workflows/release.yml` build
rjira for Linux (arm64 and x86_64) and publish a GitHub release. `scripts/update-tap.sh`
then points the Homebrew formula at it. If the release or the formula breaks,
`brew install aakara-dev/tap/rjira` fails or keeps installing the old version.
Nothing else depends on it.

## Symptoms
| Symptom | Likely cause | Go to |
|---|---|---|
| Need rjira on a new machine | first install | §1 |
| Want to ship a new version | release | §2 |
| Release workflow red, release stuck as **Draft** | a build failed | §3 |
| `update-tap.sh`: `missing rjira-vX.Y.Z-<target>.tar.gz.sha256` | release not published yet, or a build missing | §4 |
| `brew install`/`upgrade` fails with a SHA256 mismatch | the formula's checksum doesn't match the file | §5 |
| `brew upgrade rjira` says it's already up to date | tap not updated, or brew cache | §6 |
| rjira runs but says `Jira 401` / `no API token` | setup, not the release | §7 |

## 1. Install on a new machine

```bash
brew install aakara-dev/tap/rjira
rjira --version
```
Expect `rjira X.Y.Z`. On Linux, Homebrew installs the static musl build.

Set up the token and config (the token is never stored in the config file):
```bash
# Create a token at https://id.atlassian.com/manage-profile/security/api-tokens
echo 'export RJIRA_API_TOKEN=<REDACTED>' >> ~/.zshrc.local   # machine-local, never committed
source ~/.zshrc.local
rjira init      # asks for the site URL, your Atlassian email and the project key
rjira doctor
```
Expect every `doctor` line to say `ok`. If one fails, it prints the fix.

**Copying settings from another laptop:** copy `~/.config/rjira/config.yml`.
It holds the server, login, projects, saved queries and theme, but no token.

### Rollback
```bash
brew uninstall rjira            # removes the binary only; config stays in ~/.config/rjira
```

## 2. Release a new version

Run these from a clean `main` that has passed CI (the `ci` workflow is green).
```bash
cd ~/rjira-rs
git switch main && git pull --ff-only
cargo test --locked && cargo clippy --locked --all-targets -- -D warnings
# Bump the version in Cargo.toml (e.g. 0.1.0 -> 0.2.0), then:
cargo build --locked              # refreshes Cargo.lock with the new version
git commit -am "chore: release v0.2.0"
git tag v0.2.0
git push origin main v0.2.0
gh run watch -R aakara-dev/rjira  # pick the "release" run; takes about 10 minutes
```
Expect all jobs green: `draft`, 2 × `build`, `publish`.

Then build the Apple Silicon binary on your Mac and upload it (the macOS
runners queue for too long). It lints, tests and builds the tagged commit:
```bash
git switch --detach v0.2.0
scripts/release-mac.sh v0.2.0
git switch main
```

```bash
gh release view v0.2.0 -R aakara-dev/rjira --json isDraft,assets --jq '{isDraft, n: (.assets|length)}'
```
Expect `{"isDraft":false,"n":6}` (3 archives + 3 `.sha256`); 4 means the Mac upload is missing.

Then point the formula at the release:
```bash
DRY_RUN=1 scripts/update-tap.sh v0.2.0   # review the formula first
scripts/update-tap.sh v0.2.0             # commits Formula/rjira.rb with your gh login
```

### Verify
```bash
brew update && brew upgrade rjira && rjira --version
```
Expect the new version.

### Rollback
Point the formula back at the previous release. That release's files are
still on GitHub:
```bash
scripts/update-tap.sh v0.1.0             # rewrites Formula/rjira.rb for the old tag
brew update && brew reinstall rjira
```
Only then, if the new release should disappear:
```bash
gh release delete v0.2.0 -R aakara-dev/rjira --yes   # deletes the release and its files; the tag stays
```

## 3. Release workflow failed (release stuck as Draft)

A failed build never publishes; the draft just waits.

### Diagnose
```bash
gh run list -R aakara-dev/rjira --workflow release --limit 3
gh run view <run-id> -R aakara-dev/rjira --log-failed | tail -50
```
Common causes:
- **clippy/test failure** on one target: fix the code on `main`.
- **C toolchain error on a `*-linux-musl` target** (`aws-lc-sys`, `cc`,
  `musl-gcc`): a TLS dependency failed to build for musl. Reproduce it locally
  in a Linux container, or ask before changing TLS backends.
- **Runner or network error** (no code error in the log): rerun it.

### Remediate
Runner or network error:
```bash
gh run rerun <run-id> -R aakara-dev/rjira --failed
```
Code fix: the tag must point at the fixed commit. Users never saw the draft,
so re-tagging is safe:
```bash
gh release delete v0.2.0 -R aakara-dev/rjira --yes --cleanup-tag   # deletes the draft and the remote tag
git tag -d v0.2.0                                                   # deletes the local tag
# commit the fix on main, then:
git tag v0.2.0 && git push origin main v0.2.0
```
Never re-tag a version whose release was **published**. Bump to the next patch version instead.

### Verify
As in §2: `isDraft:false` and 8 assets.

## 4. `update-tap.sh` can't find a `.sha256`

```bash
gh release view v0.2.0 -R aakara-dev/rjira --json isDraft,assets --jq '{isDraft, names: [.assets[].name]}'
```
- `isDraft: true`: the workflow hasn't finished or failed. Go to §3.
- A target is missing from `names`: its build failed. Go to §3.
- Everything is there: re-run `scripts/update-tap.sh v0.2.0`. The script makes no change if it fails.

## 5. `brew` reports a SHA256 mismatch

The formula doesn't match the files (usually a re-tag after the tap was
updated).
```bash
scripts/update-tap.sh v0.2.0    # rewrites the checksums from the release's .sha256 files
brew update && brew cleanup rjira && brew upgrade rjira
```
### Verify
`rjira --version` shows the release.

## 6. `brew upgrade` doesn't see the new version

```bash
gh api repos/aakara-dev/homebrew-tap/contents/Formula/rjira.rb --jq .content | base64 -d | grep -m1 'version'
```
- Still the old version: run §2's `scripts/update-tap.sh vX.Y.Z`.
- New version: `brew update` (the local tap clone is stale), then `brew upgrade rjira`.

## 7. Runs, but can't talk to Jira

```bash
rjira doctor
```
| doctor says | Fix |
|---|---|
| `no API token` | `export RJIRA_API_TOKEN=...` (see §1). `JT_API_TOKEN`, `~/.netrc` and the keyring also work |
| `Jira 401` | wrong `login` (must be your Atlassian email) or an expired token: create a new one |
| `Jira 404` on every call against Data Center | `installation` is `Cloud`; set `installation: Local` and `auth_type: bearer` (see README, Config) |
| `cannot reach` | wrong site URL, or VPN/proxy is down |

## Escalate when
- A `*-linux-musl` build fails in the C toolchain twice after a rerun: stop
  re-tagging and fix the build first (§3).
- The tap commit fails with a permission error: `gh auth status` must show the
  `repo` scope for the account that owns `aakara-dev/homebrew-tap`.

## Known false alarms
- `brew audit` warnings about the `version` line in the formula: harmless for a personal tap.
- The first `ci` run on a new repo can queue for a few minutes before runners start.
