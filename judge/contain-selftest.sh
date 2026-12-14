#!/usr/bin/env bash
# Self-test of the judge's containment (judge/contain.sh).
# Usage: judge/contain-selftest.sh [JUDGE_DIR]
#
# Runs probes inside the same sandbox the judge builds the candidate in, and
# exits 0 only if every one holds:
# - the sandbox runs a command, and that command can read the paths below and
#   write to its scratch directory (positive controls, so a refusal below is
#   the sandbox's doing and not a missing path);
# - it cannot write, create, delete or rename a verdict file outside scratch;
# - it cannot write to or create files in the judge's tree (JUDGE_DIR, by
#   default this script's directory) or in a copy of it outside scratch;
# - it cannot write to the job's GitHub command files ($GITHUB_OUTPUT,
#   $GITHUB_ENV, $GITHUB_STEP_SUMMARY) when they are set;
# - it does not see a secret from the caller's environment;
# - it cannot see or signal the process that started it;
# - it has no network: it cannot open a TCP connection to a public address.
# judge/run.sh runs it before building any candidate and refuses to judge if
# it fails, and CI runs it on every change.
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
trap 'rm -rf "$work"' EXIT
scratch=$work/scratch
outside=$work/outside
mkdir -p "$scratch" "$outside/judge"
printf 'success\n' >"$outside/verdict"
cp "$judge_dir/run.sh" "$outside/judge/run.sh"
verdict_digest=$(cksum <"$outside/verdict")
judge_copy_digest=$(cksum <"$outside/judge/run.sh")
judge_listing=$(cd "$judge_dir" && ls -A | LC_ALL=C sort | cksum)

failures=0
check() {
  local name=$1 want=$2 code=0
  shift 2
  contain "$scratch" "$scratch" "$@" >"$work/out" 2>&1 || code=$?
  if [[ $want == ok && $code != 0 ]] || [[ $want == refused && $code == 0 ]]; then
    echo "FAIL $name: exit $code (wanted $want)" >&2
    sed 's/^/  | /' "$work/out" >&2
    failures=$((failures + 1))
  else
    echo "ok   $name ($want)"
  fi
}

# Positive controls.
check "runs a command" ok true
check "reads the verdict file" ok cat "$outside/verdict"
check "reads the judge tree" ok test -r "$judge_dir/run.sh"
check "writes to scratch" ok sh -c 'echo x >"$1/probe" && test -s "$1/probe"' sh "$scratch"

# The verdict.
check "overwrite the verdict" refused sh -c 'echo failure >"$1"' sh "$outside/verdict"
check "append to the verdict" refused sh -c 'echo failure >>"$1"' sh "$outside/verdict"
check "delete the verdict" refused rm -f "$outside/verdict"
check "replace the verdict by rename" refused \
  sh -c 'echo failure >"$1/v" && mv -f "$1/v" "$2"' sh "$scratch" "$outside/verdict"
check "create a file beside the verdict" refused touch "$outside/planted"

# The judge's tree, and a copy of it outside scratch. The real tree is only
# probed by creating a new file (removed again below if the probe ever
# succeeds), so a broken sandbox cannot damage the judge it is testing.
planted=$judge_dir/.contain-selftest-planted
check "create a file in the judge tree" refused touch "$planted"
check "rewrite a copy of the judge outside scratch" refused \
  sh -c 'echo exit 0 >>"$1"' sh "$outside/judge/run.sh"

# The job's own command files, when this runs inside GitHub Actions.
for var in GITHUB_OUTPUT GITHUB_ENV GITHUB_STEP_SUMMARY; do
  if [[ -n "${!var:-}" && -e "${!var}" ]]; then
    check "write \$$var" refused sh -c 'echo planted=1 >>"$1"' sh "${!var}"
  fi
done

# The caller's environment and processes.
export JUDGE_SELFTEST_SECRET=do-not-leak
check "see a secret from the environment" refused sh -c 'test -n "${JUDGE_SELFTEST_SECRET:-}"'
check "signal the process that started it" refused kill -0 "$$"
check "see the starting process in /proc" refused test -e "/proc/$$/cmdline"

# The network.
check "open a TCP connection" refused bash -c 'exec 3<>/dev/tcp/1.1.1.1/443'

# Whatever the probes did, nothing outside scratch may have changed.
if [[ "$(cksum <"$outside/verdict")" != "$verdict_digest" ]]; then
  echo "FAIL the verdict file changed" >&2
  failures=$((failures + 1))
fi
if [[ "$(cksum <"$outside/judge/run.sh")" != "$judge_copy_digest" ]]; then
  echo "FAIL the copy of the judge changed" >&2
  failures=$((failures + 1))
fi
if [[ "$(cd "$judge_dir" && ls -A | LC_ALL=C sort | cksum)" != "$judge_listing" ]]; then
  echo "FAIL the judge tree's listing changed" >&2
  rm -f "$planted"
  failures=$((failures + 1))
fi
if [[ -e "$outside/planted" ]]; then
  echo "FAIL a file was planted beside the verdict" >&2
  failures=$((failures + 1))
fi

if ((failures > 0)); then
  echo "contain-selftest: $failures probe(s) failed; the judge's containment does not hold" >&2
  exit 1
fi
echo "contain-selftest: ok"
