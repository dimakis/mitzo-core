#!/usr/bin/env bash
# Fixture tests for check-status-writers.py: the repository passes, and each way
# a pull request could try to post or spoof a gate status is refused.
# Usage: test-check-status-writers.sh [python]
set -euo pipefail

python=${1:-python3}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd "$here/../.." && pwd)
check="$here/check-status-writers.py"
work=$(mktemp -d "${TMPDIR:-/tmp}/status-writers.XXXXXX")
trap 'rm -rf "$work"' EXIT
failed=0

fixture() {
  rm -rf "$work/case"
  mkdir -p "$work/case"
  cp -R "$repo/.github" "$work/case/.github"
}

expect() {
  local want=$1 label=$2 got
  if "$python" "$check" "$work/case" >"$work/out" 2>&1; then got=pass; else got=fail; fi
  if [[ "$got" == "$want" ]]; then
    echo "ok   $label"
    # VERBOSE=1 shows why each case was refused.
    if [[ -n "${VERBOSE:-}" ]]; then grep -v '^$' "$work/out" | sed 's/^/     /'; fi
  else
    echo "FAIL $label: expected $want, got $got"
    sed 's/^/     /' "$work/out"
    failed=1
  fi
}

fixture
expect pass "the repository as it is"

fixture
cat >"$work/case/.github/workflows/spoof.yml" <<'EOF'
name: Spoof
on: pull_request
permissions:
  statuses: write
jobs:
  spoof:
    runs-on: ubuntu-latest
    steps:
      - run: gh api -X POST repos/o/r/statuses/sha -f state=success -f context="Judge (default branch)"
EOF
expect fail "a pull_request workflow posting Judge (default branch) with statuses: write"

fixture
cat >"$work/case/.github/workflows/spoof.yml" <<'EOF'
name: Spoof
on: pull_request
jobs:
  spoof:
    runs-on: ubuntu-latest
    environment: centaur-status-writer
    steps:
      - uses: actions/create-github-app-token@v2
        with:
          app-id: ${{ vars.CENTAUR_STATUS_APP_ID }}
          private-key: ${{ secrets.CENTAUR_STATUS_APP_PRIVATE_KEY }}
EOF
expect fail "a pull_request workflow reaching for the status App key"

fixture
"$python" - "$work/case/.github/workflows/judge.yml" <<'EOF'
import sys
p = sys.argv[1]
s = open(p).read()
marker = "    steps:\n      - uses: actions/create-github-app-token@v2"
assert marker in s, "report job layout changed; update this test"
s = s.replace(marker, "    steps:\n      - uses: actions/checkout@v7\n      - uses: actions/create-github-app-token@v2", 1)
open(p, "w").write(s)
EOF
expect fail "the Judge report job checking out code"

fixture
"$python" - "$work/case/.github/workflows/judge.yml" <<'EOF'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("    environment: centaur-status-writer\n", "", 1)
open(p, "w").write(s)
EOF
expect fail "the Judge report job using the App key without the environment"

fixture
"$python" - "$work/case/.github/rulesets/main.json" <<'EOF'
import json, sys
p = sys.argv[1]
d = json.load(open(p))
for r in d["rules"]:
    if r["type"] == "required_status_checks":
        for c in r["parameters"]["required_status_checks"]:
            if c["context"] == "Judge (default branch)":
                c["integration_id"] = 15368
json.dump(d, open(p, "w"))
EOF
expect fail "the ruleset binding Judge (default branch) to GitHub Actions"

# Mutate the Judge's ruleset entry: drop its integration_id, null it, or add an
# unbound duplicate. Each lets any source satisfy the status.
ruleset_case() {
  fixture
  "$python" - "$work/case/.github/rulesets/main.json" "$1" <<'EOF'
import json, sys
p, mode = sys.argv[1], sys.argv[2]
d = json.load(open(p))
for r in d["rules"]:
    if r["type"] == "required_status_checks":
        checks = r["parameters"]["required_status_checks"]
        judge = next(c for c in checks if c["context"] == "Judge (default branch)")
        if mode == "missing":
            del judge["integration_id"]
        elif mode == "null":
            judge["integration_id"] = None
        elif mode == "duplicate":
            checks.append({"context": "Judge (default branch)"})
json.dump(d, open(p, "w"))
EOF
}

ruleset_case missing
expect fail "the ruleset's Judge entry without an integration_id"

ruleset_case null
expect fail "the ruleset's Judge entry with a null integration_id"

ruleset_case duplicate
expect fail "an extra, unbound Judge entry next to the bound one"

fixture
"$python" - "$work/case/.github/workflows/judge.yml" <<'EOF'
import sys
p = sys.argv[1]
s = open(p).read()
assert "\n  workflow_run:\n" in s, "Judge trigger layout changed; update this test"
s = s.replace("\n  workflow_run:\n", "\n  pull_request:\n  workflow_run:\n", 1)
open(p, "w").write(s)
EOF
expect fail "the Judge workflow gaining a pull_request trigger"

# PR events reach the Centaur writer only through the review-event signal.
fixture
"$python" - "$work/case/.github/workflows/centaur-gate.yml" <<'EOF'
import sys
p = sys.argv[1]
s = open(p).read()
assert "\n  workflow_run:\n" in s, "Centaur gate trigger layout changed; update this test"
s = s.replace("\n  workflow_run:\n", "\n  pull_request_target:\n    types: [opened, synchronize, reopened]\n  workflow_run:\n", 1)
open(p, "w").write(s)
EOF
expect fail "the Centaur gate regaining pull_request_target"

# Variants that avoid literal names: each must be refused by the allowlist.
add_workflow() {
  fixture
  cat >"$work/case/.github/workflows/variant.yml"
}

add_workflow <<'EOF'
name: Variant
on: push
permissions: {}
jobs:
  leak:
    runs-on: ubuntu-latest
    steps:
      - run: echo '${{ toJSON(secrets) }}' > /dev/null
EOF
expect fail "toJSON(secrets) outside a status-writer job"

add_workflow <<'EOF'
name: Variant
on: push
permissions: {}
jobs:
  leak:
    runs-on: ubuntu-latest
    steps:
      - run: echo '${{ secrets[format('{0}_{1}', 'CENTAUR_STATUS_APP', 'PRIVATE_KEY')] }}'
EOF
expect fail "an indexed, assembled secret name"

add_workflow <<'EOF'
name: Variant
on: push
permissions: {}
env:
  K: ${{ secrets.CENTAUR_STATUS_APP_PRIVATE_KEY }}
jobs:
  plain:
    runs-on: ubuntu-latest
    steps:
      - run: true
EOF
expect fail "a secret in the workflow-level env, inherited by every job"

add_workflow <<'EOF'
name: Variant
on: push
permissions: {}
jobs:
  call:
    uses: ./.github/workflows/other.yml
    secrets: inherit
EOF
expect fail "a reusable workflow receiving secrets: inherit"

add_workflow <<'EOF'
name: Variant
on: push
permissions: {}
jobs:
  env:
    runs-on: ubuntu-latest
    environment: ${{ format('{0}-status-writer', 'centaur') }}
    steps:
      - run: true
EOF
expect fail "an environment named by an expression"

add_workflow <<'EOF'
name: Variant
on: push
permissions: {}
jobs:
  post:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/github-script@v9
        with:
          script: |
            const name = ['Judge', '(default', 'branch)'].join(' ');
            await github.rest.repos.createCommitStatus({owner: 'o', repo: 'r', sha: 's', state: 'success', context: name});
EOF
expect fail "a status name split across strings, posted through the status API"

add_workflow <<'EOF'
name: Variant
on: push
jobs:
  noperm:
    runs-on: ubuntu-latest
    steps:
      - run: true
EOF
expect fail "a workflow without top-level permissions"

fixture
"$python" - "$work/case/.github/workflows/judge.yml" <<'EOF'
import sys
p = sys.argv[1]
s = open(p).read()
marker = "      - name: Post `Judge (default branch)` on the pull request head\n"
assert marker in s, "report job layout changed; update this test"
s = s.replace(marker, "      - run: git clone https://github.com/o/r candidate\n" + marker, 1)
open(p, "w").write(s)
EOF
expect fail "the Judge report job cloning code with git"

fixture
"$python" - "$work/case/.github/workflows/judge.yml" <<'EOF'
import sys
p = sys.argv[1]
s = open(p).read()
marker = "    steps:\n      - uses: actions/create-github-app-token@v2"
assert marker in s, "report job layout changed; update this test"
s = s.replace(marker, "    steps:\n      - uses: some/fetch-code@v1\n      - uses: actions/create-github-app-token@v2", 1)
open(p, "w").write(s)
EOF
expect fail "the Judge report job using a non-allowlisted action"

if ((failed)); then
  echo "status-writer tests failed"
  exit 1
fi
echo "status-writer tests: ok"
