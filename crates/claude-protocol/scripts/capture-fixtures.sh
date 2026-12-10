#!/bin/bash
# Re-capture the stream-json fixtures from Claude Code 2.1.322 against a stub
# model.
#
#   bash crates/claude-protocol/scripts/capture-fixtures.sh [--claude PATH] [SCENARIO...]
#
# Without --claude, installs @anthropic-ai/claude-code@2.1.322 into a throwaway
# npm prefix, never the global install. Runs the capture example with its work
# directory in a fresh temporary directory, then writes
# crates/claude-protocol/fixtures/2.1.322 (all scenarios when none are named)
# and runs the public-safety check over the result.
#
# No model calls: Claude Code talks to a stub Messages API on loopback with a
# stand-in key and a home, config and temporary directory of its own. Needs
# loopback networking, and the npm registry when --claude is not given.
#
# The work directory must not sit under a folder with a .claude directory:
# Claude Code loads project skills and commands from the working directory's
# ancestors, and they would end up in the fixtures.
set -euo pipefail
cd "$(dirname "$0")/../../.."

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
    "@anthropic-ai/claude-code@$VERSION"
  CLAUDE="$TMP/npm/node_modules/.bin/claude"
fi
mkdir "$TMP/work"

OUT="crates/claude-protocol/fixtures/$VERSION"
if [ $# -eq 0 ]; then
  rm -rf "$OUT"
fi
cargo run -q -p mitzo-claude-protocol --locked --example capture -- \
  --claude "$CLAUDE" --work "$TMP/work" --out "$OUT" "$@"
# The safety check scans tracked files only. Record the new fixtures with
# intent-to-add (nothing is staged) so it scans them too, and so deleted
# fixture paths drop out of the index rather than being skipped.
git add --all --intent-to-add "$OUT"
python3 .github/scripts/check-public-safety.py .
