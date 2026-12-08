#!/bin/bash
# Claude Code completes one turn under the generated version 1 agent profile.
#
#   bash crates/containment/scripts/claude-turn-terminal.sh [PATH-TO-CLAUDE] 2>&1 | tee claude-turn.txt
#
# Run from an ordinary macOS terminal (an agent's own sandbox cannot apply a
# profile). PATH-TO-CLAUDE defaults to `claude` on PATH; use the pinned version.
#
# No model calls: Claude Code is pointed at a stub Messages API on loopback and
# given a stand-in key, and the profile's only network rule is that stub's port.
# No sudo. Only the session it starts is signalled.
#
# PASS conditions (all printed):
#   - "claude exit status: Some(0)";
#   - "claude stdout" contains mitzo-containment-turn-ok;
#   - "stub requests answered" is at least 1;
#   - "session end: quiesced ...";
#   - the last line starts with PASS.
#
# It also prints one observation that is not a pass condition: whether
# /usr/bin/nohup runs its payload under the v1 profile with this terminal as
# its TTY ("nohup with a terminal under the v1 profile: ..."), next to an
# unsandboxed control. CI has no terminal, so only this run can answer it.
set -u
cd "$(dirname "$0")/../../.." || exit 1
CLAUDE="${1:-$(command -v claude)}"
[ -n "$CLAUDE" ] || { echo "claude not found; pass its path"; exit 2; }
sw_vers | tr '\n' ' '
echo
echo "claude version: $("$CLAUDE" --version 2>&1 | head -1)"
cargo build -p mitzo-containment --locked --bins --examples || exit 1
cargo run -q -p mitzo-containment --locked --example claude_turn -- --claude "$CLAUDE"
rc=$?
echo "exit status: $rc (0 = every condition above held)"
exit "$rc"
