#!/bin/bash
# The adapter's real-CLI rows: Claude Code 2.1.322 itself, driven by the
# adapter, contained by the session harness, behind the relay and a stub model.
#
#   bash crates/claude-adapter/scripts/real-cli.sh [--claude PATH] 2>&1 | tee real-cli.txt
#
# Run from an ordinary macOS terminal: an agent's own sandbox cannot apply a
# profile. Without --claude, installs @anthropic-ai/claude-code@2.1.322 into a
# throwaway npm prefix, never the global install (needs the npm registry).
#
# No model calls: the relay's only upstream is the harness's stub on loopback,
# Claude Code holds only the session's stand-in, and the profile's only
# network rule is the relay's port. No sudo. Only the sessions it starts are
# signalled.
#
# Rows (each prints PASS or FAIL with what it saw):
#   - a turn through the relay, then end of input: exit 0, quiesced;
#   - an interrupt while `sleep 30` runs: the call is reported uncertain, the
#     turn interrupted, and the same process runs the next prompt;
#   - a steer while `sleep 3` runs: the steer reaches the model; the row says
#     whether Claude Code folded it into the turn or started another.
# The last line says whether all passed; the exit status is 0 only then.
set -u
cd "$(dirname "$0")/../../.." || exit 1

VERSION=2.1.322
CLAUDE=""
if [ "${1:-}" = "--claude" ]; then
  CLAUDE="$2"
  shift 2
fi
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
if [ -z "$CLAUDE" ]; then
  npm install --prefix "$TMP/npm" --no-audit --no-fund --silent \
    "@anthropic-ai/claude-code@$VERSION" || exit 1
  CLAUDE="$TMP/npm/node_modules/.bin/claude"
fi
sw_vers | tr '\n' ' '
echo
echo "claude version: $("$CLAUDE" --version 2>&1 | head -1)"
cargo build -p mitzo-containment --locked --bins || exit 1
MITZO_CLAUDE_BIN="$CLAUDE" cargo test -q -p mitzo-claude-adapter --locked --test real_cli
rc=$?
echo "exit status: $rc (0 = every row passed)"
exit "$rc"
