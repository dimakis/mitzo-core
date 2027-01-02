#!/usr/bin/env bash
# Check that a pull request title and its commits follow Conventional Commits.
# Usage: check-conventional-commits.sh <base-sha> <head-sha>
# The PR title is read from the PR_TITLE environment variable, because a squash
# merge uses it as the commit subject on the default branch. A rebase merge uses
# the commits' own subjects there.
set -euo pipefail

base=${1:?usage: check-conventional-commits.sh <base-sha> <head-sha>}
head=${2:?usage: check-conventional-commits.sh <base-sha> <head-sha>}
pattern='^(feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert)(\([a-z0-9._/-]+\))?!?: [^ ].{0,99}$'
failed=0

check() {
  if [[ ! "$2" =~ $pattern ]]; then
    echo "not a conventional commit ($1): $2" >&2
    failed=1
  fi
}

if [[ -n "${PR_TITLE:-}" ]]; then
  check "PR title" "$PR_TITLE"
fi

while IFS= read -r line; do
  sha=${line%% *}
  subject=${line#* }
  check "commit ${sha:0:12}" "$subject"
done < <(git log --no-merges --format='%H %s' "$base..$head")

if ((failed)); then
  echo "Use: type(scope): summary, where type is one of feat fix docs style refactor perf test build ci chore revert." >&2
  exit 1
fi
echo "conventional commits: ok"
