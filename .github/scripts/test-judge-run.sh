#!/usr/bin/env bash
# Tests for judge/run.sh, the Judge's entry point, against a throwaway
# candidate. Usage: test-judge-run.sh (from the repository root)
#
# Checks that it:
# - refuses a candidate without a Cargo.toml;
# - passes an empty suite only with an explicit NOT CONFORMANCE verdict;
# - refuses a candidate when a scenario is defined, since no adapter can
#   drive a kernel candidate yet (fail closed);
# - refuses to run a scenario that cites no table row;
# - refuses when the candidate's build changes a judging input: deletes or
#   adds a scenario, rewrites the row list, or overwrites the runner binary.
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

# A candidate whose build script changes a judging input is refused before the
# runner reads it. Each case gets its own candidate, so its build script runs.
# The judge copy keeps the defined scenario `cited`, so deleting it would
# otherwise turn a refusal into an empty suite that passes.
rm "$judge/scenarios/uncited.toml"
tamper() {
  local name=$1 op=$2 target=$3 dir=$work/tamper-$1
  mkdir -p "$dir/src"
  cp "$candidate/rust-toolchain.toml" "$candidate/Cargo.toml" "$candidate/Cargo.lock" "$dir/"
  cp "$candidate/src/main.rs" "$dir/src/"
  if [[ $op == remove ]]; then
    printf 'fn main() {\n    std::fs::remove_file(%s).unwrap();\n}\n' "\"$target\"" >"$dir/build.rs"
  else
    printf 'fn main() {\n    std::fs::write(%s, b"tampered").unwrap();\n}\n' "\"$target\"" >"$dir/build.rs"
  fi
  expect "candidate build that ${name} refused" 4 "judging inputs (runner, rows or scenarios) changed" \
    bash "$judge/run.sh" "$dir"
}
tamper "deletes a scenario" remove "$judge/scenarios/cited.toml"
cp "$work/judge-cited.toml" "$judge/scenarios/cited.toml"
tamper "adds a scenario file" write "$judge/scenarios/extra.toml"
rm "$judge/scenarios/extra.toml"
tamper "rewrites the row list" write "$judge/table-rows.txt"
printf 'T1\n' >"$judge/table-rows.txt"
# Last, because it corrupts the copied judge's runner binary.
tamper "overwrites the runner" write "$judge/runner/target/release/mitzo-judge"

if ((failures > 0)); then
  echo "$failures judge entry-point test(s) failed" >&2
  exit 1
fi
echo "judge entry point: ok"
