#!/bin/bash
# Run the containment crate's Seatbelt tests from an ordinary macOS terminal.
#
# Use this when CI cannot apply Seatbelt profiles, or to reproduce a CI result
# locally. An agent's own sandbox cannot run them: a sandboxed process may not
# apply another profile.
#
#   bash crates/containment/scripts/seatbelt-terminal.sh 2>&1 | tee seatbelt-run.txt
#
# Safety: no sudo, no model calls, no network beyond loopback listeners the
# tests open. Only processes the tests start (each carries the run tag) are
# signalled; a launchd job the tests try to submit is removed afterwards.
#
# PASS conditions:
#   - every result line starts with PASS (none with FAIL or SKIP);
#   - "self-test (SandboxExec)" and "self-test (InGate)" list seven ok checks;
#   - "fork-and-exit chain" says either "quiesced and nothing tagged alive" or
#     "bounded failure", never "FALSE QUIET";
#   - the last lines are "leftover tagged processes after all tests: []" and
#     "seatbelt tests: all N passed".
set -u
cd "$(dirname "$0")/../../.." || exit 1
sw_vers | tr '\n' ' '
echo
# CI=1 makes the suite fail, rather than skip, if this shell turns out to be sandboxed.
CI=1 cargo test -p mitzo-containment --locked --test seatbelt -- --nocapture
rc=$?
echo "exit status: $rc (0 = every condition above held)"
exit "$rc"
