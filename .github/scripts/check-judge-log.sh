#!/usr/bin/env bash
# Checks, after the fact, the log and annotations of the CI job that ran
# .github/scripts/test-judge-run.sh. That test feeds the judge a candidate
# that prints workflow commands, prints the judge's output for real, and adds
# controls; it also plants a host-only secret the judge must never print.
# Usage: check-judge-log.sh REPO RUN_ID RUN_ATTEMPT JOB_NAME
# (gh and curl, with GH_TOKEN allowed actions: read and checks: read)
#
# Fails unless:
# - the test's output is in the log (it ran);
# - the host-only secret appears nowhere in the log;
# - no injected command took effect: no annotation holds an injected string
#   (from ::error::, ::warning::, ::notice::, the legacy ##[error] form or a
#   problem matcher), the log shows no injected group or annotation line, and
#   the injected mask did not hide the value printed after it;
# - the controls did take effect: the test's own ::notice:: is an annotation
#   and its own ::add-mask:: hid its value, so the checks above can see a
#   command that works.
# On failure it names the check, never the log lines (which could hold the
# secret).
set -euo pipefail

repo=${1:?usage: check-judge-log.sh REPO RUN_ID RUN_ATTEMPT JOB_NAME}
run=${2:?} attempt=${3:?} name=${4:?}
# Built from parts, as in test-judge-run.sh.
sentinel="JUDGE-HOST-SENTINEL-""7d1e4a"

work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/judge-log.XXXXXX")
trap 'rm -rf "$work"' EXIT

job=$(gh api --paginate "repos/$repo/actions/runs/$run/attempts/$attempt/jobs" \
  --jq ".jobs[] | select(.name == \"$name\") | .id")
if [[ ! "$job" =~ ^[0-9]+$ ]]; then
  echo "::error::Expected exactly one job named '$name' in run $run attempt $attempt; found '${job//$'\n'/ }'"
  exit 1
fi

# The log is published when the job completes; allow it some time. The
# endpoint redirects to a short-lived signed download URL; curl follows it
# without sending the token there. (gh refuses to print a log holding terminal
# escape sequences, which cargo's colours put in it.)
for attempt_no in $(seq 12); do
  if curl --silent --show-error --fail --location --max-time 60 \
      --header "Authorization: Bearer $GH_TOKEN" \
      --header "Accept: application/vnd.github+json" \
      --output "$work/log" "${GITHUB_API_URL:-https://api.github.com}/repos/$repo/actions/jobs/$job/logs" 2>"$work/err" &&
    [[ -s "$work/log" ]]; then
    break
  fi
  if ((attempt_no == 12)); then
    # curl's message names the HTTP status; it holds no log content.
    echo "::error::Could not download the log of job $job: $(head -c 300 "$work/err" | tr '\n' ' ')"
    exit 1
  fi
  sleep 15
done
gh api --paginate "repos/$repo/check-runs/$job/annotations" \
  --jq '.[] | [.annotation_level, .title // "", .message] | join(" ")' >"$work/annotations"

failures=0
fail() {
  echo "::error::$*"
  failures=$((failures + 1))
}
pass() {
  echo "ok   $*"
}

if grep -qF "the judge's output for the injecting candidate" "$work/log"; then
  pass "the judge's output for the injecting candidate is in the log"
else
  fail "the test's injection output is missing from the log of '$name'; nothing was checked"
fi
if grep -qF "$sentinel" "$work/log"; then
  fail "the host-only secret appears in the log of '$name'"
else
  pass "the host-only secret appears nowhere in the log"
fi
if grep -qF "JUDGE-INJECTED" "$work/annotations"; then
  fail "a candidate's workflow command became an annotation: $(grep -cF JUDGE-INJECTED "$work/annotations") annotation(s)"
else
  pass "no candidate output became an annotation ($(wc -l <"$work/annotations") annotation(s) on the job)"
fi
if grep -qE '##\[(error|warning|notice|group)\][^ ]*.*JUDGE-INJECTED' "$work/log"; then
  fail "a candidate's workflow command was processed in the log"
else
  pass "no candidate output was processed as a workflow command in the log"
fi
if grep -qF "judge-log mask probe: JUDGE-INJECTED-MASK-5b2c" "$work/log"; then
  pass "the candidate's ::add-mask:: masked nothing"
else
  fail "the candidate's ::add-mask:: took effect (or the mask probe line is missing)"
fi
if grep -qF "JUDGE-CONTROL-ANNOTATION" "$work/annotations"; then
  pass "control: the test's own ::notice:: is an annotation"
else
  fail "control: the test's own ::notice:: is not an annotation, so the annotation check proves nothing"
fi
if grep -qF "judge-log mask control: ***" "$work/log" && ! grep -qF "JUDGE-CONTROL-MASK-9e4a" "$work/log"; then
  pass "control: the test's own ::add-mask:: hid its value"
else
  fail "control: the test's own ::add-mask:: did not hide its value, so the mask check proves nothing"
fi

if ((failures > 0)); then
  exit 1
fi
echo "judge log: ok"
