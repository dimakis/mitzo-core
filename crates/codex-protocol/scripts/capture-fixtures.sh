#!/bin/bash
# Re-capture the app-server fixtures and the schema summary from Codex CLI
# 0.171.0 against a stub model.
#
#   bash crates/codex-protocol/scripts/capture-fixtures.sh [--codex PATH] [SCENARIO...]
#
# Without --codex, installs @openai/codex@0.171.0 into a throwaway npm
# prefix, never the global install. Then:
#
# 1. generates the app-server JSON Schema with and without --experimental
#    and writes crates/codex-protocol/schema/0.171.0.json from them
#    (scripts/schema-summary.py);
# 2. runs the capture example with its work directory in a fresh temporary
#    directory, writing crates/codex-protocol/fixtures/0.171.0 (all
#    scenarios when none are named);
# 3. runs the public-safety check over the result.
#
# No model calls: every scenario has its own CODEX_HOME whose model provider
# is a stub Responses API on loopback with a stand-in key, and the stub is
# also the session's proxy, refusing every CONNECT. Needs loopback
# networking, and the npm registry when --codex is not given.
set -euo pipefail
cd "$(dirname "$0")/../../.."

VERSION=0.171.0
CODEX=""
if [ "${1:-}" = "--codex" ]; then
  CODEX="$2"
  shift 2
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
if [ -z "$CODEX" ]; then
  npm install --prefix "$TMP/npm" --no-audit --no-fund --silent "@openai/codex@$VERSION"
  # The package's `codex` is a node script that starts the native binary.
  # Sessions get a minimal PATH with no node, so use the binary itself.
  CODEX="$(ls "$TMP"/npm/node_modules/@openai/codex-darwin-*/vendor/*/bin/codex | head -1)"
fi

mkdir -p "$TMP/home" "$TMP/schema" "$TMP/schema-default"
CODEX_HOME="$TMP/home" "$CODEX" app-server generate-json-schema --experimental --out "$TMP/schema" >/dev/null
CODEX_HOME="$TMP/home" "$CODEX" app-server generate-json-schema --out "$TMP/schema-default" >/dev/null
python3 -I crates/codex-protocol/scripts/schema-summary.py "$TMP/schema" "$TMP/schema-default" \
  > "crates/codex-protocol/schema/$VERSION.json"

mkdir "$TMP/work"
OUT="crates/codex-protocol/fixtures/$VERSION"
if [ $# -eq 0 ]; then
  find "$OUT" -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} + 2>/dev/null || true
fi
cargo run -q -p mitzo-codex-protocol --locked --example capture -- \
  --codex "$CODEX" --work "$TMP/work" --out "$OUT" "$@"
# The safety check scans tracked files only. Record the new fixtures with
# intent-to-add (nothing is staged) so it scans them too.
git add --all --intent-to-add "$OUT" "crates/codex-protocol/schema"
python3 .github/scripts/check-public-safety.py .
