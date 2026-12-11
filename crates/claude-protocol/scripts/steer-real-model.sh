#!/bin/bash
# One confirmation run of the steer scenarios against the real model.
#
#   bash crates/claude-protocol/scripts/steer-real-model.sh [SCENARIO...]
#
# THIS CALLS A REAL MODEL and is charged to whatever account the `claude`
# login of the calling shell belongs to. Run it by hand, from a terminal that
# is already logged in. It is not for CI, and no agent should run it.
#
# What it does:
#   - installs @anthropic-ai/claude-code@2.1.322 into a throwaway npm prefix
#     (never the global install) and checks the version before any turn;
#   - refuses to start if the shell would send requests anywhere but its own
#     login (an API key, a token, another base URL, Bedrock or Vertex);
#   - runs each scenario once, with --model claude-haiku-5-5 forced, and stops
#     the whole run if a turn or a reply names any other model, or if a turn
#     is not on a login;
#   - writes each scenario's stream-json, a log and a summary to one
#     directory under target/, which git ignores.
#
# Without arguments it runs the four steer scenarios: about ten model
# requests in all. Name a scenario to run it alone, for instance to repeat
# one that failed. Nothing is retried automatically.
#
# What the model can do is kept as small as the scenarios allow: no user
# settings, no MCP server, and no tool except, in two scenarios, Bash with
# exactly one allowed command (sleep 4 or sleep 20). Anything else the model
# asks for is denied without a prompt.
#
# In the output, identifiers become placeholders, and so do the paths of the
# work directory, the home directory and the Claude configuration directory.
# Everything else in a real session is kept as Claude Code wrote it, which
# includes the names of the account's skills and plugins. Read it before
# sharing it, and do not commit it.
#
# No credential is read, printed or stored by this script. Claude Code uses
# its own login.
set -euo pipefail
cd "$(dirname "$0")/../../.."

VERSION=2.1.322
for v in ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN ANTHROPIC_BASE_URL \
  CLAUDE_CODE_USE_BEDROCK CLAUDE_CODE_USE_VERTEX; do
  if [ -n "${!v:-}" ]; then
    echo "refusing: $v is set, so the model would not be reached on this shell's login" >&2
    exit 2
  fi
done

if [ $# -eq 0 ]; then
  set -- steer_during_tool steer_during_model_request steer_before_result steer_then_interrupt
fi
for s in "$@"; do
  case "$s" in
    steer_*) ;;
    *)
      echo "refusing: $s is not a steer scenario" >&2
      exit 2
      ;;
  esac
done

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
npm install --prefix "$TMP/npm" --no-audit --no-fund --silent \
  "@anthropic-ai/claude-code@$VERSION"
CLAUDE="$TMP/npm/node_modules/.bin/claude"
GOT="$("$CLAUDE" --version)"
case "$GOT" in
  "$VERSION"*) ;;
  *)
    echo "refusing: claude reports '$GOT', not $VERSION" >&2
    exit 2
    ;;
esac
mkdir "$TMP/work"

OUT="target/steer-real-model/$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p "$OUT"
echo "Claude Code $GOT, model claude-haiku-5-5, scenarios: $*"
echo "output: $OUT"

STATUS=0
cargo run -q -p mitzo-claude-protocol --locked --example capture -- \
  --claude "$CLAUDE" --work "$TMP/work" --out "$OUT" --real-model "$@" \
  2>&1 | tee "$OUT/run.log" || STATUS=$?

FOUND=()
for s in "$@"; do
  if [ -d "$OUT/$s" ]; then
    FOUND+=("$OUT/$s")
  fi
done
if [ ${#FOUND[@]} -gt 0 ]; then
  python3 crates/claude-protocol/scripts/trace-fixture.py "${FOUND[@]}" >"$OUT/summary.txt"
  echo "summary: $OUT/summary.txt"
fi
echo "done (capture exit $STATUS). Everything is in $OUT"
exit "$STATUS"
