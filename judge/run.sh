#!/usr/bin/env bash
# Judge entry point. Usage: judge/run.sh <candidate-checkout>
#
# The Judge workflow runs this file from the judging revision named by the
# protected marker judge/JUDGING_REVISION on the default branch, never from the
# pull request. The candidate checkout is the kernel under test.
#
# It builds the judge's runner (judge/runner, built from this judging revision,
# never from the candidate), checks the containment, takes a read-only snapshot
# of the candidate, checks its toolchain and lockfile against the judge's
# policy, downloads its locked crates, builds it inside the sandbox, then runs
# the scenarios in judge/scenarios/ against it. The runner fails closed: a
# scenario that fails, errors, is skipped or does not run refuses the
# candidate, and no adapter can drive a kernel candidate yet, so any defined
# scenario refuses it.
#
# While no scenarios are defined the judge passes with an explicit
# "NOT CONFORMANCE" verdict (--allow-empty below): it then proves only that the
# candidate builds. Remove --allow-empty once real scenarios land.
#
# The candidate is hostile input, from its file names to its output:
# - Outside the sandbox, only the judge's own code reads it (judge/inputs.py):
#   the snapshot refuses any symlink that is absolute or leaves the candidate,
#   reads files without following links, and never prints their contents. No
#   cargo or rustup command runs on the candidate's files outside the sandbox.
# - The toolchain (rust-toolchain.toml's channel: stable, or a release no
#   older than the policy's minimum) is checked before rustup installs it, by
#   name, from a directory without a toolchain file.
# - Cargo.lock may name only crates.io registry packages with checksums: git,
#   path-like and other registry sources are refused before any request.
#   The crates are downloaded by judge/inputs.py from the fixed crates.io CDN
#   host, only over HTTPS to addresses checked to be public (no loopback,
#   private or link-local address), pinned to the checked address, with no
#   redirects, and checked against their lockfile checksums.
# - Unpacking the crates, resolving the workspace (cargo metadata, whose path
#   packages must lie inside the snapshot) and building all run in the
#   sandbox (judge/contain.sh), offline, against the snapshot and the
#   unpacked crates, both read-only.
# - Everything an untrusted producer prints (inputs.py's messages about the
#   candidate, cargo, rustc, build scripts and procedural macros) is captured,
#   bounded and shown inert (inputs.py render): workflow commands are off,
#   under a fresh unpredictable token that exists only after the producer has
#   exited, and every line is indented.
# judge/contain-selftest.sh proves the sandbox's properties on this machine
# before any candidate input is read; if bubblewrap is missing or the
# self-test fails, the judge refuses to judge (exit 5). A future adapter that
# runs the kernel must start it through `contain` too.
#
# Defence in depth: a digest of every judging input the runner reads (the runner
# binary, table-rows.txt, and every entry under scenarios/, by name, type and
# content) is recorded before the candidate builds and checked again just before
# the runner runs.
#
# Exit codes: 0 conformant (or empty), 1 refused (by the runner, or because the
# candidate did not build inside the sandbox; the messages differ), 2 usage or
# loading error, or the candidate's files, toolchain or lockfile are refused
# by the judge's policy, 3 empty without --allow-empty, 4 the judging inputs
# changed, 5 the containment is unavailable or broken, 6 installing the
# toolchain, or fetching or unpacking the candidate's dependencies, failed.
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

work=
cleanup() {
  if [[ -n "$work" ]]; then
    # The snapshot is read-only, so make it removable first.
    chmod -R u+w "$work" || echo "judge: cleanup: could not make $work writable" >&2
    rm -rf "$work" || echo "judge: cleanup: could not remove $work" >&2
  fi
}
trap cleanup EXIT

# inputs SUBCOMMAND ARG...: the judge's trusted reader of candidate input.
inputs() {
  python3 -I "$judge_dir/inputs.py" "$@"
}

# untrusted LABEL COMMAND...: runs COMMAND with its output captured, then shows
# that output inert. Returns COMMAND's exit status.
untrusted() {
  local label=$1 log rc=0
  shift
  log=$(mktemp "$work/logs/output.XXXXXX")
  "$@" >"$log" 2>&1 </dev/null || rc=$?
  inputs render "$label" "$log"
  return "$rc"
}

main() {
  local candidate=${1:?usage: judge/run.sh <candidate-checkout>}
  local judge_dir runner_dir runner digest status=0 rc
  local snapshot toolchain vendor scratch
  judge_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
  runner_dir=$judge_dir/runner
  # shellcheck source=judge/contain.sh
  source "$judge_dir/contain.sh"

  if [[ ! -f "$judge_dir/table-rows.txt" || ! -d "$judge_dir/scenarios" ]]; then
    echo "judge: the judge has no table-rows.txt or scenarios/ at $judge_dir" >&2
    return 2
  fi
  if [[ ! -d "$candidate" ]]; then
    echo "judge: the candidate checkout $candidate is not a directory" >&2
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
    # Only the runner: the reference model shares its workspace but never
    # judges a candidate.
    cargo build --locked --release -p mitzo-judge-runner --target-dir "$runner_dir/target"
  )
  runner=$runner_dir/target/release/mitzo-judge
  digest=$(inputs_digest "$runner" "$judge_dir")
  echo "judge: judging inputs sha256 $digest"

  echo "judge: checking the containment"
  if ! bash "$judge_dir/contain-selftest.sh" "$judge_dir"; then
    echo "judge: the containment is unavailable or does not hold; refusing to judge" >&2
    return 5
  fi

  work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/judge.XXXXXX")
  mkdir "$work/logs"
  snapshot=$work/candidate

  echo "judge: taking a read-only snapshot of the candidate"
  if ! untrusted "the snapshot" inputs snapshot "$candidate" "$snapshot"; then
    echo "judge: the candidate's files were refused or could not be read; not judged" >&2
    return 2
  fi

  if ! untrusted "the toolchain check" inputs toolchain "$snapshot" "$work/toolchain"; then
    echo "judge: the candidate's toolchain is refused; not judged" >&2
    return 2
  fi
  toolchain=$(<"$work/toolchain")
  if [[ ! "$toolchain" =~ ^(stable|1\.[0-9]+(\.[0-9]+)?)$ ]]; then
    echo "judge: the toolchain check produced an unexpected channel; not judged" >&2
    return 2
  fi
  echo "judge: installing toolchain $toolchain (by name, after the policy check)"
  if ! (cd "$work" && rustup toolchain install "$toolchain" --profile minimal --no-self-update); then
    echo "judge: installing toolchain $toolchain failed; not judged" >&2
    return 6
  fi

  if ! untrusted "the lockfile check" inputs lockfile "$snapshot" "$work/crates.txt"; then
    echo "judge: the candidate's Cargo.lock is refused; not judged" >&2
    return 2
  fi
  echo "judge: downloading the candidate's locked crates from crates.io"
  rc=0
  untrusted "the download" inputs fetch "$work/crates.txt" "$work/crates" || rc=$?
  if ((rc == 2)); then
    echo "judge: a dependency was refused; not judged" >&2
    return 2
  elif ((rc != 0)); then
    echo "judge: fetching the candidate's locked dependencies failed; not judged" >&2
    return 6
  fi

  echo "judge: unpacking the crates (contained)"
  mkdir -p "$work/unpack/vendor"
  vendor=$work/unpack/vendor
  # shellcheck disable=SC2016 # expanded by the sandbox's shell
  if ! untrusted "unpacking" contain "$work/unpack" "$work/unpack" "$work/crates" "$work/crates.txt" -- sh -c '
    set -eu
    while read -r name version sum; do
      dir=vendor/$name-$version
      mkdir "$dir"
      tar -xzf "$1/$name-$version.crate" -C "$dir" --strip-components=1 --no-same-owner --no-same-permissions
      rm -f "$dir/.cargo-checksum.json"
      printf "{\"files\":{},\"package\":\"%s\"}" "$sum" >"$dir/.cargo-checksum.json"
    done <"$2"
  ' sh "$work/crates" "$work/crates.txt"; then
    echo "judge: unpacking the candidate's dependencies failed; not judged" >&2
    return 6
  fi

  # The downloaded crates replace crates.io; the command line outranks any
  # cargo configuration in the candidate.
  local -a vendored=(
    --config 'source.crates-io.replace-with="judge-vendored"'
    --config "source.judge-vendored.directory=\"$vendor\""
  )
  scratch=$work/scratch
  mkdir "$scratch"
  export CONTAIN_TOOLCHAIN=$toolchain

  echo "judge: resolving the candidate workspace (contained)"
  # shellcheck disable=SC2016 # expanded by the sandbox's shell
  if ! untrusted "cargo metadata" contain "$scratch" "$snapshot" "$snapshot" "$vendor" -- \
    sh -c 'out=$1; shift; exec "$@" >"$out"' sh "$scratch/metadata.json" \
    cargo "${vendored[@]}" metadata --format-version 1 --locked --offline; then
    echo "judge: the candidate's workspace could not be resolved inside the sandbox; refused" >&2
    return 1
  fi
  if ! untrusted "the path check" inputs paths "$scratch/metadata.json" "$snapshot"; then
    echo "judge: the candidate has a path dependency outside itself; not judged" >&2
    return 2
  fi

  echo "judge: building candidate workspace (contained)"
  if ! untrusted "the candidate build" contain "$scratch" "$snapshot" "$snapshot" "$vendor" -- \
    cargo "${vendored[@]}" build --workspace --locked --offline; then
    echo "judge: the candidate did not build inside the sandbox; refused" >&2
    return 1
  fi

  if [[ "$(inputs_digest "$runner" "$judge_dir")" != "$digest" ]]; then
    echo "judge: the judging inputs (runner, rows or scenarios) changed while the candidate was built; refusing" >&2
    return 4
  fi

  "$runner" run \
    --candidate "$snapshot" \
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
