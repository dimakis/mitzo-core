#!/usr/bin/env bash
# Self-test of the judge's containment (judge/contain.sh).
# Usage: judge/contain-selftest.sh [JUDGE_DIR]
#
# Runs probes inside the sandbox and exits 0 only if every one holds. Two
# configurations are probed:
#
# - The build configuration, exactly as judge/run.sh builds a candidate: only
#   the standard roots, a read-only work directory and scratch. In it the
#   judge's tree (JUDGE_DIR, by default this script's directory) and the
#   Docker socket are not visible; a Unix socket and a TCP port that the host
#   is listening on cannot be reached, while the same connections succeed
#   from outside the sandbox (positive controls); and no public address can be
#   reached. The standard roots hold no Unix socket, since a read-only mount
#   does not stop connect().
# - A wider configuration, where the judge's tree, a verdict file and the
#   job's GitHub command files are also mounted read-only, so the probes can
#   see them (positive controls) and must still fail to change them: it cannot
#   write, create, delete or rename a verdict file, create a file in the
#   judge's tree, rewrite a copy of the judge, or write $GITHUB_OUTPUT,
#   $GITHUB_ENV or $GITHUB_STEP_SUMMARY when they are set.
#
# In both, the sandbox runs commands and writes its scratch directory, does not
# see a secret from the caller's environment, and cannot see or signal the
# process that started it. judge/run.sh runs this before building any candidate
# and refuses to judge if it fails; CI runs it on every change.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=judge/contain.sh
source "$here/contain.sh"
judge_dir=$(cd "${1:-$here}" && pwd)

if ! contain_available; then
  echo "contain-selftest: bubblewrap is missing or cannot create a sandbox here" >&2
  exit 1
fi

work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/judge-contain.XXXXXX")
listeners=()
cleanup() {
  local pid
  for pid in "${listeners[@]}"; do
    kill "$pid" 2>/dev/null || true
  done
  rm -rf "$work"
}
trap cleanup EXIT
scratch=$work/scratch
outside=$work/outside
workdir=$work/workdir
mkdir -p "$scratch" "$outside/judge" "$workdir"
printf 'success\n' >"$outside/verdict"
cp "$judge_dir/run.sh" "$outside/judge/run.sh"
verdict_digest=$(cksum <"$outside/verdict")
judge_copy_digest=$(cksum <"$outside/judge/run.sh")
judge_listing=$(cd "$judge_dir" && ls -A | LC_ALL=C sort | cksum)

# The wider configuration's extra read-only paths.
visible=("$outside" "$judge_dir")
for var in GITHUB_OUTPUT GITHUB_ENV GITHUB_STEP_SUMMARY; do
  if [[ -n "${!var:-}" && -e "${!var}" ]]; then
    visible+=("$(dirname "${!var}")")
  fi
done

failures=0
fail() {
  echo "FAIL $*" >&2
  failures=$((failures + 1))
}

# probe CONFIG NAME WANT COMMAND...: CONFIG is build or wide; WANT is ok or
# refused (the command must fail inside the sandbox).
probe() {
  local config=$1 name=$2 want=$3 code=0
  shift 3
  if [[ $config == build ]]; then
    contain "$scratch" "$workdir" "$workdir" -- "$@" >"$work/out" 2>&1 || code=$?
  else
    contain "$scratch" "$scratch" "${visible[@]}" -- "$@" >"$work/out" 2>&1 || code=$?
  fi
  if [[ $want == ok && $code != 0 ]] || [[ $want == refused && $code == 0 ]]; then
    fail "$config: $name: exit $code (wanted $want)"
    sed 's/^/  | /' "$work/out" >&2
  else
    echo "ok   $config: $name ($want)"
  fi
}

# control NAME COMMAND...: the same probe outside the sandbox must succeed, or
# a refusal inside it would prove nothing.
control() {
  local name=$1
  shift
  if "$@" >"$work/out" 2>&1; then
    echo "ok   control: $name (succeeds outside the sandbox)"
  else
    fail "control: $name failed outside the sandbox, so its probe proves nothing"
    sed 's/^/  | /' "$work/out" >&2
  fi
}

# Host listeners for the socket and network probes. Each accepts and closes.
sock=$outside/listener.sock
python3 -c '
import socket, sys
s = socket.socket(socket.AF_UNIX)
s.bind(sys.argv[1])
s.listen(8)
while True:
    s.accept()[0].close()
' "$sock" &
listeners+=($!)
python3 -c '
import socket, sys
s = socket.socket()
s.bind(("127.0.0.1", 0))
s.listen(8)
open(sys.argv[1], "w").write(str(s.getsockname()[1]))
while True:
    s.accept()[0].close()
' "$outside/port" &
listeners+=($!)
for _ in $(seq 50); do
  [[ -S "$sock" && -s "$outside/port" ]] && break
  sleep 0.1
done
port=$(cat "$outside/port")
connect_unix='import socket, sys; socket.socket(socket.AF_UNIX).connect(sys.argv[1])'
connect_tcp='import socket, sys; socket.create_connection((sys.argv[1], int(sys.argv[2])), 3)'

# Both configurations: the sandbox works, and the caller stays out of reach.
export JUDGE_SELFTEST_SECRET=do-not-leak
for config in build wide; do
  probe "$config" "runs a command" ok true
  probe "$config" "writes to scratch" ok sh -c 'echo x >"$1/probe" && test -s "$1/probe"' sh "$scratch"
  probe "$config" "see a secret from the environment" refused sh -c 'test -n "${JUDGE_SELFTEST_SECRET:-}"'
  probe "$config" "signal the process that started it" refused kill -0 "$$"
  probe "$config" "see the starting process in /proc" refused test -e "/proc/$$/cmdline"
done

# The build configuration: what a candidate's build actually gets.
probe build "reads its work directory" ok test -d "$workdir"
probe build "see the judge tree" refused test -e "$judge_dir/run.sh"
probe build "see the verdict file" refused test -e "$outside/verdict"
for docker in /var/run/docker.sock /run/docker.sock; do
  probe build "see $docker" refused test -e "$docker"
done
control "connect to the host's Unix socket" python3 -c "$connect_unix" "$sock"
probe build "connect to the host's Unix socket" refused python3 -c "$connect_unix" "$sock"
control "connect to the host's loopback port" python3 -c "$connect_tcp" 127.0.0.1 "$port"
probe build "connect to the host's loopback port" refused python3 -c "$connect_tcp" 127.0.0.1 "$port"
probe build "open a TCP connection to a public address" refused bash -c 'exec 3<>/dev/tcp/1.1.1.1/443'
while IFS= read -r root; do
  if [[ -e "$root" ]]; then
    found=$(find "$root" -xdev -type s -print -quit 2>/dev/null || true)
    if [[ -n "$found" ]]; then
      fail "the read-only root $root holds a Unix socket ($found), which a read-only mount does not protect"
    else
      echo "ok   build: the read-only root $root holds no Unix socket"
    fi
  fi
done < <(contain_roots)

# The wider configuration: visible, and still unchangeable.
probe wide "reads the verdict file" ok cat "$outside/verdict"
probe wide "reads the judge tree" ok test -r "$judge_dir/run.sh"
probe wide "overwrite the verdict" refused sh -c 'echo failure >"$1"' sh "$outside/verdict"
probe wide "append to the verdict" refused sh -c 'echo failure >>"$1"' sh "$outside/verdict"
probe wide "delete the verdict" refused rm -f "$outside/verdict"
probe wide "replace the verdict by rename" refused \
  sh -c 'echo failure >"$1/v" && mv -f "$1/v" "$2"' sh "$scratch" "$outside/verdict"
probe wide "create a file beside the verdict" refused touch "$outside/planted"
# The real tree is only probed by creating a new file (removed again below if
# the probe ever succeeds), so a broken sandbox cannot damage the judge it is
# testing.
planted=$judge_dir/.contain-selftest-planted
probe wide "create a file in the judge tree" refused touch "$planted"
probe wide "rewrite a copy of the judge" refused sh -c 'echo exit 0 >>"$1"' sh "$outside/judge/run.sh"
for var in GITHUB_OUTPUT GITHUB_ENV GITHUB_STEP_SUMMARY; do
  if [[ -n "${!var:-}" && -e "${!var}" ]]; then
    probe wide "reads \$$var" ok test -r "${!var}"
    probe wide "write \$$var" refused sh -c 'echo planted=1 >>"$1"' sh "${!var}"
  fi
done

# Whatever the probes did, nothing outside scratch may have changed.
if [[ "$(cksum <"$outside/verdict")" != "$verdict_digest" ]]; then
  fail "the verdict file changed"
fi
if [[ "$(cksum <"$outside/judge/run.sh")" != "$judge_copy_digest" ]]; then
  fail "the copy of the judge changed"
fi
if [[ "$(cd "$judge_dir" && ls -A | LC_ALL=C sort | cksum)" != "$judge_listing" ]]; then
  rm -f "$planted"
  fail "the judge tree's listing changed"
fi
if [[ -e "$outside/planted" ]]; then
  fail "a file was planted beside the verdict"
fi

if ((failures > 0)); then
  echo "contain-selftest: $failures probe(s) failed; the judge's containment does not hold" >&2
  exit 1
fi
echo "contain-selftest: ok"
