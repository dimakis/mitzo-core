#!/bin/bash
# Re-record the relay's codex-0.171.0 request profile fixture from Codex CLI
# 0.171.0 against a stub model.
#
#   bash crates/relay/scripts/capture-codex-profile.sh [--codex PATH]
#
# Without --codex, installs @openai/codex@0.171.0 into a throwaway npm
# prefix, never the global install. Then:
#
# 1. runs the Codex capture example (crates/codex-protocol/examples/capture.rs)
#    naming every relay_* scenario, with its work and output directories in a
#    fresh temporary directory, so nothing is written under the codec's
#    fixtures;
# 2. reduces that output with crates/relay/examples/codex_profile_fixture.rs
#    to crates/relay/tests/fixtures/codex-0.171.0.json, dated today;
# 3. runs the public-safety check over the result.
#
# No model calls: every scenario has its own CODEX_HOME whose model provider
# is a stub Responses API on loopback with a stand-in key, and the stub is
# also the session's proxy, refusing every CONNECT. Needs loopback
# networking, and the npm registry when --codex is not given. After a
# re-record, check the profile (src/policy.rs) with tests/codex_profile.rs.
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

SCENARIOS=(relay_plain relay_reasoning relay_command relay_patch relay_dynamic_tool
  relay_code_mode relay_code_mode_only)
mkdir "$TMP/work" "$TMP/out"
cargo run -q -p mitzo-codex-protocol --locked --example capture -- \
  --codex "$CODEX" --work "$TMP/work" --out "$TMP/out" "${SCENARIOS[@]}"
FIXTURE="crates/relay/tests/fixtures/codex-$VERSION.json"
cargo run -q -p mitzo-relay --locked --example codex_profile_fixture -- \
  "$TMP/out" "$(date +%F)" > "$FIXTURE"
git add --intent-to-add "$FIXTURE"
python3 .github/scripts/check-public-safety.py .
