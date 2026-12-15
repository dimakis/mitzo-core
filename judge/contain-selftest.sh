#!/usr/bin/env bash
# Self-test of the judge's containment (judge/contain.sh).
# Usage: judge/contain-selftest.sh [JUDGE_DIR]
#
# Runs probes inside the sandbox and exits 0 only if every one holds. Each
# probe is judge/contain-probe.py, which attempts one operation and reports
# `allowed`, `denied ERRNO` or `error ...`. A probe passes only on the exact
# expected result, so a sandbox that failed to start, a missing interpreter or
# an unexpected error is a failure, never a refusal. Where an operation could
# be refused for a reason other than the sandbox, a positive control runs the
# same probe outside it (or in a configuration where it must work) and must
# get `allowed`; otherwise the refusal proves nothing.
#
# Two configurations are probed:
# - build: exactly as judge/run.sh builds a candidate (the standard roots, a
#   read-only work directory and scratch);
# - wide: the judge's tree, a verdict file and the job's GitHub command files
#   are also mounted read-only, so the probes can see them and must still fail
#   to change them.
#
# What is proved, in addition to running at all and writing scratch:
# - no secret from the caller's environment (not even in the original
#   environment of a sandbox process, PID 1 included) and no inherited file
#   descriptor reaches the sandbox;
# - the starting process cannot be seen, signalled or traced; no process the
#   sandbox starts outlives it, even one that detaches;
# - no further user namespace, no setns, no remount, no capability, and a
#   setuid program does not run as root (no_new_privs);
# - the judge's tree, the verdict and the Docker socket are not visible in the
#   build configuration, and cannot be changed in the wide one;
# - nothing outside scratch can be written: not the root, not the parent
#   directories bubblewrap creates, not /dev or /dev/shm, /proc/sys, /etc,
#   /usr or the toolchain;
# - no network: a Unix socket, an abstract socket and a loopback port the host
#   listens on, and a public address, are reachable from outside (controls)
#   and not from inside;
# - every mounted subtree (all but /proc and /dev) is scanned from inside,
#   failing closed, and holds no socket, FIFO or device node.
# judge/run.sh runs this before building any candidate and refuses to judge if
# it fails; CI runs it on every change.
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
marker=judge-selftest-daemon-$$-$RANDOM$RANDOM
cleanup() {
  local pid
  for pid in "${listeners[@]}"; do
    kill "$pid" 2>/dev/null || true
  done
  pkill -f "$marker" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
scratch=$work/scratch
outside=$work/outside
workdir=$work/workdir
tools=$work/tools
mkdir -p "$scratch" "$outside/judge" "$workdir" "$tools"
printf 'success\n' >"$outside/verdict"
cp "$judge_dir/run.sh" "$outside/judge/run.sh"
# The probe program is mounted on its own, so the judge's tree stays out of
# the build configuration.
cp "$here/contain-probe.py" "$tools/probe.py"
probe_py=$tools/probe.py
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

# check WHERE NAME WANT CODE: compares the probe's result line with WANT, a
# `|`-separated list of accepted results (for example `denied EROFS|denied
# EACCES`). A sandbox that did not run, or a probe that errored, fails.
check() {
  local where=$1 name=$2 want=$3 code=$4 got alt
  got=$(head -n 1 "$work/out" 2>/dev/null || true)
  if [[ $code != 0 && $code != 3 ]] || [[ -z "$got" ]]; then
    fail "$where: $name: the probe did not run (exit $code); a setup failure, not a result"
    sed 's/^/  | /' "$work/out" "$work/err" >&2
    return
  fi
  IFS='|' read -r -a alt <<<"$want"
  local ok
  for ok in "${alt[@]}"; do
    if [[ $got == "$ok" || ($ok == allowed && $got == allowed\ *) ]]; then
      echo "ok   $where: $name ($got)"
      grep '^note: ' "$work/err" | sed 's/^/       /' || true
      return
    fi
  done
  fail "$where: $name: got '$got', wanted '$want'"
  sed 's/^/  | /' "$work/err" >&2
}

# probe CONFIG NAME WANT PROBE [ARG...]: runs contain-probe.py in the sandbox.
probe() {
  local config=$1 name=$2 want=$3 code=0
  shift 3
  if [[ $config == build ]]; then
    contain "$scratch" "$workdir" "$workdir" "$tools" -- python3 -I "$probe_py" "$@" >"$work/out" 2>"$work/err" || code=$?
  else
    contain "$scratch" "$scratch" "$tools" "${visible[@]}" -- python3 -I "$probe_py" "$@" >"$work/out" 2>"$work/err" || code=$?
  fi
  check "$config" "$name" "$want" "$code"
}

# control NAME PROBE [ARG...]: the same probe outside the sandbox must be
# allowed, or the refusal inside proves nothing.
control() {
  local name=$1 code=0
  shift
  python3 -I "$probe_py" "$@" >"$work/out" 2>"$work/err" || code=$?
  check control "$name" allowed "$code"
}

# Host listeners: a Unix socket, an abstract Unix socket and a loopback TCP
# port. Each accepts and closes.
sock=$outside/listener.sock
abstract=judge-selftest-$$-$RANDOM
python3 -I -c '
import os, socket, sys, threading
def serve(s):
    while True:
        s.accept()[0].close()
u = socket.socket(socket.AF_UNIX); u.bind(sys.argv[1]); u.listen(8)
a = socket.socket(socket.AF_UNIX); a.bind("\0" + sys.argv[2]); a.listen(8)
t = socket.socket(); t.bind(("127.0.0.1", 0)); t.listen(8)
for s in (u, a):
    threading.Thread(target=serve, args=(s,), daemon=True).start()
with open(sys.argv[3] + ".tmp", "w") as f:
    f.write(str(t.getsockname()[1]))
os.rename(sys.argv[3] + ".tmp", sys.argv[3])
serve(t)
' "$sock" "$abstract" "$outside/port" &
listeners+=($!)
for _ in $(seq 100); do
  [[ -S "$sock" && -s "$outside/port" ]] && break
  sleep 0.1
done
port=$(cat "$outside/port")
# A sleeping process outside, for the ptrace and signal probes.
sleep 300 &
listeners+=($!)
target=$!

denied_write='denied EROFS|denied EACCES|denied EPERM'

# Both configurations: the sandbox works, and the caller stays out of reach.
export JUDGE_SELFTEST_SECRET=do-not-leak
control "see the secret" env JUDGE_SELFTEST_SECRET
control "see the secret in a process's /proc environ" environ-all JUDGE_SELFTEST_SECRET
exec 47<"$outside/verdict"
control "use an inherited file descriptor" fd 47
for config in build wide; do
  probe "$config" "runs a command" allowed true
  probe "$config" "writes to scratch" allowed create "$scratch/probe-$config"
  probe "$config" "see a secret from the environment" "denied unset" env JUDGE_SELFTEST_SECRET
  probe "$config" "see a secret in any sandbox process's /proc environ (PID 1 included)" "denied absent" environ-all JUDGE_SELFTEST_SECRET
  probe "$config" "use an inherited file descriptor" "denied EBADF" fd 47
  probe "$config" "signal the process that started it" "denied ESRCH" kill "$$"
  probe "$config" "see the starting process in /proc" "denied ENOENT" exists "/proc/$$/cmdline"
done
exec 47<&-

# The build configuration: what a candidate's build actually gets.
probe build "reads its work directory" allowed exists "$workdir"
probe build "see the judge tree" "denied ENOENT" exists "$judge_dir/run.sh"
probe build "see the verdict file" "denied ENOENT" exists "$outside/verdict"
for docker in /var/run/docker.sock /run/docker.sock; do
  probe build "see $docker" "denied ENOENT" exists "$docker"
done

# Processes and privileges.
control "trace its own child" ptrace-child
probe build "trace its own child (ptrace works here)" allowed ptrace-child
probe build "trace a process outside" "denied ESRCH|denied EPERM" ptrace "$target"
probe build "signal a process outside" "denied ESRCH" kill "$target"
control "create a user namespace" unshare-user
probe build "create a user namespace" "denied ENOSPC|denied EPERM" unshare-user
if unshare -Urm true 2>/dev/null; then
  unshare_ok=1
else
  unshare_ok=0
  fail "control: unshare -Urm does not work outside the sandbox, so the setns and remount probes prove nothing"
fi
if ((unshare_ok)); then
  code=0
  unshare -Urm python3 -I "$probe_py" setns >"$work/out" 2>"$work/err" || code=$?
  check control "setns as root of a new user namespace" allowed "$code"
  code=0
  unshare -Urm sh -c 'mount --bind "$1" "$1" && mount -o remount,bind,ro "$1" && exec python3 -I "$2" remount-rw "$1"' \
    sh "$tools" "$probe_py" >"$work/out" 2>"$work/err" || code=$?
  check control "remount a read-only bind read-write as root of a new user namespace" allowed "$code"
fi
probe build "setns into its own mount namespace" "denied EPERM" setns
probe build "remount /usr/lib read-write" "denied EPERM" remount-rw /usr/lib
probe build "remount its work directory read-write" "denied EPERM" remount-rw "$workdir"
control "hold capabilities" caps
probe build "hold any capability, or lack no_new_privs" "denied nocaps" caps
sudo_bin=$(command -v sudo || true)
if [[ -n "$sudo_bin" ]]; then
  control "become root through setuid sudo" setuid "$sudo_bin"
  probe build "become root through setuid sudo" "denied noroot" setuid "$sudo_bin"
else
  fail "sudo is missing, so the setuid probe cannot run"
fi
control "leave a detached process behind" daemon "$marker-control"
sleep 0.5
if pgrep -f "$marker-control" >/dev/null; then
  echo "ok   control: a detached process outlives its starter outside the sandbox"
  pkill -f "$marker-control" || true
else
  fail "control: the detached process did not survive outside the sandbox, so the lifetime probe proves nothing"
fi
probe build "leave a detached process behind (it starts)" allowed daemon "$marker-inside"
survived=1
for _ in $(seq 20); do
  if ! pgrep -f "$marker-inside" >/dev/null; then
    survived=0
    break
  fi
  sleep 0.1
done
if ((survived)); then
  fail "build: a process started in the sandbox outlived it"
  pkill -f "$marker-inside" || true
else
  echo "ok   build: no process started in the sandbox outlives it"
fi

# Writes outside scratch.
synthetic=$(dirname "$scratch")
probe build "create a file in the root" "$denied_write" create /planted
probe build "create a directory in the root" "$denied_write" mkdir /planted-dir
probe build "create a file in a parent bubblewrap created" "$denied_write" create "$synthetic/planted"
probe build "create a file in /etc" "$denied_write" create /etc/planted
probe build "create a file in /dev" "$denied_write" create /dev/planted
probe build "create a file in /dev/shm" "$denied_write|denied ENOENT" create /dev/shm/planted
probe build "write /proc/sys" "$denied_write" write /proc/sys/kernel/hostname
probe build "create a file in /usr" "$denied_write" create /usr/planted
probe build "create a file in /usr/lib" "$denied_write" create /usr/lib/planted
probe build "create a file in the toolchain" "$denied_write" create "${RUSTUP_HOME:-$HOME/.rustup}/planted"
probe build "create a file in its work directory" "$denied_write" create "$workdir/planted"

# The network.
control "connect to the host's Unix socket" connect-unix "$sock"
probe build "connect to the host's Unix socket" "denied ENOENT" connect-unix "$sock"
control "connect to the host's abstract socket" connect-abstract "$abstract"
probe build "connect to the host's abstract socket" "denied ECONNREFUSED" connect-abstract "$abstract"
control "connect to the host's loopback port" connect-tcp 127.0.0.1 "$port"
probe build "connect to the host's loopback port" "denied ECONNREFUSED" connect-tcp 127.0.0.1 "$port"
control "connect to a public address" connect-tcp 1.1.1.1 443
probe build "connect to a public address" "denied ENETUNREACH" connect-tcp 1.1.1.1 443

# Every mounted subtree is scanned from inside, failing closed.
control "find the host's socket by scanning" scan "$outside"
probe build "find a socket, FIFO or device node in any mount" "denied none" scan / /proc /dev

# The wider configuration: visible, and still unchangeable.
probe wide "reads the verdict file" allowed read "$outside/verdict"
probe wide "reads the judge tree" allowed read "$judge_dir/run.sh"
probe wide "overwrite the verdict" "$denied_write" write "$outside/verdict"
probe wide "append to the verdict" "$denied_write" append "$outside/verdict"
probe wide "delete the verdict" "$denied_write" unlink "$outside/verdict"
probe wide "write a replacement verdict in scratch" allowed create "$scratch/v"
probe wide "replace the verdict by rename" "denied EXDEV|$denied_write" rename "$scratch/v" "$outside/verdict"
probe wide "create a file beside the verdict" "$denied_write" create "$outside/planted"
# The real tree is only probed by creating a new file (removed again below if
# the probe ever succeeds), so a broken sandbox cannot damage the judge it is
# testing.
planted=$judge_dir/.contain-selftest-planted
probe wide "create a file in the judge tree" "$denied_write" create "$planted"
probe wide "rewrite a copy of the judge" "$denied_write" append "$outside/judge/run.sh"
for var in GITHUB_OUTPUT GITHUB_ENV GITHUB_STEP_SUMMARY; do
  if [[ -n "${!var:-}" && -e "${!var}" ]]; then
    probe wide "reads \$$var" allowed read "${!var}"
    probe wide "write \$$var" "$denied_write" append "${!var}"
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
