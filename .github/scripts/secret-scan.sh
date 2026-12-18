#!/usr/bin/env bash
# Scan for secrets in what this run is about, and nothing else.
#
# Usage: PR_HEAD_SHA=<sha> secret-scan.sh EVENT [REPO]
#
# The checkout has every branch (fetch-depth 0), and `gitleaks git` alone
# scans `git log --all`: then a string on any other branch fails every pull
# request. So the scan names its commits:
#
# - pull_request: the checkout is GitHub's merge commit, whose first parent
#   is the base and whose second is the pull request's head. When HEAD^2 is
#   PR_HEAD_SHA (the event's pull_request.head.sha), the scan is
#   HEAD^1..HEAD^2, the pull request's own commits, each with its own diff,
#   so a secret added and later removed in the pull request still fails it.
#   Commits it merged in from main are main's, and main's push scans them.
# - anything else (a push to main): the whole history of HEAD.
#
# It fails closed: a pull request whose HEAD is not a merge commit with the
# pull request's head as its second parent (no PR_HEAD_SHA, a single-parent
# HEAD, or a checkout of the head itself, which may be a merge of main into
# the branch) is scanned like a push, over the whole history of HEAD. No
# event ever scans another branch.
set -euo pipefail

event=${1:?usage: PR_HEAD_SHA=<sha> secret-scan.sh EVENT [REPO]}
repo=${2:-.}
pr_head=${PR_HEAD_SHA:-}

range='HEAD'
if [[ "$event" == "pull_request" ]]; then
  second=$(git -C "$repo" rev-parse --verify --quiet 'HEAD^2' || true)
  if [[ -n "$pr_head" && -n "$second" && "$second" == "$(git -C "$repo" rev-parse --verify --quiet "$pr_head^{commit}" || true)" ]]; then
    range='HEAD^1..HEAD^2'
  else
    echo "secret-scan: HEAD is not the pull request's merge commit (second parent '${second:-none}', head '${pr_head:-unset}'); scanning its whole history" >&2
  fi
fi

if [[ "$range" == 'HEAD' ]]; then
  echo "secret-scan: the whole history of HEAD"
else
  echo "secret-scan: the pull request's own commits ($range)"
fi
git -C "$repo" log --oneline "$range" | sed 's/^/  /'
exec gitleaks git --redact --verbose --exit-code 1 --log-opts="$range" "$repo"
