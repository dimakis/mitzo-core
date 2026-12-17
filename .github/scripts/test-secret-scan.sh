#!/usr/bin/env bash
# Tests for secret-scan.sh, against throwaway repositories. Needs gitleaks on
# PATH (the Secrets scan job installs the pinned one first).
#
# The flagged string is made at run time, so this file holds none.
set -euo pipefail

scan="$(cd "$(dirname "$0")" && pwd)/secret-scan.sh"
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/secret-scan-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
failures=0

# An AWS-style access key ID, random each run.
secret() {
  printf 'AK%s%s' 'IA' "$(LC_ALL=C tr -dc 'A-Z2-7' < /dev/urandom | head -c 16)"
}

g() { git -C "$repo" -c user.name=test -c user.email=test@example.invalid -c commit.gpgsign=false "$@"; }

commit() { # FILE TEXT
  printf '%s\n' "$2" > "$repo/$1"
  g add "$1"
  g commit -q -m "add $1"
}

# A repository like the pull-request checkout: main, a pull request branch,
# another branch, and GitHub's merge commit of the pull request into main,
# checked out detached.
setup() { # PR_TEXT OTHER_TEXT
  repo=$(mktemp -d "$work/repo.XXXXXX")
  git init -q -b main "$repo"
  commit README "hello"
  g checkout -q -b other
  commit other.txt "$2"
  g checkout -q main
  g checkout -q -b pr
  commit pr.txt "$1"
  g checkout -q --detach main
  g merge -q --no-ff --no-edit pr
}

expect() { # WANT(pass|fail) LABEL COMMAND...
  local want=$1 label=$2 got
  shift 2
  # A failure counts only when gitleaks reported a leak, never for an error.
  if "$@" > "$work/out" 2>&1; then
    got=pass
  elif grep -q 'leaks found: [1-9]' "$work/out"; then
    got=fail
  else
    got=error
  fi
  if [[ "$got" == "$want" ]]; then
    echo "ok   $label"
  else
    echo "FAIL $label: wanted $want, got $got"
    sed 's/^/     /' "$work/out"
    failures=$((failures + 1))
  fi
}

# 1. A flagged string on another branch.
setup "clean" "key = $(secret)"
expect fail "control: the old all-branches scan fails on another branch's string" \
  gitleaks git --redact --exit-code 1 "$repo"
expect pass "a pull request passes when only another branch carries a flagged string" \
  bash "$scan" pull_request "$repo"
expect pass "a push passes when only another branch carries a flagged string" \
  bash "$scan" push "$repo"

# 2. A flagged string in the pull request's own commit.
setup "key = $(secret)" "clean"
expect fail "a pull request fails on a flagged string in its own commit" \
  bash "$scan" pull_request "$repo"

# 3. Added, then removed, in the pull request: its history still holds it.
setup "key = $(secret)" "clean"
g checkout -q pr
commit pr.txt "removed"
g checkout -q --detach main
g merge -q --no-ff --no-edit pr
expect fail "a pull request fails on a flagged string it added and then removed" \
  bash "$scan" pull_request "$repo"

# 4. A flagged string already on main: the push scan finds it.
setup "clean" "clean"
g checkout -q main
commit main.txt "key = $(secret)"
expect fail "a push fails on a flagged string in main's history" \
  bash "$scan" push "$repo"

# 5. Fail closed: a pull-request checkout that is not a merge commit is
# scanned over its whole history.
setup "clean" "clean"
g checkout -q main
commit main.txt "key = $(secret)"
expect fail "a pull request without a merge commit is scanned over its whole history" \
  bash "$scan" pull_request "$repo"

if [[ $failures -gt 0 ]]; then
  echo "secret-scan tests: $failures failure(s)"
  exit 1
fi
echo "secret-scan tests: ok"
