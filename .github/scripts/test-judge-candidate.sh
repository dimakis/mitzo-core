#!/usr/bin/env bash
# Tests for judge-candidate.sh: forks and missing event data are refused.
set -euo pipefail

script="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/judge-candidate.sh"
repo=owner/mitzo-core
a=1111111111111111111111111111111111111111
b=2222222222222222222222222222222222222222
failed=0

expect() {
  local want=$1 label=$2 got out
  shift 2
  if out=$(bash "$script" "$@" 2>/dev/null); then got="ok:$out"; else got=refused; fi
  if [[ "$got" == "$want" ]]; then
    echo "ok   $label"
  else
    echo "FAIL $label: expected $want, got $got"
    failed=1
  fi
}

expect "ok:$a" "same-repository pull request run judges its head" workflow_run "$repo" "$repo" "$a" "$b"
expect refused "fork pull request run is refused" workflow_run "$repo" someone/mitzo-core "$a" "$b"
expect refused "missing head repository counts as a fork" workflow_run "$repo" "" "$a" "$b"
expect refused "missing head SHA is refused, never falls back" workflow_run "$repo" "$repo" "" "$b"
expect refused "short head SHA is refused" workflow_run "$repo" "$repo" "1111111" "$b"
expect "ok:$b" "push judges the pushed commit" push "$repo" "" "" "$b"
expect "ok:$b" "manual run judges its commit" workflow_dispatch "$repo" "" "" "$b"
expect refused "any other event is refused" pull_request_target "$repo" "$repo" "$a" "$b"

if ((failed)); then
  echo "judge-candidate tests failed"
  exit 1
fi
echo "judge-candidate tests: ok"
