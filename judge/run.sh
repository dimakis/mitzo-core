#!/usr/bin/env bash
# Judge entry point. Usage: judge/run.sh <candidate-checkout>
#
# The Judge workflow runs this file from the judging revision named by the
# protected marker judge/JUDGING_REVISION on the default branch, never from the
# pull request. The candidate checkout is the kernel under test.
#
# It builds the judge's runner (judge/runner, built from this judging revision,
# never from the candidate), checks the containment, fetches the candidate's
# locked dependencies, builds the candidate workspace inside the sandbox, then
# runs the scenarios in judge/scenarios/ against the candidate. The runner fails
# closed: a scenario that fails, errors, is skipped or does not run refuses the
# candidate, and no adapter can drive a kernel candidate yet, so any defined
# scenario refuses it.
#
# While no scenarios are defined the judge passes with an explicit
# "NOT CONFORMANCE" verdict (--allow-empty below): it then proves only that the
# candidate builds. Remove --allow-empty once real scenarios land.
#
# Containment (judge/contain.sh). The candidate's build, including its build
# scripts and procedural macros, runs in a bubblewrap sandbox on Linux: it sees
# only the system's programs and libraries, /etc, the Rust toolchain and the
# candidate, all read-only, plus a writable scratch directory (so no judge
# file and no host Unix socket is reachable), there is no network,
# no process outside the sandbox can be seen or signalled, and the job's
# environment is not passed in. The judge's runner is built, and the verdict is
# computed, outside the sandbox. judge/contain-selftest.sh proves those
# properties on this machine before any candidate code runs; if bubblewrap is
# missing or the self-test fails, the judge refuses to judge (exit 5).
# Dependencies are fetched before the build, with the network, by cargo run
# from an empty directory in scratch with the candidate's own toolchain channel
# (a plain name from its rust-toolchain.toml): cargo reads configuration from
# its working directory, so the candidate's cargo configuration is not read,
# and fetching runs none of the candidate's code. A future adapter that runs
# the kernel must start it through `contain` too.
#
# Defence in depth: a digest of every judging input the runner reads (the runner
# binary, table-rows.txt, and every entry under scenarios/, by name, type and
# content) is recorded before the candidate builds and checked again just before
# the runner runs.
#
# Exit codes: 0 conformant (or empty), 1 refused (by the runner, or because the
# candidate did not build inside the sandbox; the messages differ), 2 usage or
# loading error (including a rust-toolchain.toml with no plain channel), 3 empty
# without --allow-empty, 4 the judging inputs changed, 5 the containment is
# unavailable or broken, 6 fetching the candidate's dependencies failed.
set -euo pipefail

# sha256 [FILE]: hex digest of FILE, or of standard input without one.
sha256() {
  if command -v sha256sum >/dev/null; then
    sha256sum "$@" | cut -d' ' -f1
  else
    shasum -a 256 "$@" | cut -d' ' -f1
  fi
}

# inputs_digest RUNNER JUDGE_DIR: one digest over everything that decides the
# verdict. A file added, removed, renamed, retyped or rewritten under
# scenarios/ changes it, as does any change to the rows file or the runner.
inputs_digest() {
  local runner=$1 judge_dir=$2 entry path
  {
    printf 'runner %s\n' "$(sha256 "$runner")"
    printf 'rows %s\n' "$(sha256 "$judge_dir/table-rows.txt")"
    while IFS= read -r entry; do
      path=$judge_dir/$entry
      if [[ -L "$path" ]]; then
        printf 'link %s %s\n' "$entry" "$(readlink "$path")"
      elif [[ -f "$path" ]]; then
        printf 'file %s %s\n' "$entry" "$(sha256 "$path")"
      elif [[ -d "$path" ]]; then
        printf 'dir %s\n' "$entry"
      else
        printf 'other %s\n' "$entry"
      fi
    done < <(cd "$judge_dir" && find scenarios -print | LC_ALL=C sort)
  } | sha256
}

# candidate_toolchain CANDIDATE: the channel named by the candidate's
# rust-toolchain.toml, or nothing without one. Only a plain toolchain name is
# accepted, so the fetch outside the sandbox cannot be pointed at a toolchain
# directory the candidate supplies.
candidate_toolchain() {
  local file=$1/rust-toolchain.toml channel
  [[ -f "$file" ]] || return 0
  channel=$(sed -n -E 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"([^"]*)".*$/\1/p' "$file" | head -n 1)
  if [[ ! "$channel" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]]; then
    echo "judge: the candidate's rust-toolchain.toml names no plain toolchain channel (got '${channel}')" >&2
    return 1
  fi
  printf '%s\n' "$channel"
}

scratch=
cleanup() {
  if [[ -n "$scratch" ]]; then
    rm -rf "$scratch"
  fi
}
trap cleanup EXIT

main() {
  local candidate=${1:?usage: judge/run.sh <candidate-checkout>}
  local judge_dir runner_dir runner digest toolchain status=0
  judge_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
  runner_dir=$judge_dir/runner
  # shellcheck source=judge/contain.sh
  source "$judge_dir/contain.sh"

  if [[ ! -f "$judge_dir/table-rows.txt" || ! -d "$judge_dir/scenarios" ]]; then
    echo "judge: the judge has no table-rows.txt or scenarios/ at $judge_dir" >&2
    return 2
  fi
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
  digest=$(inputs_digest "$runner" "$judge_dir")
  echo "judge: judging inputs sha256 $digest"

  echo "judge: checking the containment"
  if ! bash "$judge_dir/contain-selftest.sh" "$judge_dir"; then
    echo "judge: the containment is unavailable or does not hold; refusing to judge" >&2
    return 5
  fi

  scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/judge-scratch.XXXXXX")
  if ! toolchain=$(candidate_toolchain "$candidate"); then
    return 2
  fi
  echo "judge: fetching the candidate's locked dependencies (toolchain ${toolchain:-default})"
  mkdir -p "$scratch/fetch"
  if ! (
    cd "$scratch/fetch"
    if [[ -n "$toolchain" ]]; then
      export RUSTUP_TOOLCHAIN=$toolchain
    fi
    CARGO_HOME="$scratch/cargo-home" cargo fetch --locked --manifest-path "$candidate/Cargo.toml"
  ); then
    echo "judge: fetching the candidate's locked dependencies failed; not judged" >&2
    return 6
  fi

  echo "judge: building candidate workspace (contained)"
  if ! contain "$scratch" "$candidate" "$candidate" -- cargo build --workspace --locked --offline; then
    echo "judge: the candidate did not build inside the sandbox; refused" >&2
    return 1
  fi

  if [[ "$(inputs_digest "$runner" "$judge_dir")" != "$digest" ]]; then
    echo "judge: the judging inputs (runner, rows or scenarios) changed while the candidate was built; refusing" >&2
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
