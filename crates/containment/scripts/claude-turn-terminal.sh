#!/bin/bash
# Claude Code completes one turn under the generated version 1 agent profile.
#
#   bash crates/containment/scripts/claude-turn-terminal.sh [PATH-TO-CLAUDE] [--allow-model ID]... 2>&1 | tee claude-turn.txt
#
# Run from an ordinary macOS terminal (an agent's own sandbox cannot apply a
# profile). PATH-TO-CLAUDE defaults to `claude` on PATH; use the pinned version.
#
# The turn runs through the session harness (crates/session-harness): the gated
# launch under the v1 profile, the model relay in front of a stub provider, and
# an always-quiesced end. No model calls: the relay's only upstream is the stub
# on loopback, Claude Code holds only the session's stand-in, and the profile's
# only network rule is the relay's port. No sudo. Only the session it starts is
# signalled.
#
# The relay applies the recorded Claude Code 2.1.322 request profile. Another
# Claude Code version may send something that profile does not allow; the
# relay then refuses it, and the "refused" line names the route and outcome.
# --allow-model adds a model to the session's list if the turn asks for one.
#
# PASS conditions (all printed):
#   - "claude exit status: Some(0)";
#   - "claude stdout" contains mitzo-containment-turn-ok;
#   - "stub requests answered" is at least 1 (each one came through the relay);
#   - "session end: quiesced ...";
#   - the last line starts with PASS.
#
# It also prints one observation that is not a pass condition: whether
# /usr/bin/nohup runs its payload under the v1 profile with this terminal as
# its TTY ("nohup with a terminal under the v1 profile: ..."), next to an
# unsandboxed control. CI has no terminal, so only this run can answer it.
set -u
cd "$(dirname "$0")/../../.." || exit 1
# The first argument is the claude path unless it is an option (or absent).
case "${1:-}" in
  "" | -*) CLAUDE="$(command -v claude)" ;;
  *) CLAUDE="$1"; shift ;;
esac
[ -n "$CLAUDE" ] || { echo "claude not found; pass its path"; exit 2; }
sw_vers | tr '\n' ' '
echo
echo "claude version: $("$CLAUDE" --version 2>&1 | head -1)"
cargo build -p mitzo-containment --locked --bins || exit 1
cargo build -p mitzo-session-harness --locked --examples || exit 1
cargo run -q -p mitzo-session-harness --locked --example claude_turn -- --claude "$CLAUDE" "$@"
rc=$?
echo "exit status: $rc (0 = every condition above held)"
exit "$rc"
