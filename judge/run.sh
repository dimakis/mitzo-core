#!/usr/bin/env bash
# Judge entry point. Usage: judge/run.sh <candidate-checkout>
#
# The Judge workflow runs this file from the judging revision named by the
# protected marker judge/JUDGING_REVISION on the default branch, never from the
# pull request. The candidate checkout is the kernel under test.
#
# It builds the judge's runner (judge/runner, built from this judging revision,
# never from the candidate), builds the candidate workspace, then runs the
# scenarios in judge/scenarios/ against the candidate. The runner fails closed:
# a scenario that fails, errors, is skipped or does not run refuses the
# candidate, and no adapter can drive a kernel candidate yet, so any defined
# scenario refuses it.
#
# While no scenarios are defined the judge passes with an explicit
# "NOT CONFORMANCE" verdict (--allow-empty below): it then proves only that the
# candidate builds. Remove --allow-empty once real scenarios land.
#
# Integrity limit. The candidate's build scripts and proc macros run as the
# same user as the judge, so until the candidate build is contained they can
# change anything the judge can, including the runner binary and this file.
# Two partial measures follow, and neither is a guarantee: the whole script is
# parsed before anything runs (main is called on the last line), and the
# runner's digest is recorded before the candidate builds and checked again
# just before it runs. Do not rely on build order for the verdict's integrity.
set -euo pipefail

sha256() {
  if command -v sha256sum >/dev/null; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

main() {
  local candidate=${1:?usage: judge/run.sh <candidate-checkout>}
  local judge_dir runner_dir runner digest status=0
  judge_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
  runner_dir=$judge_dir/runner

  if [[ ! -f "$candidate/Cargo.toml" ]]; then
    echo "judge: candidate has no Cargo.toml at $candidate" >&2
    return 2
  fi
  candidate=$(cd "$candidate" && pwd)

  # The runner pins its own toolchain (judge/runner/rust-toolchain.toml).
  echo "judge: building the runner"
  (
    cd "$runner_dir"
    if command -v rustup >/dev/null; then
      rustup toolchain install --no-self-update
    fi
    cargo build --locked --release --target-dir "$runner_dir/target"
  )
  runner=$runner_dir/target/release/mitzo-judge
  digest=$(sha256 "$runner")
  echo "judge: runner sha256 $digest"

  echo "judge: building candidate workspace"
  (cd "$candidate" && cargo build --workspace --locked)

  if [[ "$(sha256 "$runner")" != "$digest" ]]; then
    echo "judge: the runner binary changed while the candidate was built; refusing" >&2
    return 4
  fi

  "$runner" run \
    --candidate "$candidate" \
    --scenarios "$judge_dir/scenarios" \
    --rows "$judge_dir/table-rows.txt" \
    --allow-empty || status=$?
  if ((status != 0)); then
    echo "judge: the runner refused the candidate (exit $status)" >&2
  fi
  return "$status"
}

main "$@"
exit
