#!/usr/bin/env bash
# Stub judge. Usage: judge/run.sh <candidate-checkout>
#
# The Judge workflow runs this file from the judging revision named by the
# protected marker judge/JUDGING_REVISION on the default branch, never from the
# pull request. The candidate checkout is the kernel under test.
#
# Today it proves only that the candidate workspace builds and lists the
# scenarios it would run. The real runner, reference model and checker replace
# this stub; until then it must not be read as conformance.
set -euo pipefail

candidate=${1:?usage: judge/run.sh <candidate-checkout>}
judge_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

if [[ ! -f "$candidate/Cargo.toml" ]]; then
  echo "judge: candidate has no Cargo.toml at $candidate" >&2
  exit 2
fi

echo "judge: building candidate workspace"
(cd "$candidate" && cargo build --workspace --locked)

shopt -s nullglob
scenarios=("$judge_dir"/scenarios/*.toml)
echo "judge: ${#scenarios[@]} scenario(s) defined"
# Fail closed: a defined scenario must never pass by being skipped.
if ((${#scenarios[@]} > 0)); then
  echo "judge: scenarios are defined but the runner is not implemented" >&2
  exit 3
fi

echo "judge: stub verdict pass (no scenarios yet)"
