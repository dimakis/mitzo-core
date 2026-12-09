#!/usr/bin/env bash
# Offline tests for scripts/admin/rulesets.sh, which decides whether the live
# rulesets bind the gate statuses to the status App. Needs jq; no network.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
rulesets=$(cd "$here/../../.github/rulesets" && pwd)
# shellcheck source=rulesets.sh
. "$here/rulesets.sh"
failed=0

expect() { # expect pass|fail LABEL COMMAND...
  local want=$1 label=$2 got
  shift 2
  if "$@"; then got=pass; else got=fail; fi
  if [[ $got == "$want" ]]; then
    echo "ok   $label"
  else
    echo "FAIL $label: expected $want, got $got"
    failed=1
  fi
}

# Every mutation is built here, at the top level, so a jq error stops the run
# under `set -e` instead of passing as an expected mismatch.
DEFS='def checks: .rules[] | select(.type == "required_status_checks") | .parameters.required_status_checks;'
mutate() { jq -ce "$DEFS $2" <<<"$1"; }

want=$(render_ruleset "$rulesets/main.json" 42)
paths=$(render_ruleset "$rulesets/protected-paths.json" 42)
bound=$(mutate "$want" '[checks[] | select(.integration_id == 42) | .context] | sort')
actions=$(mutate "$want" '[checks[] | select(.integration_id == 15368)] | length')
stray_zero=$(mutate "$want" '(checks) += [{context: "Other", integration_id: 0}]')

# Rendering.
expect pass "both gate statuses are bound to the App ID" \
  test "$bound" == '["Centaur final LGTM","Judge (default branch)"]'
expect pass "GitHub Actions checks stay bound to GitHub Actions" test "$actions" == 3
expect fail "no integration_id 0 is left in main" ruleset_unbound "$want"
expect pass "a 0 outside the gate statuses is reported" ruleset_unbound "$stray_zero"
expect pass "main binds the gate statuses" ruleset_binds_gates "$want"
expect fail "protected-paths binds no gate status" ruleset_binds_gates "$paths"

# Matching against a live ruleset, which GitHub returns with extra fields.
live=$(mutate "$want" '.id = 7 | .source = "o/r"
  | (.rules[] | select(.type == "pull_request") | .parameters.required_reviewers) = []
  | (checks) |= reverse')
to_actions=$(mutate "$live" '(checks[] | select(.context == "Centaur final LGTM") | .integration_id) = 15368')
no_id=$(mutate "$live" '(checks[] | select(.context == "Judge (default branch)")) |= del(.integration_id)')
no_ci=$(mutate "$live" '(checks) |= map(select(.context != "CI"))')
extra=$(mutate "$live" '(checks) += [{context: "Judge (default branch)"}]')
evaluate=$(mutate "$live" '.enforcement = "evaluate"')
bypass=$(mutate "$live" '.bypass_actors = [{actor_id: 5, actor_type: "RepositoryRole", bypass_mode: "always"}]')
not_strict=$(mutate "$live" '(.rules[] | select(.type == "required_status_checks") | .parameters.strict_required_status_checks_policy) = false')

expect pass "matches with server-added fields and reordered checks" ruleset_matches "$want" "$live"
expect fail "a gate status bound to GitHub Actions" ruleset_matches "$want" "$to_actions"
expect fail "a gate status with no integration_id" ruleset_matches "$want" "$no_id"
expect fail "a required check missing" ruleset_matches "$want" "$no_ci"
expect fail "an extra, unbound gate entry" ruleset_matches "$want" "$extra"
expect fail "enforcement evaluate" ruleset_matches "$want" "$evaluate"
expect fail "a bypass actor added" ruleset_matches "$want" "$bypass"
expect fail "strict up-to-date policy off" ruleset_matches "$want" "$not_strict"

if ((failed)); then
  echo "provision tests failed"
  exit 1
fi
echo "provision tests: ok"
