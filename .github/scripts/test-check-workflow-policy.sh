#!/usr/bin/env bash
# Tests for check-workflow-policy.sh over small workflow fixtures.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
check="$here/check-workflow-policy.sh"
work=$(mktemp -d "${TMPDIR:-/tmp}/workflow-policy.XXXXXX")
trap 'rm -rf "$work"' EXIT
fail=0

case_dir() {
  local name=$1
  mkdir -p "$work/$name"
  cat > "$work/$name/ci.yml"
  echo "$work/$name"
}

expect() {
  local want=$1 dir=$2 what=$3 got
  if bash "$check" "$dir" > /dev/null 2>&1; then got=pass; else got=fail; fi
  if [[ "$got" != "$want" ]]; then
    echo "FAIL: $what: want $want, got $got" >&2
    fail=1
  else
    echo "ok: $what"
  fi
}

expect pass "$(case_dir opted-out <<'YAML'
jobs:
  client:
    steps:
      - uses: actions/checkout@v7
      - uses: actions/setup-node@v5
        if: always()
        with:
          node-version-file: apps/client/.nvmrc
          package-manager-cache: false
      - name: next
        run: npm ci
YAML
)" "setup-node with the opt-out passes"

expect fail "$(case_dir missing <<'YAML'
jobs:
  client:
    steps:
      - uses: actions/setup-node@v5
        with:
          node-version-file: apps/client/.nvmrc
      - name: next
        run: npm ci
YAML
)" "setup-node without the opt-out fails"

expect fail "$(case_dir opt-out-in-next-step <<'YAML'
jobs:
  client:
    steps:
      - uses: actions/setup-node@v5
      - name: next
        with:
          package-manager-cache: false
YAML
)" "an opt-out in the next step does not count"

expect fail "$(case_dir opted-in <<'YAML'
jobs:
  client:
    steps:
      - uses: actions/setup-node@v5
        with:
          package-manager-cache: true
YAML
)" "package-manager-cache: true fails"

expect fail "$(case_dir last-step <<'YAML'
jobs:
  client:
    steps:
      - run: echo first
      - uses: actions/setup-node@v5
YAML
)" "the last step without the opt-out fails"

expect fail "$(case_dir other-setup <<'YAML'
jobs:
  go:
    steps:
      - uses: actions/setup-go@v5
        with:
          package-manager-cache: false
YAML
)" "another setup action fails"

expect fail "$(case_dir double-quoted <<'YAML'
jobs:
  client:
    steps:
      - uses: "actions/setup-node@v5"
        with:
          node-version-file: apps/client/.nvmrc
YAML
)" "a double-quoted setup-node without the opt-out fails"

expect fail "$(case_dir single-quoted-other <<'YAML'
jobs:
  go:
    steps:
      - uses: 'actions/setup-go@v5'
YAML
)" "a single-quoted other setup action fails"

expect pass "$(case_dir quoted-opted-out <<'YAML'
jobs:
  client:
    steps:
      - "uses": "actions/setup-node@v5"
        with:
          "package-manager-cache": "false" # no npm cache
YAML
)" "a quoted setup-node with a quoted opt-out passes"

expect fail "$(case_dir cache-action <<'YAML'
jobs:
  build:
    steps:
      - uses: actions/cache@v4
YAML
)" "a cache action fails"

expect pass "$(case_dir plain <<'YAML'
jobs:
  build:
    steps:
      - uses: actions/checkout@v7
      - run: cargo test
YAML
)" "no setup action passes"

exit "$fail"
