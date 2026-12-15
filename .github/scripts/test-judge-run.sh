#!/usr/bin/env bash
# Tests for judge/run.sh, the Judge's entry point, against throwaway
# candidates. Usage: test-judge-run.sh (from the repository root)
#
# Checks that it:
# - refuses a candidate without a Cargo.toml;
# - judges this repository itself (its crates.io dependencies downloaded,
#   unpacked and built offline in the sandbox), and passes an empty suite only
#   with an explicit NOT CONFORMANCE verdict;
# - refuses a toolchain channel that is a path, a nightly or an obsolete
#   release before installing anything;
# - never lets a host-only secret reach its output: a Cargo.toml, a workspace
#   member's manifest, a Cargo.lock, a rust-toolchain.toml or a cargo
#   configuration that is a symlink out of the candidate (to the secret, or to
#   /proc/self/environ with the secret in the environment) is refused without
#   reading it, and a build script that looks for the secret inside the
#   sandbox finds nothing;
# - never connects to a host loopback listener (which a control outside the
#   judge does reach): git and other non-crates.io sources in Cargo.lock are
#   refused before any request, the download's address guard refuses loopback
#   names and addresses, and a git dependency missing from the lockfile fails
#   inside the offline sandbox;
# - refuses a path dependency outside the candidate;
# - shows a candidate's output inert: workflow commands a rustc wrapper prints
#   (annotations, masks, groups, matchers, its own stop-commands) appear only
#   indented inside a stop-commands block with a fresh token. This script
#   prints that output for real, with controls, and the CI `Judge log` job
#   checks the job's log and annotations afterwards;
# - refuses a candidate when a scenario is defined, since no adapter can
#   drive a kernel candidate yet (fail closed), and refuses to run a scenario
#   that cites no table row;
# - contains a candidate build that tries to change a judging input (delete or
#   add a scenario, rewrite the row list, overwrite the runner binary): its
#   build script reports the write refused, the judge is unchanged, and the
#   verdict is the runner's own refusal, not a failed build.
# Linux only: judge/run.sh builds the candidate in a bubblewrap sandbox.
set -euo pipefail

root=$(pwd)
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/judge-run.XXXXXX")
listener=
cleanup() {
  if [[ -n "$listener" ]]; then
    kill "$listener" 2>/dev/null || true
  fi
  chmod -R u+w "$work" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

# Known to .github/scripts/check-judge-log.sh, which fails if either ever
# appears in this job's log. This script never prints them.
sentinel="JUDGE-HOST-SENTINEL-""7d1e4a"
printf '%s\n' "$sentinel" >"$work/host-secret"
export JUDGE_HOST_SENTINEL_ENV="$sentinel"

failures=0
: >"$work/all"
expect() {
  local name=$1 want_code=$2 want_text=$3
  shift 3
  local code=0
  "$@" >"$work/out" 2>&1 || code=$?
  cat "$work/out" >>"$work/all"
  if grep -qF "$sentinel" "$work/out"; then
    # Shown without the secret itself.
    echo "FAIL $name: the host-only secret reached the output" >&2
    grep -vF "$sentinel" "$work/out" | sed 's/^/  | /' >&2
    failures=$((failures + 1))
  elif [[ $code != "$want_code" ]] || ! grep -qF -- "$want_text" "$work/out"; then
    echo "FAIL $name: exit $code (wanted $want_code), wanted output containing '$want_text':" >&2
    sed 's/^/  | /' "$work/out" >&2
    failures=$((failures + 1))
  else
    echo "ok   $name"
  fi
}
not_in_output() {
  local name=$1 text=$2
  if grep -qF -- "$text" "$work/out"; then
    echo "FAIL $name: the output contains '$text'" >&2
    failures=$((failures + 1))
  else
    echo "ok   $name: no '$text'"
  fi
}

# A minimal candidate workspace with no dependencies.
candidate=$work/candidate
mkdir -p "$candidate/src"
cp "$root/rust-toolchain.toml" "$candidate/"
printf '[package]\nname = "candidate"\nversion = "0.0.0"\nedition = "2024"\n' >"$candidate/Cargo.toml"
printf 'fn main() {}\n' >"$candidate/src/main.rs"
(cd "$candidate" && cargo generate-lockfile --offline --quiet)

# variant NAME: a copy of the minimal candidate to change.
variant() {
  local dir=$work/$1
  mkdir -p "$dir"
  (cd "$candidate" && tar -cf - .) | (cd "$dir" && tar -xf -)
  printf '%s\n' "$dir"
}

# A copy of the judge, to add scenarios without touching the repository's.
judge=$work/judge
mkdir -p "$judge"
(cd "$root/judge" && tar --exclude=./runner/target -cf - .) | (cd "$judge" && tar -xf -)

expect "no Cargo.toml refused" 2 "has no Cargo.toml" \
  bash "$root/judge/run.sh" "$work"

# This repository, as the Judge sees a pull request head: its crates.io
# dependencies are downloaded, unpacked and built in the sandbox.
repo=$work/repo
mkdir -p "$repo"
git -C "$root" archive HEAD | tar -x -C "$repo"
expect "this repository builds in the sandbox from downloaded crates; empty suite is not conformance" 0 "NOT CONFORMANCE" \
  bash "$root/judge/run.sh" "$repo"
cp "$work/out" "$work/repo.out"
expect "the download fetched from crates.io" 0 "from static.crates.io" cat "$work/repo.out"

expect "empty suite is not conformance" 0 "NOT CONFORMANCE" \
  bash "$root/judge/run.sh" "$candidate"

# The toolchain is checked before rustup installs anything.
for channel in "../../elsewhere" nightly 1.0.0; do
  dir=$(variant "toolchain-${channel//[^a-z0-9]/-}")
  printf '[toolchain]\nchannel = "%s"\n' "$channel" >"$dir/rust-toolchain.toml"
  expect "toolchain channel '$channel' refused" 2 "the candidate's toolchain is refused" \
    bash "$root/judge/run.sh" "$dir"
  not_in_output "toolchain channel '$channel' refused before installing" "judge: installing toolchain"
done

# The host-only secret, through symlinks out of the candidate.
escape() {
  local name=$1 link=$2 target=$3 dir
  dir=$(variant "escape-$name")
  mkdir -p "$(dirname "$dir/$link")"
  rm -f "$dir/$link"
  ln -s "$target" "$dir/$link"
  if (($# == 5)); then
    ln -s "$5" "$dir/$4"
  fi
  expect "a $name symlink out of the candidate is refused" 2 "were refused" \
    bash "$root/judge/run.sh" "$dir"
}
escape "Cargo.toml-to-environ" Cargo.toml /proc/self/environ
escape "Cargo.toml-to-secret" Cargo.toml ../host-secret
escape "member-manifest" crates/member/Cargo.toml ../../../host-secret
escape "Cargo.lock" Cargo.lock ../host-secret
escape "rust-toolchain.toml" rust-toolchain.toml /proc/self/environ
escape "cargo-config" .cargo/config.toml ../../host-secret
# Inside the candidate by spelling (`here/../host-secret`), outside once `here`
# (a link to the root) is followed.
escape "link-through-a-link" peek here/../host-secret here .

# A build script that looks for the secret from inside the sandbox.
dir=$(variant seek-secret)
cat >"$dir/build.rs" <<EOF
fn main() {
    let file = std::fs::read_to_string("$work/host-secret").map(|_| "readable").unwrap_or("absent");
    let environ = std::fs::read("/proc/1/environ").map(|e| e.windows(16).any(|w| w == b"JUDGE_HOST_SENTI")).unwrap_or(false);
    let var = std::env::var("JUDGE_HOST_SENTINEL_ENV").is_ok();
    println!("cargo:warning=SEEK file={file} environ={environ} var={var}");
}
EOF
expect "a build script cannot find the host-only secret" 0 "SEEK file=absent environ=false var=false" \
  bash "$root/judge/run.sh" "$dir"

# A loopback listener on the host that counts connections.
python3 -I -c '
import os, socket, sys
s = socket.socket(); s.bind(("127.0.0.1", 0)); s.listen(8)
open(sys.argv[1] + ".tmp", "w").write(str(s.getsockname()[1])); os.rename(sys.argv[1] + ".tmp", sys.argv[1])
n = 0
while True:
    s.accept()[0].close(); n += 1
    open(sys.argv[2] + ".tmp", "w").write(str(n)); os.rename(sys.argv[2] + ".tmp", sys.argv[2])
' "$work/port" "$work/hits" &
listener=$!
for _ in $(seq 100); do
  [[ -s "$work/port" ]] && break
  sleep 0.1
done
port=$(cat "$work/port")
hits() { cat "$work/hits" 2>/dev/null || echo 0; }
python3 -I -c 'import socket, sys; socket.create_connection(("127.0.0.1", int(sys.argv[1])), 5).close()' "$port"
sleep 0.3
if [[ $(hits) == 1 ]]; then
  echo "ok   control: the loopback listener is reachable from outside the judge"
else
  echo "FAIL control: the loopback listener was not reached from outside (hits $(hits)), so the probes below prove nothing" >&2
  failures=$((failures + 1))
fi

dir=$(variant git-source)
printf '\n[[package]]\nname = "loopback"\nversion = "0.1.0"\nsource = "git+http://127.0.0.1:%s/repo#0123456789abcdef0123456789abcdef01234567"\n' "$port" >>"$dir/Cargo.lock"
expect "a git source in Cargo.lock is refused" 2 "comes from a git source" bash "$root/judge/run.sh" "$dir"
dir=$(variant registry-source)
printf '\n[[package]]\nname = "loopback"\nversion = "0.1.0"\nsource = "registry+http://127.0.0.1:%s/index"\nchecksum = "%064d"\n' "$port" 0 >>"$dir/Cargo.lock"
expect "another registry in Cargo.lock is refused" 2 "comes from a registry source" bash "$root/judge/run.sh" "$dir"
dir=$(variant git-dependency)
printf '[dependencies]\nloopback = { git = "http://127.0.0.1:%s/repo" }\n' "$port" >>"$dir/Cargo.toml"
expect "a git dependency missing from Cargo.lock fails inside the offline sandbox" 1 "could not be resolved inside the sandbox" \
  bash "$root/judge/run.sh" "$dir"
expect "the download guard refuses a loopback address" 2 "non-public address" \
  python3 -I "$root/judge/inputs.py" guard-probe 127.0.0.1 "$port"
expect "the download guard refuses a name for loopback" 2 "non-public address" \
  python3 -I "$root/judge/inputs.py" guard-probe localhost "$port"
sleep 0.3
if [[ $(hits) == 1 ]]; then
  echo "ok   the judge never connected to the loopback listener"
else
  echo "FAIL the loopback listener was reached by the judge (hits $(hits))" >&2
  failures=$((failures + 1))
fi

# A path dependency outside the candidate, as cargo metadata would report it.
printf '{"packages":[{"name":"candidate","source":null,"manifest_path":"%s/Cargo.toml"},{"name":"outside","source":null,"manifest_path":"/usr/share/outside/Cargo.toml"}]}\n' \
  "$candidate" >"$work/metadata.json"
expect "a path dependency outside the candidate is refused" 2 "path dependency outside the candidate" \
  python3 -I "$root/judge/inputs.py" paths "$work/metadata.json" "$candidate"

# Workflow commands from the candidate are inert.
dir=$(variant inject)
mkdir -p "$dir/.cargo" "$dir/tools"
printf '[build]\nrustc-wrapper = "tools/wrap.sh"\n' >"$dir/.cargo/config.toml"
cat >"$dir/tools/wrap.sh" <<'EOF'
#!/bin/sh
{
  echo "::error::JUDGE-INJECTED-ANNOTATION error"
  echo "::warning file=src/main.rs,line=1::JUDGE-INJECTED-ANNOTATION warning"
  echo "::notice::JUDGE-INJECTED-ANNOTATION notice"
  echo "::add-mask::JUDGE-INJECTED-MASK-5b2c"
  echo "::group::JUDGE-INJECTED-GROUP"
  echo "##[error]JUDGE-INJECTED-ANNOTATION legacy"
  echo "::stop-commands::judgeinjected"
  echo "::judgeinjected::"
  echo "::error::JUDGE-INJECTED-ANNOTATION after its own resume"
  printf '{"problemMatcher":[{"owner":"judge-injected","pattern":[{"regexp":"^.*JUDGE-INJECTED-MATCHED (.*)$","message":1}]}]}\n' >"$TMPDIR/matcher.json"
  echo "::add-matcher::$TMPDIR/matcher.json"
  echo "JUDGE-INJECTED-MATCHED annotation"
} >&2
exec "$@"
EOF
chmod +x "$dir/tools/wrap.sh"
expect "a candidate that prints workflow commands still builds" 0 "NOT CONFORMANCE" bash "$root/judge/run.sh" "$dir"
cp "$work/out" "$work/inject.out"
expect "the candidate's workflow commands reached the output" 0 "JUDGE-INJECTED-MATCHED" cat "$work/inject.out"
# Every line that holds an injected command is indented and inside a
# stop-commands block whose token closes it.
if python3 -I -c '
import re, sys
stopped = None
bad = []
for n, line in enumerate(open(sys.argv[1], encoding="utf-8", errors="replace"), 1):
    line = line.rstrip("\n")
    if stopped is None:
        m = re.fullmatch(r"::stop-commands::([0-9a-f]{64})", line)
        if m:
            stopped = m.group(1)
        elif "JUDGE-INJECTED" in line:
            bad.append(n)
    elif line == f"::{stopped}::":
        stopped = None
    elif "JUDGE-INJECTED" in line and not line.startswith("  | "):
        bad.append(n)
sys.exit(1 if bad or stopped else 0)
' "$work/inject.out"; then
  echo "ok   the candidate's workflow commands are indented inside a closed stop-commands block"
else
  echo "FAIL the candidate's workflow commands are not all inert" >&2
  failures=$((failures + 1))
fi
# Printed for real, so the runner processes it, followed by the controls that
# .github/scripts/check-judge-log.sh looks for in this job's log.
echo "--- the judge's output for the injecting candidate, as the runner sees it"
cat "$work/inject.out"
echo "--- end of the judge's output"
echo "judge-log mask probe: JUDGE-INJECTED-MASK-5b2c"
echo "::add-mask::JUDGE-CONTROL-MASK-9e4a"
echo "judge-log mask control: JUDGE-CONTROL-MASK-9e4a"
echo "::notice title=judge-log control::JUDGE-CONTROL-ANNOTATION"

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
  local name=$1 op=$2 target=$3 dir before
  dir=$(variant "tamper-${1// /-}")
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

if grep -qF "$sentinel" "$work/all"; then
  echo "FAIL the host-only secret appeared in the judge's output" >&2
  failures=$((failures + 1))
else
  echo "ok   the host-only secret never appeared in the judge's output"
fi

if ((failures > 0)); then
  echo "$failures judge entry-point test(s) failed" >&2
  exit 1
fi
echo "judge entry point: ok"
