#!/usr/bin/env bash
# Tests for ci-scope.sh: it fails closed, and a move into apps/ is not an
# apps-only change.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
scope="$here/ci-scope.sh"
work=$(mktemp -d "${TMPDIR:-/tmp}/ci-scope.XXXXXX")
trap 'rm -rf "$work"' EXIT
fail=0

expect() {
  local want=$1 got=$2 what=$3
  if [[ "$got" != "$want" ]]; then
    echo "FAIL: $what: want $want, got $got" >&2
    fail=1
  else
    echo "ok: $what"
  fi
}

list() {
  printf '%s\n' "$@" > "$work/changed"
  echo "$work/changed"
}

expect kernel=true "$(bash "$scope" push "$(list apps/gateway/src/lib.rs)")" "a push runs everything"
expect kernel=true "$(bash "$scope" "" "$(list apps/gateway/src/lib.rs)")" "no event runs everything"
: > "$work/empty"
expect kernel=true "$(bash "$scope" pull_request "$work/empty" 2>/dev/null)" "an empty diff runs everything"
expect kernel=false "$(bash "$scope" pull_request "$(list apps/gateway/src/lib.rs apps/client/src/main.tsx)" 2>/dev/null)" "apps only"
expect kernel=true "$(bash "$scope" pull_request "$(list apps/gateway/src/lib.rs Cargo.lock)")" "the lock file runs everything"
expect kernel=true "$(bash "$scope" pull_request "$(list apps/x crates/kernel/src/lib.rs)")" "a kernel path runs everything"
expect kernel=true "$(bash "$scope" pull_request "$(list appsx/y)")" "a look-alike path runs everything"
expect kernel=true "$(bash "$scope" pull_request "$work/missing" 2>/dev/null)" "an unreadable list runs everything"

# A real repository: moving a kernel file into apps/ lists both paths.
repo="$work/repo"
git init -q "$repo"
git -C "$repo" config user.email ci@example.invalid
git -C "$repo" config user.name ci
mkdir -p "$repo/crates/k/tests" "$repo/apps"
echo "a test with enough content to be detected as a rename" > "$repo/crates/k/tests/t.rs"
git -C "$repo" add -A
git -C "$repo" -c commit.gpgsign=false commit -qm base
git -C "$repo" mv crates/k/tests/t.rs apps/t.rs
git -C "$repo" -c commit.gpgsign=false commit -qm move
expect kernel=true "$(cd "$repo" && bash "$scope" pull_request 2>/dev/null)" "a move into apps/ runs everything"
echo "more" >> "$repo/apps/t.rs"
git -C "$repo" -c commit.gpgsign=false commit -qam edit
expect kernel=false "$(cd "$repo" && bash "$scope" pull_request 2>/dev/null)" "an edit inside apps/ is apps only"

# No parent commit: the diff fails, so everything runs.
solo="$work/solo"
git init -q "$solo"
git -C "$solo" config user.email ci@example.invalid
git -C "$solo" config user.name ci
mkdir -p "$solo/apps" && echo x > "$solo/apps/x"
git -C "$solo" add -A
git -C "$solo" -c commit.gpgsign=false commit -qm only
expect kernel=true "$(cd "$solo" && bash "$scope" pull_request 2>/dev/null)" "no base commit runs everything"

exit "$fail"
