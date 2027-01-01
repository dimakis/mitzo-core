#!/usr/bin/env bash
# Tests for secret-scan.sh, against throwaway repositories. Needs gitleaks on
# PATH (the Secrets scan job installs the pinned one first).
#
# The flagged string is assembled at run time, so this file holds none.
set -euo pipefail

scan="$(cd "$(dirname "$0")" && pwd)/secret-scan.sh"
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/secret-scan-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
failures=0

# An AWS-style access key ID, the same on every run and not a real one. It is
# fixed because gitleaks skips a key whose Shannon entropy is 3 bits or less,
# which a random key now and then is. This one has 19 different characters in
# 20 (4.2 bits), so it is always flagged; the control in case 1 fails if not.
secret() {
  printf '%s' 'AK' 'IA' 'Q7RZ' '2MWX' '5TNB' '4VHC'
}

g() { git -C "$repo" -c user.name=test -c user.email=secret-scan-test -c commit.gpgsign=false "$@"; }

commit() { # FILE TEXT
  printf '%s\n' "$2" > "$repo/$1"
  g add "$1"
  g commit -q -m "add $1"
}

# A repository like the pull-request checkout: main, a pull request branch,
# another branch, and GitHub's merge commit of the pull request into main,
# checked out detached. MAIN_TEXT is committed to main before the pull
# request branches off, then covered by a clean commit, so only a scan of
# main's history (not of its tip) can see it.
setup() { # PR_TEXT OTHER_TEXT [MAIN_TEXT]
  repo=$(mktemp -d "$work/repo.XXXXXX")
  git init -q -b main "$repo"
  commit README "hello"
  if [[ -n "${3:-}" ]]; then
    commit main.txt "$3"
    commit main.txt "clean"
  fi
  g checkout -q -b other
  commit other.txt "$2"
  g checkout -q main
  g checkout -q -b pr
  commit pr.txt "$1"
  merge_pr
}

merge_pr() { # GitHub's merge commit of pr into main, detached.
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

# The pull-request event, as the workflow runs it, with the PR's head.
pr_scan() { PR_HEAD_SHA=$(g rev-parse pr) bash "$scan" pull_request "$repo"; }

# 1. A flagged string on another branch.
setup "clean" "key = $(secret)"
expect fail "control: the old all-branches scan fails on another branch's string" \
  gitleaks git --redact --exit-code 1 "$repo"
expect pass "a pull request passes when only another branch carries a flagged string" pr_scan
expect pass "a push passes when only another branch carries a flagged string" \
  bash "$scan" push "$repo"

# 2. A flagged string in the pull request's own commit.
setup "key = $(secret)" "clean"
expect fail "a pull request fails on a flagged string in its own commit" pr_scan

# 3. Added, then removed, in the pull request: its history still holds it.
setup "key = $(secret)" "clean"
g checkout -q pr
commit pr.txt "removed"
merge_pr
expect fail "a pull request fails on a flagged string it added and then removed" pr_scan

# 4. A flagged string in an older commit on main, covered by a clean one.
setup "clean" "clean" "key = $(secret)"
expect pass "a pull request scans only its own commits, not main's history" pr_scan
expect fail "a push scans main's whole history, not only its tip" \
  bash "$scan" push "$repo"

# 5. Fail closed, over the whole history: each way HEAD is not the pull
# request's merge commit with the PR's head as its second parent.
setup "clean" "clean" "key = $(secret)"
expect fail "a pull request without PR_HEAD_SHA is scanned over its whole history" \
  bash "$scan" pull_request "$repo"
expect fail "a pull request whose PR_HEAD_SHA is not HEAD^2 is scanned over its whole history" \
  env PR_HEAD_SHA="$(g rev-parse main)" bash "$scan" pull_request "$repo"
g checkout -q main
expect fail "a pull request whose HEAD is not a merge commit is scanned over its whole history" \
  env PR_HEAD_SHA="$(g rev-parse pr)" bash "$scan" pull_request "$repo"
# The pull request's head checked out, itself a merge of main into the
# branch: HEAD^1..HEAD^2 would be main's commits, and the PR's own skipped.
commit later.txt "clean"
g checkout -q pr
g merge -q --no-ff --no-edit main
expect fail "a pull request head that merged main in is scanned over its whole history" \
  env PR_HEAD_SHA="$(g rev-parse HEAD)" bash "$scan" pull_request "$repo"

if [[ $failures -gt 0 ]]; then
  echo "secret-scan tests: $failures failure(s)"
  exit 1
fi
echo "secret-scan tests: ok"
