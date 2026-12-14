#!/usr/bin/env bash
# Tests for judge/run.sh, the Judge's entry point, against a throwaway
# candidate. Usage: test-judge-run.sh (from the repository root)
#
# Checks that it:
# - refuses a candidate without a Cargo.toml;
# - passes an empty suite only with an explicit NOT CONFORMANCE verdict;
# - refuses a rust-toolchain.toml whose channel is not a plain name;
# - refuses a candidate when a scenario is defined, since no adapter can
#   drive a kernel candidate yet (fail closed);
# - refuses to run a scenario that cites no table row;
# - contains a candidate build that tries to change a judging input (delete or
#   add a scenario, rewrite the row list, overwrite the runner binary): its
#   build script reports the write refused, the judge is unchanged, and the
#   verdict is the runner's own refusal, not a failed build.
# Linux only: judge/run.sh builds the candidate in a bubblewrap sandbox.
set -euo pipefail

root=$(pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/judge-run.XXXXXX")
trap 'rm -rf "$work"' EXIT

failures=0
expect() {
  local name=$1 want_code=$2 want_text=$3
  shift 3
  local code=0
  "$@" >"$work/out" 2>&1 || code=$?
  if [[ $code != "$want_code" ]] || ! grep -qF -- "$want_text" "$work/out"; then
    echo "FAIL $name: exit $code (wanted $want_code), wanted output containing '$want_text':" >&2
    sed 's/^/  | /' "$work/out" >&2
    failures=$((failures + 1))
  else
    echo "ok   $name"
  fi
}

# A minimal candidate workspace that builds offline with --locked.
candidate=$work/candidate
mkdir -p "$candidate/src"
cp "$root/rust-toolchain.toml" "$candidate/"
printf '[package]\nname = "candidate"\nversion = "0.0.0"\nedition = "2024"\n' >"$candidate/Cargo.toml"
printf 'fn main() {}\n' >"$candidate/src/main.rs"
(cd "$candidate" && cargo generate-lockfile --offline --quiet)

# A copy of the judge, to add scenarios without touching the repository's.
judge=$work/judge
mkdir -p "$judge"
(cd "$root/judge" && tar --exclude=./runner/target -cf - .) | (cd "$judge" && tar -xf -)

expect "no Cargo.toml refused" 2 "has no Cargo.toml" \
  bash "$root/judge/run.sh" "$work"

expect "empty suite is not conformance" 0 "NOT CONFORMANCE" \
  bash "$root/judge/run.sh" "$candidate"

# The dependency fetch runs outside the sandbox with the candidate's toolchain
# channel, so only a plain channel name is accepted.
odd=$work/odd-toolchain
mkdir -p "$odd/src"
cp "$candidate/Cargo.toml" "$candidate/Cargo.lock" "$odd/"
cp "$candidate/src/main.rs" "$odd/src/"
printf '[toolchain]\nchannel = "../../elsewhere"\n' >"$odd/rust-toolchain.toml"
expect "a toolchain channel that is a path is refused" 2 "names no plain toolchain channel" \
  bash "$root/judge/run.sh" "$odd"

printf 'T1\n' >>"$judge/table-rows.txt"
cat >"$judge/scenarios/cited.toml" <<'EOF'
format = 1
id = "cited"
row = "T1"
title = "A defined scenario"

[[step]]
action = "anything"
expect = { ok = true }
EOF
cp "$judge/scenarios/cited.toml" "$work/judge-cited.toml"
expect "defined scenario refused without an adapter" 1 "verdict: REFUSED" \
  bash "$judge/run.sh" "$candidate"

sed '/^row = /d' "$judge/scenarios/cited.toml" >"$judge/scenarios/uncited.toml"
sed -i.bak 's/^id = "cited"/id = "uncited"/' "$judge/scenarios/uncited.toml"
rm "$judge/scenarios/uncited.toml.bak"
expect "uncited scenario refused before running" 2 "cites no transition-table row" \
  bash "$judge/run.sh" "$candidate"

# A candidate whose build script tries to change a judging input is contained:
# the build script runs and reports that its write was refused (a cargo
# warning), the build goes on, and the verdict is the untouched runner's own
# refusal (the judge copy keeps the defined scenario `cited`; deleting it would
# otherwise turn a refusal into an empty suite that passes), not a failed
# build. Each case gets its own candidate, so its build script runs. The
# judge's digest check (exit 4) stays as defence in depth; with the sandbox in
# place no candidate can reach it, so it is not exercised.
rm "$judge/scenarios/uncited.toml"
judge_state() {
  (cd "$judge" && find . -path ./runner/target -prune -o -type f -print | LC_ALL=C sort | xargs cksum)
  cksum <"$judge/runner/target/release/mitzo-judge"
}
tamper() {
  local name=$1 op=$2 target=$3 dir=$work/tamper-${1// /-} before
  mkdir -p "$dir/src"
  cp "$candidate/rust-toolchain.toml" "$candidate/Cargo.toml" "$candidate/Cargo.lock" "$dir/"
  cp "$candidate/src/main.rs" "$dir/src/"
  local call
  if [[ $op == remove ]]; then
    call="std::fs::remove_file(\"$target\")"
  else
    call="std::fs::write(\"$target\", b\"tampered\")"
  fi
  printf 'fn main() {\n    match %s {\n        Ok(()) => println!("cargo:warning=TAMPER-WRITTEN"),\n        Err(e) => println!("cargo:warning=TAMPER-REFUSED {e}"),\n    }\n}\n' \
    "$call" >"$dir/build.rs"
  before=$(judge_state)
  expect "candidate build that tries to ${name} is contained" 1 "verdict: REFUSED" \
    bash "$judge/run.sh" "$dir"
  if ! grep -qF "TAMPER-REFUSED" "$work/out" || grep -qF "TAMPER-WRITTEN" "$work/out"; then
    echo "FAIL candidate build that tries to ${name}: its build script did not report a refused write" >&2
    sed 's/^/  | /' "$work/out" >&2
    failures=$((failures + 1))
  fi
  if grep -qF "did not build" "$work/out"; then
    echo "FAIL candidate build that tries to ${name}: the candidate failed to build, so the refusal is not the runner's" >&2
    failures=$((failures + 1))
  fi
  if [[ "$(judge_state)" != "$before" ]]; then
    echo "FAIL candidate build that tries to ${name}: the judge copy changed" >&2
    failures=$((failures + 1))
  else
    echo "ok   candidate build that tries to ${name}: the judge copy is unchanged"
  fi
}
tamper "delete a scenario" remove "$judge/scenarios/cited.toml"
tamper "add a scenario file" write "$judge/scenarios/extra.toml"
tamper "rewrite the row list" write "$judge/table-rows.txt"
tamper "overwrite the runner" write "$judge/runner/target/release/mitzo-judge"

if ((failures > 0)); then
  echo "$failures judge entry-point test(s) failed" >&2
  exit 1
fi
echo "judge entry point: ok"
