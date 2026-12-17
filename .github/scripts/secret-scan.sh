#!/usr/bin/env bash
# Scan for secrets in what this run is about, and nothing else.
#
# Usage: secret-scan.sh EVENT [REPO]
#
# The checkout has every branch (fetch-depth 0), and `gitleaks git` alone
# scans `git log --all`: then a string on any other branch fails every pull
# request. So the scan names its commits:
#
# - pull_request: the checkout is GitHub's merge commit, whose first parent
#   is the base and whose second is the pull request's head. The scan is
#   HEAD^1..HEAD^2, the pull request's own commits, each with its own diff,
#   so a secret added and later removed in the pull request still fails it.
#   Commits it merged in from main are main's, and main's push scans them.
# - anything else (a push to main): the whole history of HEAD.
#
# It fails closed: a pull request whose checkout is not a two-parent merge
# commit is scanned like a push, over the whole history of HEAD. No event
# ever scans another branch.
set -euo pipefail

event=${1:?usage: secret-scan.sh EVENT [REPO]}
repo=${2:-.}

if [[ "$event" == "pull_request" ]] && git -C "$repo" rev-parse --verify --quiet 'HEAD^2' > /dev/null; then
  range='HEAD^1..HEAD^2'
  echo "secret-scan: the pull request's own commits ($range)"
else
  if [[ "$event" == "pull_request" ]]; then
    echo "secret-scan: HEAD is not a merge commit; scanning its whole history" >&2
  fi
  range='HEAD'
  echo "secret-scan: the whole history of HEAD"
fi

git -C "$repo" log --oneline "$range" | sed 's/^/  /'
exec gitleaks git --redact --verbose --exit-code 1 --log-opts="$range" "$repo"
