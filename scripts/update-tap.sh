#!/usr/bin/env bash
# Write Formula/rjira.rb for a published release and commit it to
# aakara-dev/homebrew-tap with your own `gh` login (no CI token needed).
#
#   scripts/update-tap.sh v0.1.0            # commit the formula
#   DRY_RUN=1 scripts/update-tap.sh v0.1.0  # print it instead
set -euo pipefail

REPO="aakara-dev/rjira"
TAP="aakara-dev/homebrew-tap"
FORMULA_PATH="Formula/rjira.rb"

tag="${1:-}"
if [[ ! "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "usage: $0 vX.Y.Z" >&2
  exit 2
fi
version="${tag#v}"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
gh release download "$tag" -R "$REPO" -p '*.sha256' -D "$tmp"

sha() {
  local f="$tmp/rjira-$tag-$1.tar.gz.sha256"
  [[ -s "$f" ]] || { echo "error: missing $(basename "$f") in release $tag" >&2; exit 1; }
  awk '{print $1}' "$f"
}
url() { echo "https://github.com/$REPO/releases/download/$tag/rjira-$tag-$1.tar.gz"; }

formula="$(cat <<RUBY
class Rjira < Formula
  desc "Keyboard-driven Jira TUI and CLI for Cloud and Data Center"
  homepage "https://github.com/$REPO"
  version "$version"
  license "MIT"

  on_macos do
    on_arm do
      url "$(url aarch64-apple-darwin)"
      sha256 "$(sha aarch64-apple-darwin)"
    end
    on_intel do
      url "$(url x86_64-apple-darwin)"
      sha256 "$(sha x86_64-apple-darwin)"
    end
  end

  on_linux do
    on_arm do
      url "$(url aarch64-unknown-linux-musl)"
      sha256 "$(sha aarch64-unknown-linux-musl)"
    end
    on_intel do
      url "$(url x86_64-unknown-linux-musl)"
      sha256 "$(sha x86_64-unknown-linux-musl)"
    end
  end

  def install
    bin.install "rjira"
    generate_completions_from_executable(bin/"rjira", "completions")
  end

  def caveats
    <<~EOS
      Set your Jira API token (or Data Center personal access token), then run the setup check:
        export RJIRA_API_TOKEN=...   # https://id.atlassian.com/manage-profile/security/api-tokens
        rjira init && rjira doctor
    EOS
  end

  test do
    assert_match "rjira #{version}", shell_output("#{bin}/rjira --version")
  end
end
RUBY
)"

if [[ "${DRY_RUN:-}" == 1 ]]; then
  printf '%s\n' "$formula"
  exit 0
fi

# The contents API needs the current blob sha to update an existing file.
current="$(gh api "repos/$TAP/contents/$FORMULA_PATH" --jq .sha 2>/dev/null || true)"
args=(-X PUT "repos/$TAP/contents/$FORMULA_PATH"
  -f message="rjira $version"
  -f content="$(printf '%s\n' "$formula" | base64 | tr -d '\n')")
[[ -n "$current" ]] && args+=(-f sha="$current")
gh api "${args[@]}" --jq '.commit.html_url'
echo "done: brew update && brew install aakara-dev/tap/rjira"
